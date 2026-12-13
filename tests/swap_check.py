#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.10"
# ///
"""Check that searches keep answering while f4 serve reads disks.

Start `f4 serve --reload 0.25` (with F4_INDEX pointing at a new, empty
index file so the first read happens), then run:

    uv run tests/swap_check.py SERVICE_URL NEW_FILE [SECONDS]

It reports when the first and the last disk became searchable, then creates
NEW_FILE, says how long until a search finds it, and times searches for
SECONDS (default 45) while the service keeps disks current. NEW_FILE should
be on a disk the system cannot watch (FAT or exFAT) to test the re-read and
swap. The file is removed at the end.
"""
import json
import os
import statistics
import sys
import time
import urllib.parse
import urllib.request


def main() -> None:
    url, new_file = sys.argv[1].rstrip("/") + "/", sys.argv[2]
    seconds = float(sys.argv[3]) if len(sys.argv) > 3 else 45.0

    def get(p: str) -> dict:
        return json.load(urllib.request.urlopen(url + p, timeout=30))

    t0 = time.time()
    first = None
    while True:
        st = get("status")
        if st["entries"] and first is None:
            first = time.time() - t0
        if not st["indexing"]:
            break
        time.sleep(0.2)
    print(f"first disk searchable after {first:.1f} s, all after {time.time() - t0:.1f} s, {st['entries']} entries")

    name = os.path.basename(new_file)
    q = "search?limit=5&q=" + urllib.parse.quote(name)
    open(new_file, "w").close()
    lat, found = [], None
    t1 = time.time()
    try:
        while time.time() - t1 < seconds:
            a = time.time()
            r = get(q)
            ms = (time.time() - a) * 1000
            lat.append(ms)
            if ms > 200:
                print(f"  slow search: {ms:.0f} ms at {time.time() - t0:.1f} s after start")
            if r["total"] and found is None:
                found = time.time() - t1
            time.sleep(0.05)
    finally:
        os.remove(new_file)
    lat.sort()
    print(f"new file found after {'%.1f s' % found if found is not None else 'NOT FOUND'}")
    print(
        f"{len(lat)} searches: median {statistics.median(lat):.1f} ms, "
        f"99% {lat[int(len(lat) * 0.99)]:.1f} ms, worst {lat[-1]:.1f} ms"
    )


if __name__ == "__main__":
    main()
