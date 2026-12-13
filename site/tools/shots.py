#!/usr/bin/env -S uv run --script
# /// script
# dependencies = ["playwright", "pillow"]
# ///
"""Take the website's screenshots of the real search page (site/img/*.webp).

Same demo index as media/record.py: system and app folders only, plus
/Users/Shared/Demo/freakyfast.txt. Needs target/release/f4. macOS.
Run: uv run site/tools/shots.py
"""
import io, os, subprocess, tempfile, time
from PIL import Image
from playwright.sync_api import sync_playwright

HERE = os.path.dirname(os.path.abspath(__file__))
F4 = os.path.join(HERE, "..", "..", "target", "release", "f4")
OUT = os.path.join(HERE, "..", "img")
FOLDERS = ["/System", "/Library", "/Applications", "/usr", "/opt", "/Users/Shared/Demo"]
PORT = 47476

tmp = tempfile.mkdtemp()
env = dict(os.environ, F4_INDEX=os.path.join(tmp, "demo.f4"))
os.makedirs("/Users/Shared/Demo", exist_ok=True)
with open("/Users/Shared/Demo/freakyfast.txt", "w") as f:
    f.write("Found it. Freaky fast.\n")
subprocess.run([F4, "index", *FOLDERS], env=env, check=True)
srv = subprocess.Popen([F4, "serve", "-p", str(PORT)], env=env)
time.sleep(2)
os.makedirs(OUT, exist_ok=True)

def save(png, name):
    Image.open(io.BytesIO(png)).save(os.path.join(OUT, name), "WEBP", quality=82)

try:
    with sync_playwright() as p:
        try: b = p.chromium.launch(channel="chrome")
        except Exception: b = p.chromium.launch()
        pg = b.new_page(viewport={"width": 960, "height": 560}, device_scale_factor=2, color_scheme="light")
        pg.goto(f"http://127.0.0.1:{PORT}/")
        pg.wait_for_timeout(800)
        pg.fill("#q", "ext:heic;jpg wallpaper")
        pg.wait_for_timeout(700)
        save(pg.screenshot(), "search-language.webp")
        pg.fill("#q", "freakyfast")
        pg.wait_for_timeout(700)
        row = pg.locator("#rows > *").first
        box = row.bounding_box()
        pg.mouse.click(box["x"] + 120, box["y"] + box["height"] / 2, button="right")
        pg.wait_for_timeout(500)
        save(pg.screenshot(), "right-click.webp")
        b.close()
finally:
    srv.terminate()
print("saved", os.listdir(OUT))
