# File systems: methods and measurements

## macOS: APFS and HFS+ (`src/mac.rs`)

- **First read:** `getattrlistbulk`, which returns names, kinds, sizes and dates for hundreds of entries per call, on all cores.
- **Catching up:** FSEvents, the system's change log, with per-file events. The saved position (`cursor`) survives restarts; the log's identity (`cursor_id`) is checked first, and if it changed the folder-date check runs instead.
- Volumes marked hidden by the system are not indexed: "/" already shows the data volume's folders. Events arriving as `/System/Volumes/Data/...` are mapped back to the plain path.

Measured Dec 9, 2026, MacBook (10 cores, internal disk, APFS, 4.1 million entries, 573,000 folders):

| What | Time |
|---|---|
| First read | 24 s (about 6 s per million) |
| Save index | 60 ms |
| Load index | 36 ms |
| Search | 1 to 8 ms |
| Catch up (42 changes) | 0.4 s in all |

The first read is limited by the system, not by `f4`: time is the same with or without sizes and dates, and beyond 4 threads more threads do not help (1 thread 70 s, 2: 41 s, 4: 23 s, 6: 20 s for 3 million entries). Reading the disk raw, the way NTFS allows, is not possible on a Mac's internal disk: with FileVault the file system's tables are encrypted with a key held by the security chip.

Open questions:

- What FSEvents does when the saved position is older than the history it still keeps. The code handles a "must rescan" event; whether one always arrives is untested.
- External disks have their own event history. They are watched through the computer-wide stream for now; per-disk streams would be more exact.
- 473 folders could not be read without the "Full Disk Access" permission (other users' data, some app data).

## Linux (`src/linux.rs`)

- **Folder reads:** `getdents64` on an open folder returns many names and kinds per call. Sizes and dates need one `statx` per entry (relative to the open folder, not following links), done in inode order, which is disk order. Folders always get the `statx`, because the folder-date check needs each folder's own modified time. `F4_NOSTAT=1` skips it for files; it exists only to measure the cost.
- **Mounts:** read from `/proc/self/mountinfo`. A Btrfs subvolume mounted twice shows different files and is indexed as two roots; a bind mount of a part of an already indexed mount shows the same files and is skipped. A mount hidden by a later one on the same place is dropped, and every escaped character in a mount point is decoded. `fs_type` is the type of the longest matching mount point.
- **Live changes (root, kernel 5.9 or newer):** one fanotify watch on each whole file system (`FAN_MARK_FILESYSTEM`, `FAN_REPORT_DFID_NAME`). Events arrive as a folder handle and a name; the handle is turned into a path with `open_by_handle_at`, and each folder that had events is re-read once per batch (new folders are read all the way down, so a moved folder with contents is correct). Watched events: create, delete, move, attribute change and close after writing. A write that is still open is not seen until it closes. If the event queue overflows, the folder-date check runs. Without root, on an old kernel, or on a file system that cannot be watched (exFAT here), the folder-date check runs every 30 seconds instead.
- **Starting up:** `f4 update` and the start of `f4 watch` run the folder-date check, since Linux keeps no change log while `f4` is not running. The watch is set up first, so changes during that check are not lost.
- **Btrfs:** the saved position is a generation number (`cursor`), plus the file system and subvolume identity (`cursor_id`). The tree search call (`BTRFS_IOC_TREE_SEARCH`) lists every item in tree blocks written at or after that generation, which gives the inode numbers that changed (a folder whose contents changed has its own inode rewritten). `BTRFS_IOC_INO_PATHS` turns them into paths, and the folders holding them are re-read. Blocks are the unit, so some unchanged neighbours come along: expect the last commit's worth of extra folders. Deleted files are found through their folder. Needs root; otherwise the folder-date check runs. Folders inside a nested subvolume that is not mounted separately are not covered by the tree search of the parent.
- **Not done:** reading ext4 inode tables from the raw device (`scan_root` returns false, folders are walked). `f4` only opens files and folders for reading and never writes to a disk it indexes.

Measured Dec 9, 2026, on a Debian 13 virtual machine (kernel 6.12, 6 processor cores, 10 GB of memory shared with other projects), files on a 4 GB loopback image, 1,000,000 files in 1,000 folders (a quarter with a size), first read of the whole image. "Cold" means the VM's own cache was dropped just before; the host's cache below the VM was not, so cold here is not a true disk read.

| File system | Cache | Names only | With size and date | Cost of size and date |
|---|---|---|---|---|
| ext4 | warm | 0.70 s | 6.9 s | about 6 microseconds per file |
| ext4 | cold | 4.4 s | 10.9 s | |
| XFS | warm | 0.50 s | 12.8 s | about 12 microseconds per file |
| XFS | cold | 4.0 s | 14.8 s | |
| Btrfs | warm | 0.46 s | 7.2 s | about 7 microseconds per file |
| Btrfs | cold | 0.58 s | 8.5 s | |

The one-system-call-per-file `statx` costs ten times more than listing the names, so sizes and dates are most of the first read on Linux. It is kept (they are part of the index); at 300,000 files on ext4 the same read took 2.9 s on 1 thread, 1.7 s on 2, 1.1 s on 6 and 1.0 s on 12, so more threads help less than the core count suggests. A plain `find -printf %s` over those 300,000 files took 2.7 s, so the cost is the system call, not `f4`. Ways to avoid it, not yet built: XFS `XFS_IOC_BULKSTAT` and the Btrfs tree search both return sizes and dates for many inodes per call, and the inode numbers from `getdents64` match them to names.

Catching up, 3,000-file test image (`tests/linux_fs.py`): after changes made while `f4` was off, `f4 update` re-read 11 of 184 folders on ext4, XFS and exFAT in 6 to 13 ms (folder-date check), and on Btrfs the tree search re-read the folders it named in 34 to 160 ms, which is slower than the date check at this size because the test files all sit in a few tree blocks. Live changes through fanotify matched `find` after creates, deletes, renames of files and folders, and moving a folder with contents on ext4, XFS and Btrfs.

Open questions:

- Time to catch up on a very large Btrfs after a long gap, and on a file system with many nested subvolumes.
- fanotify on Btrfs with several subvolumes of one file system mounted separately: the path of an event is resolved against one mount, so events in the other subvolume may resolve wrongly (untested; the 30-second check is not run for marked roots).
- Hard disks: the cold numbers above hide real seek time, which sorting by inode number is meant to reduce.

## Windows (`src/windows.rs`)

- **First read on NTFS (administrator):** the master file table (`$MFT`) is read raw from the volume (`\\.\C:`). Its own pieces on disk come from its record 0 (and its attribute list, if the table is badly fragmented); its bitmap says which records are in use, and only those stretches are read (gaps under 1 MB are read through), in pieces of up to 16 MB by 3 threads, each with its own volume handle. Each record gets its update sequence undone, then its names (the long Win32 name; the short DOS name is skipped), parent, size, modified time and reparse tag are taken, including what sits in extension records. Every name of a file is kept, so a file with hard links in several folders appears in each. Deleted and reused records are dropped by checking sequence numbers; the system's own files (records below 16, and everything in `$Extend`) are left out, as Explorer and `dir` do. Junctions and folder symbolic links are listed but not entered. Entries are added top-down from the root folder. `Table.key` holds the file reference number (record number and sequence number).
- **Catching up on NTFS:** the USN change journal. The journal id and next position are saved in `cursor_id` and `cursor`. On catch-up the journal is read from there; for each file it names (and the folder around it, for creates, deletes and renames), the current record is fetched through the file system (`FSCTL_GET_NTFS_FILE_RECORD`, which is current, unlike the raw disk) and the table is made to match: names added or dropped, sizes and dates refreshed. A moved or renamed folder has its subtree copied to the new place, since an entry cannot point to a parent added after it. If the journal was replaced, the saved position was overwritten, or over 200,000 files changed, the drive is read again whole (about 1 s here). `f4 watch` reads the journal every half second.
- **Other file systems (exFAT, FAT) and folders given on the command line:** `FindFirstFileExW` with the basic information level and large fetches, on all cores. Measured on this machine: exFAT does not move a folder's modified time when a file in it is created, renamed, deleted, or a folder is made inside, so the folder-date check would miss changes. On exFAT and FAT a catch-up is therefore a full re-read (every 5 minutes under `f4 watch`). On a large USB disk that is slow (see below); watching with `ReadDirectoryChangesW` would be the better live method there, not built yet.
- **Other:** drives are the fixed and removable ones from `GetLogicalDrives`; volumes mounted in a folder are skipped. Ctrl-C, Ctrl-Break and closing the window make `f4 watch` save and exit (a console handler sets the stop flag).
- **Compared:** `FSCTL_ENUM_USN_DATA` (the simpler way through the file system) took 4.1 to 8.4 s for the same C: drive, gave one name per file (242,000 against 318,000 entries with hard links) and no sizes or dates. The raw read is kept.

Measured Dec 9, 2026, on EmeraldSlate (Windows 11, Intel i7-10750H, 12 threads, 16 GB, Samsung NVMe SSD), run as administrator:

| What | Drive, file system, entries | Time |
|---|---|---|
| First read | C:, NTFS, 318,000 | 1.06 to 1.15 s (about 3.4 s per million) |
| ...of which reading `$MFT` | 255 MB of 690 MB in use | 0.73 to 0.9 s |
| First read | D:, exFAT on a USB hard disk, 97,600 | 237 s (cold) |
| First read | G:, FAT32, 22,900 | 102 s (cold) |
| Catch up, journal | C:, 15 to 112 changed files | 38 to 63 ms |
| Search | all three, 439,000 entries | 5 to 15 ms (plus 70 ms to load the index) |

The raw volume gave about 450 to 500 MB/s however it was read (1 to 12 threads, 1 to 64 MB pieces); more threads made it slower. That disk speed, not parsing (0.4 s summed over threads) or building the table (0.2 s), sets the first read, so the 1 s per million that "Everything" reports needs a faster path to the disk than this laptop showed.

Checked with `tests/windows_check.py`: every path under `C:\Windows\System32` (19,258) and `C:\Users\human` (117,025) matched a fresh walk of the disk, and after creates, deletes, renames (including case only), moving a folder with contents, renaming it, adding and renaming a hard link, a size change and deleting a tree, `f4 update` made the index match the disk each time.

Open questions:

- Untested: Ctrl-Break saving under `f4 watch` (the test was stopped before that step), the exFAT change steps (stopped for time), a fragmented `$MFT` with an attribute list, a journal that has wrapped, and running without administrator rights (expected to fall back to folder reads and folder dates).
- A full re-read of a big exFAT or FAT USB disk on every `f4 update` takes minutes; a live watch there (`ReadDirectoryChangesW`) would avoid it while `f4 watch` runs.

## Fallback: any file system

Parallel folder walk for the first read, and the folder-date check to catch up (`check_folder_dates` in specs/design.md). Used for exFAT and FAT disks. FAT does not reliably update folder dates, so there a catch-up is a full re-read.

## Network folders: not searched

Decided 2026-12-13: network shares (SMB, NFS, mapped drives) are left out on every system, and the website says so. The first read would be a slow folder-by-folder walk over the network, nothing reports changes on a share, and on Windows the reader runs as administrator, which cannot see a user's mapped drive letters. The code skips them on purpose: Windows reads only fixed and removable drives, macOS only volumes marked local, Linux only the disk formats in its list. `f4 index FOLDER` on the command line still reads any folder named, network ones too.

## Disks plugged in while running

Done on macOS (see "Searches never wait" in [design.md](design.md)). Not yet on Windows or Linux: their backends keep state per disk (NTFS number maps, watches) that `watch_disks` has not been tried with, so `main.rs` starts it on macOS only. There a new disk is picked up at the next start.

## Planned

| File system | First read | Catching up |
|---|---|---|
| NTFS | Raw file table (admin) | USN journal |
| Btrfs | Tree search call | Generation numbers ("changed since N") |
| ZFS | Folder walk | `zfs diff` between snapshots |
| ext4 | Raw inode tables (root) or walk | fanotify while running, else folder dates |
| XFS | Bulkstat call or walk | Same as ext4 |
