//! Traffic that goes on through somebody else's proxy.

use std::io::{BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use crate::models::{ProxyKind, Target};
use crate::net::message::{read_head, status_of, Request};
use crate::net::Client;
use crate::testing::*;
use crate::ui::kit::icon;

/// What the site says first on every WebSocket.
const WELCOME: &str = r#"{"type":"welcome","version":3}"#;

/// The name that only the other proxy knows.
fn inside(site: &Site, path: &str) -> String {
    site.url(path).replace("127.0.0.1", "inside.test")
}

fn switch(window: &mut Window) {
    let below = window.leftmost("Not for");
    window.click_at(egui::pos2(110.0, below.y - 38.0));
}

#[test]
#[ignore = "a scenario"]
fn everything_can_go_through_an_http_proxy() {
    let other = OtherProxy::http("me:pass word");
    let (plain, secure) = (Site::http(), Site::http2());
    let mut window = Window::open();
    assert_eq!(window.curl(&[&inside(&plain, "/")]).status, 502);

    // The address as others write it.
    window.go("Settings");
    let url = format!("http://me:pass%20word@127.0.0.1:{}", other.port);
    window.fill("proxy.example.com:8080", &url);
    window.click("Upstream proxy");
    window.must_see(&["me", &format!("127.0.0.1:{}", other.port)]);
    window.must_not_see(&["pass word", "pass%20word"]);
    assert_eq!(window.app.settings.upstream_proxy.password, "pass word");
    assert_eq!(
        window.curl(&[&inside(&plain, "/")]).status,
        502,
        "it is off"
    );
    assert!(other.take_asked().is_empty());
    switch(&mut window);

    // Without TLS the proxy sees the requests, with TLS only the address.
    let url = inside(&plain, "/echo/open");
    let answer = window.curl(&["-d", "text", &url]);
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(other.take_asked(), [format!("POST {url} HTTP/1.1")]);
    let received = plain.wait_for("/echo/open");
    assert_eq!(received.body, b"text");
    assert!(!received.head.contains("Proxy-"), "{received:?}");
    for version in ["--http1.1", "--http2"] {
        let answer = window.curl(&[version, &inside(&secure, "/secret")]);
        assert_eq!(answer.status, 200, "{answer:?}");
        let asked = other.take_asked();
        assert!(!asked.is_empty());
        let line = format!("CONNECT inside.test:{} HTTP/1.1", secure.port);
        assert!(asked.iter().all(|a| *a == line), "{asked:?}");
    }

    // Hosts of the list are reached directly.
    assert_eq!(window.curl(&[&plain.url("/direct")]).status, 200);
    assert_eq!(other.take_asked(), [""; 0]);
    window.click("2 hosts");
    window.click_near(icon::X, "localhost");
    window.click_near(icon::X, "Each also stands for everything below it");
    window.key(egui::Key::Escape);
    window.must_see(&["no exceptions"]);
    assert_eq!(window.curl(&[&plain.url("/direct")]).status, 200);
    assert_eq!(other.take_asked().len(), 1);

    // WebSockets need a tunnel, also without TLS.
    for site in [&plain, &secure] {
        let mut socket = Socket::open(&window, site, "/socket");
        socket.hears(WELCOME);
        let asked = other.take_asked();
        assert!(asked[0].starts_with("CONNECT 127.0.0.1:"), "{asked:?}");
    }

    // A wrong password.
    window.fill("me", "you");
    let answer = window.curl(&[&inside(&secure, "/secret")]);
    assert_eq!(answer.status, 502);
    assert!(
        answer.text().contains("refused the user name or password"),
        "{answer:?}"
    );
    assert_eq!(window.curl(&[&inside(&plain, "/")]).status, 407);
}

#[test]
#[ignore = "a scenario"]
fn everything_can_go_through_a_socks_proxy() {
    let other = OtherProxy::socks("me:secret");
    let (plain, secure) = (Site::http(), Site::http2());
    let mut window = Window::open_with(|settings| {
        settings.passthrough_hosts = "closed.test".into();
        settings.upstream_proxy.direct_hosts.clear();
    });
    window.go("Settings");
    window.click("HTTP");
    window.click("SOCKS5");
    let address = format!("127.0.0.1:{}", other.port);
    window.fill("proxy.example.com:8080", &address);
    window.fill("User", "me");
    window.fill("Password", "secret");
    switch(&mut window);
    for site in [&plain, &secure] {
        let answer = window.curl(&[&inside(site, "/echo/x")]);
        assert_eq!(answer.status, 200, "{answer:?}");
        let asked = other.take_asked();
        assert!(!asked.is_empty());
        assert!(asked
            .iter()
            .all(|a| *a == format!("SOCKS inside.test:{}", site.port)));
    }
    let mut socket = Socket::open(&window, &secure, "/socket");
    socket.hears(WELCOME);
    assert_eq!(
        other.take_asked(),
        [format!("SOCKS 127.0.0.1:{}", secure.port)]
    );

    // Also what stays encrypted.
    let url = secure.url("/closed").replace("127.0.0.1", "closed.test");
    assert_eq!(
        window.curl(&["-k", OLD_TLS[0], OLD_TLS[1], &url]).status,
        200
    );
    assert_eq!(
        other.take_asked(),
        [format!("SOCKS closed.test:{}", secure.port)]
    );

    // The next start finds the choice.
    window.wait("the saved settings", |_| {
        let file = crate::storage::dir().join("settings.json");
        std::fs::read_to_string(file)
            .unwrap()
            .contains(r#""user": "me""#)
    });
    let file = crate::storage::dir().join("settings.json");
    let saved = std::fs::read_to_string(file).unwrap();
    let saved: crate::models::AppSettings = serde_json::from_str(&saved).unwrap();
    assert_eq!(saved.upstream_proxy, window.app.settings.upstream_proxy);
    assert_eq!(saved.upstream_proxy.kind, ProxyKind::Socks5);
}

#[test]
#[ignore = "a scenario"]
fn nothing_goes_out_directly_when_the_proxy_fails() {
    let site = Site::http();
    let mut window = Window::open_with(|settings| {
        settings.upstream_proxy.direct_hosts.clear();
    });
    let port = window.port();
    // A connection that is kept from the time before.
    let connect = || {
        let client = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let limit = Some(Duration::from_secs(20));
        client.set_read_timeout(limit).unwrap();
        client
    };
    let mut client = connect();
    let mut ask = |path: &str| {
        let host = site.host();
        write!(
            client,
            "GET http://{host}{path} HTTP/1.1\r\nHost: {host}\r\n\r\n"
        )
        .unwrap();
        let mut reader = BufReader::new(&client);
        let head = read_head(&mut reader).unwrap().unwrap();
        let length = crate::net::message::header(&head, "content-length");
        let mut body = vec![0; length.unwrap().parse().unwrap()];
        reader.read_exact(&mut body).unwrap();
        let status = status_of(&head);
        if status == 502 {
            client = connect(); // An error ends the connection.
        }
        (status, String::from_utf8(body).unwrap())
    };
    assert_eq!(ask("/echo/before").0, 200);

    window.go("Settings");
    switch(&mut window);
    window.must_see(&["The address has to look like proxy.example.com:8080"]);
    assert_eq!(ask("/echo/without-address").0, 502);
    let gone = free_port();
    window.fill("proxy.example.com:8080", &format!("127.0.0.1:{gone}"));
    window.must_not_see(&["The address has to look like proxy.example.com:8080"]);
    let (status, text) = ask("/echo/without-proxy");
    assert_eq!(status, 502);
    assert!(
        text.contains(&format!("upstream proxy 127.0.0.1:{gone}")),
        "{text}"
    );
    let own = format!("127.0.0.1:{}", window.port());
    window.fill(&format!("127.0.0.1:{gone}"), &own);
    window.must_see(&["This is the address of AJProxy itself"]);
    assert_eq!(ask("/echo/in-a-circle").0, 502);

    // HTTP/3 has another way out, which must not be taken.
    let request = Request {
        head: "GET / HTTP/3".into(),
        body: vec![],
    };
    let target = Target {
        host: "127.0.0.1".into(),
        port: site.port.to_string(),
        is_tls: true,
    };
    window.fill_last(&own, &format!("127.0.0.1:{gone}"));
    let result = Client::new(Duration::from_secs(5)).start(&target, &request);
    assert!(result
        .err()
        .unwrap()
        .to_string()
        .contains("cannot carry HTTP/3"));

    let paths: Vec<_> = site
        .received()
        .iter()
        .map(|r| r.target().to_string())
        .collect();
    assert_eq!(paths, ["/echo/before"]);
    switch(&mut window);
    assert_eq!(ask("/echo/after").0, 200);
}
