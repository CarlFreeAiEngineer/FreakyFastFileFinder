# FreakyFastFileFinder (F4)

**F4 finds your file before you can even say the word "coffee".**

You know the file exists. You remember part of its name. With any other search you wait, and wait, long enough to go and make that coffee, and get a list of everything except the thing you wanted.

With F4, you type a few letters, and every matching file on the computer is already on the screen.

Not "searching...". Not a spinning wheel. Four million files answered in 1 to 8 thousandths of a second, faster than the screen can redraw. On macOS, Windows and Linux. On every popular file system.

**macOS**

![F4 on macOS finding freakyfast.txt among a million files in under a millisecond](media/demo.gif)

Real recording, sped up by nothing: a Mac, a million system files, each search under 2 milliseconds. Rebuilt by `uv run media/record.py`.

**Windows**

![F4 on Windows finding freakyfast.txt among 208 thousand files in a few milliseconds](media/demo-windows.gif)

Real recording of the Windows app, sped up by nothing: Windows and Program Files, 208 thousand files, each search 3 to 15 milliseconds on an older PC. How it was made: [specs/windows-app.md](specs/windows-app.md#demo-recording).

**[Download for Mac](https://FreakyFastFileFinder.com/files/F4-0.1.0.zip)** (free, signed and checked by Apple) | **[Download for Windows](https://FreakyFastFileFinder.com/files/F4-Setup-0.1.0.exe)** (free installer; not signed yet, so Windows warns: More info, then Run anyway) | **[Download for Linux](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/releases/download/v0.1.0/f4_0.1.0_amd64.deb)** (free .deb for Debian and Ubuntu; [.tar.gz](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/releases/download/v0.1.0/F4-0.1.0-linux-x86_64.tar.gz) for others; new, tried on one desktop so far) | [All downloads](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/releases/latest) | [Try the search in your browser](https://FreakyFastFileFinder.com) | [How it was engineered](https://FreakyFastFileFinder.com/engineering.html) | hello@FreakyFastFileFinder.com

## Why is finding a file still so hard?

Every computer already knows the name of every file on it. It just will not tell you quickly.

- **Windows file search** crawls, and when it finally finishes, the file you wanted is often not in the list. For most people it simply does not work.
- **Mac Spotlight** is slow to give a straight answer and tricky to steer: it guesses what you mean, mixes in apps and suggestions, and skips whole kinds of files. Asking it for one plain file by name is harder than it should be.
- **The Linux `find` command** is great if you are close to an expert and remember its switches. Even then it walks the whole disk every time, so you still wait.
- **Other "instant" finders** make you do the work first: you tell them which folders to index, and then the indexing takes a geologically long time. Miss a folder, and the file you want is not there.
- **One program finds files instantly:** [voidtools "Everything"](https://www.voidtools.com/). Type three letters and the file is just there; people who use it cannot go back. But it works only on Windows, and it is instant only on NTFS. It probably will not be instant on your external hard drive or your USB stick, and it definitely will not work on a Mac or on Linux.

So the one tool that solved the problem solved it for one kind of disk on one kind of computer.

**F4 is that instant search for everybody:** every popular system, every popular disk format, the built-in disk and the ones you plug in. Nothing to learn. Type part of the name; there is your file.

## With thanks to voidtools "Everything"

"Everything" is one of the best pieces of software ever written, and it has been quietly perfect for well over a decade. It is the bar F4 measures itself against, and the whole goal is to **be as good as "Everything", on every platform and every file system.** F4 is not a copy and is not connected to voidtools; it is written from nothing in Rust, by an admirer. If you live on Windows with NTFS disks, "Everything" is still wonderful, and you should use it. F4 works there too, but it is for everywhere else, and for people who move between systems and want the same reflex under their fingers on all of them.

## What you get

- **Instant, as you type.** Search runs on every keystroke: 1 to 8 milliseconds across 4.1 million files (measured, below).
- **Nothing to set up.** No folders to choose, no settings. F4 reads every drive you have, once, usually in seconds, not minutes: a whole Mac with 4.1 million files in 24 seconds.
- **Ready when you are.** The saved index loads in 36 milliseconds, so it is there the moment the computer starts.
- **Always current.** Files you create, rename or delete show up without you doing anything.
- **Every disk.** The built-in one, external drives and USB sticks. Network folders are not searched. Plug a disk in and it joins while you keep searching.
- **A real search language** when you want one: `ext:jpg;png`, `!draft`, `"budget notes"`, `src/ main.rs`, `regex:^img_\d+`. Plain words when you do not.
- **A Mac app** in the menu bar, signed and checked by Apple: open a file, show it in Finder, copy it, or drag it straight out of the results into any folder.
- **A Windows app** in the tray, like "Everything" (new, Dec 2026, with an installer; not yet signed): Ctrl+Alt+F from anywhere, the fast NTFS reading as administrator while the window runs as you, Explorer copy, cut and drag.
- **A command line** (`f4 invoice 2026`) that answers before the Enter key comes back up.
- **Built for AI agents too.** F4 speaks MCP (the protocol AI agents use to call tools), so an agent can find any file on the machine instantly instead of crawling folders.
- **It only reads.** F4 never changes your files. The one exception is Move to Trash, when you ask for it.

One small Rust program does all of it, the same on all three systems. The search page in the browser and the Mac app are thin skins over it.

Home: https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder (MIT).

## How it works

1. **First read.** All disks are read at the same time, each with the fastest bulk method its file system allows (the NTFS file table, macOS bulk folder reads, and so on). Each disk becomes searchable the moment it is read, so a fast disk never waits for a slow one.
2. **All names in memory.** Every file and folder name sits in one compact block, saved to one file so the next start is instant.
3. **Search is a straight scan** of that block on all processor cores. No clever search structure is needed at this size.
4. **Plugging in a disk.** A disk attached while F4 runs is read in the background and joins the index when done; everything else stays searchable meanwhile (macOS so far). An index of chosen folders (`f4 index FOLDER...`) never grows disks this way.
5. **Staying current.** Disks the system reports changes for stay current live. The rest are checked by folder dates, or, on FAT and exFAT, read again whole every 10 minutes (`--reload MINUTES`) into a separate table that is swapped in when done. Search never waits for any of this.

## Use

```
cargo build --release          # the program is target/release/f4
f4 index                       # first read of all local disks
f4 update                      # catch up with changes
f4 watch                       # stay running and keep current
f4 ui                          # search as you type, in the browser
f4 serve                       # watch, plus the search page and MCP, on a port the system picks
uv run mac/build.py --install  # macOS: build F4.app (menu bar icon), put it in /Applications, start it
uv run win/build.py --install  # Windows: build F4.exe (tray icon), put it in %LOCALAPPDATA%\Programs\F4, start it
uv run linux/build.py --install  # Linux: build F4 (tray icon), put it in ~/.local/opt/F4, start it; also makes a .deb
f4 report budget 2026          # search: every word must match
f4 src/ main.rs                # a word with a slash matches the whole path
f4 -l -n 20 invoice            # sizes and dates, at most 20 results
```

`f4 --help` lists the rest. The index lives in one file (`f4 stats` says where; `F4_INDEX` moves it).

## Status (Dec 9, 2026)

| Platform | First read | Catching up | State |
|---|---|---|---|
| macOS (APFS, HFS+) | Bulk folder reads | FSEvents change log | Working |
| Windows (NTFS) | Raw file table | USN change log | Working |
| Linux (ext4, XFS, Btrfs, exFAT) | Fast folder reads | Live events (root), Btrfs generations, folder dates | Working |
| exFAT, FAT | Folder walk | Folder dates, or full re-read | Works, slow (see below) |

Measured on a Mac with 4.1 million files: search 1 to 8 milliseconds, loading the saved index 36 milliseconds, catching up after changes 0.4 seconds, first read 24 seconds.

## Rules

- `f4` only ever reads the disks it indexes. It writes its own index file, and changes nothing else, with one exception: Move to Trash in the search page, which happens only when a person asks for it and can be undone from the Trash.
- A file system's backend lives in its own source file (`src/mac.rs`, `src/linux.rs`, `src/windows.rs`); the table and search are shared by all.
- Every speed claim in these docs is a measurement, with the machine and file count beside it.

## Detail

- [specs/design.md](specs/design.md): the name table, search, the saved index, and what a backend must provide.
- [specs/search.md](specs/search.md): the search language.
- [specs/service.md](specs/service.md): the HTTP and MCP service a front end or agent talks to.
- [specs/mac-app.md](specs/mac-app.md): the macOS menu bar app, how to build it, and its permissions.
- [specs/windows-app.md](specs/windows-app.md): the Windows tray app, why the index runs as administrator and the window does not.
- [specs/linux-app.md](specs/linux-app.md): the Linux tray app (the same code as the Windows one), what it uses on Linux, what was checked.
- [specs/website.md](specs/website.md): FreakyFastFileFinder.com, how it is built, put live and counted.
- [specs/file-systems.md](specs/file-systems.md): the method used for each file system, measurements, and open questions.

## Like it?

If F4 saves you time, a star on GitHub helps other people find it.

## License

MIT: use it, change it, share it, sell it. See [LICENSE](LICENSE).
