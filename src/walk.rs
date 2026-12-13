//! Reading folders: the parallel first read, and the small re-reads that keep
//! the table current. The per-folder lister is the platform's fastest bulk call.

use crate::table::{join, Kids, Root, Table, F_DEAD, F_DIR, F_NOMETA, NO_PARENT, SEP};
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Mutex;

/// What one folder holds. Names are packed, each followed by a 0 byte.
#[derive(Default)]
pub struct Listing {
    pub names: Vec<u8>,
    pub flags: Vec<u8>,
    pub size: Vec<u64>,
    pub mtime: Vec<i64>,
}

impl Listing {
    pub fn push(&mut self, name: &[u8], flags: u8, size: u64, mtime: i64) {
        self.names.extend_from_slice(name);
        self.names.push(0);
        self.flags.push(flags);
        self.size.push(size);
        self.mtime.push(mtime);
    }

    pub fn len(&self) -> usize {
        self.flags.len()
    }

    pub fn names(&self) -> impl Iterator<Item = &[u8]> {
        let n = self.names.len().saturating_sub(1);
        self.names[..n].split(|&b| b == 0).take(self.len())
    }
}

pub fn to_path(bytes: &[u8]) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
    }
}

pub fn mtime_ns(m: &std::fs::Metadata) -> i64 {
    match m.modified() {
        Ok(t) => match t.duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => d.as_nanos() as i64,
            Err(e) => -(e.duration().as_nanos() as i64),
        },
        Err(_) => 0,
    }
}

/// Portable lister, used where no faster one exists for the platform.
#[allow(dead_code)]
pub fn list_dir_std(path: &[u8], out: &mut Listing) -> io::Result<()> {
    for e in std::fs::read_dir(to_path(path))? {
        let Ok(e) = e else { continue };
        let name = e.file_name();
        #[cfg(unix)]
        let nb = {
            use std::os::unix::ffi::OsStrExt;
            name.as_bytes().to_vec()
        };
        #[cfg(not(unix))]
        let nb = name.to_string_lossy().into_owned().into_bytes();
        let Ok(m) = e.metadata() else { continue };
        let dir = m.is_dir();
        out.push(&nb, if dir { F_DIR } else { 0 }, if dir { 0 } else { m.len() }, mtime_ns(&m));
    }
    Ok(())
}

pub fn list_dir(path: &[u8], out: &mut Listing) -> io::Result<()> {
    crate::plat::list_dir(path, out)
}

struct Batch {
    parent: u32,
    first: u32,
    l: Listing,
}

/// Result of a parallel walk. Ids here are local: 0 is the walked folder.
pub struct WalkOut {
    batches: Vec<Batch>,
    count: u32,
    pub errors: u64,
}

struct Ctx<'a> {
    out: Mutex<Vec<Batch>>,
    next: AtomicU32,
    errors: AtomicU64,
    skip: &'a HashSet<Vec<u8>>,
}

fn walk_dir<'s>(s: &rayon::Scope<'s>, ctx: &'s Ctx<'s>, path: Vec<u8>, id: u32) {
    let mut l = Listing::default();
    if list_dir(&path, &mut l).is_err() {
        ctx.errors.fetch_add(1, Ordering::Relaxed);
    }
    if l.len() == 0 {
        return;
    }
    let first = ctx.next.fetch_add(l.len() as u32, Ordering::Relaxed);
    for (k, name) in l.names().enumerate() {
        if l.flags[k] & F_DIR != 0 {
            let child = join(&path, name);
            if ctx.skip.contains(&child) {
                continue;
            }
            let cid = first + k as u32;
            s.spawn(move |s| walk_dir(s, ctx, child, cid));
        }
    }
    ctx.out.lock().unwrap().push(Batch { parent: id, first, l });
}

/// Read a whole tree, all processor cores at once. Folders in `skip` are
/// listed but not entered (other volumes mounted inside this one).
pub fn walk(root: &[u8], skip: &HashSet<Vec<u8>>) -> WalkOut {
    let ctx = Ctx { out: Mutex::new(Vec::new()), next: AtomicU32::new(1), errors: AtomicU64::new(0), skip };
    rayon::scope(|s| walk_dir(s, &ctx, root.to_vec(), 0));
    WalkOut { batches: ctx.out.into_inner().unwrap(), count: ctx.next.into_inner(), errors: ctx.errors.into_inner() }
}

/// The index as shared between the updater and the searchers. A backend
/// takes the write lock only while it applies a batch of changes.
pub type Shared = std::sync::Arc<std::sync::RwLock<Index>>;

/// How many first reads are running (disks are read at the same time).
static FIRST_READ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// True during the first read of a disk. A lister for which sizes and dates
/// cost one call per file skips them then and marks the entry F_NOMETA, so
/// search works after the fast part; `fill_meta` fetches the rest afterwards.
#[allow(dead_code)] // only listers that pay per file for sizes ask
pub fn names_first() -> bool {
    FIRST_READ.load(Ordering::Relaxed) > 0
}

/// Fetch sizes and dates for entries that do not have them yet, in the
/// background of searches: read lock while asking the disk, write lock only
/// to store a batch. Returns how many entries were filled.
pub fn fill_meta(shared: &Shared) -> usize {
    use rayon::prelude::*;
    let (mut from, mut done) = (0usize, 0usize);
    while !crate::stopping() {
        // Paths from memory under the read lock, then the disk without it,
        // then the write lock only to store the batch.
        let (todo, next): (Vec<(u32, Vec<u8>)>, usize) = {
            let g = shared.read().unwrap();
            let t = &g.t;
            let ids: Vec<u32> = (from..t.len())
                .filter(|&i| t.flags[i] & (F_NOMETA | F_DEAD) == F_NOMETA)
                .take(20_000)
                .map(|i| i as u32)
                .collect();
            let Some(&last) = ids.last() else { break };
            let (mut buf, mut chain) = (Vec::new(), Vec::new());
            let todo = ids
                .into_iter()
                .map(|id| {
                    t.path_into(id, false, &mut buf, &mut chain);
                    (id, buf.clone())
                })
                .collect();
            (todo, last as usize + 1)
        };
        let batch: Vec<(u32, u64, i64)> = todo
            .par_iter()
            .map(|(id, p)| match std::fs::symlink_metadata(to_path(p)) {
                Ok(m) => (*id, m.len(), mtime_ns(&m)),
                Err(_) => (*id, 0, 0),
            })
            .collect();
        let mut g = shared.write().unwrap();
        for (id, size, mtime) in batch {
            let i = id as usize;
            if i < g.t.len() && g.t.flags[i] & F_NOMETA != 0 {
                g.t.size[i] = size;
                g.t.mtime[i] = mtime;
                g.t.flags[i] &= !F_NOMETA;
                done += 1;
            }
        }
        from = next;
    }
    done
}

/// What one folder holds now, read without touching the index.
pub enum Fetched {
    /// The folder's own date, and its entries.
    Listed(i64, Listing),
    /// Missing, or no longer a folder.
    Gone,
    /// Could not be read (no permission, say): leave the index as it is.
    Unreadable,
}

pub fn fetch(path: &[u8]) -> Fetched {
    let meta = match std::fs::symlink_metadata(to_path(path)) {
        Ok(m) if m.is_dir() => m,
        Ok(_) => return Fetched::Gone,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Fetched::Gone,
        Err(_) => return Fetched::Unreadable,
    };
    let mut l = Listing::default();
    match list_dir(path, &mut l) {
        Ok(()) => Fetched::Listed(mtime_ns(&meta), l),
        Err(_) => Fetched::Unreadable,
    }
}

/// Re-read these folders while searches go on: the disk is read with no
/// lock held, and the write lock is taken only to put the results in.
/// Returns how many folders were re-read.
pub fn refresh_dirs(shared: &Shared, ids: Vec<u32>) -> usize {
    use rayon::prelude::*;
    let (todo, skip): (Vec<(u32, Vec<u8>, bool)>, HashSet<Vec<u8>>) = {
        let g = shared.read().unwrap();
        let mut seen = HashSet::new();
        let todo = ids
            .into_iter()
            .filter(|&id| seen.insert(id))
            .filter_map(|id| g.dir_to_read(id).map(|(p, r)| (id, p, r)))
            .collect();
        (todo, g.skip.clone())
    };
    let n = todo.len();
    if n == 0 {
        return 0;
    }
    let got: Vec<Fetched> = todo.par_iter().map(|(_, p, _)| fetch(p)).collect();
    let new_dirs: Vec<(u32, Vec<u8>)> = {
        let mut g = shared.write().unwrap();
        g.need_kids();
        let mut nd = Vec::new();
        for ((id, _, is_root), f) in todo.into_iter().zip(got) {
            nd.extend(g.apply(id, is_root, f));
        }
        nd.into_iter().map(|id| (id, g.t.path(id))).filter(|(_, p)| !skip.contains(p)).collect()
    };
    // A new folder may be a disk that was plugged in a moment ago; that one
    // is read as a disk of its own, not as a folder of the disk it sits on.
    let (new_dirs, skip) = if new_dirs.is_empty() {
        (new_dirs, skip)
    } else {
        let mut skip = skip;
        skip.extend(crate::plat::default_roots().1);
        shared.write().unwrap().skip.extend(skip.iter().cloned());
        (new_dirs.into_iter().filter(|(_, p)| !skip.contains(p)).collect::<Vec<_>>(), skip)
    };
    if !new_dirs.is_empty() {
        let walked: Vec<(u32, WalkOut)> = new_dirs.into_iter().map(|(id, p)| (id, walk(&p, &skip))).collect();
        let mut g = shared.write().unwrap();
        for (id, w) in walked {
            if !g.t.is_dead(id) {
                g.integrate(id, w);
            }
        }
    }
    n
}

/// The system said "everything under these paths may have changed". Read
/// each such tree again with no lock held, so searches go on, and take the
/// write lock only to put the result in. A path that is not a known folder
/// is covered by re-reading the folder that holds it: those folders are
/// returned, for `refresh_dirs`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn rescan_trees(shared: &Shared, mut paths: Vec<Vec<u8>>) -> Vec<u32> {
    ensure_kids(shared);
    // A tree inside another tree on the list is read with that one.
    paths.sort();
    paths.dedup();
    let mut trees: Vec<Vec<u8>> = Vec::new();
    for p in paths {
        let inside = |k: &Vec<u8>| p.starts_with(k) && (k.len() == 1 || p.get(k.len()) == Some(&SEP));
        if !trees.iter().any(inside) {
            trees.push(p);
        }
    }
    let mut later = Vec::new();
    for p in trees {
        let (found, mut skip) = {
            let g = shared.read().unwrap();
            let found = if g.kids.is_some() { g.lookup(&p).map(|(id, exact)| {
                    // A file: the folder that holds it is the one to re-read.
                    if exact && !g.t.is_dir(id) { (g.t.parent[id as usize], false) } else { (id, exact) }
                }) } else { None };
            (found, g.skip.clone())
        };
        match found {
            Some((id, true)) => {
                skip.extend(crate::plat::default_roots().1);
                skip.remove(&p);
                let w = walk(&p, &skip);
                let mut g = shared.write().unwrap();
                g.need_kids();
                if g.t.is_dead(id) {
                    continue;
                }
                let old: Vec<u32> = g.kids.as_mut().unwrap().map.remove(&id).unwrap_or_default();
                for o in old {
                    g.kill(o);
                }
                g.integrate(id, w);
            }
            // Not a folder we know: its nearest known ancestor is re-read.
            Some((id, false)) => later.push(id),
            None => {}
        }
    }
    later
}

/// Build the folder lists the updater needs under the read lock (a second
/// or so for millions of files), so searches are not held up meanwhile.
pub fn ensure_kids(shared: &Shared) {
    if shared.read().unwrap().kids.is_some() {
        return;
    }
    let k = Kids::build(&shared.read().unwrap().t);
    let mut g = shared.write().unwrap();
    if g.kids.is_none() {
        g.kids = Some(k);
    }
}

/// The folder-date check for one root, with searches going on throughout.
/// Returns (folders checked, folders re-read).
pub fn check_dates(shared: &Shared, root: u32) -> (usize, usize) {
    // Paths come from memory under the lock; the disk is asked without it.
    let folders = shared.read().unwrap().folders_under(root);
    let changed = dates_moved(&folders);
    let k = refresh_dirs(shared, changed);
    (folders.len(), k)
}

/// The folders whose date on disk is not the one the index holds.
fn dates_moved(folders: &[(u32, Vec<u8>, i64)]) -> Vec<u32> {
    use rayon::prelude::*;
    folders
        .par_iter()
        .filter(|(_, p, m)| std::fs::symlink_metadata(to_path(p)).map(|x| mtime_ns(&x)).ok() != Some(*m))
        .map(|(id, _, _)| *id)
        .collect()
}

static RELOAD_SECS: AtomicU64 = AtomicU64::new(600);

/// How often a disk that cannot be watched is read again whole.
pub fn reload_every() -> std::time::Duration {
    std::time::Duration::from_secs(RELOAD_SECS.load(Ordering::Relaxed).max(1))
}

pub fn set_reload_minutes(m: f64) {
    RELOAD_SECS.store((m * 60.0) as u64, Ordering::Relaxed);
}

/// Held while the set of roots changes (a disk joins, a root is swapped) and
/// while a save replaces the whole table with a cleaned copy, so neither
/// undoes the other.
pub static ROOTS_LOCK: Mutex<()> = Mutex::new(());

/// Goes up each time the set of roots changes, so a backend's live watch
/// knows to start watching a disk that was plugged in.
pub static ROOTS_GEN: AtomicU64 = AtomicU64::new(0);

static DISKS_READING: AtomicU32 = AtomicU32::new(0);

/// True while a disk that was plugged in is being read in the background.
pub fn reading_disks() -> bool {
    DISKS_READING.load(Ordering::Relaxed) > 0
}

/// Read one disk whole into a table of its own. Nothing shared is touched,
/// so searches go on at full speed meanwhile.
fn read_root(path: &[u8], fs: &str, skip: HashSet<Vec<u8>>) -> Index {
    own_threads(|| {
        let mut ix = Index::new(Table::new());
        ix.skip = skip;
        let id = ix.add_root(path, fs);
        crate::plat::mark_start(&mut ix, id);
        ix.scan_root(id);
        let fresh: Shared = std::sync::Arc::new(std::sync::RwLock::new(ix));
        fill_meta(&fresh);
        std::sync::Arc::try_unwrap(fresh).ok().unwrap().into_inner().unwrap()
    })
}

/// Run the reading of one whole disk on threads of its own. A slow disk
/// (one folder can take over a second on a USB exFAT drive) then holds up
/// only itself: on the shared threads it kept every one of them waiting,
/// and the small re-reads that keep the other disks current queued behind
/// it for minutes (seen on a Mac, Dec 12, 2026).
pub fn own_threads<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    match rayon::ThreadPoolBuilder::new().thread_name(|i| format!("disk-{i}")).build() {
        Ok(pool) => pool.install(work),
        Err(_) => work(),
    }
}

/// Notice disks being plugged in while the program runs, and read each one
/// in the background: into a table of its own, joined to the index when
/// done. A disk the index already knows (plugged in again) is read again
/// whole and swapped in. Never returns.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn watch_disks(shared: Shared) {
    let mounted = || crate::plat::default_roots().0;
    // Disks that are in the index and present now are the updater's job.
    let mut seen: HashSet<Vec<u8>> = {
        let g = shared.read().unwrap();
        let known: HashSet<Vec<u8>> = g.t.roots.iter().map(|r| g.t.name(r.id).to_vec()).collect();
        mounted().into_iter().map(|(p, _)| p).filter(|p| known.contains(p)).collect()
    };
    let busy: std::sync::Arc<Mutex<HashSet<Vec<u8>>>> = Default::default();
    while !crate::stopping() {
        let now = mounted();
        for (path, fs) in &now {
            if seen.contains(path) || !busy.lock().unwrap().insert(path.clone()) {
                continue;
            }
            let (shared, busy, path, fs) = (shared.clone(), busy.clone(), path.clone(), fs.clone());
            std::thread::spawn(move || {
                DISKS_READING.fetch_add(1, Ordering::Relaxed);
                let t0 = std::time::Instant::now();
                let name = String::from_utf8_lossy(&path).into_owned();
                let known = {
                    let g = shared.read().unwrap();
                    g.t.roots.iter().position(|r| g.t.name(r.id) == &path[..])
                };
                if let Some(i) = known {
                    let ok = reload_root(&shared, i);
                    eprintln!("{name} ({fs}): plugged in again, {} in {:.2?}", if ok { "read again whole" } else { "could not be read" }, t0.elapsed());
                } else {
                    let skip = crate::plat::default_roots().1;
                    let ix = read_root(&path, &fs, skip.clone());
                    let n = ix.t.len();
                    let _c = ROOTS_LOCK.lock().unwrap();
                    let mut g = shared.write().unwrap();
                    g.skip.extend(skip);
                    g.errors += ix.errors;
                    g.join_root(ix.t);
                    ROOTS_GEN.fetch_add(1, Ordering::Relaxed);
                    drop(g);
                    eprintln!("{name} ({fs}): plugged in, {n} entries in {:.2?}", t0.elapsed());
                }
                DISKS_READING.fetch_sub(1, Ordering::Relaxed);
                busy.lock().unwrap().remove(&path);
            });
        }
        seen = now.into_iter().map(|(p, _)| p).collect();
        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

/// Read root number `i` again whole into a separate table, while searches
/// keep using the old one, then swap the new one in. Returns false if the
/// root could not be read (unplugged, say); the old contents then stay.
pub fn reload_root(shared: &Shared, i: usize) -> bool {
    let (path, fs, skip) = {
        let g = shared.read().unwrap();
        let r = &g.t.roots[i];
        (g.t.name(r.id).to_vec(), r.fs.clone(), g.skip.clone())
    };
    if std::fs::metadata(to_path(&path)).is_err() {
        return false;
    }
    let ix = read_root(&path, &fs, skip);
    let t0 = std::time::Instant::now();
    let _c = ROOTS_LOCK.lock().unwrap();
    let mut g = shared.write().unwrap();
    // The clean-up at a save may have renumbered the roots meanwhile.
    let Some(i) = g.t.roots.iter().position(|r| g.t.name(r.id) == &path[..]) else { return false };
    g.errors += ix.errors;
    g.swap_root(i, ix.t);
    ROOTS_GEN.fetch_add(1, Ordering::Relaxed);
    drop(g);
    if std::env::var_os("F4_VERBOSE").is_some() {
        eprintln!("swapped in {} in {:.2?}", String::from_utf8_lossy(&path), t0.elapsed());
    }
    true
}

/// FAT and exFAT do not move a folder's date when a name in it changes
/// (measured on Windows; see specs/file-systems.md), so the folder-date
/// check cannot be trusted there: those disks are read again whole instead.
pub fn dates_unreliable(fs: &str) -> bool {
    matches!(fs.to_ascii_lowercase().as_str(), "exfat" | "vfat" | "msdos" | "fat" | "fat32" | "fat16")
}

/// Keeps the disks nobody tells us about current: the folder-date check
/// every 30 seconds, or for FAT and exFAT a whole re-read into a separate
/// table every `reload_every()`. Searches go on throughout.
#[derive(Default)]
pub struct Tender {
    last: HashMap<usize, std::time::Instant>,
    /// Read FAT and exFAT disks again in a thread of their own. A live
    /// updater sets this: a whole re-read takes minutes on a slow disk, and
    /// meanwhile the journal (or fanotify) must go on keeping the other
    /// disks current. Measured Dec 13, 2026 on EmeraldSlate: without it, a
    /// file made on C: stayed unfound for about 3 minutes every 10.
    pub background: bool,
    busy: HashMap<usize, (std::thread::JoinHandle<bool>, std::time::Instant)>,
}

impl Tender {
    /// Look after roots `which` (numbers in `roots`) if they are due; `now`
    /// makes them all due. Returns true if anything changed (with
    /// `background`, a re-read counts once it has been swapped in).
    pub fn tend(&mut self, shared: &Shared, which: &[usize], now: bool, quiet: bool) -> bool {
        let mut changed = false;
        for &i in which {
            let (id, fs, name) = {
                let g = shared.read().unwrap();
                let r = &g.t.roots[i];
                (r.id, r.fs.clone(), String::from_utf8_lossy(g.t.name(r.id)).into_owned())
            };
            let said = |ok: bool, t0: std::time::Instant| {
                if !quiet {
                    let what = if ok { "read again whole" } else { "not there, kept as it was" };
                    eprintln!("{name} ({fs}): folder dates are not kept there, {what} in {:.2?}", t0.elapsed());
                }
            };
            if let Some((h, _)) = self.busy.get(&i) {
                if !h.is_finished() {
                    continue;
                }
                let (h, t0) = self.busy.remove(&i).unwrap();
                let ok = h.join().unwrap_or(false);
                changed |= ok;
                said(ok, t0);
                self.last.insert(i, std::time::Instant::now());
                continue;
            }
            let whole = dates_unreliable(&fs);
            let every = if whole { reload_every() } else { std::time::Duration::from_secs(30) };
            if !now && self.last.get(&i).is_some_and(|t| t.elapsed() < every) {
                continue;
            }
            let t0 = std::time::Instant::now();
            if whole && self.background {
                let s = shared.clone();
                self.busy.insert(i, (std::thread::spawn(move || reload_root(&s, i)), t0));
                continue;
            }
            if whole {
                let ok = reload_root(shared, i);
                changed |= ok;
                said(ok, t0);
            } else {
                let (c, k) = check_dates(shared, id);
                changed |= k > 0;
                if !quiet {
                    eprintln!("{name} ({fs}): checked {c} folder dates, re-read {k} in {:.2?}", t0.elapsed());
                }
            }
            self.last.insert(i, std::time::Instant::now());
        }
        changed
    }
}

/// The table plus what the updater needs.
pub struct Index {
    pub t: Table,
    pub kids: Option<Kids>,
    /// Mount points of volumes that have (or could have) their own root.
    pub skip: HashSet<Vec<u8>>,
    pub errors: u64,
}

impl Index {
    pub fn new(t: Table) -> Index {
        Index { t, kids: None, skip: HashSet::new(), errors: 0 }
    }

    pub fn need_kids(&mut self) {
        if self.kids.is_none() {
            self.kids = Some(Kids::build(&self.t));
        }
    }

    pub fn add_root(&mut self, path: &[u8], fs: &str) -> u32 {
        let mt = std::fs::metadata(to_path(path)).map(|m| mtime_ns(&m)).unwrap_or(0);
        let id = self.t.push(NO_PARENT, path, F_DIR, 0, mt);
        self.t.roots.push(Root { id, fs: fs.to_string(), cursor: 0, cursor_id: String::new() });
        id
    }

    /// Append a walk's output under folder `dir`.
    pub fn integrate(&mut self, dir: u32, w: WalkOut) {
        self.errors += w.errors;
        let n = w.count as usize - 1;
        if n == 0 {
            return;
        }
        // Slot i holds local id i+1: (batch, index in batch, name start, name end).
        let mut order = vec![(0u32, 0u32, 0u32, 0u32); n];
        for (bi, b) in w.batches.iter().enumerate() {
            let mut start = 0usize;
            for k in 0..b.l.len() {
                let end = start + memchr::memchr(0, &b.l.names[start..]).unwrap();
                order[b.first as usize - 1 + k] = (bi as u32, k as u32, start as u32, end as u32);
                start = end + 1;
            }
        }
        let base = self.t.len() as u32;
        let t = &mut self.t;
        t.parent.reserve(n);
        t.flags.reserve(n);
        t.size.reserve(n);
        t.mtime.reserve(n);
        t.off.reserve(n);
        for &(bi, k, s, e) in &order {
            let b = &w.batches[bi as usize];
            let k = k as usize;
            let parent = if b.parent == 0 { dir } else { base + b.parent - 1 };
            let id = t.push(parent, &b.l.names[s as usize..e as usize], b.l.flags[k], b.l.size[k], b.l.mtime[k]);
            if let Some(kids) = &mut self.kids {
                kids.map.entry(parent).or_default().push(id);
            }
        }
    }

    /// First read of one root.
    pub fn scan_root(&mut self, root: u32) {
        if crate::plat::scan_root(self, root) {
            return;
        }
        let path = self.t.path(root);
        let mut skip = self.skip.clone();
        skip.remove(&path);
        FIRST_READ.fetch_add(1, Ordering::Relaxed);
        let w = walk(&path, &skip);
        FIRST_READ.fetch_sub(1, Ordering::Relaxed);
        self.integrate(root, w);
    }

    pub fn kill(&mut self, id: u32) {
        let mut stack = vec![id];
        while let Some(x) = stack.pop() {
            if self.t.is_dead(x) {
                continue;
            }
            self.t.flags[x as usize] |= F_DEAD;
            self.t.dead += 1;
            if let Some(v) = self.kids.as_mut().unwrap().map.remove(&x) {
                stack.extend(v);
            }
        }
    }

    pub fn unlink(&mut self, id: u32) {
        let p = self.t.parent[id as usize];
        if let Some(v) = self.kids.as_mut().unwrap().map.get_mut(&p) {
            v.retain(|&k| k != id);
        }
        self.kill(id);
    }

    /// Find the entry for a path, or the deepest folder that exists on the way.
    /// Returns (id, true) for an exact hit.
    pub fn lookup(&self, path: &[u8]) -> Option<(u32, bool)> {
        let kids = self.kids.as_ref().unwrap();
        let mut best: Option<(u32, usize)> = None;
        for r in &self.t.roots {
            let rp = self.t.name(r.id);
            let hit = path == rp
                || (path.starts_with(rp) && (rp.last() == Some(&SEP) || path.get(rp.len()) == Some(&SEP)));
            if hit && best.is_none_or(|(_, l)| rp.len() > l) {
                best = Some((r.id, rp.len()));
            }
        }
        let (mut cur, plen) = best?;
        for comp in path[plen..].split(|&b| b == SEP).filter(|c| !c.is_empty()) {
            match kids.find(&self.t, cur, comp) {
                Some(k) => cur = k,
                None => return Some((cur, false)),
            }
        }
        Some((cur, true))
    }

    /// Make the table agree with the disk for one folder: add what is new
    /// (new folders are read all the way down), drop what is gone, refresh
    /// sizes and dates.
    pub fn resync_dir(&mut self, dir: u32) {
        self.need_kids();
        let Some((path, is_root)) = self.dir_to_read(dir) else { return };
        let f = fetch(&path);
        for id in self.apply(dir, is_root, f) {
            let p = self.t.path(id);
            if !self.skip.contains(&p) {
                let w = walk(&p, &self.skip);
                self.integrate(id, w);
            }
        }
    }

    /// The path of a folder worth re-reading, and whether it is a root.
    fn dir_to_read(&self, dir: u32) -> Option<(Vec<u8>, bool)> {
        if self.t.is_dead(dir) || !self.t.is_dir(dir) {
            return None;
        }
        let path = self.t.path(dir);
        let is_root = self.t.parent[dir as usize] == NO_PARENT;
        if !is_root && self.skip.contains(&path) {
            return None;
        }
        Some((path, is_root))
    }

    /// Make the table agree with what `fetch` found for one folder. Returns
    /// the new folders, which still have to be read all the way down.
    fn apply(&mut self, dir: u32, is_root: bool, f: Fetched) -> Vec<u32> {
        if self.t.is_dead(dir) {
            return Vec::new();
        }
        let l = match f {
            Fetched::Listed(mtime, l) => {
                self.t.mtime[dir as usize] = mtime;
                l
            }
            // Gone, or no longer a folder.
            Fetched::Gone if !is_root => {
                self.unlink(dir);
                return Vec::new();
            }
            _ => return Vec::new(),
        };
        let old: Vec<u32> = self.kids.as_ref().unwrap().of(dir).to_vec();
        let mut by_name: HashMap<&[u8], usize> = HashMap::with_capacity(l.len());
        for (k, name) in l.names().enumerate() {
            by_name.insert(name, k);
        }
        let mut seen = vec![false; l.len()];
        let mut gone = Vec::new();
        for id in old {
            match by_name.get(self.t.name(id)) {
                Some(&k) if (l.flags[k] & F_DIR != 0) == self.t.is_dir(id) => {
                    seen[k] = true;
                    self.t.flags[id as usize] &= !F_NOMETA;
                    self.t.size[id as usize] = l.size[k];
                    // A folder's date is the mark of "its list of names changed",
                    // so only a re-read of that folder itself may move it.
                    if !self.t.is_dir(id) {
                        self.t.mtime[id as usize] = l.mtime[k];
                    }
                }
                _ => gone.push(id),
            }
        }
        drop(by_name);
        if !gone.is_empty() {
            // One pass over the folder's list, not one per removed entry: a
            // cache folder can lose thousands of files at once.
            let g: HashSet<u32> = gone.iter().copied().collect();
            if let Some(v) = self.kids.as_mut().unwrap().map.get_mut(&dir) {
                v.retain(|k| !g.contains(k));
            }
            for id in gone {
                self.kill(id);
            }
        }
        let mut new_dirs = Vec::new();
        for (k, name) in l.names().enumerate() {
            if seen[k] {
                continue;
            }
            let id = self.t.push(dir, name, l.flags[k], l.size[k], l.mtime[k]);
            self.kids.as_mut().unwrap().map.entry(dir).or_default().push(id);
            if l.flags[k] & F_DIR != 0 {
                new_dirs.push(id);
            }
        }
        new_dirs
    }

    /// Replace root number `i` and everything under it with a table that was
    /// read separately. Searches see the old contents until this moment and
    /// the new ones after it; the old entries are dropped at the next save.
    pub fn swap_root(&mut self, i: usize, new: Table) {
        self.need_kids();
        let old = self.t.roots[i].id;
        self.kill(old);
        self.join_root(new);
        let r = self.t.roots.pop().unwrap();
        self.t.roots[i] = r;
    }

    /// Add a disk that was read separately, as one more root. The names are
    /// copied in one go, so searches wait only a moment.
    pub fn join_root(&mut self, new: Table) {
        let base = self.t.len();
        self.t.append(new);
        if let Some(kids) = self.kids.as_mut() {
            for id in base..self.t.len() {
                let p = self.t.parent[id];
                if p != NO_PARENT {
                    kids.map.entry(p).or_default().push(id as u32);
                }
            }
        }
    }

    /// The catch-up that works on any file system: a folder's modified time
    /// moves when a name inside it is added, removed or renamed, so check one
    /// date per folder and re-read only the folders that moved.
    /// Returns (folders checked, folders re-read).
    #[allow(dead_code)] // backends call check_dates, which keeps searches running
    pub fn check_folder_dates(&mut self, root: u32) -> (usize, usize) {
        self.need_kids();
        let (checked, changed) = self.changed_folders(root);
        let k = changed.len();
        for id in changed {
            self.resync_dir(id);
        }
        (checked, k)
    }

    /// The folder-date check's first half, from memory only: every live
    /// folder under `root` with its path and the date the index holds.
    pub fn folders_under(&self, root: u32) -> Vec<(u32, Vec<u8>, i64)> {
        use rayon::prelude::*;
        let t = &self.t;
        let skip = &self.skip;
        let root_path = t.path(root);
        (0..t.len() as u32)
            .into_par_iter()
            .map_init(
                || (Vec::new(), Vec::new()),
                |(buf, chain), id| {
                    if !t.is_dir(id) || t.is_dead(id) {
                        return None;
                    }
                    t.path_into(id, false, buf, chain);
                    (chain.last() == Some(&root) && (*buf == root_path || !skip.contains(buf)))
                        .then(|| (id, buf.clone(), t.mtime[id as usize]))
                },
            )
            .flatten()
            .collect()
    }

    /// Kept for callers that hold the index already; see `check_dates`.
    pub fn changed_folders(&self, root: u32) -> (usize, Vec<u32>) {
        let f = self.folders_under(root);
        (f.len(), dates_moved(&f))
    }
}
