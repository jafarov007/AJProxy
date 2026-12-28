//! Projects, which keep the traffic of each job apart.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use egui::Key;

use crate::models::HttpEntry;
use crate::proxy::history;
use crate::storage::{project_dir, projects};
use crate::testing::*;
use crate::ui::kit::icon;

fn create(window: &mut Window, name: &str) {
    window.go("Settings");
    window.fill("New project", name);
    window.click("Create");
}

/// Picks a project in the top bar, where `current` is open.
fn switch(window: &mut Window, current: &str, name: &str) {
    let at = window.topmost(current);
    window.click_at(at);
    window.click(name);
}

fn paths(window: &Window) -> Vec<String> {
    let entries = window.app.history.entries.iter();
    entries.map(|entry| entry.path.clone()).collect()
}

#[test]
#[ignore = "a scenario"]
fn every_project_has_its_own_traffic_and_tabs() {
    let site = Site::http();
    let mut window = Window::open();
    window.must_not_see(&["Default"]);
    window.visit(&[site.url("/json"), site.url("/api/orders/7")]);
    let mut socket = Socket::open(&window, &site, "/live");
    socket.receive().unwrap();
    socket.say("in the first");
    socket.receive().unwrap();
    window.go("History");
    window.right_click("/json");
    window.fill("Note", "only in the first");
    window.key(Key::Enter);
    window.right_click("/json");
    window.click("Send to Repeater");
    let first_tabs = window.app.repeater_tabs.len();
    let late = window.curl_later(&[&site.url("/slow/900")]);
    site.wait_for("/slow/900");

    create(&mut window, "Acme shop");
    window.go("History");
    window.must_see(&["Acme shop"]);
    window.must_not_see(&["/json", "only in the first"]);
    assert!(window.app.marks.is_empty());
    assert!(window.app.repeater_tabs.len() < first_tabs);

    // What was on its way arrives here, under a number of its own.
    assert_eq!(late.join().unwrap().status, 200);
    window.wait_for("/slow/900");
    window.visit(&[site.url("/in-acme")]);
    socket.say("in acme");
    socket.receive().unwrap();
    window.go("WebSockets");
    window.wait_for("in acme");
    window.must_not_see(&["in the first"]);
    let [connection] = &window.app.ws_connections[..] else {
        panic!("{:?}", window.app.ws_connections);
    };
    assert_eq!(
        (connection.status.as_str(), connection.message_count > 0),
        ("Active", true)
    );

    switch(&mut window, "Acme shop", "Default");
    window.go("History");
    window.wait_for("only in the first");
    let there = paths(&window);
    assert!(there.contains(&"/json".into()) && !there.contains(&"/in-acme".into()));
    assert_eq!(window.app.repeater_tabs.len(), first_tabs);
    // The conversation of before, and the one that still goes on.
    window.go("WebSockets");
    window.wait_for("in the first");
    window.must_not_see(&["in acme"]);
    let connections = &window.app.ws_connections;
    let states: Vec<_> = connections.iter().map(|c| c.status.as_str()).collect();
    assert_eq!(states.len(), 2, "{states:?}");
    assert!(states.contains(&"Active") && states.contains(&"Went on in another project"));
    assert_ne!(connections[0].id, connections[1].id);
    drop(socket);

    switch(&mut window, "Default", "Acme shop");
    window.go("History");
    window.wait_for("/in-acme");
    let there: BTreeSet<_> = paths(&window).into_iter().collect();
    assert_eq!(there, ["/in-acme", "/slow/900"].map(String::from).into());
    let ids: BTreeSet<_> = window.app.history.entries.iter().map(|e| e.id).collect();
    assert_eq!(ids.len(), window.app.history.entries.len());
}

#[test]
#[ignore = "a scenario"]
fn projects_can_be_deleted_and_have_possible_names() {
    let site = Site::http();
    let mut window = Window::open();
    window.visit(&[site.url("/first")]);
    for (name, problem) in [
        ("a/b", "The name cannot contain"),
        ("..", "This name is not possible"),
        ("NUL", "This name is not possible"),
        ("default", "There is such a project already"),
    ] {
        create(&mut window, name);
        window.must_see(&[problem]);
        window.fill_last(name, "");
    }
    assert!(projects().is_empty());
    create(&mut window, "Old job");
    window.visit(&[site.url("/old")]);
    window.go("Settings");
    assert!(window.find_all(icon::TRASH).is_empty(), "it is open");
    create(&mut window, "Neuer Auftrag \u{fc}");
    assert_eq!(projects(), ["Neuer Auftrag \u{fc}", "Old job"]);

    // Another window has it open.
    let lock = project_dir("Old job").join("http_history.lock");
    let lock = std::fs::File::open(lock).unwrap();
    lock.lock().unwrap();
    window.go("Settings");
    window.click("Old job");
    window.must_see(&["The project could not be opened"]);
    assert_eq!(window.app.settings.project, "Neuer Auftrag \u{fc}");
    window.click(icon::TRASH);
    window.click("Delete project");
    window.must_see(&["could not be deleted"]);
    assert!(project_dir("Old job").join("http_history.dat").exists());
    drop(lock);

    window.click(icon::TRASH);
    window.click("Delete project");
    window.must_see(&["Old job deleted"]);
    assert!(!project_dir("Old job").exists());
    assert_eq!(projects(), ["Neuer Auftrag \u{fc}"]);
    window.click_nth("Default", 0);
    window.go("History");
    window.wait_for("/first");

    window.go("Settings");
    window.fill("New project", "By key");
    assert_eq!(projects().len(), 1, "the name is not complete yet");
    window.key(Key::Enter);
    window.settle();
    assert_eq!(window.app.settings.project, "By key");
}

#[test]
#[ignore = "a scenario"]
fn no_request_is_lost_or_counted_twice_while_switching() {
    let dirs = ["", "a", "b"].map(project_dir);
    history::start_archives(&dirs[0]).unwrap();
    let (is_over, sent) = (AtomicBool::new(false), AtomicUsize::new(0));
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !is_over.load(Ordering::SeqCst) {
                    let id = history::next_entry_id();
                    std::thread::sleep(std::time::Duration::from_micros(300));
                    let number = sent.fetch_add(1, Ordering::SeqCst);
                    history::push_captured_entry(HttpEntry {
                        id,
                        path: format!("/{number}"),
                        ..Default::default()
                    });
                }
            });
        }
        for round in 1..=60 {
            std::thread::sleep(std::time::Duration::from_millis(5));
            history::switch_archives(&dirs[round % 3]).unwrap();
        }
        is_over.store(true, Ordering::SeqCst);
    });
    let mut paths = BTreeSet::new();
    let mut read = |dir: &PathBuf| {
        history::switch_archives(dir).unwrap();
        let mut copy = Default::default();
        history::update_captured_entries(&mut copy);
        let ids: BTreeSet<_> = copy.entries.iter().map(|e| e.id).collect();
        assert_eq!(
            ids.len(),
            copy.entries.len(),
            "a number was given out twice"
        );
        for entry in &copy.entries {
            assert!(
                paths.insert(entry.path.clone()),
                "{} is there twice",
                entry.path
            );
        }
    };
    // The first one is open now.
    for dir in [&dirs[1], &dirs[2], &dirs[0]] {
        read(dir);
    }
    assert_eq!(paths.len(), sent.load(Ordering::SeqCst));
}
