//! The scan of a single request that somebody has chosen.

use std::time::{Duration, Instant};

use crate::models::{Scope, Target};
use crate::net::Draft;
use crate::probe::{Check, End, Finding, Plan, Scan};
use crate::testing::holes::{self, OPEN, SAFE};
use crate::testing::*;

fn plan(site: &Site, line: &str) -> Plan {
    let target = Target::from_url(&site.url("/")).unwrap();
    let draft = Draft {
        text: holes::request(line, &site.host()),
        binary_body: None,
    };
    Plan {
        per_second: 50.0,
        allows_change: true,
        ..Plan::new(target, draft)
    }
}

fn allowed(site: &Site) -> Scope {
    let mut scope = Scope {
        only_allowed: true,
        ..Default::default()
    };
    scope.set(&Target::from_url(&site.url("/")).unwrap(), true);
    scope
}

fn wait(scan: &Scan) -> End {
    let started = Instant::now();
    while scan.is_running() {
        assert!(started.elapsed() < Duration::from_secs(30), "it goes on");
        std::thread::sleep(Duration::from_millis(5));
    }
    scan.state().end.clone().unwrap()
}

#[test]
#[ignore = "a scenario"]
fn every_open_page_is_found_and_no_safe_one() {
    let _window = Window::open();
    let run = |line: &'static str| {
        std::thread::spawn(move || {
            let site = Site::http();
            let plan = plan(&site, line);
            let scan = Scan::start(plan, &allowed(&site));
            assert_eq!(wait(&scan), End::Finished, "{line}");
            let (most, state) = (scan.plan.most(), scan.state());
            let received = site.received().len();
            assert_eq!(received, state.sent, "{line}");
            assert!(received <= most, "{line}: {received} of {most}");
            state.findings.clone()
        })
    };
    let open: Vec<_> = OPEN.iter().map(|(line, _)| run(line)).collect();
    let safe: Vec<_> = SAFE.iter().map(|line| run(line)).collect();
    for ((line, expected), found) in OPEN.iter().zip(open) {
        let found = found.join().unwrap();
        let shown: Vec<_> = found
            .iter()
            .map(|own| format!("{:?} {}", own.check, own.place))
            .collect();
        assert_eq!(shown, [*expected], "{line}");
        let own = &found[0];
        // Only one of them cannot tell a mistake from a hole.
        assert_eq!(own.is_sure, !line.contains("number"), "{line}");
        let answer = own.answer.lines().nth(own.line.expect(line) - 1);
        assert!(answer.is_some(), "{line}: {}", own.answer);
    }
    for (line, found) in SAFE.iter().zip(safe) {
        assert_eq!(found.join().unwrap(), Vec::<Finding>::new(), "{line}");
    }
}

#[test]
#[ignore = "a scenario"]
fn nothing_is_sent_without_leave() {
    let _window = Window::open();
    let (site, other) = (Site::http(), Site::http());
    let line = "GET /holes/search?q=shoes&page=2";
    let refused = |plan: Plan, scope: &Scope| {
        let end = wait(&Scan::start(plan, scope));
        assert!(matches!(end, End::Refused(_)), "{end:?}");
        assert_eq!(site.received().len(), 0);
        end.text()
    };
    // The mode for all hosts is not enough.
    assert!(refused(plan(&site, line), &Scope::default()).contains("Allow"));
    assert!(refused(plan(&site, line), &allowed(&other)).contains("Allow"));
    let changes = [
        "POST /holes/note text=hi&stars=5",
        "DELETE /holes/order?id=1",
        "GET /holes/delete?id=1",
        "POST /graphql {\"query\":\"mutation { pay(id: \\\"7\\\") { id } }\"}",
    ];
    for line in changes {
        let mut plan = plan(&site, line);
        plan.allows_change = false;
        assert!(refused(plan, &allowed(&site)).contains("change"), "{line}");
    }
    let mut nothing = plan(&site, line);
    nothing.checks.clear();
    assert_eq!(nothing.most(), 0);
    refused(nothing, &allowed(&site));

    // A question to GraphQL changes nothing, though it goes there with POST.
    let mut question = plan(
        &site,
        "POST /graphql {\"query\":\"{ order(id: \\\"7\\\") { id } }\"}",
    );
    question.allows_change = false;
    assert_eq!(wait(&Scan::start(question, &allowed(&site))), End::Finished);
    assert!(!site.received().is_empty());

    // A redirect to another allowed site is not followed either.
    let mut away = plan(&site, &format!("GET /holes/go?to={}", other.url("/")));
    away.checks = vec![Check::Database];
    let mut scope = allowed(&site);
    scope.set(&Target::from_url(&other.url("/")).unwrap(), true);
    assert_eq!(wait(&Scan::start(away, &scope)), End::Finished);
    assert_eq!(other.received().len(), 0);
}

#[test]
#[ignore = "a scenario"]
fn a_scan_ends_at_once() {
    let _window = Window::open();
    let site = Site::http();
    let long: String = (0..40).map(|i| format!("&v{i}=1")).collect();
    let line = format!("GET /holes/data?q=1{long}");
    let begin = || {
        let scan = Scan::start(plan(&site, &line), &allowed(&site));
        while scan.state().sent < 4 {
            std::thread::sleep(Duration::from_millis(2));
        }
        scan
    };
    let must_rest = || {
        // One may be on its way.
        std::thread::sleep(at_most(Duration::from_millis(100)));
        let count = site.received().len();
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(site.received().len(), count);
    };
    let scan = begin();
    scan.stop();
    assert_eq!(scan.state().end, Some(End::Stopped));
    must_rest();
    // Somebody takes the leave back.
    let scan = begin();
    scan.follow(&Scope::default());
    assert_eq!(wait(&scan), End::NotAllowed);
    must_rest();
    drop(begin());
    must_rest();

    // The server decides as well.
    let before = site.received().len();
    let end = wait(&Scan::start(
        plan(&site, "GET /holes/busy?q=1"),
        &allowed(&site),
    ));
    assert!(end.text().contains("got no answer"), "{end:?}");
    assert_eq!(site.received().len(), before + 2);
    let end = wait(&Scan::start(
        plan(&site, "GET /holes/nap?q=1"),
        &allowed(&site),
    ));
    assert!(end.text().contains("asks to wait 900 seconds"), "{end:?}");
    assert_eq!(site.received().len(), before + 3);
    let mut silent = plan(&site, "GET /no-answer");
    silent.places[0].is_on = true;
    let end = wait(&Scan::start(silent, &allowed(&site)));
    assert!(end.is_problem(), "{end:?}");
    // A connection that breaks is no reason to send it again.
    assert_eq!(site.received().len(), before + 5);
}

#[test]
#[ignore = "a scenario"]
fn a_request_of_the_history_is_scanned() {
    let site = Site::http();
    let mut window = Window::open();
    window.go("Scanner");
    window.click("Active scan");
    window.must_see(&["No request chosen", "Nothing planned"]);
    window.visit(&[site.url("/holes/search?q=shoes&page=2")]);
    window.go("History");
    window.right_click("/holes/search?q=shoes&page=2");
    window.click("Scan this request");
    // Two values with 23 requests each, and the one without a change twice.
    window.must_see(&[
        "At most 48 requests, in about 24 seconds",
        "Values to change, 2 of 5",
    ]);
    window.click("Start");
    assert!(window.app.scanner.probe.scan.is_none());
    window.click(&format!("Allow {}", site.host()));
    assert!(window.app.settings.scope.only_allowed);
    window.click("page");
    window.must_see(&["At most 25 requests, in about 12 seconds"]);
    window.app.scanner.probe.plan.as_mut().unwrap().per_second = 50.0;
    assert_eq!(site.received().len(), 1);
    window.click("Start");
    window.wait_for("The scan found 1 problem");
    let sent = site.received().len() - 1;
    assert!(sent <= 25, "{sent}");
    window.must_see(&[
        "Input becomes part of the page: q",
        "q was changed",
        &format!("Finished after {sent} requests"),
    ]);
    window.click("Copy");
    assert!(window
        .copied
        .starts_with("## Input becomes part of the page\n"));

    // Doing it again does not list it twice.
    window.click("Start");
    window.wait("the end", |w| {
        !w.app.scanner.probe.scan.as_ref().unwrap().is_running()
    });
    window.settle();
    assert_eq!(window.app.scanner.probe.findings.len(), 1);
    let sent = window.app.scanner.probe.findings[0].draft.text.clone();
    window.click_nth("Repeater", 0);
    window.must_see(&["Update Content-Length"]);
    let tab = &window.app.repeater_tabs[window.app.active_repeater_tab];
    assert_eq!(tab.draft.text, sent);

    // The finding is there after a restart, and the scan does not go on.
    window.app.close();
    drop(window);
    let count = site.received().len();
    let mut window = Window::open();
    window.go("Scanner");
    window.click("Active scan");
    window.must_see(&["Input becomes part of the page: q", "Nothing planned"]);
    window.click("Input becomes part of the page: q");
    window.click("Remove");
    window.must_see(&["No request chosen"]);
    assert_eq!(site.received().len(), count);
}

#[test]
#[ignore = "a scenario"]
fn changes_need_somebody_to_agree() {
    let site = Site::http();
    let mut window = Window::open();
    window.app.settings.scope = allowed(&site);
    let request = plan(&site, "POST /holes/note text=hi&stars=5");
    window
        .app
        .scanner
        .probe
        .choose(crate::models::OutgoingRequest {
            target: request.target,
            draft: request.draft,
            entry: None,
            answer: None,
        });
    window.go("Scanner");
    window.click("Active scan");
    window.must_see(&["Send it anyway"]);
    window.click("Start");
    assert!(window.app.scanner.probe.scan.is_none());
    window.click("Send it anyway");
    window.app.scanner.probe.plan.as_mut().unwrap().per_second = 5.0;
    window.click("Start");
    window.wait("a request", |w| {
        w.app.scanner.probe.scan.as_ref().unwrap().state().sent > 0
    });
    window.settle();
    window.must_see(&["of at most 48."]);
    window.click("Stop");
    window.must_see(&["Stopped after"]);
    std::thread::sleep(Duration::from_millis(100));
    let count = site.received().len();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(site.received().len(), count);
}

#[test]
#[ignore = "a scenario"]
fn a_session_does_not_lead_to_more_than_announced() {
    let window = Window::open();
    let site = Site::http();
    let mut session = members::session(&site);
    session.ended.location = "/members/login".into();
    crate::session::choose(&[session]);
    // This page ends the session each time.
    let plan = plan(&site, "GET /members/page/tour/door/x?q=1&r=2");
    assert!(plan.session().is_some());
    let scan = Scan::start(plan, &allowed(&site));
    let end = wait(&scan);
    let received = site.received();
    let is_own = |r: &&crate::net::message::Request| r.target().contains("/door/");
    let own = received.iter().filter(is_own).count();
    // It ends before every value was tried, as that would never stop.
    assert!(end.text().contains("ended again and again"), "{end:?}");
    assert_eq!(own, scan.state().sent);
    assert!(own <= scan.plan.most());
    drop(window);
}
