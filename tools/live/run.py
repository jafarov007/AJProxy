#!/usr/bin/env python3
"""Uses the finished program in closed boxes, each with a screen of its own.

    cargo build --release && tools/live/run.py [check ...]

A box sees this computer's programs, but not its files, screen or network.
Results and pictures are in `target/live/<check>`.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
OUT = ROOT / "target/live"
NEEDED = ["bwrap", "weston", "Xwayland", "xdotool", "import", "convert", "tesseract", "curl", "openssl",
          "dbus-run-session", "node", "certutil", "update-ca-certificates", "rustc"]
# Other boxes would disturb it.
ALONE = "speed"


def names():
    return re.findall(r"^@check\(.*\)\ndef (\w+)\(app\):\n    \"\"\"(.*)\"\"\"", (HERE / "checks.py").read_text(), re.M)


def box(name):
    out = OUT / name
    shutil.rmtree(out, ignore_errors=True)
    out.mkdir(parents=True)
    (out / "hosts").write_text("127.0.0.1 localhost jafarov007.github.io\n127.0.0.2 both.test\n127.0.0.3 only.test\n")
    # The real command changes copies of the folders with certificates.
    shutil.copytree("/etc/ssl/certs", out / "certs", symlinks=True)
    (out / "own-certs").mkdir()
    command = [
        "bwrap", "--unshare-all", "--uid", "0", "--gid", "0", "--cap-add", "ALL", "--die-with-parent", "--new-session",
        "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/home",
        "--tmpfs", "/root", "--tmpfs", "/run", "--tmpfs", "/dev/shm",
        "--ro-bind", str(program()), "/tmp/in/ajproxy", "--ro-bind", str(HERE), "/tmp/in/live",
        "--ro-bind", str(OUT / "speed-tool"), "/tmp/in/speed",
        "--bind", str(out), "/tmp/out", "--ro-bind", str(out / "hosts"), "/etc/hosts",
        "--bind", str(out / "certs"), "/etc/ssl/certs", "--bind", str(out / "own-certs"), "/usr/local/share/ca-certificates",
        "bash", "/tmp/in/live/box.sh", name,
    ]
    keep = {key: os.environ[key] for key in ("PATH",) if key in os.environ}
    try:
        with open(out / "box.log", "w") as log:
            subprocess.run(command, env=keep, stdin=subprocess.DEVNULL, stdout=log, stderr=log, timeout=170)
    except subprocess.TimeoutExpired:
        return {"ok": False, "seconds": 170, "note": "", "problem": "took too long"}
    finally:
        shutil.rmtree(out / "certs", ignore_errors=True)
        shutil.rmtree(out / "own-certs", ignore_errors=True)
    try:
        return json.loads((out / "result.json").read_text())
    except OSError:
        return {"ok": False, "seconds": 0, "note": "", "problem": (out / "box.log").read_text()[-3000:]}


def program():
    return Path(os.environ.get("AJPROXY", ROOT / "target/release/ajproxy"))


def main():
    missing = [name for name in NEEDED if not shutil.which(name)]
    if missing:
        sys.exit(f"NOT TESTED: the live checks need {', '.join(missing)}")
    if not program().exists():
        sys.exit("NOT TESTED: build the program first, with cargo build --release")
    wanted = sys.argv[1:]
    checks = [(name, title) for name, title in names() if not wanted or name in wanted]
    if not checks:
        sys.exit("there is no such check")
    started = time.monotonic()
    OUT.mkdir(parents=True, exist_ok=True)
    subprocess.run(["rustc", "-O", "--edition", "2021", "-o", OUT / "speed-tool", ROOT / "tools/speed/main.rs"], check=True)
    # Every box has its own screen, drawn by the processor.
    with ThreadPoolExecutor(max(1, min(5, (os.cpu_count() or 2) // 3))) as pool:
        results = list(pool.map(box, [name for name, _ in checks if name != ALONE]))
    checks.sort(key=lambda check: check[0] == ALONE)
    results += [box(name) for name, _ in checks if name == ALONE]
    for (name, title), result in zip(checks, results):
        print(f"{'ok    ' if result['ok'] else 'FAILED'} {title}  ({name}, {result['seconds']} s) {result['note']}")
        if not result["ok"]:
            print("       " + result["problem"].strip().replace("\n", "\n       "))
            print(f"       see {OUT / name}")
    failed = sum(not result["ok"] for result in results)
    print(f"{len(results) - failed} of {len(results)} live checks passed in {time.monotonic() - started:.0f} s")
    sys.exit(failed > 0)


if __name__ == "__main__":
    main()
