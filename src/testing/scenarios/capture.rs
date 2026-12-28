//! Traffic on its way through the proxy, and how the history shows it.

use crate::testing::*;

#[test]
#[ignore = "a scenario"]
fn http_and_https_are_captured() {
    let (plain, secure) = (Site::http(), Site::https());
    let mut window = Window::open();
    for site in [&plain, &secure] {
        let answer = window.curl(&[
            "-d",
            "a=1&b=two",
            "-H",
            "X-Test: yes",
            &site.url("/echo/form?q=1"),
        ]);
        assert_eq!(answer.status, 200, "{answer:?}");
        let request = site.wait_for("/echo/form");
        assert_eq!(request.body, b"a=1&b=two");
        assert_eq!(
            answer.body,
            request.to_bytes(),
            "the answer arrived unchanged"
        );
        assert!(
            request.head.starts_with("POST /echo/form?q=1 HTTP/1.1\r\n"),
            "{}",
            request.head
        );
        assert!(request.head.contains("X-Test: yes"));
        assert!(!request.head.contains("Proxy-Connection"));
    }
    window.go("History");
    window.wait("both requests", |w| w.find_all("/echo/form?q=1").len() == 2);
    let entry = window.entry("/echo/form");
    assert_eq!((entry.method.as_str(), entry.status_code), ("POST", 200));
    assert_eq!(entry.url, secure.url("/echo/form?q=1"));
    assert_eq!(entry.request_body, b"a=1&b=two");
}

#[test]
#[ignore = "a scenario"]
fn http2_is_used_on_both_sides() {
    let site = Site::http2();
    let mut window = Window::open();
    let answer = window.curl(&["--http2", "-d", "over two", &site.url("/echo/two")]);
    assert!(answer.head.starts_with("HTTP/2 200"), "{answer:?}");
    assert!(
        answer.text().starts_with("POST /echo/two HTTP/2\r\n"),
        "{}",
        answer.text()
    );
    assert!(answer.text().ends_with("over two"));
    // A client with HTTP/1.1 only gets on with the same server.
    let answer = window.curl(&["--http1.1", &site.url("/json")]);
    assert!(answer.head.starts_with("HTTP/1.1 200"), "{answer:?}");
    window.go("History");
    window.wait_for("/echo/two");
    assert_eq!(window.entry("/echo/two").protocol, "HTTP/2");
}

#[test]
#[ignore = "a scenario"]
fn many_streams_share_a_connection() {
    let site = Site::http2();
    let mut window = Window::open();
    let urls: Vec<String> = (0..40)
        .map(|i| site.url(&format!("/api/orders/{i}")))
        .collect();
    let mut args = vec!["--http2", "--parallel", "--parallel-max", "40"];
    args.extend(urls.iter().map(String::as_str));
    let answer = window.curl(&args);
    assert_eq!(answer.error, "");
    window.wait("all of them", |w| w.app.history.entries.len() == 40);
    let mut paths: Vec<_> = window
        .app
        .history
        .entries
        .iter()
        .map(|e| e.path.clone())
        .collect();
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), 40);
    assert!(window
        .app
        .history
        .entries
        .iter()
        .all(|e| e.status_code == 200));
}

#[test]
#[ignore = "a scenario"]
fn packed_answers_are_readable_but_arrive_packed() {
    let site = Site::https();
    let mut window = Window::open();
    window.go("History");
    let text = "The same text, packed. ".repeat(50);
    for kind in ["gzip", "deflate", "br", "zstd"] {
        let direct = curl(&[&["-k", &site.url(&format!("/{kind}"))], &OLD_TLS[..]].concat());
        let answer = window.curl(&[&site.url(&format!("/{kind}"))]);
        assert_eq!(answer.header("content-encoding"), Some(kind));
        assert!(answer.body == direct.body, "{kind} was changed on the way");
        window.wait_for(&format!("/{kind}"));
        assert_eq!(
            String::from_utf8_lossy(&window.entry(&format!("/{kind}")).response_body),
            text
        );
        window.click(&format!("/{kind}"));
        window.wait_for("The same text, packed. The same");
    }
}

#[test]
#[ignore = "a scenario"]
fn every_way_to_end_an_answer_works() {
    let site = Site::http();
    let mut window = Window::open();
    let answer = window.curl(&[&site.url("/chunked")]);
    assert_eq!(answer.text(), "chunk by chunk");
    let answer = window.curl(&[&site.url("/until-close")]);
    assert_eq!(
        (answer.text().as_str(), answer.error.as_str()),
        ("ends with the connection", "")
    );
    let answer = window.curl(&["-I", &site.url("/json")]);
    assert_eq!(
        (
            answer.status,
            answer.header("content-length"),
            answer.body.len()
        ),
        (200, Some("80"), 0)
    );
    let answer = window.curl(&[&site.url("/status/204")]);
    assert_eq!((answer.status, answer.body.len()), (204, 0));
    let answer = window.curl(&["-0", &site.url("/chunked")]);
    assert_eq!(answer.text(), "chunk by chunk");
    assert!(
        answer.header("transfer-encoding").is_none(),
        "HTTP/1.0 does not know chunks"
    );
    let answer = window.curl(&["-L", &site.url("/moved")]);
    assert!(answer.text().ends_with(PAGE), "{answer:?}");
    // One that is cut off must not look complete to the client.
    let answer = window.curl(&[&site.url("/half")]);
    assert_ne!(answer.error, "", "{answer:?}");
    window.wait("all requests", |w| w.app.history.entries.len() == 8);
    window.go("History");
    window.must_see(&["/chunked", "/until-close", "HEAD", "204", "302", "/half"]);
    let entry = window.entry("/half");
    assert_eq!(entry.response_body, b"only the start");
    assert_ne!(entry.error, "");
}

#[test]
#[ignore = "a scenario"]
fn large_bodies_pass_in_both_directions() {
    let site = Site::https();
    let mut window = Window::open();
    let answer = window.curl(&[&site.url("/big/30")]);
    let expected: Vec<u8> = (0..30 << 20).map(|i| (i / 7) as u8).collect();
    assert!(
        answer.body == expected,
        "{} bytes, {}",
        answer.body.len(),
        answer.error
    );
    let path = crate::storage::dir().join("upload");
    std::fs::write(&path, &expected[..12 << 20]).unwrap();
    let answer = window.curl(&["-K", &body_from(&path), &site.url("/upload")]);
    assert_eq!(answer.status, 200, "{answer:?}");
    assert!(site.wait_for("/upload").body == expected[..12 << 20]);
    // Only a part is kept, but the real size is shown.
    window.go("History");
    window.wait_for("/upload");
    window.must_see(&["/big/30"]);
    assert_eq!(window.entry("/big/30").length, 30 << 20);
    window.click("/big/30");
}

#[test]
#[ignore = "a scenario"]
fn event_streams_arrive_while_they_run() {
    use std::io::{BufRead, BufReader};
    let site = Site::http();
    let window = Window::open();
    let proxy = format!("http://127.0.0.1:{}", window.port());
    let mut child = program("curl")
        .args(["-sN", "--noproxy", "", "-x", &proxy, &site.url("/events")])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    // The stream never ends, so this only works without waiting for its end.
    for i in 1..=5 {
        assert_eq!(lines.next().unwrap().unwrap(), format!("data: event {i}"));
        assert_eq!(lines.next().unwrap().unwrap(), "");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
#[ignore = "a scenario"]
fn servers_that_fail_are_explained() {
    let site = Site::http();
    let nobody = free_port();
    let mut window = Window::open();
    let answer = window.curl(&[&site.url("/no-answer")]);
    assert_eq!(answer.status, 502, "{answer:?}");
    let answer = window.curl(&[&format!("http://127.0.0.1:{nobody}/gone")]);
    assert_eq!(answer.status, 502, "{answer:?}");
    let answer = window.curl(&["http://no-such-host.invalid/lost"]);
    assert_eq!(answer.status, 502, "{answer:?}");
    window.go("History");
    for path in ["/no-answer", "/gone", "/lost"] {
        window.wait_for(path);
        let error = window.entry(path).error.clone();
        assert_ne!(error, "", "{path}");
        window.click(path);
        window.must_see(&[&error]);
    }
    window.go("Dashboard");
    window.wait("the failures", |w| w.sees("No response"));
}

#[test]
#[ignore = "a scenario"]
fn connections_are_kept_and_reused() {
    let site = Site::http();
    let window = Window::open();
    let urls: Vec<String> = (0..10).map(|i| site.url(&format!("/again/{i}"))).collect();
    let args: Vec<&str> = urls.iter().map(String::as_str).collect();
    let answer = window.curl(&args);
    assert_eq!(answer.error, "");
    assert_eq!(site.received().len(), 10);
    assert_eq!(
        site.connections.load(std::sync::atomic::Ordering::SeqCst),
        1
    );
}

#[test]
#[ignore = "a scenario"]
fn devices_get_the_certificate_from_the_proxy() {
    let window = Window::open();
    let own = std::fs::read(crate::proxy::cert::get_cert_path()).unwrap();
    let direct = format!("http://127.0.0.1:{}", window.port());
    for page in [window.curl(&["http://ajproxy/"]), curl(&[&direct])] {
        assert_eq!(page.status, 200);
        assert!(page.text().contains("Download certificate"));
    }
    for file in [
        window.curl(&["http://ajproxy/cert"]),
        curl(&[&format!("{direct}/cert")]),
    ] {
        assert_eq!(
            file.header("content-type"),
            Some("application/x-x509-ca-cert")
        );
        assert_eq!(file.body, own);
    }
    assert_eq!(window.curl(&["http://ajproxy/other"]).status, 404);
    assert!(
        window.app.history.entries.is_empty(),
        "its own pages are no traffic"
    );
}

#[test]
#[ignore = "a scenario"]
fn nonsense_does_not_stop_the_proxy() {
    use std::io::Write;
    use std::net::{Shutdown, TcpStream};
    let site = Site::http();
    let window = Window::open();
    let long = [b"GET / HTTP/1.1\r\nX: ".to_vec(), vec![b'a'; 3 << 20]].concat();
    let inputs: [&[u8]; 9] = [
        b"",
        b"\r\n\r\n\r\n",
        b"\0\xff\xfe\x01\x02\x03\r\n\r\n",
        b"\x16\x03\x01\x02\0\x01\0\x01\xfc\x03\x03",
        b"CONNECT nowhere HTTP/1.1\r\n\r\n",
        b"CONNECT 127.0.0.1:99999 HTTP/1.1\r\n\r\n",
        b"POST http://a/ HTTP/1.1\r\nContent-Length: -5\r\n\r\n",
        b"POST http://a/ HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n",
        &long,
    ];
    for input in inputs {
        let mut stream = TcpStream::connect(("127.0.0.1", window.port())).unwrap();
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(10)))
            .unwrap();
        let _ = stream.write_all(input);
        let _ = stream.shutdown(Shutdown::Write);
        read_rest(stream);
        assert_eq!(
            window.curl(&[&site.url("/")]).status,
            200,
            "after {:?}",
            &input[..input.len().min(60)]
        );
    }
}

#[test]
#[ignore = "a scenario"]
fn hosts_that_must_not_be_decrypted_are_left_alone() {
    let site = Site::https();
    let mut window = Window::open();
    window.go("Settings");
    window.add_hosts("5 hosts", "127.0.0.1");
    let trusted = crate::storage::dir().join("site.pem");
    std::fs::write(&trusted, site.authority.cert.to_pem().unwrap()).unwrap();
    // Now the certificate of the site itself has to arrive.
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
        .all(|e| !e.path.contains("/private")));
}

#[test]
#[ignore = "a scenario"]
fn calls_can_go_on_while_they_are_answered() {
    use std::io::{Read, Write};
    use std::process::Stdio;

    let site = Site::http2();
    let mut window = Window::open();
    window.go("Settings");
    window.click("Add rule");
    window.fill("Find", "hello");
    window.fill("Replace with", "HELLO");
    window.click_nth("Header", 0);
    window.click("Request Body");
    window.go("Intercept");
    window.click("Intercept off");
    let mut curl = program("curl")
        .args(window.proxy_args())
        .args(["-sSN", "--http2", "--noproxy", "", "--max-time", "60"])
        .args(["-X", "POST", "-H", "Content-Type: application/grpc"])
        // Sends its input as it comes.
        .args(["-T", ".", &site.url("/talk")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut say = curl.stdin.take().unwrap();
    let mut answers = curl.stdout.take().unwrap();

    // The start is held and changed like any request, the rest passes. The
    // answer is not held, as it has no end yet.
    say.write_all(b"hello").unwrap();
    window.wait_for("/talk");
    window.click("Forward");
    let first = std::thread::spawn(move || {
        let mut text = vec![0; 5];
        answers.read_exact(&mut text).unwrap();
        (text, answers)
    });
    // curl only looks for answers when it has something new to send.
    while !first.is_finished() {
        say.write_all(b" hello").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let (mut heard, mut answers) = first.join().unwrap();
    assert_eq!(heard, b"HELLO");
    drop(say);
    answers.read_to_end(&mut heard).unwrap();
    assert!(curl.wait().unwrap().success());

    window.click("Intercept on");
    window.go("History");
    window.wait_for("/talk");
    let entry = window.entry("/talk");
    assert_eq!(entry.error, "");
    assert!(entry.request_body.starts_with(b"HELLO hello"));
    assert_eq!(heard, [&entry.request_body[..], b"bye"].concat());
    assert_eq!(entry.response_body, heard);
}

#[test]
#[ignore = "a scenario"]
fn the_first_page_knows_what_was_tried() {
    let site = Site::http();
    let mut window = Window::open();
    let port = window.port();
    let state = |window: &Window| {
        let answer = window.curl(&["http://ajproxy/state"]).text();
        serde_json::from_str::<serde_json::Value>(&answer).unwrap()
    };
    let first = state(&window);
    assert_eq!(first["address"], format!("127.0.0.1:{port}"));
    assert_eq!(
        first["steps"],
        serde_json::json!([false, false, false, false])
    );
    window.visit(&[site.url("/")]);
    window.go("History");
    window.click("Intercept off");
    window.click("Intercept on");
    window.go("Repeater");
    let tab = &mut window.app.repeater_tabs[0];
    (tab.is_tls, tab.target_host) = (false, "127.0.0.1".into());
    tab.target_port = site.port.to_string();
    window.settle();
    window.click("Send");
    assert_eq!(
        state(&window)["steps"],
        serde_json::json!([true, true, true, true])
    );

    // Whoever trusts the certificate gets this answer, through the proxy and
    // from the proxy itself. Others get none, which is no problem worth telling.
    let direct = format!("https://127.0.0.1:{port}/ok");
    let through = ["https://ajproxy/ok", &direct];
    for url in through {
        let answer = window.curl(&[url]);
        assert_eq!(
            (answer.status, answer.text().as_str()),
            (200, "ok"),
            "{url} {answer:?}"
        );
        let proxy = format!("http://127.0.0.1:{port}");
        assert_eq!(curl(&["-x", &proxy, url]).status, 0);
    }
    let own = crate::proxy::cert::get_cert_path();
    let own = own.to_str().unwrap();
    assert_eq!(curl(&["--cacert", own, &direct]).text(), "ok");
    assert_eq!(curl(&[&direct]).status, 0);
    window.settle();
    window.must_not_see(&["1 problem"]);
    assert!(window
        .app
        .history
        .entries
        .iter()
        .all(|entry| entry.host == "127.0.0.1" && entry.path == "/"));

    // It says what is true: without decryption, nothing can be read.
    window.go("Settings");
    window.click("Decrypt TLS");
    assert_ne!(window.curl(&["https://ajproxy/ok"]).status, 200);
    assert_eq!(curl(&["--cacert", own, &direct]).status, 0);
}
