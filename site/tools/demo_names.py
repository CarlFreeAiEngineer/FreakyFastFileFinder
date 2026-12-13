#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# ///
"""Build site/demo/names.txt.gz: the real file names the home page's search box searches.

Only macOS system folders (nothing personal, nothing a user installed): /System/Library,
/System/Applications and /usr without /usr/local. One line per entry, depth first: the depth
as one character (chr(48 + depth)), then the name, then "/" if it is a folder. The page
rebuilds each path from the depth. Run on a Mac: uv run site/tools/demo_names.py
"""
import gzip, os, sys

ROOTS = ["/System/Library", "/System/Applications", "/usr"]
SKIP = {"/usr/local"}
OUT = os.path.join(os.path.dirname(__file__), "..", "demo", "names.txt.gz")

lines, count = [], 0

def walk(path, depth):
    global count
    try:
        entries = sorted(os.scandir(path), key=lambda e: e.name)
    except OSError:
        return
    for e in entries:
        if e.path in SKIP or "\n" in e.name:
            continue
        is_dir = e.is_dir(follow_symlinks=False)
        lines.append(chr(48 + depth) + e.name + ("/" if is_dir else ""))
        count += 1
        if is_dir:
            walk(e.path, depth + 1)

for r in ROOTS:
    lines.append(chr(48) + r + "/")
    count += 1
    walk(r, 1)
os.makedirs(os.path.dirname(OUT), exist_ok=True)
data = ("\n".join(lines) + "\n").encode()
with open(OUT, "wb") as f:
    f.write(gzip.compress(data, 9, mtime=0))
print(f"{count} entries, {len(data)/1e6:.1f} MB, {os.path.getsize(OUT)/1e6:.2f} MB gzipped -> {OUT}", file=sys.stderr)
