//! Fallback for platforms with no dedicated backend yet: plain parallel
//! folder reads, and the folder-date check to catch up.

#![allow(dead_code)]
use crate::walk::{Index, Listing, Shared};
use std::collections::HashSet;
use std::time::Duration;

/// (roots to index with their file system type, every other mount point).
pub fn default_roots() -> (Vec<(Vec<u8>, String)>, HashSet<Vec<u8>>) {
    let mut roots = Vec::new();
    #[allow(unused_mut)] // only filled on Unix
    let mut skip = HashSet::new();
    #[cfg(windows)]
    for c in b'A'..=b'Z' {
        let p = format!("{}:\\", c as char);
        if std::path::Path::new(&p).exists() {
            roots.push((p.into_bytes(), String::new()));
        }
    }
    #[cfg(not(windows))]
    {
        const REAL: &[&str] = &[
            "ext2", "ext3", "ext4", "btrfs", "xfs", "zfs", "f2fs", "vfat", "exfat", "ntfs", "ntfs3", "fuseblk",
            "bcachefs", "reiserfs", "jfs", "hfsplus", "apfs",
        ];
        let text = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
        let mut seen_dev = HashSet::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split(' ').collect();
            if f.len() < 3 {
                continue;
            }
            let on = f[1].replace("\\040", " ").into_bytes();
            // The same device mounted twice is indexed once, at its first mount point.
            if (REAL.contains(&f[2]) && seen_dev.insert(f[0].to_string())) || on == b"/" {
                if !roots.iter().any(|(p, _)| *p == on) {
                    roots.push((on.clone(), f[2].to_string()));
                }
            }
            if on != b"/" {
                skip.insert(on);
            }
        }
        if roots.is_empty() {
            roots.push((b"/".to_vec(), String::new()));
        }
    }
    (roots, skip)
}

pub fn fs_type(_path: &[u8]) -> String {
    String::new()
}

pub fn mark_start(_ix: &mut Index, _root: u32) {}

pub fn list_dir(path: &[u8], out: &mut Listing) -> std::io::Result<()> {
    crate::walk::list_dir_std(path, out)
}

/// A backend that can read a whole volume in bulk (the NTFS file table, say)
/// does it here and returns true; false means "walk the folders".
pub fn scan_root(_ix: &mut Index, _root: u32) -> bool {
    false
}

/// Bring the index up to date. With `live`, keep going until `crate::stopping()`,
/// calling `save` now and then; otherwise return once caught up.
/// `ignore` is a folder whose changes do not count (where the index file is).
pub fn catch_up(shared: &Shared, live: bool, _ignore: &[u8], save: &mut dyn FnMut(&Shared)) {
    let mut tender = crate::walk::Tender::default();
    let all: Vec<usize> = (0..shared.read().unwrap().t.roots.len()).collect();
    let mut first = true;
    loop {
        let changed = tender.tend(shared, &all, first, live && !first);
        first = false;
        if !live {
            return;
        }
        if changed {
            save(shared);
        }
        for _ in 0..10 {
            if crate::stopping() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
