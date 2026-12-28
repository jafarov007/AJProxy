//! WebSockets: reading, holding and sending messages.

use std::sync::atomic::Ordering;

use egui::Key;

use crate::testing::*;
use crate::ui::dialog::pretended::answer_next;
use crate::ui::kit::icon;

const WELCOME: &str = r#"{"type":"welcome","version":3}"#;

/// A page that has a socket open, and the WebSockets page of AJProxy.
fn open() -> (Site, Window, Socket) {
    let site = Site::https();
    let mut window = Window::open();
    let mut socket = Socket::open(&window, &site, "/live?room=1");
    socket.hears(WELCOME);
    window.go("WebSockets");
    window.wait_for(WELCOME);
    (site, window, socket)
}

#[test]
#[ignore = "a scenario"]
fn messages_of_every_kind_are_shown() {
    let (site, mut window, mut socket) = open();
    socket.say(r#"{"ask":"price"}"#);
    socket.hears(r#"echo: {"ask":"price"}"#);
    socket.send(2, &[0, 0xca, 0xfe]);
    assert_eq!(socket.receive().unwrap(), (2, vec![0, 0xca, 0xfe]));
    socket.say("ping me");
    assert_eq!(socket.receive().unwrap(), (9, b"are you there".to_vec()));
    socket.send(10, b"are you there");
    socket.send(9, b"and you");
    assert_eq!(socket.receive().unwrap(), (10, b"and you".to_vec()));
    let long = "long ".repeat(40_000);
    socket.say(&long);
    socket.hears(&format!("echo: {long}"));
    window.wait_for("echo: long long");
    window.must_see(&["/live?room=1", "open", "00 ca fe", "Binary", "Ping", "Pong"]);

    let kinds = |window: &Window| window.column("Message").len();
    assert_eq!(kinds(&window), 12);
    for (kind, count) in [("Binary", 2), ("Ping/pong", 4), ("Text", 6)] {
        window.click_nth(kind, 0);
        assert_eq!(kinds(&window), count, "{kind}");
    }
    window.click_nth("All", 0);
    window.fill("Search messages", "price");
    assert_eq!(kinds(&window), 2);
    window.click(icon::X);

    socket.say("say goodbye");
    assert_eq!(socket.receive().unwrap().0, 8);
    window.wait_for("closed");
    window.must_see(&["going away (1001), closing time"]);
    let answer = site.wait_for("/live");
    assert!(
        !answer.head.contains("permessage-deflate"),
        "packed messages could not be read"
    );
}

#[test]
#[ignore = "a scenario"]
fn a_message_shows_what_it_answers() {
    let (_site, mut window, mut socket) = open();
    socket.say(r#"{"ask":"price"}"#);
    socket.hears(r#"echo: {"ask":"price"}"#);
    window.wait_for("echo: ");
    window.click(r#"echo: {"ask":"price"}"#);
    window.must_see(&["Message 3", "after message 2", "Send message 2 again"]);
    window.click("Send message 2 again");
    window.must_see(&["Message 2 sent again"]);
    // The page itself gets the answer, as it is its connection.
    socket.hears(r#"echo: {"ask":"price"}"#);
    window.click(icon::X);
    window.click(WELCOME);
    window.must_see(&["\"version\": 3"]);
    window.click_nth("Hex", 0);
    window.must_see(&["7b"]);
    window.key(Key::ArrowDown);
    window.must_see(&["Message 2"]);
}

#[test]
#[ignore = "a scenario"]
fn connections_can_be_picked_and_closed() {
    let (site, mut window, mut first) = open();
    let mut second = Socket::open(&window, &site, "/other");
    second.hears(WELCOME);
    second.say("only here");
    second.hears("echo: only here");
    window.wait_for("echo: only here");
    window.click_at(window.leftmost("/live?room=1"));
    window.must_not_see(&["only here"]);
    window.click("Show all");
    window.must_see(&["only here"]);
    window.right_click_at(window.leftmost("/other"));
    window.click("Copy address");
    assert_eq!(window.copied, format!("wss://{}/other", site.host()));
    window.right_click_at(window.leftmost("/other"));
    window.click("Close this connection");
    assert!(
        second.receive().is_err() || second.receive().is_err(),
        "it has to end"
    );
    first.say("still here");
    first.hears("echo: still here");
}

#[test]
#[ignore = "a scenario"]
fn held_messages_can_be_changed_and_dropped() {
    let (_site, mut window, mut socket) = open();
    window.click("Intercept");
    window.click("Hold frames from");
    socket.say(r#"{"amount":5}"#);
    window.wait_for("1 held");
    window.must_see(&["to the server", "Text to 127.0.0.1"]);
    window.edit("\"amount\": 5", "\"amount\": 5000");
    window.click("Forward");
    // The answer is held as well.
    window.wait_for("to the client");
    window.must_see(&[r#"echo: {"amount":5000}"#]);
    window.click("Forward");
    socket.hears(r#"echo: {"amount":5000}"#);

    socket.say("never arrives");
    window.wait_for("never arrives");
    window.click("Drop");
    socket.say("another");
    window.wait_for("another");
    window.click("Forward");
    window.wait_for("echo: another");
    window.click("Forward");
    socket.hears("echo: another");
}

#[test]
#[ignore = "a scenario"]
fn holding_can_be_limited_to_hosts() {
    let (_site, mut window, mut socket) = open();
    window.click("Intercept");
    window.click("all hosts");
    window.fill("example.com", "elsewhere.test");
    window.click("Add");
    window.key(Key::Escape);
    window.click("Hold frames from");
    socket.say("passes");
    socket.hears("echo: passes");
    window.click("elsewhere.test");
    window.click_nth(icon::X, 0);
    window.click("127.0.0.1");
    window.key(Key::Escape);
    socket.say("one");
    socket.say("two");
    // The second one waits, so that the order stays the same.
    window.wait_for("1 held");
    window.click("Forward all");
    window.wait_for("2 held");
    window.must_see(&["to the client", "to the server"]);
    // Turning it off lets everything go.
    window.click("Hold frames from");
    socket.hears("echo: one");
    socket.hears("echo: two");
}

#[test]
#[ignore = "a scenario"]
fn the_repeater_has_conversations() {
    let site = Site::http();
    let mut window = Window::open();
    window.go("WebSockets");
    window.click("Repeater");
    window.must_see(&["Not connected"]);
    window.fill(
        "wss://example.com/socket",
        &format!("ws://{}/live", site.host()),
    );
    window.click("Connect");
    window.wait_for("Connected");
    window.wait_for("welcome");
    window.click_in_editor("Message");
    window.replace_editor("{\n  \"hello\": 1\n}");
    window.must_see(&["Send this JSON on one line"]);
    window.click("Send");
    window.wait_for(r#"echo: {"hello":1}"#);
    window.click("Send this JSON on one line");
    window.ctrl(Key::Enter);
    window.wait_for(r#"echo: {   "hello": 1 }"#);
    window.must_see(&["2 sent, 3 received"]);
    // Looking at the captured addresses, or choosing the same, changes nothing.
    let address = window.app.ws_repeater_tabs[0].target_url.clone();
    let _other = Socket::open(&window, &site, "/other");
    window.click("Captured");
    window.wait_for("/other");
    window.click_nth(&address, 1);
    window.must_see(&["2 sent, 3 received", "Connected"]);
    window.click_nth("Again", 0);
    window.wait_for("3 sent, 4 received");
    window.click("Ping");
    window.click("Send");
    window.wait("the pong", |w| w.sees("4 sent, 5 received"));
    window.click("Disconnect");
    window.must_see(&["Not connected", "Disconnected."]);
    window.click(icon::ERASER);
    window.must_see(&["Nothing sent yet"]);
    window.click("Captured");
    window.click(&format!("ws://{}/other", site.host()));
    assert!(window.app.ws_repeater_tabs[0]
        .target_url
        .ends_with("/other"));
    // The history has the same messages.
    window.click("History");
    window.wait_for(r#"echo: {"hello":1}"#);
}

#[test]
#[ignore = "a scenario"]
fn servers_that_refuse_are_explained() {
    let site = Site::http();
    let mut window = Window::open();
    window.go("WebSockets");
    window.click("Repeater");
    window.fill(
        "wss://example.com/socket",
        &format!("ws://127.0.0.1:{}/x", free_port()),
    );
    window.click("Connect");
    window.wait("the end", |w| !w.app.ws_repeater_tabs[0].log.is_empty());
    window.must_see(&["Not connected"]);
    // This server hangs up without a word.
    let address = window.app.ws_repeater_tabs[0].target_url.clone();
    window.fill(&address, &format!("ws://{}/live", site.host()));
    window.click("Connect");
    window.wait_for("Connected");
    window.click_in_editor("Message");
    window.replace_editor("hang up");
    window.click("Send");
    window.wait_for("Not connected");
}

#[test]
#[ignore = "a scenario"]
fn captured_connections_can_be_exported_and_left_alone() {
    let (site, mut window, mut socket) = open();
    let folder = crate::storage::dir();
    for (format, ending) in [
        ("JSON with connections", "json"),
        ("CSV table", "csv"),
        ("Plain text log", "log"),
    ] {
        answer_next(Some(vec![folder.clone()]));
        window.click("Export");
        window.click(format);
        let text =
            std::fs::read_to_string(folder.join(format!("ajproxy_ws_history.{ending}"))).unwrap();
        assert!(text.contains("welcome"), "{text}");
    }
    window.right_click_at(window.leftmost("/live?room=1"));
    window.click("Open in Repeater");
    window.must_see(&[
        "Not connected",
        &format!("wss://{}/live?room=1", site.host()),
    ]);
    window.click_nth("History", 0);
    socket.say("say goodbye");
    socket.receive().unwrap();
    window.wait_for("closed");
    window.click("Clear");
    window.click("Clear history");
    window.wait_for("No messages yet");
    // Without capturing, messages pass and leave no trace.
    window.click("Capture WebSockets");
    let mut unread = Socket::open(&window, &site, "/unread");
    unread.hears(WELCOME);
    unread.say("secret");
    unread.hears("echo: secret");
    window.settle();
    window.must_not_see(&["secret", "/unread"]);
}

#[test]
#[ignore = "a scenario"]
fn sockets_inside_of_http2_connections() {
    for site in [Site::only_http2(), Site::with_http2_sockets()] {
        let mut window = Window::open();
        let page = Http2::open(&window, &site);
        assert_eq!(page.get("/"), 200);
        assert!(page.takes_sockets(), "known since the first answer");
        let mut socket = page.socket("/live?room=1");
        let mut other = page.socket("/other");
        socket.hears(WELCOME);
        other.hears(WELCOME);
        // More than fits into the windows, in both directions.
        let long = "long ".repeat(1_000_000);
        socket.say(&long);
        assert_eq!(page.get("/meanwhile"), 200);
        socket.hears(&format!("echo: {long}"));
        other.say("two");
        other.hears("echo: two");
        window.go("WebSockets");
        window.wait_for("echo: two");
        window.must_see(&["/live?room=1", "/other", "open"]);
        let asked = site.wait_for("/live").head;
        assert!(asked.contains("Upgrade: websocket"), "{asked}");
        assert!(!asked.contains("permessage-deflate"), "{asked}");
        assert!(!asked.contains("ajproxy"), "{asked}");

        let entry = window.entry("/live");
        assert_eq!((entry.method.as_str(), entry.status_code), ("GET", 200));
        assert_eq!(entry.protocol, "HTTP/2");
        assert_eq!(entry.content_type, "websocket");
        socket.say("say goodbye");
        assert_eq!(socket.receive().unwrap().0, 8);
        socket.send(8, &1001_u16.to_be_bytes());
        assert!(socket.receive().is_err(), "the stream ends");
        window.wait_for("going away (1001), closing time");
        other.say("hang up");
        assert!(other.receive().is_err(), "the server left without a word");
        window.wait("both to be closed", |w| {
            let all = crate::proxy::history::get_ws_connections();
            let own = all.iter().filter(|c| c.host == "127.0.0.1");
            w.sees("closed") && own.filter(|c| c.status == "Active").count() == 0
        });
        assert_eq!(page.get("/after"), 200);
        assert_eq!(site.connections.load(Ordering::SeqCst), 1);
    }
}

#[test]
#[ignore = "a scenario"]
fn browsers_only_hear_of_http2_sockets_if_the_server_takes_them() {
    let site = Site::http2();
    let window = Window::open();
    let page = Http2::open(&window, &site);
    assert_eq!(page.get("/"), 200);
    assert!(!page.takes_sockets());
    assert_eq!(page.get("/after"), 200);
}

#[test]
#[ignore = "a scenario"]
fn a_socket_can_change_the_version_on_its_way() {
    let site = Site::with_http2_sockets();
    let mut window = Window::open();
    let page = Http2::open(&window, &site);
    assert_eq!(page.get("/"), 200);
    assert!(page.has_heard_of_sockets());
    window.go("Intercept");
    window.click("Intercept off");
    let opening = std::thread::spawn(move || (page.socket("/live"), page));
    window.wait_for("Request to 127.0.0.1");
    window.edit("GET /live HTTP/2", "GET /live HTTP/1.1");
    window.click("Forward");
    let (mut socket, page) = opening.join().unwrap();
    socket.hears(WELCOME);
    socket.say("one");
    socket.hears("echo: one");
    let asked = site.wait_for("/live").head;
    assert!(asked.starts_with("GET /live HTTP/1.1"), "{asked}");
    assert!(asked.contains("Sec-WebSocket-Key: "), "{asked}");
    window.click("Intercept on");
    assert_eq!(page.get("/after"), 200);
    window.go("History");
    window.wait_for("/live");
    assert_eq!(window.entry("/live").status_code, 101);
}

#[test]
#[ignore = "a scenario"]
fn the_repeater_reaches_servers_with_http2_only() {
    let site = Site::only_http2();
    let mut window = Window::open();
    window.go("WebSockets");
    window.click("Repeater");
    window.fill(
        "wss://example.com/socket",
        &format!("wss://{}/live", site.host()),
    );
    window.click("Connect");
    window.wait_for("welcome");
    window.click_in_editor("Message");
    window.replace_editor("hello");
    window.click("Send");
    window.wait_for("echo: hello");
    window.click("Disconnect");
    window.must_see(&["Not connected"]);
}
