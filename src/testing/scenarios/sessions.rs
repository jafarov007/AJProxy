//! Staying logged in: from the recorded login to requests that log in again
//! by themselves.

use egui::Key;

use crate::testing::members::Members;
use crate::testing::*;
use crate::ui::kit::icon;

const FORM: &str = "Content-Type: application/x-www-form-urlencoded\r\n";

/// Logs in through the proxy, as a browser would. Returns the token.
fn log_in_with_browser(window: &Window, site: &Site) -> String {
    let form = get(window, site, "/members/login", "");
    let value = between(&form, "value=\"", "\"");
    let visit = between(&form, "visit=", ";");
    let body = format!("user=ada&pw=secret&csrf={}", urlencoding::encode(&value));
    let headers = format!("{FORM}Cookie: visit={visit}\r\n");
    let answer = post(window, site, "/members/login", &headers, &body);
    between(&answer, "\"token\":\"", "\"")
}

fn between(text: &str, start: &str, end: &str) -> String {
    let after = text
        .split_once(start)
        .unwrap_or_else(|| panic!("no {start} in {text}"));
    after.1.split_once(end).unwrap().0.to_string()
}

fn get(window: &Window, site: &Site, path: &str, headers: &str) -> String {
    ask(
        window.port(),
        &format!(
            "GET {} HTTP/1.1\r\nHost: {}\r\n{headers}Connection: close\r\n\r\n",
            site.url(path),
            site.host()
        ),
    )
}

fn post(window: &Window, site: &Site, path: &str, headers: &str, body: &str) -> String {
    ask(window.port(), &format!("POST {} HTTP/1.1\r\nHost: {}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", site.url(path), site.host(), body.len()))
}

fn ask(port: u16, request: &str) -> String {
    use std::io::Write;
    let mut proxy = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    proxy.write_all(request.as_bytes()).unwrap();
    read_rest(proxy)
}

/// Makes a session out of the login in the history.
fn record(window: &mut Window, site: &Site) {
    let token = log_in_with_browser(window, site);
    let bearer = format!("Authorization: Bearer {token}\r\n");
    assert!(get(window, site, "/members/api/orders", &bearer).contains("hello ada"));
    window.go("History");
    window.wait_for("/members/api/orders");
    for method in ["GET", "POST"] {
        window.go("History");
        window.settle();
        let entry = window
            .app
            .history
            .entries
            .iter()
            .find(|e| e.method == method && e.path == "/members/login");
        let id = entry.unwrap().id.to_string();
        let row = window.leftmost(&id);
        window.right_click_at(row);
        window.click("Use to log in");
    }
    window.must_see(&["To log in", "as recorded", "Not logged in yet"]);
}

/// Takes both values by marking them.
fn take_values(window: &mut Window) {
    let answer = window.app.sessions.list[0].steps[0].answer.clone().unwrap();
    window.click("GET");
    window.wait_for("form+");
    window.mark(&between(&answer, "value=\"", "\""));
    window.click("Take value");
    window.wait_for("csrf is used in a later step now");
    window.click("POST");
    let answer = window.app.sessions.list[0].steps[1].answer.clone().unwrap();
    window.wait_for("csrf={{csrf}}");
    window.mark(&between(&answer, "\"token\":\"", "\""));
    window.click("Take value");
    window.wait_for("Requests get token in “Authorization” now");
}

fn logins(site: &Site) -> usize {
    let requests = site.received_at("/members/login");
    requests.iter().filter(|r| r.method() == "POST").count()
}

#[test]
#[ignore = "a scenario"]
fn a_recorded_login_becomes_a_session() {
    let site = Site::http();
    let mut window = Window::open();
    record(&mut window, &site);
    take_values(&mut window);
    window.click("Log in");
    window.wait_for("Logged in");
    window.must_see(&["gives csrf", "gives token", "200"]);
    assert_eq!(logins(&site), 2);

    // A request without any login gets one.
    window.go("Repeater");
    window.click("HTTP");
    window.fill("example.com", "127.0.0.1");
    window.fill("80", &site.port.to_string());
    window.edit("GET / HTTP/1.1", "GET /members/api/x?t={{token}} HTTP/1.1");
    window.must_see(&["Session 1"]);
    window.click("Send");
    window.wait_for("hello ada, this is api/x");
    let sent = site.wait_for("/members/api/x");
    assert!(
        sent.head.contains("Authorization: Bearer T-"),
        "{}",
        sent.head
    );
    assert!(sent.head.contains("sid="), "{}", sent.head);
    assert!(sent.target().starts_with("/members/api/x?t=T-"));

    // The server forgets everybody, and the user does not notice.
    Members::forget(&site.members);
    window.click("Send");
    window.wait_for("logged in again");
    window.must_see(&["hello ada, this is api/x"]);
    assert_eq!(logins(&site), 3);

    // Without the session, exactly what is written is sent.
    window.click("Session 1");
    window.click("Send");
    window.wait_for("who are you?");
    let sent = site.wait_for("/members/api/x");
    assert!(sent.target().ends_with("{{token}}"), "{}", sent.head);
    assert!(!sent.head.contains("Authorization"));

    // Nothing of the login gets into the file for reports.
    let log = std::fs::read_to_string(crate::storage::dir().join("problems.log"));
    let log = log.unwrap_or_default();
    assert!(!log.contains("secret") && !log.contains("T-"), "{log}");
}

#[test]
#[ignore = "a scenario"]
fn sessions_are_there_after_a_restart_and_stay_in_their_project() {
    let site = Site::http();
    let mut window = Window::open();
    record(&mut window, &site);
    take_values(&mut window);
    window.app.close();
    let saved = std::fs::read_to_string(crate::storage::dir().join("workspace.json"));
    assert!(saved.unwrap().contains("Authorization"));
    drop(window);

    let mut window = Window::open();
    window.go("Sessions");
    window.must_see(&["Session 1", "gives token"]);
    window.click("Log in");
    window.wait_for("Logged in");

    let ctx = window.ctx.clone();
    window.app.open_project(&ctx, "other");
    window.settle();
    window.must_see(&["No session yet"]);
    let target = crate::models::Target::from_url(&site.url("")).unwrap();
    assert!(crate::session::for_request(crate::session::Origin::Repeater, &target).is_none());
}

#[test]
#[ignore = "a scenario"]
fn an_attack_logs_in_once_and_goes_on_after_the_end() {
    let site = Site::http();
    let mut window = Window::open();
    record(&mut window, &site);
    take_values(&mut window);
    window.go("Intruder");
    let state = &mut window.app.intruder;
    state.target_url = site.url("");
    state.template.text = "GET /members/api/§1§ HTTP/1.1\r\nHost: x\r\n\r\n".into();
    let lines: Vec<String> = (0..200).map(|i| i.to_string()).collect();
    state.payload_sets = vec![crate::models::PayloadSet {
        payloads_text: lines.join("\n"),
        ..Default::default()
    }];
    state.parallel = 8;
    // Slow enough for the end to come in the middle.
    state.delay_seconds = 0.02;
    window.settle();
    window.click("Start attack");
    window.wait("some answers", |w| w.app.intruder.results.len() > 20);
    Members::forget(&site.members);
    window.wait("the end", |w| w.app.intruder.attack.is_none());
    let results = &window.app.intruder.results;
    assert_eq!(results.len(), 200);
    assert!((1..=200).all(|id| results.find(id).unwrap().status_code == 200));
    // The browser, the first request, and the one after the end.
    assert_eq!(logins(&site), 3);
}

#[test]
#[ignore = "a scenario"]
fn the_browser_stays_logged_in() {
    let site = Site::http();
    let mut window = Window::open();
    record(&mut window, &site);
    take_values(&mut window);
    assert!(get(&window, &site, "/members/a", "").contains("401"));
    window.click("Proxy");
    window.fill("/login", "/members/login");
    window.fill("Please sign in", "Please sign in");
    // One that has no session gets it, and it never sees the end of one.
    for path in ["/members/a", "/members/page", "/members/soft"] {
        Members::forget(&site.members);
        let answer = get(&window, &site, path, "Cookie: lang=en\r\n");
        assert!(answer.contains("hello ada"), "{path}: {answer}");
    }
    let sent = site.wait_for("/members/soft");
    assert!(sent.head.contains("lang=en; "), "{}", sent.head);
    // The history shows what was sent.
    window.wait("the history", |w| {
        w.app
            .history
            .entries
            .iter()
            .any(|e| e.path == "/members/soft")
    });
    let entry = window.app.history.entries.last().unwrap().clone();
    assert!(entry.request_headers.contains("sid="));
    // Text that looks like a value belongs to the page.
    let answer = get(&window, &site, "/echo/{{token}}", "");
    assert!(answer.contains("/echo/{{token}}"), "{answer}");
    // Pages that are longer than what is looked at arrive whole.
    let whole = get(&window, &site, "/big/3", "");
    assert!(whole.len() > 2 << 20, "{}", whole.len());

    // When nobody can log in, the browser goes on as without a session.
    Members::close(&site.members);
    let answer = get(&window, &site, "/members/a", "");
    assert!(answer.contains("401"), "{answer}");
    let before = logins(&site);
    get(&window, &site, "/members/a", "");
    assert_eq!(logins(&site), before);
    window.wait_for("Login failed");
}

#[test]
#[ignore = "a scenario"]
fn a_wrong_login_says_what_is_wrong() {
    let site = Site::http();
    let mut window = Window::open();
    record(&mut window, &site);
    take_values(&mut window);
    window.edit("pw=secret", "pw=wrong");
    window.ctrl(Key::Enter);
    window.wait_for("Login failed");
    window.must_see(&["token was not found", "401", "wrong password"]);
    assert_eq!(logins(&site), 2);
    window.edit("pw=wrong", "pw=secret");
    window.click("Log in");
    window.wait_for("Logged in");
    window.must_not_see(&["was not found"]);
}

#[test]
#[ignore = "a scenario"]
fn fresh_values_come_before_every_request() {
    let site = Site::http();
    let mut window = Window::open();
    record(&mut window, &site);
    take_values(&mut window);
    // The browser changed something, with a value that it asked for.
    let id = site.received_at("/members/api/orders")[0].head.clone();
    let sid = between(&id, "Bearer T-member-", "\r\n");
    let cookie = format!("Cookie: sid={sid}\r\n");
    let once = between(
        &get(&window, &site, "/members/once", &cookie),
        "\"csrf\":\"",
        "\"",
    );
    let body = format!("csrf={once}&name=x");
    let headers = format!("{FORM}{cookie}");
    let answer = post(&window, &site, "/members/change", &headers, &body);
    assert!(answer.contains("changed by ada"), "{answer}");

    window.go("History");
    window.wait("both", |w| w.app.history.entries.len() == 5);
    let entries = window.app.history.entries.clone();
    let row = window.leftmost(&entries[3].id.to_string());
    window.right_click_at(row);
    window.click("Use to log in");
    window.right_click("/members/once");
    window.click("Send before every request");
    window.must_see(&["Before every request"]);
    window.mark(&once);
    window.click("Take value");
    window.wait_for("Requests get csrf2 in “csrf” now");

    window.go("History");
    window.settle();
    let row = window.leftmost(&entries[4].id.to_string());
    window.right_click_at(row);
    window.click("Send to Repeater");
    for round in 1..=3 {
        window.click("Send");
        window.wait("the answer", |w| {
            let sends = &w.app.repeater_tabs[1].sends;
            sends.len() == round && sends[round - 1].answer.is_some()
        });
        window.must_see(&["changed by ada"]);
    }
    assert_eq!(site.received_at("/members/once").len(), 4);
}

#[test]
#[ignore = "a scenario"]
fn a_session_can_be_written_by_hand() {
    let site = Site::http();
    let mut window = Window::open();
    window.go("Sessions");
    window.click("New session");
    window.click_nth("Add", 0);
    window.must_see(&["https://example.com", "GET /login HTTP/1.1"]);
    // Without an address, nothing goes anywhere.
    window.click("Log in");
    window.wait_for("Login failed");
    window.fill("https://example.com", &site.url(""));
    window.click("choose hosts");
    // The one of the login is offered.
    window.must_see(&["Used to log in"]);
    window.click_near(icon::PLUS, "Used to log in");
    window.key(egui::Key::Escape);
    window.edit("GET /login", "GET /members/login");
    window.click("Log in");
    window.wait_for("Logged in");
    window.click_nth("Add", 2);
    window.fill_last("Name", "csrf");
    window.click("Pattern");
    window.click_nth("Header", 0);
    window.fill("Location", "Content-Type");
    window.wait_for("text/html");
    window.click_nth("Add", 1);
    window.must_see(&["Bearer {{csrf}}"]);
    window.fill("Bearer {{csrf}}", "Bearer {{nobody}}");
    window.right_click("Session 1");
    window.click("Delete");
    window.must_see(&["No session yet"]);
}
