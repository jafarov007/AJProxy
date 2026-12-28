//! The map of everything that was visited.

use crate::testing::*;
use crate::ui::dialog::pretended;
use crate::ui::kit::icon;

fn map() -> (Site, Site, Window) {
    let (first, second) = (Site::http(), Site::http());
    let mut window = Window::open();
    window.visit(
        &["/", "/api/orders/1?sort=up", "/api/orders/2", "/status/500"].map(|p| first.url(p)),
    );
    window.visit(&[second.url("/json")]);
    window.go("Target map");
    window.wait_for("2 hosts, 4 endpoints, 0 tested");
    (first, second, window)
}

#[test]
#[ignore = "a scenario"]
fn paths_are_collected_and_filtered() {
    let (first, second, mut window) = map();
    // Numbers in paths are one endpoint.
    window.must_see(&[
        "/api/orders/{id}",
        "/status/{id}",
        "/json",
        &first.url(""),
        &second.url(""),
    ]);
    window.fill("Search hosts and paths", "orders");
    window.must_not_see(&["/json"]);
    window.click(icon::X);
    window.click("Has errors");
    window.must_see(&["/status/{id}"]);
    window.must_not_see(&["/api/orders/{id}"]);
    window.click("Has errors");
    window.click("Collapse all");
    window.must_not_see(&["/json"]);
    window.click("Expand all");
    window.click(&second.url(""));
    window.must_not_see(&["/json"]);
    window.must_see(&["/api/orders/{id}"]);
}

#[test]
#[ignore = "a scenario"]
fn endpoints_lead_to_requests_and_tools() {
    let (first, _second, mut window) = map();
    window.click("/api/orders/{id}");
    window.must_see(&["sort", "Inputs"]);
    window.click("Repeater");
    window.must_see(&["Update Content-Length", "/api/orders/"]);
    window.click("Send");
    window.wait("the answer", |w| w.find_all("Send").len() == 1);
    window.go("Target map");
    window.wait_for("4 endpoints, 1 tested");
    window.click("Not tested yet");
    assert_eq!(
        window.find_all("/api/orders/{id}").len(),
        1,
        "only the title of its details is left"
    );
    window.click("Not tested yet");
    window.click("Intruder");
    window.must_see(&["Request template", "/api/orders/"]);
    // Nobody has sent POST here, so a click tries it.
    window.go("Target map");
    let row = window.leftmost("/api/orders/{id}");
    let column = window.leftmost("POST");
    window.click_at(egui::pos2(column.x, row.y));
    window.must_see(&["POST /api/orders/"]);
    assert_eq!(first.received().len(), 5, "nothing is sent without asking");
    // Answers lead to their requests.
    window.go("Target map");
    let column = window.leftmost("GET");
    window.click_at(egui::pos2(column.x, row.y));
    window.must_see(&["HTTP history", "/api/orders/1?sort=up", "/api/orders/2"]);
    window.must_not_see(&["/status/500"]);
}

#[test]
#[ignore = "a scenario"]
fn hosts_can_be_out_of_scope() {
    let (_first, second, mut window) = map();
    let host = window.leftmost(&second.url(""));
    let name = second.url("");
    let left = window.find_all(&name)[0].left();
    window.click_at(egui::pos2(left - 14.0, host.y));
    window.must_see(&["out of scope"]);
    window.go("History");
    window.click_nth("Host", 0);
    window.click("Only hosts in scope");
    window.key(egui::Key::Escape);
    window.must_see(&["In scope", "/status/500"]);
    window.must_not_see(&["/json"]);
}

/// Sends the request of the open page to the site, which may be refused.
fn attack(window: &mut Window, site: &Site, path: &str, count: usize) {
    let intruder = &mut window.app.intruder;
    intruder.target_url = site.url("");
    let head = format!("GET {path}?n=§1§ HTTP/1.1\r\nHost: {}", site.host());
    intruder.template = crate::net::Draft::new(&head, b"");
    let text = (0..count).map(|n| n.to_string()).collect::<Vec<_>>();
    intruder.payload_sets = vec![crate::models::PayloadSet {
        payloads_text: text.join("\n"),
        ..Default::default()
    }];
    intruder.position_set_indices = vec![0];
    window.go("Intruder");
    window.click("Start attack");
}

#[test]
#[ignore = "a scenario"]
fn intruder_leaves_hosts_alone_that_are_out_of_scope() {
    let site = Site::http();
    let mut window = Window::open();
    // Without a choice, everything works as ever.
    attack(&mut window, &site, "/echo", 3);
    window.wait("the end", |w| w.app.intruder.results.len() == 3);
    assert_eq!(site.received().len(), 3);

    let target = crate::models::Target::from_url(&site.url("")).unwrap();
    window.app.settings.scope.set(&target, false);
    attack(&mut window, &site, "/echo", 3);
    window.wait_for("is out of scope");
    assert!(window.app.intruder.attack.is_none());
    assert_eq!(site.received().len(), 3);

    // Taken out while it runs, it stops.
    window.app.settings.scope.set(&target, true);
    window.app.intruder.parallel = 1;
    attack(&mut window, &site, "/slow/20", 2000);
    window.wait("some answers", |w| w.app.intruder.results.len() > 2);
    window.app.settings.scope.set(&target, false);
    window.wait("the stop", |w| w.app.intruder.attack.is_none());
    std::thread::sleep(std::time::Duration::from_millis(100));
    let count = site.received().len();
    assert!(count < 1000, "{count}");
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(site.received().len(), count);
}

#[test]
#[ignore = "a scenario"]
fn only_allowed_hosts_get_requests() {
    let site = Site::http();
    let other = Site::http();
    let mut window = Window::open();
    // Before any traffic, as at the start of a job.
    window.go("Target map");
    window.click("Scope: all hosts");
    window.click("Only hosts that I allow");
    window.wait_for("Scope: nothing yet");
    window.key(egui::Key::Escape);

    let send = |window: &mut Window, site: &Site| {
        window.go("Repeater");
        let tab = &mut window.app.repeater_tabs[0];
        (tab.is_tls, tab.target_host) = (false, "127.0.0.1".into());
        tab.target_port = site.port.to_string();
        window.settle();
        window.click("Send");
        window.settle();
    };
    send(&mut window, &site);
    window.wait_for("is out of scope");
    assert!(site.received().is_empty());
    assert!(window.app.repeater_tabs[0].sends.is_empty());

    // The browser is not kept from anything, and one tick allows a host.
    window.visit(&[site.url("/json"), other.url("/json")]);
    window.go("Target map");
    let host = site.url("");
    window.wait("the host", |w| !w.find_all(&host).is_empty());
    let name = window.find_all(&host)[0];
    window.click_at(egui::pos2(name.left() - 14.0, name.center().y));
    window.must_see(&["Scope: allowed hosts"]);
    send(&mut window, &site);
    window.wait("the answer", |w| {
        let sends = &w.app.repeater_tabs[0].sends;
        sends.iter().any(|send| send.answer.is_some())
    });
    assert_eq!(site.received().len(), 2);
    send(&mut window, &other);
    attack(&mut window, &other, "/echo", 3);
    window.settle();
    assert_eq!(other.received().len(), 1);

    // A rule works as well, and all of it is there after a restart.
    window.go("Target map");
    window.click("Scope: allowed hosts");
    window.fill("example.com", &other.url("/any/page"));
    window.click("Add");
    window.must_see(&[&other.host()]);
    window.key(egui::Key::Escape);
    window.app.close();
    drop(window);
    let mut window = Window::open();
    window.go("Target map");
    window.must_see(&["Scope: allowed hosts"]);
    attack(&mut window, &other, "/echo", 3);
    window.wait("the end", |w| w.app.intruder.results.len() == 3);
    assert_eq!(other.received().len(), 4);
}

#[test]
#[ignore = "a scenario"]
fn api_descriptions_become_requests() {
    let site = Site::http();
    let mut window = Window::open();
    window.go("Target map");
    window.click("API files");
    window.must_see(&["No API description"]);
    // A file that is something else, and one without an address.
    let file = home::home_dir().unwrap().join("api.yaml");
    std::fs::write(&file, "name: something else").unwrap();
    pretended::answer_next(Some(vec![file.clone()]));
    window.click("Open a file");
    window.wait_for(
        "Could not read the description: it is no OpenAPI, Swagger, GraphQL or gRPC description",
    );
    let text = "openapi: 3.0.0\ninfo: { title: Small one }\npaths: { /api/export: { get: {} } }";
    std::fs::write(&file, text).unwrap();
    pretended::answer_next(Some(vec![file]));
    window.click("Open a file");
    window.wait_for("1 request opened");
    window.click("/api/export");
    window.must_see(&["No server"]);
    window.fill("https://api.example.com/v1", &site.url("/v1"));
    window.must_see(&["GET /v1/api/export HTTP/1.1"]);

    // One that was captured. It knows where it is.
    window.visit(&[site.url("/docs/openapi.json"), site.url("/api/orders/12")]);
    window.go("History");
    window.right_click("/api/orders/12");
    window.must_not_see(&["Open as API description"]);
    window.click_at(egui::pos2(900.0, 500.0));
    window.right_click("/docs/openapi.json");
    window.click("Open as API description");
    window.wait_for("3 requests, 1 seen");
    window.must_see(&["Orders", "Give the money back", &site.url("")]);
    window.click("One order");
    window.must_see(&["GET /api/orders/7?debug=true HTTP/1.1"]);
    window.click("Optional values");
    window.must_see(&["GET /api/orders/7 HTTP/1.1"]);
    window.click("Not seen yet");
    let head = window.leftmost("Method");
    window.click_at(egui::pos2(head.x - 24.0, head.y));
    window.must_see(&["Open 2 in Repeater"]);
    let before = site.received().len();
    let tabs = window.app.repeater_tabs.len();
    window.click("Open 2 in Repeater");
    window.must_see(&["Update Content-Length"]);
    assert_eq!(window.app.repeater_tabs.len(), tabs + 2);
    // Nothing goes out before somebody sends it.
    assert_eq!(site.received().len(), before);
    window.click("Send");
    let sent = site.wait_for("/api/orders/id/refund");
    assert_eq!(sent.body, b"{\n  \"amount\": 5\n}");
    assert!(sent.head.contains("Content-Type: application/json"));

    // Both are there after a restart.
    window.app.close();
    let mut window = Window::open();
    window.go("Target map");
    window.click("API files");
    window.click("Small one");
    window.click("Orders");
    window.must_see(&["All orders as a file"]);
}
