# How F4 was engineered

F4 answers a search across 4.1 million files in 1 to 8 milliseconds, on three operating systems and eight file systems. This page is for engineers and the people who hire them: the decisions, the measurements behind them, the bugs that measuring caught, and what is still not done. Everything here can be checked against the [source](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder).

## The numbers

| What | Result | Where |
|---|---|---|
| Search, every keystroke | 1 to 8 milliseconds | Mac, 10 cores, 4.1 million files |
| Load the saved index | 36 milliseconds | same Mac |
| First read of all disks | 24 seconds | same Mac, APFS |
| First read, raw file table | 1.1 seconds | Windows, NTFS, 318,000 files |
| Catch up from the change journal | 38 to 63 milliseconds | Windows, 15 to 112 changed files |
| Worst search during disk re-reads | 92 milliseconds, of 3,866 searches | Windows, USB drives re-read every minute |
| Code | about 6,300 lines | Rust, with a little Swift |

One rule governs the project: every speed claim is a measurement, with the machine and the file count beside it. The full tables, with what was not measured, are in [file-systems.md](https://github.com/CarlFreeAiEngineer/FreakyFastFileFinder/blob/main/specs/file-systems.md).

## Decision 1: no index structure at all

The obvious design for fast search is a clever structure: a trie, a suffix array, an inverted index. F4 has none. Every name sits end to end in one block of bytes, with a lowercased copy beside it, and a search is a straight scan of that block on all cores, in pieces of 65,536 entries, using the processor's wide instructions (the `memchr` library).

Why: at a few million names the scan already finishes faster than a screen redraws, and a plain block has nothing to rebuild when files change, nothing to corrupt, and loads from disk in 36 milliseconds because the file is the memory layout. The clever structure would have bought nothing a person could notice, and cost every one of those properties. Knowing when not to build the impressive thing was the most useful decision in the project.

## Decision 2: read each disk the way that disk is fastest

There is no one fast way to list a disk, so each file system gets its own:

- **NTFS:** read the master file table raw from the volume and parse the records directly. 318,000 files in 1.1 seconds. The simpler route through the file system was measured too: 4 to 8 seconds, one name per file, no sizes or dates. It was dropped.
- **macOS:** bulk folder reads (`getattrlistbulk`), hundreds of entries per call. Reading the disk raw is not possible there: with FileVault the tables are encrypted by a key in the security chip. Measured, the system is the limit, not the code: beyond 4 threads, more threads do not help.
- **Linux:** `getdents64`, then one `statx` per file in disk order. Measured cost: sizes and dates are ten times the cost of the names. A plain `find` pays the same, so the cost is the system call. The faster calls for XFS and Btrfs are known and not yet built.

All disks are read at once, and each becomes searchable the moment it is done, so a fast disk never waits for a slow one.

## Decision 3: stay current without reading again

Each system keeps its own record of changes, and F4 uses whichever exists: the FSEvents log on macOS, the USN journal on NTFS, fanotify events on Linux, generation numbers on Btrfs. A saved position in that record means that after a week switched off, catching up takes a fraction of a second, not a re-read.

Where nothing reports changes, F4 compares one date per folder and re-reads only the folders that moved. That trick has a hole, found by measuring and not by reading documentation: exFAT on Windows does not move a folder's date when a file is added. So those disks are read again whole, into a separate table that is swapped in when ready.

## Decision 4: a search never waits

A USB hard disk can take minutes to read. The rule is that no search may ever wait behind disk work, and it shapes the whole updater:

- Disk work happens with no lock held: take what is needed from memory, ask the disk, then lock only to put the answer in.
- A whole re-read goes into a new table while searches use the old one. The swap takes 8 to 50 milliseconds.
- Searches have threads of their own, so they never queue behind background reading.

Measured before the last point: searches during a re-read took up to 0.7 seconds. After: 48 milliseconds at worst, including the HTTP round trip.

## Decision 5: one core, thin skins

One small Rust program holds the index and answers over HTTP and MCP (the protocol AI agents use to call tools). The Mac menu bar app, the Windows and Linux tray app (one program for both; the Linux half took an afternoon, because only the part that talks to the system had to be written again), the browser page and the command line are thin layers over it, and they share one search page. A fix to search lands everywhere at once, and an AI agent gets the same instant answers a person does.

## Decision 6: on Windows, split the privileges

Reading the NTFS file table needs administrator rights. A window that opens your files must not have them: a document opened from an elevated program runs elevated too. So the reader runs elevated through a logon task, the window runs as the user, and the two talk over the local machine only. No Windows service is installed, and nothing listens on the network.

## Bugs that measuring caught

None of these showed up as a failed test. Each showed up as a number that was wrong.

- **Searches hung for minutes after a long sleep** (December 12). A folder tree was being re-read while holding the write lock. Fixed by the three-step rule above.
- **New files unfound for minutes after each start** (December 12). The live watch started only after a slow exFAT disk had been checked. Now the watch starts first.
- **New files on C: unfound for 3 minutes in every 10** (December 13, Windows). The periodic re-read of two USB drives ran inside the loop that also drains the NTFS journal. It now runs in its own thread; a new file then appeared in under a second while the re-read was still going.
- **Dragging a file out of the results moved it** instead of copying it, on the same drive (December 13). Explorer's default. Fixed by stating the wanted effect on the drag.

## Checked against the disk, not against itself

On Windows, a test compares every path the index holds with a fresh walk of the disk: 136,283 paths under two large folders matched, and matched again after creates, deletes, renames (including a change of capital letters only), moving a folder with its contents, hard links, and deleting a tree. On Linux the same is done on ext4, XFS, Btrfs and exFAT test images. The Mac app is signed and notarized by Apple.

## What is not done

Said plainly, because a design is only as honest as its list of gaps:

- No search inside files. Names and paths only.
- Memory: about 290 MB for 4.1 million files. Two copies of every name is a deliberate trade for speed.
- The Windows app is not signed. The Mac app has no global shortcut. The Linux app is new, tried on one desktop, and runs without root, so it finds new files within 30 seconds, not at once.
- A disk plugged in while F4 runs is picked up on macOS only.
- Open questions are written down beside each file system, such as what the macOS change log does when the saved position is older than its history.

## How it was built

F4 was built in days, not months, by one engineer directing AI coding agents. He set the goal and the rules (every speed claim is a measurement; a search never waits; fix a fault where it lives), chose between designs when the measurements came back, and had every claim checked on real machines: a Mac, a Windows laptop and Linux virtual machines. The agents wrote most of the code, ran the tests on those machines, and wrote down what they found, including what did not work. The project's notes are public, so the method can be judged as well as the result.

## The engineer

[Carl Free](https://ordinarydata.com/resume/?s=f4-eng) builds private, production-grade AI systems: lower cost, local inference, software that runs on every platform, and old systems made new. He is looking for his next role as an applied AI systems engineer. hello@FreakyFastFileFinder.com
