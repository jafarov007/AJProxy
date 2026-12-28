//! Much traffic, and somebody who clicks on everything.

use egui::{pos2, Event, Key, Modifiers, PointerButton};
use std::fmt::Write;
use std::time::Instant;

use crate::models::Tab;
use crate::testing::sample::Random;
use crate::testing::*;
use crate::ui::dialog::pretended;

const PAGES: [Tab; 12] = [
    Tab::Dashboard,
    Tab::Traffic,
    Tab::Intercept,
    Tab::WebSockets,
    Tab::TargetMap,
    Tab::Repeater,
    Tab::Intruder,
    Tab::Sessions,
    Tab::Decoder,
    Tab::Comparer,
    Tab::Extensions,
    Tab::Settings,
];

/// Clicks, types and scrolls at random. Nothing of it may stop the program
/// or take long.
fn click_around(seed: u32) {
    // Browsers and password dialogs must not open. There are no programs here.
    let folder = home::home_dir().unwrap().join("bin");
    std::fs::create_dir_all(&folder).unwrap();
    let curl = std::process::Command::new("sh")
        .args(["-c", "command -v curl"])
        .output()
        .unwrap();
    let curl = String::from_utf8(curl.stdout).unwrap();
    pretended::close_all();
    let site = Site::https();
    let mut window = Window::open();
    window.visit(
        &[
            "/",
            "/json",
            "/api/orders/7?a=1",
            "/status/404",
            "/status/500",
            "/gzip",
        ]
        .map(|p| site.url(p)),
    );
    let mut socket = Socket::open(&window, &site, "/live");
    socket.receive().unwrap();
    socket.say("hello");
    // Everything stays on this computer.
    window.app.intruder.target_url = site.url("");
    window.app.repeater_tabs[0].target_host = "127.0.0.1".into();
    window.app.repeater_tabs[0].target_port = site.port.to_string();
    let target = crate::models::Target::from_url(&site.url("")).unwrap();
    let login = crate::net::Draft::new("GET /members/login HTTP/1.1\r\nHost: x", b"");
    let step = crate::session::Step::new(target, login, Some("HTTP/1.1 200 OK\r\n\r\nx=1".into()));
    window.app.sessions.add_step(step);
    assert!(!curl.is_empty());
    std::env::set_var("PATH", &folder);

    // `CLICKS=50000` for a long run, `CLICK_SEED=100` for other clicks.
    let number = |name: &str| {
        std::env::var(name)
            .ok()
            .and_then(|text| text.parse::<u32>().ok())
    };
    let steps = number("CLICKS").unwrap_or(3000);
    let seed = seed + number("CLICK_SEED").unwrap_or(0);
    let mut random = Random::new(seed);
    let mut pick = |count: usize| (random.next() * count as f64) as usize;
    let mut done = String::new();
    let started = Instant::now();
    let mut slowest = (0, String::new());
    for step in 0..steps {
        if step % 60 == 0 {
            let page = PAGES[pick(PAGES.len())];
            done = format!("page {}\n", crate::ui::shell::title(page));
            window.app.active_tab = page;
        }
        let texts = window.visible_places();
        // Mostly something that can be read, as that is where buttons are.
        let at = match pick(4) {
            0 => pos2(pick(1440) as f32, pick(900) as f32),
            _ if texts.is_empty() => pos2(700.0, 400.0),
            _ => texts[pick(texts.len())],
        };
        let button = |button, pressed| Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let key = |key, pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        const KEYS: [Key; 9] = [
            Key::Enter,
            Key::Escape,
            Key::Tab,
            Key::ArrowDown,
            Key::ArrowUp,
            Key::Backspace,
            Key::Delete,
            Key::Home,
            Key::End,
        ];
        let events = match pick(12) {
            0..=5 => vec![
                button(PointerButton::Primary, true),
                button(PointerButton::Primary, false),
            ],
            6 => vec![
                button(PointerButton::Secondary, true),
                button(PointerButton::Secondary, false),
            ],
            7 => vec![button(PointerButton::Primary, pick(2) == 0)],
            8 => vec![Event::Scroll(egui::vec2(0.0, pick(400) as f32 - 200.0))],
            9 => vec![Event::Text(
                ["1", "§", "é", " ", "%", "\"", "0"][pick(7)].into(),
            )],
            10 => vec![Event::Paste(
                ["1\n2\n3", "%31%32", "e30=", "\u{1F600}", "{\"a\": 1}"][pick(5)].into(),
            )],
            _ => {
                let chosen = KEYS[pick(KEYS.len())];
                vec![key(chosen, true), key(chosen, false)]
            }
        };
        let _ = writeln!(done, "{step} at {at:?}: {events:?}");
        window.app.intruder.parallel = window.app.intruder.parallel.min(8);
        let before = Instant::now();
        let is_ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            window.frame(vec![Event::PointerMoved(at)]);
            window.frame(events);
            window.frame(vec![]);
        }));
        assert!(
            is_ok.is_ok(),
            "seed {seed} stopped the program after\n{done}"
        );
        let time = before.elapsed().as_millis();
        if time > slowest.0 {
            let page = crate::ui::shell::title(window.app.active_tab);
            slowest = (
                time,
                format!(
                    "{page}: {}\n{}",
                    done.lines().last().unwrap_or(""),
                    window.read()
                ),
            );
        }
    }
    println!(
        "{} ms, the slowest step {} ms: {}",
        started.elapsed().as_millis(),
        slowest.0,
        slowest.1
    );
    // Nothing waits for anything, so even a busy computer is faster.
    assert!(
        slowest.0 < at_most(std::time::Duration::from_millis(1500)).as_millis(),
        "three pictures took {} ms: {}",
        slowest.0,
        slowest.1
    );
}

#[test]
#[ignore = "a scenario"]
fn clicking_on_everything_1() {
    click_around(1);
}

#[test]
#[ignore = "a scenario"]
fn clicking_on_everything_2() {
    click_around(2);
}

#[test]
#[ignore = "a scenario"]
fn clicking_on_everything_3() {
    click_around(3);
}

#[test]
#[ignore = "a scenario"]
fn clicking_on_everything_4() {
    click_around(4);
}

#[test]
#[ignore = "a scenario"]
fn many_clients_at_once() {
    let (plain, secure) = (Site::http(), Site::http2());
    let mut window = Window::open();
    window.go("History");
    let clients: Vec<_> = (0..24)
        .map(|i| {
            let site = if i % 2 == 0 { &plain } else { &secure };
            let urls: Vec<String> = (0..60)
                .map(|n| site.url(&format!("/client/{i}/{n}")))
                .collect();
            window.curl_later(&urls.iter().map(String::as_str).collect::<Vec<_>>())
        })
        .collect();
    for client in clients {
        let answer = client.join().unwrap();
        assert_eq!((answer.status, answer.error.as_str()), (200, ""));
    }
    window.wait("all of them", |w| w.app.history.entries.len() == 24 * 60);
    let mut paths: Vec<_> = window
        .app
        .history
        .entries
        .iter()
        .map(|e| e.path.clone())
        .collect();
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), 24 * 60);
    assert!(window.app.history.entries.iter().all(|e| {
        e.status_code == 200 && e.response_body == format!("You asked for {}", e.path).as_bytes()
    }));
}
