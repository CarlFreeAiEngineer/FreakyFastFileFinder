//! macOS: bulk folder reads with getattrlistbulk, and the FSEvents change log.

use crate::table::F_DIR;
use crate::walk::{Index, Listing, Shared, ROOTS_GEN};
use std::sync::atomic::Ordering;
use std::collections::HashSet;
use std::ffi::{c_char, c_void, CStr, CString};
use std::io;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

// ---------- bulk folder read ----------

#[repr(C)]
struct AttrList {
    bitmapcount: u16,
    reserved: u16,
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
}

const ATTR_CMN_NAME: u32 = 0x1;
const ATTR_CMN_OBJTYPE: u32 = 0x8;
const ATTR_CMN_MODTIME: u32 = 0x400;
const ATTR_CMN_ERROR: u32 = 0x2000_0000;
const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
const ATTR_FILE_DATALENGTH: u32 = 0x200;
const VDIR: u32 = 2;

unsafe extern "C" {
    fn getattrlistbulk(dirfd: i32, alist: *const AttrList, buf: *mut c_void, size: usize, options: u64) -> i32;
}

unsafe fn rd<T: Copy>(p: *const u8) -> T {
    unsafe { std::ptr::read_unaligned(p as *const T) }
}

/// One system call returns names, kinds, sizes and dates for hundreds of
/// entries, where the classic way costs one call per file.
pub fn list_dir(path: &[u8], out: &mut Listing) -> io::Result<()> {
    let c = CString::new(path).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let al = AttrList {
        bitmapcount: 5,
        reserved: 0,
        commonattr: ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_NAME | ATTR_CMN_OBJTYPE | ATTR_CMN_MODTIME | ATTR_CMN_ERROR,
        volattr: 0,
        dirattr: 0,
        fileattr: ATTR_FILE_DATALENGTH,
        forkattr: 0,
    };
    let mut buf = [0u8; 64 * 1024];
    let mut res = Ok(());
    loop {
        let n = unsafe { getattrlistbulk(fd, &al, buf.as_mut_ptr() as *mut c_void, buf.len(), 0) };
        if n < 0 {
            res = Err(io::Error::last_os_error());
            break;
        }
        if n == 0 {
            break;
        }
        let mut p = buf.as_ptr();
        for _ in 0..n {
            unsafe {
                let len: u32 = rd(p);
                let mut q = p.add(4);
                let common: u32 = rd(q);
                let file: u32 = rd(q.add(12));
                q = q.add(20);
                if common & ATTR_CMN_ERROR != 0 {
                    q = q.add(4);
                }
                let mut name: &[u8] = &[];
                if common & ATTR_CMN_NAME != 0 {
                    let off: i32 = rd(q);
                    let nlen: u32 = rd(q.add(4));
                    name = std::slice::from_raw_parts(q.offset(off as isize), (nlen as usize).saturating_sub(1));
                    q = q.add(8);
                }
                let mut kind = 0u32;
                if common & ATTR_CMN_OBJTYPE != 0 {
                    kind = rd(q);
                    q = q.add(4);
                }
                let mut mtime = 0i64;
                if common & ATTR_CMN_MODTIME != 0 {
                    let sec: i64 = rd(q);
                    let nsec: i64 = rd(q.add(8));
                    mtime = sec.wrapping_mul(1_000_000_000).wrapping_add(nsec);
                    q = q.add(16);
                }
                let mut size = 0u64;
                if file & ATTR_FILE_DATALENGTH != 0 {
                    size = rd::<i64>(q) as u64;
                }
                if !name.is_empty() {
                    out.push(name, if kind == VDIR { F_DIR } else { 0 }, size, mtime);
                }
                p = p.add(len as usize);
            }
        }
    }
    unsafe { libc::close(fd) };
    res
}

// ---------- volumes ----------

fn cstr(a: &[c_char]) -> Vec<u8> {
    unsafe { CStr::from_ptr(a.as_ptr()) }.to_bytes().to_vec()
}

pub fn scan_root(_ix: &mut Index, _root: u32) -> bool {
    false
}

/// (roots to index with their file system type, every other mount point).
/// Hidden system volumes are left out: the startup disk's "/" already shows
/// the data volume's folders.
pub fn default_roots() -> (Vec<(Vec<u8>, String)>, HashSet<Vec<u8>>) {
    let mut roots = Vec::new();
    let mut skip = HashSet::new();
    let n = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    let mut v: Vec<libc::statfs> = vec![unsafe { std::mem::zeroed() }; n.max(0) as usize];
    let n = unsafe { libc::getfsstat(v.as_mut_ptr(), (v.len() * size_of::<libc::statfs>()) as i32, libc::MNT_NOWAIT) };
    for m in &v[..n.max(0) as usize] {
        let on = cstr(&m.f_mntonname);
        let fs = String::from_utf8_lossy(&cstr(&m.f_fstypename)).into_owned();
        let local = m.f_flags & libc::MNT_LOCAL as u32 != 0;
        let hidden = m.f_flags & libc::MNT_DONTBROWSE as u32 != 0;
        if on == b"/" || (local && !hidden && fs != "devfs" && fs != "autofs") {
            roots.push((on.clone(), fs));
        }
        if on != b"/" {
            skip.insert(on);
        }
    }
    (roots, skip)
}

pub fn fs_type(path: &[u8]) -> String {
    let Ok(c) = CString::new(path) else { return String::new() };
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statfs(c.as_ptr(), &mut s) } != 0 {
        return String::new();
    }
    String::from_utf8_lossy(&cstr(&s.f_fstypename)).into_owned()
}

// ---------- FSEvents ----------

#[repr(C)]
struct StreamContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

type Callback = extern "C" fn(*const c_void, *mut c_void, usize, *mut c_void, *const u32, *const u64);

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    static kCFTypeArrayCallBacks: c_void;
    fn CFStringCreateWithBytes(alloc: *const c_void, bytes: *const u8, len: isize, enc: u32, ext: u8) -> *const c_void;
    fn CFArrayCreate(alloc: *const c_void, values: *const *const c_void, n: isize, cb: *const c_void) -> *const c_void;
    fn CFRelease(obj: *const c_void);
    fn CFUUIDCreateString(alloc: *const c_void, uuid: *const c_void) -> *const c_void;
    fn CFStringGetCString(s: *const c_void, buf: *mut c_char, size: isize, enc: u32) -> u8;
    fn FSEventStreamCreate(
        alloc: *const c_void,
        cb: Callback,
        ctx: *const StreamContext,
        paths: *const c_void,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> *mut c_void;
    fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
    fn FSEventStreamStart(stream: *mut c_void) -> u8;
    fn FSEventStreamStop(stream: *mut c_void);
    fn FSEventStreamInvalidate(stream: *mut c_void);
    fn FSEventStreamRelease(stream: *mut c_void);
    fn FSEventsGetCurrentEventId() -> u64;
    fn FSEventsCopyUUIDForDevice(dev: i32) -> *const c_void;
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
}

const UTF8: u32 = 0x0800_0100;
const SINCE_NOW: u64 = u64::MAX;
const CREATE_NO_DEFER: u32 = 0x2;
const CREATE_FILE_EVENTS: u32 = 0x10;
const EV_MUST_SCAN_SUBDIRS: u32 = 0x1;
const EV_USER_DROPPED: u32 = 0x2;
const EV_KERNEL_DROPPED: u32 = 0x4;
const EV_IDS_WRAPPED: u32 = 0x8;
const EV_HISTORY_DONE: u32 = 0x10;

struct Event {
    path: Vec<u8>,
    flags: u32,
    id: u64,
}

extern "C" fn on_events(_s: *const c_void, info: *mut c_void, n: usize, paths: *mut c_void, flags: *const u32, ids: *const u64) {
    let tx = unsafe { &*(info as *const Sender<Vec<Event>>) };
    let paths = paths as *const *const c_char;
    let mut v = Vec::with_capacity(n);
    for i in 0..n {
        unsafe {
            v.push(Event { path: CStr::from_ptr(*paths.add(i)).to_bytes().to_vec(), flags: *flags.add(i), id: *ids.add(i) });
        }
    }
    let _ = tx.send(v);
}

/// Identity of a volume's change log. If it differs from the saved one, the
/// saved position means nothing and the folder-date check takes over.
fn log_uuid(path: &[u8]) -> String {
    use std::os::unix::fs::MetadataExt;
    let Ok(m) = std::fs::metadata(crate::walk::to_path(path)) else { return String::new() };
    unsafe {
        let u = FSEventsCopyUUIDForDevice(m.dev() as i32);
        if u.is_null() {
            return String::new();
        }
        let s = CFUUIDCreateString(std::ptr::null(), u);
        let mut buf = [0 as c_char; 64];
        CFStringGetCString(s, buf.as_mut_ptr(), 64, UTF8);
        CFRelease(s);
        CFRelease(u);
        String::from_utf8_lossy(CStr::from_ptr(buf.as_ptr()).to_bytes()).into_owned()
    }
}

/// Note the change log's position before the first read, so anything that
/// changes during the read is replayed afterwards.
pub fn mark_start(ix: &mut Index, root: u32) {
    let path = ix.t.name(root).to_vec();
    let r = ix.t.roots.iter_mut().find(|r| r.id == root).unwrap();
    r.cursor = unsafe { FSEventsGetCurrentEventId() };
    r.cursor_id = log_uuid(&path);
}

fn normalize(mut p: Vec<u8>) -> Vec<u8> {
    const DATA: &[u8] = b"/System/Volumes/Data/";
    if p.starts_with(DATA) {
        p.drain(..DATA.len() - 1);
    }
    while p.len() > 1 && p.last() == Some(&b'/') {
        p.pop();
    }
    p
}

/// Start watching every root in the index, replaying the change log from
/// the oldest position any of them holds. Returns the stream and the log's
/// position now.
fn open_stream(shared: &Shared, info: *mut Sender<Vec<Event>>, queue: *mut c_void) -> (*mut c_void, u64) {
    let g = shared.read().unwrap();
    let ix = &*g;
    let since = ix.t.roots.iter().map(|r| r.cursor).min().unwrap_or(SINCE_NOW);
    let start_id = unsafe { FSEventsGetCurrentEventId() };
    let stream = unsafe {
        let strs: Vec<*const c_void> = ix
            .t
            .roots
            .iter()
            .map(|r| {
                let p = ix.t.name(r.id);
                CFStringCreateWithBytes(std::ptr::null(), p.as_ptr(), p.len() as isize, UTF8, 0)
            })
            .collect();
        let arr = CFArrayCreate(std::ptr::null(), strs.as_ptr(), strs.len() as isize, &kCFTypeArrayCallBacks);
        let ctx = StreamContext {
            version: 0,
            info: info as *mut c_void,
            retain: std::ptr::null(),
            release: std::ptr::null(),
            copy_description: std::ptr::null(),
        };
        let s = FSEventStreamCreate(std::ptr::null(), on_events, &ctx, arr, since, 0.05, CREATE_NO_DEFER | CREATE_FILE_EVENTS);
        for x in strs {
            CFRelease(x);
        }
        CFRelease(arr);
        FSEventStreamSetDispatchQueue(s, queue);
        FSEventStreamStart(s);
        s
    };
    (stream, start_id)
}


fn close_stream(stream: *mut c_void) {
    unsafe {
        FSEventStreamStop(stream);
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
    }
}

/// Bring the table up to date from the change log. With `live`, keep going
/// and call `save` now and then; otherwise return once history is replayed.
/// `ignore` is a folder whose changes do not count (where the index file is).
pub fn catch_up(shared: &Shared, live: bool, ignore: &[u8], save: &mut dyn FnMut(&Shared)) {
    crate::walk::ensure_kids(shared);
    let mut g = shared.write().unwrap();
    let ix = &mut *g;
    let tk = Instant::now();
    ix.need_kids();
    if std::env::var_os("F4_VERBOSE").is_some() {
        eprintln!("folder lists built in {:.2?}", tk.elapsed());
    }
    let verbose = std::env::var_os("F4_VERBOSE").is_some();
    // Roots whose change log is unusable get the folder-date check (or, on
    // FAT and exFAT, a whole re-read). Searches go on meanwhile.
    let mut stale = Vec::new();
    for i in 0..ix.t.roots.len() {
        let r = ix.t.roots[i].clone();
        let uuid = log_uuid(ix.t.name(r.id));
        if r.cursor == 0 || uuid.is_empty() || uuid != r.cursor_id || crate::walk::dates_unreliable(&r.fs) {
            stale.push((i, uuid));
        }
    }
    let now = unsafe { FSEventsGetCurrentEventId() };
    for (i, uuid) in &stale {
        ix.t.roots[*i].cursor = now;
        ix.t.roots[*i].cursor_id = uuid.clone();
    }
    drop(g);
    let which: Vec<usize> = stale.iter().map(|(i, _)| *i).collect();
    if live {
        // A slow disk can take minutes to check or re-read. The live watch
        // of every disk starts now and does not wait for that (before Dec
        // 12, 2026 it did, and nothing new was found meanwhile). Changes
        // from here on are in the change log; a re-read disk is swapped in
        // and the watch is reopened to replay what happened during its read.
        let s2 = shared.clone();
        std::thread::spawn(move || {
            crate::walk::Tender::default().tend(&s2, &which, true, false);
        });
    } else {
        crate::walk::Tender::default().tend(shared, &which, true, false);
    }

    let (tx, rx) = channel::<Vec<Event>>();
    let info = Box::into_raw(Box::new(tx));
    let queue = unsafe { dispatch_queue_create(c"FreakyFastFileFinder".as_ptr(), std::ptr::null()) };
    let mut roots_gen = ROOTS_GEN.load(Ordering::Relaxed);
    let (mut stream, mut start_id) = open_stream(shared, info, queue);
    let mut dirty: HashSet<Vec<u8>> = HashSet::new();
    let mut rescans: Vec<Vec<u8>> = Vec::new();
    let mut last_id = 0u64;
    let mut history_done = false;
    let mut changed = false;
    let mut events = 0u64;
    let mut last_save = Instant::now();
    let t0 = Instant::now();
    loop {
        let got = rx.recv_timeout(Duration::from_millis(if live { 200 } else { 50 }));
        let quiet = got.is_err();
        if let Err(RecvTimeoutError::Disconnected) = got {
            break;
        }
        if crate::stopping() {
            break;
        }
        // A disk was plugged in and read: watch it too. Changes since each
        // disk's own position are replayed, so nothing is missed.
        let gen_now = ROOTS_GEN.load(Ordering::Relaxed);
        if live && gen_now != roots_gen {
            roots_gen = gen_now;
            close_stream(stream);
            (stream, start_id) = open_stream(shared, info, queue);
            history_done = false;
            changed = true;
        }
        for e in got.unwrap_or_default() {
            if e.flags & EV_HISTORY_DONE != 0 {
                history_done = true;
                continue;
            }
            last_id = last_id.max(e.id);
            let p = normalize(e.path);
            if !ignore.is_empty() && p.starts_with(ignore) {
                continue;
            }
            events += 1;
            if verbose {
                eprintln!("event {:#x} {}", e.flags, String::from_utf8_lossy(&p));
            }
            if e.flags & (EV_MUST_SCAN_SUBDIRS | EV_USER_DROPPED | EV_KERNEL_DROPPED | EV_IDS_WRAPPED) != 0 {
                rescans.push(p);
            } else {
                dirty.insert(p);
            }
        }
        // Apply when the stream goes quiet, or when a lot has piled up.
        if (quiet || dirty.len() > 20_000) && (!dirty.is_empty() || !rescans.is_empty()) {
            changed = true;
            // Whole trees first; they too are read with no lock held.
            let more = crate::walk::rescan_trees(shared, std::mem::take(&mut rescans));
            // Find the folders under the lock (quick), read them without it.
            let mut ids: Vec<u32> = {
                let mut g = shared.write().unwrap();
                let ix = &mut *g;
                ix.need_kids();
                // Many events share a folder; re-read each folder once.
                let mut parents: HashSet<Vec<u8>> = HashSet::new();
                for p in dirty.drain() {
                    if let Some(i) = p.iter().rposition(|&b| b == b'/') {
                        parents.insert(p[..i.max(1)].to_vec());
                    }
                }
                parents.iter().filter_map(|d| ix.lookup(d).map(|(id, _)| id)).collect()
            };
            ids.extend(more);
            let t1 = Instant::now();
            let n = crate::walk::refresh_dirs(shared, ids);
            if verbose {
                eprintln!("re-read {n} folders in {:.2?}", t1.elapsed());
            }
        }
        if history_done && quiet && (changed || !live) {
            let mut g = shared.write().unwrap();
            let ix = &mut *g;
            let cur = start_id.max(last_id);
            // Not if a disk joined a moment ago: its own position still
            // has to be replayed (the stream is reopened next time round).
            if ROOTS_GEN.load(Ordering::Relaxed) == roots_gen {
                for r in &mut ix.t.roots {
                    r.cursor = cur;
                }
            }
            if !live {
                eprintln!("replayed {} changes from the change log in {:.2?}", events, t0.elapsed());
                break;
            }
            if last_save.elapsed() > Duration::from_secs(10) {
                drop(g);
                save(shared);
                changed = false;
                last_save = Instant::now();
            }
        }
    }
    close_stream(stream);
    unsafe { drop(Box::from_raw(info)) };
}
