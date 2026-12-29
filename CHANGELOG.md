# Changelog

## 0.1.2

- **Turkish:** the whole program and its start page can be read in Turkish. It is chosen by the language of the system, and under **Settings**, **Appearance**. Captured data, reports and exported files stay as they are
- **A missing `certutil` is named** as the reason why Firefox and Chrome do not trust the certificate, with the command that installs it on your system. This is shown on the start page, in Settings and under problems

## 0.1.1

- **Open browser** begins with a page of AJProxy itself, which shows whether HTTPS can be read and what to try first. Before, it opened a website on the internet
- **Connecting a phone** is easier: the page for the certificate only shows the steps for the device that opens it, and ticks them off. It says at once whether the certificate works
- The page is at `http://ajproxy` for everybody who uses the proxy. It needs no internet connection

## 0.1.0

The first version that is ready to download.

AJProxy captures the HTTP and HTTPS traffic of a browser, an app or another device, and lets you search, change, repeat and automate it.

- **Capture:** HTTP/1.1, HTTP/2, WebSocket, GraphQL and gRPC. A browser that is already set up opens with one click
- **Programs that ignore a proxy (Linux):** phones, TVs and programs without a proxy setting, also with HTTP/3 if you turn it on
- **Repeater and Intruder:** change and resend requests, also several at the same moment, with lists, ranges and steps that change the payloads
- **Sessions:** keeps requests logged in, and tests which users can reach what is not theirs
- **Target map:** a crawler, and requests from OpenAPI files and GraphQL schemas
- **Scanner:** finds known problems in the captured traffic, and checks one chosen request for more
- **Own scripts**, HAR files, projects, upstream proxies and client certificates
- A light and a dark look

### Good to know

- Linux is where AJProxy is developed and tested. **Windows and macOS are experimental:** the tests run there, but hardly anybody has used the program yet
- The files are not signed, so Windows and macOS warn about an unknown developer
- Many mobile apps do not accept certificates that you installed. AJProxy says which ones, and can let them pass unread
- Only test systems that you are allowed to test

Found a problem? [Tell us about it](https://github.com/jafarov007/AJProxy/issues), with the file `problems.log` from `~/.config/ajproxy`. It holds the names of hosts, but no messages.
