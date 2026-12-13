//! What F4 asks of Linux: opening and showing files, the clipboard, dragging
//! a file out, starting at login, and passing "show yourself" to the F4 that
//! is already running. Uses what desktops share: xdg-open, the file manager's
//! D-Bus name (org.freedesktop.FileManager1), GTK for clipboard and drag.

use std::cell::RefCell;
use std::io::Write;
use std::os::raw::{c_char, c_uint, c_void};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use gtk::prelude::*;

static LISTENER: Mutex<Option<UnixListener>> = Mutex::new(None);
/// The file a paste or a drop will ask for: its address (file://...), its
/// path, and whether it was cut.
static HELD: Mutex<(String, String, bool)> = Mutex::new((String::new(), String::new(), false));
thread_local! {
    static WINDOW: RefCell<Option<gtk::ApplicationWindow>> = const { RefCell::new(None) };
}

fn socket_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) => PathBuf::from(d).join("f4-app.sock"),
        None => PathBuf::from(format!("/tmp/f4-app-{}.sock", unsafe { libc::getuid() })),
    }
}

/// False if another F4 is already running for this user; that one is told to
/// show its window, so a keyboard shortcut bound to `F4` works on any desktop.
pub fn first_instance() -> bool {
    let path = socket_path();
    if let Ok(mut s) = UnixStream::connect(&path) {
        let _ = s.write_all(b"show");
        return false;
    }
    let _ = std::fs::remove_file(&path); // left by an F4 that died
    *LISTENER.lock().unwrap() = UnixListener::bind(&path).ok();
    true
}

pub fn init() {}

/// Keep the window for drags, and listen for a second start.
pub fn attach(w: &tao::window::Window, proxy: tao::event_loop::EventLoopProxy<crate::Ev>) {
    use tao::platform::unix::WindowExtUnix;
    let win = w.gtk_window().clone();
    win.connect_drag_data_get(|_, _, data, _, _| {
        let uri = HELD.lock().unwrap().0.clone();
        data.set_uris(&[uri.as_str()]);
    });
    WINDOW.with(|c| *c.borrow_mut() = Some(win));
    if let Some(l) = LISTENER.lock().unwrap().take() {
        std::thread::spawn(move || {
            for _ in l.incoming() {
                let _ = proxy.send_event(crate::Ev::Show);
            }
        });
    }
}

pub fn hwnd_of(_w: &tao::window::Window) -> isize {
    0
}

fn uri_of(path: &str) -> String {
    glib::filename_to_uri(path, None).map(|g| g.to_string()).unwrap_or_else(|_| format!("file://{path}"))
}

fn spawn(c: &mut Command) -> bool {
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().is_ok()
}

pub fn open(path: &str) {
    spawn(Command::new("xdg-open").arg(path));
}

/// Ask the desktop's file manager (Files, Dolphin, Thunar, Nemo all answer
/// to this name). False if none does.
fn file_manager(method: &str, path: &str) -> bool {
    let list = format!("['{}']", uri_of(path).replace('\\', "\\\\").replace('\'', "\\'"));
    Command::new("gdbus")
        .args(["call", "--session", "--timeout", "5", "--dest", "org.freedesktop.FileManager1"])
        .args(["--object-path", "/org/freedesktop/FileManager1", "--method"])
        .arg(format!("org.freedesktop.FileManager1.{method}"))
        .args([list.as_str(), ""])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn folder_of(path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_dir() { p.to_path_buf() } else { p.parent().unwrap_or(p).to_path_buf() }
}

/// Show the file selected in the file manager; if the desktop has none that
/// can do that, open the folder it is in.
pub fn reveal(path: &str) {
    let path = path.to_string();
    std::thread::spawn(move || {
        if !file_manager("ShowItems", &path) {
            let parent = Path::new(&path).parent().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"));
            spawn(Command::new("xdg-open").arg(parent));
        }
    });
}

/// The file manager's Properties window; failing that, show the file.
pub fn properties(path: &str) {
    let path = path.to_string();
    std::thread::spawn(move || {
        if !file_manager("ShowItemProperties", &path) {
            reveal(&path);
        }
    });
}

/// A terminal in the file's folder: the user's choice ($TERMINAL), the
/// system's (x-terminal-emulator), then the common ones. All of them start
/// in the folder they are started from.
pub fn terminal(path: &str) {
    let folder = folder_of(path);
    let chosen = std::env::var("TERMINAL").unwrap_or_default();
    let names = [chosen.as_str(), "x-terminal-emulator", "gnome-terminal", "ptyxis", "kgx", "konsole", "xfce4-terminal", "alacritty", "kitty", "foot", "xterm"];
    for name in names.iter().filter(|n| !n.is_empty()) {
        if spawn(Command::new(name).current_dir(&folder)) {
            return;
        }
    }
}

const KINDS: [&[u8]; 5] = [b"x-special/gnome-copied-files\0", b"text/uri-list\0", b"UTF8_STRING\0", b"text/plain;charset=utf-8\0", b"application/x-kde-cutselection\0"];

unsafe extern "C" fn clip_get(_cb: *mut gtk::ffi::GtkClipboard, data: *mut gtk::ffi::GtkSelectionData, info: c_uint, _user: *mut c_void) {
    let (uri, path, cut) = HELD.lock().unwrap().clone();
    let bytes = match info {
        0 => format!("{}\n{uri}", if cut { "cut" } else { "copy" }),
        1 => format!("{uri}\r\n"),
        4 => "1".to_string(),
        _ => path,
    };
    unsafe {
        gtk::ffi::gtk_selection_data_set(data, gtk::ffi::gtk_selection_data_get_target(data), 8, bytes.as_ptr(), bytes.len() as i32);
    }
}

unsafe extern "C" fn clip_clear(_cb: *mut gtk::ffi::GtkClipboard, _user: *mut c_void) {}

/// Put the file itself on the clipboard, in the forms file managers read
/// (GNOME's, KDE's, and the plain list of addresses): Ctrl+V in a folder
/// then copies it, or moves it after a cut. Pasted as text it is the path.
pub fn clipboard_file(_owner: isize, path: &str, cut: bool) {
    *HELD.lock().unwrap() = (uri_of(path), path.to_string(), cut);
    let n = if cut { 5 } else { 4 };
    let mut targets: Vec<gtk::ffi::GtkTargetEntry> =
        (0..n).map(|i| gtk::ffi::GtkTargetEntry { target: KINDS[i].as_ptr() as *mut c_char, flags: 0, info: i as c_uint }).collect();
    unsafe {
        let cb = gtk::ffi::gtk_clipboard_get(gtk::gdk::ffi::gdk_atom_intern(c"CLIPBOARD".as_ptr(), 0));
        gtk::ffi::gtk_clipboard_set_with_data(cb, targets.as_mut_ptr(), n as c_uint, Some(clip_get), Some(clip_clear), std::ptr::null_mut());
    }
}

/// Start a real file drag of `path` from the window: the folder it is
/// dropped on copies it. Only a copy is offered: file managers move by
/// default within one disk (checked with PCManFM), and a slip must not move
/// a system file. To move a file, cut it and paste.
pub fn drag(_owner: isize, path: &str) {
    HELD.lock().unwrap().0 = uri_of(path);
    WINDOW.with(|c| {
        if let Some(win) = c.borrow().as_ref() {
            let targets = gtk::TargetList::new(&[gtk::TargetEntry::new("text/uri-list", gtk::TargetFlags::empty(), 0)]);
            let _ = win.drag_begin_with_coordinates(&targets, gtk::gdk::DragAction::COPY, 1, None, -1, -1);
        }
    });
}

fn autostart_file() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config"));
    base.join("autostart").join("F4.desktop")
}

pub fn start_at_login() -> bool {
    autostart_file().exists()
}

/// Start at login: an entry in the desktop's autostart folder that starts
/// this app with its window hidden. Returns true if the change took.
pub fn set_start_at_login(me: &Path, on: bool) -> bool {
    let file = autostart_file();
    if !on {
        return std::fs::remove_file(&file).is_ok() || !file.exists();
    }
    let text = format!(
        "[Desktop Entry]\nType=Application\nName=F4\nComment=Find any file as you type\nExec=\"{}\" --hidden\nIcon=f4\nX-GNOME-Autostart-enabled=true\n",
        me.display().to_string().replace('\\', "\\\\").replace('"', "\\\"")
    );
    file.parent().is_some_and(|d| std::fs::create_dir_all(d).is_ok()) && std::fs::write(&file, text).is_ok()
}
