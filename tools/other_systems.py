#!/usr/bin/env python3
"""Checks on Linux that the code for Windows and macOS fits together.

Nothing is linked or run. The C libraries are not compiled: this script also
plays their compiler and only leaves empty files, as the types are all that
counts here.
"""

import os
import shutil
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
HEADERS = [Path("/usr/include"), Path("/usr/include/x86_64-linux-gnu")]
SYSTEMS = {"Windows": "x86_64-pc-windows-msvc", "macOS": "aarch64-apple-darwin"}


def pretend_to_compile(arguments):
    if {"-E", "/E", "-EP", "/EP"} & set(arguments):
        source = [a for a in arguments if a.endswith(".c")]
        includes = [f"-I{a[2:]}" for a in arguments if a[:2] in ("-I", "/I") and len(a) > 2]
        os.execvp("gcc", ["gcc", "-E", *includes, *source])
    for before, argument in zip([""] + arguments, arguments):
        if before == "-o":
            Path(argument).touch()
        elif argument[:3] in ("-Fo", "/Fo"):
            Path(argument[3:]).touch()
        elif argument[:5].lower() in ("-out:", "/out:"):
            Path(argument[5:]).touch()
        elif argument.endswith((".a", ".lib")) and not argument.startswith("-"):
            Path(argument).touch()


def check(system, target):
    folder = ROOT / "target/other-systems"
    openssl = folder / "openssl"
    tool = folder / "cc"
    name = target.replace("-", "_")
    env = {**os.environ, f"CC_{name}": str(tool), f"CXX_{name}": str(tool), f"AR_{name}": str(tool),
           "OPENSSL_NO_VENDOR": "1", "OPENSSL_DIR": str(openssl), "AWS_LC_SYS_CMAKE_BUILDER": "0",
           "AWS_LC_SYS_PREBUILT_NASM": "1", "RUSTFLAGS": "-D warnings",
           "CARGO_TARGET_DIR": str(folder / system)}
    result = subprocess.run(["cargo", "check", "--tests", "--locked", "--target", target], cwd=ROOT, env=env,
                            stdin=subprocess.DEVNULL, capture_output=True, text=True, errors="replace")
    (folder / f"{system}.txt").write_text(result.stderr)
    return result.returncode == 0, result.stderr


def prepare():
    """What is missing for the check, or nothing."""
    installed = subprocess.run(["rustup", "target", "list", "--installed"], capture_output=True, text=True).stdout
    missing = [target for target in SYSTEMS.values() if target not in installed]
    if missing:
        return "rustup target add " + " ".join(missing)
    if not any((path / "openssl/opensslconf.h").exists() for path in HEADERS):
        return "install the headers of OpenSSL (libssl-dev)"
    folder = ROOT / "target/other-systems"
    headers = folder / "openssl/include/openssl"
    libraries = folder / "openssl/lib"
    if not headers.exists():
        libraries.mkdir(parents=True, exist_ok=True)
        for path in HEADERS:
            if (path / "openssl").exists():
                shutil.copytree(path / "openssl", headers, dirs_exist_ok=True)
        for library in ("libssl.a", "libcrypto.a", "libssl.lib", "libcrypto.lib"):
            (libraries / library).touch()
    tool = folder / "cc"
    tool.write_text(f'#!/bin/sh\nexec python3 -I "{Path(__file__).resolve()}" --compiler "$@"\n')
    tool.chmod(0o755)
    return None


def main():
    if sys.argv[1:2] == ["--compiler"]:
        return pretend_to_compile(sys.argv[2:])
    if not shutil.which("rustup") or (missing := prepare()):
        print("NOT TESTED:", missing if shutil.which("rustup") else "rustup is missing")
        sys.exit(1)
    with ThreadPoolExecutor() as pool:
        results = dict(zip(SYSTEMS, pool.map(lambda item: check(*item), SYSTEMS.items())))
    for system, (ok, text) in results.items():
        print(f"{system}: the types fit" if ok else f"{system}: FAILED\n{text[-3000:]}")
    sys.exit(0 if all(ok for ok, _ in results.values()) else 1)


if __name__ == "__main__":
    main()
