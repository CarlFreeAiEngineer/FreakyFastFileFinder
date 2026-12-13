#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.9"
# dependencies = []
# ///
"""First-read speed on Linux: about one million files on a loopback image, read with
and without the per-file statx call (F4_NOSTAT=1 skips it), warm and cold cache.

    uv run tests/linux_bench.py ext4 xfs btrfs        (default: ext4)
Needs sudo and a built target/release/f4. The image (4 GB sparse file under /var/tmp)
is removed at the end.
"""
import os, re, subprocess, sys, tempfile, time

HERE = os.path.dirname(os.path.abspath(__file__))
F4 = os.path.join(os.path.dirname(HERE), "target", "release", "f4")
FILES = int(os.environ.get("BENCH_FILES", "1000000"))
PER_DIR = 1000
MKFS = {
    "ext4": ["mkfs.ext4", "-q", "-F", "-i", "4096"],
    "xfs": ["mkfs.xfs", "-q", "-f"],
    "btrfs": ["mkfs.btrfs", "-q", "-f"],
}


def sudo(*a, **kw):
    return subprocess.run(["sudo", *a], check=kw.pop("check", True), text=True, capture_output=True, **kw)


def timed_index(mnt, idx, nostat, cold):
    sudo("sync")
    if cold:
        sudo("sh", "-c", "echo 3 > /proc/sys/vm/drop_caches")
    env = ["env", "F4_INDEX=" + idx] + (["F4_NOSTAT=1"] if nostat else [])
    t = time.time()
    r = sudo(*env, F4, "index", mnt)
    wall = time.time() - t
    m = re.search(r"(\d+) entries in ([\d.]+)(ms|s|µs)", r.stderr)
    return wall, m.group(0) if m else r.stderr.strip()


def run(fs):
    work = tempfile.mkdtemp(prefix="f4-bench-", dir="/var/tmp")
    idxdir = tempfile.mkdtemp(prefix="f4-idx-")
    img, mnt = work + "/disk.img", work + "/mnt"
    os.mkdir(mnt)
    mounted = False
    try:
        subprocess.run(["truncate", "-s", "4G", img], check=True)
        sudo(*MKFS[fs], img)
        sudo("mount", "-o", "loop", img, mnt)
        mounted = True
        sudo("chown", f"{os.getuid()}:{os.getgid()}", mnt)
        t = time.time()
        for d in range(FILES // PER_DIR):
            p = f"{mnt}/dir{d:04d}"
            os.mkdir(p)
            for f in range(PER_DIR):
                fn = f"{p}/file_{d}_{f}.dat"
                with open(fn, "w"):
                    pass
                if f % 4 == 0:
                    os.truncate(fn, (d * 31 + f) * 17)  # a size without using disk blocks
        print(f"== {fs}: made {FILES} files in {time.time()-t:.0f}s, nproc={os.cpu_count()}", flush=True)
        for cold in (True, False):
            for nostat in (False, True):
                wall, line = timed_index(mnt, idxdir + "/i.f4", nostat, cold)
                print(f"  {'cold' if cold else 'warm'} cache, {'names only (no statx)' if nostat else 'sizes and dates (statx)'}: {line}  wall {wall:.2f}s", flush=True)
    finally:
        if mounted:
            sudo("umount", mnt, check=False)
        sudo("rm", "-rf", work, idxdir, check=False)


if __name__ == "__main__":
    for fs in sys.argv[1:] or ["ext4"]:
        run(fs)
