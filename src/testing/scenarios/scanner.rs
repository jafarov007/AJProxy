//! The scanner, which reads what comes by.

use crate::scanner::Issue;
use crate::testing::*;
use crate::ui::kit::icon;

fn issue(window: &Window, title: &str) -> Option<Issue> {
    let list = &window.app.scanner.issues.list;
    list.iter().find(|issue| issue.title == title).cloned()
}

fn wait_for_issue(window: &mut Window, title: &str, count: usize) {
    window.wait(title, |w| issue(w, title).is_some_and(|i| i.count == count));
}

#[test]
#[ignore = "a scenario"]
fn known_problems_are_found_without_sending_anything() {
    let (site, tidy) = (Site::http(), Site::http());
    let mut window = Window::open();
    window.go("Scanner");
    window.must_see(&["No findings", "Nothing selected"]);
    window.visit(&[
        site.url("/careless/one?q=%3Cb%3Eshoes"),
        site.url("/careless/two"),
        tidy.url("/json"),
    ]);
    wait_for_issue(&mut window, "Server names its version", 2);
    window.settle();
    window.must_see(&[
        "AWS access key: AKIAIOSFODNN7EXAMPLE",
        "Input comes back without escaping: q",
        "Cookie without HttpOnly: sid",
        "No Content-Security-Policy",
        "2 times",
        "once",
    ]);
    // The worst is first, and the same is there once.
    let list = window.app.scanner.issues.list.clone();
    assert_eq!(list[0].severity, "high");
    let keys: std::collections::BTreeSet<_> = list.iter().map(|issue| &issue.key).collect();
    assert_eq!(keys.len(), list.len());
    assert!(list.iter().all(|issue| !issue.url.contains(&tidy.host())));

    window.click("AWS access key: AKIAIOSFODNN7EXAMPLE");
    window.must_see(&[
        "Why it matters",
        "What helps",
        "In the response",
        "high, in 2 messages",
    ]);
    assert!(window.read().contains("var key = \"AKIAIOSFODNN7EXAMPLE\""));
    window.click("Copy");
    assert!(window.copied.starts_with("## AWS access key\n"));
    window.click("Copy report");
    assert_eq!(window.copied.matches("\n## ").count(), list.len());

    window.fill("Search findings", "cookie");
    window.must_not_see(&["No Content-Security-Policy"]);
    window.must_see(&["Cookie without SameSite: sid"]);
    window.click("All severities");
    window.click("Only info, 1");
    window.must_not_see(&["Cookie without HttpOnly: sid"]);
    window.click("Only info");
    window.click("All severities");
    window.click(icon::X);

    window.click("Input comes back without escaping: q");
    window.click_nth("Repeater", 0);
    window.must_see(&["Update Content-Length", "q=%3Cb%3Eshoes"]);
    window.go("Scanner");
    window.click_nth("History", 0);
    window.must_see(&["HTTP history", "/careless/one"]);
    window.go("Dashboard");
    window.must_see(&["AWS access key"]);
    // All of this without one more request.
    assert_eq!(site.received().len(), 2);
    assert_eq!(tidy.received().len(), 1);
}

#[test]
#[ignore = "a scenario"]
fn what_nobody_wants_to_see_stays_away() {
    let (site, other) = (Site::http(), Site::http());
    let mut window = Window::open();
    window.visit(&[site.url("/careless/one"), other.url("/careless/one")]);
    wait_for_issue(&mut window, "Server names its version", 1);
    window.wait("both", |w| {
        let list = &w.app.scanner.issues.list;
        list.iter().filter(|i| i.title == "AWS access key").count() == 2
    });
    // Out of scope.
    let target = crate::models::Target::from_url(&other.url("/")).unwrap();
    window.app.settings.scope.set(&target, false);
    window.go("Scanner");
    window.must_see(&["AWS access key: AKIAIOSFODNN7EXAMPLE"]);
    let is_other = |issue: &Issue| issue.url.starts_with(&other.url(""));
    assert!(!window.app.scanner.issues.list.iter().any(is_other));
    let count = window.app.scanner.issues.out_of_scope;
    window.must_see(&[&format!("{count} more on hosts that are out of scope")]);

    // Hidden in this project.
    window.right_click("AWS access key: AKIAIOSFODNN7EXAMPLE");
    window.click("Hide");
    window.must_not_see(&["AWS access key: AKIAIOSFODNN7EXAMPLE"]);
    window.click(icon::EYE_SLASH);
    window.must_see(&["AWS access key: AKIAIOSFODNN7EXAMPLE"]);
    window.click_nth(icon::EYE_SLASH, 0);
    window.must_not_see(&["AWS access key: AKIAIOSFODNN7EXAMPLE"]);

    // Never looked for, and again.
    window.right_click("Page can be framed");
    window.click("Never look for this");
    window.must_not_see(&["Page can be framed"]);
    window.click("Checks: 1 off");
    window.click("Turn all on");
    window.key(egui::Key::Escape);
    window.must_see(&["Page can be framed"]);

    // Both stay after a restart, and old traffic is read again.
    window.right_click("Page can be framed");
    window.click("Never look for this");
    window.app.close();
    crate::scanner::restart();
    let mut window = Window::open();
    window.go("Scanner");
    window.wait_for("Server names its version: Server: nginx/1.18.0");
    window.must_not_see(&["Page can be framed", "AWS access key: AKIAIOSFODNN7EXAMPLE"]);

    // Findings go with the traffic that they are about.
    window.go("History");
    window.click("Clear");
    window.click("Clear history");
    window.go("Scanner");
    window.wait_for("No findings");
    window.visit(&[site.url("/careless/three")]);
    window.wait_for("Server names its version: Server: nginx/1.18.0");
}
