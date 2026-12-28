//! Settings, and what they do to the traffic.

use egui::Key;

use crate::testing::*;
use crate::ui::dialog::pretended::answer_next;
use crate::ui::kit::icon;

#[test]
#[ignore = "a scenario"]
fn listeners_can_be_added_moved_and_turned_off() {
    let site = Site::http();
    let mut window = Window::open();
    let first = window.port();
    window.go("Settings");
    window.click("Add listener");
    window.wait("both listeners", |w| w.find_all("Running").len() == 2);
    let second = window.app.settings.listeners[1].bind_port;
    let through =
        |port: u16| curl(&["-x", &format!("http://127.0.0.1:{port}"), &site.url("/")]).status;
    assert_eq!((through(first), through(second)), (200, 200));
    window.must_see(&[&format!("127.0.0.1:{first} +1")]);

    // Another port.
    let third = free_port();
    window.click_nth("Port", 0);
    window.fill(&second.to_string(), &third.to_string());
    window.click("Proxy listeners");
    window.wait("the new port", |w| w.find_all("Running").len() == 2);
    assert_eq!((through(third), through(second)), (200, 0));

    // A port that somebody else has.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let taken_port = taken.local_addr().unwrap().port();
    window.fill(&third.to_string(), &taken_port.to_string());
    window.click("Proxy listeners");
    window.wait_for("Not listening on");
    window.must_see(&["Failed", &format!("Not on 127.0.0.1:{taken_port}")]);
    drop(taken);
    window.click("Try again");
    window.wait("the free port", |w| w.find_all("Running").len() == 2);

    window.click_nth(icon::TRASH, 1);
    window.must_not_see(&["Failed"]);
    window.click_at(egui::pos2(110.0, window.leftmost("Port").y));
    window.wait_for("Off");
    window.must_see(&["No listener"]);
    assert_eq!(through(first), 0);
    window.click("Open browser");
    window.must_see(&["Enable a proxy listener in Settings first"]);
}

#[test]
#[ignore = "a scenario"]
fn encrypted_traffic_can_stay_encrypted() {
    let site = Site::http2();
    let mut window = Window::open();
    window.go("Settings");
    window.click("HTTP/1.1 and HTTP/2");
    window.click_nth("HTTP/1.1", 0);
    window.wait_for("Running");
    let answer = window.curl(&["--http2", &site.url("/one")]);
    assert!(answer.head.starts_with("HTTP/1.1 200"), "{answer:?}");
    window.click_nth("HTTP/1.1", 0);
    window.click_nth("HTTP/2", 0);
    window.wait_for("Running");
    let answer = window.curl(&["--http1.1", &site.url("/echo/two")]);
    assert!(
        answer.text().starts_with("GET /echo/two HTTP/2"),
        "the server gets HTTP/2: {answer:?}"
    );

    window.click("Decrypt TLS");
    window.wait_for("Running");
    let trusted = crate::storage::dir().join("site.pem");
    std::fs::write(&trusted, site.authority.cert.to_pem().unwrap()).unwrap();
    let proxy = format!("http://127.0.0.1:{}", window.port());
    let answer = curl(&[
        "-x",
        &proxy,
        "--cacert",
        trusted.to_str().unwrap(),
        OLD_TLS[0],
        OLD_TLS[1],
        &site.url("/private"),
    ]);
    assert_eq!((answer.status, answer.error.as_str()), (200, ""));
    window.settle();
    assert!(window
        .app
        .history
        .entries
        .iter()
        .all(|e| e.path != "/private"));
}

#[test]
#[ignore = "a scenario"]
fn rules_change_requests() {
    let site = Site::https();
    let mut window = Window::open();
    window.go("Settings");
    for (kind, find, replace) in [
        ("Header", "curl/", "browser/"),
        ("Request Body", "user", "admin"),
        ("URL / Path", "/old", "/new"),
    ] {
        window.click("Add rule");
        // The new rule is the last one, whose fields are empty.
        window.fill("Find", find);
        window.fill("Replace with", replace);
        if kind != "Header" {
            let last = window.find_all("Header").len();
            let kinds = window.find_all("Header");
            let at = kinds
                .iter()
                .filter(|r| r.left() < 400.0)
                .max_by(|a, b| a.top().total_cmp(&b.top()))
                .unwrap();
            assert!(last > 0);
            window.click_at(at.center());
            // Only the present kind has a check mark.
            let marks: Vec<_> = window
                .find_all(icon::CHECK)
                .into_iter()
                .filter(|r| r.left() > at.left() && r.right() < at.right() + 120.0)
                .collect();
            assert_eq!(marks.len(), 1, "{marks:?}");
            assert!(
                (marks[0].center().y
                    - window
                        .find_all("Header")
                        .iter()
                        .map(|r| r.center().y)
                        .fold(0.0, f32::max))
                .abs()
                    < 40.0
            );
            window.click(kind);
        }
    }
    window.click("Add header");
    window.fill_last("Header", "X-Audit");
    window.fill("Value", "42");
    window.curl(&["-d", "role=user", &site.url("/old/path")]);
    let request = site.wait_for("/new/path");
    assert_eq!(request.body, b"role=admin");
    assert!(
        request.head.contains("Content-Length: 10"),
        "{}",
        request.head
    );
    assert!(
        request.head.contains("User-Agent: browser/"),
        "{}",
        request.head
    );
    assert!(request.head.contains("X-Audit: 42"), "{}", request.head);
    window.wait("the uses", |w| w.find_all("Used once").len() == 4);
    for _ in 0..4 {
        window.click_nth(icon::TRASH, 0);
    }
    window.must_not_see(&["Used once"]);
    window.curl(&["-d", "role=user", &site.url("/old/again")]);
    assert_eq!(site.wait_for("/old/again").body, b"role=user");
}

#[test]
#[ignore = "a scenario"]
fn a_header_only_goes_to_its_host() {
    let site = Site::http();
    let mut window = Window::open();
    window.go("Settings");
    window.click("Add header");
    window.fill_last("Header", "Authorization");
    window.fill("Value", "Bearer secret");
    let mut scope = "* or host".to_string();
    for (new, arrives) in [
        ("7.0.0.1", false),
        ("127.0.0.1.evil.net", false),
        ("127.0.0.1", true),
    ] {
        if scope != "* or host" || window.sees(&scope) {
            window.fill(&scope, new);
        } else {
            window.fill("*", new);
        }
        scope = new.to_string();
        let path = format!("/for/{new}");
        window.curl(&[&site.url(&path)]);
        let head = site.wait_for(&path).head;
        assert_eq!(head.contains("Bearer secret"), arrives, "{new}: {head}");
    }
}

#[test]
#[ignore = "a scenario"]
fn the_certificate_can_be_replaced_and_moved() {
    let site = Site::https();
    let mut window = Window::open();
    let folder = crate::storage::dir();
    let read = |name: &str| std::fs::read(folder.join(name)).unwrap();
    let old = read("ca_cert_v2.pem");
    window.go("Settings");
    let keys = folder.join("mine");
    std::fs::create_dir_all(&keys).unwrap();
    for name in ["ca_cert_v2.pem", "ca_key_v2.pem"] {
        std::fs::copy(folder.join(name), keys.join(name)).unwrap();
    }
    // The buttons move when that is known.
    window.wait("who trusts it", |w| {
        !w.read().contains("Looking who trusts")
    });
    answer_next(Some(vec![keys.clone()]));
    window.click("Export");
    window.must_see(&["Certificate exported"]);
    let exported = std::fs::read(keys.join("ajproxy_ca.crt")).unwrap();
    assert_eq!(exported, old);
    assert!(
        !String::from_utf8(exported).unwrap().contains("PRIVATE"),
        "the key stays here"
    );

    window.click("Create new");
    window.click("Replace certificate");
    window.must_see(&["New certificate created"]);
    assert_ne!(read("ca_cert_v2.pem"), old);
    // New connections use the new one, and the old one is of no use.
    assert_eq!(window.curl(&[&site.url("/")]).status, 200);
    let proxy = format!("http://127.0.0.1:{}", window.port());
    let before = keys.join("ca_cert_v2.pem");
    assert_eq!(
        curl(&[
            "-x",
            &proxy,
            "--cacert",
            before.to_str().unwrap(),
            &site.url("/")
        ])
        .status,
        0
    );

    answer_next(Some(vec![
        keys.join("ca_cert_v2.pem"),
        keys.join("ca_key_v2.pem"),
    ]));
    window.click("Import");
    window.must_see(&["Certificate imported"]);
    assert_eq!(
        curl(&[
            "-x",
            &proxy,
            "--cacert",
            before.to_str().unwrap(),
            &site.url("/")
        ])
        .status,
        200
    );
    // Files that do not belong together change nothing.
    std::fs::write(keys.join("wrong.pem"), "nonsense").unwrap();
    answer_next(Some(vec![keys.join("wrong.pem")]));
    window.click("Import");
    window.must_not_see(&["Certificate imported"]);
    assert_eq!(read("ca_cert_v2.pem"), old);
    window.click_at(window.leftmost("SHA-256 fingerprint") + egui::vec2(0.0, 26.0));
    assert_eq!(window.copied.len(), 64);
}

#[test]
#[ignore = "a scenario"]
fn looks_can_be_chosen() {
    let mut window = Window::open();
    window.go("Settings");
    let is_light = || crate::theme::pal().is_light;
    window.click("Light");
    assert!(is_light());
    window.click("Dark");
    assert!(!is_light());
    window.click("Like the system");
    window.app.system_is_dark = false;
    window.settle();
    assert!(is_light());
    window.app.system_is_dark = true;
    window.settle();
    assert!(!is_light());
    window.click(icon::SUN);
    assert!(is_light());
    window.click(icon::MOON);
    assert!(!is_light());
    window.click("Only icons in the navigation");
    assert!(window.app.settings.sidebar_collapsed);
    window.ctrl(Key::B);
    assert!(!window.app.settings.sidebar_collapsed);
}

#[test]
#[ignore = "a scenario"]
fn a_server_can_ask_who_is_there() {
    let (site, other) = (Site::for_members(), Site::http2());
    let mut window = Window::open();
    let folder = crate::storage::dir();
    let (cert, key) = site.authority.client_certificate("Ann Smith").unwrap();
    let mut archive = openssl::pkcs12::Pkcs12::builder();
    let archive = archive
        .name("ann")
        .pkey(&key)
        .cert(&cert)
        .build2("open sesame");
    let file = folder.join("ann.p12");
    std::fs::write(&file, archive.unwrap().to_der().unwrap()).unwrap();
    for version in ["--http1.1", "--http2"] {
        let answer = window.curl(&[version, &site.url("/members")]);
        assert_eq!(answer.status, 502, "{answer:?}");
        let text = answer.text();
        assert!(
            text.contains("client certificate, which can be added in Settings"),
            "{text}"
        );
    }

    window.go("Settings");
    answer_next(Some(vec![file.clone()]));
    window.click("Add");
    window.must_see(&["The password is wrong"]);
    let host = site.host();
    window.fill("Host, such as api.example.com", &host);
    let answer = window.curl(&[&site.url("/members")]);
    assert!(
        answer.text().contains("The password is wrong"),
        "{answer:?}"
    );
    window.fill_last("Password", "open sesame");
    window.must_not_see(&["The password is wrong", "open sesame"]);
    window.must_see(&["Ann Smith, until"]);
    for version in ["--http1.1", "--http2"] {
        let answer = window.curl(&[version, &site.url("/members")]);
        assert_eq!(answer.status, 200, "{answer:?}");
    }
    let visitors = site.visitors.lock().unwrap().clone();
    assert!(!visitors.is_empty() && visitors.iter().all(|name| name == "Ann Smith"));
    // WebSockets show it as well, and nobody else gets to see it.
    drop(Socket::open(&window, &site, "/socket"));
    assert_eq!(window.curl(&[&other.url("/")]).status, 200);
    assert!(other.visitors.lock().unwrap().is_empty());

    window.click_near(icon::TRASH, "Client certificates");
    assert_eq!(window.curl(&[&site.url("/members")]).status, 502);
    assert!(file.exists());
}

#[test]
#[ignore = "a scenario"]
fn every_certificate_stays_with_its_host() {
    use crate::models::{ClientCertificate, Target};
    use crate::net::identity;

    let folder = crate::storage::dir();
    std::fs::create_dir_all(&folder).unwrap();
    let authority = crate::proxy::cert::Authority::create().unwrap();
    let mut chosen = vec![];
    let mut serials = vec![];
    for name in ["ann", "bob", "eve"] {
        let (cert, key) = authority.client_certificate(name).unwrap();
        let file = folder.join(format!("{name}.pem"));
        let key = key.private_key_to_pem_pkcs8().unwrap();
        std::fs::write(&file, [cert.to_pem().unwrap(), key].concat()).unwrap();
        serials.push(cert.to_der().unwrap());
        chosen.push(ClientCertificate {
            host: format!("{name}.test"),
            files: vec![file.display().to_string()],
            ..Default::default()
        });
    }
    let shown = |host: &str| {
        let target = Target::from_url(&format!("https://{host}/")).unwrap();
        let identity = identity::of(&target).unwrap()?;
        let der = identity.cert.to_der().unwrap();
        serials.iter().position(|serial| *serial == der)
    };
    identity::choose(&chosen);
    let hosts = ["ann.test", "bob.test", "eve.test", "other.test"];
    assert_eq!(hosts.map(shown), [Some(0), Some(1), Some(2), None]);

    // The files are not needed again for those that were read before.
    for file in chosen.iter().flat_map(|c| &c.files) {
        std::fs::remove_file(file).unwrap();
    }
    let version = identity::version();
    chosen.remove(0);
    chosen[1].host = "ann.test".into();
    identity::choose(&chosen);
    assert_eq!(hosts.map(shown), [Some(2), Some(1), None, None]);
    chosen[0].enabled = false;
    identity::choose(&chosen);
    assert_eq!(hosts.map(shown), [Some(2), None, None, None]);
    assert!(identity::version() > version);
}

#[test]
#[ignore = "a scenario"]
fn hosts_are_kept_in_a_list() {
    let site = Site::https();
    let mut window = Window::open();
    // A program that refuses the certificate is offered.
    let proxy = format!("http://127.0.0.1:{}", window.port());
    let strict = || {
        let own = site.certificate();
        let args = ["-x", &proxy, "--cacert", own.to_str().unwrap()];
        curl(&[&args, &OLD_TLS[..], &[&site.url("/pinned")]].concat()).status
    };
    assert_eq!(strict(), 0);
    window.wait_for("1 problem");
    window.go("Settings");
    window.click("5 hosts");
    window.must_see(&["google.com", "ytimg.com", "Refused the certificate"]);

    // Several at once, as people paste them. What is wrong stays there.
    let pasted = "https://Shop.test/cart; bank.test pay@bank.test, www.google.com";
    window.fill("example.com", pasted);
    window.key(egui::Key::Enter);
    window.must_see(&["shop.test", "google.com already stands for www.google.com"]);
    window.fill("pay@bank.test, www.google.com", "");
    window.must_not_see(&["already stands for"]);
    let names = |w: &Window| w.app.settings.passthrough_hosts.clone();
    assert!(names(&window).ends_with("*.ytimg.com, shop.test, bank.test"));

    window.click_near(icon::PLUS, "Refused the certificate");
    window.must_not_see(&["Refused the certificate"]);
    window.wait("the new list", |_| strict() == 200);
    // Only the sign at the end of a line removes it.
    window.click("bank.test");
    window.must_see(&["bank.test"]);
    window.click_near(icon::X, "bank.test");
    window.must_not_see(&["bank.test"]);
    window.key(egui::Key::Escape);
    window.must_see(&["7 hosts"]);
    window.app.close();
    drop(window);
    let mut window = Window::open();
    window.go("Settings");
    window.click("7 hosts");
    window.click_near(icon::X, "ytimg.com");
    let left = names(&window);
    assert!(
        left.contains("127.0.0.1") && !left.contains("ytimg"),
        "{left}"
    );
}
