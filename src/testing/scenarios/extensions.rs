//! Extensions: scripts that see and change the traffic.

use crate::testing::*;
use crate::ui::kit::icon;

/// Turns the switch in the row of an extension.
fn switch(window: &mut Window, name: &str) {
    let row = window.topmost(name);
    let x = window.leftmost("On").x;
    window.click_at(egui::pos2(x, row.y));
}

/// Writes a script and turns it on.
fn write(window: &mut Window, script: &str) {
    window.go("Extensions");
    window.click("New extension");
    window.must_see(&["My extension"]);
    window.edit("fn on_request(request) {", "");
    window.replace_editor(script);
    window.click("Save");
}

#[test]
#[ignore = "a scenario"]
fn own_scripts_change_the_traffic() {
    let site = Site::https();
    let mut window = Window::open();
    write(
        &mut window,
        r#"// name: Changes both
fn on_request(request) {
    request.set_header("X-Added", "by script");
    if request.method == "POST" { request.body = request.body + "&more=1"; }
}
fn on_response(request, response) {
    response.body = response.body.replace_all("paid", "changed");
    log("saw " + request.path);
}
"#,
    );
    window.must_see(&["Changes both", "Changes traffic"]);
    // It is off until somebody turns it on.
    assert!(window.curl(&[&site.url("/json")]).text().contains("paid"));
    switch(&mut window, "Changes both");
    let answer = window.curl(&[&site.url("/json?2")]);
    assert_eq!(answer.status, 200, "{answer:?}");
    let answer = window.curl(&[&site.url("/json")]);
    assert!(answer.text().contains("\"changed\""), "{answer:?}");
    assert_eq!(
        answer.header("content-length"),
        Some(answer.body.len().to_string().as_str())
    );
    window.curl(&["-d", "a=1", &site.url("/form")]);
    let request = site.wait_for("/form");
    assert_eq!(request.body, b"a=1&more=1");
    assert!(
        request.head.contains("X-Added: by script"),
        "{}",
        request.head
    );
    window.click_nth("Log", 0);
    window.must_see(&["saw /form"]);
    // Off again.
    switch(&mut window, "Changes both");
    assert!(window.curl(&[&site.url("/json")]).text().contains("paid"));
}

#[test]
#[ignore = "a scenario"]
fn findings_lead_to_their_requests() {
    let site = Site::http();
    let mut window = Window::open();
    window.go("Extensions");
    switch(&mut window, "Secrets in responses");
    switch(&mut window, "Security headers");
    let key = "AKIAIOSFODNN7EXAMPLE";
    window.curl(&["-d", key, &site.url("/echo/leak")]);
    window.curl(&[&site.url("/")]);
    window.wait_for("AWS access key");
    window.must_see(&["high", "once"]);
    window.click("All severities");
    window.wait("the counts", |w| w.sees("Only high, 1"));
    window.click("Only high, 1");
    window.must_see(&["Only high", "AWS access key"]);
    window.right_click("AWS access key");
    window.click("Copy what was found");
    assert_eq!(window.copied, key);
    window.click("AWS access key");
    window.must_see(&["HTTP history", "Request", key]);
    window.go("Dashboard");
    window.must_see(&["AWS access key"]);
    window.go("Extensions");
    window.click("Clear");
    window.must_see(&["No findings"]);
}

#[test]
#[ignore = "a scenario"]
fn mistakes_do_not_stop_the_traffic() {
    let site = Site::http();
    let mut window = Window::open();
    write(&mut window, "fn on_request(request) { this is wrong");
    // It cannot be turned on, and says why.
    window.must_see(&["line 1"]);
    switch(&mut window, "extension-1");
    assert_eq!(window.curl(&[&site.url("/")]).status, 200);

    window.edit("this is wrong", "x");
    window.replace_editor("fn on_request(request) { let x = 1 / 0; }");
    window.click("Save");
    switch(&mut window, "extension-1");
    assert_eq!(window.curl(&[&site.url("/")]).status, 200);
    window.wait_for("ivision by zero");

    // One that never ends is stopped.
    window.edit("let x = 1 / 0;", "x");
    window.replace_editor("fn on_request(request) { loop { } }");
    window.click("Save");
    let answer = window.curl(&["--max-time", "30", &site.url("/after-loop")]);
    assert_eq!(answer.status, 200, "{answer:?}");
}

#[test]
#[ignore = "a scenario"]
fn edits_are_not_lost_by_accident() {
    let mut window = Window::open();
    write(&mut window, "// name: Mine\nfn on_request(request) { }");
    window.edit("on_request(request) { }", "on_request(request) { 1; }");
    window.click("Secrets in responses");
    window.must_see(&["Save or undo your changes first"]);
    window.click("Undo");
    window.must_not_see(&["1; }"]);
    window.click("Secrets in responses");
    window.must_see(&["Edit a copy", "AWS access key"]);
    window.click("Edit a copy");
    // The copy is selected and in view, however long the list is.
    for number in 1..5 {
        window.click("New extension");
        window.must_see(&["My extension"]);
        assert_eq!(
            window.app.extensions.selected.as_deref(),
            Some(format!("extension-{}", number + 1).as_str())
        );
        let row = window.find_all(&(4 + number).to_string());
        assert!(
            row.iter().any(|row| row.bottom() < 290.0),
            "the new one is not in view"
        );
    }
    window.scroll(egui::pos2(400.0, 200.0), -40.0);
    window.click("Secrets in responses");
    window.click("Edit a copy");
    window.must_see(&["Save", "5"]);
    assert_eq!(window.find_all("Secrets in responses").len(), 3);
    let folder = crate::storage::dir().join("extensions");
    assert!(folder.join("secrets-1.rhai").exists());
    // Files that are changed elsewhere are read again.
    std::fs::write(
        folder.join("other.rhai"),
        "// name: From a file\nfn on_request(request) { }",
    )
    .unwrap();
    window.click("Reload");
    window.scroll(egui::pos2(400.0, 200.0), 20.0);
    window.must_see(&["From a file"]);
    window.click(icon::FOLDER_OPEN);
    assert_eq!(window.copied, folder.to_string_lossy());
}
