#!/usr/bin/env -S uv run --script
# /// script
# requires-python = ">=3.11"
# ///
"""Build F4.app, the macOS menu bar app, into target/F4.app.

    uv run mac/build.py            build
    uv run mac/build.py --install  build, copy to /Applications and start it
    uv run mac/build.py --release  for Intel and Apple Silicon, signed with the
                                   Developer ID, notarized by Apple and stapled,
                                   packed as target/F4-VERSION.zip to give out

Needs the Rust tools (cargo) and Apple's command line tools (swiftc). With a
"Developer ID Application" certificate in the keychain every build is signed
with it (hardened runtime), so macOS keeps the app's permissions across
rebuilds; without one the app is signed for this computer only. --release
also needs the Rust target x86_64-apple-darwin and the notary login saved as
keychain profile F4-notary (specs/mac-app.md, "Signing and giving it out").
"""
import os
import shutil
import subprocess
import sys
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NOTARY_PROFILE = "F4-notary"
MAC = ROOT / "mac"
APP = ROOT / "target" / "F4.app"


def run(*cmd, **kw):
    print("+", " ".join(str(c) for c in cmd))
    subprocess.run([str(c) for c in cmd], check=True, **kw)


def developer_id():
    """The name of a Developer ID Application identity in the keychain, or None."""
    out = subprocess.run(["security", "find-identity", "-v", "-p", "codesigning"],
                         capture_output=True, text=True).stdout
    for line in out.splitlines():
        if '"Developer ID Application:' in line:
            return line.split('"')[1]
    return None


def main():
    version = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    release = "--release" in sys.argv
    ident = developer_id()
    if release and not ident:
        sys.exit("--release needs a Developer ID Application certificate in the keychain")
    if release:
        # One program for both kinds of Mac.
        arches = {"aarch64-apple-darwin": "arm64", "x86_64-apple-darwin": "x86_64"}
        # rustup's toolchain, which has the Intel target; Homebrew's cargo,
        # often first on the PATH, has only this Mac's own.
        env = dict(os.environ)
        cargo = "cargo"
        if shutil.which("rustup"):
            which = lambda tool: subprocess.run(["rustup", "which", tool], capture_output=True, text=True).stdout.strip()
            cargo, env["RUSTC"] = which("cargo"), which("rustc")
        for t in arches:
            run(cargo, "build", "--release", "--target", t, cwd=ROOT, env=env)
    else:
        run("cargo", "build", "--release", cwd=ROOT)

    if APP.exists():
        shutil.rmtree(APP)
    macos, res = APP / "Contents" / "MacOS", APP / "Contents" / "Resources"
    macos.mkdir(parents=True)
    res.mkdir(parents=True)
    if release:
        parts = []
        for t, a in arches.items():
            out = ROOT / "target" / f"F4-{a}"
            run("swiftc", "-O", "-target", f"{a}-apple-macos13.0", "-o", out, MAC / "App.swift")
            parts.append(out)
        run("lipo", "-create", "-output", macos / "F4", *parts)
        run("lipo", "-create", "-output", res / "f4", *(ROOT / "target" / t / "release" / "f4" for t in arches))
    else:
        run("swiftc", "-O", "-o", macos / "F4", MAC / "App.swift")
        shutil.copy2(ROOT / "target" / "release" / "f4", res / "f4")
    plist = (MAC / "Info.plist").read_text(encoding="utf-8").replace("VERSION", version)
    (APP / "Contents" / "Info.plist").write_text(plist, encoding="utf-8")

    # The icon: the app draws its own, then the system tools size and pack it.
    work = ROOT / "target" / "F4.iconset"
    if work.exists():
        shutil.rmtree(work)
    work.mkdir()
    big = work / "icon_512x512@2x.png"
    run(macos / "F4", "--icon", big)
    for size in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            name = f"icon_{size}x{size}{'@2x' if scale == 2 else ''}.png"
            if name != big.name:
                run("sips", "-z", size * scale, size * scale, big, "--out", work / name, stdout=subprocess.DEVNULL)
    run("iconutil", "-c", "icns", work, "-o", res / "F4.icns")

    # The identifier is fixed so macOS keeps the app's permissions. With the
    # Developer ID: hardened runtime and a secure timestamp, as notarizing needs.
    if ident:
        sign = ["codesign", "--force", "--options", "runtime", "--timestamp", "--sign", ident]
    else:
        sign = ["codesign", "--force", "--sign", "-"]
    run(*sign, "--identifier", "com.freakyfastfilefinder.F4", res / "f4")
    run(*sign, APP)
    print(f"built {APP}" + (f", signed by {ident}" if ident else ", signed for this computer only"))

    if release:
        # Apple checks the app for malware and records it as notarized; the
        # ticket is stapled into the app so it opens without a warning even
        # offline. The zip people download is made after stapling.
        zipped = ROOT / "target" / f"F4-{version}.zip"
        zipped.unlink(missing_ok=True)
        run("ditto", "-c", "-k", "--keepParent", APP, zipped)
        run("xcrun", "notarytool", "submit", zipped, "--keychain-profile", NOTARY_PROFILE, "--wait")
        run("xcrun", "stapler", "staple", APP)
        zipped.unlink()
        run("ditto", "-c", "-k", "--keepParent", APP, zipped)
        run("spctl", "--assess", "--type", "execute", "--verbose", APP)
        print(f"ready to give out: {zipped}")

    if "--install" in sys.argv:
        dest = Path("/Applications/F4.app")
        subprocess.run(["osascript", "-e", 'quit app id "com.freakyfastfilefinder.F4"'], capture_output=True)
        # Wait until the old one is really gone, or `open` below would only
        # wake the copy that is on its way out.
        for _ in range(100):
            if subprocess.run(["pgrep", "-f", f"{dest}/Contents/MacOS/F4"], capture_output=True).returncode != 0:
                break
            time.sleep(0.2)
        if dest.exists():
            shutil.rmtree(dest)
        shutil.copytree(APP, dest, symlinks=True)
        run("open", dest)
        print(f"installed and started {dest}")


if __name__ == "__main__":
    main()
