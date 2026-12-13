mod search;
mod serve;
mod table;
mod walk;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as plat;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as plat;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as plat;

mod generic;
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
use generic as plat;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

static STOP: AtomicBool = AtomicBool::new(false);
static INDEXING: AtomicBool = AtomicBool::new(false);

/// True while `f4 serve` is doing the first read of the disks.
pub fn indexing() -> bool {
    INDEXING.load(Ordering::Relaxed) || walk::reading_disks()
}

/// True once the user asked the program to end (Ctrl-C). Long loops check it.
pub fn stopping() -> bool {
    STOP.load(Ordering::Relaxed)
}

/// Ask the program to end as Ctrl-C would: save, then exit. The service's
/// POST /quit uses it, for a front end that cannot send Ctrl-C (Windows).
pub fn request_stop() {
    STOP.store(true, Ordering::Relaxed);
}

#[cfg(unix)]
fn catch_signals() {
    extern "C" fn on_signal(_: i32) {
        STOP.store(true, Ordering::Relaxed);
    }
    unsafe {
        libc::signal(libc::SIGINT, on_signal as extern "C" fn(i32) as usize);
        libc::signal(libc::SIGTERM, on_signal as extern "C" fn(i32) as usize);
    }
}

/// Ctrl-C, Ctrl-Break, or the console closing: stop and save. Windows gives
/// a closing console about 5 seconds, enough to save the index.
#[cfg(windows)]
fn catch_signals() {
    unsafe extern "system" fn on_ctrl(_: u32) -> i32 {
        STOP.store(true, Ordering::Relaxed);
        1
    }
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(on_ctrl), 1);
    }
}

#[cfg(not(any(unix, windows)))]
fn catch_signals() {}

use std::io::Write;
use std::path::PathBuf;
use std::time::Instant;
use table::Table;
use walk::Index;

const HELP: &str = "\
f4 (Freaky Fast File Finder): find any file by name, instantly

  f4 WORD...             search (same as: f4 search WORD...)
  f4 index [FOLDER...]   read the disks and build the index (default: all local disks)
  f4 update              catch up with changes since the index was last saved
  f4 watch               stay running and keep the index current
  f4 ui [-p PORT]        search as you type, in the browser (starts the service below)
  f4 serve [-p PORT]     the same as watch, and answer searches over local HTTP and MCP
                         (any free port unless -p is given; the first line it prints says which)
  f4 stats               what the index holds

  --reload MINUTES       with watch, serve and ui: how often disks that cannot be
                         watched (FAT, exFAT) are read again whole (default 10)

Search: every word must match. Upper and lower case are the same.
  word        part of a file name
  dir/word    a word with a slash looks at the whole path
  \"two words\" quotes keep a space
  !word       must not match
  *.txt       * and ? make a pattern for the whole name
  ext:jpg;png file type
  path:word   this word may be anywhere in the path
  regex:EXPR  regular expression on the name (pathregex:EXPR for the whole path)
  -n N    show at most N results (default 1000, 0 for all)
  -c      print only the number of matches
  -l      long: size and date before each path
  -t      print timings
  -p      look for every word in the whole path, not only the name

The index is kept in one file; set F4_INDEX to choose where.";

fn index_path() -> PathBuf {
    if let Some(p) = std::env::var_os("F4_INDEX") {
        return PathBuf::from(p);
    }
    let home = PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default());
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Caches")
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or(home)
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or(home.join(".cache"))
    };
    let new = dir.join("FreakyFastFileFinder");
    // The project was called FreakingFastFileFinder until 2026-12-12: keep
    // its saved index by moving the old folder once, so nothing is re-read.
    let old = dir.join("FreakingFastFileFinder");
    if !new.exists() && old.exists() {
        let _ = std::fs::rename(&old, &new);
    }
    new.join("index.f4")
}

fn load() -> Table {
    let p = index_path();
    match Table::load(&p) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cannot read the index at {} ({e}). Run: f4 index", p.display());
            std::process::exit(2);
        }
    }
}

/// Write the index file. Only the updater changes the index, and it is the
/// one saving, so the file is written under the read lock: searches go on.
fn save(shared: &walk::Shared) {
    // Dead entries cost search time; drop them once they add up. The clean
    // copy is made under the read lock; the write lock only swaps it in.
    let roots_stay = walk::ROOTS_LOCK.lock().unwrap();
    let fresh = {
        let g = shared.read().unwrap();
        (g.t.dead * 10 > g.t.len()).then(|| g.t.compacted())
    };
    if let Some(t) = fresh {
        let t0 = Instant::now();
        let old = {
            let mut g = shared.write().unwrap();
            g.kids = None;
            std::mem::replace(&mut g.t, t)
        };
        drop(old);
        if std::env::var_os("F4_VERBOSE").is_some() {
            eprintln!("dropped dead entries in {:.2?}", t0.elapsed());
        }
    }
    drop(roots_stay);
    walk::ensure_kids(shared);
    if let Err(e) = shared.read().unwrap().t.save(&index_path()) {
        eprintln!("cannot save the index: {e}");
    }
}

/// Start reading disks that get plugged in from now on, in the background.
/// macOS only so far: the Windows and Linux backends keep per-disk state
/// that this has not been tried with (see specs/file-systems.md).
fn watch_disks(shared: &walk::Shared) {
    #[cfg(target_os = "macos")]
    {
        // An index of chosen folders (`f4 index FOLDER...`) holds no whole
        // disk; it must not grow every mounted disk as if just plugged in.
        let mounted: std::collections::HashSet<Vec<u8>> = plat::default_roots().0.into_iter().map(|(p, _)| p).collect();
        let folders_only = {
            let g = shared.read().unwrap();
            !g.t.roots.is_empty() && !g.t.roots.iter().any(|r| mounted.contains(g.t.name(r.id)))
        };
        if folders_only {
            return;
        }
        let s = shared.clone();
        std::thread::spawn(move || walk::watch_disks(s));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = shared;
}

fn path_bytes(p: &std::path::Path) -> Vec<u8> {
    let s = p.to_string_lossy();
    // Windows' canonicalize gives \\?\C:\...; keep the plain form people type.
    let s = s.strip_prefix(r"\\?\").filter(|r| r.as_bytes().get(1) == Some(&b':')).unwrap_or(&s);
    s.as_bytes().to_vec()
}

/// Fetch the sizes and dates a names-first read left out, then save.
fn finish_meta(shared: &walk::Shared) {
    let t0 = Instant::now();
    let n = walk::fill_meta(shared);
    if n > 0 {
        save(shared);
        eprintln!("sizes and dates for {n} files fetched in {:.2?}", t0.elapsed());
    }
}

fn cmd_index(args: &[String]) {
    let shared = Arc::new(RwLock::new(Index::new(Table::new())));
    build_index(args, &shared);
    finish_meta(&shared);
}

/// First read, into `shared`. Each disk joins the index the moment it has
/// been read, so searches can start before the slowest disk is done. Where
/// sizes and dates are slow to get, this ends with names only (already saved
/// and searchable); `finish_meta` does the rest.
fn build_index(args: &[String], shared: &walk::Shared) {
    let t0 = Instant::now();
    let (mut roots, skip) = plat::default_roots();
    if !args.is_empty() {
        roots = args
            .iter()
            .map(|a| {
                let p = std::fs::canonicalize(a).unwrap_or_else(|e| {
                    eprintln!("{a}: {e}");
                    std::process::exit(2);
                });
                let b = path_bytes(&p);
                let fs = plat::fs_type(&b);
                (b, fs)
            })
            .collect();
    }
    // Every disk is read at the same time, each into its own table, so the
    // first read takes as long as the slowest disk, not the sum of them.
    shared.write().unwrap().skip = skip.clone();
    std::thread::scope(|s| {
        let skip = &skip;
        for (path, fs) in roots {
            s.spawn(move || {
                let t1 = Instant::now();
                let mut ix = Index::new(Table::new());
                ix.skip = skip.clone();
                let id = ix.add_root(&path, &fs);
                plat::mark_start(&mut ix, id);
                // Threads of its own, so a slow disk holds up no other.
                walk::own_threads(|| ix.scan_root(id));
                eprintln!("{} ({}): {} entries in {:.2?}", String::from_utf8_lossy(&path), fs, ix.t.len(), t1.elapsed());
                let mut g = shared.write().unwrap();
                g.errors += ix.errors;
                g.t.append(ix.t);
                g.kids = None;
            });
        }
    });
    let t2 = Instant::now();
    save(shared);
    let g = shared.read().unwrap();
    let ix = &*g;
    eprintln!(
        "{} entries, {} folders could not be read, saved in {:.2?}, total {:.2?}",
        ix.t.len(), ix.errors, t2.elapsed(), t0.elapsed()
    );
}

fn cmd_serve(args: &[String], browser: bool) {
    // Port 0 asks the system for any free port; the one it picks is
    // announced on the first line of output and in the service file.
    let port: u16 = match args {
        [f, p, ..] if f == "-p" => p.parse().unwrap_or(0),
        _ => 0,
    };
    let info = index_path().with_file_name("service.json");
    if let Some(line) = serve::already_running(&info) {
        println!("{line}");
        eprintln!("already running; that line says where");
        return;
    }
    let listener = match serve::bind(port) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on port {port}: {e}");
            std::process::exit(2);
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    // Answer from the first moment, even while the first read is running:
    // /status says "indexing" until the index is in.
    let loaded = Table::load(&index_path()).ok();
    INDEXING.store(loaded.is_none(), Ordering::Relaxed);
    let mut ix = Index::new(loaded.unwrap_or_else(Table::new));
    ix.skip = plat::default_roots().1;
    let ignore = index_path().parent().map(path_bytes).unwrap_or_default();
    let shared = Arc::new(RwLock::new(ix));
    catch_signals();
    serve::announce(&info, port);
    if browser {
        let url = format!("http://127.0.0.1:{port}/");
        let (cmd, pre): (&str, &[&str]) = if cfg!(target_os = "macos") {
            ("open", &[])
        } else if cfg!(windows) {
            ("cmd", &["/c", "start", ""])
        } else {
            ("xdg-open", &[])
        };
        let _ = std::process::Command::new(cmd).args(pre).arg(url).spawn();
    }
    let s2 = shared.clone();
    let updater = std::thread::spawn(move || {
        if INDEXING.load(Ordering::Relaxed) {
            build_index(&[], &s2);
            INDEXING.store(false, Ordering::Relaxed);
        }
        finish_meta(&s2);
        watch_disks(&s2);
        plat::catch_up(&s2, true, &ignore, &mut save);
    });
    serve::serve(shared.clone(), listener);
    // Only our own: a service started while this one was ending has
    // already written its line there.
    let ours = format!("\"pid\":{},", std::process::id());
    let forget = || {
        if std::fs::read_to_string(&info).is_ok_and(|l| l.contains(&ours)) {
            let _ = std::fs::remove_file(&info);
        }
    };
    // Stopped during the first read: end now. Waiting would mean waiting for
    // the slowest disk (minutes on FAT), and a half-read index must not be
    // saved: the next start would take it as complete. It reads again instead.
    if INDEXING.load(Ordering::Relaxed) {
        forget();
        std::process::exit(0);
    }
    let _ = updater.join();
    save(&shared);
    forget();
}

fn cmd_update(live: bool) {
    let mut ix = Index::new(load());
    ix.skip = plat::default_roots().1;
    let ignore = index_path().parent().map(path_bytes).unwrap_or_default();
    let shared = Arc::new(RwLock::new(ix));
    if live {
        catch_signals();
    }
    finish_meta(&shared);
    if live {
        watch_disks(&shared);
    }
    plat::catch_up(&shared, live, &ignore, &mut save);
    save(&shared);
}

fn human(n: u64) -> String {
    const U: [&str; 5] = ["B", "K", "M", "G", "T"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024.0 && i < 4 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n}B") } else { format!("{v:.1}{}", U[i]) }
}

fn date(ns: i64) -> String {
    // Days-to-date arithmetic (proleptic Gregorian), UTC.
    let secs = ns.div_euclid(1_000_000_000);
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", rem / 3600, rem % 3600 / 60)
}

fn cmd_search(args: &[String]) {
    let (mut limit, mut count, mut long, mut timing, mut match_path) = (1000usize, false, false, false, false);
    let mut words = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "-n" => limit = it.next().and_then(|v| v.parse().ok()).unwrap_or(1000),
            "-c" => count = true,
            "-l" => long = true,
            "-t" => timing = true,
            "-p" => match_path = true,
            _ => words.push(a.clone()),
        }
    }
    let t0 = Instant::now();
    let t = load();
    let t1 = Instant::now();
    let q = search::Query::parse(&words.join(" "), match_path).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let hits = search::search(&t, &q);
    let t2 = Instant::now();
    let out = std::io::stdout();
    let mut out = std::io::BufWriter::new(out.lock());
    if count {
        let _ = writeln!(out, "{}", hits.len());
    } else {
        let (mut buf, mut chain) = (Vec::new(), Vec::new());
        let n = if limit == 0 { hits.len() } else { limit.min(hits.len()) };
        for &id in &hits[..n] {
            t.path_into(id, false, &mut buf, &mut chain);
            if long {
                let i = id as usize;
                let size = if t.is_dir(id) {
                    "-".to_string()
                } else if t.flags[i] & table::F_NOMETA != 0 {
                    "?".to_string()
                } else {
                    human(t.size[i])
                };
                let _ = write!(out, "{:>8}  {}  ", size, date(t.mtime[i]));
            }
            if out.write_all(&buf).is_err() || out.write_all(b"\n").is_err() {
                break;
            }
        }
        if n < hits.len() {
            eprintln!("showing {} of {} matches (-n 0 for all)", n, hits.len());
        }
    }
    let _ = out.flush();
    if timing {
        eprintln!(
            "load {:.1?}, search {:.1?} over {} entries, {} matches",
            t1 - t0, t2 - t1, t.live(), hits.len()
        );
    }
}

fn cmd_stats() {
    let t = load();
    let dirs = (0..t.len() as u32).filter(|&i| t.is_dir(i) && !t.is_dead(i)).count();
    println!("index file: {}", index_path().display());
    println!("entries: {} ({} folders), {} dead, names {}", t.live(), dirs, t.dead, human(t.names.len() as u64));
    for r in &t.roots {
        println!("root {} ({}): change log position {} {}", String::from_utf8_lossy(t.name(r.id)), r.fs, r.cursor, r.cursor_id);
    }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // How often disks that cannot be watched (FAT, exFAT) are read again whole.
    let mut minutes = std::env::var("F4_RELOAD_MINUTES").ok().and_then(|v| v.parse::<f64>().ok());
    if let Some(i) = args.iter().position(|a| a == "--reload") {
        minutes = args.get(i + 1).and_then(|v| v.parse().ok()).or(minutes);
        args.drain(i..(i + 2).min(args.len()));
    }
    if let Some(m) = minutes.filter(|m| *m > 0.0) {
        walk::set_reload_minutes(m);
    }
    match args.first().map(|s| s.as_str()) {
        None | Some("-h") | Some("--help") | Some("help") => println!("{HELP}"),
        Some("index") => cmd_index(&args[1..]),
        Some("serve") => cmd_serve(&args[1..], false),
        Some("ui") => cmd_serve(&args[1..], true),
        Some("update") => cmd_update(false),
        Some("watch") => cmd_update(true),
        Some("stats") => cmd_stats(),
        Some("search") => cmd_search(&args[1..]),
        Some(_) => cmd_search(&args),
    }
}
