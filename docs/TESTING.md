# Testing

```sh
tools/test.py            # everything, before every commit
tools/test.py --quick    # without the finished program in its boxes
tools/test.py --long     # also half a million random clicks, and all tests 20 more times
```

It ends with an error if something failed **or could not be tested**, and says
what. `cargo test` alone runs the unit tests and all scenarios.

## What is tested

| | How |
|---|---|
| Unit tests | Next to the code that they test. |
| Scenarios, `src/testing/scenarios` | The real program in a window that only exists in memory. Tests click on what is written there, and look at what is written afterwards. Real `curl` processes and sockets go through the real proxy to servers in the test. Each one runs in a process with an empty home folder. |
| Looks, `src/testing/looks` | Every page in both looks, compared with small pictures that somebody has approved. One changed letter is noticed. |
| Requests sent at once, `net/together.rs` | The test site notes when the last byte of each request came. The ends of HTTP/1.1 and HTTP/2 requests have to arrive within 20 ms of each other. A gift card on the site can be redeemed once, but has a gap of 30 ms between looking and writing: sent one by one only the first request gets the money, sent at once all ten do. |
| Active scan, `scenarios/probe.rs` | The test site has pages with one problem each, and next to them pages that look nearly the same and have none. Each problem must be found, and a single finding on a safe page is an error. The site counts what it receives: never more than announced, nothing after a stop, and nothing at all without leave. |
| Transparent listeners, `scenarios/transparent.rs` | Real `nftables` rules in a network of their own, made with `unshare`. The network of the computer is not touched. Another device and the internet are further networks behind it. HTTP/3 is refused, or read over IPv4 and IPv6. |
| Programs that speak HTTP/3, `proxy/http3.rs` and `scenarios/http3.rs` | A client connects to AJProxy itself. Bodies in both directions, calls where both sides talk, answers that break off, clients that leave, and packets of random bytes. |
| Random clicks, `scenarios/load.rs` | Clicks, keys and pasted text at random on all pages. Nothing may stop the program or keep the window waiting. |
| Finished program, `tools/live` | The release in closed boxes (`bwrap`), each with a screen, mouse and keyboard of its own. Real Chrome, Firefox and the built-in browser load a page over HTTPS and WebSocket. Real file dialogs, clipboard, `update-ca-certificates`, a crash with `kill -9`, thousands of requests, and nonsense at the port. The text on the screen is read with `tesseract`. |
| Linter and known holes | `cargo fmt`, `cargo clippy` without warnings, `cargo audit`. |
| Other systems | The types of the code for Windows and macOS fit together (`tools/other_systems.py`). Nothing of it is run. |

The boxes have no network and do not see your files. The internet is
`tools/live/site.py`.

## What is pretended

- **Password for the system store.** `pkexec` is replaced by a script, which
  runs the real command on copies of the folders, or refuses.
- **Firefox as a Snap.** The boxes start the program of the Snap with its own
  libraries, but not through the Snap service.
- **Window manager.** There is none in the boxes.
- **Graphics card.** The boxes draw with the processor.

## What is not tested

- **Windows and macOS.** The workflow runs `cargo test` there, but nobody has
  used the finished program: certificate stores, browsers and dialogs of these
  systems are untested.
- The packages are not part of the script. On 29 December 2026, the AppImage was
  started by hand in clean systems with Debian 12, Ubuntu 22.04 and 24.04, Kali
  and Fedora, and the `.deb` in all of them but Fedora. They captured HTTPS.
- Wayland without X11 (the AppImage was only started there, on 29 December
  2026), screens with other scales in the finished program, and
  screen readers.
- HTTP/3 with programs that others wrote is not part of the script. On 28
  December 2026, Chrome 158 and the Python library aioquic 1.10 were tried by
  hand, also with packets that were lost, late and out of order. Chrome reports
  large answers with trailers as failed, without AJProxy as well. Firefox was
  not tried.
- gRPC with other programs is not part of the script. All kinds of calls were
  tried by hand with the Python library of gRPC 1.86 on 27 December 2026.
- Races over the internet. The requests sent at once only travel within this
  computer in the tests, where packets are not lost or delayed.
- Active scans of sites that others wrote. How often they are wrong there is not
  known.
- **The look in Turkish.** The approved pictures are in English. To see the
  pages in Turkish, and a list of the texts that have no translation, run
  `TURKISH=1 SHOTS=/tmp/pages cargo test shots -- --ignored --nocapture`.
- Upstream proxies that others wrote. The tests have a proxy of their own.
- iPhones as clients. An Android phone was tried by hand on 29 December 2026.
- Transparent listeners with a virtual machine or an iPhone. An Android phone was
  tried by hand on 29 December 2026, with this computer as its gateway. The rule for
  programs of the slice of systemd was tried by hand, in a network of its own,
  on 28 December 2026. The script uses another rule for programs there.
- Which programs go on with HTTP/2 when the rule refuses HTTP/3. The tests show
  that its packets are refused at once, and that other packets pass. Chrome 158
  was tried by hand on 28 December 2026, behind an interface and in the slice of
  systemd, also with the rule added while it used HTTP/3. All of its requests
  were captured.

## When you change something

- **A new function** gets a scenario that uses it the way people do.
- **A new text** gets its line in `src/lang/turkish.txt`. Names from a site or
  the user go through `own`, so that they are never translated.
- **A bug** gets a scenario that fails first.
- **A page that looks different on purpose:** look at the new pictures in
  `target/scenarios`, then approve them with
  `NEW_LOOKS=1 SCENARIOS=looks:: cargo test every_scenario`.

`SCENARIOS=repeater cargo test every_scenario` runs only some of them,
`tools/live/run.py chrome` only one box. A scenario that fails leaves a picture
of its window and all that it wrote in `target/scenarios`, a box in `target/live`.

On Ubuntu, the boxes need

```sh
sudo apt install bubblewrap weston xwayland xdotool imagemagick tesseract-ocr \
    libnss3-tools dbus curl nodejs python3-pil python3-tk nftables iproute2
```

## Do the tests notice mistakes?

`tools/mistakes.py` puts random mistakes into copies of the program and lists
those that no test notices. Run it for code that is about to be rewritten, for
example `tools/mistakes.py src/proxy --minutes 3`, and close the gaps first.
