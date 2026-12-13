#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# ///
"""Build the Windows app: target/F4-windows/ (F4.exe, bin/f4.exe) and
target/F4-windows-VERSION.zip. Run on Windows from the repository root:

    uv run win/build.py             # build and zip
    uv run win/build.py --install   # also put it in %LOCALAPPDATA%\\Programs\\F4 and start it
    uv run win/build.py --installer # also make target/F4-Setup-VERSION.exe (win/installer.iss; needs
                                    # Inno Setup: winget install JRSoftware.InnoSetup)

Needs Rust's MSVC toolchain and Microsoft's C++ build tools (specs/windows-app.md).
"""
import json, os, re, shutil, subprocess, sys, time, urllib.request, zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TOOLCHAIN = "stable-x86_64-pc-windows-msvc"


def run(*cmd, cwd=ROOT):
    print("+", " ".join(map(str, cmd)), flush=True)
    subprocess.run(cmd, cwd=cwd, check=True)


def version():
    m = re.search(r'^version\s*=\s*"([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)
    return m.group(1)


def stop_running():
    """Quit a running F4 so its files can be replaced: first the service
    (POST /quit; it saves the index), then the tray app. Windows ignores case
    in names, so `taskkill /im F4.exe` would end f4.exe too: hence the order."""
    info = Path(os.environ["LOCALAPPDATA"]) / "FreakyFastFileFinder" / "service.json"
    try:
        port = json.loads(info.read_text())["port"]
        url = f"http://127.0.0.1:{port}"
        urllib.request.urlopen(urllib.request.Request(url + "/quit", method="POST"), timeout=3)
        for _ in range(100):  # up to 20 s to save
            time.sleep(0.2)
            urllib.request.urlopen(url + "/status", timeout=1)
    except Exception:
        pass  # not running, or gone
    subprocess.run(["taskkill", "/im", "F4.exe", "/f"], capture_output=True)
    time.sleep(0.5)


def main():
    run("cargo", f"+{TOOLCHAIN}", "build", "--release")
    run("cargo", f"+{TOOLCHAIN}", "build", "--release", cwd=ROOT / "win")
    out = ROOT / "target" / "F4-windows"
    shutil.rmtree(out, ignore_errors=True)
    (out / "bin").mkdir(parents=True)
    shutil.copy2(ROOT / "win" / "target" / "release" / "F4.exe", out / "F4.exe")
    shutil.copy2(ROOT / "target" / "release" / "f4.exe", out / "bin" / "f4.exe")
    z = ROOT / "target" / f"F4-windows-{version()}.zip"
    with zipfile.ZipFile(z, "w", zipfile.ZIP_DEFLATED) as f:
        for p in sorted(out.rglob("*")):
            if p.is_file():
                f.write(p, Path("F4") / p.relative_to(out))
    print("built", z)
    if "--installer" in sys.argv:
        places = [shutil.which("iscc"),
                  Path(os.environ["LOCALAPPDATA"]) / "Programs" / "Inno Setup 6" / "ISCC.exe",
                  Path(os.environ.get("ProgramFiles(x86)", "")) / "Inno Setup 6" / "ISCC.exe"]
        iscc = next((p for p in places if p and Path(p).exists()), None)
        if not iscc:
            sys.exit("Inno Setup is missing: winget install JRSoftware.InnoSetup")
        run(iscc, f"/DVersion={version()}", ROOT / "win" / "installer.iss")
        print("built", ROOT / "target" / f"F4-Setup-{version()}.exe")
    if "--install" in sys.argv:
        dest = Path(os.environ["LOCALAPPDATA"]) / "Programs" / "F4"
        stop_running()
        shutil.copytree(out, dest, dirs_exist_ok=True)
        subprocess.Popen([str(dest / "F4.exe")], close_fds=True, creationflags=0x00000008)  # DETACHED_PROCESS
        print("installed and started", dest / "F4.exe")


if __name__ == "__main__":
    main()
