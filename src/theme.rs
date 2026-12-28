//! Colours, fonts and sizes of the light and the dark look.
//!
//! Orange marks everything on its way to the server or held, blue everything
//! that came back. Status codes have their own colours.

use egui::{
    Color32, Context, FontData, FontDefinitions, FontFamily, FontId, Margin, Rounding, Stroke,
    TextStyle, Vec2, Visuals,
};
use std::sync::atomic::{AtomicBool, Ordering};

/// Also used by the pages of the proxy.
pub const REGULAR: &[u8] = include_bytes!("../assets/fonts/Archivo-400.ttf");
pub const SEMI: &[u8] = include_bytes!("../assets/fonts/Archivo-600.ttf");
pub const WIDE: &[u8] = include_bytes!("../assets/fonts/Archivo-680-122.ttf");
pub const MONO: &[u8] = include_bytes!("../assets/fonts/CommitMono-400.ttf");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Appearance {
    Dark,
    #[default]
    Light,
    System,
}

pub struct Palette {
    pub is_light: bool,
    pub bg: Color32,
    pub panel: Color32,
    pub raise: Color32,
    pub input: Color32,
    pub line: Color32,
    pub line2: Color32,
    /// Text, from the strongest to the weakest.
    pub t0: Color32,
    pub t1: Color32,
    pub t2: Color32,
    pub req: Color32,
    pub res: Color32,
    pub ok: Color32,
    /// Fills for 2xx, 3xx, 4xx, 5xx and no answer.
    pub chart: [Color32; 5],
    /// The same as text.
    pub status: [Color32; 5],
    pub sel: Color32,
    /// Text on `t0`, `req` and `res`.
    pub on: Color32,
    pub key: Color32,
    pub string: Color32,
    pub number: Color32,
    pub req_bg: Color32,
    pub res_bg: Color32,
    pub chip: Color32,
    pub top_button: Color32,
    pub radius: f32,
    pub pane_radius: f32,
    /// Space between panes. Without it they are divided by lines.
    pub gap: f32,
}

const fn c(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub const LIGHT: Palette = Palette {
    is_light: true,
    bg: c(0xdfe3e9),
    panel: c(0xffffff),
    raise: c(0xeceff4),
    input: c(0xf6f8fa),
    line: c(0xdfe3ea),
    line2: c(0xb4bdca),
    t0: c(0x0b1322),
    t1: c(0x36425a),
    t2: c(0x5c677b),
    req: c(0xd9440a),
    res: c(0x0060df),
    ok: c(0x0a7a49),
    chart: [
        c(0xb3bfce),
        c(0x6a70de),
        c(0xd59400),
        c(0xd1155f),
        c(0x7d5bd6),
    ],
    status: [
        c(0x26324a),
        c(0x4b4fd2),
        c(0x865600),
        c(0xbd0f56),
        c(0x6a45c8),
    ],
    sel: c(0xe2edfb),
    on: c(0xffffff),
    key: c(0x0a4fc0),
    string: c(0xa83a0a),
    number: c(0x0a6e43),
    req_bg: c(0xfdebe2),
    res_bg: c(0xe3effd),
    chip: c(0xeff2f6),
    top_button: c(0xf4f6f9),
    radius: 7.0,
    pane_radius: 10.0,
    gap: 8.0,
};

pub const DARK: Palette = Palette {
    is_light: false,
    bg: c(0x07080a),
    panel: c(0x07080a),
    raise: c(0x15181e),
    input: c(0x0e1014),
    line: c(0x1f242c),
    line2: c(0x38404d),
    t0: c(0xf3f6fa),
    t1: c(0xb3bcc9),
    t2: c(0x828c9b),
    req: c(0xff7d1f),
    res: c(0x35a9ff),
    ok: c(0x43c98a),
    chart: [
        c(0x465264),
        c(0x7f8fe8),
        c(0xf2b933),
        c(0xff4f93),
        c(0xb9a2ff),
    ],
    status: [
        c(0xd5dbe4),
        c(0x9dabff),
        c(0xf7c548),
        c(0xff6ba3),
        c(0xc4b1ff),
    ],
    sel: c(0x12202e),
    on: c(0x07080a),
    key: c(0x83c5ff),
    string: c(0xffb884),
    number: c(0x8fe0b8),
    req_bg: c(0x2a1609),
    res_bg: c(0x0a1e30),
    chip: c(0x0f1216),
    top_button: c(0x15181e),
    radius: 4.0,
    pane_radius: 0.0,
    gap: 0.0,
};

impl Palette {
    /// Behind menus and hints. A shadow does not show on black, so there they
    /// are a little brighter than the page.
    pub fn floating(&self) -> Color32 {
        if self.is_light {
            self.panel
        } else {
            self.chip
        }
    }
}

static IS_DARK: AtomicBool = AtomicBool::new(false);

/// The colours in use.
pub fn pal() -> &'static Palette {
    if IS_DARK.load(Ordering::Relaxed) {
        &DARK
    } else {
        &LIGHT
    }
}

/// Colors of the marks, which can be told apart from each other and from the
/// background.
pub fn mark_color(color: crate::models::MarkColor) -> Color32 {
    const LIGHT: [Color32; 6] = [
        c(0xd92b36),
        c(0xe8730c),
        c(0xd9ab00),
        c(0x1b9a50),
        c(0x1f6fe0),
        c(0x8a4bd6),
    ];
    const DARK: [Color32; 6] = [
        c(0xff5560),
        c(0xff9440),
        c(0xf5d13f),
        c(0x45cf86),
        c(0x4aa2ff),
        c(0xb985ff),
    ];
    match pal().is_light {
        true => LIGHT[color as usize],
        false => DARK[color as usize],
    }
}

/// Position of a status code in `chart` and `status`. A connection that
/// changed to another protocol counts as a success.
pub fn status_class(code: u16) -> usize {
    match code {
        0 => 4,
        500.. => 3,
        400..=499 => 2,
        300..=399 => 1,
        _ => 0,
    }
}

pub fn status_text(code: u16) -> Color32 {
    match code {
        100..=199 => pal().t1,
        _ => pal().status[status_class(code)],
    }
}

pub fn mix(a: Color32, b: Color32, share_of_b: f32) -> Color32 {
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * share_of_b) as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// Weights and widths of the fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum W {
    Regular,
    Medium,
    Button,
    Semi,
    Bold,
    /// Titles of panes.
    Wide,
    /// Titles of pages.
    Title,
    Number,
    Name,
    Mono,
    MonoBold,
    Icon,
    IconFill,
}

const FONTS: [(&str, &[u8]); 9] = [
    (
        "ui-medium",
        include_bytes!("../assets/fonts/Archivo-500.ttf"),
    ),
    (
        "ui-button",
        include_bytes!("../assets/fonts/Archivo-550.ttf"),
    ),
    ("ui-semi", SEMI),
    ("ui-bold", include_bytes!("../assets/fonts/Archivo-650.ttf")),
    (
        "ui-wide",
        include_bytes!("../assets/fonts/Archivo-650-106.ttf"),
    ),
    (
        "ui-title",
        include_bytes!("../assets/fonts/Archivo-650-116.ttf"),
    ),
    (
        "ui-number",
        include_bytes!("../assets/fonts/Archivo-640-118.ttf"),
    ),
    ("ui-name", WIDE),
    (
        "mono-bold",
        include_bytes!("../assets/fonts/CommitMono-700.ttf"),
    ),
];

pub fn font(weight: W, size: f32) -> FontId {
    let name = match weight {
        W::Regular => return FontId::proportional(size),
        W::Mono => return FontId::monospace(size),
        W::Medium => "ui-medium",
        W::Button => "ui-button",
        W::Semi => "ui-semi",
        W::Bold => "ui-bold",
        W::Wide => "ui-wide",
        W::Title => "ui-title",
        W::Number => "ui-number",
        W::Name => "ui-name",
        W::MonoBold => "mono-bold",
        W::Icon => "icon",
        W::IconFill => "icon-fill",
    };
    FontId::new(size, FontFamily::Name(name.into()))
}

fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, bytes: &'static [u8]| {
        fonts
            .font_data
            .insert(name.into(), FontData::from_static(bytes));
    };
    add("ui", REGULAR);
    add("mono", MONO);
    for (name, bytes) in FONTS {
        add(name, bytes);
    }
    for (name, bytes) in [
        ("icon", &include_bytes!("../assets/fonts/Phosphor.ttf")[..]),
        (
            "icon-fill",
            &include_bytes!("../assets/fonts/Phosphor-Fill.ttf")[..],
        ),
    ] {
        // Icons stand a little too high next to letters.
        let tweak = egui::FontTweak {
            y_offset_factor: 0.1,
            ..Default::default()
        };
        let font = FontData::from_static(bytes).tweak(tweak);
        fonts.font_data.insert(name.into(), font);
    }

    // Letters that the fonts of the app lack come from the ones of egui.
    let ui = fonts
        .families
        .remove(&FontFamily::Proportional)
        .unwrap_or_default();
    let mono = fonts
        .families
        .remove(&FontFamily::Monospace)
        .unwrap_or_default();
    let mut family = |family: FontFamily, first: &str, then: &str, rest: &[String]| {
        let names = [first, then, "icon"].map(String::from).into_iter();
        let mut names: Vec<String> = names.chain(rest.iter().cloned()).collect();
        names.dedup();
        fonts.families.insert(family, names);
    };
    family(FontFamily::Proportional, "ui", "ui", &ui);
    family(FontFamily::Monospace, "mono", "mono", &mono);
    for (name, _) in FONTS {
        let (then, rest) = match name {
            "mono-bold" => ("mono", &mono),
            _ => ("ui", &ui),
        };
        family(FontFamily::Name(name.into()), name, then, rest);
    }
    for name in ["icon", "icon-fill"] {
        fonts.families.insert(
            FontFamily::Name(name.into()),
            vec![name.into(), "ui".into()],
        );
    }
    ctx.set_fonts(fonts);
}

/// Puts the chosen look into effect. Does nothing while it stays the same.
pub fn follow(ctx: &Context, appearance: Appearance, system_is_dark: bool) {
    let is_dark = match appearance {
        Appearance::Dark => true,
        Appearance::Light => false,
        Appearance::System => system_is_dark,
    };
    let id = egui::Id::new("applied_theme");
    if ctx.data(|d| d.get_temp::<bool>(id)) == Some(is_dark) {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(id, is_dark));
    IS_DARK.store(is_dark, Ordering::Relaxed);
    egui::epaint::set_coverage_gamma(if is_dark { 0.75 } else { 0.9 });
    install_fonts(ctx);
    apply_style(ctx, pal());
}

fn apply_style(ctx: &Context, p: &Palette) {
    let mut v = if p.is_light {
        Visuals::light()
    } else {
        Visuals::dark()
    };
    v.panel_fill = p.bg;
    v.window_fill = p.floating();
    v.extreme_bg_color = p.input;
    v.faint_bg_color = p.raise;
    v.override_text_color = None;
    v.selection.bg_fill = mix(p.panel, p.res, 0.28);
    v.selection.stroke = Stroke::new(1.0_f32, p.t0);
    v.text_cursor = Stroke::new(1.5_f32, p.t0);
    v.hyperlink_color = p.res;
    v.window_rounding = Rounding::same(p.radius + 3.0);
    v.menu_rounding = Rounding::same(p.radius + 1.0);
    v.window_stroke = Stroke::new(1.0_f32, p.line2);
    v.interact_cursor = Some(egui::CursorIcon::PointingHand);
    v.popup_shadow = egui::epaint::Shadow {
        offset: Vec2::new(0.0, 8.0),
        blur: 24.0,
        spread: 0.0,
        color: Color32::from_black_alpha(if p.is_light { 40 } else { 140 }),
    };
    v.window_shadow = v.popup_shadow;

    let radius = Rounding::same(p.radius);
    let w = &mut v.widgets;
    for (state, fill, text, border) in [
        (&mut w.noninteractive, p.panel, p.t1, p.line),
        (&mut w.inactive, p.raise, p.t1, p.line),
        (&mut w.hovered, mix(p.raise, p.t0, 0.07), p.t0, p.line2),
        (&mut w.open, mix(p.raise, p.t0, 0.07), p.t0, p.line2),
        (&mut w.active, mix(p.raise, p.t0, 0.12), p.t0, p.t0),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.fg_stroke = Stroke::new(1.0_f32, text);
        state.bg_stroke = Stroke::new(1.0_f32, border);
        state.rounding = radius;
        state.expansion = 0.0;
    }

    let mut style = (*ctx.style()).clone();
    style.visuals = v;
    style.text_styles = [
        (TextStyle::Heading, font(W::Title, 18.0)),
        (TextStyle::Body, font(W::Regular, 13.0)),
        (TextStyle::Button, font(W::Button, 12.5)),
        (TextStyle::Small, font(W::Regular, 12.0)),
        (TextStyle::Monospace, font(W::Mono, 12.5)),
    ]
    .into();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.interact_size.y = 30.0;
    style.spacing.menu_margin = Margin::same(6.0);
    style.spacing.window_margin = Margin::same(16.0);
    style.spacing.scroll = egui::style::ScrollStyle::floating();
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.floating_width = 3.0;
    // Labels sit inside clickable rows, so they must not swallow the click.
    style.interaction.selectable_labels = false;
    ctx.set_style(style);
}
