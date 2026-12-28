//! Building blocks of the design. Sizes are the ones of the approved images.

use egui::{
    pos2, vec2, Align, Align2, Color32, CursorIcon, FontId, Galley, Id, Layout, Mesh, Pos2, Rangef,
    Rect, Response, Rounding, ScrollArea, Sense, Shape, Stroke, TextEdit, Ui, Vec2, Widget,
};
use std::sync::Arc;

pub use super::icons::icon;
pub use super::icons::icon_fill;
pub use super::toast::{copy, toast, toast_error};
pub use crate::theme::{font, mix, pal, status_class, status_text, W};

// ── Places ────────────────────────────────────────────────────────

/// A `Ui` for exactly this space.
pub fn place<R>(
    ui: &mut Ui,
    rect: Rect,
    id: impl std::hash::Hash,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let mut child = ui.child_ui_with_id_source(rect, Layout::top_down(Align::Min), id);
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing = Vec2::ZERO;
    add(&mut child)
}

/// Controls in a row, centred vertically.
pub fn flow<R>(ui: &mut Ui, rect: Rect, gap: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child = ui.child_ui(rect, Layout::left_to_right(Align::Center));
    child.spacing_mut().item_spacing = vec2(gap, 0.0);
    add(&mut child)
}

/// The same from the right edge, so the last control comes first.
pub fn flow_right<R>(ui: &mut Ui, rect: Rect, gap: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut child = ui.child_ui(rect, Layout::right_to_left(Align::Center));
    child.spacing_mut().item_spacing = vec2(gap, 0.0);
    add(&mut child)
}

/// Divides a space from left to right. Zero takes what is left.
pub fn split_x(rect: Rect, widths: &[f32], gap: f32) -> Vec<Rect> {
    ranges(rect.x_range(), widths, gap)
        .into_iter()
        .map(|x| Rect::from_x_y_ranges(x, rect.y_range()))
        .collect()
}

/// The space between panes next to each other: in the dark look, room for
/// the line.
pub fn gap_x() -> f32 {
    pal().gap.max(1.0)
}

pub fn split_y(rect: Rect, heights: &[f32], gap: f32) -> Vec<Rect> {
    ranges(rect.y_range(), heights, gap)
        .into_iter()
        .map(|y| Rect::from_x_y_ranges(rect.x_range(), y))
        .collect()
}

pub fn ranges(space: Rangef, sizes: &[f32], gap: f32) -> Vec<Rangef> {
    let fixed: f32 = sizes.iter().sum::<f32>() + gap * (sizes.len() - 1) as f32;
    let flexible = sizes.iter().filter(|s| **s == 0.0).count().max(1) as f32;
    let rest = ((space.span() - fixed) / flexible).max(0.0);
    let mut at = space.min;
    sizes
        .iter()
        .map(|size| {
            let size = if *size == 0.0 { rest } else { *size };
            let range = Rangef::new(at, at + size);
            at += size + gap;
            range
        })
        .collect()
}

/// Two parts with a border that can be dragged. `first` is the size of the
/// first part as long as nobody dragged it, below one a share of the space.
pub fn draggable(
    ui: &mut Ui,
    id: &str,
    rect: Rect,
    vertical: bool,
    first: f32,
    min: f32,
) -> [Rect; 2] {
    let id = Id::new(("divider", id));
    let gap = if vertical { pal().gap } else { gap_x() };
    let (start, length) = if vertical {
        (rect.top(), rect.height())
    } else {
        (rect.left(), rect.width())
    };
    let moved: Option<f32> = ui.data_mut(|d| d.get_temp(id));
    let first = match first {
        rest if rest < 0.0 => length - pal().gap + rest,
        share if share < 1.0 => ((length - gap) * share).round(),
        size => size,
    };
    let limit = |size: f32| {
        size.clamp(
            min.min(length / 2.0),
            (length - gap - min).max(length / 2.0),
        )
    };
    let size = limit(moved.map_or(first, |share| share * length));
    let line = |size: f32| {
        let (a, b) = (start + size - 1.0, start + size + gap + 1.0);
        if vertical {
            Rect::from_x_y_ranges(rect.x_range(), a..=b)
        } else {
            Rect::from_x_y_ranges(a..=b, rect.y_range())
        }
    };
    let cursor = if vertical {
        CursorIcon::ResizeVertical
    } else {
        CursorIcon::ResizeHorizontal
    };
    let handle = ui
        .interact(line(size), id, Sense::click_and_drag())
        .on_hover_cursor(cursor);
    if handle.double_clicked() {
        ui.data_mut(|d| d.remove::<f32>(id));
    } else if let (true, Some(pointer)) = (handle.dragged(), handle.interact_pointer_pos()) {
        let at = if vertical { pointer.y } else { pointer.x };
        let share = limit(at - start - gap / 2.0) / length;
        ui.data_mut(|d| d.insert_temp(id, share));
    }
    if handle.hovered() || handle.dragged() {
        let bar = line(size);
        let bar = if vertical {
            Rect::from_center_size(bar.center(), vec2(48.0, 3.0))
        } else {
            Rect::from_center_size(bar.center(), vec2(3.0, 48.0))
        };
        // Above the panes that are drawn after this.
        ui.ctx()
            .layer_painter(egui::LayerId::new(egui::Order::Foreground, id))
            .rect_filled(bar, Rounding::same(1.5), pal().t2);
    }
    if vertical {
        [
            Rect::from_min_max(rect.min, pos2(rect.right(), start + size)),
            Rect::from_min_max(pos2(rect.left(), start + size + gap), rect.max),
        ]
    } else {
        [
            Rect::from_min_max(rect.min, pos2(start + size, rect.bottom())),
            Rect::from_min_max(pos2(start + size + gap, rect.top()), rect.max),
        ]
    }
}

// ── Panes ─────────────────────────────────────────────────────────

/// A white card, or in the dark look a part of the window behind a line.
pub fn pane<R>(
    ui: &mut Ui,
    rect: Rect,
    id: impl std::hash::Hash,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let p = pal();
    card(ui, rect);
    if p.gap == 0.0 {
        let edge = ui.clip_rect();
        // The line on the left has its own space, see `gap_x`.
        if rect.left() > edge.left() + 1.0 {
            vline(ui, rect.left() - 1.0, rect.y_range());
        }
        if rect.top() > edge.top() + 1.0 {
            hline(ui, rect.x_range(), rect.top());
        }
    }
    place(ui, rect, id, add)
}

pub fn card(ui: &Ui, rect: Rect) {
    let p = pal();
    let rounding = Rounding::same(p.pane_radius);
    if p.is_light {
        shadow(ui, rect, p.pane_radius);
    }
    ui.painter().rect_filled(rect, rounding, p.panel);
}

/// The shadow of the design: one close to the edge and a wide one below.
pub fn shadow(ui: &Ui, rect: Rect, radius: f32) {
    let tone = |alpha: u8| Color32::from_rgba_unmultiplied(0x1a, 0x2a, 0x44, alpha);
    let near = egui::epaint::Shadow {
        offset: vec2(0.0, 1.0),
        blur: 3.4,
        spread: 0.0,
        color: tone(0x14),
    };
    let painter = ui.painter();
    painter.add(Shape::mesh(near.tessellate(rect, Rounding::same(radius))));
    let below = rect.translate(vec2(0.0, 6.0)).expand(-8.0);
    painter.add(Shape::mesh(blurred(below, 18.0, tone(0x2e))));
}

/// A filled box behind a Gaussian blur, as browsers draw it. The shadows of
/// egui fade in a straight line, which looks harder.
fn blurred(rect: Rect, blur: f32, color: Color32) -> Mesh {
    const STEPS: usize = 6;
    let sigma = blur / 2.0;
    // Integral of the normal distribution, close enough for eight bits.
    let filled = |x: f32| 1.0 / (1.0 + (-1.702 * x / sigma).exp());
    let axis = |from: f32, to: f32| -> Vec<(f32, f32)> {
        let reach = (2.4 * sigma).min((to - from) / 2.0);
        let offsets = |from: f32, to: f32| {
            (0..=STEPS).map(move |i| egui::lerp(from..=to, i as f32 / STEPS as f32))
        };
        offsets(from - 2.4 * sigma, from + reach)
            .chain(offsets(to - reach, to + 2.4 * sigma))
            .map(|at| (at, filled(at - from) * filled(to - at)))
            .collect()
    };
    let xs = axis(rect.left(), rect.right());
    let ys = axis(rect.top(), rect.bottom());
    let mut mesh = Mesh::default();
    for (y, fill_y) in &ys {
        for (x, fill_x) in &xs {
            mesh.colored_vertex(pos2(*x, *y), color.gamma_multiply(fill_x * fill_y));
        }
    }
    let width = xs.len() as u32;
    for row in 0..ys.len() as u32 - 1 {
        for column in 0..width - 1 {
            let at = row * width + column;
            mesh.add_triangle(at, at + 1, at + width);
            mesh.add_triangle(at + 1, at + width, at + width + 1);
        }
    }
    mesh
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Plain,
    Request,
    Response,
}

impl Tone {
    pub fn color(self) -> Color32 {
        match self {
            Tone::Plain => pal().t0,
            Tone::Request => pal().req,
            Tone::Response => pal().res,
        }
    }

    pub fn fill(self) -> Color32 {
        match self {
            Tone::Plain => pal().raise,
            Tone::Request => pal().req_bg,
            Tone::Response => pal().res_bg,
        }
    }
}

/// The title of a pane with controls on the right. Requests and responses
/// are told apart by the line around their title. Returns what is below.
pub fn header(
    ui: &mut Ui,
    rect: Rect,
    title: &str,
    tone: Tone,
    right: impl FnOnce(&mut Ui),
) -> Rect {
    let (bar, rest) = rect.split_top_bottom_at_y(rect.top() + 40.0);
    let galley = layout(ui, title, font(W::Wide, 13.5), pal().t0);
    let shift = if tone == Tone::Plain { 0.0 } else { 2.0 };
    let width = galley.size().x;
    let at = pos2(
        bar.left() + 18.0,
        bar.center().y + shift - galley.size().y / 2.0,
    );
    ui.painter().galley(at, galley, pal().t0);
    if tone != Tone::Plain {
        let turn = bar.left() + 18.0 + width + 24.0 - 12.0;
        let line = vec![
            pos2(bar.left(), bar.top() + 7.0),
            pos2(turn, bar.top() + 7.0),
            pos2(turn + 32.0, bar.top() + 39.0),
            pos2(bar.right(), bar.top() + 39.0),
        ];
        ui.painter()
            .add(Shape::line(line, Stroke::new(1.6_f32, tone.color())));
    }
    let space = Rect::from_min_max(
        pos2(bar.left() + 18.0 + width + 24.0, bar.top()),
        pos2(bar.right() - 10.0, bar.bottom()),
    );
    let mut child = ui.child_ui(space, Layout::right_to_left(Align::Center));
    // In a narrow pane the last ones are cut, rather than drawn on the title.
    child.set_clip_rect(space.expand2(vec2(3.0, 0.0)).intersect(ui.clip_rect()));
    child.spacing_mut().item_spacing = vec2(8.0, 0.0);
    right(&mut child);
    rest
}

pub fn hline(ui: &Ui, x: Rangef, y: f32) {
    let y = ui.painter().round_to_pixel(y);
    ui.painter().rect_filled(
        Rect::from_x_y_ranges(x, y..=y + line_width(ui)),
        Rounding::ZERO,
        pal().line,
    );
}

pub fn vline(ui: &Ui, x: f32, y: Rangef) {
    let x = ui.painter().round_to_pixel(x);
    ui.painter().rect_filled(
        Rect::from_x_y_ranges(x..=x + line_width(ui), y),
        Rounding::ZERO,
        pal().line,
    );
}

/// One point in whole pixels, as lines between two pixels look blurred.
fn line_width(ui: &Ui) -> f32 {
    let scale = ui.ctx().pixels_per_point();
    scale.round().max(1.0) / scale
}

// ── Text ──────────────────────────────────────────────────────────

pub fn layout(ui: &Ui, text: impl Into<String>, font: FontId, color: Color32) -> Arc<Galley> {
    ui.painter().layout_no_wrap(text.into(), font, color)
}

/// One line that ends with … when there is no room for all of it.
pub fn layout_cut(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> Arc<Galley> {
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
        .on_hover_text("Remove this filter")
        .clicked()
}

pub fn strong(ui: &mut Ui, text: impl Into<String>) -> Response {
    label(ui, text, W::Semi, 13.0, pal().t0)
}

/// Text over several lines. Returns its height.
pub fn paragraph(ui: &mut Ui, at: Pos2, width: f32, text: &str, size: f32, color: Color32) -> f32 {
    // A browser does not count the space at the end of a line.
    let room = width + 4.0;
    let mut job = egui::text::LayoutJob::simple(text.into(), font(W::Regular, size), color, room);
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
pub fn glyph_label(ui: &mut Ui, text: &str, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    glyph(ui, rect.center(), text, size, color);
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
        0 => "none".into(),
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
        1000..=59_999 => format!("{:.1} s", ms as f64 / 1000.0),
        60_000..=5_999_999 => format!("{} min", ms / 60_000),
        _ => format!("{} h", ms / 3_600_000),
    }
}

// ── Buttons ───────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Normal,
    Primary,
    Warm,
    Danger,
    Ghost,
}

pub struct Btn {
    text: String,
    icon: Option<&'static str>,
    kind: Kind,
    is_small: bool,
    has_caret: bool,
    is_on: bool,
    enabled: bool,
    fill: Option<Color32>,
}

/// A button. An icon alone makes a square one, which then needs a tooltip.
pub fn btn(text: impl Into<String>) -> Btn {
    Btn {
        text: text.into(),
        icon: None,
        kind: Kind::Normal,
        is_small: false,
        has_caret: false,
        is_on: false,
        enabled: true,
        fill: None,
    }
}

pub fn icon_btn(glyph: &'static str) -> Btn {
    btn("").icon(glyph)
}

impl Btn {
    pub fn icon(mut self, glyph: &'static str) -> Self {
        self.icon = Some(glyph);
        self
    }
    pub fn primary(mut self) -> Self {
        self.kind = Kind::Primary;
        self
    }
    pub fn warm(mut self) -> Self {
        self.kind = Kind::Warm;
        self
    }
    pub fn danger(mut self) -> Self {
        self.kind = Kind::Danger;
        self
    }
    pub fn ghost(mut self) -> Self {
        self.kind = Kind::Ghost;
        self
    }
    pub fn small(mut self) -> Self {
        self.is_small = true;
        self
    }
    /// Opens a list.
    pub fn caret(mut self) -> Self {
        self.has_caret = true;
        self
    }
    /// Stays pressed.
    pub fn on(mut self, on: bool) -> Self {
        self.is_on = on;
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn fill(mut self, color: Color32) -> Self {
        self.fill = Some(color);
        self
    }
}

impl Widget for Btn {
    fn ui(self, ui: &mut Ui) -> Response {
        let p = pal();
        let kind = if self.is_on { Kind::Primary } else { self.kind };
        let (fill, text) = match kind {
            Kind::Normal => (self.fill.unwrap_or(p.raise), p.t0),
            Kind::Primary => (p.t0, p.on),
            Kind::Warm => (p.req, p.on),
            Kind::Danger => (Color32::TRANSPARENT, p.status[3]),
            Kind::Ghost => (Color32::TRANSPARENT, p.t1),
        };
        let weight = match kind {
            Kind::Primary | Kind::Warm => W::Bold,
            _ => W::Button,
        };
        let (height, pad, size) = match self.is_small {
            true => (25.0, 9.0, 12.0),
            false => (30.0, 11.0, 12.5),
        };
        let mut text = text;
        if !self.enabled {
            text = mix(
                text,
                if fill == Color32::TRANSPARENT {
                    p.panel
                } else {
                    fill
                },
                0.55,
            );
        }
        let galley = layout(ui, self.text.clone(), font(weight, size), text);
        let only_icon = self.text.is_empty() && !self.has_caret;
        let mut width = galley.size().x;
        let parts = usize::from(self.icon.is_some())
            + usize::from(!self.text.is_empty())
            + usize::from(self.has_caret);
        width += 15.0 * f32::from(u8::from(self.icon.is_some()) + u8::from(self.has_caret));
        width += 6.0 * (parts.max(1) - 1) as f32 + 2.0 * pad;
        if only_icon {
            width = height;
        }
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), sense);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, &self.text));
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let rounding = Rounding::same(p.radius);
        let fill = match (kind, self.enabled) {
            (_, false) => fill,
            (Kind::Ghost | Kind::Danger, _) if response.is_pointer_button_down_on() => p.raise,
            (Kind::Ghost | Kind::Danger, _) if response.hovered() => mix(p.panel, p.raise, 0.8),
            (Kind::Normal, _) if response.is_pointer_button_down_on() => mix(fill, p.t0, 0.14),
            (Kind::Normal, _) if response.hovered() => mix(fill, p.t0, 0.07),
            _ if response.is_pointer_button_down_on() => mix(fill, p.on, 0.26),
            _ if response.hovered() => mix(fill, p.on, 0.14),
            _ => fill,
        };
        let painter = ui.painter();
        if fill != Color32::TRANSPARENT {
            painter.rect_filled(rect, rounding, fill);
        }
        if kind == Kind::Danger {
            let line = if self.enabled { p.chart[3] } else { p.line2 };
            painter.rect_stroke(rect.shrink(0.5), rounding, Stroke::new(1.0_f32, line));
        }
        if response.has_focus() {
            painter.rect_stroke(rect.expand(2.0), rounding, Stroke::new(1.5_f32, p.t0));
        }
        let mut x = if only_icon {
            rect.center().x - 7.5
        } else {
            rect.left() + pad
        };
        if let Some(icon) = self.icon {
            glyph(ui, pos2(x + 7.5, rect.center().y), icon, 15.0, text);
            x += 21.0;
        }
        if !self.text.is_empty() {
            let width = galley.size().x;
            let y = rect.center().y - galley.size().y / 2.0;
            ui.painter().galley(pos2(x, y), galley, text);
            x += width + 6.0;
        }
        if self.has_caret {
            glyph(
                ui,
                pos2(x + 7.5, rect.center().y),
                icon::CARET_DOWN,
                15.0,
                text,
            );
        }
        response.on_hover_cursor(CursorIcon::PointingHand)
    }
}

/// Exclusive choices side by side. Returns whether another one was picked.
pub fn seg<T: PartialEq + Clone>(
    ui: &mut Ui,
    value: &mut T,
    options: &[(T, &str)],
    small: bool,
) -> bool {
    let p = pal();
    let (height, pad, size) = if small {
        (25.0, 8.0, 12.0)
    } else {
        (30.0, 10.0, 12.5)
    };
    let texts: Vec<_> = options
        .iter()
        .map(|(option, text)| {
            let color = if option == value { p.on } else { p.t2 };
            layout(ui, *text, font(W::Button, size), color)
        })
        .collect();
    let width = texts
        .iter()
        .map(|t| t.size().x + 2.0 * pad + 1.0)
        .sum::<f32>()
        + 5.0;
    let (rect, whole) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    ui.painter()
        .rect_filled(rect, Rounding::same(p.radius), p.raise);
    let mut x = rect.left() + 3.0;
    let mut changed = false;
    for (i, galley) in texts.into_iter().enumerate() {
        let size = vec2(galley.size().x + 2.0 * pad, height - 6.0);
        let part = Rect::from_min_size(pos2(x, rect.top() + 3.0), size);
        let response = ui
            .interact(part, whole.id.with(i), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let is_on = options[i].0 == *value;
        let rounding = Rounding::same(p.radius - 2.0);
        let color = match (is_on, response.hovered()) {
            (true, _) => {
                ui.painter().rect_filled(part, rounding, p.t0);
                p.on
            }
            (false, true) => p.t0,
            _ => p.t2,
        };
        if response.has_focus() {
            let line = Stroke::new(1.5_f32, if is_on { p.res } else { p.t0 });
            ui.painter().rect_stroke(part, rounding, line);
        }
        ui.painter().galley_with_override_text_color(
            part.center() - galley.size() / 2.0,
            galley,
            color,
        );
        if response.clicked() && !is_on {
            *value = options[i].0.clone();
            changed = true;
        }
        x += size.x + 1.0;
    }
    changed
}

/// A switch. `warm` is for the ones that hold traffic.
pub fn toggle(ui: &mut Ui, on: &mut bool, warm: bool) -> Response {
    toggle_with(ui, on, warm, "", 0.0)
}

pub fn toggle_with(ui: &mut Ui, on: &mut bool, warm: bool, text: &str, gap: f32) -> Response {
    let p = pal();
    let galley = layout(ui, text, font(W::Regular, 13.0), p.t1);
    let size = vec2(32.0 + gap + galley.size().x, 24.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, *on, text));
    let t = ui.ctx().animate_bool_with_time(response.id, *on, 0.1);
    let track = Align2::LEFT_CENTER.align_size_within_rect(vec2(32.0, 18.0), rect);
    let full = if warm { p.req } else { p.t0 };
    let painter = ui.painter();
    painter.rect_filled(track, Rounding::same(9.0), mix(p.line2, full, t));
    if response.has_focus() {
        painter.rect_stroke(
            track.expand(2.0),
            Rounding::same(11.0),
            Stroke::new(1.5_f32, p.t0),
        );
    }
    let x = egui::lerp(track.left() + 9.0..=track.left() + 23.0, t);
    painter.circle_filled(pos2(x, track.center().y), 6.0, p.panel);
    let at = pos2(track.right() + gap, rect.center().y - galley.size().y / 2.0);
    painter.galley(at, galley, p.t1);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn check(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    check_with(ui, on, text, false)
}

/// One of several choices.
pub fn radio(ui: &mut Ui, on: bool, text: &str) -> Response {
    check_with(ui, &mut { on }, text, true)
}

fn check_with(ui: &mut Ui, on: &mut bool, text: &str, round: bool) -> Response {
    let p = pal();
    let (weight, color) = match (round, *on) {
        (true, true) => (W::Semi, p.t0),
        _ => (W::Regular, p.t1),
    };
    let galley = layout(ui, text, font(weight, 13.0), color);
    let gap = match (text.is_empty(), round) {
        (true, _) => 0.0,
        (_, true) => 7.0,
        _ => 9.0,
    };
    let size = vec2(15.0 + gap + galley.size().x, 22.0);
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, *on, text));
    let square = Align2::LEFT_CENTER.align_size_within_rect(Vec2::splat(15.0), rect);
    let rounding = Rounding::same(if round { 7.5 } else { 3.0 });
    let painter = ui.painter();
    if *on {
        painter.rect_filled(square, rounding, p.t0);
        if !round {
            glyph(ui, square.center(), icon::CHECK, 11.0, p.on);
        }
    } else {
        let line = if response.hovered() { p.t2 } else { p.line2 };
        painter.rect_stroke(square.shrink(0.75), rounding, Stroke::new(1.5_f32, line));
    }
    if response.has_focus() {
        painter.rect_stroke(square.expand(2.5), rounding, Stroke::new(1.5_f32, p.t0));
    }
    let at = pos2(
        square.right() + gap,
        rect.center().y - galley.size().y / 2.0,
    );
    painter.galley(at, galley, color);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

// ── Fields ────────────────────────────────────────────────────────

pub struct Field<'a> {
    hint: &'a str,
    width: f32,
    is_search: bool,
    icon: Option<&'static str>,
    is_mono: bool,
    is_small: bool,
    is_wrong: bool,
}

pub fn field(width: f32) -> Field<'static> {
    Field {
        hint: "",
        width,
        is_search: false,
        icon: None,
        is_mono: false,
        is_small: false,
        is_wrong: false,
    }
}

impl<'a> Field<'a> {
    pub fn hint<'b>(self, hint: &'b str) -> Field<'b> {
        Field { hint, ..self }
    }
    pub fn search(mut self) -> Self {
        self.is_search = true;
        self.icon = Some(icon::MAGNIFYING_GLASS);
        self
    }
    pub fn icon(mut self, glyph: &'static str) -> Self {
        self.icon = Some(glyph);
        self
    }
    pub fn mono(mut self) -> Self {
        self.is_mono = true;
        self
    }
    pub fn small(mut self) -> Self {
        self.is_small = true;
        self
    }
    /// Marks a value that cannot be used.
    pub fn wrong(mut self, wrong: bool) -> Self {
        self.is_wrong = wrong;
        self
    }

    pub fn show(self, ui: &mut Ui, value: &mut String) -> Response {
        let (height, pad) = if self.is_small {
            (25.0, 8.0)
        } else {
            (30.0, 10.0)
        };
        let (rect, around) = ui.allocate_exact_size(vec2(self.width, height), Sense::click());
        let id = around.id.with("text");
        let has_focus = ui.memory(|m| m.has_focus(id));
        box_around(ui, rect, has_focus, around.hovered(), self.is_wrong);
        let mut inner = rect.shrink2(vec2(pad, 0.0));
        if let Some(icon) = self.icon {
            glyph(
                ui,
                pos2(inner.left() + 7.0, rect.center().y),
                icon,
                14.0,
                pal().t2,
            );
            inner.min.x += 21.0;
        }
        let can_clear = self.is_search && !value.is_empty();
        if can_clear {
            inner.max.x -= 16.0;
        }
        let font = match self.is_mono {
            true => font(W::Mono, 12.5),
            false => font(W::Regular, 13.0),
        };
        let mut child = ui.child_ui(inner, Layout::left_to_right(Align::Center));
        let mut response = child.add(
            TextEdit::singleline(value)
                .id(id)
                .font(font)
                .text_color(pal().t0)
                .hint_text(egui::RichText::new(self.hint).color(pal().t2))
                .frame(false)
                .margin(egui::Margin::ZERO)
                .desired_width(inner.width()),
        );
        if around.clicked() {
            response.request_focus();
        }
        if can_clear {
            let spot = Rect::from_center_size(
                pos2(rect.right() - pad - 4.0, rect.center().y),
                Vec2::splat(20.0),
            );
            let clear = ui
                .interact(spot, around.id.with("clear"), Sense::click())
                .on_hover_cursor(CursorIcon::PointingHand);
            let color = if clear.hovered() { pal().t0 } else { pal().t2 };
            glyph(ui, spot.center(), icon::X, 12.0, color);
            if clear.clicked() {
                value.clear();
                response.mark_changed();
            }
        }
        response
    }
}

fn box_around(ui: &Ui, rect: Rect, has_focus: bool, hovered: bool, is_wrong: bool) {
    ui.painter()
        .extend(box_shapes(rect, has_focus, hovered, is_wrong));
}

fn box_shapes(rect: Rect, has_focus: bool, hovered: bool, is_wrong: bool) -> Vec<Shape> {
    let p = pal();
    let (width, line) = match (is_wrong, has_focus, hovered) {
        (true, ..) => (1.5, p.chart[3]),
        (_, true, _) => (1.5, p.t0),
        (_, _, true) => (1.0, mix(p.line2, p.t0, 0.3)),
        _ => (1.0, p.line2),
    };
    let rounding = Rounding::same(p.radius);
    let line = Stroke::new(width, line);
    vec![
        Shape::rect_filled(rect, rounding, p.input),
        Shape::rect_stroke(rect.shrink(width / 2.0), rounding, line),
    ]
}

/// A number that can be dragged or typed.
pub fn number(ui: &mut Ui, width: f32, value: egui::DragValue) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
    let hovered = ui.rect_contains_pointer(rect);
    let slot = ui.painter().add(Shape::Noop);
    let mut inner = ui.child_ui(
        rect.shrink2(vec2(6.0, 3.0)),
        Layout::left_to_right(Align::Center).with_main_align(Align::Min),
    );
    let style = inner.style_mut();
    style.override_font_id = Some(font(W::Regular, 13.0));
    style.spacing.button_padding = vec2(3.0, 2.0);
    style.spacing.interact_size = vec2(width - 12.0, 20.0);
    let widgets = &mut style.visuals.widgets;
    for visuals in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
    ] {
        visuals.weak_bg_fill = Color32::TRANSPARENT;
        visuals.bg_fill = Color32::TRANSPARENT;
        visuals.bg_stroke = Stroke::NONE;
        visuals.expansion = 0.0;
        visuals.fg_stroke.color = pal().t0;
    }
    let response = inner.add(value);
    let shapes = box_shapes(rect, response.has_focus(), hovered, false);
    ui.painter().set(slot, Shape::Vec(shapes));
    response
}

/// A field that opens a list. The list decides itself when it closes.
pub fn pick(
    ui: &mut Ui,
    id: impl std::hash::Hash,
    text: &str,
    width: Option<f32>,
    small: bool,
    list: impl FnOnce(&mut Ui),
) -> Response {
    let p = pal();
    let (height, pad) = if small { (25.0, 8.0) } else { (30.0, 10.0) };
    let color = p.t0;
    let room = width.map_or(f32::INFINITY, |w| w - 2.0 * pad - 21.0);
    let galley = layout_cut(ui, text, font(W::Regular, 13.0), color, room);
    let width = width.unwrap_or(galley.size().x + 2.0 * pad + 21.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let id = ui.id().with(id);
    let is_open = ui.memory(|m| m.is_popup_open(id));
    box_around(
        ui,
        rect,
        is_open || response.has_focus(),
        response.hovered(),
        false,
    );
    let at = pos2(rect.left() + pad, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, color);
    glyph(
        ui,
        pos2(rect.right() - pad - 7.0, rect.center().y),
        icon::CARET_DOWN,
        14.0,
        p.t2,
    );
    popup(ui, id, &response, rect.width(), list);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A button that opens a list.
pub fn menu(
    ui: &mut Ui,
    id: impl std::hash::Hash,
    button: Btn,
    list: impl FnOnce(&mut Ui),
) -> Response {
    let id = ui.id().with(id);
    let response = ui.add(button);
    popup(ui, id, &response, 0.0, list);
    response
}

fn popup(ui: &Ui, id: Id, opener: &Response, min_width: f32, list: impl FnOnce(&mut Ui)) {
    let ctx = ui.ctx();
    if opener.clicked() {
        ctx.memory_mut(|m| m.toggle_popup(id));
    }
    let width_id = id.with("width");
    if !ctx.memory(|m| m.is_popup_open(id)) {
        ctx.data_mut(|d| d.remove::<f32>(width_id));
        return;
    }
    let min_width = (min_width - 12.0).max(120.0);
    // Entries are as wide as the widest one, which the last frame has found.
    let width = ctx.data(|d| d.get_temp(width_id)).unwrap_or(min_width);
    ctx.data_mut(|d| d.insert_temp(item_width_id(), width));
    let screen = ctx.screen_rect();
    let below = screen.bottom() - opener.rect.bottom() > 220.0;
    let (pivot, at) = match (below, opener.rect.left() < screen.right() - 300.0) {
        (true, true) => (Align2::LEFT_TOP, opener.rect.left_bottom() + vec2(0.0, 4.0)),
        (true, false) => (
            Align2::RIGHT_TOP,
            opener.rect.right_bottom() + vec2(0.0, 4.0),
        ),
        (false, true) => (Align2::LEFT_BOTTOM, opener.rect.left_top() - vec2(0.0, 4.0)),
        (false, false) => (
            Align2::RIGHT_BOTTOM,
            opener.rect.right_top() - vec2(0.0, 4.0),
        ),
    };
    let area = egui::Area::new(id)
        .order(egui::Order::Foreground)
        .constrain(true)
        .fixed_pos(at)
        .pivot(pivot)
        .show(ctx, |ui| {
            popup_frame().show(ui, |ui| {
                ui.set_min_width(min_width);
                ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
                let size = ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, list)
                    .content_size;
                if size.x > width {
                    ctx.data_mut(|d| d.insert_temp(width_id, size.x));
                    ctx.request_repaint();
                }
            });
        });
    ctx.data_mut(|d| d.remove::<f32>(item_width_id()));
    let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
        && ctx
            .input(|i| i.pointer.interact_pos())
            .is_some_and(|at| !area.response.rect.contains(at) && !opener.rect.contains(at));
    if clicked_outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        ctx.memory_mut(|m| m.close_popup());
    }
}

fn item_width_id() -> Id {
    Id::new("item_width")
}

pub fn popup_frame() -> egui::Frame {
    let p = pal();
    egui::Frame::none()
        .fill(p.floating())
        .stroke(Stroke::new(1.0_f32, p.line2))
        .rounding(Rounding::same(p.radius + 1.0))
        .shadow(egui::epaint::Shadow {
            offset: vec2(0.0, 8.0),
            blur: 24.0,
            spread: 0.0,
            color: Color32::from_black_alpha(if p.is_light { 36 } else { 140 }),
        })
        .inner_margin(egui::Margin::same(6.0))
}

pub fn close_popup(ui: &Ui) {
    ui.memory_mut(|m| m.close_popup());
}

/// An entry of a list that closes it. `on` marks the current choice.
pub fn item(ui: &mut Ui, text: &str, on: bool) -> bool {
    let clicked = item_with(ui, None, text, on, "").clicked();
    if clicked {
        close_popup(ui);
        ui.close_menu();
    }
    clicked
}

pub fn item_icon(ui: &mut Ui, glyph: &'static str, text: &str, keys: &str) -> bool {
    let clicked = item_with(ui, Some(glyph), text, false, keys).clicked();
    if clicked {
        close_popup(ui);
        ui.close_menu();
    }
    clicked
}

fn item_with(ui: &mut Ui, icon_left: Option<&str>, text: &str, on: bool, keys: &str) -> Response {
    let p = pal();
    let galley = layout(
        ui,
        text,
        font(if on { W::Semi } else { W::Regular }, 13.0),
        p.t0,
    );
    let keys = layout(ui, keys, font(W::Regular, 12.0), p.t2);
    let left = if icon_left.is_some() { 30.0 } else { 9.0 };
    let wanted = left + galley.size().x + 30.0 + keys.size().x;
    let room = ui.data(|d| d.get_temp(item_width_id())).unwrap_or(600.0);
    let width = wanted.max(ui.available_width().min(room));
    let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter()
            .rect_filled(rect, Rounding::same(p.radius - 2.0), p.raise);
    }
    if let Some(icon) = icon_left {
        glyph(
            ui,
            pos2(rect.left() + 15.0, rect.center().y),
            icon,
            15.0,
            p.t1,
        );
    }
    let y = rect.center().y;
    let at = pos2(rect.left() + left, y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, p.t0);
    let at = pos2(rect.right() - 9.0 - keys.size().x, y - keys.size().y / 2.0);
    ui.painter().galley(at, keys, p.t2);
    if on {
        glyph(ui, pos2(rect.right() - 13.0, y), icon::CHECK, 13.0, p.t0);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// The first line of the menu of a tab. Enter finishes it.
pub fn rename(ui: &mut Ui, name: &mut String) {
    ui.horizontal(|ui| {
        muted(ui, "Name");
        let response = field(170.0).show(ui, name);
        let is_done =
            ui.input(|i| i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Escape));
        if response.lost_focus() && is_done {
            ui.close_menu();
        }
    });
}

#[derive(Default)]
pub struct TabStrip {
    pub select: Option<usize>,
    pub close: Option<usize>,
    pub add: bool,
}

/// Tabs that can be closed. `list` fills the context menu of each one.
pub fn tabs(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    names: &[String],
    active: usize,
    mut list: impl FnMut(&mut Ui, usize),
) -> TabStrip {
    let p = pal();
    let mut out = TabStrip::default();
    place(ui, rect, id, |ui| {
        ScrollArea::horizontal().id_source(id).show(ui, |ui| {
            let line =
                Rect::from_min_size(ui.max_rect().min, vec2(ui.available_width(), rect.height()));
            let mut row = ui.child_ui(line, Layout::left_to_right(Align::Center));
            row.spacing_mut().item_spacing = vec2(2.0, 0.0);
            for (i, name) in names.iter().enumerate() {
                let is_on = i == active;
                let (weight, color) = if is_on {
                    (W::Semi, p.t0)
                } else {
                    (W::Medium, p.t2)
                };
                let name = if name.is_empty() { "Unnamed" } else { name };
                let text = layout_cut(&row, name, font(weight, 13.0), color, 200.0);
                let cross = if is_on { 20.0 } else { 0.0 };
                let size = vec2(text.size().x + 22.0 + cross, 30.0);
                let (place, tab) = row.allocate_exact_size(size, Sense::click());
                let tab = tab.on_hover_cursor(CursorIcon::PointingHand);
                let color = if tab.hovered() { p.t0 } else { color };
                if is_on {
                    row.painter()
                        .rect_filled(place, Rounding::same(p.radius), p.raise);
                }
                let at = pos2(place.left() + 11.0, place.center().y - text.size().y / 2.0);
                row.painter()
                    .galley_with_override_text_color(at, text, color);
                if is_on {
                    let at = pos2(place.right() - 17.0, place.center().y);
                    let spot = Rect::from_center_size(at, Vec2::splat(19.0));
                    let close = row
                        .interact(spot, tab.id.with("close"), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand);
                    if close.hovered() {
                        let fill = mix(p.raise, p.t0, 0.12);
                        row.painter().rect_filled(spot, Rounding::same(4.0), fill);
                    }
                    glyph(&row, at, icon::X, 13.0, p.t0);
                    if close.clicked() {
                        out.close = Some(i);
                    }
                }
                if tab.middle_clicked() {
                    out.close = Some(i);
                } else if tab.clicked() {
                    out.select = Some(i);
                }
                tab.context_menu(|ui| list(ui, i));
            }
            let add = row.add(icon_btn(icon::PLUS).ghost());
            out.add = add.on_hover_text("New tab").clicked();
            let used = row.min_rect();
            ui.allocate_rect(used, Sense::hover());
        });
    });
    out
}

/// Tabs that only switch. Returns the one that was clicked.
pub fn plain_tabs(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    names: &[String],
    active: usize,
    mut list: impl FnMut(&mut Ui, usize),
) -> Option<usize> {
    let p = pal();
    let mut clicked = None;
    place(ui, rect, id, |ui| {
        ScrollArea::horizontal().id_source(id).show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 0.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, name) in names.iter().enumerate() {
                    let is_on = i == active;
                    let (weight, color) = if is_on {
                        (W::Semi, p.t0)
                    } else {
                        (W::Medium, p.t2)
                    };
                    let name = if name.is_empty() { "Unnamed" } else { name };
                    let text = layout_cut(ui, name, font(weight, 13.0), color, 160.0);
                    let size = vec2(text.size().x + 22.0, 26.0);
                    let (place, tab) = ui.allocate_exact_size(size, Sense::click());
                    let color = if tab.hovered() { p.t0 } else { color };
                    if is_on {
                        ui.painter()
                            .rect_filled(place, Rounding::same(p.radius), p.raise);
                    }
                    let at = place.center() - text.size() / 2.0;
                    ui.painter()
                        .galley_with_override_text_color(at, text, color);
                    let tab = tab.on_hover_cursor(CursorIcon::PointingHand);
                    if tab.clicked() {
                        clicked = Some(i);
                    }
                    tab.context_menu(|ui| list(ui, i));
                }
            });
        });
    });
    clicked
}

/// An entry of a list with two lines and an arrow, for messages on hold.
#[allow(clippy::too_many_arguments)]
pub fn held_row(
    ui: &mut Ui,
    id: impl std::hash::Hash,
    rect: Rect,
    on: bool,
    up: bool,
    first: &[(&str, W)],
    second: &str,
    right: &str,
) -> Response {
    let p = pal();
    let response = row(ui, id, rect, on);
    if rect.top() > ui.clip_rect().top() + 1.0 {
        hline(ui, rect.x_range(), rect.top());
    }
    let (arrow, color) = match up {
        true => (icon::ARROW_RIGHT, p.req),
        false => (icon::ARROW_LEFT, p.res),
    };
    glyph(
        ui,
        pos2(rect.left() + 27.5, rect.center().y),
        arrow,
        19.0,
        color,
    );
    let time = layout(ui, right, font(W::Regular, 12.0), p.t2);
    let edge = rect.right() - 14.0;
    let at = pos2(edge - time.size().x, rect.center().y - time.size().y / 2.0);
    let mut x = rect.left() + 48.0;
    let end = at.x - 11.0;
    ui.painter().galley(at, time, p.t2);
    for (text, weight) in first {
        let line = Rect::from_min_max(pos2(x, rect.top() + 9.0), pos2(end, rect.top() + 27.0));
        x = cell(ui, line, Align::Min, text, font(*weight, 12.5), p.t0).right() + 3.6;
    }
    let line = Rect::from_min_max(
        pos2(rect.left() + 48.0, rect.top() + 27.0),
        pos2(end, rect.top() + 45.0),
    );
    cell(ui, line, Align::Min, second, font(W::Regular, 12.0), p.t2);
    response
}

/// A grey box of the top bar. Returns the space inside.
pub fn chip(ui: &mut Ui, width: f32, clickable: bool) -> (Rect, Response) {
    let p = pal();
    let sense = if clickable {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(width + 20.0, 30.0), sense);
    let fill = match clickable && response.hovered() {
        true => mix(p.chip, p.t0, 0.05),
        false => p.chip,
    };
    ui.painter()
        .rect_filled(rect, Rounding::same(p.radius), fill);
    let response = match clickable {
        true => response.on_hover_cursor(CursorIcon::PointingHand),
        false => response,
    };
    (rect.shrink2(vec2(10.0, 0.0)), response)
}

// ── Lists and tables ──────────────────────────────────────────────

/// A row that can be clicked, with the colour of its state behind it.
pub fn row(ui: &mut Ui, id: impl std::hash::Hash, rect: Rect, selected: bool) -> Response {
    let response = ui
        .interact(rect, ui.id().with(id), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let fill = match (selected, response.hovered()) {
        (true, _) => Some(pal().sel),
        (_, true) => Some(mix(pal().panel, pal().raise, 0.55)),
        _ => None,
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(rect, Rounding::ZERO, fill);
    }
    response
}

/// Column positions of a table. The cells keep 8 px on both sides, the outer
/// ones 18.
pub struct Table {
    columns: Vec<Rangef>,
}

impl Table {
    pub fn new(space: Rangef, widths: &[f32]) -> Self {
        let mut columns = ranges(space, widths, 0.0);
        let last = columns.len() - 1;
        for (i, column) in columns.iter_mut().enumerate() {
            column.min += if i == 0 { 18.0 } else { 8.0 };
            column.max -= if i == last { 18.0 } else { 8.0 };
        }
        Self { columns }
    }

    /// Columns whose borders can be dragged in the head of the table.
    pub fn resizable(ui: &mut Ui, id: &str, head: Rect, widths: &[f32]) -> Self {
        let id = Id::new(("columns", id));
        let mut widths = widths.to_vec();
        let moved: Vec<f32> = ui.data_mut(|d| d.get_temp(id)).unwrap_or_default();
        let mut moved = if moved.len() == widths.len() {
            moved
        } else {
            vec![0.0; widths.len()]
        };
        for (width, moved) in widths.iter_mut().zip(&moved) {
            if *width > 0.0 {
                *width = (*width + moved).max(36.0);
            }
        }
        let places = ranges(head.x_range(), &widths, 0.0);
        let flexible = widths
            .iter()
            .position(|w| *w == 0.0)
            .unwrap_or(widths.len());
        for (border, place) in places.iter().enumerate().skip(1) {
            // The border moves the column on the side away from the one that
            // takes the rest of the space.
            let (column, sign) = if border <= flexible {
                (border - 1, 1.0)
            } else {
                (border, -1.0)
            };
            let x = place.min;
            let grip = Rect::from_x_y_ranges(x - 4.0..=x + 4.0, head.y_range());
            let grip = ui
                .interact(grip, id.with(border), Sense::click_and_drag())
                .on_hover_cursor(CursorIcon::ResizeHorizontal);
            if grip.double_clicked() {
                moved[column] = 0.0;
            } else if grip.dragged() {
                moved[column] += sign * grip.drag_delta().x;
            }
            if grip.hovered() || grip.dragged() {
                let line = Stroke::new(1.5_f32, pal().line2);
                ui.painter().vline(x, head.y_range().shrink(5.0), line);
            }
            if grip.dragged() || grip.double_clicked() {
                ui.data_mut(|d| d.insert_temp(id, moved.clone()));
            }
        }
        Self::new(head.x_range(), &widths)
    }

    pub fn cell(&self, row: Rect, column: usize) -> Rect {
        let x = self.columns[column];
        Rect::from_x_y_ranges(x.min..=x.max.max(x.min), row.y_range())
    }

    /// Titles, aligned to the right when they start with `>`.
    pub fn head(&self, ui: &Ui, row: Rect, titles: &[&str]) {
        for (i, title) in titles.iter().enumerate() {
            let (align, title) = match title.strip_prefix('>') {
                Some(title) => (Align::Max, title),
                None => (Align::Min, *title),
            };
            let mut place = self.cell(row, i);
            if align == Align::Max {
                // Titles may be longer than the values below them.
                place.min.x -= 24.0;
            }
            cell(ui, place, align, title, font(W::Medium, 12.0), pal().t2);
        }
    }
}

/// The title of a column that sorts the table. `direction` is set for the
/// sorted column, true when ascending. Returns whether it was clicked.
pub fn sort_title(
    ui: &mut Ui,
    id: impl std::hash::Hash,
    rect: Rect,
    title: &str,
    direction: Option<bool>,
) -> bool {
    if title.is_empty() {
        return false;
    }
    let p = pal();
    let (align, title) = match title.strip_prefix('>') {
        Some(title) => (Align::Max, title),
        None => (Align::Min, title),
    };
    let response = ui
        .interact(
            rect.shrink2(vec2(0.0, 3.0)),
            ui.id().with(id),
            Sense::click(),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    let color = if response.hovered() { p.t0 } else { p.t2 };
    let mut place = rect;
    let caret = 15.0;
    if direction.is_some() && align == Align::Max {
        place.max.x -= caret;
    }
    let text = cell(ui, place, align, title, font(W::Medium, 12.0), color);
    if let Some(ascending) = direction {
        let glyph_name = if ascending {
            icon::CARET_UP
        } else {
            icon::CARET_DOWN
        };
        glyph(
            ui,
            pos2(text.right() + 9.5, rect.center().y),
            glyph_name,
            12.0,
            color,
        );
    }
    response.clicked()
}

/// A list of rows with the same height, of which only the visible ones are
/// drawn.
pub fn rows(
    ui: &mut Ui,
    id: &str,
    rect: Rect,
    height: f32,
    count: usize,
    mut add: impl FnMut(&mut Ui, usize, Rect),
) {
    rows_to(ui, id, rect, height, count, None, |ui, i, rect| {
        add(ui, i, rect)
    });
}

/// Like [`rows`], and brings a row into view.
pub fn rows_to(
    ui: &mut Ui,
    id: &str,
    rect: Rect,
    height: f32,
    count: usize,
    show: Option<usize>,
    add: impl FnMut(&mut Ui, usize, Rect),
) -> f32 {
    let area = ScrollArea::vertical();
    rows_in(ui, area, id, rect, height, count, show, add)
}

/// Like [`rows_to`], and follows new rows as long as the end is in view.
pub fn rows_growing(
    ui: &mut Ui,
    id: &str,
    rect: Rect,
    height: f32,
    count: usize,
    show: Option<usize>,
    add: impl FnMut(&mut Ui, usize, Rect),
) {
    let area = ScrollArea::vertical().stick_to_bottom(show.is_none());
    rows_in(ui, area, id, rect, height, count, show, add);
}

/// Returns how far the list is scrolled.
#[allow(clippy::too_many_arguments)]
fn rows_in(
    ui: &mut Ui,
    area: ScrollArea,
    id: &str,
    rect: Rect,
    height: f32,
    count: usize,
    show: Option<usize>,
    mut add: impl FnMut(&mut Ui, usize, Rect),
) -> f32 {
    place(ui, rect, id, |ui| {
        let mut area = area.id_source(id).auto_shrink([false, false]);
        if let Some(row) = show {
            let id = ui.make_persistent_id(Id::new(id));
            let state = egui::scroll_area::State::load(ui.ctx(), id).unwrap_or_default();
            let top = row as f32 * height;
            if top < state.offset.y {
                area = area.vertical_scroll_offset(top);
            } else if top + height > state.offset.y + rect.height() {
                area = area.vertical_scroll_offset(top + height - rect.height());
            }
        }
        area.show_viewport(ui, |ui, view| {
            ui.set_height(height * count as f32);
            let origin = ui.max_rect().left_top();
            let first = (view.top() / height).floor().max(0.0) as usize;
            let last = ((view.bottom() / height).ceil() as usize).min(count);
            for i in first..last {
                let at = pos2(rect.left(), origin.y + i as f32 * height);
                add(ui, i, Rect::from_min_size(at, vec2(rect.width(), height)));
            }
        })
        .state
        .offset
        .y
    })
}

/// Free content that scrolls. `add` returns the bottom of what it drew.
pub fn scroll(ui: &mut Ui, id: &str, rect: Rect, add: impl FnOnce(&mut Ui, Rect) -> f32) {
    place(ui, rect, id, |ui| {
        ScrollArea::vertical()
            .id_source(id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let space = Rect::from_min_size(ui.max_rect().min, rect.size());
                let bottom = add(ui, space);
                let used = Rect::from_min_max(space.min, pos2(space.right(), bottom));
                ui.allocate_rect(used, Sense::hover());
            });
    });
}

// ── Code ──────────────────────────────────────────────────────────

use super::syntax::{self, Language, LINE_HEIGHT};
use crate::changes::Change;

const GUTTER: f32 = 36.0;

/// Lines with a colour behind them, by number from one. The text says what
/// was there before.
#[derive(Clone, Default, PartialEq)]
pub struct Notes(pub std::collections::BTreeMap<usize, (Tone, Option<String>)>);

impl Notes {
    pub fn of(changes: &[Change], tone: Tone) -> Self {
        let mut notes = Self::default();
        for change in changes {
            let note = notes.0.entry(change.line).or_insert((tone, None));
            if !change.old.is_empty() {
                let old = note.1.get_or_insert_with(String::new);
                if !old.is_empty() {
                    old.push_str(", ");
                }
                old.push_str(&change.old);
            }
        }
        notes
    }
}

#[derive(Default)]
struct Differ;

/// What two compared texts are.
#[derive(Clone, Copy, Hash)]
pub enum Compared {
    Request,
    Response,
    Body,
}

impl egui::util::cache::ComputerMut<(&str, &str, Compared), Arc<Vec<Change>>> for Differ {
    fn compute(&mut self, (old, new, what): (&str, &str, Compared)) -> Arc<Vec<Change>> {
        Arc::new(match what {
            Compared::Request => crate::changes::of_request(old, new),
            Compared::Response => crate::changes::of_message(old, new),
            Compared::Body => crate::changes::of_body(old, new, 1),
        })
    }
}

/// Differences between two messages, worked out only when they change.
pub fn changes_between(ui: &Ui, old: &str, new: &str, what: Compared) -> Arc<Vec<Change>> {
    type Cache = egui::util::cache::FrameCache<Arc<Vec<Change>>, Differ>;
    ui.memory_mut(|m| m.caches.cache::<Cache>().get((old, new, what)))
}

/// Number of differing values as a text.
pub fn count_changes(changes: &[Change]) -> String {
    format!("{} changed", plural(changes.len(), "value"))
}

pub fn code_view(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    text: &str,
    language: Language,
    notes: &Notes,
) -> Response {
    const LIMIT: usize = 256 * 1024;

    // Laying out megabytes would stall the window.
    let mut shown = text;
    let mut rect = rect;
    if text.len() > LIMIT {
        let end = (0..=LIMIT)
            .rev()
            .find(|i| text.is_char_boundary(*i))
            .unwrap_or(0);
        shown = &text[..end];
        let note = format!(
            "Showing the first {} of {}. Copy and export contain all of it.",
            format_size(LIMIT),
            format_size(text.len())
        );
        let at = rect.min + vec2(12.0, 10.0);
        let height = notice(ui, at, rect.width() - 24.0, icon::INFO, &note, pal().res);
        rect.min.y += height + 12.0;
    }
    code(ui, rect, id, &mut shown, language, notes).response
}

pub fn code_edit(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    text: &mut dyn egui::TextBuffer,
    language: Language,
    notes: &Notes,
) -> egui::text_edit::TextEditOutput {
    code(ui, rect, id, text, language, notes)
}

fn code(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    buffer: &mut dyn egui::TextBuffer,
    language: Language,
    notes: &Notes,
) -> egui::text_edit::TextEditOutput {
    place(ui, rect, id, |ui| {
        ScrollArea::vertical()
            .id_source(id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let inner = Rect::from_min_max(
                    ui.max_rect().min + vec2(18.0 + GUTTER, 8.0),
                    pos2(ui.max_rect().right() - 14.0, f32::INFINITY),
                );
                let behind = ui.painter().add(Shape::Noop);
                let mut child = ui.child_ui(inner, Layout::top_down(Align::Min));
                let mut layouter =
                    |ui: &Ui, text: &str, width: f32| syntax::layouter(ui, text, language, width);
                let output = TextEdit::multiline(buffer)
                    .id_source(id)
                    .font(font(W::Mono, 12.5))
                    .frame(false)
                    .margin(egui::Margin::ZERO)
                    .layouter(&mut layouter)
                    .desired_width(inner.width())
                    .min_size(vec2(0.0, rect.height() - 16.0))
                    .show(&mut child);
                let marks = lines(ui, rect, &output, notes);
                ui.painter().set(behind, Shape::Vec(marks));
                let used = Rect::from_min_max(
                    ui.max_rect().min,
                    pos2(rect.right(), child.min_rect().bottom() + 8.0),
                );
                ui.allocate_rect(used, Sense::hover());
                output
            })
            .inner
    })
}

/// Paints the line numbers and notes, and returns what belongs behind.
fn lines(
    ui: &Ui,
    rect: Rect,
    output: &egui::text_edit::TextEditOutput,
    notes: &Notes,
) -> Vec<Shape> {
    let p = pal();
    let clip = ui.clip_rect().expand(LINE_HEIGHT);
    let mut behind = vec![];
    let mut line = 1;
    let mut starts = true;
    let last = output.galley.rows.len() - 1;
    for (index, row) in output.galley.rows.iter().enumerate() {
        let y = Rangef::new(row.rect.top(), row.rect.bottom());
        // Without any text the row is lower than a line.
        let height = y.span().max(LINE_HEIGHT);
        let y = Rangef::new(
            y.min + output.galley_pos.y,
            y.min + output.galley_pos.y + height,
        );
        let is_visible = y.max > clip.top() && y.min < clip.bottom();
        let note = notes.0.get(&line);
        if let (true, Some((tone, was))) = (is_visible, note) {
            let band = Rect::from_x_y_ranges(rect.x_range(), y);
            behind.push(Shape::rect_filled(band, Rounding::ZERO, tone.fill()));
            if let (true, Some(was)) = (row.ends_with_newline || index == last, was) {
                was_note(
                    ui,
                    pos2(output.galley_pos.x + row.rect.right() + 18.0, y.center()),
                    was,
                );
            }
        }
        if starts && is_visible {
            ui.painter().text(
                pos2(output.galley_pos.x - 14.0, y.center()),
                Align2::RIGHT_CENTER,
                line,
                font(W::Mono, 11.0),
                p.t2,
            );
        }
        starts = row.ends_with_newline;
        if starts {
            line += 1;
        }
    }
    behind
}

/// `was` with the old value crossed out.
fn was_note(ui: &Ui, at: Pos2, old: &str) {
    let p = pal();
    if old.is_empty() {
        return;
    }
    let mut job = egui::text::LayoutJob::default();
    let plain = egui::TextFormat::simple(font(W::Regular, 12.0), p.t2);
    job.append("was ", 0.0, plain);
    let mut crossed = egui::TextFormat::simple(font(W::Mono, 12.0), p.t2);
    crossed.strikethrough = Stroke::new(1.0_f32, p.t2);
    let old: String = old.chars().take(60).collect();
    job.append(&old, 0.0, crossed);
    let galley = ui.fonts(|f| f.layout_job(job));
    ui.painter()
        .galley(pos2(at.x, at.y - galley.size().y / 2.0), galley, p.t2);
}

// ── Diagrams ──────────────────────────────────────────────────────

/// A rectangle with sharp edges. egui softens them, which blurs thin bars.
pub fn block(ui: &Ui, rect: Rect, color: Color32) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    let scale = ui.ctx().pixels_per_point();
    let snap = |v: f32| (v * scale).round() / scale;
    let min = pos2(snap(rect.left()), snap(rect.top()));
    let max = pos2(
        snap(rect.right()).max(min.x + 1.0 / scale),
        snap(rect.bottom()).max(min.y + 1.0 / scale),
    );
    let mut mesh = Mesh::default();
    mesh.add_colored_rect(Rect::from_min_max(min, max), color);
    ui.painter().add(Shape::mesh(mesh));
}

pub use crate::insight::Counts;

/// Bars of answers by class, one above the other.
pub fn stacked(ui: &Ui, rect: Rect, bins: &[Counts], max: f32, gap: f32, opacity: f32) {
    let width = rect.width() / bins.len().max(1) as f32;
    for (i, bin) in bins.iter().enumerate() {
        let x = rect.left() + i as f32 * width;
        let mut y = rect.bottom();
        for (class, count) in bin.iter().enumerate().filter(|(_, count)| **count > 0) {
            let least: f32 = if class > 1 { 2.0 } else { 0.6 };
            let height = (*count as f32 / max * rect.height()).max(least);
            let bar = Rect::from_min_max(pos2(x, y - height), pos2(x + width - gap, y));
            let color = pal().chart[class];
            block(ui, bar, mix(pal().panel, color, opacity));
            y -= height;
        }
    }
}

/// One bar divided by class. Returns the part of each class.
pub fn shares(ui: &Ui, rect: Rect, counts: &Counts) -> Vec<(usize, Rect)> {
    let total: u32 = counts.iter().sum();
    let mut x = rect.left();
    let mut parts = vec![];
    for (class, count) in counts.iter().enumerate().filter(|(_, count)| **count > 0) {
        let width = (*count as f32 / total as f32 * rect.width()).max(3.0);
        let part = Rect::from_min_size(
            pos2(x, rect.top()),
            vec2((width - 1.0).max(2.0), rect.height()),
        );
        block(ui, part, pal().chart[class]);
        parts.push((class, part));
        x += width;
    }
    parts
}

/// The dark box with an explanation next to the pointer.
pub fn tip(ui: &Ui, at: Pos2, pivot: Align2, lines: &[&str]) {
    let p = pal();
    let mut job = egui::text::LayoutJob::default();
    let last = lines.len() - 1;
    for (i, line) in lines.iter().enumerate() {
        // Text between stars is strong.
        for (part, text) in line.split('*').enumerate() {
            let weight = if part % 2 == 1 { W::Bold } else { W::Regular };
            let color = if i == last && i > 0 {
                mix(p.on, p.t0, 0.3)
            } else {
                p.on
            };
            let mut format = egui::TextFormat::simple(font(weight, 12.5), color);
            format.line_height = Some(17.5);
            job.append(text, 0.0, format.clone());
            if i < last && part == line.matches('*').count() {
                job.append("\n", 0.0, format);
            }
        }
    }
    let galley = ui.fonts(|f| f.layout_job(job));
    let size = galley.size() + vec2(22.0, 14.0);
    let mut rect = pivot.anchor_size(at, size);
    let screen = ui.ctx().screen_rect().shrink(4.0);
    rect = rect.translate(vec2(
        (screen.left() - rect.left()).max(0.0) + (screen.right() - rect.right()).min(0.0),
        (screen.top() - rect.top()).max(0.0) + (screen.bottom() - rect.bottom()).min(0.0),
    ));
    let painter = ui
        .ctx()
        .layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::new("tip")));
    let shadow = egui::epaint::Shadow {
        offset: vec2(0.0, 8.0),
        blur: 24.0,
        spread: 0.0,
        color: Color32::from_black_alpha(80),
    };
    painter.add(Shape::mesh(
        shadow.tessellate(rect, Rounding::same(p.radius)),
    ));
    painter.rect_filled(rect, Rounding::same(p.radius), p.t0);
    painter.galley(rect.min + vec2(11.0, 7.0), galley, p.on);
}

/// Says what is missing and what to do next.
pub fn empty(ui: &mut Ui, rect: Rect, glyph_name: &str, title: &str, hint: &str) {
    let p = pal();
    let width = (rect.width() - 40.0).clamp(80.0, 380.0);
    let mut job = egui::text::LayoutJob::simple(hint.into(), font(W::Regular, 13.0), p.t2, width);
    job.halign = Align::Center;
    job.sections
        .iter_mut()
        .for_each(|s| s.format.line_height = Some(18.0));
    let hint = ui.fonts(|f| f.layout_job(job));
    let height = 30.0 + 12.0 + 18.0 + 6.0 + hint.size().y;
    let top = rect.center().y - (height / 2.0).min(rect.height() / 2.0 - 4.0) - 6.0;
    let x = rect.center().x;
    glyph(ui, pos2(x, top + 15.0), glyph_name, 28.0, p.line2);
    let title = layout(ui, title, font(W::Wide, 14.0), p.t0);
    let at = pos2(x - title.size().x / 2.0, top + 42.0);
    ui.painter().galley(at, title, p.t0);
    ui.painter().galley(pos2(x, top + 66.0), hint, p.t2);
}

/// A message across the width of a pane. Returns its height.
pub fn notice(
    ui: &mut Ui,
    at: Pos2,
    width: f32,
    glyph_name: &str,
    text: &str,
    color: Color32,
) -> f32 {
    let p = pal();
    let mut job =
        egui::text::LayoutJob::simple(text.into(), font(W::Regular, 13.0), p.t0, width - 50.0);
    job.sections
        .iter_mut()
        .for_each(|s| s.format.line_height = Some(17.5));
    let galley = ui.fonts(|f| f.layout_job(job));
    let rect = Rect::from_min_size(at, vec2(width, galley.size().y + 16.0));
    ui.painter()
        .rect_filled(rect, Rounding::same(p.radius), mix(p.panel, color, 0.12));
    glyph(
        ui,
        pos2(rect.left() + 19.0, rect.top() + 17.0),
        glyph_name,
        16.0,
        color,
    );
    ui.painter()
        .galley(rect.min + vec2(38.0, 8.0), galley, p.t0);
    rect.height()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short_and_grouped() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1284), "1,284");
        assert_eq!(thousands(1_000_000), "1,000,000");
        assert_eq!(plural(1, "request"), "1 request");
        assert_eq!(short_size(1126), "1.1 KB");
        assert_eq!(format_size(1023), "1023 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(3 * 1_048_576), "3.0 MB");
        assert_eq!(short_size(22 * 1024), "22 KB");
        assert_eq!(short_size(10_066_330), "9.6 MB");
        assert_eq!(short_duration(2100), "2.1 s");
    }

    #[test]
    fn the_rest_goes_to_the_flexible_parts() {
        let parts = ranges(Rangef::new(0.0, 100.0), &[20.0, 0.0, 30.0], 5.0);
        assert_eq!(parts[1], Rangef::new(25.0, 65.0));
        assert_eq!(parts[2], Rangef::new(70.0, 100.0));
    }
}
