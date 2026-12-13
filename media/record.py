#!/usr/bin/env -S uv run --script
# /// script
# dependencies = ["playwright"]
# ///
"""Record the README demo: demo.gif and demo.webm beside this script.

Indexes only system and app folders (nothing personal shows), plus one file,
/Users/Shared/Demo/freakyfast.txt, for the ending. The demo index is its own
file, so the real index is untouched. Needs ffmpeg and target/release/f4
(cargo build --release). macOS. Run: uv run media/record.py
"""
import glob, os, shutil, subprocess, sys, tempfile, time
from playwright.sync_api import sync_playwright

HERE = os.path.dirname(os.path.abspath(__file__))
F4 = os.path.join(HERE, "..", "target", "release", "f4")
FOLDERS = ["/System", "/Library", "/Applications", "/usr", "/opt", "/Users/Shared/Demo"]
WORDS = [("wallpaper", 1600), ("ext:heic", 1600), ("python", 1600), ("freakyfast", 3500)]
PORT, W, H = 47474, 960, 540

tmp = tempfile.mkdtemp()
env = dict(os.environ, F4_INDEX=os.path.join(tmp, "demo.f4"))
os.makedirs("/Users/Shared/Demo", exist_ok=True)
with open("/Users/Shared/Demo/freakyfast.txt", "w") as f:
    f.write("Found it. Freaky fast.\n")
subprocess.run([F4, "index", *FOLDERS], env=env, check=True)
srv = subprocess.Popen([F4, "serve", "-p", str(PORT)], env=env)
time.sleep(2)
try:
    with sync_playwright() as p:
        try: b = p.chromium.launch(channel="chrome")
        except Exception: b = p.chromium.launch()
        ctx = b.new_context(viewport={"width": W, "height": H}, color_scheme="light",
                            record_video_dir=tmp, record_video_size={"width": W, "height": H})
        pg = ctx.new_page()
        pg.goto(f"http://127.0.0.1:{PORT}/")
        pg.wait_for_timeout(1200)
        q = pg.locator("#q")
        for i, (word, hold) in enumerate(WORDS):
            for ch in word:
                q.press_sequentially(ch)
                pg.wait_for_timeout(140)
            pg.wait_for_timeout(hold)
            if i < len(WORDS) - 1:  # select all, so the next word replaces it (the empty list never shows)
                q.press("ControlOrMeta+a")
                pg.wait_for_timeout(250)
        ctx.close(); b.close()
finally:
    srv.terminate()
raw = glob.glob(os.path.join(tmp, "*.webm"))[0]
cut = ["ffmpeg", "-v", "error", "-y", "-ss", "1.15", "-i", raw]  # drop the page loading
subprocess.run(cut + ["-c:v", "libvpx-vp9", "-b:v", "0", "-crf", "32", "-an", os.path.join(HERE, "demo.webm")], check=True)
subprocess.run(cut + ["-vf", "fps=12,split[a][b];[a]palettegen=max_colors=64:stats_mode=diff[p];"
                      "[b][p]paletteuse=dither=none:diff_mode=rectangle", os.path.join(HERE, "demo.gif")], check=True)
shutil.rmtree(tmp)
print("wrote demo.gif and demo.webm in", HERE)
