//! The name table: every file and folder name in one block of memory.
//! Layout is "struct of arrays" so a search touches only the name bytes.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::Path;

pub const NO_PARENT: u32 = u32::MAX;
pub const F_DIR: u8 = 1;
pub const F_DEAD: u8 = 2;
/// Size and date not fetched yet (first read took names only).
pub const F_NOMETA: u8 = 4;
pub const SEP: u8 = std::path::MAIN_SEPARATOR as u8;

/// One indexed volume or folder tree. `cursor` and `cursor_id` belong to the
/// change log of that file system (FSEvents id and database UUID on a Mac,
/// USN and journal id on NTFS, and so on).
#[derive(Clone, Debug, Default)]
pub struct Root {
    pub id: u32,
    pub fs: String,
    pub cursor: u64,
    pub cursor_id: String,
}

#[derive(Default)]
pub struct Table {
    /// Name of entry i is `names[off[i]..off[i+1]-1]`, followed by one 0 byte.
    pub names: Vec<u8>,
    /// Same layout as `names`, lowercased, so a search is one byte scan.
    pub lower: Vec<u8>,
    pub off: Vec<u32>,
    pub parent: Vec<u32>,
    pub flags: Vec<u8>,
    pub size: Vec<u64>,
    /// Modified time in nanoseconds since 1970.
    pub mtime: Vec<i64>,
    /// The file system's own number for the entry where a backend needs one
    /// (NTFS file reference number); 0 otherwise.
    pub key: Vec<u64>,
    pub dead: usize,
    pub roots: Vec<Root>,
}

/// Lowercase without changing byte length, so `lower` shares offsets with `names`.
pub fn fold(src: &[u8], dst: &mut Vec<u8>) {
    if src.is_ascii() {
        dst.extend(src.iter().map(|b| b.to_ascii_lowercase()));
        return;
    }
    match std::str::from_utf8(src) {
        Ok(s) => {
            let mut buf = [0u8; 4];
            for c in s.chars() {
                let mut it = c.to_lowercase();
                let l = it.next().unwrap_or(c);
                if it.next().is_none() && l.len_utf8() == c.len_utf8() {
                    dst.extend_from_slice(l.encode_utf8(&mut buf).as_bytes());
                } else {
                    dst.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
                }
            }
        }
        Err(_) => dst.extend(src.iter().map(|b| b.to_ascii_lowercase())),
    }
}

pub fn join(dir: &[u8], name: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(dir.len() + 1 + name.len());
    p.extend_from_slice(dir);
    if p.last() != Some(&SEP) {
        p.push(SEP);
    }
    p.extend_from_slice(name);
    p
}

impl Table {
    pub fn new() -> Self {
        Table { off: vec![0], ..Default::default() }
    }

    pub fn len(&self) -> usize {
        self.parent.len()
    }

    pub fn live(&self) -> usize {
        self.len() - self.dead
    }

    pub fn push(&mut self, parent: u32, name: &[u8], flags: u8, size: u64, mtime: i64) -> u32 {
        let id = self.len() as u32;
        self.names.extend_from_slice(name);
        self.names.push(0);
        fold(name, &mut self.lower);
        self.lower.push(0);
        debug_assert_eq!(self.names.len(), self.lower.len());
        self.off.push(self.names.len() as u32);
        self.parent.push(parent);
        self.flags.push(flags);
        self.size.push(size);
        self.mtime.push(mtime);
        self.key.push(0);
        id
    }

    pub fn name(&self, id: u32) -> &[u8] {
        let i = id as usize;
        &self.names[self.off[i] as usize..self.off[i + 1] as usize - 1]
    }

    pub fn lower_name(&self, id: u32) -> &[u8] {
        let i = id as usize;
        &self.lower[self.off[i] as usize..self.off[i + 1] as usize - 1]
    }

    pub fn is_dir(&self, id: u32) -> bool {
        self.flags[id as usize] & F_DIR != 0
    }

    pub fn is_dead(&self, id: u32) -> bool {
        self.flags[id as usize] & F_DEAD != 0
    }

    /// Full path, built by walking up the parents. `lower` picks the folded names.
    pub fn path_into(&self, id: u32, lower: bool, out: &mut Vec<u8>, chain: &mut Vec<u32>) {
        out.clear();
        chain.clear();
        let mut cur = id;
        while cur != NO_PARENT {
            chain.push(cur);
            cur = self.parent[cur as usize];
        }
        for &c in chain.iter().rev() {
            if !out.is_empty() && out.last() != Some(&SEP) {
                out.push(SEP);
            }
            out.extend_from_slice(if lower { self.lower_name(c) } else { self.name(c) });
        }
    }

    pub fn path(&self, id: u32) -> Vec<u8> {
        let (mut out, mut chain) = (Vec::new(), Vec::new());
        self.path_into(id, false, &mut out, &mut chain);
        out
    }

    /// Put another table's entries after this one's, keeping its folder links
    /// and roots. Used to join disks that were read at the same time.
    pub fn append(&mut self, o: Table) {
        let base = self.len() as u32;
        let nb = self.names.len() as u32;
        self.names.extend_from_slice(&o.names);
        self.lower.extend_from_slice(&o.lower);
        self.off.extend(o.off[1..].iter().map(|&x| x + nb));
        self.parent.extend(o.parent.iter().map(|&p| if p == NO_PARENT { NO_PARENT } else { p + base }));
        self.flags.extend_from_slice(&o.flags);
        self.size.extend_from_slice(&o.size);
        self.mtime.extend_from_slice(&o.mtime);
        self.key.extend_from_slice(&o.key);
        self.dead += o.dead;
        self.roots.extend(o.roots.into_iter().map(|mut r| {
            r.id += base;
            r
        }));
    }

    /// A copy without the dead entries, renumbered. Reads only, so it can be
    /// made while searches go on; the caller swaps it in.
    pub fn compacted(&self) -> Table {
        let n = self.len() - self.dead;
        let mut map = vec![NO_PARENT; self.len()];
        let mut t = Table::new();
        t.names.reserve(self.names.len());
        t.lower.reserve(self.lower.len());
        t.parent.reserve(n);
        t.off.reserve(n);
        t.flags.reserve(n);
        t.size.reserve(n);
        t.mtime.reserve(n);
        t.key.reserve(n);
        for id in 0..self.len() {
            if self.flags[id] & F_DEAD != 0 {
                continue;
            }
            // A parent always has a smaller id than its children: entries are
            // only ever appended, and a child is appended after its parent.
            let p = self.parent[id];
            let (a, b) = (self.off[id] as usize, self.off[id + 1] as usize);
            map[id] = t.parent.len() as u32;
            t.parent.push(if p == NO_PARENT { NO_PARENT } else { map[p as usize] });
            t.names.extend_from_slice(&self.names[a..b]);
            t.lower.extend_from_slice(&self.lower[a..b]);
            t.off.push(t.names.len() as u32);
            t.flags.push(self.flags[id]);
            t.size.push(self.size[id]);
            t.mtime.push(self.mtime[id]);
            t.key.push(self.key[id]);
        }
        t.roots = self.roots.clone();
        for r in &mut t.roots {
            r.id = map[r.id as usize];
        }
        t
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("tmp");
        let mut f = io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp)?);
        f.write_all(MAGIC)?;
        put_u64(&mut f, self.len() as u64)?;
        put_u64(&mut f, self.names.len() as u64)?;
        put_u64(&mut f, self.dead as u64)?;
        put_u64(&mut f, self.roots.len() as u64)?;
        for r in &self.roots {
            put_u64(&mut f, r.id as u64)?;
            put_u64(&mut f, r.cursor)?;
            put_str(&mut f, &r.fs)?;
            put_str(&mut f, &r.cursor_id)?;
        }
        f.write_all(&self.names)?;
        f.write_all(&self.lower)?;
        f.write_all(raw(&self.off))?;
        f.write_all(raw(&self.parent))?;
        f.write_all(&self.flags)?;
        f.write_all(raw(&self.size))?;
        f.write_all(raw(&self.mtime))?;
        f.write_all(raw(&self.key))?;
        f.flush()?;
        drop(f);
        std::fs::rename(&tmp, path)
    }

    pub fn load(path: &Path) -> io::Result<Table> {
        let mut f = std::fs::File::open(path)?;
        let mut magic = [0u8; 8];
        f.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not an index file of this version"));
        }
        let n = get_u64(&mut f)? as usize;
        let nb = get_u64(&mut f)? as usize;
        let dead = get_u64(&mut f)? as usize;
        let nr = get_u64(&mut f)? as usize;
        let mut roots = Vec::new();
        for _ in 0..nr {
            let id = get_u64(&mut f)? as u32;
            let cursor = get_u64(&mut f)?;
            let fs = get_str(&mut f)?;
            let cursor_id = get_str(&mut f)?;
            roots.push(Root { id, fs, cursor, cursor_id });
        }
        let mut t = Table { dead, roots, ..Default::default() };
        t.names = vec![0u8; nb];
        f.read_exact(&mut t.names)?;
        t.lower = vec![0u8; nb];
        f.read_exact(&mut t.lower)?;
        t.off = vec![0u32; n + 1];
        f.read_exact(raw_mut(&mut t.off))?;
        t.parent = vec![0u32; n];
        f.read_exact(raw_mut(&mut t.parent))?;
        t.flags = vec![0u8; n];
        f.read_exact(&mut t.flags)?;
        t.size = vec![0u64; n];
        f.read_exact(raw_mut(&mut t.size))?;
        t.mtime = vec![0i64; n];
        f.read_exact(raw_mut(&mut t.mtime))?;
        t.key = vec![0u64; n];
        f.read_exact(raw_mut(&mut t.key))?;
        Ok(t)
    }
}

const MAGIC: &[u8; 8] = b"FFFidx02";

fn raw<T: Copy>(v: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) }
}

fn raw_mut<T: Copy>(v: &mut [T]) -> &mut [u8] {
    unsafe { std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, std::mem::size_of_val(v)) }
}

fn put_u64(f: &mut impl Write, v: u64) -> io::Result<()> {
    f.write_all(&v.to_le_bytes())
}

fn get_u64(f: &mut impl Read) -> io::Result<u64> {
    let mut b = [0u8; 8];
    f.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn put_str(f: &mut impl Write, s: &str) -> io::Result<()> {
    put_u64(f, s.len() as u64)?;
    f.write_all(s.as_bytes())
}

fn get_str(f: &mut impl Read) -> io::Result<String> {
    let n = get_u64(f)? as usize;
    let mut b = vec![0u8; n];
    f.read_exact(&mut b)?;
    String::from_utf8(b).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad text in index file"))
}

/// Children of each folder. Only the updater needs it, so it is built on
/// demand and not saved.
#[derive(Default)]
pub struct Kids {
    pub map: HashMap<u32, Vec<u32>>,
}

impl Kids {
    pub fn build(t: &Table) -> Kids {
        let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
        for id in 0..t.len() as u32 {
            let p = t.parent[id as usize];
            if p != NO_PARENT && !t.is_dead(id) {
                map.entry(p).or_default().push(id);
            }
        }
        Kids { map }
    }

    pub fn of(&self, id: u32) -> &[u32] {
        self.map.get(&id).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn find(&self, t: &Table, dir: u32, name: &[u8]) -> Option<u32> {
        self.of(dir).iter().copied().find(|&k| t.name(k) == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_keeps_paths() {
        let mut a = Table::new();
        let r = a.push(NO_PARENT, b"/a", F_DIR, 0, 0);
        a.push(r, b"x.txt", 0, 1, 0);
        a.roots.push(Root { id: r, ..Default::default() });
        let mut b = Table::new();
        let r = b.push(NO_PARENT, b"/b", F_DIR, 0, 0);
        let d = b.push(r, b"sub", F_DIR, 0, 0);
        b.push(d, b"y.txt", 0, 2, 0);
        b.roots.push(Root { id: r, ..Default::default() });
        a.append(b);
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(String::from_utf8_lossy(&a.path(4)), format!("/b{sep}sub{sep}y.txt"));
        assert_eq!(String::from_utf8_lossy(&a.path(1)), format!("/a{sep}x.txt"));
        assert_eq!(a.roots[1].id, 2);
        assert_eq!(a.lower_name(4), b"y.txt");
        a.flags[3] |= F_DEAD; // "sub"; its child goes with it in real use
        a.flags[4] |= F_DEAD;
        a.dead = 2;
        let c = a.compacted();
        assert_eq!(c.len(), 3);
        assert_eq!(String::from_utf8_lossy(&c.path(1)), format!("/a{sep}x.txt"));
        assert_eq!(c.roots[1].id, 2);
        assert_eq!(c.name(2), b"/b");
    }
}
