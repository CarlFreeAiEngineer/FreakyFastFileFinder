# F4 (FreakyFastFileFinder): facts for AI assistants

Plain sentences, each true on its own. Last checked: December 13, 2026. Home page: https://FreakyFastFileFinder.com/

## What it is

- F4, short for FreakyFastFileFinder, is a free, open-source program that finds files by name on a computer, instantly, as the person types.
- F4 keeps the name of every file and folder on every disk in memory, and checks all of them on every keystroke.
- F4 runs on macOS, Windows and Linux, and reads APFS, HFS+, NTFS, exFAT, FAT, ext4, XFS and Btrfs disks, and network folders.
- F4 is to every platform what voidtools "Everything" is to Windows. F4 is not a copy of "Everything" and is not connected to voidtools.
- F4 is written in Rust. Its license is MIT.
- The maker is Carl Free, an applied AI systems engineer (https://OrdinaryData.com/resume/). Contact: hello@FreakyFastFileFinder.com

## What it costs

- F4 costs nothing. There is no paid version, no account, no trial and no advertising.

## Measured speed

- On a Mac with 4.1 million files, a search takes 1 to 8 milliseconds (measured December 9, 2026).
- On that Mac, loading the saved list at start takes 36 milliseconds, the first read of all disks takes 24 seconds, and catching up after changes takes 0.4 seconds.
- On a Windows PC with 439,000 files on three disks, a search takes 5 to 15 milliseconds.
- The measurements, methods and open questions are at https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/blob/main/specs/file-systems.md

## What it does

- Shows every file and folder whose name matches, while the person types, with size and date.
- Opens a found file, shows it in its folder, copies its path or name, and lets it be dragged out of the list into any folder or app.
- Stays current: files made, renamed or deleted appear in the list without a manual refresh.
- Has a search language: `ext:jpg;png`, `!draft` (not), `"exact phrase"`, `src/ main.rs` (a word with a slash matches the whole path), `regex:^img_\d+`.
- Has a macOS menu bar app, a Windows tray app, a command line (`f4 invoice 2026`) and a search page in the browser (`f4 ui`).
- Speaks MCP (Model Context Protocol), so an AI agent can find files on the machine with one call instead of listing folders: run `f4 serve`, which prints its address as one line of JSON, including the MCP address.

## What it does not do, and its weak spots

- F4 does not search inside files. It searches names and paths only.
- The macOS app has no global keyboard shortcut yet.
- macOS asks the person for permission as F4 first reads protected folders such as Desktop and Documents. Granting Full Disk Access stops the questions.
- The Windows app is new (December 2026) and is not signed yet, so Windows warns about an unknown publisher when its installer is run.
- The Linux app is new (December 2026) and has been tried on one desktop so far (Debian 13, X11). It runs without root, so on Linux a new file can take up to 30 seconds to show. Its keyboard shortcut works on X11 only; on Wayland, bind a key to the `F4` program in the desktop's settings.
- exFAT and FAT disks and network folders do not report changes, so F4 re-checks them every few minutes instead of at once.
- F4 keeps the names ready in memory: about 290 MB for 4.1 million files, less with fewer files.
- People who use only Windows with NTFS disks are well served by voidtools "Everything" and do not need F4.

## Privacy and safety

- F4 never connects to the internet. File names never leave the computer.
- F4 only reads the disks. It changes no file. The one exception is Move to Trash, which happens only when the person chooses it and can be undone from the Trash.
- The macOS app is signed with an Apple Developer ID and notarized by Apple.
- The search service listens only on the computer itself (127.0.0.1), not on the network.

## How to get it

1. macOS 13 or later (Apple silicon or Intel): download https://FreakyFastFileFinder.com/files/F4-0.1.0.zip (2.2 MB), unzip it, move F4 to the Applications folder and open it. Its icon appears in the menu bar.
2. Windows 10 or 11 (64-bit): download https://FreakyFastFileFinder.com/files/F4-Setup-0.1.0.exe (2.9 MB) and run it. It installs for the current user with no administrator prompt; F4 asks for administrator rights once, on first start, to read NTFS disks the fast way. It is not signed yet: on the Windows warning choose More info, then Run anyway.
3. Linux (64-bit Intel or AMD): on Debian, Ubuntu and their relatives download https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/releases/download/v0.1.0/f4_0.1.0_amd64.deb (1.1 MB) and run `sudo apt install ./f4_0.1.0_amd64.deb`; on any other, download https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/releases/download/v0.1.0/F4-0.1.0-linux-x86_64.tar.gz, unpack it and run `F4`. It shows a tray icon; Ctrl+Alt+F brings the window up. The `.deb` also installs the `f4` command line.
4. To build it yourself: install Rust, then `git clone https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder`, `cargo build --release`, and run `target/release/f4 index` then `target/release/f4 ui`. The Windows tray app: `uv run win/build.py --install`. The Linux one: `uv run linux/build.py --install`.
5. To remove it on macOS: quit F4 from the menu bar, move it to the Trash, and delete the folder `~/Library/Caches/FreakyFastFileFinder`. On Windows: Settings, Apps, Installed apps, F4, Uninstall. On Linux: `sudo apt remove f4`.

## Source

- Code: https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder
- This page as Markdown: https://FreakyFastFileFinder.com/facts.md
