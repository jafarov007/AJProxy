"""The internet inside the box: one HTTPS server that every name leads to.

It writes down each request in `requests.log`, one JSON object per line.
"""

import base64
import hashlib
import http.server
import json
import ssl
import subprocess
import sys
import threading

folder = sys.argv[1]
log = open(f"{folder}/requests.log", "a", buffering=1)
lock = threading.Lock()

# Only a browser that runs scripts and trusts the certificate gets to the end.
PAGE = b"""<!doctype html><html><head><title>It works</title></head><body><h1>Welcome inside</h1><script>
fetch('/from-script').then(r => r.json()).then(answer => {
  const socket = new WebSocket('wss://' + location.host + '/socket');
  socket.onopen = () => socket.send('hello from the page');
  socket.onmessage = event => fetch('/socket-said?' + encodeURIComponent(event.data + ' ' + answer.word));
});
</script></body></html>"""


class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def answer(self, status, kind, body):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        with lock:
            log.write(json.dumps({
                "method": self.command, "path": self.path, "host": self.headers.get("Host"),
                "agent": self.headers.get("User-Agent", ""), "body": body.decode("latin-1"),
            }) + "\n")
        if self.headers.get("Upgrade", "").lower() == "websocket":
            return self.socket()
        if self.path == "/":
            return self.answer(200, "text/html", PAGE)
        if self.path == "/favicon.ico":
            return self.answer(404, "text/plain", b"")
        if self.path.startswith("/size/"):
            return self.answer(200, "application/octet-stream", b"x" * int(self.path[6:]))
        self.answer(200, "application/json", json.dumps({"word": "works", "path": self.path}).encode())

    do_POST = do_PUT = do_GET

    def socket(self):
        key = self.headers["Sec-WebSocket-Key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", base64.b64encode(hashlib.sha1(key.encode()).digest()).decode())
        self.end_headers()
        self.close_connection = True
        while True:
            head = self.rfile.read(2)
            if len(head) < 2 or head[0] & 15 == 8:
                return
            size, mask = head[1] & 127, self.rfile.read(4)
            text = bytes(b ^ mask[i % 4] for i, b in enumerate(self.rfile.read(size)))
            reply = b"echo: " + text
            self.wfile.write(bytes([0x81, len(reply)]) + reply)

    def log_message(self, *_):
        pass


class Server(http.server.ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 512

    def handle_error(self, *_):
        pass


subprocess.run(
    ["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "30",
     "-subj", "/CN=site", "-addext", "subjectAltName=DNS:both.test,DNS:only.test",
     "-addext", "basicConstraints=critical,CA:FALSE", "-keyout", f"{folder}/site.key", "-out", f"{folder}/site.crt"],
    check=True, capture_output=True)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain(f"{folder}/site.crt", f"{folder}/site.key")


class Secure(Server):
    # The handshake belongs to the thread of the connection.
    def finish_request(self, request, address):
        self.RequestHandlerClass(context.wrap_socket(request, server_side=True), address, self)


threading.Thread(target=Server(("127.0.0.1", 80), Handler).serve_forever, daemon=True).start()
server = Secure(("127.0.0.1", 443), Handler)
open(f"{folder}/site.ready", "w").close()
server.serve_forever()
