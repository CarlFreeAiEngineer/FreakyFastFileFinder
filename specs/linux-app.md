# The Linux app: F4

The same tray app as on Windows ([windows-app.md](windows-app.md)), built for Linux: a window with the search page, a tray icon, and a keyboard shortcut. It is a skin over the service ([service.md](service.md)): all reading and searching is done by `bin/f4`. First built and checked Dec 13, 2026.

Code: `win/` is the tray app for both systems (the folder kept its name). `win/src/main.rs` is shared; what the app asks of the system is in `win/src/shell.rs` (Windows) and `win/src/shell_linux.rs` (Linux).

## Build and install

On Linux, from the repository root:

```
uv run linux/build.py             # target/F4-linux/, target/F4-VERSION-linux-ARCH.tar.gz, target/f4_VERSION_ARCH.deb
uv run linux/build.py --install   # also copies it to ~/.local/opt/F4, adds it to the apps menu, starts it
```

Needs:

- Rust 1.92 or newer. Debian 13's own Rust (1.85) is too old for the window library, so use rustup, in the account's own folder: it leaves the system's Rust alone for others.
- `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev libxdo-dev`

The `.deb` puts the app in `/usr/lib/f4/`, with `F4` (the app) and `f4` (the command line) on the PATH, an apps-menu entry and an icon. It asks for: `libwebkit2gtk-4.1-0, libgtk-3-0, libayatana-appindicator3-1, libxdo3, xdg-utils`. The `.tar.gz` is the same files in one folder: run `./F4`.

Not made yet: an AppImage (one file that runs on most systems), an `.rpm`, an ARM build (the script names the files by the machine it runs on, so building on an ARM machine should work; untested).

## How it differs from Windows

- **No administrator half.** The service runs as the user, started by the app when none answers, and told to quit when the app quits. So changes are found by the folder-date check every 30 seconds, not by live events: those need root (`sudo f4 serve`, see [file-systems.md](file-systems.md)). Open: a way to give the service that right without running a window as root, such as a systemd unit.
- **Starting F4 again shows the window.** The first F4 listens on a socket (`$XDG_RUNTIME_DIR/f4-app.sock`); a second start tells it "show" and exits. This is the way in on desktops where a program cannot have a global shortcut (Wayland): bind a key to `F4` in the desktop's own settings.
- **The shortcut Ctrl+Alt+F** works on X11 only. If it cannot be set, nothing is said.
- **The tray icon** needs a desktop that shows them. GNOME shows none without an extension, so there the window (apps menu, or a bound key) is the way in. A click on the icon opens its menu; it cannot toggle the window as on Windows.
- **Start at login** writes `~/.config/autostart/F4.desktop`, which starts `F4 --hidden` (no window until asked).
- **Closing the window** hides it; "Quit F4" in the tray menu ends the app and the service.

## What the right-click menu does

| Action | How |
|---|---|
| Open | `xdg-open` |
| Open containing folder | the file manager's D-Bus name, `org.freedesktop.FileManager1.ShowItems`; else `xdg-open` the folder |
| Properties | `ShowItemProperties` on the same name; else as "Open containing folder" |
| Open in Terminal | `$TERMINAL`, `x-terminal-emulator`, then common ones, started in the folder |
| Copy, Cut | GTK clipboard: GNOME's, KDE's and the plain address list; as text, the path |
| Drag out | a GTK drag of the file's address, offering copy only |
| Move to Trash | the service: `gio trash` |

A drag offers only a copy on purpose: PCManFM moved the file when a move was also offered (same disk), and a slip must not move a system file. To move a file, cut and paste.

## Checked

Dec 13, 2026, Debian 13 in AgentVM, X11 with Openbox, PCManFM and xfce4-terminal, 298,765 entries (first read 5 seconds), driven with `xdotool`:

- Search as you type: a new file found; 2 to 4 milliseconds.
- Right-click menu shows; "Open containing folder" opened the folder; "Open in Terminal" opened a terminal in the file's folder; "Properties" fell back to showing the folder (PCManFM has no Properties call).
- Ctrl+C put the file on the clipboard in all four forms; Ctrl+X added the cut marks. Pasting into a file manager was not tried.
- Dragging a result to a PCManFM folder copied the file there; the original stayed.
- Delete moved the file to the trash.
- `F4 --hidden` showed no window; starting `F4` again showed it, with still one F4 running. Closing the window left F4 running. Ctrl+Alt+F brought the window back.
- The `.deb` builds and `apt` accepts it in a dry run; it was not installed.
- The Windows build still compiles (`cargo check --target x86_64-pc-windows-msvc`); it was not run on Windows after this change.

Not checked: GNOME, KDE, Wayland, any other distribution; Enter to open a file; the tray menu's items; pressing Ctrl+Alt+F while the window has focus did not hide it (on Windows it does).
