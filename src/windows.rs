//! Windows: on NTFS the master file table ($MFT) is read raw for the first
//! read and the USN change journal is replayed to catch up. Other file
//! systems (exFAT, FAT, network) get FindFirstFileExW folder reads and the
//! folder-date check (or a full re-read where folder dates do not move).

use crate::table::{F_DIR, NO_PARENT};
use crate::walk::{Index, Listing, Shared};
use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::fs::File;
use std::io;
use std::os::windows::fs::FileExt;
use std::os::windows::io::AsRawHandle;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindFirstVolumeW, FindNextFileW,
    FindNextVolumeW, FindVolumeClose, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW, GetVolumePathNameW,
    GetVolumePathNamesForVolumeNameW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT,
    FIND_FIRST_EX_LARGE_FETCH, WIN32_FIND_DATAW,
};
use windows_sys::Win32::System::Console::{SetConsoleCtrlHandler, CTRL_CLOSE_EVENT};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    FSCTL_GET_NTFS_FILE_RECORD, FSCTL_GET_NTFS_VOLUME_DATA, FSCTL_QUERY_USN_JOURNAL, FSCTL_READ_USN_JOURNAL,
    NTFS_VOLUME_DATA_BUFFER, READ_USN_JOURNAL_DATA_V1, USN_JOURNAL_DATA_V0,
};
use windows_sys::Win32::System::WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE};

// ---------- small helpers ----------

fn wide(s: &[u8]) -> Vec<u16> {
    String::from_utf8_lossy(s).encode_utf16().chain(Some(0)).collect()
}

fn from_wide(w: &[u16]) -> String {
    let n = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..n])
}

/// UTF-16 (as little-endian bytes, the way NTFS stores names) to UTF-8.
fn utf16_to_utf8(b: &[u8], out: &mut Vec<u8>) {
    if b.chunks_exact(2).all(|c| c[1] == 0 && c[0] < 0x80) {
        out.extend(b.iter().step_by(2));
        return;
    }
    let it = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]]));
    let mut buf = [0u8; 4];
    for ch in char::decode_utf16(it) {
        out.extend_from_slice(ch.unwrap_or('\u{FFFD}').encode_utf8(&mut buf).as_bytes());
    }
}

/// Windows time (100 ns steps since 1601) to nanoseconds since 1970.
fn filetime_ns(t: u64) -> i64 {
    (t as i64).wrapping_sub(116_444_736_000_000_000).wrapping_mul(100)
}

fn u16_at(b: &[u8], o: usize) -> u16 {
    b.get(o..o + 2).map_or(0, |s| u16::from_le_bytes([s[0], s[1]]))
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    b.get(o..o + 4).map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap()))
}

fn u64_at(b: &[u8], o: usize) -> u64 {
    b.get(o..o + 8).map_or(0, |s| u64::from_le_bytes(s.try_into().unwrap()))
}

fn verbose() -> bool {
    std::env::var_os("F4_VERBOSE").is_some()
}

/// A reparse point that stands for another name (junction, symbolic link):
/// listed, but never entered, like a symbolic link on Unix.
fn is_name_link(tag: u32) -> bool {
    tag & 0x2000_0000 != 0
}

// ---------- folder reads (any file system) ----------

/// One call returns names, kinds, sizes and dates for a whole buffer of
/// entries; "basic" skips the short DOS names and "large fetch" asks for
/// bigger batches.
pub fn list_dir(path: &[u8], out: &mut Listing) -> io::Result<()> {
    let mut p = String::from_utf8_lossy(path).into_owned();
    if !p.ends_with('\\') {
        p.push('\\');
    }
    p.push('*');
    if p.len() > 240 && !p.starts_with(r"\\") {
        p.insert_str(0, r"\\?\");
    }
    let w: Vec<u16> = p.encode_utf16().chain(Some(0)).collect();
    let mut d = WIN32_FIND_DATAW::default();
    let h = unsafe {
        FindFirstFileExW(
            w.as_ptr(),
            FindExInfoBasic,
            &mut d as *mut _ as *mut c_void,
            FindExSearchNameMatch,
            std::ptr::null(),
            FIND_FIRST_EX_LARGE_FETCH,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        let e = io::Error::last_os_error();
        // An empty drive has no "." entry, so nothing at all matches.
        return if e.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) { Ok(()) } else { Err(e) };
    }
    let mut name = Vec::new();
    loop {
        let n = d.cFileName.iter().position(|&c| c == 0).unwrap_or(d.cFileName.len());
        let nm = &d.cFileName[..n];
        if nm != [46] && nm != [46, 46] {
            name.clear();
            for ch in char::decode_utf16(nm.iter().copied()) {
                let mut b = [0u8; 4];
                name.extend_from_slice(ch.unwrap_or('\u{FFFD}').encode_utf8(&mut b).as_bytes());
            }
            let link = d.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && is_name_link(d.dwReserved0);
            let dir = d.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 && !link;
            let size = if d.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0 {
                0
            } else {
                ((d.nFileSizeHigh as u64) << 32) | d.nFileSizeLow as u64
            };
            let ft = ((d.ftLastWriteTime.dwHighDateTime as u64) << 32) | d.ftLastWriteTime.dwLowDateTime as u64;
            out.push(&name, if dir { F_DIR } else { 0 }, size, filetime_ns(ft));
        }
        if unsafe { FindNextFileW(h, &mut d) } == 0 {
            break;
        }
    }
    unsafe { FindClose(h) };
    Ok(())
}

// ---------- volumes ----------

fn volume_fs(root: &[u16]) -> String {
    let mut fs = [0u16; 64];
    let ok = unsafe {
        GetVolumeInformationW(
            root.as_ptr(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    };
    if ok == 0 { String::new() } else { from_wide(&fs) }
}

/// (roots to index with their file system type, every other mount point).
/// Roots are the fixed and removable drives; a volume mounted in a folder
/// (rather than on a drive letter) goes in the skip set.
pub fn default_roots() -> (Vec<(Vec<u8>, String)>, HashSet<Vec<u8>>) {
    let mut roots = Vec::new();
    let mut skip = HashSet::new();
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u8 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let p = format!("{}:\\", (b'A' + i) as char);
        let w = wide(p.as_bytes());
        let kind = unsafe { GetDriveTypeW(w.as_ptr()) };
        if kind != DRIVE_FIXED && kind != DRIVE_REMOVABLE {
            continue;
        }
        let fs = volume_fs(&w);
        if !fs.is_empty() {
            roots.push((p.into_bytes(), fs));
        }
    }
    let mut name = [0u16; 512];
    let h = unsafe { FindFirstVolumeW(name.as_mut_ptr(), name.len() as u32) };
    if h != INVALID_HANDLE_VALUE {
        loop {
            let mut paths = vec![0u16; 4096];
            let mut len = 0u32;
            if unsafe { GetVolumePathNamesForVolumeNameW(name.as_ptr(), paths.as_mut_ptr(), paths.len() as u32, &mut len) } != 0 {
                for p in paths.split(|&c| c == 0).filter(|p| !p.is_empty()) {
                    let s = String::from_utf16_lossy(p);
                    if s.len() > 3 {
                        skip.insert(s.trim_end_matches('\\').as_bytes().to_vec());
                    }
                }
            }
            if unsafe { FindNextVolumeW(h, name.as_mut_ptr(), name.len() as u32) } == 0 {
                break;
            }
        }
        unsafe { FindVolumeClose(h) };
    }
    (roots, skip)
}

fn strip_verbatim(path: &[u8]) -> &[u8] {
    path.strip_prefix(br"\\?\").unwrap_or(path)
}

pub fn fs_type(path: &[u8]) -> String {
    let w = wide(strip_verbatim(path));
    let mut vol = [0u16; 1024];
    if unsafe { GetVolumePathNameW(w.as_ptr(), vol.as_mut_ptr(), vol.len() as u32) } == 0 {
        return String::new();
    }
    volume_fs(&vol)
}

/// The raw volume (`\\.\C:`) behind a drive root such as `C:\`. Needs an
/// administrator; None otherwise, or when the root is not a whole drive.
fn open_volume(root: &[u8]) -> Option<File> {
    let root = strip_verbatim(root);
    if root.len() != 3 || root[1] != b':' || root[2] != b'\\' || !root[0].is_ascii_alphabetic() {
        return None;
    }
    std::fs::OpenOptions::new().read(true).open(format!(r"\\.\{}:", root[0] as char)).ok()
}

fn ioctl(f: &File, code: u32, inp: &[u8], out: &mut [u8]) -> io::Result<usize> {
    let mut got = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            f.as_raw_handle() as _,
            code,
            inp.as_ptr() as *const c_void,
            inp.len() as u32,
            out.as_mut_ptr() as *mut c_void,
            out.len() as u32,
            &mut got,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(got as usize) }
}

fn as_bytes_mut<T>(v: &mut T) -> &mut [u8] {
    unsafe { std::slice::from_raw_parts_mut(v as *mut T as *mut u8, size_of::<T>()) }
}

fn as_bytes<T>(v: &T) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v as *const T as *const u8, size_of::<T>()) }
}

struct VolData {
    cluster: u64,
    rec: usize,
    mft_lcn: u64,
    mft_valid: u64,
}

fn volume_data(f: &File) -> Option<VolData> {
    let mut d: NTFS_VOLUME_DATA_BUFFER = unsafe { std::mem::zeroed() };
    ioctl(f, FSCTL_GET_NTFS_VOLUME_DATA, &[], as_bytes_mut(&mut d)).ok()?;
    let v = VolData {
        cluster: d.BytesPerCluster as u64,
        rec: d.BytesPerFileRecordSegment as usize,
        mft_lcn: d.MftStartLcn as u64,
        mft_valid: d.MftValidDataLength as u64,
    };
    (v.cluster >= 512 && v.rec >= 512 && v.rec <= 65536).then_some(v)
}

/// Read `len` bytes at `off` from a raw volume. Reads there must start and
/// end on sector boundaries, so read the enclosing 4 KB-aligned range.
fn read_raw(f: &File, off: u64, len: usize) -> io::Result<Vec<u8>> {
    let a = off & !4095;
    let end = (off + len as u64 + 4095) & !4095;
    let mut buf = AlignedBuf::new((end - a) as usize);
    read_full(f, a, buf.bytes())?;
    let s = (off - a) as usize;
    Ok(buf.bytes()[s..s + len].to_vec())
}

fn read_full(f: &File, mut off: u64, mut buf: &mut [u8]) -> io::Result<()> {
    while !buf.is_empty() {
        let n = f.seek_read(buf, off)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        off += n as u64;
        buf = &mut buf[n..];
    }
    Ok(())
}

/// A buffer starting on a 4 KB boundary, as raw volume reads want.
struct AlignedBuf {
    v: Vec<u8>,
    start: usize,
    len: usize,
}

impl AlignedBuf {
    fn new(len: usize) -> AlignedBuf {
        let v = vec![0u8; len + 4096];
        let start = (4096 - (v.as_ptr() as usize & 4095)) & 4095;
        AlignedBuf { v, start, len }
    }

    fn bytes(&mut self) -> &mut [u8] {
        &mut self.v[self.start..self.start + self.len]
    }
}

// ---------- MFT records ----------

const MASK: u64 = 0xFFFF_FFFF_FFFF;
const ROOT_REC: u64 = 5;
/// Records below 16 are the file system's own files ($MFT, $Bitmap, $Extend
/// and so on), which Explorer and `dir` do not show either. Everything in
/// $Extend hangs off record 11, so it is left out with it.
const FIRST_USER_REC: u64 = 16;

/// Undo the "update sequence" protection: the last two bytes of every
/// 512-byte stretch of a record were swapped for a check value when written.
/// Returns false for a torn or empty record.
fn fixup(rec: &mut [u8]) -> bool {
    if rec.len() < 48 || &rec[0..4] != b"FILE" {
        return false;
    }
    let uo = u16_at(rec, 4) as usize;
    let un = u16_at(rec, 6) as usize;
    if un < 2 || uo + un * 2 > rec.len() || rec.len() % (un - 1) != 0 {
        return false;
    }
    let stride = rec.len() / (un - 1);
    let check = [rec[uo], rec[uo + 1]];
    for i in 1..un {
        let end = i * stride - 2;
        if rec[end..end + 2] != check {
            return false;
        }
    }
    for i in 1..un {
        let end = i * stride - 2;
        rec[end] = rec[uo + 2 * i];
        rec[end + 1] = rec[uo + 2 * i + 1];
    }
    true
}

struct Head {
    in_use: bool,
    dir: bool,
    seq: u16,
    base: u64,
}

fn head(rec: &[u8]) -> Option<Head> {
    if rec.len() < 48 || &rec[0..4] != b"FILE" {
        return None;
    }
    let flags = u16_at(rec, 0x16);
    Some(Head { in_use: flags & 1 != 0, dir: flags & 2 != 0, seq: u16_at(rec, 0x10), base: u64_at(rec, 0x20) })
}

#[derive(Default)]
struct Attrs {
    mtime: i64,
    size: Option<u64>,
    /// Reparse tag from $REPARSE_POINT, or failing that from $FILE_NAME.
    tag: u32,
    /// Where the $ATTRIBUTE_LIST attribute sits in the record, if there is one.
    list: Option<(usize, usize)>,
}

/// Walk the attributes of one fixed-up record. `name` gets (parent file
/// reference, name space, name as UTF-16 bytes) for every $FILE_NAME.
fn walk_attrs<'a>(rec: &'a [u8], a: &mut Attrs, mut name: impl FnMut(u64, u8, &'a [u8])) {
    let used = (u32_at(rec, 0x18) as usize).min(rec.len());
    let mut o = u16_at(rec, 0x14) as usize;
    while o + 16 <= used {
        let ty = u32_at(rec, o);
        if ty == 0xFFFF_FFFF {
            break;
        }
        let len = u32_at(rec, o + 4) as usize;
        if len < 16 || o + len > used {
            break;
        }
        let at = &rec[o..o + len];
        let resident = at[8] == 0;
        let named = at[9] != 0;
        let value: &[u8] = if resident {
            let vl = u32_at(at, 0x10) as usize;
            let vo = u16_at(at, 0x14) as usize;
            at.get(vo..vo + vl).unwrap_or(&[])
        } else {
            &[]
        };
        match ty {
            0x10 if value.len() >= 0x10 => a.mtime = filetime_ns(u64_at(value, 0x08)),
            0x20 => a.list = Some((o, o + len)),
            0x30 if value.len() >= 0x42 => {
                let n = value[0x40] as usize;
                if let Some(nm) = value.get(0x42..0x42 + 2 * n) {
                    if a.tag == 0 && u32_at(value, 0x38) & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                        a.tag = u32_at(value, 0x3C);
                    }
                    name(u64_at(value, 0), value[0x41], nm);
                }
            }
            0x80 if !named => {
                if resident {
                    a.size = Some(value.len() as u64);
                } else if u64_at(at, 0x10) == 0 && at.len() >= 0x38 {
                    a.size = Some(u64_at(at, 0x30));
                }
            }
            0xC0 if value.len() >= 4 => a.tag = u32_at(value, 0),
            _ => {}
        }
        o += len;
    }
}

/// Data runs of a non-resident attribute: (first cluster in the stream,
/// first cluster on disk or -1 for a hole, cluster count).
fn data_runs(at: &[u8]) -> Vec<(u64, i64, u64)> {
    let mut out = Vec::new();
    let mut o = u16_at(at, 0x20) as usize;
    let mut vcn = u64_at(at, 0x10);
    let mut lcn = 0i64;
    while o < at.len() {
        let h = at[o];
        if h == 0 {
            break;
        }
        let (ln, lo) = ((h & 0xF) as usize, (h >> 4) as usize);
        o += 1;
        if ln == 0 || ln > 8 || lo > 8 || o + ln + lo > at.len() {
            break;
        }
        let mut len = 0u64;
        for i in 0..ln {
            len |= (at[o + i] as u64) << (8 * i);
        }
        o += ln;
        if lo == 0 {
            out.push((vcn, -1, len));
        } else {
            let mut d = 0i64;
            for i in 0..lo {
                d |= (at[o + i] as i64) << (8 * i);
            }
            let shift = 64 - 8 * lo as u32;
            d = (d << shift) >> shift;
            lcn += d;
            out.push((vcn, lcn, len));
        }
        o += lo;
        vcn += len;
    }
    out
}

/// Byte ranges on disk for a byte range of a stream with these runs; holes
/// come back as None.
fn map_range(runs: &[(u64, i64, u64)], cluster: u64, mut off: u64, mut len: u64, mut f: impl FnMut(Option<u64>, u64)) {
    for &(vcn, lcn, n) in runs {
        let (s, e) = (vcn * cluster, (vcn + n) * cluster);
        if len == 0 {
            break;
        }
        if off >= e || off < s {
            continue;
        }
        let take = (e - off).min(len);
        f(if lcn < 0 { None } else { Some(lcn as u64 * cluster + (off - s)) }, take);
        off += take;
        len -= take;
    }
}

/// Where the $MFT itself lies on disk, and its bitmap of records in use. A
/// big or old volume's $MFT is in pieces, and on a very fragmented one its
/// list of pieces continues in other records (found through its attribute
/// list).
fn mft_map(vol: &File, vd: &VolData) -> Option<(Vec<(u64, i64, u64)>, Option<Vec<u8>>)> {
    let mut rec0 = read_raw(vol, vd.mft_lcn * vd.cluster, vd.rec).ok()?;
    if !fixup(&mut rec0) {
        return None;
    }
    let mut runs = Vec::new();
    let mut list = None;
    let mut bitmap = None;
    collect_data_runs(&rec0, &mut runs, &mut list, &mut bitmap);
    if let Some((s, e)) = list {
        let at = &rec0[s..e];
        let value = if at[8] == 0 {
            let vo = u16_at(at, 0x14) as usize;
            at.get(vo..vo + u32_at(at, 0x10) as usize).unwrap_or(&[]).to_vec()
        } else {
            read_stream(vol, &data_runs(at), vd.cluster, u64_at(at, 0x30))?
        };
        let mut more = list_records(&value, 0, Some(0x80));
        more.extend(list_records(&value, 0, Some(0xB0)));
        more.dedup();
        for r in more {
            let mut ext = vec![0u8; vd.rec];
            let mut ok = true;
            let mut pos = 0usize;
            map_range(&runs, vd.cluster, r * vd.rec as u64, vd.rec as u64, |disk, n| {
                match disk.and_then(|d| read_raw(vol, d, n as usize).ok()) {
                    Some(b) => ext[pos..pos + n as usize].copy_from_slice(&b),
                    None => ok = false,
                }
                pos += n as usize;
            });
            if ok && fixup(&mut ext) {
                collect_data_runs(&ext, &mut runs, &mut None, &mut bitmap);
            }
        }
        runs.sort_by_key(|r| r.0);
    }
    if runs.is_empty() {
        return None;
    }
    // The bitmap: one bit per record, set when the record is in use.
    let bits = bitmap.and_then(|at: Vec<u8>| {
        if at[8] == 0 {
            let vo = u16_at(&at, 0x14) as usize;
            at.get(vo..vo + u32_at(&at, 0x10) as usize).map(|v| v.to_vec())
        } else {
            read_stream(vol, &data_runs(&at), vd.cluster, u64_at(&at, 0x30))
        }
    });
    Some((runs, bits))
}

fn collect_data_runs(
    rec: &[u8],
    runs: &mut Vec<(u64, i64, u64)>,
    list: &mut Option<(usize, usize)>,
    bitmap: &mut Option<Vec<u8>>,
) {
    let used = (u32_at(rec, 0x18) as usize).min(rec.len());
    let mut o = u16_at(rec, 0x14) as usize;
    while o + 16 <= used {
        let ty = u32_at(rec, o);
        let len = u32_at(rec, o + 4) as usize;
        if ty == 0xFFFF_FFFF || len < 16 || o + len > used {
            break;
        }
        let at = &rec[o..o + len];
        if ty == 0x80 && at[8] != 0 && at[9] == 0 {
            runs.extend(data_runs(at));
        }
        if ty == 0x20 {
            *list = Some((o, o + len));
        }
        if ty == 0xB0 && at[9] == 0 && (at[8] == 0 || u64_at(at, 0x10) == 0) {
            *bitmap = Some(at.to_vec());
        }
        o += len;
    }
}

fn read_stream(vol: &File, runs: &[(u64, i64, u64)], cluster: u64, size: u64) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(size as usize);
    let mut ok = true;
    map_range(runs, cluster, 0, size, |disk, n| match disk {
        Some(d) => match read_raw(vol, d, n as usize) {
            Ok(b) => out.extend_from_slice(&b),
            Err(_) => ok = false,
        },
        None => out.resize(out.len() + n as usize, 0),
    });
    (ok && out.len() as u64 == size).then_some(out)
}

/// Record numbers an attribute list points to, other than `own`; only for
/// attribute type `only` when given.
fn list_records(list: &[u8], own: u64, only: Option<u32>) -> Vec<u64> {
    let mut out = Vec::new();
    let mut o = 0usize;
    while o + 0x1A <= list.len() {
        let len = u16_at(list, o + 4) as usize;
        if len < 0x1A {
            break;
        }
        let r = u64_at(list, o + 0x10) & MASK;
        if r != own && only.is_none_or(|t| t == u32_at(list, o)) && !out.contains(&r) {
            out.push(r);
        }
        o += len;
    }
    out
}

// ---------- first read: the whole $MFT ----------

const R_USE: u8 = 1;
const R_DIR: u8 = 2;
const R_LINK: u8 = 4;

#[derive(Clone, Copy, Default)]
struct RecInfo {
    mtime: i64,
    size: u64,
    seq: u16,
    flags: u8,
}

/// One name of a file: (file, its sequence number, parent folder, name).
struct Link {
    owner: u32,
    owner_seq: u16,
    parent: u64,
    start: u32,
    end: u32,
}

#[derive(Default)]
struct ChunkOut {
    /// Record number of the first record in `info`.
    first: u64,
    info: Vec<RecInfo>,
    links: Vec<Link>,
    names: Vec<u8>,
    /// From extension records: (base record, its sequence number, size, reparse tag).
    ext: Vec<(u32, u16, Option<u64>, u32)>,
}

fn parse_chunk(buf: &mut [u8], rs: usize, first: u64, out: &mut ChunkOut) {
    for (k, rec) in buf.chunks_exact_mut(rs).enumerate() {
        let recno = first + k as u64;
        let mut info = RecInfo::default();
        if fixup(rec) {
            let rec = &*rec;
            if let Some(h) = head(rec).filter(|h| h.in_use) {
                let (owner, oseq) =
                    if h.base == 0 { (recno as u32, h.seq) } else { ((h.base & MASK) as u32, (h.base >> 48) as u16) };
                let mut a = Attrs::default();
                let (links, names) = (&mut out.links, &mut out.names);
                walk_attrs(rec, &mut a, |parent, ns, nm| {
                    // Name space 2 is the short DOS name beside a long one.
                    if ns != 2 {
                        let start = names.len() as u32;
                        utf16_to_utf8(nm, names);
                        links.push(Link { owner, owner_seq: oseq, parent, start, end: names.len() as u32 });
                    }
                });
                if h.base == 0 {
                    let mut flags = R_USE;
                    if h.dir {
                        flags |= R_DIR;
                    }
                    if is_name_link(a.tag) {
                        flags |= R_LINK;
                    }
                    info = RecInfo { mtime: a.mtime, size: a.size.unwrap_or(0), seq: h.seq, flags };
                } else if a.size.is_some() || a.tag != 0 {
                    out.ext.push((owner, oseq, a.size, a.tag));
                }
            }
        }
        out.info.push(info);
    }
}

/// Read the $MFT: only the stretches its bitmap marks as in use, in big
/// pieces, by a few threads each with its own volume handle. More threads
/// do not help: the raw volume gives about 500 MB/s however it is asked.
fn read_mft(root: &[u8], vol: &File, vd: &VolData) -> Option<(u64, Vec<ChunkOut>)> {
    use rayon::prelude::*;
    let (runs, bits) = mft_map(vol, vd)?;
    let rs = vd.rec as u64;
    let stream_len = runs.iter().map(|r| (r.0 + r.2) * vd.cluster).max().unwrap_or(0);
    let nrec = vd.mft_valid.min(stream_len) / rs;
    let used = |r: u64| bits.as_ref().is_none_or(|b| b.get((r / 8) as usize).is_none_or(|x| x >> (r % 8) & 1 != 0));
    // Stretches of records in use; a gap under 1 MB is read through.
    let gap = (1 << 20) / rs;
    let most = (16 << 20) / rs;
    let mut pieces: Vec<(u64, u64)> = Vec::new();
    let mut r = 0;
    while r < nrec {
        if !used(r) {
            r += 1;
            continue;
        }
        let start = r;
        let mut last = r;
        while r < nrec && r - last <= gap {
            if used(r) {
                last = r;
            }
            r += 1;
        }
        let mut s = start;
        while s <= last {
            let e = (s + most).min(last + 1);
            pieces.push((s, e));
            s = e;
        }
    }
    let pool = rayon::ThreadPoolBuilder::new().num_threads(3).build().ok()?;
    let t0 = Instant::now();
    let out: Vec<Option<ChunkOut>> = pool.install(|| {
        pieces
            .par_iter()
            .map_init(
                || open_volume(root),
                |h, &(s, e)| {
                    let h = h.as_ref()?;
                    let len = (e - s) * rs;
                    let mut buf = AlignedBuf::new(len as usize);
                    let b = buf.bytes();
                    let mut pos = 0usize;
                    let mut ok = true;
                    map_range(&runs, vd.cluster, s * rs, len, |disk, n| {
                        let piece = &mut b[pos..pos + n as usize];
                        match disk {
                            Some(d) => ok &= read_full(h, d, piece).is_ok(),
                            None => piece.fill(0),
                        }
                        pos += n as usize;
                    });
                    if !ok {
                        return None;
                    }
                    let mut c = ChunkOut { first: s, ..Default::default() };
                    c.info.reserve((e - s) as usize);
                    parse_chunk(b, vd.rec, s, &mut c);
                    Some(c)
                },
            )
            .collect()
    });
    if verbose() {
        let read: u64 = pieces.iter().map(|p| p.1 - p.0).sum();
        eprintln!(
            "$MFT: {} records, {} read ({} MB) in {} pieces, {:.2?}",
            nrec, read, read * rs >> 20, pieces.len(), t0.elapsed()
        );
    }
    Some((nrec, out.into_iter().collect::<Option<Vec<_>>>()?))
}

/// Turn the parsed records into table entries, top-down from the root
/// folder so that every parent comes before its children.
fn build(ix: &mut Index, root: u32, n: usize, chunks: Vec<ChunkOut>) {
    let mut info = vec![RecInfo::default(); n];
    let mut links = Vec::with_capacity(chunks.iter().map(|c| c.links.len()).sum());
    let mut names = Vec::with_capacity(chunks.iter().map(|c| c.names.len()).sum());
    let mut ext = Vec::new();
    for c in chunks {
        let base = names.len() as u32;
        names.extend_from_slice(&c.names);
        links.extend(c.links.into_iter().map(|l| Link { start: l.start + base, end: l.end + base, ..l }));
        let f = c.first as usize;
        if let Some(dst) = info.get_mut(f..f + c.info.len()) {
            dst.copy_from_slice(&c.info);
        }
        ext.extend(c.ext);
    }
    if n <= ROOT_REC as usize || info[ROOT_REC as usize].flags & R_USE == 0 {
        return;
    }
    for (b, seq, size, tag) in ext {
        if let Some(r) = info.get_mut(b as usize).filter(|r| r.flags & R_USE != 0 && r.seq == seq) {
            if let Some(s) = size {
                r.size = s;
            }
            if is_name_link(tag) {
                r.flags |= R_LINK;
            }
        }
    }
    // Names grouped by parent folder (counting sort), dropping names of
    // deleted or reused records and of the system's own files.
    let valid = |l: &Link| {
        let (o, p) = (l.owner as usize, (l.parent & MASK) as usize);
        l.owner as u64 >= FIRST_USER_REC
            && info[o].flags & R_USE != 0
            && info[o].seq == l.owner_seq
            && p < n
            && info[p].flags & (R_USE | R_DIR) == R_USE | R_DIR
            && info[p].seq == (l.parent >> 48) as u16
    };
    let mut start = vec![0u32; n + 1];
    for l in links.iter().filter(|l| valid(l)) {
        start[(l.parent & MASK) as usize + 1] += 1;
    }
    for i in 0..n {
        start[i + 1] += start[i];
    }
    let mut fill = start.clone();
    let mut order = vec![0u32; start[n] as usize];
    for (i, l) in links.iter().enumerate().filter(|(_, l)| valid(l)) {
        let p = (l.parent & MASK) as usize;
        order[fill[p] as usize] = i as u32;
        fill[p] += 1;
    }
    let kids_of = |r: usize| &order[start[r] as usize..start[r + 1] as usize];

    let t = &mut ix.t;
    let total = order.len();
    t.names.reserve(names.len() + total);
    t.lower.reserve(names.len() + total);
    t.off.reserve(total);
    t.parent.reserve(total);
    t.flags.reserve(total);
    t.size.reserve(total);
    t.mtime.reserve(total);
    t.key.reserve(total);
    let r5 = info[ROOT_REC as usize];
    t.key[root as usize] = ROOT_REC | (r5.seq as u64) << 48;
    let mut seen = vec![false; n];
    seen[ROOT_REC as usize] = true;
    let mut stack: Vec<(u32, u32)> = kids_of(ROOT_REC as usize).iter().rev().map(|&l| (l, root)).collect();
    while let Some((li, pe)) = stack.pop() {
        let l = &links[li as usize];
        let o = l.owner as usize;
        let r = info[o];
        let dir = r.flags & R_DIR != 0 && r.flags & R_LINK == 0;
        let id = t.push(pe, &names[l.start as usize..l.end as usize], if dir { F_DIR } else { 0 }, if dir { 0 } else { r.size }, r.mtime);
        t.key[id as usize] = o as u64 | (r.seq as u64) << 48;
        if dir && !seen[o] {
            seen[o] = true;
            stack.extend(kids_of(o).iter().rev().map(|&k| (k, id)));
        }
    }
}

/// First read of a whole NTFS drive straight from its $MFT: about 1 KB per
/// file read in big sequential pieces, instead of one call per folder.
pub fn scan_root(ix: &mut Index, root: u32) -> bool {
    if ix.t.parent[root as usize] != NO_PARENT {
        return false;
    }
    let path = ix.t.name(root).to_vec();
    let Some(vol) = open_volume(&path) else { return false };
    let Some(vd) = volume_data(&vol) else { return false };
    let t0 = Instant::now();
    let Some((n, chunks)) = read_mft(&path, &vol, &vd) else { return false };
    let t1 = Instant::now();
    let before = ix.t.len();
    build(ix, root, n as usize, chunks);
    ix.kids = None;
    if verbose() {
        eprintln!(
            "{}: $MFT {} MB read and parsed in {:.2?}, {} entries built in {:.2?}",
            String::from_utf8_lossy(&path),
            vd.mft_valid >> 20,
            t1 - t0,
            ix.t.len() - before,
            t1.elapsed()
        );
    }
    true
}

// ---------- the USN change journal ----------

struct Journal {
    id: u64,
    first: i64,
    next: i64,
}

fn query_journal(vol: &File) -> Option<Journal> {
    let mut j: USN_JOURNAL_DATA_V0 = unsafe { std::mem::zeroed() };
    ioctl(vol, FSCTL_QUERY_USN_JOURNAL, &[], as_bytes_mut(&mut j)).ok()?;
    Some(Journal { id: j.UsnJournalID, first: j.FirstUsn, next: j.NextUsn })
}

fn is_ntfs_root(ix: &Index, root: u32, fs: &str) -> bool {
    fs.eq_ignore_ascii_case("NTFS") && ix.t.parent[root as usize] == NO_PARENT
}

/// Note the journal's position before the first read, so anything that
/// changes during the read is replayed afterwards.
pub fn mark_start(ix: &mut Index, root: u32) {
    let path = ix.t.name(root).to_vec();
    let i = ix.t.roots.iter().position(|r| r.id == root).unwrap();
    if !is_ntfs_root(ix, root, &ix.t.roots[i].fs.clone()) {
        return;
    }
    if let Some(j) = open_volume(&path).as_ref().and_then(query_journal) {
        ix.t.roots[i].cursor = j.next as u64;
        ix.t.roots[i].cursor_id = format!("{:016x}", j.id);
    }
}

/// What one file is now, read through the file system (so it is current,
/// unlike a raw read that may miss what is still in the system's memory).
struct FileNow {
    seq: u16,
    dir: bool,
    size: u64,
    mtime: i64,
    names: Vec<(u64, Vec<u8>)>,
}

fn get_record(vol: &File, recno: u64, rs: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; 12 + rs];
    ioctl(vol, FSCTL_GET_NTFS_FILE_RECORD, &(recno as i64).to_le_bytes(), &mut out).ok()?;
    // A record not in use comes back as the nearest lower one that is.
    if u64_at(&out, 0) & MASK != recno {
        return None;
    }
    let len = (u32_at(&out, 8) as usize).min(rs);
    let mut rec = out[12..12 + len].to_vec();
    // The record may or may not have its update sequence applied already.
    // It comes back with the update sequence already undone (measured); the
    // check in fixup leaves such a record alone.
    let _ = fixup(&mut rec);
    Some(rec)
}

fn file_now(vol: &File, recno: u64, rs: usize, cluster: u64) -> Option<FileNow> {
    let rec = get_record(vol, recno, rs)?;
    let h = head(&rec)?;
    if !h.in_use || h.base != 0 {
        return None;
    }
    let mut a = Attrs::default();
    let mut names = Vec::new();
    let mut add = |p: u64, ns: u8, nm: &[u8]| {
        if ns != 2 {
            let mut v = Vec::with_capacity(nm.len() / 2);
            utf16_to_utf8(nm, &mut v);
            names.push((p, v));
        }
    };
    walk_attrs(&rec, &mut a, &mut add);
    if let Some((s, e)) = a.list {
        let at = &rec[s..e];
        let value = if at[8] == 0 {
            let vo = u16_at(at, 0x14) as usize;
            at.get(vo..vo + u32_at(at, 0x10) as usize).unwrap_or(&[]).to_vec()
        } else {
            read_stream(vol, &data_runs(at), cluster, u64_at(at, 0x30)).unwrap_or_default()
        };
        for r in list_records(&value, recno, None) {
            let Some(er) = get_record(vol, r, rs) else { continue };
            if head(&er).is_some_and(|eh| eh.in_use && eh.base & MASK == recno) {
                walk_attrs(&er, &mut a, &mut add);
            }
        }
    }
    let link = is_name_link(a.tag);
    let dir = h.dir && !link;
    Some(FileNow { seq: h.seq, dir, size: if h.dir { 0 } else { a.size.unwrap_or(0) }, mtime: a.mtime, names })
}

/// File reference number to table entries. Most files have one entry; a
/// file with several hard links has one per name.
#[derive(Default)]
struct KeyMap {
    one: HashMap<u64, u32>,
    more: HashMap<u64, Vec<u32>>,
}

impl KeyMap {
    fn add(&mut self, k: u64, id: u32) {
        if let Some(&old) = self.one.get(&k) {
            if old != id {
                let v = self.more.entry(k).or_default();
                if !v.contains(&id) {
                    v.push(id);
                }
            }
        } else {
            self.one.insert(k, id);
        }
    }

    /// Live entries for a key (dead ones are skipped, not removed).
    fn get(&self, ix: &Index, k: u64) -> Vec<u32> {
        let mut v: Vec<u32> = self.one.get(&k).copied().into_iter().collect();
        if let Some(m) = self.more.get(&k) {
            v.extend_from_slice(m);
        }
        v.retain(|&id| !ix.t.is_dead(id) && ix.t.key[id as usize] == k);
        v
    }
}

/// One NTFS drive being followed through its journal.
struct Vol {
    root_ix: usize,
    file: File,
    journal: u64,
    rec: usize,
    cluster: u64,
    keys: KeyMap,
}

/// Key maps for every followed drive, in one pass over the table.
fn build_keys(ix: &Index, vols: &mut [Vol]) {
    let t = &ix.t;
    let mut root_of = vec![NO_PARENT; t.len()];
    let mut which: HashMap<u32, usize> = HashMap::new();
    for (k, v) in vols.iter_mut().enumerate() {
        v.keys = KeyMap::default();
        which.insert(t.roots[v.root_ix].id, k);
    }
    for id in 0..t.len() {
        let p = t.parent[id];
        root_of[id] = if p == NO_PARENT { id as u32 } else { root_of[p as usize] };
        if t.flags[id] & crate::table::F_DEAD == 0 && t.key[id] != 0 {
            if let Some(&k) = which.get(&root_of[id]) {
                vols[k].keys.add(t.key[id], id as u32);
            }
        }
    }
}

impl Vol {
    fn root(&self, ix: &Index) -> u32 {
        ix.t.roots[self.root_ix].id
    }

    /// The table entry of a folder, by its file reference number.
    fn dir_entry(&self, ix: &Index, frn: u64) -> Option<u32> {
        let root = self.root(ix);
        if frn == ix.t.key[root as usize] {
            return Some(root);
        }
        self.keys.get(ix, frn).into_iter().find(|&id| ix.t.is_dir(id))
    }

    fn add(&mut self, ix: &mut Index, parent: u32, name: &[u8], flags: u8, size: u64, mtime: i64, key: u64) -> u32 {
        let id = ix.t.push(parent, name, flags, size, mtime);
        ix.t.key[id as usize] = key;
        ix.kids.as_mut().unwrap().map.entry(parent).or_default().push(id);
        self.keys.add(key, id);
        id
    }

    /// A folder moved or was renamed: entries cannot be re-pointed (a parent
    /// must come before its children), so copy the folder's subtree to the
    /// new place and drop the old one.
    fn move_tree(&mut self, ix: &mut Index, old: u32, parent: u32, name: &[u8], mtime: i64) -> u32 {
        let o = old as usize;
        let new = self.add(ix, parent, name, ix.t.flags[o], ix.t.size[o], mtime, ix.t.key[o]);
        let mut stack = vec![(old, new)];
        while let Some((from, to)) = stack.pop() {
            let kids = ix.kids.as_ref().unwrap().of(from).to_vec();
            for c in kids {
                if ix.t.is_dead(c) {
                    continue;
                }
                let ci = c as usize;
                let nm = ix.t.name(c).to_vec();
                let nc = self.add(ix, to, &nm, ix.t.flags[ci], ix.t.size[ci], ix.t.mtime[ci], ix.t.key[ci]);
                if ix.t.is_dir(c) {
                    stack.push((c, nc));
                }
            }
        }
        ix.unlink(old);
        new
    }

    /// Make the table agree with what one file is now: its names (hard
    /// links included), size and date. A folder it lands in that the table
    /// does not know yet is brought in first. Returns its entry if it is a
    /// folder.
    fn sync(&mut self, ix: &mut Index, frn: u64, depth: u32) -> Option<u32> {
        let recno = frn & MASK;
        let root = self.root(ix);
        if frn == ix.t.key[root as usize] {
            return Some(root);
        }
        if recno < FIRST_USER_REC {
            return None;
        }
        let now = file_now(&self.file, recno, self.rec, self.cluster).filter(|f| f.seq as u64 == frn >> 48);
        let mut want: Vec<(u64, Vec<u8>)> = match &now {
            Some(f) => f.names.iter().filter(|(p, _)| p & MASK >= FIRST_USER_REC || p & MASK == ROOT_REC).cloned().collect(),
            None => Vec::new(),
        };
        let mut kept = Vec::new();
        let mut stale = Vec::new();
        for e in self.keys.get(ix, frn) {
            let pk = ix.t.key[ix.t.parent[e as usize] as usize];
            match want.iter().position(|(p, n)| *p == pk && n.as_slice() == ix.t.name(e)) {
                Some(k) => {
                    want.swap_remove(k);
                    let f = now.as_ref().unwrap();
                    ix.t.size[e as usize] = f.size;
                    ix.t.mtime[e as usize] = f.mtime;
                    kept.push(e);
                }
                None => stale.push(e),
            }
        }
        for (pf, name) in want {
            let f = now.as_ref().unwrap();
            let pe = match self.dir_entry(ix, pf) {
                Some(x) => Some(x),
                None if depth < 64 => self.sync(ix, pf, depth + 1),
                None => None,
            };
            let Some(pe) = pe.filter(|&p| ix.t.is_dir(p) && !ix.t.is_dead(p)) else { continue };
            let id = match stale.pop() {
                Some(old) if f.dir && ix.t.is_dir(old) => self.move_tree(ix, old, pe, &name, f.mtime),
                other => {
                    if let Some(o) = other {
                        stale.push(o);
                    }
                    self.add(ix, pe, &name, if f.dir { F_DIR } else { 0 }, f.size, f.mtime, frn)
                }
            };
            kept.push(id);
        }
        for e in stale {
            if !ix.t.is_dead(e) {
                ix.unlink(e);
            }
        }
        if now.as_ref().is_some_and(|f| f.dir) { kept.into_iter().find(|&k| !ix.t.is_dead(k)) } else { None }
    }
}

/// Changes read from a journal: the files they touch, in first-seen order,
/// and whether any is outside the ignored folder.
struct Batch {
    frns: Vec<u64>,
    seen: HashSet<u64>,
    counted: u64,
    next: i64,
}

const USN_REASON_FILE_CREATE: u32 = 0x100;
const USN_REASON_FILE_DELETE: u32 = 0x200;
const USN_REASON_RENAME_OLD_NAME: u32 = 0x1000;
const USN_REASON_RENAME_NEW_NAME: u32 = 0x2000;
const USN_REASON_HARD_LINK_CHANGE: u32 = 0x10000;

/// Read the journal from `from` to its end. Err means the saved position is
/// gone (overwritten, or the journal was replaced).
fn read_journal(v: &Vol, from: i64, ignore: u64, buf: &mut [u8]) -> io::Result<Batch> {
    let mut b = Batch { frns: Vec::new(), seen: HashSet::new(), counted: 0, next: from };
    let note = |b: &mut Batch, f: u64| {
        if b.seen.insert(f) {
            b.frns.push(f);
        }
    };
    loop {
        let rd = READ_USN_JOURNAL_DATA_V1 {
            StartUsn: b.next,
            ReasonMask: 0xFFFF_FFFF,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: v.journal,
            MinMajorVersion: 2,
            MaxMajorVersion: 2,
        };
        let n = ioctl(&v.file, FSCTL_READ_USN_JOURNAL, as_bytes(&rd), buf)?;
        if n < 8 {
            break;
        }
        let next = u64_at(buf, 0) as i64;
        let mut o = 8usize;
        let mut any = false;
        while o + 60 <= n {
            let len = u32_at(buf, o) as usize;
            if len < 60 || o + len > n {
                break;
            }
            any = true;
            let r = &buf[o..o + len];
            let frn = u64_at(r, 8);
            let parent = u64_at(r, 16);
            let reason = u32_at(r, 40);
            note(&mut b, frn);
            // A folder's own date moves when names in it come and go.
            if reason
                & (USN_REASON_FILE_CREATE
                    | USN_REASON_FILE_DELETE
                    | USN_REASON_RENAME_OLD_NAME
                    | USN_REASON_RENAME_NEW_NAME
                    | USN_REASON_HARD_LINK_CHANGE)
                != 0
            {
                note(&mut b, parent);
            }
            if parent != ignore {
                b.counted += 1;
            }
            o += len;
        }
        if !any || next == b.next {
            b.next = next;
            break;
        }
        b.next = next;
    }
    Ok(b)
}

/// Read an NTFS drive again from scratch (the journal was replaced or has
/// lost the saved position), into a separate table while searches go on,
/// then swap it in. File numbers change, so the number maps are rebuilt.
fn reread_volume(shared: &Shared, i: usize, vols: &mut [Vol]) {
    crate::walk::reload_root(shared, i);
    // This thread is the only one that changes the index, so the map can be
    // built under the read lock: searches go on.
    let g = shared.read().unwrap();
    let ix = &*g;
    if let Some(v) = vols.iter_mut().find(|v| v.root_ix == i) {
        if let Some(j) = query_journal(&v.file) {
            v.journal = j.id;
        }
    }
    build_keys(ix, vols);
}

unsafe extern "system" fn on_ctrl(kind: u32) -> windows_sys::core::BOOL {
    crate::STOP.store(true, std::sync::atomic::Ordering::Relaxed);
    // Closing the window ends the process when this returns: give the main
    // loop a moment to save first.
    if kind >= CTRL_CLOSE_EVENT {
        std::thread::sleep(Duration::from_secs(4));
    }
    1
}

/// Bring the index up to date. NTFS drives replay their USN journal; other
/// roots get the folder-date check. With `live`, keep going until
/// `crate::stopping()`, calling `save` now and then.
pub fn catch_up(shared: &Shared, live: bool, ignore: &[u8], save: &mut dyn FnMut(&Shared)) {
    crate::walk::ensure_kids(shared);
    if live {
        unsafe { SetConsoleCtrlHandler(Some(on_ctrl), 1) };
    }
    let mut vols: Vec<Vol> = Vec::new();
    let mut others: Vec<usize> = Vec::new();
    let mut redo: Vec<usize> = Vec::new();
    let mut ignore_frn = u64::MAX;
    {
        let mut g = shared.write().unwrap();
        let ix = &mut *g;
        ix.need_kids();
        for i in 0..ix.t.roots.len() {
            let r = ix.t.roots[i].clone();
            let path = ix.t.name(r.id).to_vec();
            let file = if is_ntfs_root(ix, r.id, &r.fs) { open_volume(&path) } else { None };
            let Some((file, vd, j)) = file.and_then(|f| {
                let vd = volume_data(&f)?;
                let j = query_journal(&f)?;
                Some((f, vd, j))
            }) else {
                others.push(i);
                continue;
            };
            let usable = format!("{:016x}", j.id) == r.cursor_id
                && (r.cursor as i64) >= j.first
                && (r.cursor as i64) <= j.next
                && ix.t.key[r.id as usize] != 0;
            if !usable {
                redo.push(i);
            }
            vols.push(Vol { root_ix: i, file, journal: j.id, rec: vd.rec, cluster: vd.cluster, keys: KeyMap::default() });
        }
        // A table not built through the journal cannot be followed by it later.
        for &i in &others {
            ix.t.roots[i].cursor_id.clear();
        }
        build_keys(ix, &mut vols);
        if !ignore.is_empty() {
            if let Some((id, true)) = ix.lookup(ignore) {
                ignore_frn = ix.t.key[id as usize];
            }
        }
    }

    for i in redo {
        let t0 = Instant::now();
        reread_volume(shared, i, &mut vols);
        let g = shared.read().unwrap();
        eprintln!(
            "{}: change journal unusable (replaced or overwritten), read the drive again in {:.2?}",
            String::from_utf8_lossy(g.t.name(g.t.roots[i].id)), t0.elapsed()
        );
    }
    let mut buf = vec![0u8; 1 << 20];
    let mut tender = crate::walk::Tender::default();
    tender.background = live;
    let mut first = true;
    let mut last_save = Instant::now();
    let mut dirty = false;
    loop {
        if crate::stopping() {
            return;
        }
        for k in 0..vols.len() {
            let t0 = Instant::now();
            let from = shared.read().unwrap().t.roots[vols[k].root_ix].cursor as i64;
            let got = read_journal(&vols[k], from, ignore_frn, &mut buf);
            let mut again = None;
            let mut g = shared.write().unwrap();
            let ix = &mut *g;
            ix.need_kids();
            let i = vols[k].root_ix;
            let root = ix.t.roots[i].id;
            let name = String::from_utf8_lossy(ix.t.name(root)).into_owned();
            match got {
                // Very many changes: reading the drive again is quicker.
                Ok(b) if b.frns.len() > 200_000 && b.frns.len() > ix.t.live() / 10 => {
                    again = Some(format!("{} files changed", b.frns.len()));
                }
                Ok(b) => {
                    let v = &mut vols[k];
                    for &f in &b.frns {
                        v.sync(ix, f, 0);
                    }
                    ix.t.roots[i].cursor = b.next as u64;
                    dirty |= b.counted > 0;
                    if !live {
                        eprintln!(
                            "{}: replayed {} journal records ({} files) in {:.2?}",
                            name, b.counted, b.frns.len(), t0.elapsed()
                        );
                    }
                }
                Err(e) => {
                    again = Some(format!("change journal lost the saved position ({e})"));
                }
            }
            drop(g);
            if let Some(why) = again {
                reread_volume(shared, i, &mut vols);
                dirty = true;
                eprintln!("{name}: {why}, read the drive again in {:.2?}", t0.elapsed());
            }
        }
        // Drives without a journal: folder dates every 30 seconds, or for FAT
        // and exFAT a whole re-read into a separate table every few minutes.
        dirty |= tender.tend(shared, &others, first, live);
        first = false;
        if !live {
            return;
        }
        if dirty && last_save.elapsed() > Duration::from_secs(10) {
            let n = shared.read().unwrap().t.len();
            save(shared);
            // Saving dropped dead entries and renumbered the rest: rebuild the
            // file-number maps, under the read lock (only this thread writes).
            let g = shared.read().unwrap();
            if g.t.len() != n {
                build_keys(&g, &mut vols);
            }
            dirty = false;
            last_save = Instant::now();
        }
        for _ in 0..5 {
            if crate::stopping() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
