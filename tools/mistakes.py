#!/usr/bin/env python3
"""Puts mistakes into copies of the program and shows which ones no test notices.

    tools/mistakes.py                        a minute of mistakes everywhere
    tools/mistakes.py src/proxy src/net      only in these files and folders
    tools/mistakes.py --minutes 5 --seed 2   longer, and other mistakes

Every line that it prints is a place where a test may be missing. Some mistakes
make no difference to anybody, those need no test. Run it for code that is
about to be rewritten.
"""

import argparse
import os
import random
import re
import shutil
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FOLDER = ROOT / "target/mistakes"
COPIES = 3
# Looks are compared elsewhere, and other systems cannot be tested here.
LEFT_OUT = ("src/testing", "src/theme.rs", "macos", "windows")
MISTAKES = [(r" == ", " != "), (r" != ", " == "), (r" && ", " || "), (r" \|\| ", " && "),
            (r" < ", " >= "), (r" > ", " <= "), (r" <= ", " < "), (r" >= ", " > "),
            (r"\btrue\b", "false"), (r"\bfalse\b", "true"), (r" \+ 1\b", " + 2"), (r" - 1\b", " - 0"),
            (r"\bif !", "if "), (r"\.is_some\(\)", ".is_none()"), (r"\.is_none\(\)", ".is_some()"),
            (r"\.is_empty\(\)", ".is_empty() == false")]


def places(only):
    found = []
    for path in sorted((ROOT / "src").rglob("*.rs")):
        name = str(path.relative_to(ROOT))
        if any(part in name for part in LEFT_OUT) or (only and not any(name.startswith(o) for o in only)):
            continue
        code = re.split(r"#\[cfg\(.*test.*\)\]\nmod tests", path.read_text())[0]
        position = 0
        for number, line in enumerate(code.split("\n"), 1):
            if not re.match(r"\s*(//|#|assert|debug_assert)", line):
                for wrong, new in MISTAKES:
                    for match in re.finditer(wrong, line):
                        found.append((name, number, position + match.start(), position + match.end(), new, line.strip()))
            position += len(line) + 1
    return found


def test(copy):
    """Whether all tests pass, or nothing if it does not compile."""
    temporary = copy.parent / f"{copy.name}-tmp"
    shutil.rmtree(temporary, ignore_errors=True)
    temporary.mkdir()
    env = {**os.environ, "CARGO_PROFILE_DEV_DEBUG": "0", "SCENARIO_PATIENCE": "8", "TMPDIR": str(temporary)}
    # Without a network and with its own processes, a mistake harms nobody.
    box = ["bwrap", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--bind", str(copy.parent),
           str(copy.parent), "--unshare-net", "--unshare-pid", "--die-with-parent", "--chdir", str(copy)]
    try:
        result = subprocess.run([*box, "cargo", "test", "--offline"], env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, errors="replace", timeout=240)
    except subprocess.TimeoutExpired:
        return False
    (copy.parent / "last.txt").write_text(result.stdout + result.stderr)
    if "could not compile" in result.stderr:
        return None
    return result.returncode == 0


def main():
    options = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    options.add_argument("only", nargs="*", help="files or folders")
    options.add_argument("--minutes", type=float, default=1)
    options.add_argument("--seed", type=int, default=1)
    options = options.parse_args()
    todo = places(options.only)
    if not todo:
        sys.exit("there is no code at these places")
    print(f"{len(todo)} possible mistakes", flush=True)
    random.Random(options.seed).shuffle(todo)
    queue, lock = iter(todo), threading.Lock()
    noticed, missed = [], []
    first = FOLDER / "0"

    def prepare(number):
        copy = FOLDER / str(number)
        if number:
            # Everything but the program itself is compiled already.
            shutil.rmtree(copy, ignore_errors=True)
            shutil.copytree(first, copy, symlinks=True)
        else:
            copy.mkdir(parents=True, exist_ok=True)
            subprocess.run(["rsync", "-a", "--delete", "--exclude=/target", "--exclude=/.git", f"{ROOT}/", f"{copy}/"], check=True)
        if not test(copy):
            sys.exit("the tests fail without a mistake:\n" + (FOLDER / "last.txt").read_text()[-3000:])

    def work(number, stop):
        copy = FOLDER / str(number)
        while time.monotonic() < stop:
            with lock:
                place = next(queue, None)
            if not place:
                return
            name, line, start, end, new, text = place
            path = copy / name
            good = path.read_text()
            path.write_text(good[:start] + new + good[end:])
            passed = test(copy)
            path.write_text(good)
            if passed is None:
                continue
            with lock:
                (missed if passed else noticed).append(place)
                if passed:
                    print(f"missed  {name}:{line}  {good[start:end].strip()} -> {new.strip()}\n        {text}", flush=True)

    try:
        prepare(0)
        with ThreadPoolExecutor(COPIES) as pool:
            list(pool.map(prepare, range(1, COPIES)))
            stop = time.monotonic() + options.minutes * 60
            list(pool.map(work, range(COPIES), [stop] * COPIES))
    finally:
        # The first one stays, so that the next time starts faster.
        for number in range(1, COPIES):
            shutil.rmtree(FOLDER / str(number), ignore_errors=True)
    print(f"{len(noticed)} of {len(noticed) + len(missed)} mistakes were noticed")


if __name__ == "__main__":
    main()
