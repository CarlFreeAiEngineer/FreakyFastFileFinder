//! Search: one pass over the lowercased name block, split across all cores.

use crate::table::{fold, Table, NO_PARENT, SEP};
use memchr::memmem::Finder;
use rayon::prelude::*;

/// A test that is run only on entries that passed the fast scan.
enum Check {
    /// The text must (or with `neg`, must not) appear in the name or path.
    Sub { needle: Vec<u8>, path: bool, neg: bool },
    /// The whole name or path must match a pattern with `*` and `?`.
    Glob { pat: Vec<u8>, path: bool, neg: bool },
    /// The name must end in one of these, each stored with its leading dot.
    Ext(Vec<Vec<u8>>),
    /// A regular expression, tested against the name or path as written
    /// on disk (the expression itself is told to ignore case).
    Regex { re: regex::bytes::Regex, path: bool, neg: bool },
}

/// The query language (see specs/search.md):
/// words separated by spaces must all match; `"two words"` keeps a space;
/// a word with a slash looks at the whole path; `!word` must not match;
/// `*` and `?` make a word a pattern for the whole name; `ext:jpg;png`;
/// `regex:EXPR` for the name and `pathregex:EXPR` for the whole path.
pub struct Query {
    /// Pieces of text every match's name must contain, longest first. The
    /// first one drives the scan.
    subs: Vec<Vec<u8>>,
    /// Plain text (no slash in it) looked for anywhere in the path: it must
    /// (or with the flag, must not) be in the name or in a folder above.
    anywhere: Vec<(Vec<u8>, bool)>,
    checks: Vec<Check>,
}

fn tokens(q: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    for c in q.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

impl Query {
    /// With `match_path`, every word is looked for in the whole path, not
    /// only the name. `path:word` does the same for one word.
    pub fn parse(q: &str, match_path: bool) -> Result<Query, String> {
        let mut anywhere = Vec::new();
        let mut subs: Vec<Vec<u8>> = Vec::new();
        let mut checks = Vec::new();
        for tok in tokens(q) {
            let (neg, word) = match tok.strip_prefix('!') {
                Some(w) if !w.is_empty() => (true, w),
                _ => (false, tok.as_str()),
            };
            let (word, in_path) = match word.get(..5) {
                Some(p) if p.eq_ignore_ascii_case("path:") && word.len() > 5 => (&word[5..], true),
                _ => (word, match_path),
            };
            let mut f = Vec::new();
            fold(word.as_bytes(), &mut f);
            let re_at = if f.starts_with(b"regex:") {
                Some((6, in_path))
            } else if f.starts_with(b"pathregex:") {
                Some((10, true))
            } else {
                None
            };
            if let Some((at, path)) = re_at {
                let re = regex::bytes::RegexBuilder::new(&word[at..])
                    .case_insensitive(true)
                    .build()
                    .map_err(|e| format!("bad regular expression: {e}"))?;
                checks.push(Check::Regex { re, path, neg });
                continue;
            }
            if let Some(list) = f.strip_prefix(b"ext:") {
                let exts: Vec<Vec<u8>> = list
                    .split(|&b| b == b';' || b == b',')
                    .filter(|e| !e.is_empty())
                    .map(|e| [b".", e.strip_prefix(b".").unwrap_or(e)].concat())
                    .collect();
                if exts.len() == 1 {
                    subs.push(exts[0].clone());
                }
                if !exts.is_empty() {
                    checks.push(Check::Ext(exts));
                }
                continue;
            }
            let has_sep = f.contains(&SEP) || f.contains(&b'/');
            let path = in_path || has_sep;
            for b in f.iter_mut() {
                if *b == b'/' {
                    *b = SEP;
                }
            }
            if f.contains(&b'*') || f.contains(&b'?') {
                if !neg && !path {
                    // The fixed pieces of the pattern must appear in the name.
                    subs.extend(f.split(|&b| b == b'*' || b == b'?').filter(|p| !p.is_empty()).map(|p| p.to_vec()));
                }
                checks.push(Check::Glob { pat: f, path, neg });
            } else if !neg && !path {
                subs.push(f);
            } else if path && !has_sep {
                anywhere.push((f, neg));
            } else {
                checks.push(Check::Sub { needle: f, path, neg });
            }
        }
        // Longest piece first: it is the rarest, so it makes the best first filter.
        subs.sort_by_key(|t| std::cmp::Reverse(t.len()));
        subs.dedup();
        Ok(Query { subs, anywhere, checks })
    }
}

/// Pattern match where `*` is any run of bytes and `?` is any one byte.
fn glob(pat: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let (mut star, mut mark) = (usize::MAX, 0);
    while t < text.len() {
        if p < pat.len() && (pat[p] == b'?' || pat[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pat.len() && pat[p] == b'*' {
            star = p;
            mark = t;
            p += 1;
        } else if star != usize::MAX {
            p = star + 1;
            mark += 1;
            t = mark;
        } else {
            return false;
        }
    }
    pat[p..].iter().all(|&b| b == b'*')
}

const CHUNK: usize = 1 << 16;

/// For each entry: does `needle` appear in its name or in the name of any
/// folder above it? One fast scan for the names, then one pass down the
/// table (a parent always comes before its children).
fn in_path(t: &Table, needle: &[u8]) -> Vec<bool> {
    let only = Query { subs: vec![needle.to_vec()], anywhere: Vec::new(), checks: Vec::new() };
    let mut hit = vec![false; t.len()];
    for id in search(t, &only) {
        hit[id as usize] = true;
    }
    for id in 0..t.len() {
        let p = t.parent[id];
        if !hit[id] && p != NO_PARENT && hit[p as usize] {
            hit[id] = true;
        }
    }
    hit
}

/// Searches get their own worker threads, so they never wait behind
/// background reading (which uses rayon's shared pool).
fn pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .thread_name(|i| format!("search-{i}"))
            .build()
            .expect("cannot start search threads")
    })
}

pub fn search(t: &Table, q: &Query) -> Vec<u32> {
    pool().install(|| search_in_pool(t, q))
}

fn search_in_pool(t: &Table, q: &Query) -> Vec<u32> {
    let n = t.len();
    let maps: Vec<(Vec<bool>, bool)> = q.anywhere.iter().map(|(w, neg)| (in_path(t, w), *neg)).collect();
    let rest: Vec<Finder> = q.subs.iter().skip(1).map(|x| Finder::new(x)).collect();
    let pivot = q.subs.first().map(|x| Finder::new(x));
    let need_path = q.checks.iter().any(|c| matches!(c, Check::Sub { path: true, .. } | Check::Glob { path: true, .. }));
    let need_raw_path = q.checks.iter().any(|c| matches!(c, Check::Regex { path: true, .. }));
    let nchunks = n.div_ceil(CHUNK);
    let parts: Vec<Vec<u32>> = (0..nchunks)
        .into_par_iter()
        .map(|c| {
            let (a, b) = (c * CHUNK, ((c + 1) * CHUNK).min(n));
            let mut out = Vec::new();
            let (mut buf, mut raw, mut chain) = (Vec::new(), Vec::new(), Vec::new());
            let mut check = |id: u32, out: &mut Vec<u32>| {
                if t.is_dead(id) || !maps.iter().all(|(m, neg)| m[id as usize] != *neg) {
                    return;
                }
                let name = t.lower_name(id);
                if !rest.iter().all(|f| f.find(name).is_some()) {
                    return;
                }
                if need_path {
                    t.path_into(id, true, &mut buf, &mut chain);
                }
                if need_raw_path {
                    t.path_into(id, false, &mut raw, &mut chain);
                }
                for c in &q.checks {
                    let ok = match c {
                        Check::Sub { needle, path, neg } => {
                            memchr::memmem::find(if *path { &buf } else { name }, needle).is_some() != *neg
                        }
                        Check::Glob { pat, path, neg } => glob(pat, if *path { &buf } else { name }) != *neg,
                        Check::Ext(exts) => exts.iter().any(|e| name.ends_with(e)),
                        Check::Regex { re, path, neg } => re.is_match(if *path { &raw } else { t.name(id) }) != *neg,
                    };
                    if !ok {
                        return;
                    }
                }
                out.push(id);
            };
            match &pivot {
                Some(f) => {
                    let (s, e) = (t.off[a] as usize, t.off[b] as usize);
                    let offs = &t.off[a..=b];
                    let mut from = 0usize;
                    let hay = &t.lower[s..e];
                    while let Some(p) = f.find(&hay[from..]) {
                        let pos = (s + from + p) as u32;
                        // Entry that holds this byte, then jump past it.
                        let i = offs.partition_point(|&o| o <= pos) - 1;
                        check((a + i) as u32, &mut out);
                        from = offs[i + 1] as usize - s;
                        if from >= hay.len() {
                            break;
                        }
                    }
                }
                None => {
                    for id in a..b {
                        check(id as u32, &mut out);
                    }
                }
            }
            out
        })
        .collect();
    parts.concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::{F_DIR, NO_PARENT};

    fn names(t: &Table, q: &str) -> Vec<String> {
        search(t, &Query::parse(q, false).unwrap()).iter().map(|&i| String::from_utf8_lossy(t.name(i)).into_owned()).collect()
    }

    #[test]
    fn query_language() {
        let mut t = Table::new();
        let root = t.push(NO_PARENT, if cfg!(windows) { b"C:\\" } else { b"/" }, F_DIR, 0, 0);
        let docs = t.push(root, b"Docs", F_DIR, 0, 0);
        t.push(docs, b"Budget 2026.xlsx", 0, 1, 0);
        t.push(docs, b"budget notes.txt", 0, 1, 0);
        t.push(root, b"photo.JPG", 0, 1, 0);
        t.push(root, b"\xc3\x89t\xc3\xa9.txt", 0, 1, 0); // "Ete" with accents
        assert_eq!(names(&t, "budget"), ["Budget 2026.xlsx", "budget notes.txt"]);
        assert_eq!(names(&t, "BUDGET 2026"), ["Budget 2026.xlsx"]);
        assert_eq!(names(&t, "\"budget notes\""), ["budget notes.txt"]);
        assert_eq!(names(&t, "budget !notes"), ["Budget 2026.xlsx"]);
        assert_eq!(names(&t, "ext:jpg"), ["photo.JPG"]);
        assert_eq!(names(&t, "ext:jpg;txt !budget"), ["photo.JPG", "\u{c9}t\u{e9}.txt"]);
        assert_eq!(names(&t, "b*.txt"), ["budget notes.txt"]);
        assert_eq!(names(&t, "*.xls"), Vec::<String>::new());
        assert_eq!(names(&t, "docs/ budget"), ["Budget 2026.xlsx", "budget notes.txt"]);
        assert_eq!(names(&t, "\u{e9}t\u{e9}"), ["\u{c9}t\u{e9}.txt"]);
        assert_eq!(names(&t, "").len(), 6);
        assert_eq!(names(&t, r"regex:^budget\s\d{4}"), ["Budget 2026.xlsx"]);
        assert_eq!(names(&t, r"regex:\.(jpe?g|txt)$ !regex:^b"), ["photo.JPG", "\u{c9}t\u{e9}.txt"]);
        assert_eq!(names(&t, r"pathregex:docs.budget.*txt$"), ["budget notes.txt"]);
assert!(Query::parse("regex:(", false).is_err());
        let p = |q: &str| -> Vec<String> {
            search(&t, &Query::parse(q, true).unwrap()).iter().map(|&i| String::from_utf8_lossy(t.name(i)).into_owned()).collect()
        };
        assert_eq!(p("docs"), ["Docs", "Budget 2026.xlsx", "budget notes.txt"]);
        assert_eq!(p("docs notes"), ["budget notes.txt"]);
        assert_eq!(p("docs !notes"), ["Docs", "Budget 2026.xlsx"]);
        assert_eq!(p("!docs ext:txt"), ["\u{c9}t\u{e9}.txt"]);
        assert_eq!(p("regex:docs.budget.*txt$"), ["budget notes.txt"]);
        assert_eq!(names(&t, "path:docs 2026"), ["Budget 2026.xlsx"]);
    }
}
