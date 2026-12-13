#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.9"
# dependencies = []
# ///
"""Linux backend test: makes a loopback image of one file system, indexes it with
f4, changes it, and checks that the search results match `find`.

Run on a Linux machine with passwordless sudo, after `cargo build --release`:
    uv run tests/linux_fs.py ext4 xfs btrfs exfat      (default: all four)
Needs mkfs tools for the chosen file systems. Images are sparse files of at most
4 GB under /var/tmp and are removed at the end, even after a failure.
"""
import os, subprocess, sys, time, tempfile, signal, shutil, hashlib

HERE = os.path.dirname(os.path.abspath(__file__))
F4 = os.path.join(os.path.dirname(HERE), "target", "release", "f4")
SIZE = "1G"
MKFS = {
    "ext4": ["mkfs.ext4", "-q", "-F"],
    "xfs": ["mkfs.xfs", "-q", "-f"],
    "btrfs": ["mkfs.btrfs", "-q", "-f"],
    "exfat": ["mkfs.exfat"],
}
fails = []


def sh(*a, check=True, **kw):
    return subprocess.run(a, check=check, text=True, capture_output=True, **kw)


def sudo(*a, **kw):
    return sh("sudo", *a, **kw)


def check(ok, what):
    print(("  ok    " if ok else "  FAIL  ") + what, flush=True)
    if not ok:
        fails.append(what)


def f4(env, *args):
    r = sudo("env", "F4_INDEX=" + env, F4, *args, check=False)
    return r


def f4_paths(env, root):
    r = f4(env, "-n", "0", "-l", root + "/")
    out = {}
    for line in r.stdout.splitlines():
        # "    123B  2026-12-09 10:11  /path"
        i = line.find("  /")
        if i < 0:
            continue
        meta, path = line[:i].split(None, 1), line[i + 2:]
        out[path] = meta[0]
    return out


def find_paths(root):
    out = {}
    r = sudo("find", root, "-printf", "%p\\0%y\\0%s\\0")
    parts = r.stdout.split("\0")
    for k in range(0, len(parts) - 2, 3):
        p, y, s = parts[k], parts[k + 1], parts[k + 2]
        out[p] = "-" if y == "d" else s
    return out


def compare(env, root, label, sizes=True):
    a, b = f4_paths(env, root), find_paths(root)
    b.pop(root, None)
    ma = set(a) - set(b)
    mb = set(b) - set(a)
    ok = not ma and not mb
    detail = ""
    if not ok:
        detail = f" (only in f4: {sorted(ma)[:4]}, only in find: {sorted(mb)[:4]})"
    check(ok, f"{label}: {len(b)} paths match find{detail}")
    if sizes and ok:
        bad = []
        for p, s in b.items():
            if s != "-" and int(s) < 1000 and a[p] != s + "B":
                bad.append((p, a[p], s))
        check(not bad, f"{label}: sizes of small files match" + (f" {bad[:3]}" if bad else ""))


def populate(root, n=3000):
    for d in range(30):
        for s in range(5):
            p = f"{root}/d{d}/s{s}"
            os.makedirs(p, exist_ok=True)
            for f in range(n // 150):
                with open(f"{p}/file_{d}_{s}_{f}.txt", "w") as fh:
                    fh.write("x" * (f + 1))
    os.makedirs(f"{root}/uni/café 中文", exist_ok=True)
    open(f"{root}/uni/café 中文/na ve file.txt", "w").write("hello")
    try:
        os.symlink("d0", f"{root}/link_to_d0")
    except OSError:
        pass  # exFAT and FAT have no symlinks


def mutate(root, tag, b):
    os.makedirs(f"{root}/new_{tag}/inner", exist_ok=True)
    for i in range(5):
        open(f"{root}/new_{tag}/inner/made_{tag}_{i}.txt", "w").write("n" * (i + 7))
    open(f"{root}/d{b+1}/s1/file_{b+1}_1_0.txt", "a").write("appended-" + tag)  # size change
    os.remove(f"{root}/d{b+2}/s2/file_{b+2}_2_3.txt")
    os.rename(f"{root}/d{b+3}/s3/file_{b+3}_3_4.txt", f"{root}/d{b+3}/s3/renamed_{tag}.txt")
    os.rename(f"{root}/d{b+4}/s0", f"{root}/d{b+4}/s0_renamed_{tag}")  # folder rename
    os.rename(f"{root}/d{b+5}/s1", f"{root}/d{b+6}/moved_{tag}")  # folder with contents moved elsewhere
    shutil.rmtree(f"{root}/d{b+7}/s4")
    os.rename(f"{root}/new_{tag}/inner/made_{tag}_0.txt", f"{root}/d{b+8}/s0/from_new_{tag}.txt")


def run_fs(fs):
    print(f"== {fs}", flush=True)
    if shutil.which(MKFS[fs][0]) is None and not os.path.exists("/sbin/" + MKFS[fs][0]):
        print("  skipped, no mkfs tool")
        return
    work = tempfile.mkdtemp(prefix="f4-test-", dir="/var/tmp")
    idxdir = tempfile.mkdtemp(prefix="f4-idx-")  # outside the tested disk: changes under the index folder are ignored
    img, mnt, idx = work + "/disk.img", work + "/mnt", idxdir + "/index.f4"
    os.mkdir(mnt)
    mounted = False
    watcher = None
    try:
        sh("truncate", "-s", SIZE, img)
        sudo(*MKFS[fs], img)
        opts = "loop,uid=%d,gid=%d" % (os.getuid(), os.getgid()) if fs == "exfat" else "loop"
        sudo("mount", "-o", opts, img, mnt)
        mounted = True
        if fs != "exfat":
            sudo("chown", f"{os.getuid()}:{os.getgid()}", mnt)
        populate(mnt)
        sh("sync")  # Btrfs numbers its commits; let the data settle so generations differ
        t = time.time()
        r = f4(idx, "index", mnt)
        print("  index:", r.stderr.strip().splitlines()[-1] if r.stderr else r.stdout, f"({time.time()-t:.2f}s)")
        compare(idx, mnt, "after first read")

        # 1. changes while f4 is not running, caught up by `f4 update`
        mutate(mnt, "off", 0)
        sh("sync")
        r = f4(idx, "update")
        print("  update:", " | ".join(r.stderr.strip().splitlines()))
        compare(idx, mnt, "update after changes made while f4 was off", sizes=False)

        # 2. live changes (fanotify, needs root); exFAT cannot be watched this way
        watcher = subprocess.Popen(
            ["sudo", "env", "F4_INDEX=" + idx, F4, "watch"], stderr=subprocess.PIPE, text=True, start_new_session=True
        )
        time.sleep(3)
        mutate(mnt, "live", 10)
        time.sleep(2)
        sudo("pkill", "-INT", "-f", f"^{F4} watch", check=False)
        try:
            err = watcher.communicate(timeout=30)[1]
        except subprocess.TimeoutExpired:
            sudo("pkill", "-KILL", "-f", f"^{F4} watch", check=False)
            err = watcher.communicate()[1]
        watcher = None
        marked = "fanotify mark failed" not in err and "fanotify unavailable" not in err
        if marked:
            compare(idx, mnt, "live (fanotify) changes, seen after stopping watch", sizes=False)
            f = f"{mnt}/d11/s1/file_11_1_0.txt"
            check(f4_paths(idx, mnt).get(f) == f"{os.path.getsize(f)}B", "live: size of a file written while watching is current")
        else:
            print("  note: fanotify not available on this file system:", err.strip().splitlines()[-1:])
        # whatever the watcher missed, update must repair
        f4(idx, "update")
        compare(idx, mnt, "after a final update", sizes=False)

        # 3. a file written without a rename (size changes only)
        open(f"{mnt}/d9/s0/file_9_0_0.txt", "a").write("more" * 50)
        sh("sync")
        r = f4(idx, "update")
        a = f4_paths(idx, mnt)[f"{mnt}/d9/s0/file_9_0_0.txt"]
        # 4. one small change after everything is settled: how much does catch-up re-read?
        sh("sync")
        time.sleep(1)
        open(f"{mnt}/d20/s0/one_more_file.txt", "w").write("1")
        sh("sync")
        r = f4(idx, "update")
        print("  update after one new file:", " | ".join(r.stderr.strip().splitlines()))
        compare(idx, mnt, "after one more file", sizes=False)
        print(f"  note: size after in-place write and update: {a} (real {os.path.getsize(mnt + '/d9/s0/file_9_0_0.txt')}B)")
    finally:
        if watcher:
            sudo("pkill", "-KILL", "-f", f"^{F4} watch", check=False)
        if mounted:
            sudo("umount", mnt, check=False)
            sudo("umount", "-l", mnt, check=False)
        sudo("rm", "-rf", work, idxdir, check=False)


def main():
    if not os.path.exists(F4):
        sys.exit("build first: cargo build --release")
    want = sys.argv[1:] or list(MKFS)
    for fs in want:
        run_fs(fs)
    print("\nFAILED: %d" % len(fails) if fails else "\nall checks passed")
    sys.exit(1 if fails else 0)


if __name__ == "__main__":
    main()
