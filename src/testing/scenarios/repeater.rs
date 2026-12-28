//! Sending requests again and again with changes.

use egui::Key;

use crate::testing::*;
use crate::ui::kit::icon;

/// Opens Repeater with a request to the site.
fn open(window: &mut Window, site: &Site, request: &str) {
    window.go("Repeater");
    if !site.is_tls {
        window.click("HTTP");
    }
    window.fill("example.com", "127.0.0.1");
    window.fill(
        if site.is_tls { "443" } else { "80" },
        &site.port.to_string(),
    );
    let request = request.replace("{host}", &site.host());
    window.edit("GET / HTTP/1.1", "");
    window.replace_editor(&request);
}

/// Sends the request and waits until it is over.
fn send(window: &mut Window) {
    window.click("Send");
    window.wait("the answer", |w| w.find_all("Send").len() == 1);
}

#[test]
#[ignore = "a scenario"]
fn sending_changing_and_comparing() {
    let site = Site::http();
    let mut window = Window::open();
    open(
        &mut window,
        &site,
        "POST /login HTTP/1.1\r\nHost: {host}\r\nContent-Length: 0\r\n\r\nuser=a&pw=wrong",
    );
    window.click("Send");
    window.wait_for("wrong password");
    let request = site.wait_for("/login");
    // The length is corrected, on the screen as well.
    assert_eq!(request.body, b"user=a&pw=wrong");
    window.must_see(&["Content-Length: 15", "401"]);

    window.edit("pw=wrong", "pw=secret");
    window.ctrl(Key::Enter);
    window.wait_for("welcome back");
    window.must_see(&["was wrong", "compared with send 1"]);
    window.click("Against send 1");
    window.click("Nothing");
    window.must_not_see(&["Against send 1", "was wrong"]);
    window.click("Compare");
    window.click("Send 1");
    window.must_see(&["Against send 1", "was wrong"]);

    // Going back shows the old request, and edits are not lost.
    window.edit("pw=secret", "pw=unsent");
    window.click("/login");
    window.must_see(&["pw=wrong", "wrong password", "not sent yet"]);
    window.click("not sent yet");
    window.must_see(&["pw=unsent"]);
}

#[test]
#[ignore = "a scenario"]
fn every_protocol_works() {
    let site = Site::http2();
    let mut window = Window::open();
    open(
        &mut window,
        &site,
        "GET /echo/x HTTP/1.1\r\nHost: {host}\r\nX-A: 1\r\n\r\n",
    );
    send(&mut window);
    window.must_see(&["HTTP/1.1 200 OK"]);
    window.must_not_see(&["The request failed"]);
    window.click("HTTP/1.1");
    window.click("HTTP/2");
    send(&mut window);
    window.must_see(&["HTTP/2 200", "was HTTP/1.1"]);
    assert_eq!(site.received().len(), 2);

    let target = crate::net::http3::tests::origin();
    window.fill(&site.port.to_string(), &target.port);
    window.click_nth("HTTP/2", 0);
    window.click("HTTP/3");
    send(&mut window);
    window.must_see(&["HTTP/3 207"]);
}

#[test]
#[ignore = "a scenario"]
fn failures_are_shown_and_can_be_cancelled() {
    let site = Site::http();
    let mut window = Window::open();
    open(
        &mut window,
        &site,
        "GET /slow/8000 HTTP/1.1\r\nHost: {host}\r\n\r\n",
    );
    window.click("Send");
    window.must_see(&["Waiting for the response"]);
    window.click("Cancel");
    window.must_see(&["The request failed", "cancelled"]);
    window.fill(&site.port.to_string(), &free_port().to_string());
    window.click("Send");
    window.wait("the error", |w| {
        w.app.repeater_tabs[0].sends.len() == 2 && w.sees("The request failed")
    });
    window.fill("127.0.0.1", "");
    window.click("Send");
    window.settle();
    assert_eq!(
        window.app.repeater_tabs[0].sends.len(),
        2,
        "there is no host to send to"
    );
}

#[test]
#[ignore = "a scenario"]
fn exactly_the_written_bytes_are_sent() {
    let site = Site::http();
    let mut window = Window::open();
    let request = "PoST /a%2F../b?x=<y> HTTP/1.1\r\nhOsT: {host}\r\nX-Twice: 1\r\nx-twice:2\r\nContent-Length: 3\r\n\r\nabcdef";
    open(&mut window, &site, request);
    window.click("Update Content-Length");
    window.click("Send");
    let received = site.wait_for("/a%2F../b");
    assert_eq!(received.body, b"abc", "the wrong length has to stay");
    for part in [
        "PoST /a%2F../b?x=<y> HTTP/1.1",
        "hOsT: ",
        "X-Twice: 1",
        "x-twice:2",
    ] {
        assert!(received.head.contains(part), "{part}: {}", received.head);
    }
}

#[test]
#[ignore = "a scenario"]
fn tabs_can_be_named_moved_and_closed() {
    let mut window = Window::open();
    window.go("Repeater");
    window.click(icon::PLUS);
    window.click(icon::PLUS);
    window.must_see(&["Request 1", "Request 2", "Request 3"]);
    window.right_click("Request 2");
    window.fill_beside("Name", "Login");
    window.key(Key::Enter);
    window.must_not_see(&["Move left"]);
    window.right_click("Login");
    window.click("Move left");
    let names = |w: &Window| {
        w.app
            .repeater_tabs
            .iter()
            .map(|t| t.name.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&window), ["Login", "Request 1", "Request 3"]);
    window.right_click("Login");
    // The other one is above the list of sends.
    window.click_nth("Copy as cURL", 1);
    assert!(window.copied.starts_with("curl "), "{}", window.copied);
    window.right_click("Request 1");
    window.click("Close");
    assert_eq!(names(&window), ["Login", "Request 3"]);
    // A new name is not the one of a tab that is still there.
    window.click(icon::PLUS);
    let mut all = names(&window);
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 3, "{all:?}");
    window.click("Login");
    window.right_click("Login");
    window.click("Copy request");
    assert!(window.copied.starts_with("GET / HTTP/1.1"));
}

#[test]
#[ignore = "a scenario"]
fn the_curl_command_sends_the_same() {
    let site = Site::http();
    let mut window = Window::open();
    open(&mut window, &site, "PUT /echo/it's HTTP/1.1\r\nHost: {host}\r\nX-Quote: \"a\" $HOME\r\nContent-Length: 9\r\n\r\n{\"a\":'b'}");
    window.click("Copy as cURL");
    let output = std::process::Command::new("bash")
        .args(["-c", &window.copied])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}\n{output:?}", window.copied);
    let received = site.wait_for("/echo/it's");
    assert_eq!(received.body, br#"{"a":'b'}"#);
    assert!(received.head.starts_with("PUT /echo/it's HTTP/1.1"));
    assert!(
        received.head.contains("X-Quote: \"a\" $HOME"),
        "{}",
        received.head
    );
}

#[test]
#[ignore = "a scenario"]
fn captured_requests_remember_where_they_come_from() {
    let site = Site::https();
    let mut window = Window::open();
    window.visit(&[site.url("/api/orders/1042")]);
    window.go("History");
    window.click("/api/orders/1042");
    window.click("Repeater");
    // The tab is named after the path, and the target is filled in.
    window.must_see(&["Orders 1042", &site.port.to_string()]);
    send(&mut window);
    window.must_see(&["as captured"]);
    window.must_see(&["\"open\""]);
    window.edit("/api/orders/1042", "/api/orders/1043");
    send(&mut window);
    window.must_see(&["\"1043\""]);
}

/// Two tabs that ask the site for different things.
fn open_two(window: &mut Window, site: &Site) {
    use crate::models::RepeaterTab;
    window.go("Repeater");
    let version = if site.is_tls { "HTTP/2" } else { "HTTP/1.1" };
    let tabs = ["first", "second"].map(|name| {
        let mut tab = RepeaterTab::blank(1);
        tab.name = name.into();
        tab.target_host = "127.0.0.1".into();
        tab.target_port = site.port.to_string();
        tab.is_tls = site.is_tls;
        let head = format!("GET /echo/{name} {version}\r\nHost: {}", site.host());
        tab.draft = crate::net::Draft::new(&head, b"");
        tab
    });
    window.app.repeater_tabs = tabs.into();
    window.app.active_repeater_tab = 0;
    window.settle();
}

fn is_answered(window: &mut Window) -> bool {
    let mut sends = window.app.repeater_tabs.iter().flat_map(|tab| &tab.sends);
    sends.all(|send| send.answer.is_some())
}

#[test]
#[ignore = "a scenario"]
fn tabs_are_sent_at_once_and_get_their_own_answers() {
    for site in [Site::http(), Site::http2()] {
        let mut window = Window::open();
        open_two(&mut window, &site);
        window.must_not_see(&["at once"]);
        for name in ["first", "second"] {
            window.right_click(name);
            window.click("Send at once with others");
        }
        window.app.repeater_tabs[1].copies = "3".into();
        window.settle();
        window.click("Send 4 at once");
        window.wait("all answers", is_answered);
        assert_eq!(site.received().len(), 4);
        for (tab, count) in window.app.repeater_tabs.iter().zip([1, 3]) {
            assert_eq!(tab.sends.len(), count);
            for send in &tab.sends {
                let answer = send.answer.as_ref().unwrap();
                assert!(answer.text.contains(&format!("/echo/{}", tab.name)));
                let packets = if site.is_tls { 1 } else { 4 };
                assert_eq!(answer.spread.unwrap().packets, packets);
            }
        }
        let text = if site.is_tls {
            "4 ends in one packet"
        } else {
            "4 ends within"
        };
        window.must_see(&[text, "one of 4 at once"]);
    }
}

#[test]
#[ignore = "a scenario"]
fn a_group_is_only_sent_when_every_tab_is_ready() {
    let site = Site::http();
    let mut window = Window::open();
    open_two(&mut window, &site);
    for tab in &mut window.app.repeater_tabs {
        tab.in_group = true;
    }
    let refuse = |window: &mut Window, button: &str| {
        window.settle();
        window.click(button);
        window.settle();
        assert!(window
            .app
            .repeater_tabs
            .iter()
            .all(|tab| tab.sends.is_empty()));
    };
    window.app.repeater_tabs[1].copies = "101".into();
    refuse(&mut window, "Send 1 at once");
    window.app.repeater_tabs[1].copies = "1".into();
    window.app.settings.scope.out_of_scope.insert(site.url(""));
    refuse(&mut window, "Send 2 at once");
    assert!(site.received().is_empty());
    window.app.settings.scope.out_of_scope.clear();

    // One that cannot connect keeps all of them back.
    window.app.repeater_tabs[1].target_port = "1".into();
    window.settle();
    window.click("Send 2 at once");
    window.wait("the failure", is_answered);
    window.must_see(&["nothing was sent"]);
    assert!(site.received().is_empty());
}

#[test]
#[ignore = "a scenario"]
fn a_group_is_there_after_a_restart() {
    let site = Site::http();
    let mut window = Window::open();
    open_two(&mut window, &site);
    window.right_click("second");
    window.click("Send at once with others");
    window.app.repeater_tabs[1].copies = "5".into();
    window.app.close();
    drop(window);
    let mut window = Window::open();
    window.go("Repeater");
    window.must_see(&["Send 5 at once"]);
}
