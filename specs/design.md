# Design

## The name table (`src/table.rs`)

One entry per file or folder, stored as separate arrays (so a search touches only name bytes):

- `names`: all names end to end, each followed by a 0 byte. `off[i]` is where entry i's name starts.
- `lower`: the same bytes lowercased, with the same offsets. Lowercasing never changes a name's byte length (a letter whose lowercase form is longer or shorter is left alone), which is what lets the two blocks share offsets.
- `parent`: the entry number of the containing folder. A full path is built by walking up the parents. A parent always has a smaller number than its children.
- `flags` (folder, dead), `size`, `mtime` (nanoseconds since 1970), `key` (the file system's own number for the entry, when a backend needs one, such as the NTFS file reference number).
- `roots`: one per indexed disk or folder tree, with the file system type and the position in that disk's change log (`cursor`, `cursor_id`).

Entries are only ever appended. A deleted or renamed entry is marked dead, and the dead ones are dropped (and everything renumbered) when the index is saved and more than a tenth are dead.

Cost: about 50 bytes per file plus two copies of the name. 4.1 million files take about 290 MB in memory and on disk.

## Search (`src/search.rs`)

The query is split into words; all must match. The longest word is searched for in the `lower` block with a fast byte-string search (the `memchr` library, which uses the processor's wide instructions), in 65,536-entry pieces on all cores. Each hit is mapped back to its entry by a binary search in `off`, then the other words are checked against that one name. A word containing a slash is checked against the lowercased full path.

## The saved index

`Table::save` writes the arrays as they are in memory to one file, through a temporary file and a rename so a crash never leaves half a file. `Table::load` reads them straight back. The file starts with a version tag; a different version means "build the index again".

## Updating (`src/walk.rs`)

`Index` wraps the table with a children list per folder (built when first needed, not saved). The tools a backend uses:

- `walk` + `integrate`: read a whole tree on all cores and append it.
- `resync_dir(folder)`: make the table agree with the disk for one folder. New folders are read all the way down, missing entries are marked dead, sizes and dates are refreshed.
- `touch_path(path)`: "this path changed": re-read the folder holding it, or its nearest known ancestor.
- `rescan_tree(folder)`: drop everything below and read again.
- `check_folder_dates(root)`: the catch-up that works anywhere. A folder's modified time moves when a name in it is added, removed or renamed, so compare one date per folder and re-read only folders that moved. It cannot see a file whose size or date changed without a rename; those stay stale until their folder is next re-read.

## Searches never wait

The rule: no search may wait behind disk work. A slow disk (a USB hard disk can take minutes) must never pause search, and neither may saving or bookkeeping.

- **Disk work happens with no lock held.** `refresh_dirs`, `check_dates`, `fill_meta` and `reload_root` work in three steps: take what they need from memory under the read lock, ask the disk with no lock, then take the write lock only to put the results in. `rescan_trees` does the same for a whole folder tree the system says may have changed (before Dec 12, 2026 this was read under the write lock, and after days of missed changes searches hung for minutes). The `Index` methods that read the disk themselves (`resync_dir`, `check_folder_dates`) are for callers that hold the lock anyway, such as a one-shot `f4 update`.
- **Whole re-reads go into a separate table.** `reload_root` reads a disk into a new table while searches use the old one, then `swap_root` puts the new one in place in a few milliseconds. The old entries are marked dead and dropped at the next save.
- **`Tender`** looks after disks nobody reports changes for: the folder-date check every 30 seconds, or for FAT and exFAT (`dates_unreliable`) a whole re-read every `reload_every()`, 10 minutes by default (`--reload MINUTES` or `F4_RELOAD_MINUTES`).
- **Saving uses the read lock.** Only the updater changes the index and it is also the one saving, so no writer waits while the file is written.
- **Searches have their own threads** (`search.rs`, `pool()`), so they never queue behind background reading on rayon's shared threads. Before this, searches during a 0.8 s exFAT re-read took up to 0.7 s; after it, the worst was 48 ms including HTTP (Linux VM, 1.4 million entries, Dec 10, 2026). On Windows (439,000 entries, USB exFAT and FAT32 drives read again every minute), the worst of 3,866 searches over 5 minutes was 92 ms including HTTP; swapping a drive in took 8 to 50 ms and dropping dead entries 30 ms.
- **The first read** runs one thread per disk; each disk's table is appended to the shared one as soon as it is done (`Table::append`), so the first disk is searchable while others are still being read.
- **A disk plugged in while running** (`watch_disks`, macOS only so far) is noticed within 2 seconds by comparing the mounted disks with the last look. It is read into a table of its own and joined as one more root (`join_root`); a disk the index already holds is read again whole and swapped in. `ROOTS_GEN` goes up, which tells the backend's live watch to include the new disk, and `ROOTS_LOCK` keeps a join and the save's clean-up (which replaces the whole table) from undoing each other. While such a read runs, `/status` says `"indexing": true`. Measured on a Mac with 4.2 million entries and a small exFAT disk image, Dec 12, 2026: searchable within 5 seconds of plugging in, a file created on it afterwards found within 3 seconds, searches 1 to 4 ms throughout.
- **Each whole-disk read has threads of its own** (`own_threads`): the first read of each disk, a re-read, a disk plugged in. On the shared threads, one slow disk kept all of them waiting inside the system's folder call, and the small re-reads that keep other disks current queued behind it.
- **The live watch never waits for a slow disk.** On macOS, disks whose change log cannot be used (FAT and exFAT always) are checked or re-read at start in a thread of their own, while the live watch of all disks is already running. Before Dec 12, 2026 the watch started only after that, so with a slow exFAT drive attached nothing new was found for minutes after each start.
- **An unplugged disk keeps its entries**, so its files still show in results until it is plugged in and read again. Open question: drop them, or mark them as not there.

## What a backend provides

Each platform file exports the same functions (see `src/generic.rs` for the fallback versions):

- `default_roots()`: the disks to index, and every mount point (so one disk is never walked into from another).
- `list_dir(path, out)`: the fastest way to list one folder with kinds, sizes and dates.
- `scan_root(index, root)`: read a whole disk in bulk and return true, or return false to have the folders walked.
- `mark_start(index, root)`: note the change log position before a first read, so changes made during the read are replayed afterwards.
- `catch_up(shared, live, ignore, save)`: bring the index up to date from the change log; with `live`, keep going until `stopping()`. Follow "Searches never wait" above: use `refresh_dirs` for re-reads and `Tender` for disks without a change log, and call `save(shared)` with no lock held.
