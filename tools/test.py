#!/usr/bin/env python3
"""Tests everything and says what works. Run it before every commit.

    tools/test.py            everything
    tools/test.py --quick    without the finished program in its boxes
    tools/test.py --long     also half a million random clicks, and all tests many times

See docs/TESTING.md.
"""

import os
import re
import shutil
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
RED, GREEN, YELLOW, PLAIN = ("\033[31m", "\033[32m", "\033[33m", "\033[0m") if sys.stdout.isatty() else ("",) * 4


def run(*command, **env):
    result = subprocess.run(command, cwd=ROOT, env={**os.environ, **env}, stdin=subprocess.DEVNULL,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return result.returncode == 0, result.stdout.decode("utf-8", "replace")


def linter():
    for package in ("Cargo.toml", "tools/raster/Cargo.toml"):
        ok, text = run("cargo", "fmt", "--manifest-path", package, "--", "--check")
        if not ok:
            return False, f"run: cargo fmt --manifest-path {package}\n" + text[:1500]
    ok, text = run("cargo", "clippy", "--all-targets", "--", "-D", "warnings")
    if ok:
        # As in the AppImage.
        ok, text = run("cargo", "clippy", "--no-default-features", "--", "-D", "warnings")
    return ok, "no warnings" if ok else text[-3000:]


def tests():
    report = ROOT / "target/scenarios/report.txt"
    report.unlink(missing_ok=True)
    ok, text = run("cargo", "test")
    counts = re.findall(r"^test result: .*?(\d+) passed; (\d+) failed", text, re.M)
    lines = [line.split() for line in report.read_text().splitlines()] if report.exists() else []
    if not lines:
        return False, "the scenarios did not run\n" + text[-3000:]
    parts = {}
    for word, name, _ in lines:
        part, _, what = name.partition("::")
        parts.setdefault(part, []).append((word == "ok", what.replace("_", " ")))
    table = [f"{counts[-1][0] if counts else 0} unit tests and {len(lines)} scenarios"]
    for part, results in parts.items():
        good = sum(passed for passed, _ in results)
        table.append(f"  {part:<12} {good} of {len(results)}")
        table += [f"    {RED}failed: {what}{PLAIN}" for passed, what in results if not passed]
    if ok:
        return ok, "\n".join(table)
    # Every failure says why, however much another one has to say.
    reasons = []
    for word, name, _ in lines:
        own = report.with_name(name.replace("::", "-") + ".txt")
        if word != "ok" and own.exists():
            words = own.read_text(errors="replace")
            start = max(words.find("panicked at"), 0)
            reasons.append(f"{name}, all of it is in {own}\n{words[start:start + 1500]}")
    return ok, "\n\n".join(["\n".join(table), *reasons, text[-3000:]])


def again():
    """Finds what only goes wrong once in a while."""
    for round in range(1, 21):
        ok, text = tests()
        if not ok:
            return False, f"round {round}: {text}"
    return True, "20 more rounds without a failure"


def clicks():
    def some(seed):
        return run("cargo", "test", "every_scenario", SCENARIOS="clicking_on_everything", CLICKS="12000",
                   CLICK_SEED=str(seed))
    for round in range(10):
        ok, text = some(1000 + round * 10)
        if not ok:
            return False, text[-3000:]
    return True, "480,000 random clicks and keys"


def other_systems():
    ok, text = run("tools/other_systems.py")
    if "NOT TESTED" in text:
        return None, text.strip()
    return ok, "the types fit on Windows and macOS" if ok else text.strip()


def release():
    ok, text = run("cargo", "build", "--release", "--locked")
    return ok, "built" if ok else text[-3000:]


def live():
    ok, text = run("tools/live/run.py")
    if "NOT TESTED" in text:
        return None, text.strip()
    return ok, text.strip()


def known_holes():
    if not shutil.which("cargo-audit"):
        return None, "NOT TESTED: cargo install cargo-audit"
    ok, text = run("cargo", "audit", "--color", "never")
    found = re.findall(r"^Crate: +(\S+)\nVersion: +(\S+)\nTitle: +(.*)$", text, re.M)
    if not ok and not found:
        return None, "NOT TESTED: " + text.strip()[-500:]
    bad = [f"{name} {version}: {title}" for name, version, title in found]
    return ok, "none in the dependencies" if ok else "\n".join(bad)


def main():
    quick = "--quick" in sys.argv
    started = time.monotonic()
    results = []

    def show(name, result):
        ok, text = result
        word = {True: f"{GREEN}ok     {PLAIN}", False: f"{RED}FAILED {PLAIN}", None: f"{YELLOW}SKIPPED{PLAIN}"}[ok]
        print(f"{word} {name}: " + text.replace("\n", "\n        "), flush=True)
        results.append(ok)

    with ThreadPoolExecutor() as pool:
        # The release has a folder of its own, so it can be built meanwhile.
        building = None if quick else pool.submit(release)
        holes = pool.submit(known_holes)
        others = pool.submit(other_systems)
        show("Linter", linter())
        show("Pages, tools and proxy", tests())
        if "--long" in sys.argv:
            show("Random clicks", clicks())
            show("Again and again", again())
        show("Known security holes", holes.result())
        show("Other systems", others.result())
        if building:
            built = building.result()
            show("Release", built)
            # Last, as the load check measures speed.
            show("Finished program", live() if built[0] else (None, "NOT TESTED: there is no release"))
    failed, skipped = results.count(False), results.count(None)
    minutes = (time.monotonic() - started) / 60
    if quick:
        print(f"{YELLOW}The finished program was not tested, leave out --quick for that.{PLAIN}")
    print(f"{failed} failed, {skipped} skipped, {minutes:.1f} minutes")
    sys.exit(1 if failed or skipped else 0)


if __name__ == "__main__":
    main()
