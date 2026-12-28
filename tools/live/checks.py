"""The checks that run inside the box. Each one has a computer of its own."""

import json
import os
import random
import re
import shutil
import signal
import socket
import subprocess
import sys
import time
import traceback
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from screen import CONFIG, HOME, OUT, PROXY, App, Failed, clipboard, curl, requests, run, wait

SITE = "https://jafarov007.github.io"
CHECKS = {}


def check(*without):
    """Marks a check. Programs in `without` are not installed on its computer."""
    def add(function):
        CHECKS[function.__name__] = (function, without)
        return function
    return add


def expect(condition, problem):
    if not condition:
        raise Failed(problem)


def browse(app, word):
    """Opens the browser, sees its first page, and goes to a site whose page has to do everything."""
    app.click("Open browser")
    wait("the page of AJProxy", lambda: app.sees("Everything goes through AJProxy now"), 45)
    wait("the page to try the certificate", lambda: app.sees("HTTPS can be read"), 15)
    app.picture("first-page")
    # The built-in browser has no line for addresses.
    if word == "AppleWebKit":
        subprocess.Popen(["/tmp/in/ajproxy", "--internal-browser", "127.0.0.1", "8080", f"{SITE}/"],
                         stdout=app.log, stderr=app.log, start_new_session=True)
    elif word == "Firefox/":
        # Without a window manager it does not get the keys. So it is started
        # again, in the way that AJProxy has started it.
        for folder in Path("/proc").glob("[0-9]*"):
            try:
                command = (folder / "cmdline").read_bytes().decode().split("\0")[:-1]
            except OSError:
                continue
            if "--profile" in command and command[-1] == "http://ajproxy/":
                break
        else:
            raise Failed("Firefox was started in another way")
        os.kill(int(folder.name), signal.SIGTERM)
        wait("Firefox to end", lambda: not folder.exists() or "Z" in (folder / "stat").read_text().split()[2])
        subprocess.Popen([*command[:-1], f"{SITE}/"], stdout=app.log, stderr=app.log, start_new_session=True)
    else:
        run("xdotool", "key", "ctrl+l")
        run("xdotool", "type", "--delay", "20", f"{SITE}/\n")
    said = "/socket-said?" + "echo%3A%20hello%20from%20the%20page%20works"
    seen = wait("the browser to run the page", lambda: [r for r in requests() if r["path"] == said], 45)
    expect(word in seen[0]["agent"], f"this was another browser: {seen[0]['agent']}")
    expect("HeadlessChrome" not in seen[0]["agent"], "this was not a real window")
    app.picture("browser")


@check()
def chrome(app):
    """Chrome opens, trusts the certificate, runs scripts and WebSockets"""
    browse(app, "Chrome/")
    expect(app.is_running(), "the program ended")


@check("google-chrome", "google-chrome-stable")
def firefox(app):
    """Firefox opens if there is no Chrome, and trusts the certificate"""
    browse(app, "Firefox/")


@check("google-chrome", "google-chrome-stable", "firefox")
def built_in_browser(app):
    """The built-in browser opens if there is no other"""
    browse(app, "AppleWebKit")
    names = run("xdotool", "search", "--name", "AJProxy browser").split()
    expect(names, "its window is missing")


@check()
def protocols(app):
    """Real clients get through over HTTP/1.1, HTTP/2 and TLS"""
    for options in ([], ["--http1.1"], ["--http2"], ["--tlsv1.2", "--tls-max", "1.2"]):
        status, body = curl(f"{SITE}/plain", *options)
        expect(status == 200 and "works" in body, f"{options}: {status} {body}")
    status, body = curl(f"{SITE}/form", "-d", "a=1&b=ü")
    expect(status == 200 and requests()[-1]["body"].encode("latin-1").decode() == "a=1&b=ü", f"{status} {body}")
    expect(curl("http://jafarov007.github.io/plain")[0] == 200, "plain HTTP")
    expect(curl(f"{SITE}/plain", trusted=False)[0] == 0, "a client without the certificate has to refuse")
    app.go("History")
    wait("the requests in the list", lambda: app.sees("/form"))


def sockets_in_http2(app, start):
    """Opens both sites of site2.mjs, where pages use WebSockets and other requests at the same time."""
    told = "/told?small%20" + 20 * "w"
    for host in ("both.test", "only.test"):
        browser = subprocess.Popen(start(host), stdout=app.log, stderr=app.log, start_new_session=True)
        own = wait(f"the page of {host}", lambda: [r for r in requests() if r["host"] == host and "told" in r["path"]], 25)
        expect(own[0]["path"] == told, f"the page of {host} says {own[0]['path']}")
        app.picture(host)
        # All of it, or its window stays in front.
        os.killpg(browser.pid, signal.SIGKILL)
        browser.wait(20)
        ways = [(r["version"], r["method"]) for r in requests() if r["host"] == host and r.get("protocol") == "websocket"]
        expect(ways == [("2", "CONNECT")], f"{host} got WebSockets as {ways}")
    app.go("WebSockets")
    wait("both in the list", lambda: app.sees("both.test") and app.sees("only.test"))


@check()
def http2_sockets_in_chrome(app):
    """Chrome opens WebSockets inside of HTTP/2 connections"""
    sockets_in_http2(app, lambda host: [
        "google-chrome", f"--user-data-dir={HOME}/{host}", "--no-first-run", "--ignore-certificate-errors",
        "--password-store=basic", f"--proxy-server={PROXY}", f"https://{host}/"])


@check()
def http2_sockets_in_firefox(app):
    """So does Firefox"""
    def start(host):
        profile = HOME / host
        profile.mkdir()
        run("certutil", "-N", "-d", f"sql:{profile}", "--empty-password")
        run("certutil", "-A", "-n", "AJProxy", "-t", "C,,", "-i", str(CONFIG / "ca_cert_v2.pem"), "-d", f"sql:{profile}")
        settings = {"network.proxy.type": 1, "network.proxy.ssl": "127.0.0.1", "network.proxy.ssl_port": 8080,
                    "browser.aboutwelcome.enabled": False, "datareporting.policy.dataSubmissionEnabled": False}
        lines = [f"user_pref({json.dumps(name)}, {json.dumps(value)});\n" for name, value in settings.items()]
        (profile / "user.js").write_text("".join(lines))
        return ["firefox", "-no-remote", "-profile", str(profile), f"https://{host}/"]
    sockets_in_http2(app, start)


@check()
def certificate(app):
    """The computer trusts the certificate after the password, and forgets it again"""
    expect(curl(f"{SITE}/", trusted=False)[0] == 0, "it was trusted before")
    app.key("ctrl+1")
    app.click("Settings", last=True)
    _, line = wait("the store", lambda: app.places("system store"))[0]
    app.click_at(1376, line)
    wait("the system to trust it", lambda: curl(f"{SITE}/", trusted=False)[0] == 200)
    wait("the page to say so", lambda: app.sees("Remove trust"))
    app.click("Remove trust")
    wait("the system to forget it", lambda: curl(f"{SITE}/", trusted=False)[0] == 0)


@check()
def keyboard_and_clipboard(app):
    """Typing, copying and pasting work with the real window system"""
    app.click("Copy address")
    expect(clipboard() == "127.0.0.1:8080", f"the clipboard has {clipboard()!r}")
    app.go("Decoder")
    app.click_at(300, 400)
    app.type("aGVsbG8gZnJvbSB0aGUga2V5Ym9hcmQ=")
    wait("the decoded text", lambda: app.sees("hello from the keyboard"))
    app.key("ctrl+a", "ctrl+x")
    wait("the text to go", lambda: not app.sees("hello from the keyboard"))
    app.key("ctrl+v")
    wait("the text to come back", lambda: app.sees("hello from the keyboard"))


def save_and_open(app, button):
    curl(f"{SITE}/kept")
    app.go("History")
    wait("the request", lambda: app.sees("/kept"))
    app.click("Export")
    app.click("JSON with full messages")
    file = HOME / "traffic.json"
    answer_dialog(app, file)
    wait("the file", lambda: file.exists() and file.stat().st_size > 100)
    expect(any("/kept" in str(entry) for entry in json.loads(file.read_text())), "the request is not in the file")
    app.click("Clear")
    app.click("Clear history")
    wait("the empty list", lambda: not app.sees("/kept"))
    app.go("Dashboard")
    app.click("Open earlier traffic")
    app.click("Home")
    app.click("traffic.json")
    app.picture("dialog-open")
    app.click(button)
    wait("the dialog to close", lambda: not app.sees("Cancel"))
    run("xdotool", "windowfocus", app.window)
    app.go("History")
    wait("the request from the file", lambda: app.sees("/kept"))


@check()
def file_dialogs(app):
    """The file dialogs of the desktop save and open traffic"""
    save_and_open(app, "Select")


@check("xdg-desktop-portal")
def simple_file_dialogs(app):
    """So do the simple ones, on a desktop without its own"""
    save_and_open(app, "OK")


def answer_dialog(app, file):
    """Writes the name of a file into the dialog of the system."""
    wait("the dialog", lambda: app.sees("Cancel"))
    app.picture("dialog")
    # In an open dialog, the slash opens the field for the name.
    app.key("ctrl+a")
    app.type(str(file))
    time.sleep(0.6)
    app.picture("dialog-filled")
    app.key("Return")
    wait("the dialog to close", lambda: not app.sees("Cancel"))
    run("xdotool", "windowfocus", app.window)


@check()
def restart(app):
    """Traffic and tabs are there after closing, and after a crash"""
    curl(f"{SITE}/before-closing")
    app.go("Repeater")
    app.go("History")
    wait("the request", lambda: app.sees("/before-closing"))
    app.close()
    app = App()
    app.go("History")
    wait("the request after closing", lambda: app.sees("/before-closing"))
    curl(f"{SITE}/before-crash")
    wait("the request", lambda: app.sees("/before-crash"))
    time.sleep(2.5)
    app.kill()
    app = App()
    app.go("History")
    wait("the request after the crash", lambda: app.sees("/before-crash") and app.sees("/before-closing"))
    expect(curl(f"{SITE}/")[0] == 200, "the proxy does not work after a crash")
    return app


@check()
def second_window(app):
    """A second window does not harm the first one"""
    curl(f"{SITE}/first")
    second = App()
    wait("the explanation", lambda: second.sees("Not listening"))
    second.close()
    expect(app.is_running() and curl(f"{SITE}/still")[0] == 200, "the first one stopped")
    app.close()
    text = b"".join(file.read_bytes() for file in CONFIG.glob("*.json"))
    expect(text, "the settings are gone")


@check()
def load(app):
    """Thousands of requests at once, without errors and with little memory"""
    def client(number):
        urls = "".join(f'url = "{SITE}/client/{number}/{i}"\noutput = /dev/null\n' for i in range(250))
        config = Path(f"/tmp/client-{number}")
        config.write_text(urls)
        done = subprocess.run(["curl", "-s", "-x", "http://127.0.0.1:8080", "--cacert", CONFIG / "ca_cert_v2.pem",
                               "-w", "%{http_code}\n", "-K", config], capture_output=True, text=True, timeout=100)
        return done.stdout.split()
    app.go("History")
    started = time.monotonic()
    with ThreadPoolExecutor(16) as pool:
        answers = sum(pool.map(client, range(16)), [])
    seconds = time.monotonic() - started
    good = answers.count("200")
    expect(good == 4000, f"only {good} of 4000 requests worked")
    received = len({r["path"] for r in requests() if r["path"].startswith("/client/")})
    expect(received == 4000, f"the site received {received}")
    for _ in range(3):
        expect(curl(f"{SITE}/size/50000000", "-o", "/dev/null")[0] == 200, "a large answer failed")
    memory = app.memory()
    expect(memory < 1200, f"it uses {memory:.0f} MB")
    time.sleep(1)
    busy = app.busy(4)
    expect(busy < 25, f"it uses {busy:.0f} % of a core without traffic")
    return f"{4000 / seconds:.0f} requests per second, {memory:.0f} MB, {busy:.0f} % of a core at rest"


@check()
def speed(app):
    """The proxy takes little time for a request"""
    site = subprocess.Popen(["/tmp/in/speed", "serve", "9000"])
    def ask(way, clients):
        answer = run("/tmp/in/speed", "ask", "9000", way, str(clients), "3")
        return [int(number) for number in answer.split()]
    try:
        time.sleep(0.5)
        _, direct, _ = ask("direct", 1)
        _, median, slowest = ask("8080", 1)
        rate, _, _ = ask("8080", 16)
    finally:
        site.kill()
    # Far more than fits was recorded, and still everything has a limit.
    file = CONFIG / "http_history.dat"
    wait("the file to shrink", lambda: file.stat().st_size < 100 << 20)
    memory = app.memory()
    note = f"{median - direct} µs more for a request, {slowest / 1000:.1f} ms at worst, {rate} per second at once, {memory:.0f} MB"
    # Generous, as this computer may be busy with other things.
    expect(median - direct < 2000 and slowest < 40_000 and rate > 1500 and memory < 900, note)
    return note


@check()
def nonsense(app):
    """Nonsense at the port and hundreds of silent connections do no harm"""
    chance = random.Random(7)
    def connect():
        connection = socket.create_connection(("127.0.0.1", 8080), 5)
        connection.settimeout(0.05)
        return connection
    silent = [connect() for _ in range(400)]
    starts = [b"", b"GET ", b"CONNECT a:443 HTTP/1.1\r\n\r\n", b"\x16\x03\x01\x02\x00", b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n",
              b"GET http://jafarov007.github.io/ HTTP/1.1\r\nContent-Length: -5\r\n\r\n",
              b"POST http://jafarov007.github.io/ HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\nFFFFFFFFFFFFFFFFF\r\n",
              b"GET / HTTP/1.1\r\nHost: " + b"a" * 100_000 + b"\r\n\r\n"]
    for number in range(400):
        connection = connect()
        try:
            connection.sendall(starts[number % len(starts)] + chance.randbytes(chance.randrange(3000)))
            if number % 3 == 0:
                connection.recv(100)
        except OSError:
            pass
        connection.close()
    expect(app.is_running(), "the program ended")
    expect(curl(f"{SITE}/after")[0] == 200, "requests no longer work")
    for connection in silent:
        connection.close()
    app.go("History")
    wait("the page", lambda: app.sees("/after"))
    expect(app.memory() < 800, f"it uses {app.memory():.0f} MB")


def install_firefox(launcher):
    """Snaps need their service, which is not here. This starts the same
    program with the same libraries that the Snap uses."""
    snap = Path("/snap/firefox/current")
    if not snap.exists():
        real = shutil.which("firefox", path="/usr/bin:/usr/local/bin")
        if real:
            launcher.symlink_to(real)
        return
    base = re.search(r"^base: (\S+)", (snap / "meta/snap.yaml").read_text(), re.M)[1]
    platform = Path(f"/snap/gnome-{base}/current")
    libraries = [snap / "usr/lib", snap / "usr/lib/x86_64-linux-gnu", platform / "usr/lib/x86_64-linux-gnu",
                 platform / "usr/lib", *Path("/snap").glob("mesa-*/current/mesa-*/usr/lib/x86_64-linux-gnu")]
    launcher.write_text(f"""#!/bin/sh
# In place of /snap/bin/firefox
exec /usr/bin/bwrap --ro-bind /snap/{base}/current / --dev-bind /dev /dev --proc /proc --bind /tmp /tmp \\
    --ro-bind /snap /snap --ro-bind /etc/hosts /etc/hosts --ro-bind /etc/fonts /etc/fonts \\
    --ro-bind /usr/share/fonts /usr/share/fonts \\
    --setenv LD_LIBRARY_PATH {":".join(map(str, libraries))} --setenv LIBGL_ALWAYS_SOFTWARE 1 \\
    {snap}/usr/lib/firefox/firefox "$@"
""")
    launcher.chmod(0o755)


def main():
    name = sys.argv[1]
    function, without = CHECKS[name]
    programs = Path("/tmp/bin")
    programs.mkdir()
    for folder in ("/usr/sbin", "/usr/bin"):
        for file in os.scandir(folder):
            if file.name not in (*without, "firefox", "pkexec") and not (programs / file.name).exists():
                (programs / file.name).symlink_to(file.path)
    if "firefox" not in without:
        install_firefox(programs / "firefox")
    # Somebody who enters the right password.
    (programs / "pkexec").write_text('#!/bin/sh\nexec "$@"\n')
    (programs / "pkexec").chmod(0o755)
    os.environ["PATH"] = str(programs)
    if "xdg-desktop-portal" in without:
        os.environ["DBUS_SESSION_BUS_ADDRESS"] = "unix:path=/nowhere"
    HOME.mkdir(exist_ok=True)

    started = time.monotonic()
    app, note, problem = None, "", None
    try:
        app = App()
        expect(app.start_time < 8, f"the window took {app.start_time:.1f} s")
        result = function(app)
        app, note = (result, "") if isinstance(result, App) else (app, result or "")
        log = (OUT / "app.log").read_text(errors="replace")
        expect("panicked" not in log, f"an error inside the program:\n{log[-2000:]}")
    except Exception as error:
        problem = str(error) if isinstance(error, Failed) else traceback.format_exc()
        run("import", "-window", "root", str(OUT / "failed.png"))
        problem += "\n" + (OUT / "app.log").read_text(errors="replace")[-1500:]
    result = {"ok": problem is None, "seconds": round(time.monotonic() - started, 1), "note": note, "problem": problem}
    (OUT / "result.json").write_text(json.dumps(result))


if __name__ == "__main__":
    main()
