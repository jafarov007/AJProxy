//! Design tokens and global egui style.
//!
//! Blue marks flowing traffic and primary actions, orange marks traffic that is
//! being held or needs attention. Everything else stays neutral.

use egui::{
    Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Margin, Rounding, Stroke,
    TextStyle, Vec2, Visuals,
};

// ── Surfaces, darkest to lightest ─────────────────────────────────
pub const BG_BASE: Color32 = Color32::from_rgb(14, 16, 20);
pub const BG_SURFACE: Color32 = Color32::from_rgb(20, 23, 28);
pub const BG_RAISED: Color32 = Color32::from_rgb(29, 33, 40);
pub const BG_HOVER: Color32 = Color32::from_rgb(38, 43, 52);
pub const BG_INPUT: Color32 = Color32::from_rgb(11, 13, 16);

pub const BORDER: Color32 = Color32::from_rgb(38, 43, 51);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(56, 63, 75);

// ── Text ──────────────────────────────────────────────────────────
pub const TEXT_0: Color32 = Color32::from_rgb(232, 235, 240);
pub const TEXT_1: Color32 = Color32::from_rgb(178, 185, 197);
pub const TEXT_2: Color32 = Color32::from_rgb(131, 140, 155);

// ── Accents ───────────────────────────────────────────────────────
pub const ACCENT_BLUE: Color32 = Color32::from_rgb(77, 148, 255);
pub const ACCENT_BLUE_FILL: Color32 = Color32::from_rgb(33, 103, 214);
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(86, 196, 226);
pub const ACCENT_GREEN: Color32 = Color32::from_rgb(83, 199, 131);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(232, 182, 84);
pub const ACCENT_ORANGE: Color32 = Color32::from_rgb(255, 145, 61);
pub const ACCENT_RED: Color32 = Color32::from_rgb(242, 104, 104);
pub const ACCENT_VIOLET: Color32 = Color32::from_rgb(177, 144, 240);

// ── Syntax highlighting ───────────────────────────────────────────
pub const SYNTAX_KEY: Color32 = Color32::from_rgb(122, 176, 247);
pub const SYNTAX_VAL: Color32 = Color32::from_rgb(214, 219, 227);
pub const SYNTAX_STRING: Color32 = Color32::from_rgb(140, 207, 154);
pub const SYNTAX_NUMBER: Color32 = Color32::from_rgb(240, 172, 110);

pub const ROW_SELECTED: Color32 = Color32::from_rgb(26, 51, 88);

pub const RADIUS: f32 = 6.0;
pub const CONTROL_HEIGHT: f32 = 28.0;

pub fn method_color(method: &str) -> Color32 {
    match method {
        "GET" => ACCENT_BLUE,
        "POST" => ACCENT_GREEN,
        "PUT" | "PATCH" => ACCENT_AMBER,
        "DELETE" => ACCENT_RED,
        "CONNECT" => ACCENT_VIOLET,
        _ => TEXT_1,
    }
}

pub fn status_color(code: u16) -> Color32 {
    match code {
        100..=199 => ACCENT_CYAN,
        200..=299 => ACCENT_GREEN,
        300..=399 => ACCENT_BLUE,
        400..=499 => ACCENT_AMBER,
        500..=599 => ACCENT_RED,
        _ => TEXT_2,
    }
}

/// The accent blended into the panel surface, used behind badges and notices.
pub fn tint(color: Color32) -> Color32 {
    let mix = |c: u8, base: u8| (c as f32 * 0.16 + base as f32 * 0.84) as u8;
    Color32::from_rgb(
        mix(color.r(), BG_SURFACE.r()),
        mix(color.g(), BG_SURFACE.g()),
        mix(color.b(), BG_SURFACE.b()),
    )
}

pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "inter".into(),
        FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.otf")),
    );
    fonts.font_data.insert(
        "inter-semibold".into(),
        FontData::from_static(include_bytes!("../assets/fonts/Inter-SemiBold.otf")),
    );
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);

    let regular = fonts.families.entry(FontFamily::Proportional).or_default();
    regular.retain(|name| name != "phosphor");
    regular.insert(0, "inter".into());
    regular.insert(1, "phosphor".into());
    let mut strong = regular.clone();
    strong[0] = "inter-semibold".into();
    fonts.families.insert(semibold(), strong);
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .push("phosphor".into());

    ctx.set_fonts(fonts);
}

/// Installs fonts, colours and spacing. Called once at startup.
pub fn apply_theme(ctx: &Context) {
    install_fonts(ctx);

    let mut v = Visuals::dark();
    v.panel_fill = BG_BASE;
    v.window_fill = BG_SURFACE;
    v.extreme_bg_color = BG_INPUT;
    v.faint_bg_color = Color32::from_rgb(23, 26, 32);
    v.override_text_color = None;
    v.selection.bg_fill = ROW_SELECTED;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT_BLUE);
    v.hyperlink_color = ACCENT_BLUE;
    v.window_rounding = Rounding::same(10.0);
    v.menu_rounding = Rounding::same(8.0);
    v.window_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);

    let radius = Rounding::same(RADIUS);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = BG_SURFACE;
    w.noninteractive.weak_bg_fill = BG_SURFACE;
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_1);
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.noninteractive.rounding = radius;

    w.inactive.bg_fill = BG_RAISED;
    w.inactive.weak_bg_fill = BG_RAISED;
    w.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_1);
    w.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER);
    w.inactive.rounding = radius;

    for state in [&mut w.hovered, &mut w.open] {
        state.bg_fill = BG_HOVER;
        state.weak_bg_fill = BG_HOVER;
        state.fg_stroke = Stroke::new(1.0_f32, TEXT_0);
        state.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
        state.rounding = radius;
        state.expansion = 0.0;
    }
    w.active.bg_fill = BG_HOVER;
    w.active.weak_bg_fill = BG_HOVER;
    w.active.fg_stroke = Stroke::new(1.0_f32, TEXT_0);
    w.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_BLUE);
    w.active.rounding = radius;
    w.active.expansion = 0.0;

    let mut style = (*ctx.style()).clone();
    style.visuals = v;
    style.text_styles = [
        (TextStyle::Heading, FontId::new(17.0, semibold())),
        (TextStyle::Body, FontId::new(13.0, FontFamily::Proportional)),
        (
            TextStyle::Button,
            FontId::new(13.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Small,
            FontId::new(12.0, FontFamily::Proportional),
        ),
        (
            TextStyle::Monospace,
            FontId::new(12.5, FontFamily::Monospace),
        ),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.interact_size.y = CONTROL_HEIGHT;
    style.spacing.menu_margin = Margin::same(6.0);
    style.spacing.window_margin = Margin::same(16.0);
    style.spacing.scroll = egui::style::ScrollStyle::solid();
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.bar_inner_margin = 2.0;
    style.spacing.scroll.bar_outer_margin = 0.0;
    // Labels sit inside clickable rows, so they must not swallow the click.
    style.interaction.selectable_labels = false;
    ctx.set_style(style);
}
