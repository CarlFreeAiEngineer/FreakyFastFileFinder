//! Linux: raw getdents64 folder reads, fanotify for live changes, and the
//! Btrfs tree search for "what changed since generation N".

use crate::table::F_DIR;
use crate::walk::{Index, Listing, Shared};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::io;
use std::time::{Duration, Instant};

// ---------- folder reads ----------

thread_local! {
    static BUF: RefCell<Vec<u8>> = RefCell::new(vec![0u8; 256 * 1024]);
}

/// Benchmark switch: F4_NOSTAT=1 skips sizes and dates of files (folders are always stated).
fn no_file_stat() -> bool {
    use std::sync::OnceLock;
    static V: OnceLock<bool> = OnceLock::new();
    *V.get_or_init(|| std::env::var_os("F4_NOSTAT").is_some())
}

struct Ent {
    ino: u64,
    name: u32,
    len: u16,
    kind: u8,
}

/// getdents64 returns many names and kinds per call, then one statx per
/// entry fetches the size and date. Folders always get the statx (the
/// folder-date check needs their dates); files too, unless F4_NOSTAT is set
/// (used only to measure what the statx calls cost).
/// Entries are stated in inode order, which is the order they sit on disk.
pub fn list_dir(path: &[u8], out: &mut Listing) -> io::Result<()> {
    let c = CString::new(path).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOATIME) };
    let fd = if fd < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) {
        unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) }
    } else {
        fd
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let res = BUF.with(|b| {
        let mut buf = b.borrow_mut();
        let mut ents: Vec<Ent> = Vec::new();
        let mut names: Vec<u8> = Vec::new();
        loop {
            let n = unsafe { libc::syscall(libc::SYS_getdents64, fd, buf.as_mut_ptr(), buf.len()) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(e);
            }
            if n == 0 {
                break;
            }
            let mut p = 0usize;
            let n = n as usize;
            while p + 19 <= n {
                // struct linux_dirent64: ino u64, off i64, reclen u16, type u8, name[]
                let ino = u64::from_ne_bytes(buf[p..p + 8].try_into().unwrap());
                let reclen = u16::from_ne_bytes([buf[p + 16], buf[p + 17]]) as usize;
                let kind = buf[p + 18];
                let nm = &buf[p + 19..p + reclen];
                let len = nm.iter().position(|&x| x == 0).unwrap_or(nm.len());
                let nm = &nm[..len];
                if nm != b"." && nm != b".." && len > 0 {
                    ents.push(Ent { ino, name: names.len() as u32, len: len as u16, kind });
                    names.extend_from_slice(nm);
                    names.push(0);
                }
                p += reclen;
            }
        }
        ents.sort_unstable_by_key(|e| e.ino);
        // During a first read take names only; sizes and dates follow in the background.
        let later = crate::walk::names_first();
        let skip_files = later || no_file_stat();
        for e in &ents {
            let s = e.name as usize;
            let name = &names[s..s + e.len as usize];
            let is_dir = e.kind == libc::DT_DIR;
            if skip_files && !is_dir && e.kind != libc::DT_UNKNOWN {
                out.push(name, if later { crate::table::F_NOMETA } else { 0 }, 0, 0);
                continue;
            }
            let mut st: libc::statx = unsafe { std::mem::zeroed() };
            let r = unsafe {
                libc::statx(
                    fd,
                    names[s..].as_ptr() as *const libc::c_char,
                    libc::AT_SYMLINK_NOFOLLOW | libc::AT_STATX_DONT_SYNC,
                    libc::STATX_SIZE | libc::STATX_MTIME | libc::STATX_TYPE,
                    &mut st,
                )
            };
            if r != 0 {
                continue; // gone since it was listed
            }
            let dir = (st.stx_mode as u32 & libc::S_IFMT) == libc::S_IFDIR;
            let mt = (st.stx_mtime.tv_sec as i64).wrapping_mul(1_000_000_000).wrapping_add(st.stx_mtime.tv_nsec as i64);
            out.push(name, if dir { F_DIR } else { 0 }, if dir { 0 } else { st.stx_size }, mt);
        }
        Ok(())
    });
    unsafe { libc::close(fd) };
    res
}

// ---------- mounts ----------

struct Mount {
    dev: String,
    /// Path inside the file system that is mounted here (differs from "/" for bind mounts and subvolumes).
    root: Vec<u8>,
    on: Vec<u8>,
    fs: String,
}

fn unescape(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut v = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            let o = (b[i + 1] - b'0') as u32 * 64 + (b[i + 2] - b'0') as u32 * 8 + (b[i + 3] - b'0') as u32;
            v.push(o as u8);
            i += 4;
        } else {
            v.push(b[i]);
            i += 1;
        }
    }
    v
}

/// Read the mount table. A later mount on the same place hides the earlier one.
fn mounts() -> Vec<Mount> {
    let mut v: Vec<Mount> = Vec::new();
    let mut add = |m: Mount| {
        v.retain(|x| x.on != m.on);
        v.push(m);
    };
    if let Ok(text) = std::fs::read_to_string("/proc/self/mountinfo") {
        for line in text.lines() {
            // id parent maj:min root mountpoint options [optional fields] - fstype source superoptions
            let f: Vec<&str> = line.split(' ').collect();
            let Some(dash) = f.iter().position(|&x| x == "-") else { continue };
            if f.len() < 6 || f.len() < dash + 2 {
                continue;
            }
            add(Mount { dev: f[2].to_string(), root: unescape(f[3]), on: unescape(f[4]), fs: f[dash + 1].to_string() });
        }
    } else if let Ok(text) = std::fs::read_to_string("/proc/self/mounts") {
        for line in text.lines() {
            let f: Vec<&str> = line.split(' ').collect();
            if f.len() >= 3 {
                add(Mount { dev: f[0].to_string(), root: b"/".to_vec(), on: unescape(f[1]), fs: f[2].to_string() });
            }
        }
    }
    v
}

/// File systems that hold the user's own files on a local disk.
const REAL: &[&str] = &[
    "ext2", "ext3", "ext4", "btrfs", "xfs", "zfs", "f2fs", "vfat", "msdos", "exfat", "ntfs", "ntfs3", "fuseblk",
    "bcachefs", "reiserfs", "jfs", "hfsplus", "hfs", "apfs", "udf", "iso9660", "nilfs2", "minix",
];

fn within(path: &[u8], dir: &[u8]) -> bool {
    path == dir || (path.starts_with(dir) && (dir.last() == Some(&b'/') || path.get(dir.len()) == Some(&b'/')))
}

/// (roots to index with their file system type, every other mount point).
/// Unlike a plain read of /proc/self/mounts this: tells apart two mounts of
/// the same device that show different content (Btrfs subvolumes) from bind
/// mounts that show the same files twice, leaves out a mount hidden by a later
/// one, and decodes every escaped character in a mount point.
pub fn default_roots() -> (Vec<(Vec<u8>, String)>, HashSet<Vec<u8>>) {
    let mut roots: Vec<(Vec<u8>, String)> = Vec::new();
    let mut skip = HashSet::new();
    let mut kept: Vec<(String, Vec<u8>)> = Vec::new();
    for m in mounts() {
        let is_root = m.on == b"/";
        let wanted = is_root || REAL.contains(&m.fs.as_str());
        if wanted {
            let dup = kept.iter().any(|(d, r)| *d == m.dev && within(&m.root, r));
            if !dup || is_root {
                kept.push((m.dev.clone(), m.root.clone()));
                roots.push((m.on.clone(), m.fs.clone()));
            }
        }
        if !is_root {
            skip.insert(m.on);
        }
    }
    if roots.is_empty() {
        roots.push((b"/".to_vec(), String::new()));
    }
    (roots, skip)
}

/// File system type of the mount that holds `path`.
pub fn fs_type(path: &[u8]) -> String {
    let best = mounts().into_iter().filter(|m| within(path, &m.on)).max_by_key(|m| m.on.len());
    if let Some(m) = best {
        return m.fs;
    }
    let Ok(c) = CString::new(path) else { return String::new() };
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return String::new();
    }
    match s.f_type as i64 {
        0xEF53 => "ext4",
        0x9123683E => "btrfs",
        0x58465342 => "xfs",
        0x2011BAB0 => "exfat",
        0x4d44 => "vfat",
        0xF2F52010 => "f2fs",
        _ => "",
    }
    .to_string()
}

// ---------- Btrfs: what changed since generation N ----------

mod btrfs {
    use std::os::fd::RawFd;

    const IOC_TREE_SEARCH: u64 = 0xD000_9411;
    const IOC_INO_LOOKUP: u64 = 0xD000_9412;
    const IOC_INO_PATHS: u64 = 0xC038_9423;
    const IOC_FS_INFO: u64 = 0x8400_941F;

    #[repr(C)]
    struct SearchKey {
        tree_id: u64,
        min_objectid: u64,
        max_objectid: u64,
        min_offset: u64,
        max_offset: u64,
        min_transid: u64,
        max_transid: u64,
        min_type: u32,
        max_type: u32,
        nr_items: u32,
        unused: u32,
        unused1: [u64; 4],
    }

    #[repr(C)]
    struct SearchArgs {
        key: SearchKey,
        buf: [u8; 4096 - 104],
    }

    fn search(fd: RawFd, key: SearchKey) -> std::io::Result<SearchArgs> {
        let mut a = SearchArgs { key, buf: [0; 4096 - 104] };
        let r = unsafe { libc::ioctl(fd, IOC_TREE_SEARCH as _, &mut a as *mut SearchArgs) };
        if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(a) }
    }

    /// The numeric id of the subvolume the open folder belongs to.
    pub fn tree_id(fd: RawFd) -> Option<u64> {
        #[repr(C)]
        struct Args {
            treeid: u64,
            objectid: u64,
            name: [u8; 4080],
        }
        let mut a = Args { treeid: 0, objectid: 256, name: [0; 4080] };
        let r = unsafe { libc::ioctl(fd, IOC_INO_LOOKUP as _, &mut a as *mut Args) };
        if r < 0 { None } else { Some(a.treeid) }
    }

    /// The file system's UUID in hex, and its current generation: the open transaction's number
    /// if one is running, else the last committed one. Anything written from now on, in a block
    /// that is not yet written, has a generation of at least this.
    pub fn fs_info(fd: RawFd) -> Option<(String, u64)> {
        #[repr(C)]
        struct Info {
            max_id: u64,
            num_devices: u64,
            fsid: [u8; 16],
            nodesize: u32,
            sectorsize: u32,
            clone_alignment: u32,
            csum_type: u16,
            csum_size: u16,
            flags: u64,
            generation: u64,
            metadata_uuid: [u8; 16],
            reserved: [u8; 944],
        }
        let mut a: Info = unsafe { std::mem::zeroed() };
        a.flags = 0x7; // ask for the generation and the other optional fields
        let r = unsafe { libc::ioctl(fd, IOC_FS_INFO as _, &mut a as *mut Info) };
        if r < 0 {
            return None;
        }
        Some((a.fsid.iter().map(|b| format!("{b:02x}")).collect(), a.generation))
    }

    /// Every inode number that has an item in a tree block written at or after `since`.
    /// A folder whose contents changed is among them (its own inode item is rewritten).
    /// None if there are more than `limit`.
    pub fn changed_inodes(fd: RawFd, tree: u64, since: u64, limit: usize) -> std::io::Result<Option<Vec<u64>>> {
        let mut set: Vec<u64> = Vec::new();
        let (mut mo, mut mt, mut mf) = (0u64, 0u32, 0u64);
        loop {
            let key = SearchKey {
                tree_id: tree,
                min_objectid: mo,
                max_objectid: u64::MAX,
                min_offset: mf,
                max_offset: u64::MAX,
                min_transid: since,
                max_transid: u64::MAX,
                min_type: mt,
                max_type: 255,
                nr_items: 4096,
                unused: 0,
                unused1: [0; 4],
            };
            let a = search(fd, key)?;
            let n = a.key.nr_items;
            if n == 0 {
                break;
            }
            let mut p = 0usize;
            let (mut lo, mut lt, mut lf) = (0u64, 0u32, 0u64);
            for _ in 0..n {
                let h = &a.buf[p..p + 32];
                let obj = u64::from_ne_bytes(h[8..16].try_into().unwrap());
                let off = u64::from_ne_bytes(h[16..24].try_into().unwrap());
                let ty = u32::from_ne_bytes(h[24..28].try_into().unwrap());
                let len = u32::from_ne_bytes(h[28..32].try_into().unwrap()) as usize;
                p += 32 + len;
                (lo, lt, lf) = (obj, ty, off);
                if obj >= 256 && set.last() != Some(&obj) {
                    set.push(obj);
                    if set.len() > limit * 4 {
                        set.sort_unstable();
                        set.dedup();
                        if set.len() > limit {
                            return Ok(None);
                        }
                    }
                }
            }
            // Continue after the last key seen.
            (mo, mt, mf) = (lo, lt, lf);
            if mf == u64::MAX {
                mf = 0;
                if mt == 255 {
                    mt = 0;
                    if mo == u64::MAX {
                        break;
                    }
                    mo += 1;
                } else {
                    mt += 1;
                }
            } else {
                mf += 1;
            }
        }
        set.sort_unstable();
        set.dedup();
        Ok(if set.len() > limit { None } else { Some(set) })
    }

    /// Paths (relative to the subvolume top) of an inode; empty if it no longer exists.
    pub fn paths(fd: RawFd, tree: u64, ino: u64, scratch: &mut Vec<u8>) -> Vec<Vec<u8>> {
        #[repr(C)]
        struct Args {
            inum: u64,
            size: u64,
            reserved: [u64; 4],
            fspath: u64,
        }
        let _ = tree;
        scratch.resize(64 * 1024, 0);
        let mut a = Args { inum: ino, size: scratch.len() as u64, reserved: [0; 4], fspath: scratch.as_mut_ptr() as u64 };
        let r = unsafe { libc::ioctl(fd, IOC_INO_PATHS as _, &mut a as *mut Args) };
        if r < 0 {
            return Vec::new();
        }
        // data container: bytes_left, bytes_missing, elem_cnt, elem_missed (u32 each), then val[] (u64 each)
        let cnt = u32::from_ne_bytes(scratch[8..12].try_into().unwrap()) as usize;
        let base = scratch.as_ptr() as u64;
        let mut v = Vec::new();
        for i in 0..cnt.min(1000) {
            let val = u64::from_ne_bytes(scratch[16 + i * 8..24 + i * 8].try_into().unwrap());
            // The kernel stores either an absolute address in our buffer or an offset from val[].
            let start = if val >= base && val < base + scratch.len() as u64 { (val - base) as usize } else { 16 + val as usize };
            if start >= scratch.len() {
                continue;
            }
            let end = start + scratch[start..].iter().position(|&b| b == 0).unwrap_or(0);
            v.push(scratch[start..end].to_vec());
        }
        v
    }
}

struct BtrfsRoot {
    fd: i32,
    tree: u64,
    uuid: String,
}

impl BtrfsRoot {
    fn id(&self) -> String {
        format!("{}:{}", self.uuid, self.tree)
    }
    fn generation(&self) -> Option<u64> {
        btrfs::fs_info(self.fd).map(|x| x.1)
    }
}

impl Drop for BtrfsRoot {
    fn drop(&mut self) {
        unsafe { libc::close(self.fd) };
    }
}

fn open_dir(path: &[u8]) -> Option<i32> {
    let c = CString::new(path).ok()?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 { None } else { Some(fd) }
}

fn btrfs_open(path: &[u8]) -> Option<BtrfsRoot> {
    let fd = open_dir(path)?;
    let (Some(tree), Some((uuid, _))) = (btrfs::tree_id(fd), btrfs::fs_info(fd)) else {
        unsafe { libc::close(fd) };
        return None;
    };
    Some(BtrfsRoot { fd, tree, uuid })
}

fn root_cursor(ix: &Index, root: u32) -> usize {
    ix.t.roots.iter().position(|r| r.id == root).unwrap()
}

/// Note the change log position before the first read, so changes made
/// during the read are replayed afterwards. Only Btrfs has one (a generation number).
pub fn mark_start(ix: &mut Index, root: u32) {
    let i = root_cursor(ix, root);
    if ix.t.roots[i].fs != "btrfs" {
        return;
    }
    let path = ix.t.name(root).to_vec();
    if let Some(b) = btrfs_open(&path) {
        if let Some(g) = b.generation() {
            ix.t.roots[i].cursor = g;
            ix.t.roots[i].cursor_id = b.id();
        }
    }
}

/// Bulk first read of ext4 from the raw device is not done; folders are walked.
pub fn scan_root(_ix: &mut Index, _root: u32) -> bool {
    false
}

/// Re-read what Btrfs says changed since the saved generation.
/// Returns false if that did not work (the caller then checks folder dates).
fn btrfs_catch_up(ix: &mut Index, i: usize) -> bool {
    let r = ix.t.roots[i].clone();
    let path = ix.t.name(r.id).to_vec();
    let Some(b) = btrfs_open(&path) else { return false };
    if r.cursor == 0 || r.cursor_id != b.id() {
        return false;
    }
    let Some(gen_now) = b.generation() else { return false };
    let t0 = Instant::now();
    let inodes = match btrfs::changed_inodes(b.fd, b.tree, r.cursor, 200_000) {
        Ok(Some(v)) => v,
        _ => return false,
    };
    let mut scratch = Vec::new();
    let mut dirs: HashSet<Vec<u8>> = HashSet::new();
    let mut files: HashSet<Vec<u8>> = HashSet::new();
    ix.need_kids();
    for ino in &inodes {
        for rel in btrfs::paths(b.fd, b.tree, *ino, &mut scratch) {
            let full = if rel.is_empty() || rel == b"." { path.clone() } else { crate::table::join(&path, &rel) };
            match ix.lookup(&full) {
                Some((id, true)) if ix.t.is_dir(id) => {
                    dirs.insert(full);
                }
                _ => {
                    files.insert(full);
                }
            }
        }
    }
    for f in &files {
        if let Some(i) = f.iter().rposition(|&c| c == b'/') {
            dirs.insert(f[..i.max(1)].to_vec());
        }
    }
    let mut dirs: Vec<Vec<u8>> = dirs.into_iter().collect();
    dirs.sort_by_key(|d| d.len());
    for d in &dirs {
        if let Some((id, _)) = ix.lookup(d) {
            ix.resync_dir(id);
        }
    }
    // Anything that changes from now on is in a block at least this new.
    ix.t.roots[i].cursor = gen_now;
    eprintln!(
        "{}: Btrfs reports {} changed inodes since generation {}, re-read {} folders in {:.2?}",
        String::from_utf8_lossy(&path), inodes.len(), r.cursor, dirs.len(), t0.elapsed()
    );
    true
}

// ---------- fanotify ----------

const FAN_CLOEXEC: u32 = 1;
const FAN_NONBLOCK: u32 = 2;
const FAN_REPORT_DFID_NAME: u32 = 0xC00;
const FAN_MARK_ADD: u32 = 1;
const FAN_MARK_FILESYSTEM: u32 = 0x100;
const FAN_ATTRIB: u64 = 0x4;
const FAN_CLOSE_WRITE: u64 = 0x8;
const FAN_MOVED_FROM: u64 = 0x40;
const FAN_MOVED_TO: u64 = 0x80;
const FAN_CREATE: u64 = 0x100;
const FAN_DELETE: u64 = 0x200;
const FAN_Q_OVERFLOW: u64 = 0x4000;
const FAN_ONDIR: u64 = 0x4000_0000;
const INFO_DFID_NAME: u8 = 2;

struct Fan {
    fd: i32,
    /// An open folder on each marked file system, to resolve file handles against.
    mounts: Vec<(i32, [i32; 2])>,
    /// Which roots are covered.
    marked: Vec<bool>,
}

impl Drop for Fan {
    fn drop(&mut self) {
        for (m, _) in &self.mounts {
            unsafe { libc::close(*m) };
        }
        unsafe { libc::close(self.fd) };
    }
}

fn fan_start(ix: &Index) -> Option<Fan> {
    if unsafe { libc::geteuid() } != 0 {
        return None;
    }
    let fd = unsafe { libc::fanotify_init(FAN_CLOEXEC | FAN_NONBLOCK | FAN_REPORT_DFID_NAME, libc::O_RDONLY as u32 | libc::O_LARGEFILE as u32) };
    if fd < 0 {
        eprintln!("fanotify unavailable ({}), falling back to folder-date checks", io::Error::last_os_error());
        return None;
    }
    let mut fan = Fan { fd, mounts: Vec::new(), marked: vec![false; ix.t.roots.len()] };
    let mask = FAN_ATTRIB | FAN_CLOSE_WRITE | FAN_MOVED_FROM | FAN_MOVED_TO | FAN_CREATE | FAN_DELETE | FAN_ONDIR;
    for (i, r) in ix.t.roots.iter().enumerate() {
        let path = ix.t.name(r.id);
        let Ok(c) = CString::new(path) else { continue };
        let ok = unsafe { libc::fanotify_mark(fd, FAN_MARK_ADD | FAN_MARK_FILESYSTEM, mask, libc::AT_FDCWD, c.as_ptr()) };
        if ok < 0 {
            eprintln!("{}: fanotify mark failed ({}), using folder-date checks", String::from_utf8_lossy(path), io::Error::last_os_error());
            continue;
        }
        let Some(m) = open_dir(path) else { continue };
        let mut s: libc::statfs = unsafe { std::mem::zeroed() };
        unsafe { libc::fstatfs(m, &mut s) };
        let fsid: [i32; 2] = unsafe { std::mem::transmute(s.f_fsid) };
        fan.mounts.push((m, fsid));
        fan.marked[i] = true;
    }
    if fan.marked.iter().any(|&m| m) { Some(fan) } else { None }
}

fn handle_path(fan: &Fan, fsid: [i32; 2], handle: &[u8]) -> Option<Vec<u8>> {
    let mut order: Vec<usize> = (0..fan.mounts.len()).collect();
    order.sort_by_key(|&k| fan.mounts[k].1 != fsid);
    for k in order {
        let fd = unsafe {
            libc::syscall(libc::SYS_open_by_handle_at, fan.mounts[k].0, handle.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) as i32
        };
        if fd < 0 {
            continue;
        }
        let mut buf = [0u8; 4096];
        let link = CString::new(format!("/proc/self/fd/{fd}")).unwrap();
        let n = unsafe { libc::readlink(link.as_ptr(), buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
        unsafe { libc::close(fd) };
        if n <= 0 {
            continue;
        }
        let p = &buf[..n as usize];
        if p.ends_with(b" (deleted)") {
            return None;
        }
        return Some(p.to_vec());
    }
    None
}

/// Read all queued events. Returns (folders to re-read, overflow seen, unresolved events).
fn fan_drain(fan: &Fan, ignore: &[u8], dirty: &mut HashSet<Vec<u8>>, cache: &mut HashMap<Vec<u8>, Option<Vec<u8>>>) -> (bool, u64) {
    let mut buf = vec![0u8; 256 * 1024];
    let (mut overflow, mut events) = (false, 0u64);
    loop {
        let n = unsafe { libc::read(fan.fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
        if n <= 0 {
            break;
        }
        let n = n as usize;
        let mut p = 0usize;
        while p + 24 <= n {
            let len = u32::from_ne_bytes(buf[p..p + 4].try_into().unwrap()) as usize;
            let mlen = u16::from_ne_bytes([buf[p + 6], buf[p + 7]]) as usize;
            let mask = u64::from_ne_bytes(buf[p + 8..p + 16].try_into().unwrap());
            if len < 24 || p + len > n {
                break;
            }
            events += 1;
            if mask & FAN_Q_OVERFLOW != 0 {
                overflow = true;
            }
            let mut q = p + mlen;
            while q + 4 <= p + len {
                let ty = buf[q];
                let ilen = u16::from_ne_bytes([buf[q + 2], buf[q + 3]]) as usize;
                if ilen < 4 || q + ilen > p + len {
                    break;
                }
                if ty == INFO_DFID_NAME && ilen >= 4 + 8 + 8 {
                    // header(4) fsid(8) file_handle{bytes u32, type i32, data[bytes]} name\0
                    let fsid = [
                        i32::from_ne_bytes(buf[q + 4..q + 8].try_into().unwrap()),
                        i32::from_ne_bytes(buf[q + 8..q + 12].try_into().unwrap()),
                    ];
                    let hb = u32::from_ne_bytes(buf[q + 12..q + 16].try_into().unwrap()) as usize;
                    let hend = q + 12 + 8 + hb;
                    if hend <= q + ilen {
                        let handle = buf[q + 12..hend].to_vec();
                        let name_raw = &buf[hend..q + ilen];
                        let name = &name_raw[..name_raw.iter().position(|&x| x == 0).unwrap_or(name_raw.len())];
                        let dir = cache.entry(handle.clone()).or_insert_with(|| handle_path(fan, fsid, &handle)).clone();
                        if let Some(d) = dir {
                            // An event on a folder itself is reported as "." in that folder.
                            let target = if name == b"." || name.is_empty() {
                                match d.iter().rposition(|&c| c == b'/') {
                                    Some(i) => d[..i.max(1)].to_vec(),
                                    None => d,
                                }
                            } else {
                                d
                            };
                            if ignore.is_empty() || !within(&target, ignore) {
                                dirty.insert(target);
                            }
                        }
                    }
                }
                q += ilen;
            }
            p += len;
        }
    }
    (overflow, events)
}

// ---------- catching up ----------

fn is_root_user() -> bool {
    unsafe { libc::geteuid() == 0 }
}

/// A Btrfs root that had no usable saved generation starts from now.
fn btrfs_note_generation(ix: &mut Index, i: usize) {
    let id = ix.t.roots[i].id;
    if ix.t.roots[i].fs == "btrfs" {
        let path = ix.t.name(id).to_vec();
        if let Some(b) = btrfs_open(&path) {
            if let Some(g) = b.generation() {
                ix.t.roots[i].cursor = g;
                ix.t.roots[i].cursor_id = b.id();
            }
        }
    }
}

/// Bring the index up to date. With `live`, watch the whole file system with
/// fanotify (needs root) and keep going until `crate::stopping()`; roots that
/// cannot be watched get a folder-date check every 30 seconds.
/// `ignore` is a folder whose changes do not count (where the index file is).
pub fn catch_up(shared: &Shared, live: bool, ignore: &[u8], save: &mut dyn FnMut(&Shared)) {
    crate::walk::ensure_kids(shared);
    let verbose = std::env::var_os("F4_VERBOSE").is_some();
    // Marks go on first, so changes made during the startup check are queued, not lost.
    let fan = if live {
        let g = shared.read().unwrap();
        fan_start(&g)
    } else {
        None
    };
    // Bring every root up to date from what survived while `f4` was not
    // running: Btrfs from its generation numbers, the rest by folder dates
    // (or, on FAT and exFAT, a whole re-read). Searches go on meanwhile.
    let mut tender = crate::walk::Tender::default();
    let rest: Vec<usize> = {
        let mut g = shared.write().unwrap();
        let ix = &mut *g;
        ix.need_kids();
        (0..ix.t.roots.len())
            .filter(|&i| !(ix.t.roots[i].fs == "btrfs" && is_root_user() && btrfs_catch_up(ix, i)))
            .collect()
    };
    tender.tend(shared, &rest, true, false);
    // From here on, slow whole re-reads must not hold up the live events.
    tender.background = live;
    {
        let mut g = shared.write().unwrap();
        for &i in &rest {
            btrfs_note_generation(&mut g, i);
        }
        if !live {
            return;
        }
    }
    save(shared);
    let marked: Vec<bool> = fan.as_ref().map(|f| f.marked.clone()).unwrap_or_default();
    let mut dirty: HashSet<Vec<u8>> = HashSet::new();
    let mut cache: HashMap<Vec<u8>, Option<Vec<u8>>> = HashMap::new();
    let mut last_check = Instant::now();
    let mut last_save = Instant::now();
    let mut changed = false;
    let mut events = 0u64;
    while !crate::stopping() {
        let mut quiet = true;
        let mut overflow = false;
        // Btrfs: note the generation before draining, so everything up to it is applied below.
        let mut gens: Vec<(usize, u64, String)> = Vec::new();
        if let Some(f) = &fan {
            if !dirty.is_empty() {
                // more events may follow: do not wait long
            }
            let mut pfd = libc::pollfd { fd: f.fd, events: libc::POLLIN, revents: 0 };
            let r = unsafe { libc::poll(&mut pfd, 1, 200) };
            if r > 0 {
                quiet = false;
                {
                    let g = shared.read().unwrap();
                    for (i, r) in g.t.roots.iter().enumerate() {
                        if r.fs == "btrfs" && r.cursor != 0 {
                            if let Some(b) = btrfs_open(g.t.name(r.id)) {
                                if let Some(gen_now) = b.generation() {
                                    gens.push((i, gen_now, b.id()));
                                }
                            }
                        }
                    }
                }
                let (o, n) = fan_drain(f, ignore, &mut dirty, &mut cache);
                overflow |= o;
                events += n;
                // Keep reading while events keep coming, up to a batch limit.
                while dirty.len() < 20_000 {
                    let r = unsafe { libc::poll(&mut pfd, 1, 50) };
                    if r <= 0 {
                        break;
                    }
                    let (o, n) = fan_drain(f, ignore, &mut dirty, &mut cache);
                    overflow |= o;
                    events += n;
                }
            }
        } else {
            std::thread::sleep(Duration::from_millis(200));
        }
        let _ = quiet;
        if !dirty.is_empty() || overflow {
            changed = true;
            if overflow {
                eprintln!("fanotify queue overflowed, checking folder dates");
                let watched: Vec<usize> = (0..marked.len()).filter(|&i| marked[i]).collect();
                tender.tend(shared, &watched, true, true);
            }
            let mut dirs: Vec<Vec<u8>> = dirty.drain().collect();
            dirs.sort_by_key(|d| d.len());
            if verbose {
                eprintln!("{} events, {} folders to re-read", events, dirs.len());
            }
            // Find the folders under the lock (quick), read them without it.
            // A folder the index does not know yet: re-read the nearest one it does.
            let ids: Vec<u32> = {
                let mut g = shared.write().unwrap();
                g.need_kids();
                dirs.iter().filter_map(|d| g.lookup(d).map(|(id, _)| id)).collect()
            };
            crate::walk::refresh_dirs(shared, ids);
            let mut g = shared.write().unwrap();
            for (i, gen_now, id) in gens.drain(..) {
                if g.t.roots[i].cursor_id == id {
                    g.t.roots[i].cursor = gen_now;
                }
            }
            cache.clear();
        }
        // Roots without a watch are checked now and then: folder dates every
        // 30 seconds, or for FAT and exFAT a whole re-read every few minutes.
        if last_check.elapsed() > Duration::from_secs(1) {
            last_check = Instant::now();
            let n = shared.read().unwrap().t.roots.len();
            let unwatched: Vec<usize> = (0..n).filter(|&i| marked.get(i) != Some(&true)).collect();
            changed |= tender.tend(shared, &unwatched, false, !verbose);
        }
        if changed && last_save.elapsed() > Duration::from_secs(10) {
            save(shared);
            changed = false;
            last_save = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_and_prefixes() {
        assert_eq!(unescape("/mnt/my\\040disk\\134x"), b"/mnt/my disk\\x");
        assert!(within(b"/a/b", b"/a"));
        assert!(!within(b"/ab", b"/a"));
        assert!(within(b"/anything", b"/"));
    }

    #[test]
    fn this_machine() {
        let (roots, skip) = default_roots();
        eprintln!("roots {:?}", roots.iter().map(|(p, f)| (String::from_utf8_lossy(p).into_owned(), f.clone())).collect::<Vec<_>>());
        assert!(roots.iter().any(|(p, _)| p == b"/"));
        assert!(skip.contains(&b"/proc".to_vec()));
        assert!(!fs_type(b"/").is_empty());
    }
}
