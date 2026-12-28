#!/usr/bin/env python3
"""Makes the packages for Linux in `target/packages`.

    tools/package/linux.py

`AJProxy-x86_64.AppImage` runs everywhere without being installed. It has no
built-in browser, as that needs WebKitGTK, which not every system has.
`ajproxy_amd64.deb` is for Debian, Ubuntu and Kali, and has all of it.

They run on systems that are as new as the one that makes them, or newer.
"""

import hashlib
import os
import re
import shutil
import subprocess
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
OUT = ROOT / "target/packages"
# Starts the program out of the file. It needs nothing of the system.
RUNTIME = "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64"
RUNTIME_SHA256 = "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d"
MAINTAINER = "jafarov007 <jafarov007@users.noreply.github.com>"


def run(*command, **options):
    print("+", *command, flush=True)
    subprocess.run([str(part) for part in command], check=True, cwd=ROOT, **options)


def version():
    return re.search(r'^version = "(.*)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]


def build(folder, *options):
    run("cargo", "build", "--release", "--locked", *options, env={**os.environ, "CARGO_TARGET_DIR": str(ROOT / folder)})
    return ROOT / folder / "release/ajproxy"


def tree(name, program):
    """The files as they are installed."""
    root = OUT / name
    shutil.rmtree(root, ignore_errors=True)
    for source, place, mode in [
        (program, "usr/bin/ajproxy", 0o755),
        (HERE / "ajproxy.desktop", "usr/share/applications/ajproxy.desktop", 0o644),
        (ROOT / "assets/logo/app.svg", "usr/share/icons/hicolor/scalable/apps/ajproxy.svg", 0o644),
        (ROOT / "assets/logo/app.png", "usr/share/icons/hicolor/256x256/apps/ajproxy.png", 0o644),
        (ROOT / "LICENSE", "usr/share/doc/ajproxy/copyright", 0o644),
    ]:
        target = root / place
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, target)
        target.chmod(mode)
    for folder in [root, *root.rglob("*")]:
        if folder.is_dir():
            folder.chmod(0o755)
    return root


def appimage():
    root = tree("AppDir", build("target/portable", "--no-default-features"))
    (root / "AppRun").symlink_to("usr/bin/ajproxy")
    shutil.copyfile(HERE / "ajproxy.desktop", root / "ajproxy.desktop")
    shutil.copyfile(ROOT / "assets/logo/app.png", root / "ajproxy.png")
    (root / ".DirIcon").symlink_to("ajproxy.png")
    with urllib.request.urlopen(RUNTIME, timeout=60) as answer:
        runtime = answer.read()
    if hashlib.sha256(runtime).hexdigest() != RUNTIME_SHA256:
        raise SystemExit("the runtime of AppImage is not the known one")
    files = OUT / "files.squashfs"
    files.unlink(missing_ok=True)
    run("mksquashfs", root, files, "-root-owned", "-noappend", "-comp", "zstd", "-quiet", "-no-progress")
    result = OUT / "AJProxy-x86_64.AppImage"
    result.write_bytes(runtime + files.read_bytes())
    result.chmod(0o755)
    files.unlink()
    return result


def deb():
    root = tree("deb", build("target"))
    size = sum(file.stat().st_size for file in root.rglob("*") if file.is_file()) // 1024
    control = f"""Package: ajproxy
Version: {version()}
Architecture: amd64
Maintainer: {MAINTAINER}
Installed-Size: {size}
Depends: libc6 (>= 2.35), libgcc-s1, libdbus-1-3, libgtk-3-0t64 | libgtk-3-0, libwebkit2gtk-4.1-0, libgl1
Recommends: libnss3-tools, pkexec | policykit-1, xdg-desktop-portal | zenity
Suggests: nftables
Section: net
Priority: optional
Homepage: https://github.com/jafarov007/AJProxy
Description: intercepting proxy for web security testing
 Captures the HTTP and HTTPS traffic of a browser, an app or another device,
 and lets you search, change, repeat and automate it in one desktop
 application.
"""
    (root / "DEBIAN").mkdir(mode=0o755)
    (root / "DEBIAN/control").write_text(control)
    result = OUT / "ajproxy_amd64.deb"
    run("dpkg-deb", "--root-owner-group", "--build", root, result)
    return result


if __name__ == "__main__":
    OUT.mkdir(parents=True, exist_ok=True)
    for made in (appimage(), deb()):
        print(made, f"{made.stat().st_size / 1e6:.1f} MB")
