# The Windows app: F4.exe

A tray icon (a blue square with "F4") that opens the search window, like voidtools "Everything". It is a skin over the service ([service.md](service.md)), like the Mac app ([mac-app.md](mac-app.md)): all reading and searching is done by `bin\f4.exe`. Code: `win/` (its own Cargo project: `tao` for the window, `wry` for the WebView2 page, `tray-icon`, `global-hotkey`, the `windows` crate for the shell calls), built by `win/build.py`.

The same code is also the Linux app ([linux-app.md](linux-app.md)): `win/src/main.rs` is shared, `shell.rs` is the Windows half, `shell_linux.rs` the Linux half. After a change to `main.rs`, build both.

## Build and install

On Windows, from the repository root:

```
uv run win/build.py             # target/F4-windows/ and target/F4-windows-VERSION.zip
uv run win/build.py --install   # also copies it to %LOCALAPPDATA%\Programs\F4 and starts it
uv run win/build.py --installer # also makes target/F4-Setup-VERSION.exe, the download
```

Needs Rust's MSVC toolchain (`rustup toolchain install stable-x86_64-pc-windows-msvc`) and Microsoft's C++ build tools (`winget install Microsoft.VisualStudio.2022.BuildTools` with the VCTools workload). The MinGW toolchain cannot build the `windows` crate (no `dlltool`). Windows 11 includes the WebView2 runtime; on Windows 10 it may need installing.

Layout: `F4.exe` and `bin\f4.exe`. They cannot share a folder: Windows ignores case in file names.

## The installer

`win/installer.iss` (Inno Setup, `winget install JRSoftware.InnoSetup`) makes `F4-Setup-VERSION.exe`. It installs for the current user with no administrator prompt into `%LOCALAPPDATA%\Programs\F4`, the same folder `--install` uses and the logon task points at, adds a Start menu entry and an entry in Installed apps, and offers to start F4. Before copying it asks a running service to quit (`POST /quit`, since a service running as administrator cannot be ended from an ordinary program) and ends the tray app. Uninstalling also removes the Start at login entry, the logon task (one UAC prompt) and the saved index.

Checked on EmeraldSlate, Dec 13, 2026: a silent install (`/VERYSILENT`) over a running copy with the administrator service replaced both programs, and F4 started again with its index. The download lives in `site/files/` and on the GitHub release ([website.md](website.md)).

## Why two programs, and no Windows service

The fast paths on NTFS (reading the master file table whole, and the USN change journal) need administrator rights. Running the whole app as administrator would be wrong twice over: every file opened from it would open as administrator too, and Windows blocks dragging and the clipboard between an administrator program and Explorer. So:

- **The service** (`f4.exe serve`) runs as administrator when allowed. `F4.exe --service` starts it with no console window and waits for it; that is what gets elevated.
- **The app** (`F4.exe`) runs as the user. It shows the service's search page and does everything that touches the user's session: open, show in Explorer, terminal, Properties, the clipboard, dragging. The page sends these to the app (`window.ipc`), never to the service.

"Everything" uses a Windows service for the same split. A logon task does the job without installing one: **Start at login** (tray menu) makes a task, `F4 indexer`, that runs `F4.exe --service` with highest privileges when the user logs on, through one UAC prompt when it is switched on. After that the service starts as administrator with no prompt, at logon or whenever the app runs the task. The task is made from XML (`win/src/shell.rs`), because schtasks' own switches cannot turn off two defaults that would stop it: not starting on battery, and being ended after 3 days. The app itself starts at login from the `Run` key (HKCU).

## What it does

- **Start:** if a service answers (port from `%LOCALAPPDATA%\FreakyFastFileFinder\service.json`), use it. Else run the logon task if there is one; else ask once, through UAC, to start `F4.exe --service`; if that is refused, run `f4.exe serve` as the user (slower: folder walks and folder dates instead of the file table and journal). The tray menu says which: "Index: fast (administrator)" or "Index: slower (not administrator)".
- **First start** shows the window. After that: click the tray icon, or press **Ctrl+Alt+F** anywhere, to show or hide it. Closing the window hides it.
- **Right-click the tray icon:** Open F4, the index line, Start at login, Quit F4.
- **The page:** the same as on the Mac and in the browser: Enter opens, Ctrl+Enter shows in Explorer, right-click for Open, Open containing folder, Copy, Cut, Copy full path, Copy name, Properties, Open in Terminal (Windows Terminal, else cmd), Move to Recycle Bin.
- **Copy and cut** put the file itself on the clipboard (CF_HDROP with "Preferred DropEffect"), so Ctrl+V in an Explorer folder copies it, or moves it after a cut: unlike Finder, Explorer has a real cut.
- **Dragging a row out:** WebView2 keeps the mouse to itself, so the page notices the pressed mouse moving and asks the app to start a real shell drag (`SHDoDragDrop` with the file's own shell data object). Explorer then copies, or moves with Shift, as for its own files.
- **Quit:** `POST /quit` to the service (it saves the index and ends), then the app ends. Ctrl-C, Ctrl-Break and closing the console also save, since Dec 13, 2026.

## Checked

On EmeraldSlate (Windows 11), Dec 13, 2026, on its own screen: first start (one UAC prompt, then the window, 449,000 entries searchable while FAT32 and exFAT disks were still read), tray menu, Ctrl+Alt+F, Start at login (the task made with no time or battery limits; the next start ran it, no prompt), search (2.5 to 3 ms over 573,000 entries), Enter opening a file as the user (not administrator), Copy then Ctrl+V in Explorer, dragging a row into an Explorer folder on the same drive (copied, the original untouched), a file made after the first read found through the journal, Quit (index saved, every process ended), and the next start loading the saved index at once. Also checked the same day: Cut then Ctrl+V in Explorer (moved), Properties, Open in Terminal (Windows Terminal in the folder, not administrator), Move to Recycle Bin (into the user's own bin), and the UAC prompt refused (the service then runs as the user, the tray says "Index: slower", and a new file showed up within 15 s through the folder dates). Not yet tried: Shift-drag (DesktopIA cannot hold a key during a drag).

## Not done yet

- A file changed during the first read shows up only once every disk has been read (the journal is read after the first read; the same on all systems).
- Fixed Dec 13, 2026: the every-10-minutes whole re-read of FAT and exFAT disks (3 minutes for a 4 TB exFAT disk) held up the journal, so new files on C: stayed unfound meanwhile. It now runs in its own thread (`Tender::background`, src/walk.rs), on Linux too.

- Signing: without a code-signing certificate, SmartScreen warns about an unknown publisher on download.
- A winget package.
- The installer's uninstall has not been run in a test (Dec 13, 2026).
- A disk plugged in while F4 runs is not yet read (that part of the service is macOS only so far).

## Demo recording

`media/demo-windows.gif` and `.webm` were made on EmeraldSlate on Dec 13, 2026, by hand, not by a script: a demo index (`F4_INDEX=...\demo.f4 f4 index C:\Windows "C:\Program Files" "C:\Program Files (x86)" C:\Users\Public\Demo`) served on a fixed port, its `service.json` copied over the app's so F4.exe used it, DesktopIA typing the words, and ffmpeg recording the screen. Then the pauses between words were cut out, and the GIF made with the same settings as `media/record.py`. What tripped it up, for next time:

- ffmpeg must run in the desktop session (a scheduled task with `/it`), not over ssh, and start hidden (through `wscript` and a `.vbs`), or its console window covers F4.
- `gdigrab` gives a frozen picture of the WebView2 page. Use `ddagrab` (Desktop Duplication), then crop to the window.
- Keys sent from a script in that task do not reach F4. DesktopIA's do.

