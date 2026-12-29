<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/banner-dark.png">
    <img src="docs/banner-light.png" alt="AJProxy" width="508">
  </picture>
</h1>

AJProxy is an HTTP and HTTPS intercepting proxy for web security testing, written in Rust. It captures the traffic of a browser, an app or another device, and lets you search, change, repeat and automate it in one desktop application. It speaks HTTP/1.1, HTTP/2 and WebSocket, and can send requests over HTTP/3. On Linux, it can also read the HTTP/3 of other programs.

<p align="center">
  <img src="docs/history-both.png" alt="HTTP history with a request, its response and the time each request took, half in the light and half in the dark look" width="100%">
</p>

## Download

Ready to use, nothing to build:

| System | File | How to start it |
| --- | --- | --- |
| **Any Linux** (64-bit) | [**AJProxy-x86_64.AppImage**](https://github.com/jafarov007/AJProxy/releases/latest/download/AJProxy-x86_64.AppImage) | `chmod +x AJProxy-x86_64.AppImage`, then double-click it |
| **Kali, Debian, Ubuntu** | [**ajproxy_amd64.deb**](https://github.com/jafarov007/AJProxy/releases/latest/download/ajproxy_amd64.deb) | `sudo apt install ./ajproxy_amd64.deb`, then open AJProxy from the menu |
| Windows, experimental | [ajproxy-windows-x86_64.zip](https://github.com/jafarov007/AJProxy/releases/latest/download/ajproxy-windows-x86_64.zip) | Unpack it and open `ajproxy.exe` |
| macOS (Apple silicon), experimental | [ajproxy-macos-arm64.tar.gz](https://github.com/jafarov007/AJProxy/releases/latest/download/ajproxy-macos-arm64.tar.gz) | Unpack it and run `./ajproxy` in a terminal |

Linux needs to be from 2022 or later, such as Ubuntu 22.04 or Debian 12. [All versions, notes and checksums](https://github.com/jafarov007/AJProxy/releases) · [Problems with starting it](#problems-with-starting-it) · [Build it yourself](#build-it-yourself)

## Contents

- [Quick start](#quick-start)
- [Features](#features)
- [Extensions](#extensions)
- [Capture another device](#capture-another-device)
- [Capture programs that ignore the proxy](#capture-programs-that-ignore-the-proxy)
- [Your data](#your-data)
- [Limits](#limits)
- [Platforms](#platforms)
- [Build it yourself](#build-it-yourself)
- [Legal](#legal)
- [License](#license)

## Quick start

[Download](#download) AJProxy, start it, and press **Open browser**. The browser gets its own profile that uses the proxy and trusts its certificate, so HTTPS works at once and your normal profile stays unchanged. Its first page, `http://ajproxy`, comes from AJProxy itself and shows what to try.

To use another program, set its proxy to `127.0.0.1:8080` and trust the certificate under **Settings**.

## Features

The window has a light and a dark look, and can follow the system. It speaks English and Turkish: the language of your system is used, and **Settings** has the choice. The first picture shows both, the others the one that matches your GitHub theme.

### Dashboard

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/dashboard-dark.png">
    <img src="docs/dashboard-light.png" alt="Dashboard with the requests of the last minutes, the hosts and their errors" width="100%">
  </picture>
</p>

- Requests of the last minutes by kind of answer, and how each host behaves
- Points out server errors, missing answers and serious findings
- A click on a host, a color or a moment shows those requests in the history

### HTTP history

- Search in URLs, headers and bodies, and filter by method, status, host and path
- Hides scripts, images, fonts and well-known background hosts, if you want
- Decompresses gzip, deflate, Brotli and Zstandard
- Shows failed requests together with the reason
- Draws when each request started and how long it took, and limits the list to a part of the time
- Marks requests with colors and notes, which the search and a filter find again
- Exports as JSON, HAR or CSV, and opens JSON and HAR files, also those of browsers

### Intercept

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/intercept-dark.png">
    <img src="docs/intercept-light.png" alt="A held request with two changed values and what they were before" width="100%">
  </picture>
</p>

- Holds requests and responses until you forward, change or drop them
- Marks every value you changed, together with the old one
- Rules replace text in all requests, or add headers for the hosts you choose

### Repeater

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/repeater-dark.png">
    <img src="docs/repeater-light.png" alt="Repeater with all sends of a request and the differences to the first one" width="100%">
  </picture>
</p>

- Changes and sends requests again, in as many tabs as you like
- Keeps every send with what you changed, and marks the differences to an earlier request and response
- In HTTP/1.1, sends exactly what you typed, including unusual, duplicate or wrong headers
- HTTP/1.1, HTTP/2 or HTTP/3, as the request line says
- Sends the requests of several tabs at once to test for race conditions, and says how close together they left. With HTTP/2 their ends share one packet
- Copies a request as a `curl` command

### Intruder

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/intruder-dark.png">
    <img src="docs/intruder-light.png" alt="Intruder with a grid of all user names and passwords, colored by answer" width="100%">
  </picture>
</p>

- Marks parameters in URLs, forms and JSON automatically, or where you want
- Sniper, Battering ram, Pitchfork and Cluster bomb
- Payloads from a typed list, a file with millions of lines, or a range of numbers
- Puts text around payloads, encodes or hashes them before they are sent
- Parallel requests with an adjustable delay
- Draws every combination as a cell, and groups answers that look the same, so that the odd ones stand out
- Takes values such as tokens or ids out of the answers, by pattern, JSON path, header or cookie, and lists them in columns
- Filters results by status, such as `200,3xx`, or by text, and shows the complete response

### Sessions

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/sessions-dark.png">
    <img src="docs/sessions-light.png" alt="A session with the two requests that log in and the values taken from their answers" width="100%">
  </picture>
</p>

- Logs in with requests from the history or Repeater, one after the other, and keeps the cookies
- Mark a token in an answer, and AJProxy finds out from the recorded traffic where it belongs
- Puts the values into the requests of Repeater, Intruder or the browser, only for the hosts you choose
- Notices by status, redirect or text that the session is over, logs in again and repeats the request once
- Gets a new value before every request, for forms with CSRF tokens that work only once
- Stops after a refused login, so that no account gets locked

**Access test** sends the requests of one user as the others, and without a session, to find those who get what is not theirs (IDOR, broken access control).

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/access-dark.png">
    <img src="docs/access-light.png" alt="An order that another user can read, with both answers side by side" width="100%">
  </picture>
</p>

- Says for every request and user whether the answer is the same, different or a refusal, and shows both answers side by side
- Sends the request of the owner twice, so that times and tokens in the answer are no false alarm
- Requests that may change data or end the session wait until you tick them, and are never sent again as their owner
- Nothing goes to hosts that are out of scope or do not belong to the sessions

### Scanner

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/scanner-dark.png">
    <img src="docs/scanner-light.png" alt="Findings sorted by severity, with the line of the response that shows a database error" width="100%">
  </picture>
</p>

- Reads the captured traffic and lists known problems: leaked keys, database errors and stack traces, unsafe cookies, missing headers, secrets in addresses, input that comes back in the page and more
- **Never sends anything.** It also reads traffic that you captured earlier or opened from a file
- Lists a problem once per host and tells how many messages show it, why it matters, what helps, and which line shows it
- Copies one finding or the whole list as Markdown for a report. Such a report contains the keys and values that were found
- Leaves out hosts that are out of scope. Hide what is no problem in your project, or turn a check off for all projects
- Findings are hints. Check each one yourself before you report it
- Findings of [extensions](#extensions) are in the same list

### Active scan

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/scan-dark.png">
    <img src="docs/scan-light.png" alt="Findings of a scan, the changed request next to the line of the answer that shows the problem, and the plan of the scan" width="100%">
  </picture>
</p>

- Tests **one request that you choose**, from History or Repeater, on the **Active scan** page of the Scanner
- Looks for six problems:
  - input that becomes part of the page (XSS)
  - redirects to any other site
  - input that reaches the database query (SQL injection), seen by an error
  - the same without an error, seen by different answers to a true and a false condition
  - input that chooses any file of the server (path traversal). It asks for `/etc/os-release` and `win.ini`, which hold no secrets
  - input that runs as a template (SSTI), seen by a sum that the server calculates
- Shows the plan before anything is sent: which values are changed, what is looked for, how fast, and how many requests that takes at most
- Only goes to hosts that you have allowed by name, waits longer if the server asks for it, and stops at once
- Requests that may change something, such as POST or a GraphQL mutation, wait until you agree
- Sends only harmless signs. It reads no data out of the database, writes no files, runs no commands, and does not try to slow the server down
- Asks a second time before it lists a finding, and shows the request, the line of the answer and how sure it is. Still, check each one yourself

### WebSocket

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/websockets-dark.png">
    <img src="docs/websockets-light.png" alt="Messages of a WebSocket connection between client and server" width="100%">
  </picture>
</p>

- Records the messages of `ws://` and `wss://` connections as text, JSON or hex
- Sees them inside of HTTP/2 connections as well (RFC 8441), which browsers use if the server allows it. Such a connection is shown as a `GET` request with `Upgrade: websocket`, like the others
- Holds and changes messages in both directions
- Opens own connections and sends messages of any type. A connection made from a captured one says the same as the page did: its headers, such as `Origin` and `Cookie`, and its first message with the login. Both can be changed under **Handshake**

### GraphQL

Many sites do everything at one address, such as `/graphql`. AJProxy tells the requests apart by what they ask for: History, Target map and the access test show `query Order` or `mutation RefundOrder` instead of the same path again and again.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/graphql-dark.png">
    <img src="docs/graphql-light.png" alt="Repeater with a GraphQL query and its variables in two fields" width="100%">
  </picture>
</p>

- **Repeater and Intercept** have the query and its variables in two fields. Everything else in the request stays as it was, byte by byte. It works with JSON, several operations at once, addresses, forms and uploads.
- **Get schema** in Repeater opens a tab with the question for everything that the server can do. You send it yourself. The answer opens in **API files**, where every query and mutation is a ready request. A schema file (`.graphql`) works, too.
- **The access test** reads the answers. GraphQL servers often refuse with status 200, and that counts as a refusal. Mutations wait until you tick them.
- **Intruder** marks only the values, not the query itself.
- **Scanner** tells you if a server shows its schema, helps to guess it, or takes mutations that other sites could trigger.

News that a page listens to come over a **WebSocket**. The messages have the name of what was asked for, and every answer leads to its question, also when many are open at once. Both ways to do this are known, `graphql-transport-ws` and the older `graphql-ws`, and so are AppSync and the channels of Action Cable, which sites in Ruby use. Hold and change the query and its variables in two fields, or open them in the WebSocket Repeater, which waits until the server has accepted the login. Subscriptions are in the target map and in **API files**, too.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/graphql-socket-dark.png">
    <img src="docs/graphql-socket-light.png" alt="GraphQL subscriptions over a WebSocket, with an answer and its question" width="100%">
  </picture>
</p>

### gRPC

The messages of gRPC are bytes. AJProxy shows them as text that you can change, in History, Repeater, Intercept, the comparer and the access test.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/grpc-dark.png">
    <img src="docs/grpc-light.png" alt="Repeater with a gRPC message as text, and the answers of two users" width="100%">
  </picture>
</p>

- **Without a schema**, fields have their numbers: `1: 1042`. If a value could mean something else, a menu shows the other ways to read it.
- **With a schema**, they have their names. Open `.proto` files or the output of `protoc --descriptor_set_out` under **API files**, where every method becomes a ready request. **Get schema** in Repeater asks the server itself, which works if it offers reflection.
- What you do not change stays the same, byte by byte, also fields that the schema does not know.
- Calls that fail have status 200 in HTTP. History and Repeater show the real one, such as `PERMISSION_DENIED`, and the access test counts it as a refusal.
- gRPC-Web, Connect and plain Protobuf work, too, with or without compression.

### More tools

**Target map** lists all hosts and paths seen so far, with the answers to each method, the inputs, and what you have not tested yet.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/target-map-dark.png">
    <img src="docs/target-map-light.png" alt="Target map with paths, methods, answers and inputs" width="100%">
  </picture>
</p>

Its **Scope** menu says which hosts may be tested: all but those that you untick, or only those that you tick or write down, such as `*.example.com`. Repeater, Intruder, the WebSocket tool and the access test send nothing to other hosts. Requests that log a session in still reach the server they were recorded for.

**Crawler**, next to it, follows the links of a site that you have allowed, and adds its pages to the map and to History. It also reads `robots.txt`, site maps, redirects, and paths in scripts and JSON. It is careful: it sends nothing but `GET`, fills in no forms, and leaves out links that look like “delete”, “log out” or “add to cart”, also by their text and in Turkish. You see everything that it left out with the reason, and can open it in Repeater yourself. It is slow on purpose, waits when the server asks for that, has limits for pages, depth and time, and stops at once. With a session it visits the pages behind the login. It does not run scripts, so of a site that is drawn by them it finds little.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/crawler-dark.png">
    <img src="docs/crawler-light.png" alt="Links that the crawler left out, each with the reason" width="100%">
  </picture>
</p>

**API files** opens OpenAPI 3 and Swagger 2 descriptions in JSON or YAML and lists every request that the API knows, filled with fitting values. You see which ones never came up in your traffic. Tick some to open them in Repeater, where you send them yourself. If you captured a description, right-click it in History to open it.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/api-files-dark.png">
    <img src="docs/api-files-light.png" alt="Requests of an API with how often each one was seen, and one of them ready to send" width="100%">
  </picture>
</p>

**Decoder** undoes Base64, URL, HTML, hex and JWT step by step, and finds the steps on its own. It explains tokens, checks their signature and calculates hashes.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/decoder-dark.png">
    <img src="docs/decoder-light.png" alt="Decoder with a token, its content and what it means" width="100%">
  </picture>
</p>

**Comparer** shows differences by word, line or byte.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/comparer-dark.png">
    <img src="docs/comparer-light.png" alt="Comparer with two responses side by side" width="100%">
  </picture>
</p>

### Proxy

- Several listeners at once, each with its own HTTP version
- [Transparent listeners](#capture-programs-that-ignore-the-proxy) for programs and devices that do not know a proxy (Linux)
- Passes the hosts under **Never decrypt** in Settings through unread, and offers those whose programs refused the certificate
- Reaches the servers through another HTTP or SOCKS5 proxy, and never around it when that proxy fails
- Names programs that refuse its certificate, and other problems, in the top bar
- Keeps the traffic, tabs and marks of each job in a project of its own
- Creates its own certificate authority, or imports yours
- Shows client certificates (`.p12`, `.pfx` or PEM) to the servers that you choose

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
3. On the device, open `http://<your IP>:8080` and follow the steps for the certificate. The page says when it works.

Everyone in the same network can use the proxy then. Change the address back to `127.0.0.1` when you are done.

Some apps ignore the proxy setting of the device. Their traffic can still be captured, see [A phone in the same network](#a-phone-in-the-same-network).

### When an app does not work

Many mobile apps do not trust certificates that the user installed, or only accept their own. On Android, Chrome trusts yours, but most other apps do not. They then say that there is no connection, and none of their requests show up in History.

AJProxy tells you which ones these are. Click **problems** in the top bar: each entry names the host whose certificate was refused, how often, and the reason that the app gave. **Pass it on undecrypted** adds the host to **Never decrypt** in Settings, and the app works again, but you cannot read what it sends.

## Capture programs that ignore the proxy

Some programs have no setting for a proxy, or ignore it. On Linux, a rule of the system can send their connections to AJProxy.

1. In **Settings**, tick **Transparent** at a listener.
2. Choose whose traffic to take: a program on this computer, or everything that comes in through an interface, such as a phone on your hotspot, a virtual machine or a container.
3. Copy the shown commands into a terminal. AJProxy never changes the rules of your system itself.
4. When you are done, run the last command. It removes the rule, also when AJProxy is no longer open. A restart of the computer does the same.

The rule only takes what you chose, and only TCP ports 80 and 443. It also refuses UDP port 443, which HTTP/3 uses. Browsers and most programs then use HTTP/2 instead, which AJProxy captures. A program that speaks nothing but HTTP/3 cannot connect.

To read HTTP/3 instead, tick **HTTP/3** as well and run the commands again. It is off at first, because most traffic needs no HTTP/3 to be seen:

- Browsers do not use HTTP/3 with a certificate that was added to the system. They go on with HTTP/2, so this is for other programs.
- The system does not say where a program wanted to go over UDP. AJProxy looks up the name of the host itself, and turns HTTP/3 away if it finds no address, or if the program does not say a name.
- WebSockets inside of HTTP/3 are not offered. Programs open them in other connections.

Until you remove it, those programs or devices reach the web only while the listener runs; everything else is not affected.

- The program or device has to trust the CA certificate. If it refuses, AJProxy says so. It does not try to get around pinned certificates.
- The name of the host comes from the TLS handshake or the `Host` header. A program that sends no name in TLS is shown with the IP address.
- **Never decrypt** applies here as well, and other protocols pass through unchanged.
- For other devices, the listener needs the address `0.0.0.0`, they have to use this computer as their gateway, and a firewall must let them reach the port of the listener.
- If a rule of your own also catches AJProxy, the connection is closed and the reason shown, instead of going in circles.

The commands need `nftables`, and for a single program `systemd` with cgroup v2. Without systemd, a group of users is shown instead.

### A phone in the same network

A hotspot is not needed. A phone, a TV or any other device in your network can send its traffic through this computer, also if it has no setting for a proxy:

1. Install the certificate as [above](#capture-another-device), then remove the proxy from the device again.
2. In **Settings**, set the listener to `0.0.0.0`, tick **Transparent**, and choose the interface that connects this computer to your network. Run the shown commands.
3. In the Wi-Fi settings of the device, change the IP settings from DHCP to static. Keep its address, and enter the IP address of this computer as the **gateway** (or router). For DNS, use the address of your router.
4. Turn off mobile data, or the device may go around this computer.

If other programs of the device have no connection, let this computer pass their traffic on with `sudo sysctl net.ipv4.ip_forward=1`.

When you are done, change the device back to DHCP and run the last command. While its gateway is this computer, the device is only online when this computer is.

## Your data

Everything is in `~/.config/ajproxy` (in your user folder on Windows, too) and stays on your computer: settings, open tabs, extensions, captured traffic and the certificate authority.

- Captured traffic contains passwords and tokens. On Linux and macOS only your user account can read the files. You can turn off saving in **Settings**, which also deletes the files.
- `settings.json` holds the passwords that you enter for an upstream proxy or a client certificate as plain text, readable only for your user account on Linux and macOS.
- A session keeps the requests that log in, with their passwords, in `workspace.json` of its project. The same protection applies.
- `problems.log` in the same folder lists what went wrong, with the names of hosts but without any messages. It helps when you report an error.
- Anyone who has `ca_key_v2.pem` can impersonate websites to devices that trust your certificate. Never share it, and remove the certificate from devices that you no longer test.

## Limits

- Certificates of servers are not verified, as test systems often have none that are valid. Do not use AJProxy for everyday browsing.
- HTTP/1.1 requests are received completely before they are sent on. HTTP/2 requests, such as gRPC calls, can stream in both directions at once. Of those, rules, extensions and Intercept only see what came before the first pause, and not the response.
- gRPC without TLS is read if the program opens a tunnel through the proxy, or comes through a transparent listener. Most libraries for gRPC open tunnels.
- HTTP/3 of others is only read by a [transparent listener](#capture-programs-that-ignore-the-proxy), if you turn that on. Programs do not use it with a normal proxy. Repeater and Intruder can always send it.
- The history keeps up to 512 MB or 50,000 requests. The oldest go first. Of a single response, 5 MB are kept, and all of it reaches the client.

## Platforms

| Platform | State |
| --- | --- |
| Linux | Developed and tested here, mainly on Debian, Ubuntu and Kali |
| Windows | Experimental. Trusting the certificate is automated, but little tested |
| macOS | Experimental. Trusting the certificate is automated, but little tested. Needs Chrome or Firefox for "Open browser" |

### Problems with starting it

- **The AppImage does not open.** Some systems lack FUSE. Start it with `./AJProxy-x86_64.AppImage --appimage-extract-and-run`, or install `fuse3`.
- **"Open browser" finds no browser.** The AppImage needs Chrome, Chromium, Brave, Edge or Firefox. The `.deb` has a simple browser of its own as well.
- **Trusting the certificate fails for Chrome or Firefox.** AJProxy names the reason. On Linux, that is mostly the missing program `certutil`, which is in the package `libnss3-tools` on Debian, Ubuntu and Kali, and in `nss-tools` on Fedora. The `.deb` brings it along.
- **Windows and macOS warn about an unknown developer.** The files are not signed. On Windows, choose *More info* and *Run anyway*. On macOS, run `xattr -d com.apple.quarantine ajproxy` once.

## Build it yourself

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

Without the built-in browser, GTK and WebKitGTK are not needed: `cargo run --release --no-default-features`. The packages for Linux are made with `tools/package/linux.py`.

## Legal

> [!IMPORTANT]
> Only test systems that you own or have written permission to test. The authors are not responsible for misuse or damage.

## License

AJProxy is free software under the [GNU General Public License v3.0](LICENSE).
