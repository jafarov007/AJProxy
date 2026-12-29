//! Starting, leaving and coming back, and the pages around the tools.

use egui::Key;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::process;
use crate::testing::*;

const HERE: &str = "testing::scenarios::start::";

/// Runs a part of a scenario in its own process with the same home folder.
fn run_part(name: &str) {
    let ports = std::env::var("SCENARIO_PORTS").unwrap().parse().unwrap();
    let home = home::home_dir().unwrap();
    let output = process(&format!("{HERE}{name}"), &home, ports)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && text.contains("1 passed"),
        "{name}: {text}"
    );
}

fn marker() -> PathBuf {
    home::home_dir().unwrap().join("ready")
}

/// Leaves something on every page that is kept.
fn work(window: &mut Window) {
    let site = Site::http();
    window.visit(&[site.url("/json"), site.url("/api/orders/7")]);
    let mut socket = Socket::open(window, &site, "/live");
    socket.receive().unwrap();
    socket.say("remember this");
    socket.receive().unwrap();
    window.go("Repeater");
    window.edit("GET / HTTP/1.1", "GET /kept-tab HTTP/1.1");
    window.go("Intruder");
    window.edit("POST /login", "POST /kept-attack");
    window.go("Settings");
    window.click("Light");
    window.click("Add header");
    window.fill_last("Header", "X-Kept");
    window.fill("Value", "kept-value");
    window.click("Add rule");
    window.fill("Find", "curl/");
    window.fill("Replace with", "kept-rule/");
    window.go("Extensions");
    let row = window.topmost("Always load anew");
    window.click_at(egui::pos2(window.leftmost("On").x, row.y));
    window.wait("everything", |w| {
        w.app.ws_frames.entries.len() == 3 && w.app.history.entries.len() == 3
    });
}

fn check_all_is_there(window: &mut Window) {
    assert!(crate::theme::pal().is_light);
    window.go("History");
    window.wait_for("/api/orders/7");
    window.click("/json");
    window.must_see(&["\"note\": \"thank you\""]);
    window.go("WebSockets");
    window.wait_for("remember this");
    assert_eq!(window.app.ws_connections.len(), 1, "it is there twice");
    window.must_not_see(&["open "]);
    window.go("Repeater");
    window.must_see(&["GET /kept-tab HTTP/1.1"]);
    window.go("Intruder");
    window.must_see(&["POST /kept-attack"]);
    window.go("Settings");
    window.must_see(&["kept-value", "kept-rule/"]);
    // It is not only shown, it also works.
    let site = Site::http();
    window.curl(&["-H", "If-None-Match: x", &site.url("/after-start")]);
    let head = site.wait_for("/after-start").head;
    assert!(
        head.contains("X-Kept: kept-value") && head.contains("User-Agent: kept-rule/"),
        "{head}"
    );
    assert!(!head.contains("If-None-Match"), "{head}");
}

#[test]
#[ignore = "a scenario"]
fn everything_is_there_after_a_restart() {
    run_part("part_work_and_leave");
    run_part("part_come_back");
}

#[test]
#[ignore = "started by another scenario"]
fn part_work_and_leave() {
    let mut window = Window::open();
    work(&mut window);
    window.app.close();
    if let Some(folder) = std::env::var_os("KEEP_FILES").map(PathBuf::from) {
        std::fs::create_dir_all(&folder).unwrap();
        for name in KEPT {
            std::fs::copy(crate::storage::dir().join(name), folder.join(name)).unwrap();
        }
    }
}

#[test]
#[ignore = "a scenario"]
fn marks_are_there_after_a_restart() {
    run_part("part_mark_and_leave");
    run_part("part_find_the_mark");
}

#[test]
#[ignore = "started by another scenario"]
fn part_mark_and_leave() {
    let site = Site::http();
    let mut window = Window::open();
    window.visit(&[site.url("/json"), site.url("/moved")]);
    window.go("History");
    window.right_click("/json");
    window.fill("Note", "look at this again");
    window.app.close();
}

#[test]
#[ignore = "started by another scenario"]
fn part_find_the_mark() {
    let mut window = Window::open();
    window.go("History");
    window.wait_for("look at this again");
    let id = window.entry("/json").id;
    assert_eq!(window.app.marks.get(id).unwrap().note, "look at this again");
}

#[test]
#[ignore = "a scenario"]
fn the_language_is_kept() {
    run_part("part_choose_turkish");
    run_part("part_read_turkish");
}

#[test]
#[ignore = "started by another scenario"]
fn part_choose_turkish() {
    let site = Site::http();
    let mut window = Window::open();
    window.visit(&[site.url("/json")]);
    window.go("Settings");
    window.must_see(&["Proxy listeners"]);
    window.click("Türkçe");
    window.must_see(&["Proxy listener'ları", "CA sertifikası", "Tarayıcı aç"]);
    window.must_not_see(&["Proxy listeners", "CA certificate", "Open browser"]);
    window.app.close();
}

#[test]
#[ignore = "started by another scenario"]
fn part_read_turkish() {
    let mut window = Window::open();
    window.go("History");
    window.wait_for("/json");
    window.click("/json");
    // What was captured stays as it is, only the program is translated.
    window.must_see(&["Geçmiş", "İstek", "Yanıt", "\"note\": \"thank you\""]);
    let page = window.curl(&["http://ajproxy/"]).text();
    assert!(
        page.contains("lang=\"tr\"") && page.contains("AJProxy çalışıyor"),
        "{page}"
    );
    // A tab can have a name that the program uses as well.
    window.go("Repeater");
    window.app.repeater_tabs[0].name = "Delete".into();
    window.settle();
    window.must_see(&["Delete"]);
    window.go("Settings");
    window.click("English");
    window.must_see(&["Proxy listeners", "Open browser"]);
    let page = window.curl(&["http://ajproxy/"]).text();
    assert!(page.contains("AJProxy is running"), "{page}");
}

#[test]
#[ignore = "a scenario"]
fn the_last_project_is_opened_again() {
    run_part("part_leave_a_project_open");
    run_part("part_find_the_project");
}

#[test]
#[ignore = "started by another scenario"]
fn part_leave_a_project_open() {
    let site = Site::http();
    let mut window = Window::open();
    window.visit(&[site.url("/in-the-first")]);
    window.go("Settings");
    window.fill("New project", "Acme");
    window.click("Create");
    window.visit(&[site.url("/in-acme")]);
    window.app.close();
}

#[test]
#[ignore = "started by another scenario"]
fn part_find_the_project() {
    let mut window = Window::open();
    window.go("History");
    window.wait_for("/in-acme");
    window.must_see(&["Acme"]);
    window.must_not_see(&["/in-the-first"]);
    window.app.close();

    // Somebody has deleted the folder.
    std::fs::remove_dir_all(crate::storage::project_dir("Acme")).unwrap();
    let mut window = Window::open();
    window.go("History");
    window.wait_for("/in-the-first");
}

const KEPT: [&str; 4] = [
    "http_history.dat",
    "websocket_history.dat",
    "workspace.json",
    "settings.json",
];

/// `src/testing/kept` holds the files that every version with another format
/// left behind after `work`. For a new one, run this scenario once with
/// `KEEP_FILES` set to a new folder there.
#[test]
#[ignore = "a scenario"]
fn files_of_earlier_versions_are_read() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/testing/kept");
    let versions: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert!(!versions.is_empty());
    for version in versions {
        let dir = crate::storage::dir();
        std::fs::create_dir_all(&dir).unwrap();
        for name in KEPT {
            std::fs::copy(version.join(name), dir.join(name)).unwrap();
        }
        // The port is the one of the test that wrote the files.
        let mut settings: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("settings.json")).unwrap()).unwrap();
        let port: u16 = std::env::var("SCENARIO_PORTS").unwrap().parse().unwrap();
        settings["listeners"][0]["bind_port"] = port.into();
        std::fs::write(dir.join("settings.json"), settings.to_string()).unwrap();
        run_part("part_come_back");
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        let is_unreadable =
            |name: &std::ffi::OsString| name.to_string_lossy().contains("unreadable");
        assert!(!left.iter().any(is_unreadable), "{version:?}: {left:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
#[ignore = "started by another scenario"]
fn part_come_back() {
    let mut window = Window::open();
    check_all_is_there(&mut window);
}

#[test]
#[ignore = "a scenario"]
fn a_crash_loses_nothing_that_was_saved() {
    let ports = std::env::var("SCENARIO_PORTS").unwrap().parse().unwrap();
    let name = format!("{HERE}part_work_and_wait");
    let mut child = process(&name, &home::home_dir().unwrap(), ports)
        .spawn()
        .unwrap();
    let started = Instant::now();
    while !marker().exists() {
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "it never got ready"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // Not even a signal that could be handled.
    child.kill().unwrap();
    child.wait().unwrap();
    run_part("part_come_back");
}

#[test]
#[ignore = "started by another scenario"]
fn part_work_and_wait() {
    let mut window = Window::open();
    work(&mut window);
    // Settings are saved every two seconds.
    let started = Instant::now();
    while started.elapsed() < Duration::from_millis(2300) {
        window.settle();
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::write(marker(), "").unwrap();
    std::thread::sleep(Duration::from_secs(120));
}

#[test]
#[ignore = "a scenario"]
fn a_second_window_says_that_it_cannot_save() {
    let _window = Window::open();
    run_part("part_second_window");
}

#[test]
#[ignore = "started by another scenario"]
fn part_second_window() {
    let window = Window::open();
    window.must_see(&["Traffic is not saved", "Not on 127.0.0.1"]);
}

#[test]
#[ignore = "a scenario"]
fn damaged_files_are_put_aside() {
    let dir = crate::storage::dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("workspace.json"), "{ broken").unwrap();
    std::fs::write(dir.join("http_history.dat"), [7; 5000]).unwrap();
    std::fs::write(dir.join("websocket_history.dat"), b"AJPROXY1\x05\0\0\0half").unwrap();
    let mut window = Window::open();
    window.must_see(&[
        "The open tabs could not be read",
        "Some saved traffic is damaged",
    ]);
    // Confirmations come and go, the problems stay to be read.
    window.go("Repeater");
    window.click(crate::ui::kit::icon::COPY);
    window.must_see(&[
        "copied",
        "The open tabs could not be read",
        "Some saved traffic is damaged",
    ]);
    assert_eq!(
        std::fs::read_to_string(dir.join("workspace.broken.json")).unwrap(),
        "{ broken"
    );
    assert_eq!(
        std::fs::read(dir.join("http_history.unreadable-1.dat")).unwrap(),
        [7; 5000]
    );
    let site = Site::http();
    window.visit(&[site.url("/works")]);
}

#[test]
#[ignore = "a scenario"]
fn nothing_is_kept_when_that_is_turned_off() {
    let site = Site::http();
    let mut window = Window::open();
    window.visit(&[site.url("/secret")]);
    window.go("Settings");
    window.click("Keep traffic and open tabs between starts");
    let dir = crate::storage::dir();
    window.wait("the files to go away", |_| {
        !dir.join("http_history.dat").exists()
    });
    window.curl(&[&site.url("/secret2")]);
    window.app.close();
    for name in [
        "http_history.dat",
        "websocket_history.dat",
        "workspace.json",
    ] {
        assert!(!dir.join(name).exists(), "{name}");
    }
}

#[test]
#[ignore = "a scenario"]
fn the_window_goes_on_while_much_traffic_is_deleted() {
    let mut window = Window::open();
    window.go("Settings");
    let mut noise = vec![0; 2 << 20];
    openssl::rand::rand_bytes(&mut noise).unwrap();
    let much = || {
        for _ in 0..25 {
            let mut entry = sample::traffic().swap_remove(0);
            entry.id = crate::proxy::history::next_entry_id();
            entry.response_body = noise.clone();
            crate::proxy::history::push_captured_entry(entry);
        }
    };
    let file = crate::storage::dir().join("http_history.dat");
    let keep = "Keep traffic and open tabs between starts";
    // The last one wins, however fast somebody clicks.
    for _ in 0..3 {
        much();
        window.click(keep);
        window.click(keep);
    }
    window.wait("the file", |_| file.exists());
    much();
    window.click(keep);
    window.app.close();
    assert!(!file.exists());
    window.app.settings.keep_traffic = true;
    window.settle();
    window.wait("the file", |_| {
        std::fs::metadata(&file).is_ok_and(|own| own.len() > 1 << 20)
    });
}

#[test]
#[ignore = "a scenario"]
#[cfg(unix)]
fn nobody_else_can_read_the_files() {
    use std::os::unix::fs::PermissionsExt;
    let mut window = Window::open();
    work(&mut window);
    window.app.close();
    for name in [
        "http_history.dat",
        "websocket_history.dat",
        "workspace.json",
        "settings.json",
        "ca_key_v2.pem",
    ] {
        let mode = std::fs::metadata(crate::storage::dir().join(name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
}

#[test]
#[ignore = "a scenario"]
fn keys_open_the_pages() {
    let mut window = Window::open();
    let keys = [
        Key::Num1,
        Key::Num2,
        Key::Num3,
        Key::Num4,
        Key::Num5,
        Key::Num6,
        Key::Num7,
        Key::Num8,
        Key::Num9,
        Key::Num0,
    ];
    let mut titles = vec![];
    for key in keys {
        window.ctrl(key);
        titles.push(window.read().lines().next().unwrap().to_string());
    }
    for (title, line) in [
        "Dashboard",
        "HTTP history",
        "Intercept",
        "WebSockets",
        "Target map",
        "Repeater",
        "Intruder",
        "Decoder",
        "Comparer",
        "Sessions",
    ]
    .iter()
    .zip(&titles)
    {
        assert!(line.ends_with(title), "{title}: {titles:?}");
    }
    window.click(&format!("127.0.0.1:{}", window.port()));
    window.must_see(&["Proxy listeners"]);
}

#[test]
#[ignore = "a scenario"]
fn the_dashboard_leads_to_the_traffic() {
    let site = Site::http();
    let mut window = Window::open();
    window.must_see(&["No client yet", "Listening", "Nothing sent yet"]);
    window.click("Copy address");
    assert_eq!(window.copied, format!("127.0.0.1:{}", window.port()));
    window.click("Connect a phone");
    window.must_see(&["Phone or another device"]);
    window.visit(&["/json", "/status/404", "/status/500", "/api/orders/1"].map(|p| site.url(p)));
    window.go("Dashboard");
    window.wait_for("1 server error on 127.0.0.1");
    window.click("Show");
    window.must_see(&["HTTP history", "/status/500"]);
    window.must_not_see(&["/status/404"]);
    window.go("Dashboard");
    window.click("4xx client error ");
    window.must_see(&["/status/404"]);
    window.must_not_see(&["/status/500"]);
    window.go("Dashboard");
    window.click("/api/orders/1");
    window.must_see(&["\"currency\": \"EUR\""]);
    window.go("Dashboard");
    window.click("Open history");
    window.must_see(&["/json", "/status/404", "/status/500"]);
}

#[test]
#[ignore = "a scenario"]
fn small_and_large_windows_show_every_page() {
    let site = Site::http();
    let mut window = Window::open();
    window.visit(&[site.url("/json"), site.url("/status/500")]);
    for (width, height, scale) in [
        (940.0, 600.0, 1.0),
        (1280.0, 720.0, 1.5),
        (2560.0, 1440.0, 1.0),
        (1440.0, 900.0, 2.0),
    ] {
        window.size = egui::vec2(width, height);
        window.scale = scale;
        window.settle();
        for page in [
            "Dashboard",
            "History",
            "Intercept",
            "WebSockets",
            "Target map",
            "Repeater",
            "Intruder",
            "Decoder",
            "Comparer",
            "Extensions",
            "Settings",
        ] {
            window.go(page);
            assert!(!window.read().is_empty());
        }
    }
}
