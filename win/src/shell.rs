//! What F4.exe asks of Windows: opening and showing files, the clipboard,
//! dragging a file out, the logon task, and one prompt for administrator.

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, OleInitialize};
use windows::Win32::System::Threading::{CreateMutexW, GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    BHID_DataObject, DROPFILES, IShellItem, SEE_MASK_NOCLOSEPROCESS, SHCreateItemFromParsingName, SHDoDragDrop, SHELLEXECUTEINFOW,
    SHOP_FILEPATH, SHObjectProperties, ShellExecuteExW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};
use windows::core::{HSTRING, PCWSTR, w};

const NO_WINDOW: u32 = 0x0800_0000;
const TASK: &str = "F4 indexer";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// False if another F4.exe is already running for this user.
pub fn first_instance() -> bool {
    unsafe {
        let h = CreateMutexW(None, true, w!("Local\\FreakyFastFileFinder-tray"));
        // The handle is kept for the life of the program on purpose.
        h.is_ok() && GetLastError() != ERROR_ALREADY_EXISTS
    }
}

/// Dragging and the clipboard need OLE on the window's thread.
pub fn init() {
    unsafe {
        let _ = OleInitialize(None);
    }
}

/// Nothing to hook up on Windows (Linux listens here for a second start).
pub fn attach(_w: &tao::window::Window, _proxy: tao::event_loop::EventLoopProxy<crate::Ev>) {}

pub fn hwnd_of(w: &tao::window::Window) -> isize {
    use tao::platform::windows::WindowExtWindows;
    w.hwnd() as isize
}

fn hwnd(h: isize) -> HWND {
    HWND(h as *mut _)
}

fn quiet(cmd: &str) -> Command {
    let mut c = Command::new(cmd);
    c.creation_flags(NO_WINDOW);
    c
}

fn ok(c: &mut Command) -> bool {
    c.status().is_ok_and(|s| s.success())
}

pub fn open(path: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
    }
}

/// Show the file selected in an Explorer window.
pub fn reveal(path: &str) {
    let _ = Command::new("explorer").raw_arg(format!("/select,\"{path}\"")).spawn();
}

/// A terminal in the file's folder: Windows Terminal if there is one.
pub fn terminal(path: &str) {
    let p = Path::new(path);
    let dir = if p.is_dir() { p } else { p.parent().unwrap_or(p) };
    if Command::new("wt.exe").arg("-d").arg(dir).spawn().is_err() {
        let _ = quiet("cmd").args(["/c", "start", "", "cmd", "/k"]).current_dir(dir).spawn();
    }
}

/// Explorer's Properties window for the file.
pub fn properties(path: &str) {
    unsafe {
        let _ = SHObjectProperties(None, SHOP_FILEPATH, &HSTRING::from(path), PCWSTR::null());
    }
}

/// Put the file itself on the clipboard (CF_HDROP), as Explorer's Copy or
/// Cut does: Ctrl+V in a folder then copies it, or moves it after a cut.
pub fn clipboard_file(owner: isize, path: &str, cut: bool) {
    let wide: Vec<u16> = path.encode_utf16().chain([0, 0]).collect();
    let head = std::mem::size_of::<DROPFILES>();
    unsafe {
        let Ok(files) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, head + wide.len() * 2) else { return };
        let p = GlobalLock(files) as *mut u8;
        if p.is_null() {
            return;
        }
        let df = p as *mut DROPFILES;
        (*df).pFiles = head as u32;
        (*df).fWide = true.into();
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, p.add(head), wide.len() * 2);
        let _ = GlobalUnlock(files);

        let Ok(effect) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 4) else { return };
        let e = GlobalLock(effect) as *mut u32;
        if e.is_null() {
            return;
        }
        *e = if cut { DROPEFFECT_MOVE.0 } else { DROPEFFECT_COPY.0 | DROPEFFECT_LINK.0 };
        let _ = GlobalUnlock(effect);

        if OpenClipboard(Some(hwnd(owner))).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        let _ = SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(files.0)));
        let fmt = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        let _ = SetClipboardData(fmt, Some(HANDLE(effect.0)));
        let _ = CloseClipboard();
        let _: HGLOBAL = files; // owned by the clipboard now
    }
}

/// Start a real file drag of `path`: the folder it is dropped on copies it,
/// or moves it with Shift held. Returns when dropped. Explorer's own rule
/// (move on the same drive) would let a slip move a system file, so the drag
/// says it prefers a copy, as the Mac app does.
pub fn drag(owner: isize, path: &str) {
    unsafe {
        let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(path), None) else { return };
        let Ok(data) = item.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) else { return };
        if let Ok(h) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 4) {
            let e = GlobalLock(h) as *mut u32;
            if !e.is_null() {
                *e = DROPEFFECT_COPY.0;
                let _ = GlobalUnlock(h);
                let fmt = FORMATETC {
                    cfFormat: RegisterClipboardFormatW(w!("Preferred DropEffect")) as u16,
                    ptd: std::ptr::null_mut(),
                    dwAspect: DVASPECT_CONTENT.0,
                    lindex: -1,
                    tymed: TYMED_HGLOBAL.0 as u32,
                };
                let med = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: h }, pUnkForRelease: std::mem::ManuallyDrop::new(None) };
                let _ = data.SetData(&fmt, &med, true);
            }
        }
        let effects: DROPEFFECT = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        let _ = SHDoDragDrop(Some(hwnd(owner)), &data, None, effects);
    }
}

/// Run a program as administrator, through the UAC prompt. With `wait`,
/// wait for it and report whether it succeeded; else whether it started.
pub fn run_as_admin(program: &Path, args: &str, wait: bool) -> bool {
    let file = HSTRING::from(program.as_os_str());
    let params = HSTRING::from(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if ShellExecuteExW(&mut info).is_err() {
            return false; // refused, or no administrator to ask
        }
        let h = info.hProcess;
        if h.is_invalid() {
            return !wait;
        }
        let mut code = 0u32;
        let good = if wait {
            WaitForSingleObject(h, INFINITE);
            GetExitCodeProcess(h, &mut code).is_ok() && code == 0
        } else {
            true
        };
        let _ = CloseHandle(h);
        good
    }
}

pub fn task_exists() -> bool {
    ok(quiet("schtasks").args(["/query", "/tn", TASK]))
}

/// Run the logon task now: the service starts as administrator, no prompt.
pub fn run_task() -> bool {
    ok(quiet("schtasks").args(["/run", "/tn", TASK]))
}

fn run_key_set() -> bool {
    ok(quiet("reg").args(["query", RUN_KEY, "/v", "F4"]))
}

pub fn start_at_login() -> bool {
    task_exists() && run_key_set()
}

/// Start at login: a task that starts the service as administrator when the
/// user logs on (made once, through one UAC prompt), and the Run key that
/// starts this app as the user. Returns true if the change took.
pub fn set_start_at_login(me: &Path, on: bool) -> bool {
    let schtasks = Path::new(r"C:\Windows\System32\schtasks.exe");
    if on {
        let xml = std::env::temp_dir().join("f4-task.xml");
        if write_utf16(&xml, &task_xml(me)).is_err() {
            return false;
        }
        let made = task_exists() || run_as_admin(schtasks, &format!("/create /tn \"{TASK}\" /xml \"{}\" /f", xml.display()), true);
        let _ = std::fs::remove_file(&xml);
        if !made || !task_exists() {
            return false;
        }
        ok(quiet("reg").args(["add", RUN_KEY, "/v", "F4", "/t", "REG_SZ", "/d", &format!("\"{}\"", me.display()), "/f"]))
    } else {
        let _ = quiet("reg").args(["delete", RUN_KEY, "/v", "F4", "/f"]).status();
        if task_exists() {
            run_as_admin(schtasks, &format!("/delete /tn \"{TASK}\" /f"), true);
        }
        !task_exists()
    }
}

fn write_utf16(path: &Path, text: &str) -> std::io::Result<()> {
    let mut b = vec![0xFF, 0xFE];
    for u in text.encode_utf16() {
        b.extend_from_slice(&u.to_le_bytes());
    }
    std::fs::write(path, b)
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The logon task. Written as XML because schtasks' own switches cannot turn
/// off the defaults that would stop it: not starting on battery, and being
/// ended after 3 days.
fn task_xml(me: &Path) -> String {
    let user = format!("{}\\{}", std::env::var("USERDOMAIN").unwrap_or_default(), std::env::var("USERNAME").unwrap_or_default());
    let user = xml_escape(&user);
    let exe = xml_escape(&me.display().to_string());
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>F4 (Freaky Fast File Finder): keeps the file index current, as administrator for speed.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{exe}</Command><Arguments>--service</Arguments></Exec></Actions>
</Task>
"#
    )
}
