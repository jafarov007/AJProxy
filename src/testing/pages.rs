//! Draws every page with sample traffic.
//!
//! The scenarios `looks::light` and `looks::dark` compare them with the small
//! pictures in `looks/`, which are what somebody has looked at and approved.
//! After a change that is meant to be seen:
//!
//! `NEW_LOOKS=1 SCENARIOS=looks cargo test every_scenario`
//!
//! Large images, for example for the README, come from
//!
//! `SHOTS=<folder> cargo test shots -- --ignored`
//!
//! `PAGES` limits the pages, `DARK=1` takes the other look, `TURKISH=1` the
//! other language, of which it lists what was not translated, and `SCALE` sets
//! the pixels per point.

use egui::{pos2, vec2, Event, Pos2};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use crate::app::AJProxyApp;
use crate::grpc;
use crate::models::*;
use crate::net::Draft;
use crate::proxy::cert_installer::{self, Kind, Store};
use crate::proxy::{history, holding};
use crate::storage::JsonFile;
use crate::theme::Appearance;
use crate::ui::extensions::ExtensionsState;
use crate::ui::kit::{plural, say, t};
use crate::ui::target_map::Part;

use super::{orders_grpc, sample, Window, DRAWS_PAGES};

/// The side of the squares that become one pixel in `looks/`.
const SQUARE: usize = 8;
/// Computers may round colors differently.
const TOLERANCE: u8 = 2;

/// Draws pages into a folder, or compares them.
struct Camera {
    window: Window,
    folder: PathBuf,
    /// The approved pictures.
    looks: Option<PathBuf>,
    differences: Vec<String>,
}

impl std::ops::Deref for Camera {
    type Target = Window;
    fn deref(&self) -> &Window {
        &self.window
    }
}

impl std::ops::DerefMut for Camera {
    fn deref_mut(&mut self) -> &mut Window {
        &mut self.window
    }
}

impl Camera {
    fn new(app: AJProxyApp, looks: Option<PathBuf>) -> Self {
        let number = |name: &str, usual: f32| {
            std::env::var(name)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(usual)
        };
        let mut window = Window::for_pictures(app);
        window.scale = number("SCALE", 1.0);
        window.size = vec2(number("WIDTH", 1440.0), number("HEIGHT", 900.0));
        Self {
            window,
            folder: std::env::var("SHOTS")
                .unwrap_or_else(|_| "target/shots".into())
                .into(),
            looks,
            differences: vec![],
        }
    }

    fn shoot(&mut self, name: &str, pointer: Option<Pos2>) {
        let pointer = pointer.map_or(Event::PointerGone, Event::PointerMoved);
        self.frame(vec![pointer]);
        for _ in 0..4 {
            self.frame(vec![]);
        }
        let file = format!("{name}.png");
        match self.looks.clone() {
            Some(looks) => self.compare(&looks, &file),
            None => {
                let path = self.folder.join(file);
                self.save_picture(&path);
            }
        }
        crate::ui::toast::clear(&self.window.ctx);
    }

    fn compare(&mut self, looks: &Path, file: &str) {
        let picture = self.picture();
        let small = picture.shrink(SQUARE);
        let approved = looks.join(file);
        if std::env::var("NEW_LOOKS").is_ok() {
            std::fs::create_dir_all(looks).unwrap();
            return small.save(&approved);
        }
        let known = raster::Image::open(&approved);
        let problem = match known.map(|known| small.differences(&known, TOLERANCE)) {
            None => "has no approved picture".to_string(),
            Some(None) => "has another size".to_string(),
            Some(Some(places)) if places.is_empty() => return,
            Some(Some(places)) => {
                let [x, y] = places[0].map(|at| at * SQUARE);
                format!("differs in {} squares, the first at {x},{y}", places.len())
            }
        };
        let look = looks.file_name().unwrap().to_string_lossy();
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/scenarios")
            .join(format!("{look}-{file}"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        picture.save(&path);
        self.differences
            .push(format!("{look}/{file} {problem}, see {}", path.display()));
    }
}

#[test]
#[ignore = "draws images, see the top of the file"]
fn shots() {
    draw(std::env::var("DARK").is_ok(), None);
    println!("{}", crate::lang::missed().join("\n"));
}

/// Fails if a page no longer looks as it was approved.
pub fn compare(is_dark: bool) {
    let look = if is_dark { "dark" } else { "light" };
    let looks = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/testing/looks")
        .join(look);
    let differences = draw(is_dark, Some(looks));
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}

fn draw(is_dark: bool, looks: Option<PathBuf>) -> Vec<String> {
    let is_wanted = |name: &str| {
        std::env::var("PAGES").map_or(true, |pages| pages.split(',').any(|page| page == name))
    };
    DRAWS_PAGES.store(true, Ordering::Relaxed);
    *PRETENDED_NOW.lock().unwrap() = millis("2026-12-27 14:32:08.900");
    let store = |kind, profiles, trusted| Store {
        kind,
        profiles,
        trusted,
    };
    cert_installer::pretend(vec![
        store(Kind::System, 1, 1),
        store(Kind::Chrome, 1, 1),
        store(Kind::Firefox, 2, 0),
    ]);
    let nowhere = std::env::temp_dir().join("ajproxy-shots-without-files.json");
    let file = || JsonFile::open::<AppSettings>(nowhere.clone()).0;
    let settings = AppSettings {
        appearance: if is_dark {
            Appearance::Dark
        } else {
            Appearance::Light
        },
        language: match std::env::var("TURKISH").is_ok() {
            true => crate::lang::Language::Turkish,
            false => crate::lang::Language::English,
        },
        ..sample::settings()
    };
    let app = AJProxyApp::with(settings, sample::workspace(), file(), file());
    let mut camera = Camera::new(app, looks);

    if is_wanted("00-start") {
        camera.shoot("00-start", None);
    }
    sample::traffic()
        .into_iter()
        .for_each(history::push_captured_entry);
    sample::findings();
    if is_wanted("01-dashboard") {
        camera.shoot("01-dashboard", Some(pos2(1359.0, 150.0)));
    }
    camera.app.active_tab = Tab::Traffic;
    camera.app.selected_entry = Some(1284);
    let at = |time: &str| millis(&format!("2026-12-27 {time}")).unwrap();
    camera.app.filter_state.time = Some((at("14:32:06"), at("14:32:09")));
    if is_wanted("02-history") {
        camera.shoot("02-history", None);
        camera.click("Export");
        camera.shoot("02-history-menu", None);
        camera.key(egui::Key::Escape);
        let entries = camera.app.history.entries.clone();
        let newest = entries.iter().rev().filter(|e| e.id <= 1284);
        let marks = [
            (Some(MarkColor::Red), "works without a token"),
            (None, ""),
            (Some(MarkColor::Green), ""),
            (Some(MarkColor::Violet), ""),
            (None, "ask the team about this one"),
            (Some(MarkColor::Yellow), ""),
            (Some(MarkColor::Orange), ""),
            (Some(MarkColor::Blue), "id can be guessed"),
        ];
        for (entry, (color, note)) in newest.zip(marks) {
            let note = note.to_string();
            camera.app.marks.set(entry, Mark { color, note });
        }
        camera.shoot("02-history-marks", None);
        let row = camera.leftmost("works without a token");
        camera.right_click_at(row);
        camera.shoot("02-history-marks-menu", None);
        camera.key(egui::Key::Escape);
        camera.app.marks.clear();
    }
    camera.app.filter_state.time = None;
    camera.app.active_tab = Tab::Intercept;
    if is_wanted("03-intercept") {
        camera.app.intercept_state.enabled = true;
        camera.shoot("03-intercept-empty", None);
        sample::held(&mut camera.app.intercept_state.edits);
        camera.app.intercept_state.selected_paused_id = Some(1);
        camera.shoot("03-intercept", None);
        camera.app.intercept_state.view = MessageView::Hex;
        camera.shoot("03-intercept-hex", None);
        holding::REQUESTS.release(|_| true);
        camera.app.intercept_state.enabled = false;
    }
    camera.app.active_tab = Tab::TargetMap;
    if is_wanted("07-targetmap") {
        let origin = |host: &str| format!("https://{host}.acme.test");
        camera.app.target_map.collapsed = ["shop", "live", "cdn"].map(origin).into();
        camera.app.settings.scope.out_of_scope = [origin("cdn")].into();
        camera.app.target_map.selected = Some((origin("api"), "/api/orders/{id}".into()));
        for (host, path, count) in [
            ("api", "/api/orders", 2),
            ("api", "/api/orders/1042", 4),
            ("api", "/api/orders/1042/refund", 6),
            ("api", "/api/profile", 1),
            ("auth", "/oauth/token", 295),
        ] {
            let target = Target::from_url(&origin(host)).unwrap();
            (0..count).for_each(|_| crate::targets::note_test(&target, path, &[]));
        }
        camera.shoot("07-targetmap", Some(pos2(738.0, 340.0)));
        camera.app.settings.scope = Scope {
            only_allowed: true,
            allowed_hosts: "*.acme.test".into(),
            out_of_scope: [origin("cdn"), origin("live")].into(),
            ..Default::default()
        };
        camera.settle();
        camera.click("Scope: allowed hosts");
        camera.shoot("07-targetmap-scope", None);
        camera.key(egui::Key::Escape);
        camera.app.settings.scope = Scope::default();
        camera.app.target_map.part = Part::Crawler;
        camera.shoot("07-targetmap-crawler-empty", None);
        camera.app.settings.scope = Scope {
            only_allowed: true,
            allowed_hosts: "shop.acme.test".into(),
            ..Default::default()
        };
        camera.app.crawl.start = "https://shop.acme.test/".into();
        camera.app.crawl.crawl = Some(sample::crawl());
        camera.shoot("07-targetmap-crawler", None);
        let count = {
            let crawl = camera.app.crawl.crawl.as_ref().unwrap();
            let count = crawl.state().frontier.skipped_count;
            count
        };
        camera.click(&format!("{} {count}", t("Skipped")));
        camera.shoot("07-targetmap-crawler-skipped", None);
        camera
            .app
            .crawl
            .crawl
            .as_ref()
            .unwrap()
            .state()
            .needs_scripts = true;
        camera.app.crawl.crawl.as_ref().unwrap().stop();
        camera.click(&format!("{} 14", t("Pages")));
        camera.shoot("07-targetmap-crawler-scripts", None);
        camera.app.crawl = Default::default();
        camera.app.settings.scope = Scope::default();
        camera.app.target_map.part = Part::Apis;
        camera.shoot("07-targetmap-api-empty", None);
        let api = crate::openapi::read(sample::API.as_bytes(), None).unwrap();
        camera.app.apis.add(api);
        camera.app.apis.selected = Some(7);
        camera.shoot("07-targetmap-api", None);
        camera.app.target_map.part = Part::Visited;
    }
    camera.app.active_tab = Tab::Repeater;
    if is_wanted("08-repeater") {
        for name in ["Token exchange", "Profile"] {
            let mut tab = RepeaterTab::blank(1);
            tab.name = name.into();
            camera.app.repeater_tabs.push(tab);
        }
        sample::sends(&mut camera.app.repeater_tabs[0]);
        camera.shoot("08-repeater", None);
        for (tab, copies) in camera.app.repeater_tabs.iter_mut().zip(["5", "1"]) {
            (tab.in_group, tab.copies) = (true, copies.into());
            tab.target_host = "api.acme.test".into();
        }
        let tab = &mut camera.app.repeater_tabs[0];
        let is_shown = |send: &&mut RepeaterSend| Some(send.number) == tab.shown;
        let shown = tab.sends.iter_mut().find(is_shown).unwrap();
        shown.answer.as_mut().unwrap().spread = Some(crate::net::together::Spread {
            count: 6,
            packets: 1,
            took: Default::default(),
        });
        camera.shoot("08-repeater-group", None);
        for tab in &mut camera.app.repeater_tabs {
            tab.in_group = false;
        }
        camera.app.repeater_tabs[1].target_host.clear();
        camera.app.active_repeater_tab = 1;
        crate::ui::toast::toast(&camera.ctx, "Request copied");
        camera.shoot("08-repeater-empty", None);
        camera.app.active_repeater_tab = 0;
    }
    camera.app.active_tab = Tab::Intruder;
    if is_wanted("09-intruder") {
        camera.shoot("09-intruder-empty", None);
        sample::attack(&mut camera.app.intruder);
        camera.shoot("09-intruder", None);
        use crate::intruder::Change;
        let set = &mut camera.app.intruder.payload_sets[0];
        set.changes = vec![
            Change::Before("acme\\".into()),
            Change::Encode(crate::models::EncodingType::Base64),
        ];
        camera.shoot("09-intruder-steps", None);
        camera.app.intruder.payload_sets[0].changes.clear();
        camera.app.intruder.rules = vec![crate::extract::Rule {
            name: "error".into(),
            place: crate::extract::Place::Json,
            what: "error".into(),
        }];
        camera.settle();
        camera.click(&say("Values, {}", &[&1]));
        camera.shoot("09-intruder-values", None);
        camera.key(egui::Key::Escape);
        camera.app.intruder.rules.clear();
        camera.app.intruder.is_open = true;
        camera.app.intruder.attack = None;
        camera.shoot("09-intruder-detail", Some(pos2(730.0, 280.0)));
    }
    camera.app.active_tab = Tab::Decoder;
    if is_wanted("10-decoder") {
        camera.shoot("10-decoder-empty", None);
        camera.app.decoder_state.input = sample::token();
        camera.shoot("10-decoder", None);
        camera.click_at(pos2(1330.0, 148.0));
        camera.shoot("10-decoder-encode", None);
    }
    camera.app.active_tab = Tab::Comparer;
    if is_wanted("11-comparer") {
        camera.shoot("11-comparer-empty", None);
        let state = &mut camera.app.comparer_state;
        [state.left_text, state.right_text] = sample::answers();
        (state.left_label, state.right_label) = ("Response 1279".into(), "Response 1284".into());
        (state.is_editing, state.ignore_whitespace) = (false, true);
        camera.shoot("11-comparer", None);
        camera.app.comparer_state.diff_mode = DiffMode::Bytes;
        camera.shoot("11-comparer-bytes", None);
    }
    camera.app.active_tab = Tab::Sessions;
    if is_wanted("14-sessions") {
        camera.shoot("14-sessions-empty", None);
        camera.app.sessions = SessionsState::new(sample::sessions());
        camera.app.sessions.chosen = Some(crate::session::StepId {
            is_fresh: false,
            index: 1,
        });
        let list = &camera.app.sessions.list;
        crate::session::choose(list);
        let answers = list[0].steps.iter().zip([38, 214]).map(|(step, time)| {
            let answer = step.answer.clone().unwrap();
            let (head, body) = crate::net::message::split_text(&answer);
            let response = crate::net::Response {
                head: head.into(),
                body: body.into(),
            };
            (response, time)
        });
        crate::session::find(1).unwrap().pretend(answers.collect());
        camera.shoot("14-sessions", None);
        camera.app.sessions.part = SessionsPart::Access;
        camera.shoot("14-sessions-access-empty", None);
        sample::access(&mut camera.app.access);
        camera.shoot("14-sessions-access", None);
        camera.app.access = AccessState::default();
        camera.app.sessions = SessionsState::default();
    }
    camera.app.active_tab = Tab::Extensions;
    if is_wanted("12-extensions") {
        camera.app.extensions = ExtensionsState::with(sample::installed());
        camera.app.extensions.select(Some("secrets".into()));
        camera.app.settings.enabled_extensions = ["no-cache", "secrets", "security-headers"]
            .map(String::from)
            .into();
        camera.shoot("12-extensions", None);
        crate::extensions::output().findings.clear();
    }
    camera.app.active_tab = Tab::Settings;
    if is_wanted("13-settings") {
        sample::rules(&mut camera.app.settings);
        camera.shoot("13-settings", None);
        camera.click_at(pos2(1150.0, 397.0));
        camera.shoot("13-settings-menu", Some(pos2(1150.0, 397.0)));
        camera.click_at(pos2(700.0, 800.0));
        camera.app.settings.passthrough_hosts =
            "*.google.com, *.gstatic.com, *.ytimg.com, bank.example, pay-*.shop.example".into();
        camera.settle();
        camera.click(&plural(5, "host"));
        camera.shoot("13-settings-hosts", None);
        camera.app.settings.passthrough_hosts = "*.bank.example".into();
        camera.click_at(pos2(700.0, 800.0));
        camera.app.settings.listeners[0].transparent = true;
        camera.shoot("13-settings-transparent", None);
        camera.app.settings.listeners[0].capture_http3 = true;
        camera.shoot("13-settings-http3", None);
        camera.app.settings.listeners[0].capture_http3 = false;
        camera.app.settings.listeners[0].transparent = false;
    }
    camera.app.active_tab = Tab::WebSockets;
    if is_wanted("04-websockets") {
        camera.shoot("04-websockets-empty", None);
        let (live, answer) = sample::sockets();
        camera.app.ws_history_state.selected_connection_id = Some(live);
        camera.app.ws_history_state.selected_frame_id = Some(answer);
        camera.shoot("04-websockets", None);
        camera.click_at(pos2(1383.0, 73.0));
        camera.shoot("04-websockets-menu", None);
        camera.click_at(pos2(700.0, 860.0));
        camera.app.ws_history_state.selected_connection_id = None;
        camera.app.ws_history_state.selected_frame_id = Some(answer);
        camera.app.ws_history_state.payload_view = PayloadView::Hex;
        camera.shoot("04-websockets-all", Some(pos2(200.0, 240.0)));
        camera.app.ws_sub_tab = WsSubTab::Intercept;
        camera.app.ws_intercept_state.enabled = true;
        camera.shoot("05-websockets-intercept-empty", None);
        holding::choose_frame_hosts(vec!["live.acme.test".into()]);
        sample::held_frames(live, &mut camera.app.ws_intercept_state);
        camera.shoot("05-websockets-intercept", None);
        camera.click_at(pos2(530.0, 73.0));
        camera.shoot("05-websockets-intercept-menu", None);
        camera.click_at(pos2(700.0, 860.0));
        holding::FRAMES.release(|_| true);
        holding::choose_frame_hosts(vec![]);
        camera.app.ws_sub_tab = WsSubTab::Repeater;
        camera.shoot("06-websockets-repeater-empty", None);
        camera.app.ws_repeater_tabs = sample::conversation();
        camera.shoot("06-websockets-repeater", None);
        camera.app.ws_repeater_tabs[0].shown = Some(5);
        camera.shoot("06-websockets-repeater-message", None);
    }
    camera.app.active_tab = Tab::Scanner;
    if is_wanted("15-scanner") {
        crate::extensions::output().findings.clear();
        crate::scanner::restart();
        camera.shoot("15-scanner-empty", None);
        let careless = sample::careless();
        crate::scanner::show(&careless);
        careless.into_iter().for_each(history::push_captured_entry);
        camera.settle();
        let list = camera.app.scanner.issues.list.clone();
        let chosen = list.iter().find(|i| i.title.starts_with("Database error"));
        camera.app.scanner.selected = chosen.map(|issue| issue.key.clone());
        camera.shoot("15-scanner", None);
        camera.click("Checks");
        camera.shoot("15-scanner-checks", None);
        camera.key(egui::Key::Escape);
        crate::scanner::restart();
    }
    if is_wanted("18-scan") {
        use crate::ui::scanner::Part;
        let scope = camera.app.settings.scope.clone();
        camera.app.scanner.part = Part::Request;
        camera.shoot("18-scan-empty", None);
        camera.app.scanner.probe.plan = Some(sample::scan_plan("GET"));
        camera.shoot("18-scan-plan", None);
        camera.app.scanner.probe.plan = Some(sample::scan_plan("POST"));
        camera.shoot("18-scan-changes", None);
        let plan = sample::scan_plan("GET");
        camera.app.settings.scope.only_allowed = true;
        camera.app.settings.scope.set(&plan.target, true);
        let scan = crate::probe::Scan::prepare(plan.clone(), &camera.app.settings.scope);
        {
            let mut state = scan.state();
            (state.sent, state.done, state.status) = (19, 2, 200);
            state.now = "page: Redirect to any other site".into();
        }
        let probe = &mut camera.app.scanner.probe;
        probe.plan = Some(plan);
        probe.scan = Some(scan);
        sample::scan_findings()
            .into_iter()
            .for_each(|own| probe.add(own));
        camera.shoot("18-scan", None);
        camera.app.scanner.probe = Default::default();
        camera.app.scanner.part = Part::Traffic;
        camera.app.settings.scope = scope;
    }
    if is_wanted("16-graphql") {
        history::clear_captured_entries();
        sample::graphql()
            .into_iter()
            .for_each(history::push_captured_entry);
        camera.app.filter_state.time = None;
        camera.app.active_tab = Tab::Traffic;
        camera.app.selected_entry = Some(4005);
        camera.shoot("16-graphql-history", None);
        let place = "/graphql mutation RefundOrder".to_string();
        let origin = "https://graph.acme.test".to_string();
        camera.app.target_map.selected = Some((origin, place));
        camera.app.active_tab = Tab::TargetMap;
        camera.app.target_map.made_from = None;
        camera.shoot("16-graphql-targetmap", None);
        camera.app.target_map.part = Part::Apis;
        let from = Some("https://graph.acme.test/graphql");
        let api = crate::openapi::read(sample::SCHEMA.as_bytes(), from).unwrap();
        camera.app.apis.add(api);
        camera.app.apis.selected = Some(6);
        camera.shoot("16-graphql-schema", None);
        camera.app.active_tab = Tab::Traffic;
        camera.app.repeater_tabs.clear();
        camera.settle();
        let row = camera.leftmost("mutation RefundOrder");
        camera.right_click_at(row);
        camera.click("Send to Repeater");
        let entry = sample::graphql().pop().unwrap();
        let text = entry.raw_response();
        let tab = camera.app.repeater_tabs.last_mut().unwrap();
        tab.sends.push(RepeaterSend {
            number: 1,
            draft: tab.draft.clone(),
            target: tab.target().url(),
            answer: Some(RepeaterAnswer {
                call: None,
                numbered: None,
                indented: crate::codec::json::indent_message(&text),
                text,
                status: 200,
                size: entry.length,
                duration_ms: entry.duration_ms,
                is_error: false,
                session: None,
                spread: None,
            }),
        });
        tab.shown = Some(1);
        camera.shoot("16-graphql-repeater", None);
        let (connection, answer) = sample::news();
        camera.app.ws_history_state = WsHistoryState {
            selected_connection_id: Some(connection),
            selected_frame_id: Some(answer),
            ..Default::default()
        };
        camera.app.active_tab = Tab::WebSockets;
        camera.app.ws_sub_tab = WsSubTab::History;
        camera.shoot("16-graphql-socket", None);
        camera.click_nth("Stock", 0);
        camera.shoot("16-graphql-socket-question", None);
        camera.click_nth("Repeater", 1);
        camera.shoot("16-graphql-socket-repeater", None);
        camera.click(&say("Handshake, {}", &[&plural(3, "header")]));
        camera.shoot("16-graphql-socket-handshake", None);
        camera.click(&say("Handshake, {}", &[&plural(3, "header")]));
        let question = sample::cable();
        camera.app.ws_history_state = WsHistoryState {
            selected_connection_id: Some(connection + 1),
            selected_frame_id: Some(question),
            ..Default::default()
        };
        camera.app.ws_sub_tab = WsSubTab::History;
        camera.shoot("16-graphql-socket-cable", None);
    }
    if is_wanted("17-grpc") {
        history::clear_captured_entries();
        let entries = sample::grpc();
        entries
            .iter()
            .cloned()
            .for_each(history::push_captured_entry);
        camera.app.filter_state.time = None;
        camera.app.active_tab = Tab::Traffic;
        camera.app.selected_entry = Some(4105);
        camera.shoot("17-grpc-history", None);
        camera.app.repeater_tabs.clear();
        camera.settle();
        let row = camera.leftmost("/shop.v1.Orders/Refund");
        camera.right_click_at(row);
        camera.click("Send to Repeater");
        camera.shoot("17-grpc-numbers", None);
        let from = Some("https://api.acme.test");
        let api = crate::openapi::read(orders_grpc::SCHEMA, from).unwrap();
        camera.app.apis.add(api);
        let tab = camera.app.repeater_tabs.last_mut().unwrap();
        for (number, entry) in [(1, &entries[3]), (2, &entries[4])] {
            tab.draft = Draft::new(&entry.request_headers, &entry.request_body);
            tab.sends.push(RepeaterSend {
                number,
                draft: tab.draft.clone(),
                target: tab.target().url(),
                answer: Some(RepeaterAnswer {
                    text: entry.raw_response(),
                    numbered: None,
                    indented: None,
                    status: 200,
                    call: grpc::status(&entry.response_headers, &entry.response_body),
                    size: entry.length,
                    duration_ms: entry.duration_ms,
                    is_error: false,
                    session: None,
                    spread: None,
                }),
            });
        }
        tab.shown = Some(2);
        camera.shoot("17-grpc-repeater", None);
        camera.app.active_tab = Tab::TargetMap;
        camera.app.target_map.part = Part::Apis;
        // It would wait for a second before it counts again.
        camera.app.target_map.made_from = None;
        camera.app.apis.selected = Some(2);
        camera.shoot("17-grpc-schema", None);
    }
    camera.differences
}
