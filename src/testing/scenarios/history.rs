//! Finding, reading and keeping captured requests.

use egui::{pos2, Key};

use crate::testing::*;
use crate::ui::dialog::pretended::{answer_next, is_answered};
use crate::ui::kit::icon;

/// Numbers of the requests in the list, from the top.
fn shown(window: &Window) -> Vec<u32> {
    window
        .column("#")
        .iter()
        .map(|number| number.parse().unwrap())
        .collect()
}

fn with_traffic() -> (Site, Window) {
    let site = Site::http();
    let mut window = Window::open();
    window.visit(
        &[
            "/",
            "/json",
            "/api/orders/7",
            "/status/404",
            "/status/500",
            "/moved",
        ]
        .map(|p| site.url(p)),
    );
    window.curl(&["-X", "PURGE", &site.url("/cache?token=needle")]);
    window.go("History");
    window.wait_for("/cache");
    (site, window)
}

#[test]
#[ignore = "a scenario"]
fn searching_and_filtering() {
    let (_site, mut window) = with_traffic();
    assert_eq!(shown(&window), [7, 6, 5, 4, 3, 2, 1]);
    // Addresses, headers and bodies are searched, and Ctrl+F leads there.
    for (text, found) in [
        ("NEEDLE", vec![7]),
        ("thank you", vec![2]),
        ("location:", vec![6]),
        ("zzz", vec![]),
    ] {
        window.ctrl(Key::F);
        window.ctrl(Key::A);
        window.write(text);
        assert_eq!(shown(&window), found, "{text}");
    }
    window.must_see(&["No request matches the filters"]);
    window.click(icon::X);
    assert_eq!(shown(&window).len(), 7);

    window.click_nth("Method", 0);
    window.fill("Other method", "purge");
    window.click("Add");
    window.key(Key::Escape);
    assert_eq!(shown(&window), [7]);
    window.must_see(&["Method (1)"]);
    window.click("Clear filters");

    window.click_nth("Status", 0);
    window.click("4xx client error");
    window.click("5xx server error");
    window.key(Key::Escape);
    assert_eq!(shown(&window), [5, 4]);
    window.click_near(icon::X, "4xx");
    assert_eq!(shown(&window), [5]);
    window.click("Clear filters");

    window.click_nth("Path", 0);
    window.fill("/api/", "orders");
    window.key(Key::Enter);
    window.key(Key::Escape);
    assert_eq!(shown(&window), [3]);
    window.click("Clear filters");

    window.click_nth("Host", 0);
    window.fill("api.example.com", "elsewhere");
    window.click("Add");
    window.key(Key::Escape);
    assert!(shown(&window).is_empty());
    window.click("Clear filters");

    window.click("Hide empty responses");
    assert_eq!(shown(&window), [7, 5, 4, 3, 2, 1]);
}

#[test]
#[ignore = "a scenario"]
fn sorting_by_every_column() {
    let (_site, mut window) = with_traffic();
    // The filters above have the same names as some titles. The first click
    // sorts upwards, the second one downwards.
    let mut click = |title: &str, n: usize, expected: [u32; 7]| {
        window.click_nth(title, n);
        assert_eq!(shown(&window), expected, "{title}");
    };
    click("Status", 1, [7, 3, 2, 1, 6, 4, 5]);
    click("Status", 1, [5, 4, 6, 7, 3, 2, 1]);
    click("Method", 1, [6, 5, 4, 3, 2, 1, 7]);
    click("Method", 1, [7, 6, 5, 4, 3, 2, 1]);
    click("Path", 1, [1, 3, 7, 2, 6, 4, 5]);
    click("Host", 1, [7, 6, 5, 4, 3, 2, 1]);
    click("#", 0, [1, 2, 3, 4, 5, 6, 7]);
    click("#", 0, [7, 6, 5, 4, 3, 2, 1]);
    for (title, value) in [("Size", 0), ("Time", 1), ("Type", 2)] {
        for is_up in [true, false] {
            window.click(title);
            let order = shown(&window);
            let entries = order.iter().map(|id| {
                let entry = window
                    .app
                    .history
                    .entries
                    .iter()
                    .find(|e| e.id == *id)
                    .unwrap();
                match value {
                    0 => format!("{:09}", entry.length),
                    1 => format!("{:09}", entry.duration_ms),
                    _ => entry.content_type.clone(),
                }
            });
            assert!(
                entries.is_sorted_by(|a, b| if is_up { a <= b } else { a >= b }),
                "{title}: {order:?}"
            );
        }
    }
}

#[test]
#[ignore = "a scenario"]
fn reading_copying_and_comparing() {
    let (site, mut window) = with_traffic();
    window.click("/json");
    // JSON is indented for reading, and the button shows it as it was sent.
    window.must_see(&["\"sku\": \"A-1\"", "Content-Type: application/json"]);
    window.click(icon::BRACKETS_CURLY);
    window.must_see(&["\"sku\":\"A-1\""]);
    window.right_click("/json");
    window.click("Copy URL");
    assert_eq!(window.copied, site.url("/json"));
    window.right_click("/json");
    window.click("Copy request");
    assert!(
        window
            .copied
            .starts_with(&format!("GET {} HTTP/1.1\r\nHost: ", site.url("/json"))),
        "{}",
        window.copied
    );
    window.right_click("/json");
    window.click("Copy response");
    assert!(
        window.copied.ends_with(r#""note":"thank you"}"#),
        "{}",
        window.copied
    );

    window.key(Key::ArrowDown);
    assert_eq!(window.app.selected_entry, Some(1));
    window.key(Key::ArrowUp);
    window.key(Key::ArrowUp);
    assert_eq!(window.app.selected_entry, Some(3));

    window.click("Compare");
    window.must_see(&["HTTP/1.1 200 OK", "Response 3"]);
    window.go("History");
    window.click("/json");
    window.click("Compare");
    window.must_see(&["Only differences"]);
    let (first, second) = (window.leftmost("Response 3"), window.leftmost("Response 2"));
    assert!(first.x < second.x, "the first one belongs to the left");
    window.go("History");
    window.click("/api/orders/7");
    window.ctrl(Key::R);
    window.must_see(&["Update Content-Length", "GET /api/orders/7 HTTP/1.1"]);
    window.go("History");
    window.ctrl(Key::I);
    window.must_see(&["Request template", "GET /api/orders/7 HTTP/1.1"]);
}

#[test]
#[ignore = "a scenario"]
fn panes_can_be_alone_or_closed() {
    let (_site, mut window) = with_traffic();
    window.click("/json");
    window.must_see(&["Request", "Response"]);
    window.click_nth(icon::ARROWS_OUT_SIMPLE, 1);
    assert!(window.find_all("Request").is_empty());
    window.click(icon::ARROWS_IN_SIMPLE);
    window.click_nth(icon::ARROWS_OUT_SIMPLE, 0);
    assert!(window.find_all("Response").is_empty());
    window.click(icon::ARROWS_IN_SIMPLE);
    window.click(icon::X);
    assert!(window.find_all("Response").is_empty() && window.find_all("Request").is_empty());
}

#[test]
#[ignore = "a scenario"]
fn a_part_of_the_time_can_be_picked() {
    let (_site, mut window) = with_traffic();
    window.drag(pos2(100.0, 115.0), pos2(500.0, 115.0));
    assert!(shown(&window).is_empty());
    window.must_see(&["Click to show all times again"]);
    window.click_at(pos2(700.0, 115.0));
    assert_eq!(shown(&window).len(), 7);
    window.drag(pos2(900.0, 115.0), pos2(1420.0, 115.0));
    assert_eq!(shown(&window).len(), 7);
}

#[test]
#[ignore = "a scenario"]
fn exports_can_be_opened_again() {
    let (site, mut window) = with_traffic();
    let folder = crate::storage::dir();
    for (format, name) in [
        ("JSON with full messages", "ajproxy_history.json"),
        ("HAR for browsers and other tools", "ajproxy_history.har"),
        ("CSV table", "ajproxy_history.csv"),
        ("Plain text log", "ajproxy_history.log"),
    ] {
        answer_next(Some(vec![folder.clone()]));
        window.click("Export");
        window.click(format);
        assert!(is_answered());
        window.must_see(&["Saved to"]);
        let text = std::fs::read_to_string(folder.join(name)).unwrap();
        assert!(
            text.contains(&site.url("/cache?token=needle")),
            "{name}: {text}"
        );
    }
    let table = std::fs::read_to_string(folder.join("ajproxy_history.csv")).unwrap();
    assert_eq!(table.lines().count(), 8);
    // Closing the dialog does nothing.
    answer_next(None);
    window.click("Export");
    window.click("CSV table");
    // A folder that does not exist is reported.
    answer_next(Some(vec![folder.join("missing")]));
    window.click("Export");
    window.click("CSV table");
    window.must_see(&["Could not save"]);

    let before = window.entry("/json");
    window.click("Clear");
    window.click("Clear history");
    window.wait_for("Nothing captured yet");
    window.go("Dashboard");
    answer_next(Some(vec![folder.join("ajproxy_history.json")]));
    window.click("Open earlier traffic");
    window.wait_for("7 requests opened");
    window.go("History");
    window.wait("the opened requests", |w| w.app.history.entries.len() == 7);
    let after = window.entry("/json");
    // The other format brings the same, next to what is there.
    answer_next(Some(vec![folder.join("ajproxy_history.har")]));
    window.click("Export");
    window.click("Open a file\u{2026}");
    window.wait("both files", |w| w.app.history.entries.len() == 14);
    for at in 0..7 {
        let entries = &window.app.history.entries;
        let [a, b] = [at, at + 7].map(|at| serde_json::to_value(&entries[at]).unwrap());
        for (name, value) in a.as_object().unwrap() {
            // Requests to proxies have the whole address in the first line.
            if name != "id" && name != "request_headers" {
                assert_eq!(*value, b[name], "{name} of {}", entries[at].url);
            }
        }
    }
    assert_eq!(
        (&after.url, &after.response_body),
        (&before.url, &before.response_body)
    );

    std::fs::write(folder.join("broken.json"), "{ not traffic").unwrap();
    window.click("Clear");
    window.click("Clear history");
    window.go("Dashboard");
    answer_next(Some(vec![folder.join("broken.json")]));
    window.click("Open earlier traffic");
    window.must_see(&["Could not open"]);
}

#[test]
#[ignore = "a scenario"]
fn noise_is_hidden_but_still_passes() {
    let site = Site::http();
    let mut window = Window::open();
    assert_eq!(
        window.curl(&[&site.url("/style.css")]).text(),
        "h1 { color: red }"
    );
    window.curl(&[&site.url("/logo.png")]);
    window.go("History");
    window.wait_for("hidden as noise");
    window.must_see(&["Everything captured so far is hidden"]);
    window.must_not_see(&["/style.css"]);
    window.click("2 hidden as noise");
    window.must_see(&["Noise filters"]);
    window.click("Scripts, styles and fonts");
    window.click("Images and media");
    window.visit(&[site.url("/style.css"), site.url("/logo.png")]);
    window.go("History");
    window.wait_for("/style.css");
    window.must_see(&["/logo.png"]);
}

#[test]
#[ignore = "a scenario"]
fn long_lists_scroll() {
    let site = Site::http();
    let mut window = Window::open();
    let urls: Vec<String> = (0..300).map(|i| site.url(&format!("/page/{i}"))).collect();
    let args: Vec<&str> = urls.iter().map(String::as_str).collect();
    window.curl(&args);
    window.go("History");
    window.wait("all of them", |w| w.app.history.entries.len() == 300);
    window.must_see(&["/page/299"]);
    assert!(window.find_all("/page/0").is_empty());
    window.scroll(pos2(600.0, 500.0), 1000.0);
    assert_eq!(window.find_all("/page/0").len(), 1);
    window.click("/page/0");
    window.must_see(&["You asked for /page/0"]);
}

/// Clicks a color in the open menu of a row. They are above the note.
fn pick_color(window: &mut Window, number: usize) {
    let note = window.leftmost("Note");
    window.click_at(pos2(note.x - 12.0 + 30.0 * number as f32, note.y - 32.0));
}

#[test]
#[ignore = "a scenario"]
fn requests_can_have_colors_and_notes() {
    let (_site, mut window) = with_traffic();
    window.must_not_see(&["Marks"]);
    window.right_click("/json");
    pick_color(&mut window, 1);
    window.fill("Note", "try another id");
    window.key(Key::Enter);
    window.must_not_see(&["Send to Repeater"]);
    window.must_see(&["try another id"]);
    window.right_click("/moved");
    pick_color(&mut window, 4);
    window.key(Key::Escape);
    let colors = |window: &Window| {
        let of = |id| window.app.marks.get(id).and_then(|mark| mark.color);
        [of(2), of(6), of(7)].map(|color| color.map(|color| color.name()))
    };
    assert_eq!(colors(&window), [Some("Orange"), Some("Blue"), None]);

    // Marks can be filtered, and notes are found by the search.
    window.click(icon::X);
    window.click("Marks");
    window.click("Blue");
    assert_eq!(shown(&window), [6]);
    window.click("Orange");
    assert_eq!(shown(&window), [6, 2]);
    window.click("With a note");
    assert_eq!(shown(&window), [2]);
    window.key(Key::Escape);
    window.click("Clear filters");
    window.ctrl(Key::F);
    window.write("ANOTHER id");
    assert_eq!(shown(&window), [2]);
    window.click(icon::X);

    // They are in exports, and come back with them.
    let folder = crate::storage::dir();
    answer_next(Some(vec![folder.clone()]));
    window.click("Export");
    window.click("JSON with full messages");

    // The file has them for the next start.
    window.wait("the saved marks", |_| {
        let text = std::fs::read_to_string(folder.join("workspace.json"));
        text.is_ok_and(|text| text.contains("try another id") && text.contains("blue"))
    });

    // The same color again removes it.
    window.right_click("/moved");
    pick_color(&mut window, 4);
    window.key(Key::Escape);
    assert_eq!(colors(&window), [Some("Orange"), None, None]);

    window.click("Clear");
    window.click("Clear history");
    assert!(window.app.marks.is_empty());
    window.go("Dashboard");
    answer_next(Some(vec![folder.join("ajproxy_history.json")]));
    window.click("Open earlier traffic");
    window.go("History");
    window.wait_for("try another id");
    let id = window.entry("/moved").id;
    let mark = window.app.marks.get(id).unwrap();
    assert_eq!(mark.color, Some(crate::models::MarkColor::Blue));
}
