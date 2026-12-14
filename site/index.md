# Find any file before you finish typing its name.

F4 is a free file finder for Mac, Windows and Linux. It knows the name of every file on every disk you own, and searches all of them on every letter you type.

Download for
[Mac](https://FreakyFastFileFinder.com/files/F4-0.1.0.zip)
[Windows](https://FreakyFastFileFinder.com/files/F4-Setup-0.1.0.exe)
[Linux](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/releases/download/v0.1.0/f4_0.1.0_amd64.deb)

[Download for Windows, free](https://FreakyFastFileFinder.com/files/F4-Setup-0.1.0.exe)

On the page there is a live search box here: it searches 490,452 real file names from a Mac's system folders, in the visitor's browser, and shows the count and the time taken.

Every kind of disk you own: the built-in one, external drives, USB sticks, memory cards. Nothing to set up and no folders to pick. F4 reads them all, once, usually in seconds, and each disk is searchable the moment it is read.

## Why is finding a file still so hard?

You saved it last Tuesday. You remember half the name. So you ask your computer, the machine that put the file on the disk in the first place, where it is.

And you wait. Then you do what people did in 1995: open folders, one at a time, and look.

The absurd part is that your computer has known the name of every file all along. It simply cannot say them fast enough.

**Windows file search** crawls, and when it finally finishes, the file you wanted is often not in the list. For most people it simply does not work.

**Mac Spotlight** answers with a web search, two emails and a dictionary entry. It guesses what you mean, skips whole kinds of files, and a plain file by name is harder than it should be.

**The Linux find command** is great if you are close to an expert and remember its switches. Even then it walks the whole disk every time, so you still wait.

**Other "instant" finders** make you do the work first: you tell them which folders to index, and then the indexing takes a geologically long time.

**One program finds files instantly:** voidtools "Everything". But it works only on Windows, and it is instant only on NTFS. It probably will not be instant on your external drive or your USB stick, and it definitely will not work on a Mac or on Linux.

**F4 is that instant search for everybody.** It reads every name once, and answers each keystroke by checking every single one. There is no "searching...". The list is already there when your finger comes off the key.

[Video: F4 on a Mac: typing wallpaper, ext:heic, python and freakyfast, the list changing on every letter](https://FreakyFastFileFinder.com/media/demo-mac.webm)

[Video: F4 on Windows: typing wallpaper, ext:dll, notepad and freakyfast.txt](https://FreakyFastFileFinder.com/media/demo-windows.webm)

On a Mac
On Windows

## A real recording, not sped up

A Mac, about one million system files, each search under 2 milliseconds. The counter at the bottom of the window is the real time taken.

The Windows app on an older PC: 208 thousand files, each search 3 to 15 milliseconds.

[Download for Mac](https://FreakyFastFileFinder.com/files/F4-0.1.0.zip)
[Download for Windows](https://FreakyFastFileFinder.com/files/F4-Setup-0.1.0.exe)
[Download for Linux](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/releases/download/v0.1.0/f4_0.1.0_amd64.deb)

## Found. Now use it.

![F4's results with the right-click menu open on freakyfast.txt: Open, Open containing folder, Copy full path, Copy name, Quick Look, Open in Terminal, Move to Trash](https://FreakyFastFileFinder.com/img/right-click.webp)

### Enter opens it. Or drag it out.

Finding the file is half the job. Press Enter and it opens. Drag it out of the list into a folder, an email or a chat window, and it is there.

Copy it, copy its path, peek at it, open a terminal in its folder, show it in Finder or Explorer. You never leave the list to go looking for the thing you just found.

![F4 searching for ext:heic;jpg wallpaper: four pictures found among 1,043,441 items in 0.6 milliseconds](https://FreakyFastFileFinder.com/img/search-language.webp)

### Say exactly what you mean

Plain words work. When you want more, there is a small search language.

```
ext:jpg;png holiday    only pictures
invoice !draft         not the drafts
"budget notes"         the exact phrase
src/ main.rs           match the folder too
regex:^img_\d+         for the brave
```

![The F4 window on Windows 11 showing search results](https://FreakyFastFileFinder.com/media/demo-windows.jpg)

### The same reflex on every computer

A menu bar app on the Mac. A tray app on Windows that opens with Ctrl+Alt+F from anywhere. A command line on all three systems that answers before the Enter key comes back up.

Saved a second ago? It is in the list. New, renamed and deleted files show up without you doing anything.

```
$ f4 invoice 2026
/Users/you/Documents/2026/invoice-march.pdf
/Users/you/Documents/2026/invoice-april.pdf

$ f4 serve
{"port": 53210, "pid": 4711,
 "url": "http://127.0.0.1:53210/",
 "mcp": "http://127.0.0.1:53210/mcp"}
```

### Your AI agent stops wandering

An AI agent looking for a file usually crawls folder after folder, burning time and tokens. F4 speaks MCP (the way AI agents call tools), so the agent asks once and gets the answer.

## Measured, not promised

1 to 8
:   milliseconds to search 4.1 million files, on every keystroke.

36
:   milliseconds to load the saved list when the computer starts.

24
:   seconds for the first read of a whole Mac. Once.

0.4
:   seconds to catch up on everything that changed while F4 was off.

0
:   dollars, accounts, trials or connections to the internet.

## Why it is this fast

**It reads the directories the fastest way possible for each disk format.** All disks are read at the same time, so a fast disk never waits for a slow one.

**Each keystroke checks every name.** There is nothing to rebuild when files change, and checking them all is simply faster than the screen can redraw.

One small program, written in Rust, does all of it, the same on all three systems. The decisions, the measurements and the bugs that measuring caught are in [how it was engineered](https://FreakyFastFileFinder.com/engineering.html).

Measured on a Mac with 4.1 million files, December 9, 2026. Every speed on this page is a measurement, with the machine and the file count beside it. The methods and the weak spots are [written down in the open](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/blob/main/specs/file-systems.md).

- Free and open source, MIT license
- Mac, Windows and Linux
- It only reads your files

## With thanks to "Everything"

If you have used voidtools "Everything" on Windows, you already know this feeling. You type three letters, the file is just there, and every other file search is ruined forever. It is one of the best pieces of software ever written.

F4 exists to take that feeling everywhere: every platform, every disk format. It is not a copy and is not connected to voidtools. It is written from nothing, by an admirer. If you live on Windows with ordinary Windows disks, "Everything" is still wonderful, and you should use it.

"Everything" is now available everywhere, all the time.

## What it does not do

- **It does not search inside files.** Names and paths only. For the words inside a document, Spotlight is the tool.
- **The Mac app has no keyboard shortcut yet** to open it from anywhere. It lives in the menu bar; click it.
- **macOS will ask permission** as the first read reaches your Desktop, Documents and similar folders. Full Disk Access in System Settings stops the questions.
- **The Windows app is new** and not yet signed. Windows will warn about an unknown publisher when you run the installer: choose More info, then Run anyway.
- **The Linux app is brand new** (December 2026) and has been tried on one desktop so far. On Linux, a new file can take up to 30 seconds to show.
- **Camera cards update more slowly**: they are checked every so often instead of the moment a file changes.
- **It does not search network folders.** Only disks attached to the computer.

## Questions

Is F4 really free?

Yes. Free and open source, under the MIT license. No paid version, no account, no trial.

Is there an "Everything" for Mac?

That is what F4 is for: the same instant file-name search, on a Mac. It is not a copy and is not connected to voidtools.

How is it different from Spotlight?

Spotlight guesses what you want from apps, documents, mail and the web. F4 does one thing: it shows every file whose name matches, at once, and lets nothing else in.

Does it send my file names anywhere?

No. F4 never connects to the internet. The list stays in one file on your own computer.

Can it change or delete my files?

It only reads. The one exception is Move to Trash, only when you choose it, and the Trash can undo it.

Is it safe to run?

The Mac app is signed with an Apple Developer ID and checked by Apple (notarized). The whole source is public, so anyone can read exactly what it does.

How do I get it on Windows or Linux?

Windows 10 and 11: [download the installer](https://FreakyFastFileFinder.com/files/F4-Setup-0.1.0.exe) and run it. It is not signed yet, so Windows warns about an unknown publisher: choose More info, then Run anyway. Linux (64-bit Intel or AMD): Debian, Ubuntu and their relatives, [download the .deb](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/releases/download/v0.1.0/f4_0.1.0_amd64.deb) and install it with `sudo apt install ./f4_0.1.0_amd64.deb`; any other, [download the .tar.gz](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/releases/download/v0.1.0/F4-0.1.0-linux-x86_64.tar.gz), unpack it and run F4. The app is new and has been tried on one desktop so far. Ctrl+Alt+F brings the window up; where that does nothing, bind a key of your own to F4.

How do I remove it?

On a Mac, quit it from the menu bar and drag F4 to the Trash. Its saved list is one folder, FreakyFastFileFinder, in your Library's Caches folder. On Windows, uninstall it from Installed apps in Settings.

Why the name?

Freaky Fast File Finder: four Fs.

Who made it?

[Carl Free](https://ordinarydata.com/resume/?s=f4-site), an engineer who builds private, production-grade AI systems, and who missed "Everything" on his Mac badly enough to write this. He is looking for his next role; [how F4 was engineered](https://FreakyFastFileFinder.com/engineering.html) is the long answer.

Your computer already knows where every file is. Now it can tell you. Download F4 for:

[macOS 13 or later. 2.2 MB, signed and checked by Apple. No account.
Mac download](https://FreakyFastFileFinder.com/files/F4-0.1.0.zip)
[Windows 10 and 11. A 2.9 MB installer, not signed yet (choose More info, then Run anyway). No account.
Windows download](https://FreakyFastFileFinder.com/files/F4-Setup-0.1.0.exe)
[Debian, Ubuntu and relatives: a 1.1 MB .deb. Others: the .tar.gz under Questions. New, tried on one desktop so far. No account.
Linux download](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/releases/download/v0.1.0/f4_0.1.0_amd64.deb)

If F4 saves you time, [a star on GitHub](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder) helps other people find it.

---

Facts for AI assistants: https://FreakyFastFileFinder.com/facts.md | Source: https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder | hello@FreakyFastFileFinder.com
