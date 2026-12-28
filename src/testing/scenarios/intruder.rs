//! Attacks: many requests from one template.

use egui::Key;

use crate::net::message::header;
use crate::testing::*;
use crate::ui::dialog::pretended::answer_next;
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
    window.wait("the end of the attack", |w| w.app.intruder.attack.is_none());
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
    window.wait("some answers", |w| w.app.intruder.results.len() >= 5);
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
    window.app.intruder.parallel = 32;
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

/// What the site received in place of `{}` in the path, in any order.
fn sent(site: &Site, before: usize) -> Vec<String> {
    let mut sent: Vec<_> = site.received()[before..]
        .iter()
        .map(|r| r.target().trim_start_matches("/echo/").to_string())
        .collect();
    sent.sort();
    sent
}

#[test]
#[ignore = "a scenario"]
fn payloads_come_from_files_and_numbers() {
    let site = Site::http();
    // Starting creates the folder for the lists.
    let mut window = Window::open();
    let list = crate::storage::dir().join("words");
    std::fs::write(&list, b"one\r\n\r\ntwo\ncaf\xE9\n").unwrap();
    open(
        &mut window,
        &site,
        "GET /echo/§x§-§1§ HTTP/1.1\r\nHost: {host}\r\n\r\n",
        &["a", "0"],
    );
    window.click_nth("Set 1, 1", 1);
    window.click_nth("Set 2, 1", 0);
    window.click("Cluster bomb");

    // Without a file there is nothing to send.
    window.click_nth("Set 1", 0);
    window.click("List");
    window.click("File");
    window.must_see(&["No file chosen", "Set 1, no file"]);
    window.click("Start attack");
    window.must_see(&["Set 1: Choose a file first"]);
    // Closing the dialog changes nothing.
    answer_next(None);
    window.click("Choose file");
    window.must_see(&["No file chosen"]);
    answer_next(Some(vec![list.clone()]));
    window.click("Choose file");
    window.wait_for("Set 1, 3");
    window.must_see(&["words", "3 lines, 16 B", "two", "café"]);

    window.click("Set 2");
    window.click("List");
    window.click("Numbers");
    window.must_see(&["Set 2, not usable", "Write 001 to keep the zeros in front."]);
    window.fill_beside("From", "08");
    window.fill_beside("To", "x");
    window.must_see(&["Enter a whole number to end at"]);
    window.click("Start attack");
    window.must_see(&["Set 2: Enter a whole number to end at"]);
    window.fill_beside("To", "10");
    window.must_see(&["Set 2, 3", "3 numbers", "08", "09"]);
    window.fill_beside("Step", "2");
    window.must_see(&["Set 2, 2", "2 numbers"]);

    run(&mut window, 6);
    let expected = [
        "caf%C3%A9-08",
        "caf%C3%A9-10",
        "one-08",
        "one-10",
        "two-08",
        "two-10",
    ];
    assert_eq!(sent(&site, 0), expected);
    // Every answer still belongs to its request.
    window.fill("Payload or size", "two");
    window.click_nth("two", 2);
    window.click_nth("Request", 0);
    window.must_see(&["GET /echo/two-08 HTTP/1.1"]);
    window.click_nth(icon::X, 1);

    // The list is read again when somebody changed it.
    std::fs::write(&list, "new\n").unwrap();
    let before = site.received().len();
    run(&mut window, 2);
    assert_eq!(sent(&site, before), ["new-08", "new-10"]);

    // Only the path is saved, and a list that is gone does no harm.
    window.app.close();
    let saved = std::fs::read_to_string(crate::storage::dir().join("workspace.json")).unwrap();
    assert!(saved.contains("words") && !saved.contains("new\\n"));
    drop(window);
    std::fs::remove_file(&list).unwrap();
    let mut window = Window::open();
    window.go("Intruder");
    window.click("Set 1");
    window.wait_for("The file cannot be read");
    window.click("Start attack");
    // It is read again for this, in the background.
    window.wait_for("Set 1: The file cannot be read");
    std::fs::write(&list, "back\n").unwrap();
    let before = site.received().len();
    window.click("Start attack");
    window.wait("the attack", |w| !w.app.intruder.results.is_empty());
    window.wait("its end", |w| w.app.intruder.attack.is_none());
    assert_eq!(sent(&site, before), ["back-08", "back-10"]);
}

#[test]
#[ignore = "a scenario"]
fn huge_lists_do_not_stop_the_window() {
    let site = Site::http();
    // Starting creates the folder for the lists.
    let mut window = Window::open();
    let list = crate::storage::dir().join("huge.txt");
    let text: String = (0..1_000_000).map(|i| format!("word{i}\n")).collect();
    std::fs::write(&list, text).unwrap();
    open(
        &mut window,
        &site,
        "GET /echo/§x§ HTTP/1.1\r\nHost: {host}\r\n\r\n",
        &["a"],
    );
    window.click("List");
    window.click("File");
    answer_next(Some(vec![list]));
    window.click("Choose file");
    // Reading it goes on in the background.
    window.wait_for("1,000,000 lines, 10.");
    window.app.intruder.parallel = 32;
    window.click("Start attack");
    window.wait("many answers", |w| w.app.intruder.results.len() > 20_000);
    window.must_see(&["of 1,000,000"]);
    window.click("Stop");
    window.fill("Payload or size", "word19999");
    window.wait("the search", |w| w.app.intruder.view.shown.len() == 1);
    window.click_nth("word19999", 1);
    window.must_see(&["GET /echo/word19999"]);
    let slowest = (0..20)
        .map(|_| {
            let started = std::time::Instant::now();
            window.frame(vec![]);
            started.elapsed()
        })
        .max()
        .unwrap();
    assert!(
        slowest < at_most(std::time::Duration::from_millis(400)),
        "a frame took {slowest:?}"
    );
}

#[test]
#[ignore = "a scenario"]
fn payloads_can_be_changed_before_they_are_sent() {
    let site = Site::http();
    let mut window = Window::open();
    open(
        &mut window,
        &site,
        "GET /echo/§x§ HTTP/1.1\r\nHost: {host}\r\nAuthorization: Basic §x§\r\n\r\n",
        &["secret\nPa?ss"],
    );
    window.click("Battering ram");
    let add = |window: &mut Window, step: &str| {
        window.click("Add step");
        window.click(step);
    };
    add(&mut window, "Text before");
    window.fill("admin:", "admin:");
    window.must_see(&["secret is sent as admin:secret"]);
    add(&mut window, "Base64 encode");
    window.must_see(&["Before", "Base64", "secret is sent as YWRtaW46c2VjcmV0"]);
    run(&mut window, 2);
    // The list shows what was typed, the request what was made of it.
    window.must_see(&["Pa?ss"]);
    let headers: Vec<_> = site
        .received()
        .iter()
        .map(|r| {
            (
                r.target().to_string(),
                header(&r.head, "authorization").unwrap().to_string(),
            )
        })
        .collect();
    let expected = [
        ("/echo/YWRtaW46c2VjcmV0", "Basic YWRtaW46c2VjcmV0"),
        ("/echo/YWRtaW46UGE/c3M%3D", "Basic YWRtaW46UGE/c3M="),
    ];
    for (path, value) in expected {
        assert!(
            headers.iter().any(|(p, v)| p == path && v == value),
            "{path} is not in {headers:?}"
        );
    }
    // Without the first step, only the second one is left.
    window.click_near(icon::X, "Before");
    window.must_not_see(&["Before"]);
    window.must_see(&["secret is sent as c2VjcmV0"]);
    add(&mut window, "MD5 hash");
    add(&mut window, "Uppercase");
    window.must_see(&["secret is sent as 9E9962D184AC052CD8CC4BAC9633C848"]);
    // Steps are saved with the tabs.
    window.app.close();
    drop(window);
    let mut window = Window::open();
    window.go("Intruder");
    window.must_see(&["Uppercase", "is sent as 9E9962D184"]);
}

#[test]
#[ignore = "a scenario"]
fn parts_of_the_answers_get_columns() {
    let site = Site::http();
    let mut window = Window::open();
    let template = "GET /api/orders/§x§ HTTP/1.1\r\nHost: {host}\r\n\r\n";
    open(&mut window, &site, template, &["10\n9\n100"]);
    run(&mut window, 3);
    window.click_at(window.topmost("9"));
    window.click("Take value");
    window.must_see(&["Mark a value in the response first"]);

    // A marked value becomes a rule, which also works for the other answers.
    window.mark("129.95");
    window.click("Take value");
    window.must_see(&["total is a column now", "Values, 1"]);
    assert_eq!(window.column("total"), ["129.95"; 3]);
    // Marking only a part of a value makes a pattern of it.
    window.mark("pen");
    window.click("Take value");
    window.must_see(&["Values, 2"]);
    window.click(icon::X);
    assert_eq!(window.column("status"), ["pen"; 3]);

    // Rules can be written, and mistakes in them do no harm.
    window.click("Values, 2");
    window.click_nth(icon::X, 1);
    window.must_see(&["Values, 1"]);
    window.click("Add value");
    window.fill("Name", "order");
    window.fill("id=(\\d+)", "(");
    window.fill("(", "\"id\":\"(\\d+)");
    window.key(Key::Escape);
    let mut ids = window.column("order");
    ids.sort();
    assert_eq!(ids, ["10", "100", "9"]);
    window.click("order");
    assert_eq!(window.column("order"), ["9", "10", "100"], "by number");
    window.click(icon::COPY);
    let copied = window.copied.clone();
    assert!(
        copied.starts_with(
            "#\tPosition 1\ttotal\torder\tStatus\tSize\tMilliseconds\n2\t9\t129.95\t9\t200\t"
        ),
        "{copied}"
    );

    // The next attack has them from the start, and so has the next session.
    run(&mut window, 3);
    assert_eq!(window.column("total"), ["129.95"; 3]);
    window.app.close();
    drop(window);
    let mut window = Window::open();
    window.go("Intruder");
    window.must_see(&["Values, 2"]);
}
