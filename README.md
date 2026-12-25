# AJProxy

<p align="center">
  <img src="banner.png" alt="AJProxy Banner" width="100%">
</p>

AJProxy is an HTTP and HTTPS intercepting proxy for web security testing, written in Rust. It captures the traffic of a browser, an app or another device, and lets you search, change, repeat and automate it in one desktop application. It speaks HTTP/1.1, HTTP/2 and WebSocket, and can send requests over HTTP/3.

<p align="center">
  <img src="image.png" alt="AJProxy HTTP history with a request and its response" width="100%">
</p>

## Contents

- [Quick start](#quick-start)
- [Features](#features)
- [Extensions](#extensions)
- [Capture another device](#capture-another-device)
- [Your data](#your-data)
- [Limits](#limits)
- [Platforms](#platforms)
- [Legal](#legal)
- [License](#license)

## Quick start

You need [Rust](https://rustup.rs). On Debian, Ubuntu and Kali Linux, also install:

```bash
sudo apt install -y build-essential pkg-config libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev
```

Then build and start AJProxy:

```bash
git clone https://github.com/jafarov007/AJProxy.git
cd AJProxy
cargo run --release
```

Press **Open browser**. The browser gets its own profile that uses the proxy and trusts its certificate, so HTTPS works at once and your normal profile stays unchanged.

To use another program, set its proxy to `127.0.0.1:8080` and trust the certificate under **Settings**.

## Features

### HTTP history

- Search in URLs, headers and bodies, and filter by method, status, host and path
- Hides scripts, images, fonts and well-known background hosts, if you want
- Decompresses gzip, deflate, Brotli and Zstandard
- Shows failed requests together with the reason
- Exports as JSON or CSV

### Intercept

- Holds requests and responses until you forward, change or drop them
- Rules replace text in all requests, or add headers for the hosts you choose

### Repeater

- Changes and sends requests again, in as many tabs as you like
- In HTTP/1.1, sends exactly what you typed, including unusual, duplicate or wrong headers
- HTTP/1.1, HTTP/2 or HTTP/3, as the request line says
- Copies a request as a `curl` command

### Intruder

- Marks parameters in URLs, forms and JSON automatically, or where you want
- Sniper, Battering ram, Pitchfork and Cluster bomb
- Parallel requests with an adjustable delay
- Filters results by status, such as `200,3xx`, or by text, and shows the complete response

### WebSocket

- Records the messages of `ws://` and `wss://` connections as text, JSON or hex
- Holds and changes messages in both directions
- Opens own connections and sends messages of any type

### More tools

- **Target map**: all hosts and paths seen so far
- **Decoder**: Base64, URL, HTML, hex and JWT, and hashes
- **Comparer**: differences by word, line or byte

### Proxy

- Several listeners at once, each with its own HTTP version
- Passes chosen hosts through without decrypting them
- Creates its own certificate authority, or imports yours

### Keyboard

| Keys | Action |
| --- | --- |
| Ctrl+1 to Ctrl+9 | Switch between tools |
| Ctrl+B | Show or hide the sidebar labels |
| Ctrl+F | Search the history |
| Ctrl+R, Ctrl+I | Send the selected request to Repeater or Intruder |
| Ctrl+Enter | Send in Repeater |

## Extensions

Extensions are small scripts in [Rhai](https://rhai.rs/book). They change traffic, or watch it and report findings. **New extension** on the Extensions page starts with an example that lists all functions.

```rust
// name: Mark my requests
// description: Adds a header to every request to example.com.

fn on_request(request) {
    if request.host == "example.com" {
        request.set_header("X-Test", "1");
    }
}

fn on_captured(request, response) {
    if response.status >= 500 {
        report("info", "Server error", request.method + " " + request.path);
    }
}
```

Scripts cannot reach files, programs or the network. Three are included and turned off at first: missing security headers, secrets in responses, and a way to avoid cached answers.

## Capture another device

1. In **Settings**, set the address of the listener to `0.0.0.0`.
2. On the device, set the proxy to the IP address of your computer and port `8080`.
3. On the device, open `http://<your IP>:8080` and install the certificate.

Everyone in the same network can use the proxy then. Change the address back to `127.0.0.1` when you are done.

Many mobile apps do not trust certificates that the user installed. Their traffic cannot be decrypted this way.

## Your data

Everything is in `~/.config/ajproxy` (in your user folder on Windows, too) and stays on your computer: settings, open tabs, extensions, captured traffic and the certificate authority.

- Captured traffic contains passwords and tokens. On Linux and macOS only your user account can read the files. You can turn off saving in **Settings**, which also deletes the files.
- Anyone who has `ca_key_v2.pem` can impersonate websites to devices that trust your certificate. Never share it, and remove the certificate from devices that you no longer test.

## Limits

- Certificates of servers are not verified, as test systems often have none that are valid. Do not use AJProxy for everyday browsing.
- Requests are received completely before they are sent on, so gRPC calls that stream in both directions at once do not work.
- Browsers do not use HTTP/3 with a proxy. It is available in Repeater and Intruder.
- The history keeps up to 512 MB or 50,000 requests. The oldest go first. Of a single response, 5 MB are kept, and all of it reaches the client.

## Platforms

| Platform | State |
| --- | --- |
| Linux | Developed and tested here, mainly on Debian, Ubuntu and Kali |
| Windows | Experimental. Trusting the certificate is automated, but little tested |
| macOS | Experimental. Trusting the certificate is automated, but little tested. Needs Chrome or Firefox for "Open browser" |

## Legal

> [!IMPORTANT]
> Only test systems that you own or have written permission to test. The authors are not responsible for misuse or damage.

## License

AJProxy is free software under the [GNU General Public License v3.0](LICENSE).
