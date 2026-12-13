#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# ///
"""Build the Linux app: target/F4-linux/ (F4, bin/f4, f4.png, F4.desktop),
target/F4-VERSION-linux-ARCH.tar.gz and, where dpkg-deb exists, target/f4_VERSION_ARCH.deb.
Run on Linux from the repository root:

    uv run linux/build.py             # build, tar.gz and .deb
    uv run linux/build.py --install   # also put it in ~/.local/opt/F4, add it to the apps menu, start it

Needs Rust 1.92 or newer (rustup; Debian 13's own is too old for the window library) and the
libraries the window uses (specs/linux-app.md):
    sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev libxdo-dev
"""
import json, os, platform, re, shutil, struct, subprocess, sys, tarfile, time, urllib.request, zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
ARCH = platform.machine()                                   # x86_64, aarch64
DEB_ARCH = {"x86_64": "amd64", "aarch64": "arm64"}.get(ARCH, ARCH)
DEPENDS = "libwebkit2gtk-4.1-0, libgtk-3-0, libayatana-appindicator3-1, libxdo3, xdg-utils"

DESKTOP = """[Desktop Entry]
Type=Application
Name=F4
GenericName=File Finder
Comment=Find any file as you type
Exec={exe}
Icon={icon}
Categories=Utility;FileTools;
Keywords=find;search;file;everything;
StartupNotify=false
"""


def run(*cmd, cwd=ROOT):
    print("+", " ".join(map(str, cmd)), flush=True)
    subprocess.run(cmd, cwd=cwd, check=True)


def version():
    return re.search(r'^version\s*=\s*"([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M).group(1)


def png(rgba: bytes, size: int) -> bytes:
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    rows = b"".join(b"\0" + rgba[y * size * 4:(y + 1) * size * 4] for y in range(size))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b""))


def stop_running():
    """Quit a running F4: the service first (it saves the index), then the app."""
    cache = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "FreakyFastFileFinder"
    try:
        port = json.loads((cache / "service.json").read_text())["port"]
        url = f"http://127.0.0.1:{port}"
        urllib.request.urlopen(urllib.request.Request(url + "/quit", method="POST"), timeout=3)
        for _ in range(100):
            time.sleep(0.2)
            urllib.request.urlopen(url + "/status", timeout=1)
    except Exception:
        pass  # not running, or gone
    subprocess.run(["pkill", "-x", "F4"], capture_output=True)
    time.sleep(0.5)


def main():
    run("cargo", "build", "--release")
    run("cargo", "build", "--release", cwd=ROOT / "win")     # win/ is the tray app for Windows and Linux
    v = version()
    out = ROOT / "target" / "F4-linux"
    shutil.rmtree(out, ignore_errors=True)
    (out / "bin").mkdir(parents=True)
    shutil.copy2(ROOT / "win" / "target" / "release" / "F4", out / "F4")
    shutil.copy2(ROOT / "target" / "release" / "f4", out / "bin" / "f4")
    rgba = subprocess.run([out / "F4", "--icon-rgba", "256"], capture_output=True, check=True).stdout
    (out / "f4.png").write_bytes(png(rgba, 256))
    (out / "F4.desktop").write_text(DESKTOP.format(exe="F4", icon="f4"))
    (out / "README.txt").write_text(
        "F4: find any file as you type. https://FreakyFastFileFinder.com\n\n"
        "Run ./F4 from this folder. It shows in the tray; Ctrl+Alt+F brings the window up.\n"
        "On a desktop where that shortcut does nothing (Wayland), bind a key of your own to this F4 program:\n"
        "starting it again shows the window of the one already running.\n\n"
        f"Needs these libraries (Debian and Ubuntu names): {DEPENDS}\n")

    tgz = ROOT / "target" / f"F4-{v}-linux-{ARCH}.tar.gz"
    with tarfile.open(tgz, "w:gz") as t:
        t.add(out, arcname="F4")
    print("built", tgz)

    if shutil.which("dpkg-deb"):
        pkg = ROOT / "target" / "deb"
        shutil.rmtree(pkg, ignore_errors=True)
        lib = pkg / "usr" / "lib" / "f4"
        (lib / "bin").mkdir(parents=True)
        shutil.copy2(out / "F4", lib / "F4")
        shutil.copy2(out / "bin" / "f4", lib / "bin" / "f4")
        (pkg / "usr" / "bin").mkdir(parents=True)
        os.symlink("../lib/f4/F4", pkg / "usr" / "bin" / "F4")       # the app
        os.symlink("../lib/f4/bin/f4", pkg / "usr" / "bin" / "f4")   # the command line
        apps = pkg / "usr" / "share" / "applications"
        icons = pkg / "usr" / "share" / "icons" / "hicolor" / "256x256" / "apps"
        apps.mkdir(parents=True)
        icons.mkdir(parents=True)
        (apps / "F4.desktop").write_text(DESKTOP.format(exe="F4", icon="f4"))
        shutil.copy2(out / "f4.png", icons / "f4.png")
        size = sum(p.stat().st_size for p in pkg.rglob("*") if p.is_file()) // 1024
        (pkg / "DEBIAN").mkdir()
        (pkg / "DEBIAN" / "control").write_text(
            f"Package: f4\nVersion: {v}\nArchitecture: {DEB_ARCH}\nMaintainer: F4 <hello@FreakyFastFileFinder.com>\n"
            f"Installed-Size: {size}\nDepends: {DEPENDS}\nSection: utils\nPriority: optional\n"
            "Homepage: https://FreakyFastFileFinder.com\n"
            "Description: Find any file by name as you type\n"
            " F4 (FreakyFastFileFinder) knows the name of every file on every disk and\n"
            " searches all of them in milliseconds on every keystroke. A tray app (F4)\n"
            " and a command line (f4) that also serves AI agents over MCP.\n")
        deb = ROOT / "target" / f"f4_{v}_{DEB_ARCH}.deb"
        run("dpkg-deb", "--build", "--root-owner-group", pkg, deb)
        print("built", deb)

    if "--install" in sys.argv:
        dest = Path.home() / ".local" / "opt" / "F4"
        stop_running()
        shutil.copytree(out, dest, dirs_exist_ok=True)
        share = Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local" / "share"))
        (share / "applications").mkdir(parents=True, exist_ok=True)
        (share / "applications" / "F4.desktop").write_text(DESKTOP.format(exe=f'"{dest / "F4"}"', icon=dest / "f4.png"))
        subprocess.Popen([dest / "F4"], start_new_session=True, stdin=subprocess.DEVNULL,
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        print("installed and started", dest / "F4")


if __name__ == "__main__":
    main()
