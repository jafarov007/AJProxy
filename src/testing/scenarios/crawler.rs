//! The crawler in the target map.

use crate::testing::*;
use crate::ui::kit::icon;

fn open(site: &Site, path: &str) -> Window {
    let mut window = Window::open();
    window.go("Target map");
    window.click("Crawler");
    window.must_see(&["Nothing visited yet"]);
    window.fill("https://shop.com/", &site.url(path));
    window.app.crawl.per_second = 20.0;
    window
}

fn paths(site: &Site) -> Vec<String> {
    let received = site.received();
    received.iter().map(|r| r.target().to_string()).collect()
}

#[test]
#[ignore = "a scenario"]
fn a_site_is_visited_and_nothing_is_harmed() {
    let (site, stranger) = (Site::http(), Site::http());
    let mut window = open(&site, &format!("/maze?stranger={}", stranger.port));
    // Nobody has allowed the site yet.
    window.must_see(&["so it only visits sites that you have allowed"]);
    window.click("Start");
    assert!(window.app.crawl.crawl.is_none());
    window.click(&format!("Allow {}", site.host()));
    assert!(window.app.settings.scope.only_allowed);
    window.must_not_see(&["so it only visits sites that you have allowed"]);
    window.click("Start");
    window.wait_for("Finished, nothing is left to visit");
    window.must_see(&["The crawler visited", "/maze/api/hidden", "/maze/goal"]);

    let paths = paths(&site);
    assert!(!paths.iter().any(|path| path.contains("harm")), "{paths:?}");
    assert!(site.received().iter().all(|r| r.method() == "GET"));
    assert_eq!(stranger.received().len(), 0);

    // What it left out has a reason, and somebody can look at it.
    let skipped = |w: &Window| {
        let crawl = w.app.crawl.crawl.as_ref().unwrap();
        let state = crawl.state();
        let list = &state.frontier.skipped;
        let form = |own: &crate::crawler::Skipped| own.link.url.path() == "/maze/harm-form";
        (
            state.frontier.skipped_count,
            list.iter().position(form).unwrap(),
        )
    };
    let (count, form) = skipped(&window);
    window.click(&format!("Skipped {count}"));
    window.must_see(&["A form", "Out of scope", "May change something: “sil”"]);
    window.click_nth(icon::REPEAT, form);
    window.must_see(&["POST /maze/harm-form HTTP/1.1", "name=Ada+Moss&token=t%2B1"]);
    assert!(!paths.iter().any(|path| path.contains("harm")));

    // All of it is in the map and in the history, which knows who sent it.
    window.go("Target map");
    window.click("Visited");
    window.must_see(&["Scope: allowed hosts"]);
    window.wait_for("/maze/item/{id}");
    window.visit(&[site.url("/json")]);
    window.go("History");
    window.click("Source");
    window.click("All but the crawler");
    window.key(egui::Key::Escape);
    window.must_see(&["/json"]);
    window.must_not_see(&["/maze/goal"]);
    window.app.close();
    drop(window);
    let mut window = Window::open();
    window.go("History");
    window.click("Source");
    window.click("Only the crawler");
    window.key(egui::Key::Escape);
    window.must_see(&["/maze/goal"]);
    window.must_not_see(&["/json"]);
}

#[test]
#[ignore = "a scenario"]
fn a_crawl_can_be_stopped_at_once() {
    let site = Site::http();
    let mut window = open(&site, "/maze");
    window.click(&format!("Allow {}", site.host()));
    window.app.crawl.per_second = 5.0;
    window.click("Start");
    window.wait("a few pages", |w| {
        w.app.crawl.crawl.as_ref().unwrap().state().visited.len() > 2
    });
    window.must_see(&["Visiting page"]);
    window.click("Stop");
    window.must_see(&["Stopped", "Start"]);
    let count = site.received().len();
    std::thread::sleep(std::time::Duration::from_millis(600));
    assert_eq!(site.received().len(), count);

    // Another project has nothing to do with it.
    window.click("Start");
    window.wait("a page", |w| {
        !w.app
            .crawl
            .crawl
            .as_ref()
            .unwrap()
            .state()
            .visited
            .is_empty()
    });
    let ctx = window.ctx.clone();
    window.app.open_project(&ctx, "other");
    window.settle();
    let count = site.received().len();
    std::thread::sleep(std::time::Duration::from_millis(600));
    assert!(site.received().len() <= count);
    // Nor does the answer that was still on its way.
    window.settle();
    assert!(window.app.history.entries.is_empty());
    assert!(window.app.crawl.crawl.is_none());
}

#[test]
#[ignore = "a scenario"]
fn a_session_that_ends_again_and_again_ends_the_crawl() {
    let site = Site::http();
    let mut window = open(&site, "/members/page/tour");
    window.click(&format!("Allow {}", site.host()));
    let mut session = members::session(&site);
    session.name = "Ada".into();
    session.ended.location = "/members/login".into();
    window.app.sessions.list = vec![session];
    window.settle();
    window.click("Nobody, without a session");
    window.click("Ada");
    window.click("Start");
    window.wait_for("the session ended twice. The last page before was /members/page/tour/door/x");
    // Once at the start, and once after each door.
    let logins = site.received_at("/members/login");
    assert_eq!(logins.iter().filter(|r| r.method() == "POST").count(), 3);
    let paths = paths(&site);
    assert!(
        !paths.iter().any(|path| path.ends_with("door/y")),
        "{paths:?}"
    );

    // If no login works, there is only one try.
    members::Members::close(&site.members);
    window.click("Start");
    window.wait_for("as the login of “Ada” failed");
}
