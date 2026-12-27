"""A computer with a screen, a mouse and a keyboard that only exist here."""

import csv
import ctypes
import io
import json
import os
import re
import signal
import subprocess
import time
from pathlib import Path

from PIL import Image, ImageOps

HOME = Path("/tmp/home")
OUT = Path("/tmp/out")
CONFIG = HOME / ".config/ajproxy"
PROXY = "http://127.0.0.1:8080"
# Small letters are read better when they are larger.
ZOOM = 2.5


class Failed(Exception):
    pass


def wait(what, condition, seconds=20):
    """Returns the first true answer of `condition`."""
    end = time.monotonic() + seconds
    while True:
        answer = condition()
        if answer:
            return answer
        if time.monotonic() > end:
            raise Failed(f"still waiting after {seconds} s for {what}")
        time.sleep(0.05)


def run(*command, seconds=20, **options):
    result = subprocess.run(command, capture_output=True, timeout=seconds, **options)
    return result.stdout.decode("utf-8", "replace")


def requests():
    """What the site received."""
    file = Path("/tmp/site/requests.log")
    return [json.loads(line) for line in file.read_text().splitlines()] if file.exists() else []


def curl(url, *options, trusted=True, seconds=20):
    """Sends a request through the proxy and returns the status and the body."""
    trust = ["--cacert", str(CONFIG / "ca_cert_v2.pem")] if trusted else []
    text = run("curl", "-sS", "-x", PROXY, *trust, "-w", "\n%{http_code}", *options, url, seconds=seconds)
    body, _, status = text.rpartition("\n")
    return int(status or 0), body


class App:
    """The real program, started the way people start it."""

    def __init__(self):
        self.log = open(OUT / "app.log", "ab")
        started = time.monotonic()
        self.process = subprocess.Popen(["/tmp/in/ajproxy"], stdout=self.log, stderr=self.log, start_new_session=True)
        self.window = wait("the window", self.find)
        self.start_time = time.monotonic() - started
        run("xdotool", "windowfocus", "--sync", self.window)
        wait("the first picture", lambda: self.sees("Dashboard"))

    def find(self):
        if self.process.poll() is not None:
            raise Failed(f"the program ended with {self.process.returncode}")
        found = run("xdotool", "search", "--onlyvisible", "--pid", str(self.process.pid)).split()
        return found[-1] if found else None

    def is_running(self):
        return self.process.poll() is None

    # Seeing

    def picture(self, name="screen"):
        path = OUT / f"{name}.png"
        run("import", "-window", "root", str(path))
        return path

    def texts(self, inverted):
        """The words on the screen with their places."""
        picture = Image.open(self.picture()).convert("L")
        picture = picture.resize((int(picture.width * ZOOM), int(picture.height * ZOOM)), Image.BICUBIC)
        data = io.BytesIO()
        (ImageOps.invert(picture) if inverted else picture).save(data, "PPM")
        table = run("tesseract", "-", "-", "--psm", "11", "tsv", input=data.getvalue(),
                    env={**os.environ, "OMP_THREAD_LIMIT": "1"})
        lines = {}
        for row in csv.DictReader(io.StringIO(table), delimiter="\t", quoting=csv.QUOTE_NONE):
            if row.get("text", "").strip():
                place = [int(row[key]) / ZOOM for key in ("left", "top", "width", "height")]
                lines.setdefault((row["block_num"], row["par_num"], row["line_num"]), []).append((row["text"], place))
        return list(lines.values())

    def places(self, text):
        """The middle of each place that shows these words."""
        # Light words on dark buttons are only read in the negative.
        return self.places_in(text, self.texts(False)) or self.places_in(text, self.texts(True))

    @staticmethod
    def places_in(text, lines):
        # Spaces are not always recognized.
        wanted = text.replace(" ", "")
        found = []
        for line in lines:
            for first in range(len(line)):
                for last in range(first, len(line)):
                    if "".join(word for word, _ in line[first:last + 1]).strip(".,:") == wanted:
                        start, end = line[first][1], line[last][1]
                        found.append(((start[0] + end[0] + end[2]) / 2, start[1] + start[3] / 2))
        return found

    def sees(self, text):
        return bool(self.places(text))

    # Doing

    def click_at(self, x, y):
        run("xdotool", "mousemove", str(int(x)), str(int(y)), "sleep", "0.08", "click", "1", "sleep", "0.12")

    def click(self, text, last=False):
        places = wait(f"the text {text!r}", lambda: self.places(text))
        self.click_at(*places[-1 if last else 0])

    def key(self, *keys):
        run("xdotool", "key", "--delay", "60", *keys)
        time.sleep(0.1)

    def type(self, text):
        run("xdotool", "type", "--delay", "12", text)
        time.sleep(0.1)

    def go(self, page):
        """Opens a page with its keys."""
        pages = ["Dashboard", "History", "Intercept", "WebSockets", "Target map", "Repeater", "Intruder", "Decoder",
                 "Comparer"]
        self.key(f"ctrl+{pages.index(page) + 1}")
        self.click_at(700, 895)

    # Ending

    def close(self):
        """Like the cross in the corner of the window."""
        ask_to_close(int(self.window))
        wait("the program to end", lambda: not self.is_running(), 10)
        if self.process.returncode != 0:
            raise Failed(f"the program ended with {self.process.returncode}")

    def kill(self):
        self.process.send_signal(signal.SIGKILL)
        self.process.wait()

    # Measuring

    def memory(self):
        """In MB."""
        status = Path(f"/proc/{self.process.pid}/status").read_text()
        return int(re.search(r"VmRSS:\s+(\d+)", status)[1]) / 1024

    def busy(self, seconds):
        """How much of one processor core it uses, in percent."""
        def ticks():
            fields = Path(f"/proc/{self.process.pid}/stat").read_text().rpartition(")")[2].split()
            return int(fields[11]) + int(fields[12])
        before = ticks()
        time.sleep(seconds)
        return (ticks() - before) / os.sysconf("SC_CLK_TCK") / seconds * 100


def ask_to_close(window):
    """Sends what a window manager sends, as there is none here."""
    class Message(ctypes.Structure):
        _fields_ = [("type", ctypes.c_int), ("serial", ctypes.c_ulong), ("send_event", ctypes.c_int),
                    ("display", ctypes.c_void_p), ("window", ctypes.c_ulong), ("message_type", ctypes.c_ulong),
                    ("format", ctypes.c_int), ("data", ctypes.c_long * 5), ("rest", ctypes.c_char * 192)]
    x = ctypes.CDLL("libX11.so.6")
    x.XOpenDisplay.restype = ctypes.c_void_p
    x.XInternAtom.restype = ctypes.c_ulong
    x.XInternAtom.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_int]
    x.XSendEvent.argtypes = [ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int, ctypes.c_long, ctypes.c_void_p]
    x.XCloseDisplay.argtypes = [ctypes.c_void_p]
    display = x.XOpenDisplay(None)
    message = Message(type=33, send_event=1, window=window, format=32,
                      message_type=x.XInternAtom(display, b"WM_PROTOCOLS", 0))
    message.data[0] = x.XInternAtom(display, b"WM_DELETE_WINDOW", 0)
    x.XSendEvent(display, window, 0, 0, ctypes.byref(message))
    x.XCloseDisplay(display)


def clipboard():
    code = "import tkinter; t = tkinter.Tk(); t.withdraw(); print(t.clipboard_get(), end='')"
    return run("python3", "-I", "-c", code, seconds=5)
