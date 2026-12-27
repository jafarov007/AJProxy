//! What surrounds every page: the rail with the pages and the top bar.

use egui::{pos2, vec2, Align, Color32, CursorIcon, Rect, Rounding, Sense, Stroke, Ui};
use std::sync::Arc;

use super::kit::*;
use crate::browser::{self, Proxy, START_PAGE};
use crate::insight;
use crate::models::*;
use crate::proxy::listener::{self, State};
use crate::theme::Appearance;

struct Item {
    tab: Tab,
    icon: &'static str,
    icon_active: &'static str,
    label: &'static str,
}

const fn item(
    tab: Tab,
    icon: &'static str,
    icon_active: &'static str,
    label: &'static str,
) -> Item {
    Item {
        tab,
        icon,
        icon_active,
        label,
    }
}

const PAGES: [Item; 11] = [
    item(Tab::Dashboard, icon::GAUGE, icon_fill::GAUGE, "Dashboard"),
    item(
        Tab::Traffic,
        icon::LIST_BULLETS,
        icon_fill::LIST_BULLETS,
        "History",
    ),
    item(
        Tab::Intercept,
        icon::HAND_PALM,
        icon_fill::HAND_PALM,
        "Intercept",
    ),
    item(
        Tab::WebSockets,
        icon::PLUGS_CONNECTED,
        icon_fill::PLUGS_CONNECTED,
        "WebSockets",
    ),
    item(
        Tab::TargetMap,
        icon::TREE_STRUCTURE,
        icon_fill::TREE_STRUCTURE,
        "Target map",
    ),
    item(Tab::Repeater, icon::REPEAT, icon_fill::REPEAT, "Repeater"),
    item(
        Tab::Intruder,
        icon::CROSSHAIR,
        icon_fill::CROSSHAIR,
        "Intruder",
    ),
    item(
        Tab::Decoder,
        icon::BRACKETS_CURLY,
        icon_fill::BRACKETS_CURLY,
        "Decoder",
    ),
    item(
        Tab::Comparer,
        icon::GIT_DIFF,
        icon_fill::GIT_DIFF,
        "Comparer",
    ),
    item(Tab::Sessions, icon::KEY, icon_fill::KEY, "Sessions"),
    item(Tab::Scanner, icon::SCAN, icon_fill::SCAN, "Scanner"),
];
/// The pages after this many are tools.
const TOOLS: usize = 5;
const BOTTOM: [Item; 2] = [
    item(
        Tab::Extensions,
        icon::PUZZLE_PIECE,
        icon_fill::PUZZLE_PIECE,
        "Extensions",
    ),
    item(
        Tab::Settings,
        icon::GEAR_SIX,
        icon_fill::GEAR_SIX,
        "Settings",
    ),
];

pub const RAIL: f32 = 76.0;
pub const NARROW_RAIL: f32 = 52.0;
pub const TOP: f32 = 50.0;

/// Pages reachable with Ctrl+1 to Ctrl+9 and Ctrl+0, from top to bottom.
pub fn shortcut_tabs() -> impl Iterator<Item = Tab> {
    PAGES.iter().map(|item| item.tab)
}

pub fn title(tab: Tab) -> &'static str {
    if tab == Tab::Traffic {
        return "HTTP history";
    }
    PAGES
        .iter()
        .chain(&BOTTOM)
        .find(|item| item.tab == tab)
        .map_or("", |item| item.label)
}

pub fn logo(ui: &Ui, rect: Rect) {
    let (name, source) = match pal().is_light {
        true => ("light", include_str!("../../assets/logo/light.svg")),
        false => ("dark", include_str!("../../assets/logo/dark.svg")),
    };
    // Drawn anew for each size, as egui keeps only one image per name.
    let size = (rect.width() * ui.ctx().pixels_per_point()).round();
    let uri = format!("bytes://logo-{name}-{size}.svg");
    let source = source.replacen(
        "<svg ",
        &format!("<svg width=\"{size}\" height=\"{size}\" "),
        1,
    );
    egui::Image::from_bytes(uri, source.into_bytes())
        .fit_to_original_size(1.0)
        .paint_at(ui, rect);
}

pub fn rail(
    ui: &mut Ui,
    rect: Rect,
    active: &mut Tab,
    narrow: &mut bool,
    held: usize,
    held_frames: usize,
) {
    if pal().gap == 0.0 {
        vline(ui, rect.right() - 1.0, rect.y_range());
    }
    let background = ui.interact(rect, ui.id().with("rail"), Sense::click());
    background.context_menu(|ui| {
        let text = if *narrow {
            "Show the names"
        } else {
            "Hide the names"
        };
        if item_icon(ui, icon::SIDEBAR_SIMPLE, text, "Ctrl+B") {
            *narrow = !*narrow;
        }
    });

    let x = rect.center().x - 0.5 * f32::from(u8::from(pal().gap == 0.0));
    let count = (PAGES.len() + BOTTOM.len()) as f32;
    // All pages have to fit into the lowest window, too.
    let room = (rect.height() - 56.0 - 15.0 - 8.0) / count - 2.0;
    let size = if *narrow {
        vec2(40.0, 38.0)
    } else {
        vec2(68.0, room.clamp(40.0, 47.0).floor())
    };
    let logo_size = if *narrow { 26.0 } else { 32.0 };
    logo(
        ui,
        Rect::from_center_size(pos2(x, rect.top() + 26.0), vec2(logo_size, logo_size)),
    );
    let mut y = rect.top() + 56.0;
    let mut show = |ui: &mut Ui, item: &Item, y: f32, keys: Option<usize>| {
        let place = Rect::from_min_size(pos2(x - size.x / 2.0, y), size);
        let count = match item.tab {
            Tab::Intercept => held,
            Tab::WebSockets => held_frames,
            _ => 0,
        };
        let response = nav(ui, place, item, *active == item.tab, *narrow, count);
        if response.clicked() {
            *active = item.tab;
        }
        match (keys, *narrow) {
            (Some(n), true) => response.on_hover_text(format!("{} (Ctrl+{n})", item.label)),
            (Some(n), false) => response.on_hover_text(format!("Ctrl+{n}")),
            (None, true) => response.on_hover_text(item.label),
            (None, false) => response,
        };
    };
    for (i, item) in PAGES.iter().enumerate() {
        if i == TOOLS {
            let line = Stroke::new(1.0_f32, pal().line2);
            let line_y = ui.painter().round_to_pixel(y + 6.0) + 0.5;
            ui.painter().hline(x - 15.0..=x + 15.0, line_y, line);
            y += 15.0;
        }
        // There are only ten digits.
        show(ui, item, y, (i < 10).then_some((i + 1) % 10));
        y += size.y + 2.0;
    }
    let mut y = rect.bottom() - 8.0;
    for item in BOTTOM.iter().rev() {
        y -= size.y;
        show(ui, item, y, None);
        y -= 2.0;
    }
}

fn nav(
    ui: &mut Ui,
    rect: Rect,
    item: &Item,
    is_active: bool,
    narrow: bool,
    count: usize,
) -> egui::Response {
    let p = pal();
    let response = ui
        .interact(rect, ui.id().with(item.label), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, item.label));
    let rounding = Rounding::same(p.radius);
    if is_active && p.is_light {
        shadow(ui, rect, p.radius);
        ui.painter().rect_filled(rect, rounding, p.panel);
    } else if is_active {
        ui.painter().rect_filled(rect, rounding, p.raise);
    } else if response.hovered() {
        let fill = mix(p.bg, if p.is_light { p.panel } else { p.raise }, 0.5);
        ui.painter().rect_filled(rect, rounding, fill);
    }
    if response.has_focus() {
        let line = Stroke::new(1.5_f32, p.t0);
        ui.painter().rect_stroke(rect.shrink(1.0), rounding, line);
    }
    let color = if is_active || response.hovered() {
        p.t0
    } else {
        p.t2
    };
    let at = pos2(
        rect.center().x,
        if narrow {
            rect.center().y
        } else {
            rect.top() + 15.0
        },
    );
    if is_active {
        glyph_fill(ui, at, item.icon_active, 19.0, color);
    } else {
        glyph(ui, at, item.icon, 19.0, color);
    }
    if !narrow {
        let weight = if is_active { W::Semi } else { W::Medium };
        let text = layout(ui, item.label, font(weight, 11.0), color);
        let at = pos2(rect.center().x, rect.top() + 34.0) - text.size() / 2.0;
        ui.painter().galley(at, text, color);
    }
    if count > 0 {
        let text = if count > 99 {
            "99+".into()
        } else {
            count.to_string()
        };
        let text = layout(ui, text, font(W::Bold, 10.5), p.on);
        let width = (text.size().x + 8.0).max(17.0);
        let badge = Rect::from_min_size(
            pos2(rect.right() - 9.0 - width, rect.top() + 2.0),
            vec2(width, 17.0),
        );
        ui.painter().rect_filled(badge, Rounding::same(8.5), p.req);
        ui.painter()
            .galley(badge.center() - text.size() / 2.0, text, p.on);
    }
    response
}

/// What the top bar was asked to do elsewhere.
#[derive(Default)]
pub struct TopAction {
    pub go_to: Option<Tab>,
    pub open_project: Option<String>,
}

pub fn top_bar(
    ui: &mut Ui,
    rect: Rect,
    tab: Tab,
    intercept: &mut InterceptState,
    settings: &mut AppSettings,
    entries: &[Arc<HttpEntry>],
    held: usize,
) -> TopAction {
    let p = pal();
    let mut action = TopAction::default();
    if p.gap == 0.0 {
        hline(ui, rect.x_range(), rect.bottom() - 1.0);
    }
    let left = rect.left() + if p.is_light { 4.0 } else { 18.0 };
    let place = Rect::from_min_max(pos2(left, rect.top()), rect.max);
    cell(
        ui,
        place,
        Align::Min,
        title(tab),
        font(W::Title, 18.0),
        p.t0,
    );

    let controls = Rect::from_min_max(
        pos2(left + 170.0, rect.top()),
        pos2(rect.right() - 12.0, rect.bottom()),
    );
    flow_right(ui, controls, 10.0, |ui| {
        let port = settings.main_listener().map_or(8080, |l| l.bind_port);
        let open = ui
            .add(btn("Open browser").icon(icon::GLOBE).fill(p.top_button))
            .on_hover_text(format!(
                "Start a browser that sends its traffic through 127.0.0.1:{port}"
            ));
        if open.clicked() {
            open_browser(ui.ctx(), settings);
        }
        let (glyph_name, other, hint) = match p.is_light {
            true => (icon::MOON, Appearance::Dark, "Dark colors"),
            false => (icon::SUN, Appearance::Light, "Light colors"),
        };
        if ui
            .add(icon_btn(glyph_name).fill(p.top_button))
            .on_hover_text(hint)
            .clicked()
        {
            settings.appearance = other;
        }
        intercept_chip(ui, intercept, held);
        if !entries.is_empty() {
            rate_chip(ui, entries);
        }
        if listener_chip(ui, settings).clicked() {
            action.go_to = Some(Tab::Settings);
        }
        super::problems::chip(ui, settings);
        action.open_project = super::projects::chip(ui, settings);
    });
    action
}

fn intercept_chip(ui: &mut Ui, intercept: &mut InterceptState, held: usize) {
    let p = pal();
    let text = match (intercept.enabled, held) {
        (false, _) => layout(ui, "Intercept off", font(W::Regular, 13.0), p.t1),
        (true, 0) => layout(ui, "Intercept on", font(W::Semi, 13.0), p.req),
        (true, n) => layout(
            ui,
            format!("Intercept on, {n} held"),
            font(W::Semi, 13.0),
            p.req,
        ),
    };
    let (rect, response) = chip(ui, 40.0 + text.size().x, true);
    let y = rect.center().y;
    let color = p.t1;
    ui.painter().galley(
        pos2(rect.left() + 40.0, y - text.size().y / 2.0),
        text,
        color,
    );
    let mut on = intercept.enabled;
    place(
        ui,
        Rect::from_min_size(pos2(rect.left(), y - 12.0), vec2(34.0, 24.0)),
        "toggle",
        |ui| {
            ui.set_enabled(true);
            toggle(ui, &mut on, true)
        },
    );
    if response.clicked() {
        on = !on;
    }
    response.on_hover_text("Hold messages until you forward or drop them");
    if on != intercept.enabled {
        intercept.enabled = on;
        crate::proxy::holding::hold_http(on);
        if !on {
            super::intercept::forward_all(intercept);
        }
    }
}

/// Requests in each of the last 30 seconds.
fn rate_chip(ui: &mut Ui, entries: &[Arc<HttpEntry>]) {
    let p = pal();
    let counts = insight::per_second(entries, now_millis(), 31);
    // The running second is not over yet.
    let counts = &counts[..30];
    let recent: u32 = counts[25..].iter().sum();
    let rate = (f64::from(recent) / 5.0).round() as usize;
    let number = layout(ui, thousands(rate), font(W::Semi, 13.0), p.t0);
    let text = layout(ui, " per second", font(W::Regular, 13.0), p.t1);
    let (rect, response) = chip(ui, 100.0 + number.size().x + text.size().x, false);
    let most = counts.iter().copied().max().unwrap_or(0).max(8) as f32;
    let bottom = rect.center().y + 10.0;
    for (i, count) in counts.iter().enumerate() {
        let x = rect.left() + i as f32 * 3.1;
        let height = 2.0 + *count as f32 / most * 17.0;
        let bar = Rect::from_min_max(pos2(x, bottom - height), pos2(x + 2.1, bottom));
        block(ui, bar, p.t1);
    }
    let y = rect.center().y;
    let mut x = rect.left() + 100.0;
    for galley in [number, text] {
        let at = pos2(x, y - galley.size().y / 2.0);
        x += galley.size().x;
        ui.painter().galley(at, galley, p.t1);
    }
    response.on_hover_text("Requests in the last 30 seconds");
}

fn listener_chip(ui: &mut Ui, settings: &AppSettings) -> egui::Response {
    let p = pal();
    let states: Vec<_> = settings
        .listeners
        .iter()
        .filter(|l| l.enabled)
        .map(|l| (l.address(), listener::state(l)))
        .collect();
    let failed = states
        .iter()
        .find(|(_, state)| matches!(state, State::Failed(_)));
    let (text, color): (String, Color32) = match (states.as_slice(), failed) {
        ([], _) => ("No listener".into(), p.chart[3]),
        (_, Some((address, _))) => (format!("Not on {address}"), p.chart[3]),
        ([(address, _)], _) => (address.clone(), p.ok),
        ([(address, _), rest @ ..], _) => (format!("{address} +{}", rest.len()), p.ok),
    };
    let hint = match (states.len(), failed) {
        (0, _) => "No proxy listener is enabled. Click to change that.".to_string(),
        (_, Some((address, State::Failed(error)))) => {
            format!("Not listening on {address}: {error}. Click to change that.")
        }
        _ => {
            let all: Vec<_> = states.iter().map(|(address, _)| address.as_str()).collect();
            format!("Listening on {}", all.join(", "))
        }
    };
    let weight = if color == p.ok { W::Mono } else { W::Regular };
    let size = if color == p.ok { 12.5 } else { 13.0 };
    let text = layout(ui, text, font(weight, size), p.t0);
    let (rect, response) = chip(ui, 16.0 + text.size().x, true);
    let y = rect.center().y;
    ui.painter()
        .circle_filled(pos2(rect.left() + 4.0, y), 4.0, color);
    ui.painter().galley(
        pos2(rect.left() + 16.0, y - text.size().y / 2.0),
        text,
        p.t0,
    );
    response.on_hover_text(hint)
}

pub fn open_browser(ctx: &egui::Context, settings: &AppSettings) {
    let Some(listener) = settings.main_listener() else {
        toast_error(ctx, "Enable a proxy listener in Settings first");
        return;
    };
    let proxy = Proxy::new(&listener.bind_address, listener.bind_port);
    let ctx = ctx.clone();
    toast(&ctx, "Starting the browser");
    std::thread::spawn(move || {
        match browser::open(&proxy, START_PAGE) {
            Ok(message) => toast(&ctx, message),
            Err(error) => toast_error(&ctx, format!("Could not start a browser: {error}")),
        }
        ctx.request_repaint();
    });
}
