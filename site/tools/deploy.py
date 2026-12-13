#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# ///
"""Put the website live: copy site/ to the web host, and the downloads to its files/ folder.

The host is contabix (its ssh name; pass another as the first argument, such as
ordinarydata.com). Pages go to ~/domains/freakyfastfilefinder.com/, which the host's web
server (Caddy) serves as https://FreakyFastFileFinder.com/. Downloads (site/files/*.zip,
not in git: copy a release there first) are added, never deleted, so old links keep working.
Rebuilds facts.html, privacy.html and index.md from their sources first. Needs rsync and ssh.
Run from the repo: uv run site/tools/deploy.py
"""
import os, subprocess, sys

HOST = sys.argv[1] if len(sys.argv) > 1 else "contabix"
HERE = os.path.dirname(os.path.abspath(__file__))
SITE = os.path.join(HERE, "..")
DEST = f"{HOST}:domains/freakyfastfilefinder.com/"

def run(*cmd):
    print("+", " ".join(cmd))
    subprocess.run(cmd, check=True)

run("uv", "run", os.path.join(HERE, "build_pages.py"))
run("uv", "run", os.path.join(HERE, "build_md.py"))
run("rsync", "-a", "--delete", "--exclude", "tools", "--exclude", "files", "--exclude", ".DS_Store", SITE + "/", DEST)
if os.path.isdir(os.path.join(SITE, "files")):
    run("rsync", "-a", "--exclude", ".DS_Store", os.path.join(SITE, "files") + "/", DEST + "files/")
run("curl", "-s", "-o", os.devnull, "-w", "home page answers %{http_code}\n", "https://FreakyFastFileFinder.com/")
