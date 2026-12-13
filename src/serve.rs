//! `f4 serve`: keep the index in memory and current, and answer searches
//! over HTTP on this computer only. Plain JSON for a front end, and MCP (the
//! protocol AI agents use to call tools) on /mcp.

use crate::search::{search, Query};
use crate::walk::{Index, Shared};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

pub struct Ask {
    pub q: String,
    pub limit: usize,
    pub offset: usize,
    pub sort: String,
    pub desc: bool,
    /// Look for every word in the whole path, not only the name.
    pub path: bool,
}

pub fn run_search(ix: &Index, a: &Ask) -> Value {
    let t0 = Instant::now();
    let t = &ix.t;
    let q = match Query::parse(&a.q, a.path) {
        Ok(q) => q,
        Err(e) => return json!({ "error": e }),
    };
    let mut hits = search(t, &q);
    let total = hits.len();
    let cmp: Option<Box<dyn Fn(&u32, &u32) -> std::cmp::Ordering + Sync>> = match a.sort.as_str() {
        "name" => Some(Box::new(|x, y| t.lower_name(*x).cmp(t.lower_name(*y)))),
        "size" => Some(Box::new(|x, y| t.size[*x as usize].cmp(&t.size[*y as usize]))),
        "date" => Some(Box::new(|x, y| t.mtime[*x as usize].cmp(&t.mtime[*y as usize]))),
        _ => None,
    };
    let want = a.offset.saturating_add(a.limit).min(total);
    if let Some(c) = cmp {
        let c = |x: &u32, y: &u32| if a.desc { c(y, x) } else { c(x, y) };
        // Only the part that will be shown needs full sorting.
        if want > 0 && want < total {
            hits.select_nth_unstable_by(want - 1, c);
            hits.truncate(want);
        }
        hits.sort_unstable_by(c);
    } else if a.sort == "path" {
        hits.sort_by_cached_key(|&id| {
            let (mut b, mut ch) = (Vec::new(), Vec::new());
            t.path_into(id, true, &mut b, &mut ch);
            b
        });
        if a.desc {
            hits.reverse();
        }
    }
    let (mut buf, mut chain) = (Vec::new(), Vec::new());
    let results: Vec<Value> = hits
        .iter()
        .skip(a.offset)
        .take(a.limit)
        .map(|&id| {
            t.path_into(id, false, &mut buf, &mut chain);
            let i = id as usize;
            json!({
                "path": String::from_utf8_lossy(&buf),
                "name": String::from_utf8_lossy(t.name(id)),
                "folder": t.is_dir(id),
                // null until the background pass has fetched them
                "size": if t.flags[i] & crate::table::F_NOMETA != 0 { Value::Null } else { json!(t.size[i]) },
                "modified": if t.flags[i] & crate::table::F_NOMETA != 0 { Value::Null } else { json!(t.mtime[i] / 1_000_000_000) },
            })
        })
        .collect();
    json!({ "total": total, "took_ms": t0.elapsed().as_secs_f64() * 1000.0, "results": results })
}

pub fn status(ix: &Index) -> Value {
    let t = &ix.t;
    let roots: Vec<Value> = t
        .roots
        .iter()
        .map(|r| json!({ "path": String::from_utf8_lossy(t.name(r.id)), "file_system": r.fs }))
        .collect();
    json!({ "entries": t.live(), "indexing": crate::indexing(), "roots": roots, "version": env!("CARGO_PKG_VERSION") })
}

fn ask_from(v: &Value) -> Ask {
    let num = |k: &str, d: u64| v.get(k).and_then(|x| x.as_u64().or_else(|| x.as_str()?.parse().ok())).unwrap_or(d) as usize;
    let text = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let flag = |k: &str| match v.get(k) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s == "1" || s == "true",
        _ => false,
    };
    let (desc, path) = (flag("desc"), flag("path"));
    Ask { q: text("q"), limit: num("limit", 100).min(100_000), offset: num("offset", 0), sort: text("sort"), desc, path }
}

fn tools() -> Value {
    json!([
        {
            "name": "search",
            "description": "Find files and folders on this computer by name. Every word in q must match; a word matches file names, and a word containing a slash matches the whole path. Also: \"quoted phrase\", !not, *.txt patterns, ext:jpg;png, regex:EXPR (name), pathregex:EXPR (whole path). Case is ignored. Answers in milliseconds.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "q": { "type": "string", "description": "Words to look for, separated by spaces" },
                    "limit": { "type": "integer", "description": "Most results to return (default 100)" },
                    "offset": { "type": "integer", "description": "Results to skip (for paging)" },
                    "sort": { "type": "string", "enum": ["", "name", "path", "size", "date"] },
                    "desc": { "type": "boolean", "description": "Largest or newest first" },
                    "path": { "type": "boolean", "description": "Look for every word in the whole path, not only the file name" }
                },
                "required": ["q"]
            }
        },
        {
            "name": "open",
            "description": "Open a file or folder with its usual program, or with reveal, show it in the file manager.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Full path, as search returned it" },
                    "reveal": { "type": "boolean", "description": "Show it in its folder instead of opening it" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "status",
            "description": "How many files are indexed, which disks, and whether the first read is still running.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ])
}

/// One JSON-RPC message in, one answer out (None for a notification).
fn mcp(shared: &Shared, req: &Value) -> Option<Value> {
    let id = req.get("id")?.clone();
    let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(json!({}));
    let result = match method {
        "initialize" => json!({
            "protocolVersion": params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or("2025-06-18"),
            "capabilities": { "tools": {} },
            "serverInfo": { "name": "FreakyFastFileFinder", "version": env!("CARGO_PKG_VERSION") }
        }),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            let ix = shared.read().unwrap();
            let out = match params.get("name").and_then(|n| n.as_str()) {
                Some("search") => run_search(&ix, &ask_from(&args)),
                Some("status") => status(&ix),
                Some("open") => {
                    let ok = open_path(args["path"].as_str().unwrap_or(""), args["reveal"].as_bool().unwrap_or(false));
                    if ok { json!({ "ok": true }) } else { json!({ "error": "no such file" }) }
                }
                _ => {
                    return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32602, "message": "no such tool" } }));
                }
            };
            let bad = out.get("error").is_some();
            json!({ "content": [{ "type": "text", "text": out.to_string() }], "structuredContent": out, "isError": bad })
        }
        _ => return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "no such method" } })),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() && s.is_char_boundary(i + 1) && s.is_char_boundary(i + 3) => {
                match u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_local(host: &str) -> bool {
    let h = host.trim().trim_start_matches("http://").trim_start_matches("https://");
    let h = h.rsplit_once(':').map(|(a, p)| if p.chars().all(|c| c.is_ascii_digit()) { a } else { h }).unwrap_or(h);
    matches!(h, "localhost" | "127.0.0.1" | "[::1]")
}

fn respond(s: &mut TcpStream, code: &str, body: &[u8]) -> std::io::Result<()> {
    respond_as(s, code, "application/json", body)
}

fn respond_as(s: &mut TcpStream, code: &str, kind: &str, body: &[u8]) -> std::io::Result<()> {
    write!(s, "HTTP/1.1 {code}\r\nContent-Type: {kind}\r\nCache-Control: no-store\r\nContent-Length: {}\r\n\r\n", body.len())?;
    s.write_all(body)
}

/// Open a file with its usual program, or show it in the file manager.
fn open_path(path: &str, reveal: bool) -> bool {
    use std::process::Command;
    let p = std::path::Path::new(path);
    if !p.is_absolute() || !p.exists() {
        return false;
    }
    let mut c;
    if cfg!(target_os = "macos") {
        c = Command::new("open");
        if reveal {
            c.arg("-R");
        }
        c.arg(p);
    } else if cfg!(windows) {
        if reveal {
            c = Command::new("explorer");
            c.arg(format!("/select,{path}"));
        } else {
            c = Command::new("explorer");
            c.arg(p);
        }
    } else {
        c = Command::new("xdg-open");
        c.arg(if reveal { p.parent().unwrap_or(p) } else { p });
    }
    c.spawn().is_ok()
}

/// Other things the search page can do with a file. "trash" is the one
/// request that changes anything on a disk; it can be undone from the Trash.
fn act(path: &str, action: &str) -> bool {
    use std::process::Command;
    let p = std::path::Path::new(path);
    if !p.is_absolute() || p.symlink_metadata().is_err() {
        return false;
    }
    let folder = if p.is_dir() { p } else { p.parent().unwrap_or(p) };
    match action {
        // Preview without opening the file's program.
        "quicklook" if cfg!(target_os = "macos") => Command::new("qlmanage").arg("-p").arg(p).stderr(std::process::Stdio::null()).stdout(std::process::Stdio::null()).spawn().is_ok(),
        "terminal" => {
            if cfg!(target_os = "macos") {
                Command::new("open").args(["-a", "Terminal"]).arg(folder).spawn().is_ok()
            } else if cfg!(windows) {
                Command::new("cmd").args(["/c", "start", "", "cmd", "/k"]).current_dir(folder).spawn().is_ok()
            } else {
                Command::new("x-terminal-emulator").current_dir(folder).spawn().is_ok()
            }
        }
        "trash" => {
            let done = |c: &mut Command| c.status().is_ok_and(|s| s.success());
            if cfg!(target_os = "macos") {
                // /usr/bin/trash came with macOS 14; before that, ask Finder.
                if std::path::Path::new("/usr/bin/trash").exists() {
                    done(Command::new("/usr/bin/trash").arg(p))
                } else {
                    done(Command::new("osascript")
                        .args(["-e", "on run a", "-e", "tell application \"Finder\" to delete (POSIX file (item 1 of a) as alias)", "-e", "end run"])
                        .arg(p))
                }
            } else if cfg!(windows) {
                let kind = if p.is_dir() { "DeleteDirectory" } else { "DeleteFile" };
                let script = format!(
                    "Add-Type -AssemblyName Microsoft.VisualBasic; [Microsoft.VisualBasic.FileIO.FileSystem]::{kind}($env:F4_PATH,'OnlyErrorDialogs','SendToRecycleBin')"
                );
                done(Command::new("powershell").args(["-NoProfile", "-Command", &script]).env("F4_PATH", p))
            } else {
                done(Command::new("gio").arg("trash").arg(p))
            }
        }
        _ => false,
    }
}

fn serve_conn(shared: &Shared, stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    stream.set_nodelay(true)?;
    let mut out = stream.try_clone()?;
    let mut rd = BufReader::new(stream);
    loop {
        let mut line = String::new();
        if rd.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let mut parts = line.split_whitespace();
        let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
        let (mut len, mut local) = (0usize, true);
        loop {
            let mut h = String::new();
            if rd.read_line(&mut h)? == 0 || h.trim().is_empty() {
                break;
            }
            if let Some((k, v)) = h.split_once(':') {
                match k.to_ascii_lowercase().as_str() {
                    "content-length" => len = v.trim().parse().unwrap_or(0),
                    // A web page on some other site must not be able to query
                    // the user's file names through their browser.
                    "host" | "origin" => local &= is_local(v),
                    _ => {}
                }
            }
        }
        if len > 1 << 20 {
            return respond(&mut out, "413 Payload Too Large", b"{}");
        }
        let mut body = vec![0u8; len];
        rd.read_exact(&mut body)?;
        if !local {
            respond(&mut out, "403 Forbidden", br#"{"error":"local requests only"}"#)?;
            continue;
        }
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        match (method.as_str(), path) {
            ("GET", "/search") | ("GET", "/status") => {
                let mut v = serde_json::Map::new();
                for kv in query.split('&').filter(|x| !x.is_empty()) {
                    let (k, val) = kv.split_once('=').unwrap_or((kv, ""));
                    v.insert(unescape(k), Value::String(unescape(val)));
                }
                let ix = shared.read().unwrap();
                let r = if path == "/status" { status(&ix) } else { run_search(&ix, &ask_from(&Value::Object(v))) };
                drop(ix);
                respond(&mut out, "200 OK", r.to_string().as_bytes())?;
            }
            ("GET", "/") => respond_as(&mut out, "200 OK", "text/html; charset=utf-8", include_bytes!("ui.html"))?,
            ("POST", "/open") => {
                let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
                let ok = open_path(v["path"].as_str().unwrap_or(""), v["reveal"].as_bool().unwrap_or(false));
                respond(&mut out, if ok { "200 OK" } else { "404 Not Found" }, json!({ "ok": ok }).to_string().as_bytes())?;
            }
            // Stop and save, for a front end that cannot send Ctrl-C.
            ("POST", "/quit") => {
                crate::request_stop();
                respond(&mut out, "200 OK", b"{\"ok\":true}")?;
            }
            ("POST", "/act") => {
                let v: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
                let ok = act(v["path"].as_str().unwrap_or(""), v["action"].as_str().unwrap_or(""));
                respond(&mut out, if ok { "200 OK" } else { "404 Not Found" }, json!({ "ok": ok }).to_string().as_bytes())?;
            }
            ("POST", "/mcp") => match serde_json::from_slice::<Value>(&body) {
                Ok(Value::Array(a)) => {
                    let rs: Vec<Value> = a.iter().filter_map(|m| mcp(shared, m)).collect();
                    if rs.is_empty() {
                        respond(&mut out, "202 Accepted", b"")?;
                    } else {
                        respond(&mut out, "200 OK", Value::Array(rs).to_string().as_bytes())?;
                    }
                }
                Ok(m) => match mcp(shared, &m) {
                    Some(r) => respond(&mut out, "200 OK", r.to_string().as_bytes())?,
                    None => respond(&mut out, "202 Accepted", b"")?,
                },
                Err(_) => respond(
                    &mut out,
                    "400 Bad Request",
                    br#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"not JSON"}}"#,
                )?,
            },
            (_, "/mcp") => respond(&mut out, "405 Method Not Allowed", b"{}")?,
            _ => respond(&mut out, "404 Not Found", br#"{"error":"try /search?q=words, /status, or POST /mcp"}"#)?,
        }
    }
}

pub fn bind(port: u16) -> std::io::Result<TcpListener> {
    let l = TcpListener::bind(("127.0.0.1", port))?;
    l.set_nonblocking(true)?;
    Ok(l)
}

fn info_line(port: u16) -> String {
    json!({
        "port": port,
        "pid": std::process::id(),
        "url": format!("http://127.0.0.1:{port}/"),
        "mcp": format!("http://127.0.0.1:{port}/mcp"),
    })
    .to_string()
}

/// Tell the world which port the system picked: one line of JSON as the
/// first line of standard output (for a program that started us), and the
/// same line in a file beside the index (for a program that did not).
pub fn announce(file: &std::path::Path, port: u16) {
    let line = info_line(port);
    println!("{line}");
    let _ = std::io::stdout().flush();
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(file, &line) {
        eprintln!("cannot write {}: {e}", file.display());
    }
    eprintln!("search page: http://127.0.0.1:{port}/   (also /search?q=..., /status, MCP at /mcp)");
}

/// If the service file names a port where an f4 service answers, return
/// the file's line. A file left behind by a crash fails this test.
pub fn already_running(file: &std::path::Path) -> Option<String> {
    let line = std::fs::read_to_string(file).ok()?;
    let v: Value = serde_json::from_str(&line).ok()?;
    let port = v["port"].as_u64()? as u16;
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    s.set_read_timeout(Some(Duration::from_millis(1000))).ok()?;
    write!(s, "GET /status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = [0u8; 2048];
    let n = s.read(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf[..n]);
    (text.starts_with("HTTP/1.1 200") && text.contains("\"entries\"")).then(|| line.trim().to_string())
}

/// Answer requests until the program is asked to stop.
pub fn serve(shared: Shared, l: TcpListener) {
    while !crate::stopping() {
        match l.accept() {
            Ok((s, _)) => {
                let shared = shared.clone();
                let _ = s.set_nonblocking(false);
                std::thread::spawn(move || {
                    let _ = serve_conn(&shared, s);
                });
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}
