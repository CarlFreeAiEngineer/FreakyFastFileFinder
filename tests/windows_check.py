#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# dependencies = []
# ///
"""Correctness and speed checks for the Windows backend (src/windows.rs).

Run on Windows from the repository folder, as an administrator (reading the
NTFS file table and its change journal needs one), after `cargo build --release`:

    uv run tests/windows_check.py [--roots C:\\ D:\\] [--exfat D:\\] [--compare FOLDER ...]

What it does:
1. `f4 index` of the roots (default: all local drives), timed.
2. For each --compare folder, every path `f4` has under it must match a
   fresh walk of the disk (same rules as f4: links are listed, not entered).
   Folders that cannot be read are left out of the comparison.
3. In a work folder (made here, deleted at the end) on each NTFS root and on
   the --exfat drive: create, delete and rename files and folders, move a
   folder with contents, make and remove a hard link, change a size; after
   each step `f4 update` must make the index agree with the disk.
4. `f4 watch` must notice a new file and save and exit on Ctrl-Break.

The index goes to a separate file (F4_INDEX) beside this script's work
folder, never the user's own index.
"""

import argparse
import os
import shutil
import signal
import stat
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
F4 = REPO / "target" / "release" / "f4.exe"
WORK_NAME = "F4Check"


def run(*args, check=True):
    t0 = time.perf_counter()
    p = subprocess.run([str(F4), *args], capture_output=True, text=True, encoding="utf-8", errors="replace")
    dt = time.perf_counter() - t0
    if check and p.returncode != 0:
        sys.exit(f"f4 {' '.join(args)} failed ({p.returncode}):\n{p.stderr}")
    return p, dt


def f4_under(folder: str) -> set[str]:
    """Every path the index has below `folder` (the folder itself excluded)."""
    prefix = folder.rstrip("\\") + "\\"
    # A word containing a backslash is matched against the whole path.
    p, _ = run("-n", "0", prefix)
    low = prefix.lower()
    return {line for line in p.stdout.splitlines() if line.lower().startswith(low)}


def f4_sizes(folder: str) -> dict[str, str]:
    prefix = folder.rstrip("\\") + "\\"
    p, _ = run("-l", "-n", "0", prefix)
    out = {}
    for line in p.stdout.splitlines():
        size, _, rest = line.strip().partition("  ")
        path = rest.split("  ", 1)[-1]
        if path.lower().startswith(prefix.lower()):
            out[path] = size
    return out


def is_link(e: os.DirEntry) -> bool:
    """A junction or symbolic link: f4 lists it but does not go inside."""
    try:
        st = e.stat(follow_symlinks=False)
    except OSError:
        return False
    if not st.st_file_attributes & stat.FILE_ATTRIBUTE_REPARSE_POINT:
        return False
    return bool(getattr(st, "st_reparse_tag", 0) & 0x20000000)


def disk_under(folder: str) -> tuple[set[str], list[str]]:
    """(paths below folder, folders that could not be read)."""
    found, unreadable = set(), []
    stack = [folder.rstrip("\\") + "\\" if len(folder.rstrip("\\")) == 2 else folder.rstrip("\\")]
    while stack:
        d = stack.pop()
        try:
            with os.scandir(d) as it:
                entries = list(it)
        except OSError:
            unreadable.append(d)
            continue
        for e in entries:
            p = os.path.join(d, e.name)
            found.add(p)
            try:
                if e.is_dir(follow_symlinks=False) and not is_link(e):
                    stack.append(p)
            except OSError:
                pass
    return found, unreadable


def compare(folder: str, tolerance: int = 0) -> bool:
    t0 = time.perf_counter()
    disk, unreadable = disk_under(folder)
    walk_s = time.perf_counter() - t0
    idx = f4_under(folder)
    # What is below an unreadable folder cannot be checked against the disk.
    skip = tuple(u.lower().rstrip("\\") + "\\" for u in unreadable)
    if skip:
        idx = {p for p in idx if not p.lower().startswith(skip)}
    missing = sorted(disk - idx)
    extra = sorted(idx - disk)
    ok = len(missing) + len(extra) <= tolerance
    print(
        f"  {'ok ' if ok else 'BAD'} {folder}: disk {len(disk)}, index {len(idx)}, "
        f"missing {len(missing)}, extra {len(extra)}, unreadable folders {len(unreadable)} (walk {walk_s:.1f}s)"
    )
    for p in missing[:8]:
        print(f"      missing: {p}")
    for p in extra[:8]:
        print(f"      extra:   {p}")
    return ok


def write(p: Path, n: int):
    p.write_bytes(b"x" * n)


def change_steps(work: Path):
    """Each step changes the disk; the caller checks the index after it."""
    a, b = work / "alpha", work / "beta"

    def s1():
        (a / "deep" / "deeper").mkdir(parents=True)
        b.mkdir()
        for i in range(20):
            write(a / f"file{i}.txt", 10 + i)
        for i in range(5):
            write(a / "deep" / "deeper" / f"leaf{i}.dat", 100 + i)
        write(b / "notes.md", 7)

    def s2():
        (a / "file3.txt").unlink()
        (a / "file4.txt").rename(a / "file4-renamed.txt")
        (a / "file5.txt").rename(b / "file5-moved.txt")
        (a / "file6.txt").rename(a / "FILE6.txt")  # only the case changes

    def s3():
        # Move a folder with contents into another folder, then rename it there.
        (a / "deep").rename(b / "deep")
        (b / "deep").rename(b / "deep2")
        write(b / "deep2" / "deeper" / "new-after-move.txt", 3)

    def s4():
        os.link(a / "file7.txt", b / "file7-hardlink.txt")
        write(a / "file8.txt", 900)  # size change
        shutil.rmtree(b / "deep2")

    def s5():
        (b / "file7-hardlink.txt").rename(b / "file7-link-renamed.txt")
        (a / "file7.txt").unlink()
        (a / "sub").mkdir()
        (a / "sub").rename(a / "sub-renamed")
        write(a / "sub-renamed" / "inside.txt", 1)

    return [("create files and folders", s1), ("delete, rename, move, case-only rename", s2),
            ("move a folder with contents, then rename it", s3), ("hard link, size change, delete a tree", s4),
            ("rename a hard link, new folder renamed", s5)]


def check_changes(base: str, hard_links: bool) -> bool:
    work = Path(base) / WORK_NAME
    if work.exists():
        shutil.rmtree(work)
    work.mkdir()
    ok = True
    try:
        for name, step in change_steps(work):
            if not hard_links and "hard link" in name:
                # exFAT and FAT have no hard links: do the rest of the step by hand.
                write(work / "alpha" / "file8.txt", 900)
                shutil.rmtree(work / "beta" / "deep2")
            else:
                try:
                    step()
                except OSError as e:
                    if hard_links:
                        raise
                    print(f"  (step skipped part: {e})")
            _, dt = run("update")
            good = compare(str(work))
            sizes = f4_sizes(str(work))
            want = {str(p): f"{p.stat().st_size}B" for p in work.rglob("*") if p.is_file()}
            bad_sizes = {k: (sizes.get(k), v) for k, v in want.items() if sizes.get(k) != v}
            if bad_sizes:
                good = False
                print(f"      sizes differ: {list(bad_sizes.items())[:5]}")
            print(f"    {'ok ' if good else 'BAD'} after '{name}': f4 update {dt:.2f}s")
            ok &= good
    finally:
        shutil.rmtree(work, ignore_errors=True)
        run("update")
    return ok


def check_watch(base: str) -> bool:
    work = Path(base) / WORK_NAME
    work.mkdir(exist_ok=True)
    p = subprocess.Popen([str(F4), "watch"], creationflags=subprocess.CREATE_NEW_PROCESS_GROUP,
                         stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    try:
        time.sleep(3)
        write(work / "seen-by-watch.txt", 5)
        time.sleep(3)
        p.send_signal(signal.CTRL_BREAK_EVENT)
        code = p.wait(timeout=20)
    except subprocess.TimeoutExpired:
        p.kill()
        print("  BAD f4 watch did not stop on Ctrl-Break")
        return False
    found = f4_under(str(work))
    ok = code == 0 and str(work / "seen-by-watch.txt") in found
    print(f"  {'ok ' if ok else 'BAD'} f4 watch: exit code {code}, new file saved: {str(work / 'seen-by-watch.txt') in found}")
    shutil.rmtree(work, ignore_errors=True)
    return ok


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--roots", nargs="*", default=[], help="what to index (default: all local drives)")
    ap.add_argument("--compare", nargs="*", default=[r"C:\Windows\System32", os.path.expandvars(r"%USERPROFILE%")],
                    help="folders whose contents must match the disk (no spaces in the names)")
    ap.add_argument("--changes", nargs="*", default=None, help="folders to make test changes in (default: the repo's target folder)")
    ap.add_argument("--exfat", default=None, help="an exFAT or FAT drive to test changes on too, such as D:\\")
    ap.add_argument("--tolerance", type=int, default=50, help="differences allowed in --compare folders that change by themselves")
    a = ap.parse_args()
    if not F4.exists():
        sys.exit(f"build first: {F4} not found")
    os.environ["F4_INDEX"] = str(REPO / "target" / "check-index" / "index.f4")
    ok = True

    print("first read:")
    p, dt = run("index", *a.roots)
    print("  " + p.stderr.strip().replace("\n", "\n  "))
    print(f"  f4 index took {dt:.2f}s")
    p, _ = run("stats")
    print("  " + p.stdout.strip().replace("\n", "\n  "))

    print("search:")
    for q in ["dll", "readme", "zzzqqq-no-such-name"]:
        p, dt = run("-t", "-c", q)
        print(f"  {q}: {p.stdout.strip()} matches; {p.stderr.strip()}; whole command {dt * 1000:.0f} ms")

    print("index against disk:")
    run("update")
    for f in a.compare:
        ok &= compare(f, a.tolerance)

    print("changes:")
    bases = a.changes if a.changes is not None else [str(REPO / "target")]
    for base in bases:
        print(f"  in {base}")
        ok &= check_changes(base, hard_links=True)
    if a.exfat:
        print(f"  in {a.exfat} (exFAT/FAT)")
        ok &= check_changes(a.exfat, hard_links=False)

    print("watch:")
    ok &= check_watch(bases[0])

    print("ALL OK" if ok else "SOME CHECKS FAILED")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
