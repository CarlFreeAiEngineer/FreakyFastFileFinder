//! The tray app for Windows (F4.exe) and Linux (F4): the same program, with
//! what it asks of the system in shell.rs (Windows) or shell_linux.rs.
//! On Linux (specs/linux-app.md) the service runs as the user, there is no
//! administrator half, and starting F4 again shows the running one's window.
//!
//! On Windows: a skin over the f4 service, like F4.app on
//! macOS (specs/windows-app.md): the service reads and searches, as
//! administrator when allowed; this app runs as the user and shows the
//! service's search page in a WebView2 window. Opening files happens here,
//! never in the service, so nothing opened from F4 gets administrator rights.
//!
//! `F4.exe --service` is the other half: started as administrator (by the
//! logon task, or once through a UAC prompt), it runs `f4.exe serve` with no
//! console window and waits for it. Layout: F4.exe, bin\f4.exe.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod shell;
#[cfg(not(windows))]
#[path = "shell_linux.rs"]
mod shell;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::window::{Icon as WinIcon, WindowBuilder};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use wry::{WebContext, WebViewBuilder};

/// A program started with no console window of its own (Windows).
fn quiet(program: &std::path::Path) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW
    c
}

const HOTKEY_TEXT: &str = "Ctrl+Alt+F";

enum Ev {
    Tray(TrayIconEvent),
    Menu(MenuEvent),
    Hotkey(GlobalHotKeyEvent),
    Page(String),
    /// The service answers on this port; `fast` says whether it runs as
    /// administrator (None: it was already running, not known).
    Ready(u16, Option<bool>),
    Failed(String),
    /// F4 was started again: show the window (Linux).
    #[cfg_attr(windows, allow(dead_code))]
    Show,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--service") {
        run_service();
        return;
    }
    if args.first().map(String::as_str) == Some("--icon-rgba") {
        // The icon as raw RGBA bytes, for the build script to make image files from.
        let size = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(256);
        let _ = std::io::stdout().write_all(&icon_rgba(size).0);
        return;
    }
    if !shell::first_instance() {
        return;
    }
    shell::init();
    run_app(args.iter().any(|a| a == "--hidden"));
}

/// The service program, bin\f4.exe beside F4.exe (Windows ignores case in
/// names, so f4.exe cannot share a folder with F4.exe).
fn f4_exe() -> PathBuf {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default();
    here.join("bin").join(if cfg!(windows) { "f4.exe" } else { "f4" })
}

/// Where the service keeps its index and service.json (as `f4` decides).
fn data_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
    } else {
        std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"))
    };
    base.join("FreakyFastFileFinder")
}

/// `F4.exe --service`: run the service with no console window, and wait.
fn run_service() {
    let f4 = f4_exe();
    if let Ok(mut c) = quiet(&f4).arg("serve").spawn() {
        let _ = c.wait();
    }
}

/// The port of a service that answers, from service.json.
fn live_port() -> Option<u16> {
    let line = std::fs::read_to_string(data_dir().join("service.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&line).ok()?;
    let port = v["port"].as_u64()? as u16;
    http(port, "GET", "/status").filter(|b| b.contains("\"entries\"")).map(|_| port)
}

/// A tiny HTTP request to the local service; the body of a 200 answer.
fn http(port: u16, method: &str, path: &str) -> Option<String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_millis(300)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(2))).ok()?;
    write!(s, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = Vec::new();
    let _ = s.read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf).into_owned();
    if !text.starts_with("HTTP/1.1 200") {
        return None;
    }
    text.split_once("\r\n\r\n").map(|(_, b)| b.to_string())
}

/// Find a running service, or start one: through the logon task if there is
/// one (no prompt), else as administrator through one UAC prompt, else (the
/// prompt refused) as the user, which is slower but works.
fn start_service() -> Result<(u16, Option<bool>), String> {
    if let Some(p) = live_port() {
        return Ok((p, None));
    }
    let wait = |secs: u64| {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(secs) {
            if let Some(p) = live_port() {
                return Some(p);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        None
    };
    #[cfg(windows)]
    {
        if shell::task_exists() && shell::run_task() {
            if let Some(p) = wait(15) {
                return Ok((p, Some(true)));
            }
        }
        let me = std::env::current_exe().map_err(|e| e.to_string())?;
        if shell::run_as_admin(&me, "--service", false) {
            if let Some(p) = wait(30) {
                return Ok((p, Some(true)));
            }
        }
    }
    let f4 = f4_exe();
    quiet(&f4).arg("serve").spawn().map_err(|e| format!("cannot start {}: {e}", f4.display()))?;
    // On Linux the service always runs as the user: nothing to say about it.
    let fast = if cfg!(windows) { Some(false) } else { None };
    wait(30).map(|p| (p, fast)).ok_or_else(|| "the f4 service did not start".into())
}

const LOADING: &str = "<!doctype html><meta charset=utf-8><body style=\"font:15px system-ui;color:#6b6f76;display:grid;place-items:center;height:90vh\">Starting F4...</body>";

fn run_app(hidden: bool) {
    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    {
        let p = proxy.clone();
        TrayIconEvent::set_event_handler(Some(move |e| {
            let _ = p.send_event(Ev::Tray(e));
        }));
        let p = proxy.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e| {
            let _ = p.send_event(Ev::Menu(e));
        })));
        let p = proxy.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e| {
            let _ = p.send_event(Ev::Hotkey(e));
        }));
    }

    let (rgba, w, h) = icon_rgba(32);
    let window = WindowBuilder::new()
        .with_title("F4: Freaky Fast File Finder")
        .with_inner_size(LogicalSize::new(980.0, 600.0))
        .with_visible(false)
        .with_window_icon(WinIcon::from_rgba(rgba.clone(), w, h).ok())
        .build(&event_loop)
        .expect("window");
    let mut ctx = WebContext::new(Some(data_dir().join("webview")));
    let p = proxy.clone();
    let builder = WebViewBuilder::new_with_web_context(&mut ctx).with_html(LOADING).with_ipc_handler(move |req| {
        let _ = p.send_event(Ev::Page(req.body().clone()));
    });
    #[cfg(windows)]
    let built = builder.build(&window);
    #[cfg(not(windows))]
    let built = {
        // On Linux the page goes inside the window's GTK box (this also works on Wayland).
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        builder.build_gtk(window.default_vbox().expect("the window's box"))
    };
    let webview = built
        .expect("the web view is needed (Windows: Microsoft Edge WebView2 Runtime; Linux: WebKitGTK 4.1)");
    shell::attach(&window, proxy.clone());

    let status = MenuItem::new("Starting the index...", false, None);
    let open_item = MenuItem::new(format!("Open F4\t{HOTKEY_TEXT}"), true, None);
    let login = CheckMenuItem::new("Start at login", true, shell::start_at_login(), None);
    let quit = MenuItem::new("Quit F4", true, None);
    let menu = Menu::new();
    let _ = menu.append_items(&[&open_item, &status, &PredefinedMenuItem::separator(), &login, &PredefinedMenuItem::separator(), &quit]);
    let _tray = TrayIconBuilder::new()
        .with_tooltip(format!("F4: find any file ({HOTKEY_TEXT})"))
        .with_icon(tray_icon::Icon::from_rgba(rgba, w, h).expect("icon"))
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .expect("tray icon");

    let hotkeys = GlobalHotKeyManager::new().ok();
    let hotkey = HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyF);
    if let Some(m) = &hotkeys {
        let _ = m.register(hotkey);
    }

    {
        let p = proxy.clone();
        std::thread::spawn(move || {
            let _ = p.send_event(match start_service() {
                Ok((port, fast)) => Ev::Ready(port, fast),
                Err(e) => Ev::Failed(e),
            });
        });
    }

    let mut port: Option<u16> = None;
    let mut first_show = !hidden;
    let hwnd = shell::hwnd_of(&window);
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        let _keep = (&ctx, &hotkeys);
        let show = |on: bool| {
            if on {
                window.set_visible(true);
                window.set_minimized(false);
                window.set_focus();
                let _ = webview.focus();
                let _ = webview.evaluate_script("var q=document.getElementById('q'); if (q) { q.focus(); q.select(); }");
            } else {
                window.set_visible(false);
            }
        };
        match event {
            Event::NewEvents(tao::event::StartCause::Init) => {
                // First start: show the window, so a new user sees it.
                if first_show {
                    first_show = false;
                    show(true);
                }
            }
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => show(false),
            Event::UserEvent(Ev::Ready(p, fast)) => {
                port = Some(p);
                status.set_text(match fast {
                    Some(true) => "Index: fast (administrator)",
                    Some(false) => "Index: slower (not administrator)",
                    None => "Index: running",
                });
                let _ = webview.load_url(&format!("http://127.0.0.1:{p}/"));
            }
            Event::UserEvent(Ev::Failed(e)) => {
                status.set_text("Index: not running");
                let _ = webview.load_html(&format!("{LOADING}").replace("Starting F4...", &format!("F4 could not start: {e}")));
            }
            Event::UserEvent(Ev::Tray(TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. })) => {
                show(!window.is_visible() || window.is_minimized());
            }
            Event::UserEvent(Ev::Show) => show(true),
            Event::UserEvent(Ev::Hotkey(e)) if e.id == hotkey.id() && e.state == HotKeyState::Pressed => {
                show(!window.is_visible() || !window.is_focused());
            }
            Event::UserEvent(Ev::Menu(e)) => {
                if e.id == open_item.id() {
                    show(true);
                } else if e.id == login.id() {
                    let want = login.is_checked();
                    let me = std::env::current_exe().unwrap_or_default();
                    if !shell::set_start_at_login(&me, want) {
                        login.set_checked(!want);
                    }
                } else if e.id == quit.id() {
                    if let Some(p) = port {
                        let _ = http(p, "POST", "/quit");
                    }
                    *flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(Ev::Page(body)) => page_request(&body, hwnd),
            _ => {}
        }
    });
}

/// A request from the search page (see "app" in src/ui.html).
fn page_request(body: &str, hwnd: isize) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(body) else { return };
    let path = v["path"].as_str().unwrap_or("");
    if path.is_empty() {
        return;
    }
    match v["op"].as_str().unwrap_or("") {
        "open" => shell::open(path),
        "reveal" => shell::reveal(path),
        "terminal" => shell::terminal(path),
        "properties" => shell::properties(path),
        "copy" => shell::clipboard_file(hwnd, path, false),
        "cut" => shell::clipboard_file(hwnd, path, true),
        "drag" => shell::drag(hwnd, path),
        _ => {} // "arm": nothing to do on Windows, the page sends "drag"
    }
}

/// The icon: "F4" in white on a blue rounded square, drawn here so no image
/// file is needed. Returns RGBA bytes, width, height.
pub fn icon_rgba(size: u32) -> (Vec<u8>, u32, u32) {
    const F: [&str; 7] = ["11111", "10000", "10000", "11110", "10000", "10000", "10000"];
    const FOUR: [&str; 7] = ["00010", "00110", "01010", "10010", "11111", "00010", "00010"];
    let n = size as i32;
    let mut px = vec![0u8; (size * size * 4) as usize];
    let r = n / 5; // corner radius
    for y in 0..n {
        for x in 0..n {
            let cx = if x < r { r - x } else if x >= n - r { x - (n - r - 1) } else { 0 };
            let cy = if y < r { r - y } else if y >= n - r { y - (n - r - 1) } else { 0 };
            if cx * cx + cy * cy <= r * r {
                let i = ((y * n + x) * 4) as usize;
                px[i..i + 4].copy_from_slice(&[0x0a, 0x66, 0xd8, 0xff]);
            }
        }
    }
    let s = (n / 16).max(1); // pixels per glyph dot
    let gw = 5 * s;
    let total = gw * 2 + s;
    let x0 = (n - total) / 2;
    let y0 = (n - 7 * s) / 2;
    for (gi, g) in [F, FOUR].iter().enumerate() {
        let gx = x0 + gi as i32 * (gw + s);
        for (row, line) in g.iter().enumerate() {
            for (col, c) in line.bytes().enumerate() {
                if c != b'1' {
                    continue;
                }
                for dy in 0..s {
                    for dx in 0..s {
                        let x = gx + col as i32 * s + dx;
                        let y = y0 + row as i32 * s + dy;
                        let i = ((y * n + x) * 4) as usize;
                        px[i..i + 4].copy_from_slice(&[0xff, 0xff, 0xff, 0xff]);
                    }
                }
            }
        }
    }
    (px, size, size)
}
