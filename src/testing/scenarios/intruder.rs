//! Attacks: many requests from one template.

use egui::Key;

use crate::testing::*;
use crate::ui::kit::{icon, icon_fill};

/// The list is at the bottom left.
fn click_in_payloads(window: &mut Window) {
    window.click_at(egui::pos2(300.0, 850.0));
}

/// Opens Intruder with a template and a list for every position.
fn open(window: &mut Window, site: &Site, template: &str, sets: &[&str]) {
    window.go("Intruder");
    window.fill("https://example.com", &site.url(""));
    window.edit("POST /login HTTP/1.1", "");
    window.replace_editor(&template.replace("{host}", &site.host()));
    for set in sets {
        window.click("New set");
        click_in_payloads(window);
        window.replace_editor(set);
        // Leaves the editor.
        window.click("Request template");
    }
}

fn run(window: &mut Window, count: usize) {
    window.click("Start attack");
    window.wait("the end of the attack", |w| {
        w.app.bruteforce_state.attack.is_none()
    });
    let count = crate::ui::kit::thousands(count);
    window.must_see(&[&format!("{count} of {count}")]);
}

const LOGIN: &str = "POST /login HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/x-www-form-urlencoded\r\n\r\nuser=§bob§&pw=§x§";

#[test]
#[ignore = "a scenario"]
fn the_right_password_stands_out() {
    let site = Site::http();
    let mut window = Window::open();
    let template = LOGIN.replace("§bob§", "bob");
    open(
        &mut window,
        &site,
        &template,
        &["wrong\n1234\nsecret\nletmein"],
    );
    run(&mut window, 4);
    let mut bodies: Vec<_> = site
        .received()
        .iter()
        .map(|r| String::from_utf8(r.body.clone()).unwrap())
        .collect();
    bodies.sort();
    assert_eq!(
        bodies,
        [
            "user=bob&pw=1234",
            "user=bob&pw=letmein",
            "user=bob&pw=secret",
            "user=bob&pw=wrong"
        ]
    );
    // The odd answer comes first.
    let first = window.column("#")[0].clone();
    assert_eq!(first, "3", "the odd answer comes first");
    window.click_nth("secret", 0);
    window.must_see(&["welcome back"]);
    window.click_nth("Request", 0);
    window.must_see(&["user=bob&pw=secret"]);
    window.click(icon::X);
    window.fill("200,3xx", "200");
    assert_eq!(window.column("#"), ["3"]);
    window.click_near("200", "Hide");
    window.ctrl(Key::A);
    window.key(Key::Backspace);
    window.fill("404,5xx", "200");
    assert_eq!(window.column("#").len(), 3);
}

#[test]
#[ignore = "a scenario"]
fn every_kind_of_attack_combines_as_it_should() {
    let site = Site::http();
    let mut window = Window::open();
    open(&mut window, &site, LOGIN, &["a\nb", "1\n2\n3"]);
    // Both positions use the first list until another one is chosen.
    window.click_nth("Set 1, 2", 1);
    window.click_nth("Set 2, 3", 0);
    let mut attack = |kind: &str, expected: &[&str]| {
        let before = site.received().len();
        window.click(kind);
        run(&mut window, expected.len());
        let mut sent: Vec<_> = site.received()[before..]
            .iter()
            .map(|r| {
                String::from_utf8(r.body.clone())
                    .unwrap()
                    .replace("user=", "")
                    .replace("&pw=", " ")
            })
            .collect();
        sent.sort();
        assert_eq!(sent, expected, "{kind}");
    };
    attack("Sniper", &["a x", "b x", "bob 1", "bob 2", "bob 3"]);
    attack("Battering ram", &["a a", "b b"]);
    attack("Pitchfork", &["a 1", "b 2"]);
    attack("Cluster bomb", &["a 1", "a 2", "a 3", "b 1", "b 2", "b 3"]);
}

#[test]
#[ignore = "a scenario"]
fn attacks_can_be_stopped_and_mistakes_are_explained() {
    let site = Site::http();
    let mut window = Window::open();
    open(
        &mut window,
        &site,
        "GET /slow/§100§ HTTP/1.1\r\nHost: {host}\r\n\r\n",
        &[],
    );
    window.click("Start attack");
    window.must_see(&[
        "Add payloads for the marked positions first",
        icon_fill::WARNING,
    ]);
    window.click_nth("Clear", 0);
    window.must_not_see(&["§100§"]);
    window.click("Start attack");
    window.must_see(&["Mark at least one position in the request first"]);

    window.edit("/slow/100", "/slow/§300§");
    window.click("New set");
    click_in_payloads(&mut window);
    window.replace_editor(&"300\n".repeat(200));
    window.click("Request template");
    window.fill(&site.url(""), "not a target");
    window.click("Start attack");
    window.must_see(&["Enter a target such as https://example.com"]);
    window.fill("not a target", &site.url(""));
    window.click("Start attack");
    window.wait("some answers", |w| {
        w.app.bruteforce_state.results.len() >= 5
    });
    window.click("Stop");
    window.must_see(&["Start attack"]);
    let sent = site.received().len();
    std::thread::sleep(std::time::Duration::from_millis(700));
    assert!(
        site.received().len() <= sent + 5,
        "requests on the way may still arrive, but no new ones"
    );
}

#[test]
#[ignore = "a scenario"]
fn positions_can_be_marked_and_results_used() {
    let site = Site::http();
    let mut window = Window::open();
    let template = "GET /echo/x?id=1&sort=up HTTP/1.1\r\nHost: {host}\r\nCookie: a=b\r\n\r\n";
    open(&mut window, &site, template, &["a b&c"]);
    window.click("Auto §");
    window.must_see(&["id=§1§&sort=§up§"]);
    window.click_nth("Clear", 0);
    window.must_not_see(&["§1§"]);
    window.edit("id=1", "id=§1§");
    run(&mut window, 1);
    // What has a meaning in addresses is encoded.
    assert!(
        site.received()[0]
            .target()
            .starts_with("/echo/x?id=a%20b%26c&sort=up"),
        "{}",
        site.received()[0].head
    );
    window.click("URL-encode in URLs and forms");
    // A click on the list turns it into an editor.
    window.click_at(window.leftmost("a b&c"));
    window.replace_editor("plain");
    window.click("Request template");
    run(&mut window, 1);
    assert!(site.received()[1].target().contains("id=plain&"));
    window.click_nth("plain", 0);
    window.click("Repeater");
    window.must_see(&["Update Content-Length", "id=plain&sort=up"]);
    window.key(Key::Escape);
}

#[test]
#[ignore = "a scenario"]
fn many_requests_run_at_once() {
    let site = Site::http();
    let mut window = Window::open();
    let list: String = (0..3000).map(|i| format!("{i}\n")).collect();
    open(
        &mut window,
        &site,
        "GET /api/orders/§1§ HTTP/1.1\r\nHost: {host}\r\n\r\n",
        &[&list],
    );
    window.app.bruteforce_state.parallel = 32;
    run(&mut window, 3000);
    let mut ids: Vec<u32> = site
        .received()
        .iter()
        .map(|r| r.target().rsplit('/').next().unwrap().parse().unwrap())
        .collect();
    ids.sort_unstable();
    assert_eq!(ids, (0..3000).collect::<Vec<_>>(), "each one exactly once");
    // Groups can be hidden, and the list can be searched and sorted.
    window.fill("Payload or size", "2999");
    window.click_nth("2999", 1);
    window.must_see(&["\"id\": \"2999\""]);
    window.click_nth(icon::X, 1);
    window.must_not_see(&["\"id\": \"2999\""]);
}
