//! The window of AJProxy without a screen, and somebody who uses it.

use egui::epaint::{ClippedShape, Shape};
use egui::{vec2, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};
use std::path::Path;
use std::time::{Duration, Instant};

use crate::app::AJProxyApp;
use crate::models::AppSettings;

/// How long something may take before a test fails. Long, as the computer
/// may be busy.
const PATIENCE: u64 = 20;
/// Width of the navigation, whose names also appear on buttons.
const RAIL: f32 = 76.0;

/// A text on the screen, with the part of it that can be seen.
#[derive(Clone, Debug)]
pub struct Seen {
    pub text: String,
    pub rect: Rect,
}

pub struct Window {
    pub app: AJProxyApp,
    pub ctx: egui::Context,
    screen: raster::Screen,
    pub scale: f32,
    pub size: Vec2,
    /// Pictures use a clock that does not depend on the computer.
    clock: Option<f64>,
    /// When the button of the mouse went down. Time stands still until it is
    /// up, as egui ignores clicks that take long, and computers can be slow.
    pressed_at: Option<f64>,
    started: Instant,
    /// Runs in the background as in the real window, or only draws.
    is_live: bool,
    texts: Vec<Seen>,
    pub copied: String,
}

impl Window {
    /// Starts AJProxy in the home folder of this process.
    pub fn open() -> Self {
        Self::open_with(|_| {})
    }

    /// The same with other settings than the usual ones. The proxy listens
    /// on a port of its own.
    pub fn open_with(change: impl FnOnce(&mut AppSettings)) -> Self {
        let path = crate::storage::dir().join("settings.json");
        if !path.exists() {
            let mut settings = AppSettings::default();
            settings.listeners[0].bind_port = super::free_port();
            change(&mut settings);
            let text = serde_json::to_string_pretty(&settings).unwrap();
            crate::storage::write_private(&path, text.as_bytes()).unwrap();
        }
        crate::proxy::cert::authority().unwrap();
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        let app = AJProxyApp::new(&ctx);
        let mut window = Self::new(ctx, app);
        window.is_live = true;
        window.settle();
        window
    }

    /// Only draws `app`, with a clock that always runs the same way.
    pub fn for_pictures(app: AJProxyApp) -> Self {
        let ctx = egui::Context::default();
        egui_extras::install_image_loaders(&ctx);
        crate::theme::follow(&ctx, app.settings.appearance, false);
        let mut window = Self::new(ctx, app);
        window.clock = Some(0.0);
        window
    }

    fn new(ctx: egui::Context, app: AJProxyApp) -> Self {
        Self {
            app,
            ctx,
            screen: raster::Screen::default(),
            scale: 1.0,
            size: vec2(1440.0, 900.0),
            clock: None,
            pressed_at: None,
            started: Instant::now(),
            is_live: false,
            texts: vec![],
            copied: String::new(),
        }
    }

    pub fn port(&self) -> u16 {
        self.app.settings.listeners[0].bind_port
    }

    // ── Frames ────────────────────────────────────────────────────

    fn frame_with(&mut self, events: Vec<Event>, modifiers: Modifiers) -> egui::FullOutput {
        let time = match &mut self.clock {
            Some(clock) => {
                *clock += 0.2;
                *clock
            }
            None => self
                .pressed_at
                .unwrap_or_else(|| self.started.elapsed().as_secs_f64()),
        };
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(time),
            focused: true,
            modifiers,
            events,
            ..Default::default()
        };
        if let Some(viewport) = input.viewports.get_mut(&egui::ViewportId::ROOT) {
            viewport.native_pixels_per_point = Some(self.scale);
        }
        self.ctx.set_pixels_per_point(self.scale);
        let (app, is_live) = (&mut self.app, self.is_live);
        let output = self.ctx.run(input, |ctx| match is_live {
            true => app.update_window(ctx),
            false => app.show(ctx),
        });
        self.screen.update(&output.textures_delta);
        self.texts.clear();
        for ClippedShape { clip_rect, shape } in &output.shapes {
            collect(shape, *clip_rect, &mut self.texts);
        }
        if !output.platform_output.copied_text.is_empty() {
            self.copied.clone_from(&output.platform_output.copied_text);
        }
        output
    }

    pub fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.frame_with(events, Modifiers::NONE)
    }

    /// Draws until the page has taken in what happened.
    pub fn settle(&mut self) {
        for _ in 0..3 {
            self.frame(vec![]);
        }
    }

    pub fn save_picture(&mut self, path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        self.picture().save(path);
    }

    pub fn picture(&mut self) -> raster::Image {
        let output = self.frame(vec![]);
        let shapes = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        let size = [self.size.x, self.size.y].map(|v| (v * self.scale) as usize);
        self.screen.draw(&shapes, size, self.scale)
    }

    // ── Reading ───────────────────────────────────────────────────

    /// Whether some text on the screen contains this one.
    pub fn sees(&self, text: &str) -> bool {
        self.texts.iter().any(|seen| seen.text.contains(text))
    }

    /// Texts that are exactly this one, outside of the navigation.
    /// They are given in English, whatever the language of the window is.
    pub fn find_all(&self, text: &str) -> Vec<Rect> {
        let text = &*crate::lang::t(text);
        let mut found: Vec<Rect> = vec![];
        for seen in &self.texts {
            let is_new = found
                .iter()
                .all(|other| other.center().distance(seen.rect.center()) > 3.0);
            if seen.text == text && seen.rect.center().x > RAIL && is_new {
                found.push(seen.rect);
            }
        }
        found
    }

    #[track_caller]
    fn find(&self, text: &str) -> Rect {
        match self.find_all(text)[..] {
            [only] => only,
            ref found => self.give_up(&format!(
                "{text:?} is there {} times: {found:?}",
                found.len()
            )),
        }
    }

    /// The middle of every text, also in the navigation.
    pub fn visible_places(&self) -> Vec<Pos2> {
        self.texts.iter().map(|seen| seen.rect.center()).collect()
    }

    /// The texts of a table below this title, from the top. Only for
    /// columns that start at the left, like their titles.
    #[track_caller]
    pub fn column(&self, title: &str) -> Vec<String> {
        let head = self.find(title);
        let mut found: Vec<_> = self
            .texts
            .iter()
            .filter(|seen| {
                (seen.rect.left() - head.left()).abs() < 2.0 && seen.rect.top() > head.bottom()
            })
            .collect();
        found.sort_by(|a, b| a.rect.top().total_cmp(&b.rect.top()));
        found.iter().map(|seen| seen.text.clone()).collect()
    }

    /// Everything that can be read, from the top to the bottom.
    pub fn read(&self) -> String {
        let mut texts: Vec<_> = self
            .texts
            .iter()
            .filter(|seen| seen.rect.left() > RAIL)
            .collect();
        texts.sort_by_key(|seen| (seen.rect.center().y as i32 / 6, seen.rect.left() as i32));
        let line = |seen: &&Seen| {
            let at = seen.rect.left_center();
            format!(
                "{:>5.0},{:<4.0} {}",
                at.x,
                at.y,
                seen.text.chars().take(160).collect::<String>()
            )
        };
        texts.iter().map(line).collect::<Vec<_>>().join("\n")
    }

    /// Waits until the condition is true and fails if it does not get true.
    #[track_caller]
    pub fn wait(&mut self, what: &str, is_done: impl Fn(&mut Self) -> bool) {
        let started = Instant::now();
        let patience = std::env::var("SCENARIO_PATIENCE")
            .ok()
            .and_then(|text| text.parse().ok());
        let patience = Duration::from_secs(patience.unwrap_or(PATIENCE));
        loop {
            self.frame(vec![]);
            if is_done(self) {
                self.settle();
                return;
            }
            if started.elapsed() > patience {
                self.give_up(&format!("still waiting for: {what}"));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[track_caller]
    pub fn wait_for(&mut self, text: &str) {
        self.wait(&format!("the text {text:?}"), |window| window.sees(text));
    }

    #[track_caller]
    pub fn must_see(&self, texts: &[&str]) {
        for text in texts {
            if !self.sees(text) {
                self.give_up(&format!("{text:?} is missing"));
            }
        }
    }

    #[track_caller]
    pub fn must_not_see(&self, texts: &[&str]) {
        for text in texts {
            if self.sees(text) {
                self.give_up(&format!("{text:?} should not be there"));
            }
        }
    }

    #[track_caller]
    fn give_up(&self, problem: &str) -> ! {
        panic!("{problem}\n--- on the screen ---\n{}", self.read());
    }

    // ── Pointer ───────────────────────────────────────────────────

    fn press(&mut self, at: Pos2, button: PointerButton, modifiers: Modifiers) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.pressed_at = Some(self.started.elapsed().as_secs_f64());
        for pressed in [true, false] {
            let event = Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers,
            };
            self.frame_with(vec![event], modifiers);
        }
        self.pressed_at = None;
        self.settle();
    }

    pub fn click_at(&mut self, at: Pos2) {
        self.press(at, PointerButton::Primary, Modifiers::NONE);
    }

    pub fn right_click_at(&mut self, at: Pos2) {
        self.press(at, PointerButton::Secondary, Modifiers::NONE);
    }

    /// Clicks the only text that is exactly this one.
    #[track_caller]
    pub fn click(&mut self, text: &str) {
        let at = self.find(text).center();
        self.click_at(at);
    }

    #[track_caller]
    pub fn right_click(&mut self, text: &str) {
        let at = self.find(text).center();
        self.right_click_at(at);
    }

    /// Clicks the text that is closest to another one, in the same line if
    /// there is one.
    #[track_caller]
    pub fn click_near(&mut self, text: &str, other: &str) {
        let at = self.near(text, other);
        self.click_at(at);
    }

    #[track_caller]
    pub fn near(&self, text: &str, other: &str) -> Pos2 {
        let around = self.find(other).center();
        let far = |rect: &Rect| {
            let way = rect.center() - around;
            way.x.abs() + way.y.abs() * 10.0
        };
        let found = self
            .find_all(text)
            .into_iter()
            .min_by(|a, b| far(a).total_cmp(&far(b)));
        match found {
            Some(rect) => rect.center(),
            None => self.give_up(&format!("{text:?} is missing next to {other:?}")),
        }
    }

    /// The leftmost text that is exactly this one, for lists beside a table.
    #[track_caller]
    pub fn leftmost(&self, text: &str) -> Pos2 {
        let found = self
            .find_all(text)
            .into_iter()
            .min_by(|a, b| a.left().total_cmp(&b.left()));
        match found {
            Some(rect) => rect.center(),
            None => self.give_up(&format!("{text:?} is missing")),
        }
    }

    #[track_caller]
    pub fn topmost(&self, text: &str) -> Pos2 {
        let found = self
            .find_all(text)
            .into_iter()
            .min_by(|a, b| a.top().total_cmp(&b.top()));
        match found {
            Some(rect) => rect.center(),
            None => self.give_up(&format!("{text:?} is missing")),
        }
    }

    /// The nth text that is exactly this one, from the top left.
    #[track_caller]
    pub fn click_nth(&mut self, text: &str, n: usize) {
        let mut found = self.find_all(text);
        found.sort_by_key(|rect| (rect.center().y as i32 / 6, rect.left() as i32));
        match found.get(n) {
            Some(rect) => self.click_at(rect.center()),
            None => self.give_up(&format!("{text:?} is there only {} times", found.len())),
        }
    }

    /// Opens a page with the navigation.
    #[track_caller]
    pub fn go(&mut self, page: &str) {
        let page = &*crate::lang::t(page);
        let found = self
            .texts
            .iter()
            .find(|seen| seen.text == page && seen.rect.center().x < RAIL);
        let Some(at) = found.map(|seen| seen.rect.center()) else {
            self.give_up(&format!("there is no page {page:?}"));
        };
        self.click_at(at);
    }

    pub fn drag(&mut self, from: Pos2, to: Pos2) {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        self.frame(vec![Event::PointerMoved(from)]);
        self.frame(vec![button(from, true)]);
        for i in 1..=5 {
            let at = from + (to - from) * (i as f32 / 5.0);
            self.frame(vec![Event::PointerMoved(at)]);
        }
        self.frame(vec![button(to, false)]);
        self.settle();
    }

    pub fn scroll(&mut self, at: Pos2, lines: f32) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![Event::Scroll(vec2(0.0, -lines * 20.0))]);
        // Scrolling is animated.
        for _ in 0..20 {
            self.frame(vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    // ── Keyboard ──────────────────────────────────────────────────

    pub fn key(&mut self, key: Key) {
        self.key_with(Modifiers::NONE, key);
    }

    pub fn ctrl(&mut self, key: Key) {
        self.key_with(Modifiers::COMMAND, key);
    }

    fn key_with(&mut self, modifiers: Modifiers, key: Key) {
        for pressed in [true, false] {
            let event = Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            self.frame_with(vec![event], modifiers);
        }
        self.settle();
    }

    pub fn write(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.to_string())]);
        self.settle();
    }

    /// Replaces the whole text of a field or an editor. `text` is what it
    /// shows now, which may be its hint.
    #[track_caller]
    pub fn fill(&mut self, text: &str, new: &str) {
        let at = self.find(text).left_center() + vec2(2.0, 0.0);
        self.fill_at(at, new);
    }

    pub fn fill_at(&mut self, at: Pos2, new: &str) {
        self.click_at(at);
        self.ctrl(Key::A);
        self.key(Key::Backspace);
        if !new.is_empty() {
            self.frame(vec![Event::Paste(new.to_string())]);
        }
        self.settle();
    }

    /// Adds hosts to the list behind a button.
    #[track_caller]
    pub fn add_hosts(&mut self, button: &str, hosts: &str) {
        self.click(button);
        self.fill("example.com", hosts);
        self.key(Key::Enter);
        self.key(Key::Escape);
    }

    /// The same for the lowest of several fields.
    #[track_caller]
    pub fn fill_last(&mut self, text: &str, new: &str) {
        let last = self
            .find_all(text)
            .into_iter()
            .max_by(|a, b| a.top().total_cmp(&b.top()));
        match last {
            Some(rect) => self.fill_at(rect.left_center() + vec2(2.0, 0.0), new),
            None => self.give_up(&format!("{text:?} is missing")),
        }
    }

    /// Fills the field on the right of its name.
    #[track_caller]
    pub fn fill_beside(&mut self, name: &str, new: &str) {
        let rect = self.find(name);
        self.fill_at(rect.right_center() + vec2(24.0, 0.0), new);
    }

    /// Clicks into the editor below its title, which is the leftmost one.
    #[track_caller]
    pub fn click_in_editor(&mut self, title: &str) {
        let title = self.leftmost(title);
        self.click_at(title + vec2(60.0, 40.0));
    }

    /// Replaces everything in the editor that has the focus.
    #[track_caller]
    pub fn replace_editor(&mut self, new: &str) {
        assert!(
            self.ctx.memory(|m| m.focused()).is_some(),
            "nothing has the focus"
        );
        self.ctrl(Key::A);
        self.frame(vec![Event::Paste(new.to_string())]);
        self.settle();
    }

    /// Marks a part of the message that contains it, as the mouse would.
    #[track_caller]
    pub fn mark(&mut self, text: &str) {
        let is_message = |seen: &&Seen| seen.text.contains(text) && seen.text.contains('\n');
        let Some(seen) = self.texts.iter().find(is_message).cloned() else {
            self.give_up(&format!("no message contains {text:?}"));
        };
        self.click_at(seen.rect.left_top() + vec2(30.0, 9.0));
        let id = self.ctx.memory(|m| m.focused()).expect("a focus");
        let mut state = egui::TextEdit::load_state(&self.ctx, id).unwrap();
        let start = seen.text[..seen.text.find(text).unwrap()].chars().count();
        let end = start + text.chars().count();
        let range = [start, end].map(egui::text::CCursor::new);
        let range = egui::text::CCursorRange::two(range[0], range[1]);
        state.cursor.set_char_range(Some(range));
        state.store(&self.ctx, id);
        self.settle();
    }

    /// Changes a part of the text in the editor that contains it.
    #[track_caller]
    pub fn edit(&mut self, old: &str, new: &str) {
        let editors: Vec<_> = self
            .texts
            .iter()
            .filter(|seen| seen.text.contains(old) && seen.text.len() > old.len())
            .cloned()
            .collect();
        // Several panes may show the same message, but only one is edited.
        for editor in editors {
            let changed = editor.text.replacen(old, new, 1);
            self.click_at(editor.rect.left_top() + vec2(30.0, 9.0));
            if self.ctx.memory(|m| m.focused()).is_none() {
                continue;
            }
            self.ctrl(Key::A);
            self.frame(vec![Event::Paste(changed.clone())]);
            self.settle();
            if self
                .texts
                .iter()
                .any(|seen| seen.text.replace("\r\n", "\n") == changed.replace("\r\n", "\n"))
            {
                return;
            }
        }
        self.give_up(&format!("no editor with {old:?} could be changed"));
    }
}

impl Drop for Window {
    /// Leaves a picture of what was there when a test failed.
    fn drop(&mut self) {
        if std::thread::panicking() && self.is_live {
            let name = std::env::var("SCENARIO").unwrap_or_else(|_| "failed".into());
            let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/scenarios");
            self.save_picture(&folder.join(format!("{name}.png")));
        }
    }
}

fn collect(shape: &Shape, clip: Rect, out: &mut Vec<Seen>) {
    match shape {
        Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, clip, out)),
        Shape::Text(text) => {
            let whole = text.galley.rect.translate(text.pos.to_vec2());
            let rect = whole.intersect(clip);
            let is_visible = rect.width() > 1.0 && rect.height() > whole.height().min(12.0) * 0.5;
            if is_visible && !text.galley.text().is_empty() {
                out.push(Seen {
                    text: text.galley.text().to_string(),
                    rect,
                });
            }
        }
        _ => {}
    }
}
