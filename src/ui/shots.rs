//! Draws every page with sample traffic into images, to compare them with
//! the design. Run it on its own, since it fills the shared history:
//!
//! `SHOTS=<folder> cargo test shots -- --ignored`
//!
//! `PAGES` limits the pages, `DARK=1` takes the other look and `SCALE` sets
//! the pixels per point.

use egui::{pos2, vec2, Event, Pos2, RawInput, Rect};
use std::path::PathBuf;
use std::sync::atomic::Ordering;

use crate::app::AJProxyApp;
use crate::models::*;
use crate::proxy::cert_installer::{self, Kind, Store};
use crate::proxy::{listener, store};
use crate::storage::JsonFile;
use crate::theme::Appearance;
use crate::ui::extensions::ExtensionsState;

mod sample;

struct Camera {
    ctx: egui::Context,
    screen: raster::Screen,
    app: AJProxyApp,
    scale: f32,
    size: egui::Vec2,
    folder: PathBuf,
    time: f64,
}

impl Camera {
    fn new(app: AJProxyApp) -> Self {
        let number = |name: &str, usual: f32| {
            std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(usual)
        };
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        crate::theme::follow(&ctx, app.settings.appearance, false);
        Self {
            ctx,
            screen: raster::Screen::default(),
            app,
            scale: number("SCALE", 1.0),
            size: vec2(number("WIDTH", 1440.0), number("HEIGHT", 900.0)),
            folder: std::env::var("SHOTS").unwrap_or_else(|_| "target/shots".into()).into(),
            time: 0.0,
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 0.2;
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        if let Some(viewport) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
            viewport.native_pixels_per_point = Some(self.scale);
        }
        self.ctx.set_pixels_per_point(self.scale);
        let app = &mut self.app;
        let output = self.ctx.run(input, |ctx| app.show(ctx));
        self.screen.update(&output.textures_delta);
        output
    }

    fn click(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        for pressed in [true, false] {
            self.frame(vec![Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            }]);
        }
    }

    fn shoot(&mut self, name: &str, pointer: Option<Pos2>) {
        let pointer = pointer.map_or(Event::PointerGone, Event::PointerMoved);
        self.frame(vec![pointer]);
        for _ in 0..4 {
            self.frame(vec![]);
        }
        let output = self.frame(vec![]);
        let shapes = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let size = [self.size.x, self.size.y].map(|v| (v * self.scale) as usize);
        std::fs::create_dir_all(&self.folder).unwrap();
        self.screen
            .draw(&shapes, size, self.scale)
            .save(&self.folder.join(format!("{name}.png")));
    }
}

#[test]
#[ignore = "draws images, see the top of the file"]
fn shots() {
    let is_wanted = |name: &str| {
        std::env::var("PAGES").map_or(true, |pages| pages.split(',').any(|page| page == name))
    };
    listener::PRETEND.store(true, Ordering::Relaxed);
    *PRETENDED_NOW.lock().unwrap() = millis("2026-12-27 14:32:08.900");
    let store = |kind, profiles, trusted| Store { kind, profiles, trusted };
    cert_installer::pretend(vec![
        store(Kind::System, 1, 1),
        store(Kind::Chrome, 1, 1),
        store(Kind::Firefox, 2, 0),
    ]);
    let nowhere = std::env::temp_dir().join("ajproxy-shots-without-files.json");
    let file = || JsonFile::open::<AppSettings>(nowhere.clone()).0;
    let is_dark = std::env::var("DARK").is_ok();
    let settings = AppSettings {
        appearance: if is_dark { Appearance::Dark } else { Appearance::Light },
        ..sample::settings()
    };
    let app = AJProxyApp::with(settings, sample::workspace(), file(), file());
    let mut camera = Camera::new(app);

    if is_wanted("00-start") {
        camera.shoot("00-start", None);
    }
    sample::traffic().into_iter().for_each(store::push_captured_entry);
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
    }
    camera.app.filter_state.time = None;
    camera.app.active_tab = Tab::Intercept;
    if is_wanted("03-intercept") {
        camera.app.intercept_state.enabled = true;
        camera.shoot("03-intercept-empty", None);
        sample::held(&mut camera.app.intercept_state.edits);
        camera.app.intercept_state.selected_paused_id = Some(1);
        camera.shoot("03-intercept", None);
        camera.app.intercept_state.as_hex = true;
        camera.shoot("03-intercept-hex", None);
        store::PENDING_INTERCEPTS.lock().unwrap().clear();
        camera.app.intercept_state.enabled = false;
    }
    camera.app.active_tab = Tab::SiteMap;
    if is_wanted("07-targetmap") {
        let origin = |host: &str| format!("https://{host}.acme.test");
        camera.app.target_map.collapsed = ["shop", "live", "cdn"].map(origin).into();
        camera.app.settings.out_of_scope = [origin("cdn")].into();
        camera.app.target_map.selected = Some((origin("api"), "/api/orders/{id}".into()));
        for (host, path, count) in [
            ("api", "/api/orders", 2),
            ("api", "/api/orders/1042", 4),
            ("api", "/api/orders/1042/refund", 6),
            ("api", "/api/profile", 1),
            ("auth", "/oauth/token", 295),
        ] {
            let target = Target::from_url(&origin(host)).unwrap();
            (0..count).for_each(|_| crate::targets::note_test(&target, path));
        }
        camera.shoot("07-targetmap", Some(pos2(738.0, 340.0)));
        camera.app.settings.out_of_scope.clear();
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
        camera.app.active_repeater_tab = 1;
        crate::ui::toast::toast(&camera.ctx, "Request copied");
        camera.shoot("08-repeater-empty", None);
        camera.app.active_repeater_tab = 0;
    }
    camera.app.active_tab = Tab::BruteForce;
    if is_wanted("09-intruder") {
        camera.shoot("09-intruder-empty", None);
        sample::attack(&mut camera.app.bruteforce_state);
        camera.shoot("09-intruder", None);
        camera.app.bruteforce_state.is_open = true;
        camera.app.bruteforce_state.attack = None;
        camera.shoot("09-intruder-detail", Some(pos2(730.0, 280.0)));
    }
    camera.app.active_tab = Tab::Decoder;
    if is_wanted("10-decoder") {
        camera.shoot("10-decoder-empty", None);
        camera.app.decoder_state.input = sample::token();
        camera.shoot("10-decoder", None);
        camera.click(pos2(1330.0, 148.0));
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
    camera.app.active_tab = Tab::Modules;
    if is_wanted("12-extensions") {
        camera.app.extensions = ExtensionsState::with(sample::installed());
        camera.app.extensions.select(Some("secrets".into()));
        camera.app.settings.enabled_extensions =
            ["no-cache", "secrets", "security-headers"].map(String::from).into();
        camera.shoot("12-extensions", None);
        crate::extensions::output().findings.clear();
    }
    camera.app.active_tab = Tab::Settings;
    if is_wanted("13-settings") {
        sample::rules(&mut camera.app.settings);
        camera.shoot("13-settings", None);
        camera.click(pos2(1150.0, 397.0));
        camera.shoot("13-settings-menu", Some(pos2(1150.0, 397.0)));
        camera.click(pos2(700.0, 800.0));
    }
    camera.app.active_tab = Tab::WebSockets;
    if is_wanted("04-websockets") {
        camera.shoot("04-websockets-empty", None);
        let (live, answer) = sample::sockets();
        camera.app.ws_history_state.selected_connection_id = Some(live);
        camera.app.ws_history_state.selected_frame_id = Some(answer);
        camera.shoot("04-websockets", None);
        camera.click(pos2(1383.0, 73.0));
        camera.shoot("04-websockets-menu", None);
        camera.click(pos2(700.0, 860.0));
        camera.app.ws_history_state.selected_connection_id = None;
        camera.app.ws_history_state.selected_frame_id = Some(answer);
        camera.app.ws_history_state.payload_view = PayloadView::Hex;
        camera.shoot("04-websockets-all", Some(pos2(200.0, 240.0)));
        camera.app.ws_sub_tab = WsSubTab::Intercept;
        camera.app.ws_intercept_state.enabled = true;
        camera.shoot("05-websockets-intercept-empty", None);
        store::WS_SCOPE_HOSTS.lock().unwrap().push("live.acme.test".into());
        sample::held_frames(live, &mut camera.app.ws_intercept_state);
        camera.shoot("05-websockets-intercept", None);
        camera.click(pos2(530.0, 73.0));
        camera.shoot("05-websockets-intercept-menu", None);
        camera.click(pos2(700.0, 860.0));
        store::PENDING_WS_FRAMES.lock().unwrap().clear();
        store::WS_SCOPE_HOSTS.lock().unwrap().clear();
        camera.app.ws_sub_tab = WsSubTab::Repeater;
        camera.shoot("06-websockets-repeater-empty", None);
        camera.app.ws_repeater_tabs = sample::conversation();
        camera.shoot("06-websockets-repeater", None);
        camera.app.ws_repeater_tabs[0].shown = Some(5);
        camera.shoot("06-websockets-repeater-message", None);
    }
}
