//! Holding, changing and dropping messages on their way.

use crate::testing::*;
use crate::ui::kit::icon;

fn holding() -> (Site, Window) {
    let site = Site::http();
    let mut window = Window::open();
    window.go("Intercept");
    window.click("Intercept off");
    window.wait_for("Waiting for the next message");
    window.must_see(&["Intercept on"]);
    (site, window)
}

#[test]
#[ignore = "a scenario"]
fn a_request_waits_until_it_is_forwarded() {
    let (site, mut window) = holding();
    let client = window.curl_later(&["-d", "amount=5", &site.url("/echo/pay")]);
    window.wait_for("Request to 127.0.0.1");
    window.must_see(&["Intercept on, 1 held", "POST to 127.0.0.1", "amount=5"]);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(
        site.received().is_empty(),
        "it must not reach the server yet"
    );
    window.click("Forward");
    let answer = client.join().unwrap();
    assert_eq!(answer.status, 200, "{answer:?}");
    assert_eq!(site.wait_for("/echo/pay").body, b"amount=5");
    window.wait_for("Nothing is held");
}

#[test]
#[ignore = "a scenario"]
fn edits_reach_the_server() {
    let (site, mut window) = holding();
    let client = window.curl_later(&[
        "-d",
        "amount=5",
        "-H",
        "X-Role: user",
        &site.url("/echo/pay"),
    ]);
    window.wait_for("amount=5");
    window.edit("X-Role: user", "X-Role: admin");
    window.edit("amount=5", "amount=5000");
    window.must_see(&["Undo edits"]);
    window.click("Forward");
    assert_eq!(client.join().unwrap().status, 200);
    let request = site.wait_for("/echo/pay");
    assert_eq!(request.body, b"amount=5000");
    assert!(request.head.contains("X-Role: admin"), "{}", request.head);
    assert!(
        request.head.contains("Content-Length: 11"),
        "{}",
        request.head
    );
    // The history shows what the server got.
    window.go("History");
    window.wait_for("/echo/pay");
    assert_eq!(window.entry("/echo/pay").request_body, b"amount=5000");
}

#[test]
#[ignore = "a scenario"]
fn edits_can_be_undone_and_requests_dropped() {
    let (site, mut window) = holding();
    let client = window.curl_later(&["-d", "amount=5", &site.url("/first")]);
    window.wait_for("amount=5");
    window.edit("amount=5", "amount=9");
    window.click("Undo edits");
    window.must_not_see(&["amount=9", "Undo edits"]);
    window.click("Forward");
    client.join().unwrap();
    assert_eq!(site.wait_for("/first").body, b"amount=5");

    let client = window.curl_later(&[&site.url("/second")]);
    window.wait_for("GET to 127.0.0.1");
    window.click("Drop");
    let answer = client.join().unwrap();
    assert!(
        answer.text().contains("Dropped in AJProxy Intercept"),
        "{answer:?}"
    );
    assert!(site.received_at("/second").is_empty());
}

#[test]
#[ignore = "a scenario"]
fn answers_can_be_held_and_changed() {
    let (site, mut window) = holding();
    window.click("Requests");
    window.click("Responses");
    let client = window.curl_later(&[&site.url("/json")]);
    window.wait_for("Response from 127.0.0.1");
    window.edit("\"paid\"", "\"free\"");
    window.click("Forward");
    let answer = client.join().unwrap();
    assert!(answer.text().contains(r#""status":"free""#), "{answer:?}");
    assert_eq!(
        answer.header("content-length"),
        Some(answer.body.len().to_string().as_str())
    );
    // Packed answers are unpacked for editing.
    let client = window.curl_later(&["--compressed", &site.url("/gzip")]);
    window.wait_for("The same text, packed.");
    window.edit("The same text, packed.", "Another text.");
    window.click("Forward");
    let answer = client.join().unwrap();
    assert!(
        answer.text().starts_with("Another text. The same text"),
        "{answer:?}"
    );
}

#[test]
#[ignore = "a scenario"]
fn several_are_released_at_once() {
    let (site, mut window) = holding();
    let hold = |window: &mut Window, paths: [&str; 3]| {
        let clients = paths.map(|path| window.curl_later(&[&site.url(path)]));
        window.wait_for("Intercept on, 3 held");
        clients
    };
    let clients = hold(&mut window, ["/a", "/b", "/c"]);
    window.click("/b");
    window.must_see(&["GET http://127.0.0.1"]);
    window.click("Forward all");
    assert!(clients
        .into_iter()
        .all(|client| client.join().unwrap().status == 200));
    let clients = hold(&mut window, ["/d", "/e", "/f"]);
    window.click("Drop all");
    for client in clients {
        assert!(client.join().unwrap().text().contains("Dropped"));
    }
    // Turning it off lets everything go.
    let clients = hold(&mut window, ["/g", "/h", "/i"]);
    window.click("Intercept on, 3 held");
    assert!(clients
        .into_iter()
        .all(|client| client.join().unwrap().status == 200));
    window.wait_for("Intercept is off");
    assert_eq!(site.received().len(), 6);
}

#[test]
#[ignore = "a scenario"]
fn bytes_can_be_changed_as_hex() {
    let (site, mut window) = holding();
    let path = crate::storage::dir().join("bytes");
    std::fs::write(&path, [0u8, 1, 2, 255]).unwrap();
    let file = format!("@{}", path.display());
    let url = site.url("/bytes");
    let client = window.curl_later(&[
        "-H",
        "Content-Type: application/octet-stream",
        "--data-binary",
        &file,
        &url,
    ]);
    window.wait_for("Binary body");
    window.click("Hex");
    window.click("ff");
    window.write("7f");
    window.click("Forward");
    client.join().unwrap();
    assert_eq!(site.wait_for("/bytes").body, [0, 1, 2, 0x7f]);
}

#[test]
#[ignore = "a scenario"]
fn held_requests_can_go_to_the_tools() {
    let (site, mut window) = holding();
    let client = window.curl_later(&["-d", "amount=5", &site.url("/pay")]);
    window.wait_for("amount=5");
    window.click("Repeater");
    window.must_see(&["Update Content-Length", "amount=5"]);
    window.go("Intercept");
    window.click("Intruder");
    window.must_see(&["Request template", "amount="]);
    window.go("Intercept");
    window.click(icon::PLAY);
    client.join().unwrap();
}

#[test]
#[ignore = "a scenario"]
fn a_client_that_left_does_no_harm() {
    let (site, mut window) = holding();
    let client = window.curl_later(&["--max-time", "1", &site.url("/impatient")]);
    window.wait_for("Request to 127.0.0.1");
    assert_ne!(client.join().unwrap().error, "");
    window.click("Forward");
    window.wait_for("Nothing is held");
    // The proxy still works.
    let client = window.curl_later(&[&site.url("/next")]);
    window.wait_for("GET to 127.0.0.1");
    window.click("Forward");
    assert_eq!(client.join().unwrap().status, 200);
}

#[test]
#[ignore = "a scenario"]
fn answers_without_an_end_are_not_held() {
    let site = Site::http2();
    let mut window = Window::open();
    window.go("Intercept");
    window.click("Requests");
    window.click("Responses");
    window.click("Intercept off");
    // Would wait for ever if the whole answer had to be there first.
    let answer = window.curl(&["-N", "--http2", "--max-time", "4", &site.url("/watch")]);
    assert_eq!(
        (answer.status, answer.text()),
        (200, "the only news".into())
    );
    // The server hears that the client has left, and the history as well.
    window.go("History");
    window.wait_for("/watch");
    assert!(window.entry("/watch").error.contains("the client ended it"));
}
