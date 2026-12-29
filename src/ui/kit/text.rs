//! Words, numbers and signs.

use super::*;

/// What was captured has letters of the same width. Everything else can be a
/// text of the program, which is shown in the language of the user.
fn is_captured(font: &FontId) -> bool {
    match &font.family {
        egui::FontFamily::Monospace => true,
        egui::FontFamily::Name(name) => name.starts_with("mono"),
        egui::FontFamily::Proportional => false,
    }
}

pub fn layout(ui: &Ui, text: impl Into<String>, font: FontId, color: Color32) -> Arc<Galley> {
    let mut text = text.into();
    if !is_captured(&font) {
        text = t(&text).into_owned();
    }
    ui.painter().layout_no_wrap(text, font, color)
}

/// Explains something while the pointer is on it.
pub trait Explained {
    fn hint(self, text: impl AsRef<str>) -> Self;
}

impl Explained for Response {
    fn hint(self, text: impl AsRef<str>) -> Self {
        self.on_hover_text(t(text.as_ref()))
    }
}

/// One line that ends with … when there is no room for all of it.
pub fn layout_cut(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
    let translated = match is_captured(&font) {
        true => text.into(),
        false => t(text),
    };
    let text = translated.as_ref();
    // Laying out a whole body for one line would be slow.
    let end = text
        .char_indices()
        .nth(600)
        .map_or(text.len(), |(at, _)| at);
    let line = text[..end].replace(['\r', '\n', '\t'], " ");
    let mut job = egui::text::LayoutJob::simple_singleline(line, font, color);
    job.wrap.max_width = width.max(8.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    ui.fonts(|f| f.layout_job(job))
}

/// Text as a control in a row.
pub fn label(
    ui: &mut Ui,
    text: impl Into<String>,
    weight: W,
    size: f32,
    color: Color32,
) -> Response {
    let galley = layout(ui, text, font(weight, size), color);
    galley_label(ui, galley)
}

pub fn galley_label(ui: &mut Ui, galley: Arc<Galley>) -> Response {
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, pal().t1);
    response
}

/// 12 px secondary text.
pub fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    label(ui, text, W::Regular, 12.0, pal().t2)
}

/// Secondary text that does something when it is clicked.
pub fn text_link(ui: &mut Ui, text: &str) -> Response {
    let galley = layout(ui, text, font(W::Regular, 12.0), pal().t2);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    let color = if response.hovered() {
        pal().t0
    } else {
        pal().t2
    };
    ui.painter()
        .galley_with_override_text_color(rect.min, galley, color);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// An active filter. Returns whether it was removed.
pub fn filter_chip(ui: &mut Ui, text: &str) -> bool {
    let p = pal();
    let galley = layout_cut(ui, text, font(W::Medium, 12.0), p.t0, 320.0);
    let size = vec2(galley.size().x + 34.0, 25.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = if response.hovered() {
        mix(p.sel, p.res, 0.12)
    } else {
        p.sel
    };
    ui.painter()
        .rect_filled(rect, Rounding::same(p.radius), fill);
    let at = pos2(rect.left() + 9.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, p.t0);
    glyph(
        ui,
        pos2(rect.right() - 13.0, rect.center().y),
        icon::X,
        12.0,
        p.t1,
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .hint("Remove this filter")
        .clicked()
}

pub fn strong(ui: &mut Ui, text: impl Into<String>) -> Response {
    label(ui, text, W::Semi, 13.0, pal().t0)
}

/// Text over several lines. Returns its height.
pub fn paragraph(ui: &mut Ui, at: Pos2, width: f32, text: &str, size: f32, color: Color32) -> f32 {
    // A browser does not count the space at the end of a line.
    let room = width + 4.0;
    let mut job =
        egui::text::LayoutJob::simple(t(text).into(), font(W::Regular, size), color, room);
    job.sections
        .iter_mut()
        .for_each(|s| s.format.line_height = Some(size * 1.35));
    let galley = ui.fonts(|f| f.layout_job(job));
    let height = galley.size().y;
    ui.painter().galley(at, galley, color);
    height
}

/// Paints one line into a space, cut if it is too long.
pub fn cell(ui: &Ui, rect: Rect, align: Align, text: &str, font: FontId, color: Color32) -> Rect {
    if text.is_empty() {
        return Rect::from_min_size(rect.left_center(), Vec2::ZERO);
    }
    let galley = layout_cut(ui, text, font, color, rect.width());
    let place = Align2([align, Align::Center]).align_size_within_rect(galley.size(), rect);
    ui.painter().galley(place.min, galley, color);
    place
}

pub fn glyph(ui: &Ui, center: Pos2, glyph: &str, size: f32, color: Color32) {
    let center = center - vec2(0.0, size * 0.045);
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        glyph,
        font(W::Icon, size),
        color,
    );
}

pub fn glyph_fill(ui: &Ui, center: Pos2, glyph: &str, size: f32, color: Color32) {
    let center = center - vec2(0.0, size * 0.045);
    ui.painter().text(
        center,
        Align2::CENTER_CENTER,
        glyph,
        font(W::IconFill, size),
        color,
    );
}

/// An icon as a control in a row.
pub fn glyph_label(ui: &mut Ui, text: &str, size: f32, color: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    glyph(ui, rect.center(), text, size, color);
    response
}

pub fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

pub fn method_font(method: &str) -> (FontId, Color32) {
    match method {
        "GET" => (font(W::Mono, 12.5), pal().t1),
        _ => (font(W::MonoBold, 12.5), pal().t0),
    }
}

pub fn method(ui: &Ui, rect: Rect, name: &str) {
    let (font, color) = method_font(name);
    cell(ui, rect, Align::Min, name, font, color);
}

/// The status code in its colour, or `none`.
pub fn status_label(code: u16) -> String {
    match code {
        0 => t("none").into(),
        code => code.to_string(),
    }
}

pub fn status(ui: &Ui, rect: Rect, code: u16) {
    let font = font(W::MonoBold, 12.5);
    cell(
        ui,
        rect,
        Align::Min,
        &status_label(code),
        font,
        status_text(code),
    );
}

pub fn status_in_row(ui: &mut Ui, code: u16) -> Response {
    label(ui, status_label(code), W::MonoBold, 12.5, status_text(code))
}

/// 1284 as 1,284.
pub fn thousands(number: usize) -> String {
    let digits = number.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub fn plural(count: usize, one: &str) -> String {
    if crate::lang::is_turkish() {
        return format!("{} {}", thousands(count), t(one));
    }
    match count {
        1 => format!("1 {one}"),
        _ => format!("{} {one}s", thousands(count)),
    }
}

pub fn format_size(bytes: usize) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
    }
}

/// `9.6 MB`, `22 KB` or `112 B`: two digits are enough in a list.
pub fn short_size(bytes: usize) -> String {
    let round = |value: f64, unit: &str| match value {
        v if v < 9.95 => format!("{v:.1} {unit}"),
        v => format!("{v:.0} {unit}"),
    };
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => round(bytes as f64 / 1024.0, "KB"),
        _ => match bytes as f64 / 1_048_576.0 {
            v if v < 100.0 => format!("{v:.1} MB"),
            v => format!("{v:.0} MB"),
        },
    }
}

/// `42 ms`, `2.1 s` or `3 min`.
pub fn short_duration(ms: u64) -> String {
    match ms {
        0..=999 => format!("{ms} ms"),
        1000..=59_999 => say("{} s", &[&format!("{:.1}", ms as f64 / 1000.0)]),
        60_000..=5_999_999 => say("{} min", &[&(ms / 60_000)]),
        _ => say("{} h", &[&(ms / 3_600_000)]),
    }
}
