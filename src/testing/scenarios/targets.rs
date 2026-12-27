//! The map of everything that was visited.

use crate::testing::*;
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
