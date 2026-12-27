//! Finding out who gets what does not belong to them.

use crate::extract::{Place, Rule};
use crate::models::Target;
use crate::net::Draft;
use crate::session::{Put, Session, Spot, Step};
use crate::testing::*;

fn session(site: &Site, id: u32, user: &str) -> Session {
    let step = |text: String, rules: Vec<Rule>| {
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        let draft = Draft::new(head, body.as_bytes());
        Step {
            rules,
            ..Step::new(Target::from_url(&site.url("")).unwrap(), draft, None)
        }
    };
    let csrf = Rule {
        name: "csrf".into(),
        place: Place::Pattern,
        what: "value=\"([^\"]+)".into(),
    };
    Session {
        id,
        name: user.into(),
        hosts: site.host(),
        steps: vec![
            step("GET /members/login HTTP/1.1\r\nHost: x\r\n\r\n".into(), vec![csrf]),
            step(
                format!("POST /members/login HTTP/1.1\r\nHost: x\r\nContent-Type: application/x-www-form-urlencoded\r\n\r\nuser={user}&pw=secret&csrf={{{{csrf}}}}"),
                vec![],
            ),
        ],
        ..Default::default()
    }
}

/// Ada looks around, with a session of the browser.
fn browse(window: &mut Window, site: &Site) {
    let live = crate::session::Live::new(session(site, 9, "ada"));
    live.log_in_now().unwrap();
    let cookie = site.received_at("/members/login").len() as u32;
    // The number of the login is that of the session.
    let ask = |method: &str, path: &str| {
        use std::io::Write;
        let mut proxy = std::net::TcpStream::connect(("127.0.0.1", window.port())).unwrap();
        let request = format!(
            "{method} {} HTTP/1.1\r\nHost: {}\r\nCookie: sid={cookie}\r\nConnection: close\r\n\r\n",
            site.url(path),
            site.host()
        );
        proxy.write_all(request.as_bytes()).unwrap();
        read_rest(proxy)
    };
    for path in [
        "news",
        "orders/1041",
        "orders/1042",
        "invoices/7",
        "profile",
    ] {
        let answer = ask("GET", &format!("/members/{path}"));
        assert!(answer.contains("200 OK"), "{path}: {answer}");
    }
    assert!(ask("GET", "/members/logout").contains("200"));
    assert!(ask("DELETE", "/members/orders/1042").contains("200"));
    window.wait("the history", |w| w.app.history.entries.len() == 7);
}

/// What the table says about a path.
fn verdicts(window: &Window, path: &str) -> Vec<String> {
    let state = &window.app.access;
    let case = state.cases.iter().find(|case| case.path() == path).unwrap();
    let row = &state.rows[&case.id];
    let words = row.answers[1..].iter().map(|answer| match &answer.verdict {
        None => "nothing".to_string(),
        Some(verdict) => format!("{verdict:?}"),
    });
    words.collect()
}

fn run(window: &mut Window) {
    window.click("Start test");
    window.wait("the end of the test", |w| {
        w.app.access.run.is_none() && !w.app.access.rows.is_empty()
    });
}

#[test]
#[ignore = "a scenario"]
fn answers_for_others_are_found() {
    let site = Site::http();
    let mut window = Window::open();
    window.app.sessions.list = vec![session(&site, 1, "ada"), session(&site, 2, "bob")];
    browse(&mut window, &site);
    window.go("Sessions");
    window.click("Access test");
    window.must_see(&["No request to test"]);
    window.click("Add");
    window.click("One for every path in History");
    window.wait_for("6 requests added");
    // What could change something waits.
    window.must_see(&["2 requests may change something and wait for you"]);
    let before = site.received().len();
    run(&mut window);
    assert_eq!(site.received_at("/members/logout").len(), 1);
    let orders = site.received_at("/members/orders/1042");
    assert_eq!(orders.iter().filter(|r| r.method() == "DELETE").count(), 1);

    assert_eq!(
        verdicts(&window, "/members/orders/1042"),
        ["Same", "Refused"]
    );
    assert_eq!(
        verdicts(&window, "/members/invoices/7"),
        ["Refused", "Refused"]
    );
    assert_eq!(verdicts(&window, "/members/news"), ["Same", "Same"]);
    let profile = verdicts(&window, "/members/profile");
    assert!(profile[0].starts_with("Different"), "{profile:?}");
    window.must_see(&[
        "1 request gives others the same answer",
        "open to all",
        "refused",
        "same",
        "No session",
    ]);
    // Four requests, twice for the owner and once for each of the others,
    // and the logins of both.
    assert_eq!(site.received().len() - before, 4 * 4 + 2 * 2);
    // Nobody was sent with the cookie of the recording.
    let sent = &site.received()[before..];
    let anonymous = sent.iter().filter(|r| !r.head.contains("sid="));
    assert_eq!(anonymous.count(), 4 + 4);

    // The answers can be looked at side by side.
    window.click("same");
    window.must_see(&["Main Street 5", "was "]);
    window.click("Only these");
    window.must_not_see(&["/members/invoices/7"]);
    window.right_click("/members/orders/1042");
    window.click("Send to Repeater");
    window.must_see(&["Update Content-Length", "/members/orders/1042"]);
}

#[test]
#[ignore = "a scenario"]
fn changing_requests_are_sent_when_chosen_and_never_by_the_owner() {
    let site = Site::http();
    let mut window = Window::open();
    window.app.sessions.list = vec![session(&site, 1, "ada"), session(&site, 2, "bob")];
    browse(&mut window, &site);
    window.go("History");
    window.right_click("DELETE");
    window.click("Test who can see it");
    window.must_see(&["1 request may change something and wait for you"]);
    window.click("Start test");
    window.settle();
    assert!(window.app.access.run.is_none(), "nothing is ticked");
    assert_eq!(site.received_at("/members/orders/1042").len(), 2);

    window.app.access.cases[0].is_on = true;
    run(&mut window);
    let sent = site.received_at("/members/orders/1042");
    // Bob and nobody. What Ada got is known from the recording.
    assert_eq!(sent.len(), 4);
    assert_eq!(
        verdicts(&window, "/members/orders/1042"),
        ["Same", "Refused"]
    );
    window.click("same");
    window.must_see(&["as recorded"]);
}

#[test]
#[ignore = "a scenario"]
fn other_servers_get_nothing() {
    let site = Site::http();
    let other = Site::http();
    let mut window = Window::open();
    let fixed = Session {
        id: 2,
        name: "key".into(),
        hosts: site.host(),
        puts: vec![Put {
            spot: Spot::Header,
            name: "X-Key".into(),
            value: "of bob".into(),
        }],
        ..Default::default()
    };
    window.app.sessions.list = vec![session(&site, 1, "ada"), fixed];
    window.visit(&[site.url("/echo/a"), site.url("/json"), other.url("/json")]);
    let count = other.received().len();
    window.go("Sessions");
    window.click("Access test");
    window.click("Add");
    window.click("One for every path in History");
    window.wait_for("2 requests added");
    // Added by hand, it still does not get the values.
    window.go("History");
    let row = window.leftmost("3");
    window.right_click_at(row);
    window.click("Test who can see it");
    run(&mut window);
    assert_eq!(other.received().len(), count);
    window.must_see(&["is not for this host"]);
    // A session can be nothing but a header.
    let keys = site.received_at("/echo/a");
    assert_eq!(
        keys.iter()
            .filter(|r| r.head.contains("X-Key: of bob"))
            .count(),
        1
    );

    let count = site.received().len();
    window.app.settings.scope.out_of_scope.insert(site.url(""));
    run(&mut window);
    assert_eq!(site.received().len(), count);
    window.must_see(&["not sent, out of scope"]);
}

#[test]
#[ignore = "a scenario"]
fn the_list_is_there_after_a_restart() {
    let site = Site::http();
    let mut window = Window::open();
    window.app.sessions.list = vec![session(&site, 1, "ada"), session(&site, 2, "bob")];
    browse(&mut window, &site);
    window.go("Sessions");
    window.click("Access test");
    window.click("Add");
    window.click("One for every path in History");
    window.click("2 others");
    window.click("No session");
    window.key(egui::Key::Escape);
    window.app.close();
    drop(window);
    let mut window = Window::open();
    window.go("Sessions");
    window.click("Access test");
    window.must_see(&["/members/invoices/7", "one other"]);
    run(&mut window);
    assert_eq!(verdicts(&window, "/members/orders/1042"), ["Same"]);
}
