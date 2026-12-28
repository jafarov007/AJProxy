//! Programs that speak HTTP/3 to the proxy.

use std::sync::Arc;
use std::time::Duration;

use crate::models::Target;
use crate::net::http3::tests::origin;
use crate::net::message::{Request, Response};
use crate::net::Client;
use crate::proxy::http3::tests::{engine, engine_for, shop};
use crate::testing::*;

const TIMEOUT: Duration = Duration::from_secs(30);

fn post(path: &str, body: &str) -> Request {
    let length = body.len();
    Request {
        head: format!("POST {path} HTTP/3\r\nHost: shop.test\r\nContent-Length: {length}"),
        body: body.into(),
    }
}

fn said(response: &Response) -> String {
    String::from_utf8_lossy(&response.body).into_owned()
}

#[test]
#[ignore = "a scenario"]
fn requests_are_listed_changed_and_held() {
    let mut window = Window::open();
    let (_listener, address) = engine_for(&origin());
    let client = Arc::new(Client::new(TIMEOUT).at(&shop(), address));
    client.send(&shop(), &post("/first", "")).unwrap();
    window.go("History");
    window.wait_for("/first");
    let entry = window.entry("/first");
    assert_eq!((entry.host.as_str(), entry.status_code), ("shop.test", 207));
    assert_eq!(entry.protocol, "HTTP/3");
    let url = entry.url.as_str();
    assert!(url.starts_with("https://shop.test:"), "{url}");
    assert!(url.ends_with("/first"), "{url}");

    // Rules and Intercept know nothing of versions.
    window.go("Settings");
    window.click("Add rule");
    window.fill("Find", "old");
    window.fill("Replace with", "new");
    window.click_nth("Header", 0);
    window.click("Request Body");
    window.go("Intercept");
    window.click("Intercept off");
    window.click("Responses");
    let later = |request: Request| {
        let client = client.clone();
        std::thread::spawn(move || client.send(&shop(), &request).unwrap())
    };
    let held = later(post("/held", "old price"));
    window.wait_for("POST to shop.test");
    window.edit("new price", "best price");
    window.click("Forward");
    window.wait_for("207");
    window.click("Forward");
    let answer = held.join().unwrap();
    let echo = said(&answer);
    assert!(echo.ends_with("content-length: 10best price"), "{echo}");

    let dropped = later(post("/dropped", ""));
    window.wait_for("/dropped");
    window.click("Drop");
    let answer = dropped.join().unwrap();
    assert!(answer.head.starts_with("HTTP/3 502"), "{answer:?}");
    window.click("Intercept on");
    window.go("History");
    window.wait_for("/dropped");
    assert_eq!(window.entry("/dropped").error, "Dropped in Intercept");
}

#[test]
#[ignore = "a scenario"]
fn hosts_can_keep_their_secrets() {
    let site = Site::http2();
    let mut window = Window::open_with(|settings| {
        settings.passthrough_hosts = "shop.test".into();
    });
    let (_listener, address) = engine_for(&Target::from_url(&site.url("/")).unwrap());
    let client = Client::new(TIMEOUT).at(&shop(), address);
    let started = std::time::Instant::now();
    let refused = client.send(&shop(), &post("/private", ""));
    // Programs only go on with HTTP/2 if they are not kept waiting.
    assert!(refused.is_err() && started.elapsed() < at_most(Duration::from_secs(1)));
    window.settle();
    assert!(window.app.history.entries.is_empty());
    window.must_not_see(&["problem"]);

    window.app.settings.passthrough_hosts.clear();
    window.settle();
    let client = Client::new(TIMEOUT).at(&shop(), address);
    let _silent = std::net::UdpSocket::bind(("127.0.0.1", site.port)).unwrap();
    let answer = client.send(&shop(), &post("/echo/open", "")).unwrap();
    assert!(answer.head.starts_with("HTTP/3 200"), "{answer:?}");
    window.wait("the history", |w| w.app.history.entries.len() == 1);
    // The server only has HTTP/2, which is what the history shows.
    assert_eq!(window.entry("/echo/open").protocol, "HTTP/2");
}

#[test]
#[ignore = "a scenario"]
fn programs_that_refuse_the_certificate_are_noted() {
    let mut window = Window::open();
    let (_listener, address) = engine(Some(([127, 0, 0, 1], 9).into()), true);
    refuse(address);
    let file = crate::storage::dir().join("problems.log");
    window.wait("the note", |_| {
        std::fs::read_to_string(&file).is_ok_and(|text| {
            text.contains("refused the certificate of AJProxy for shop.test over HTTP/3")
        })
    });
    // It may go on over TCP, and only what fails there is a problem.
    window.must_not_see(&["1 problem"]);
}

/// Connects like a program that only trusts other certificates.
fn refuse(address: std::net::SocketAddr) {
    let runtime = crate::net::http2::runtime();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .unwrap()
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h3".to_vec()];
    let config = quinn::crypto::rustls::QuicClientConfig::try_from(config).unwrap();
    let config = quinn::ClientConfig::new(Arc::new(config));
    let error = runtime.block_on(async {
        let endpoint = quinn::Endpoint::client(([127, 0, 0, 1], 0).into()).unwrap();
        let connecting = endpoint.connect_with(config, address, "shop.test").unwrap();
        let error = connecting.await.unwrap_err();
        endpoint.wait_idle().await;
        error
    });
    assert!(error.to_string().contains("certificate"), "{error}");
}

/// See `transparent.rs` for the rules that send packets here.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "a scenario"]
fn a_listener_can_take_http3() {
    let mut window = Window::open_with(|settings| {
        settings.listeners[0].transparent = true;
        settings.listeners[0].capture_http3 = true;
    });
    let port = window.port();
    let taken = || std::net::UdpSocket::bind(("127.0.0.1", port)).is_err();
    assert!(taken());
    // A program of its own, as AJProxy does not let itself in.
    let home = home::home_dir().unwrap();
    let ports = std::env::var("SCENARIO_PORTS").unwrap().parse().unwrap();
    let output = super::process("testing::scenarios::http3::part_program", &home, ports)
        .env("HTTP3_PORT", port.to_string())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{text}"
    );
    window.settle();
    assert!(window.app.history.entries.is_empty());

    let own = Client::new(TIMEOUT).at(&shop(), ([127, 0, 0, 1], port).into());
    assert!(own.send(&shop(), &post("/round", "")).is_err());
    window.wait_for("1 problem");
    window.click("1 problem");
    window.must_see(&["The rule of the system also catches what AJProxy sends itself"]);
    window.key(egui::Key::Escape);

    // The settings page does the same after each change.
    let mut change = |change: fn(&mut crate::models::ProxyListenerConfig)| {
        let listeners = &mut window.app.settings.listeners;
        change(&mut listeners[0]);
        crate::proxy::listener::sync_listeners(listeners);
    };
    change(|own| own.capture_http3 = false);
    assert!(!taken());
    change(|own| own.capture_http3 = true);
    assert!(taken());
    // Somebody else has the port, and the page says so.
    change(|own| own.enabled = false);
    assert!(!taken());
    let _other = std::net::UdpSocket::bind(("127.0.0.1", port)).unwrap();
    change(|own| own.enabled = true);
    window.go("Settings");
    window.wait_for("another program uses this port");
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "started by another scenario"]
fn part_program() {
    let port: u16 = std::env::var("HTTP3_PORT").unwrap().parse().unwrap();
    let target = Target {
        host: "nowhere.invalid".into(),
        ..shop()
    };
    let client = Client::new(TIMEOUT).at(&target, ([127, 0, 0, 1], port).into());
    let mut request = post("/from-outside", "");
    request.head = request.head.replace("shop.test", "nowhere.invalid");
    // Only this program could find the host, so it has to come over TCP. It
    // hears that at once, and does not even get a connection the next time.
    for reason in ["0x110", "certificate"] {
        let started = std::time::Instant::now();
        let error = client.send(&target, &request).unwrap_err().to_string();
        assert!(started.elapsed() < at_most(Duration::from_secs(1)));
        println!("{reason}: {error}");
    }
}
