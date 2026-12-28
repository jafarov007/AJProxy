//! Programs and devices that know nothing of a proxy. The rules of the system
//! are real, in a network of their own that has nothing to do with the one of
//! this computer.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::process;
use crate::proxy::cert::get_cert_path;
use crate::proxy::transparent::rules::{commands, Group, Source};
use crate::testing::*;

const HERE: &str = "testing::scenarios::transparent::";

/// Runs a part of a scenario as the administrator of an empty network.
fn run_in_own_network(name: &str) {
    let ports = std::env::var("SCENARIO_PORTS").unwrap().parse().unwrap();
    let home = home::home_dir().unwrap();
    let own = process(&format!("{HERE}{name}"), &home, ports);
    let output = Command::new("unshare")
        .args([
            "--user",
            "--map-root-user",
            "--net",
            "--mount",
            "--kill-child",
        ])
        .arg(own.get_program())
        .args(own.get_args())
        .envs(
            own.get_envs()
                .filter_map(|(key, value)| Some((key, value?))),
        )
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{name}: {text}"
    );
}

#[track_caller]
fn shell(script: &str) -> String {
    let output = Command::new("bash")
        .args(["-ec", script])
        .env("PATH", "/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let errors = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{script}\n{text}{errors}");
    text
}

/// Sends what goes to these ports to the listener, if it comes from the ports
/// that `CAUGHT` stands for, or from everywhere.
fn catch(from: &str, ports: &[u16], to: u16) {
    let ports: Vec<_> = ports.iter().map(u16::to_string).collect();
    let ports = ports.join(", ");
    shell(&format!(
        "nft -f - <<'END'
table inet test
delete table inet test
table inet test {{
  chain output {{
    type nat hook output priority -100;
    {from} tcp dport {{ {ports} }} redirect to :{to}
  }}
}}
END"
    ));
}

/// Nobody else gets the ports of the program by chance.
fn begin() {
    shell("ip link set lo up; echo 41000 60999 > /proc/sys/net/ipv4/ip_local_port_range");
}

/// A program that uses no proxy, and that the rule knows by its own port.
const CAUGHT: &str = "tcp sport 40000-40999";

fn program(args: &[&str]) -> Answer {
    curl(&[&["--local-port", "40000-40999", "--max-time", "20"], args].concat())
}

fn is_transparent(settings: &mut crate::models::AppSettings) {
    settings.listeners[0].transparent = true;
}

#[test]
#[ignore = "a scenario"]
fn programs_without_a_proxy_are_captured() {
    run_in_own_network("part_programs");
}

#[test]
#[ignore = "started by another scenario"]
fn part_programs() {
    begin();
    let (open, closed) = (Site::open_http2(), Site::http2());
    let mut window = Window::open_with(is_transparent);
    let v6 = TcpListener::bind("[::1]:0").unwrap();
    let v6_port = v6.local_addr().unwrap().port();
    catch(CAUGHT, &[open.port, closed.port, v6_port], window.port());
    let own = get_cert_path();
    let own = own.to_str().unwrap();
    // Nobody but the program knows where this host is.
    let place = |site: &Site| format!("shop.test:{}:127.0.0.1", site.port);
    let url =
        |scheme: &str, site: &Site, path: &str| format!("{scheme}://shop.test:{}{path}", site.port);

    let (at, to) = (place(&closed), url("https", &closed, "/json?tls"));
    for version in ["--http1.1", "--http2"] {
        let answer = program(&["--cacert", own, version, "--resolve", &at, &to]);
        assert_eq!(
            (answer.status, answer.error.as_str()),
            (200, ""),
            "{version}"
        );
    }
    let (at, to) = (place(&open), url("http", &open, "/json?plain"));
    for version in ["--http1.1", "--http2-prior-knowledge"] {
        let answer = program(&[version, "--resolve", &at, &to]);
        assert_eq!(
            (answer.status, answer.error.as_str()),
            (200, ""),
            "{version}"
        );
    }
    window.wait("the history", |w| w.app.history.entries.len() == 4);
    let all = window.app.history.entries.clone();
    for entry in &all {
        assert_eq!((entry.host.as_str(), entry.status_code), ("shop.test", 200));
    }
    let port = closed.port.to_string();
    assert!(all[0]
        .url
        .contains(&format!("https://shop.test:{port}/json")));

    // Without a name, the address is all there is.
    let bare = program(&["--cacert", own, &closed.url("/bare")]);
    assert_eq!((bare.status, bare.error.as_str()), (200, ""));
    window.wait("the address", |w| w.app.history.entries.len() == 5);
    assert_eq!(window.entry("/bare").host, "127.0.0.1");

    let server = std::thread::spawn(move || {
        let mut client = v6.accept().unwrap().0;
        let read = client.read(&mut [0; 4096]).unwrap();
        assert!(read > 0);
        client
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nsix")
            .unwrap();
    });
    let answer = program(&[&format!("http://[::1]:{v6_port}/six")]);
    assert_eq!((answer.status, answer.text()), (200, "six".into()));
    server.join().unwrap();
    window.wait("the request over IPv6", |w| {
        w.app.history.entries.len() == 6
    });

    // It is an ordinary proxy, too.
    assert_eq!(window.curl(&[&open.url("/as-proxy")]).status, 200);
    window.wait("the ordinary request", |w| w.app.history.entries.len() == 7);
    // And whoever is not caught goes there directly.
    assert_eq!(curl(&[&open.url("/directly")]).status, 200);

    // Held and dropped like all others.
    window.go("Intercept");
    window.click("Intercept off");
    std::thread::scope(|scope| {
        let url = open.url("/held");
        let held = scope.spawn(move || program(&[&url]));
        window.wait_for("GET to 127.0.0.1");
        window.click("Drop");
        assert_eq!(held.join().unwrap().status, 502);
    });
    assert!(open.received_at("/held").is_empty());
    window.click("Intercept on");

    // Left alone by its name, although the address says nothing.
    window.go("Settings");
    window.add_hosts("5 hosts", "shop.test");
    let theirs = closed.certificate();
    let (at, to) = (place(&closed), url("https", &closed, "/private"));
    let theirs = theirs.to_str().unwrap();
    let answer = program(&["--cacert", theirs, "--resolve", &at, &to]);
    // The program sees the certificate of the server, which has no such name.
    assert!(
        answer.error.contains("no alternative certificate"),
        "{answer:?}"
    );
    assert_eq!(program(&["-k", "--resolve", &at, &to]).status, 200);
    assert_eq!(closed.received_at("/private").len(), 1);
    window.settle();
    assert!(!window
        .app
        .history
        .entries
        .iter()
        .any(|e| e.path == "/private"));
}

#[test]
#[ignore = "a scenario"]
fn other_protocols_and_loops_do_no_harm() {
    run_in_own_network("part_others");
}

#[test]
#[ignore = "started by another scenario"]
fn part_others() {
    begin();
    let site = Site::http();
    let mut window = Window::open_with(is_transparent);
    // This server speaks first, so nobody can know what it is.
    let mail = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = mail.local_addr().unwrap();
    catch(CAUGHT, &[address.port()], window.port());
    let server = std::thread::spawn(move || {
        let mut client = mail.accept().unwrap().0;
        client.write_all(b"220 mail.test\r\n").unwrap();
        let mut said = [0; 4];
        client.read_exact(&mut said).unwrap();
        client.write_all(b"221 bye\r\n").unwrap();
        said
    });
    // Not from here, as AJProxy itself is not let through.
    let script = format!(
        "import socket
s = socket.create_connection(('127.0.0.1', {}), 20, ('127.0.0.1', 40500))
f = s.makefile('rwb')
print(f.readline())
f.write(b'QUIT'); f.flush()
print(f.read())",
        address.port()
    );
    let output = Command::new("python3")
        .args(["-c", &script])
        .output()
        .unwrap();
    let errors = String::from_utf8_lossy(&output.stderr);
    let said = String::from_utf8_lossy(&output.stdout);
    assert_eq!(
        said, "b'220 mail.test\\r\\n'\nb'221 bye\\r\\n'\n",
        "{errors}"
    );
    assert_eq!(&server.join().unwrap(), b"QUIT");

    // Now everything is caught, with what AJProxy sends itself.
    catch("", &[site.port], window.port());
    let started = Instant::now();
    let answer = program(&[&site.url("/round")]);
    assert_eq!(answer.status, 502, "{answer:?}");
    assert!(started.elapsed() < at_most(Duration::from_secs(5)));
    assert_eq!(
        site.connections.load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    window.wait_for("1 problem");
    window.click("1 problem");
    window.must_see(&["The rule of the system also catches what AJProxy sends itself"]);
}

#[test]
#[ignore = "a scenario"]
fn the_shown_commands_catch_another_device() {
    run_in_own_network("part_device");
}

/// Three networks: a phone, this computer, and the internet behind it.
struct Networks {
    phone: u32,
    internet: u32,
    running: Vec<Child>,
}

impl Networks {
    fn new() -> Self {
        let running = ["phone", "internet"].map(|_| {
            Command::new("unshare")
                .args(["--net", "sleep", "300"])
                .spawn()
                .unwrap()
        });
        let [phone, internet] = [running[0].id(), running[1].id()];
        let own = std::fs::read_link("/proc/self/ns/net").unwrap();
        for id in [phone, internet] {
            let link = format!("/proc/{id}/ns/net");
            while std::fs::read_link(&link).is_ok_and(|other| other == own) {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        shell(&format!(
            "ip link set lo up
            ip link add wlan0 type veth peer name eth0 netns {phone}
            ip link add wan0 type veth peer name eth0 netns {internet}
            ip addr add 10.0.0.1/24 dev wlan0; ip addr add fd00:1::1/64 dev wlan0 nodad
            ip addr add 203.0.113.1/24 dev wan0; ip addr add fd00:2::1/64 dev wan0 nodad
            ip link set wlan0 up; ip link set wan0 up
            nsenter -t {phone} -n sh -ec 'ip link set lo up; ip addr add 10.0.0.2/24 dev eth0
              ip addr add fd00:1::2/64 dev eth0 nodad; ip link set eth0 up
              ip route add default via 10.0.0.1; ip route add default via fd00:1::1'
            nsenter -t {internet} -n sh -ec 'ip link set lo up; ip addr add 203.0.113.5/24 dev eth0
              ip addr add fd00:2::5/64 dev eth0 nodad; ip link set eth0 up
              ip route add default via 203.0.113.1; ip route add default via fd00:2::1'"
        ));
        Self {
            phone,
            internet,
            running: running.into(),
        }
    }

    /// Runs a part of a scenario in one of the other networks.
    fn part(name: &str, network: u32) -> Command {
        let ports = std::env::var("SCENARIO_PORTS").unwrap().parse().unwrap();
        let own = process(&format!("{HERE}{name}"), &home::home_dir().unwrap(), ports);
        let mut command = Command::new("nsenter");
        command
            .args(["-t", &network.to_string(), "-n"])
            .arg(own.get_program())
            .args(own.get_args())
            .envs(
                own.get_envs()
                    .filter_map(|(key, value)| Some((key, value?))),
            );
        command
    }
}

impl Drop for Networks {
    fn drop(&mut self) {
        for child in &mut self.running {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[test]
#[ignore = "started by another scenario"]
fn part_device() {
    let mut networks = Networks::new();
    let (phone, internet) = (networks.phone, networks.internet);
    let folder = home::home_dir().unwrap().join("pages");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("hello"), "from far away").unwrap();
    let server = Command::new("nsenter")
        .args([
            "-t",
            &internet.to_string(),
            "-n",
            "python3",
            "-m",
            "http.server",
        ])
        .args(["80", "--bind", "203.0.113.5", "--directory"])
        .arg(&folder)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    networks.running.push(server);
    let mut window = Window::open_with(|settings| {
        is_transparent(settings);
        settings.listeners[0].bind_address = "0.0.0.0".into();
    });
    while TcpStream::connect("203.0.113.5:80").is_err() {
        std::thread::sleep(Duration::from_millis(20));
    }

    // Exactly what the settings show, here without somebody to ask.
    let source = Source::Interface("wlan0".into());
    let shown = commands(&source, &Group::Users, window.port(), false);
    let run = |command: &str| shell(&command.replace("sudo ", ""));
    run(&shown.begin);
    run(&shown.begin);
    let rules = shell("nft list ruleset");
    assert_eq!(rules.matches("redirect").count(), 1, "{rules}");
    let ask = |url: &str| {
        shell(&format!(
            "nsenter -t {phone} -n curl -sS --max-time 20 --noproxy '' --resolve far.test:80:203.0.113.5 {url}"
        ))
    };
    assert_eq!(ask("http://far.test/hello"), "from far away");
    window.wait("the history", |w| w.app.history.entries.len() == 1);
    assert_eq!(window.entry("/hello").host, "far.test");

    // HTTP/3 is refused at once, so that programs try something else. Other
    // packets go on.
    shell("echo 1 > /proc/sys/net/ipv4/ip_forward");
    let packet = |port: u16| {
        let script = format!(
            "import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(5)
s.connect(('203.0.113.5', {port}))
s.send(b'x')
try: print(s.recv(9).decode())
except OSError as e: print(type(e).__name__)"
        );
        let output = Command::new("nsenter")
            .args(["-t", &phone.to_string(), "-n", "python3", "-c", &script])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    };
    let echo = "import socket, threading
def serve(port):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind(('203.0.113.5', port))
    while True: s.sendto(b'there', s.recvfrom(9)[1])
threading.Thread(target=serve, args=(443,)).start()
serve(53)";
    let echo = Command::new("nsenter")
        .args(["-t", &internet.to_string(), "-n", "python3", "-c", echo])
        .spawn()
        .unwrap();
    networks.running.push(echo);
    window.wait("the other server", |_| packet(53) == "there");
    assert_eq!(packet(443), "ConnectionRefusedError");

    // Without the rule everything goes on as before.
    run(&shown.end);
    assert!(!shell("nft list ruleset").contains("ajproxy"));
    assert_eq!(packet(443), "there");
}

#[test]
#[ignore = "a scenario"]
fn http3_of_another_device_is_read() {
    run_in_own_network("part_http3");
}

/// A name for each kind of address, and one that only the phone knows.
const HOSTS: [(&str, &str); 3] = [
    ("four.test", "203.0.113.5"),
    ("six.test", "fd00:2::5"),
    ("secret.test", "203.0.113.5"),
];

#[test]
#[ignore = "started by another scenario"]
fn part_http3() {
    let mut networks = Networks::new();
    let hosts = home::home_dir().unwrap().join("hosts");
    let lines = HOSTS[..2].iter().map(|(name, ip)| format!("{ip} {name}\n"));
    std::fs::write(&hosts, lines.collect::<String>()).unwrap();
    shell(&format!("mount --bind {} /etc/hosts", hosts.display()));
    shell(
        "echo 1 > /proc/sys/net/ipv4/ip_forward; echo 1 > /proc/sys/net/ipv6/conf/all/forwarding",
    );
    let site = Networks::part("part_far_site", networks.internet).spawn();
    networks.running.push(site.unwrap());
    let mut window = Window::open_with(|settings| {
        is_transparent(settings);
        settings.listeners[0].capture_http3 = true;
        settings.listeners[0].bind_address = "0.0.0.0".into();
    });
    let ask = |path: &str| {
        let part = Networks::part("part_phone", networks.phone)
            .env("ASKED", path)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&part.stdout).into_owned();
        assert!(
            part.status.success(),
            "{text}{}",
            String::from_utf8_lossy(&part.stderr)
        );
        let answers = text.lines().filter(|line| line.contains("test: "));
        answers.map(str::to_string).collect::<Vec<_>>()
    };
    window.wait("the far site", |_| {
        ask("/before")[0] == "four.test: HTTP/3 207"
    });
    assert!(
        window.app.history.entries.is_empty(),
        "there is no rule yet"
    );

    let source = Source::Interface("wlan0".into());
    let shown = commands(&source, &Group::Users, window.port(), true);
    let run = |command: &str| shell(&command.replace("sudo ", ""));
    run(&shown.begin);
    let answers = ask("/after");
    assert_eq!(
        answers[..2],
        ["four.test: HTTP/3 207", "six.test: HTTP/3 207"]
    );
    assert!(answers[2].contains("no HTTP/3"), "{answers:?}");
    window.wait("the history", |w| w.app.history.entries.len() == 2);
    for (host, _) in &HOSTS[..2] {
        let entries = &window.app.history.entries;
        let entry = entries.iter().find(|entry| entry.host == *host).unwrap();
        assert_eq!((entry.path.as_str(), entry.status_code), ("/after", 207));
        assert_eq!(entry.protocol, "HTTP/3");
        assert!(entry.request_headers.starts_with("POST /after HTTP/3"));
    }

    // Whoever turns the box off without a new rule still reads nothing wrong:
    // nobody listens any more, which programs notice as well.
    window.app.settings.listeners[0].capture_http3 = false;
    crate::proxy::listener::sync_listeners(&window.app.settings.listeners);
    assert!(ask("/off")
        .iter()
        .all(|answer| answer.contains("no HTTP/3")));
    run(&shown.end);
    assert!(!shell("nft list ruleset").contains("ajproxy"));
    assert_eq!(ask("/end")[1], "six.test: HTTP/3 207");
    window.settle();
    assert_eq!(window.app.history.entries.len(), 2);
}

#[test]
#[ignore = "started by another scenario"]
fn part_far_site() {
    for ip in ["203.0.113.5", "fd00:2::5"] {
        crate::net::http3::tests::origin_at((ip.parse::<std::net::IpAddr>().unwrap(), 443).into());
    }
    std::thread::sleep(Duration::from_secs(300));
}

/// A program that knows nothing of a proxy, and says how it went.
#[test]
#[ignore = "started by another scenario"]
fn part_phone() {
    use crate::net::{message::Request, Client};
    let path = std::env::var("ASKED").unwrap();
    let mut asked = vec![];
    for (host, ip) in HOSTS {
        asked.push(std::thread::spawn({
            let path = path.clone();
            move || {
                let target = crate::models::Target {
                    host: host.into(),
                    port: "443".into(),
                    is_tls: true,
                };
                let request = Request {
                    head: format!("POST {path} HTTP/3\r\nHost: {host}\r\nContent-Length: 200000"),
                    body: vec![b'x'; 200_000],
                };
                let address = (ip.parse::<std::net::IpAddr>().unwrap(), 443).into();
                let client = Client::new(Duration::from_secs(20)).at(&target, address);
                match client.send(&target, &request) {
                    Ok(answer) if answer.body.ends_with(&request.body) => {
                        let status = answer.head.lines().next().unwrap().to_string();
                        format!("{host}: {status}")
                    }
                    other => format!("{host}: no HTTP/3, {:?}", other.map(|answer| answer.head)),
                }
            }
        }));
    }
    println!();
    for thread in asked {
        println!("{}", thread.join().unwrap());
    }
}

#[test]
#[ignore = "a scenario"]
fn the_settings_show_what_to_do() {
    let mut window = Window::open();
    window.go("Settings");
    window.must_not_see(&["Take the traffic of"]);
    window.click("Transparent");
    window.wait_for("Running");
    window.must_see(&["A program on this computer", "PROGRAM", "ajproxy.slice"]);
    window.must_see(&["HTTP/3 is refused, so that programs use HTTP/2 instead"]);
    let is_taken = |port: u16| std::net::UdpSocket::bind(("127.0.0.1", port)).is_err();
    assert!(!is_taken(window.port()));
    let copy = crate::ui::kit::icon::COPY;
    window.click_nth(copy, 0);
    let port = window.port();
    assert!(window.copied.contains(&format!("redirect to :{port}")));
    assert!(window.copied.contains("udp dport 443 reject"));
    assert!(!window.copied.contains("iifname"));

    window.click("HTTP/3");
    window.must_see(&["Browsers do not use it with a certificate that was added"]);
    window.wait("the port", |w| is_taken(w.port()));
    window.wait_for("Running");
    window.click_nth(copy, 0);
    let line = format!("udp dport 443 @th,64,1 1 redirect to :{port}");
    assert!(window.copied.contains(&line), "{}", window.copied);

    window.click("A program on this computer");
    window.click("Virtual machines behind virbr0");
    window.must_see(&["Other devices cannot reach 127.0.0.1"]);
    window.must_not_see(&["PROGRAM"]);
    window.click_nth(copy, 0);
    assert!(window.copied.contains("iifname \"virbr0\""));

    // The choice is kept, and the port is free for the next one.
    window.app.close();
    drop(window);
    let mut window = Window::open();
    window.go("Settings");
    let own = &window.app.settings.listeners[0];
    assert!(own.transparent && own.capture_http3);
    window.click("Transparent");
    window.must_not_see(&["Take the traffic of"]);
    window.wait_for("Running");
}
