//! Buttons, switches and other things to press.

use super::*;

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
pub fn btn(text: impl AsRef<str>) -> Btn {
    Btn {
        text: text.as_ref().to_string(),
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
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, t(&self.text)));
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
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, *on, t(text)));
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
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, *on, t(text)));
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

/// A color that can be chosen.
pub fn swatch(ui: &mut Ui, color: Color32, is_on: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    let radius = if response.hovered() { 8.5 } else { 7.5 };
    ui.painter().circle_filled(rect.center(), radius, color);
    if is_on {
        let line = Stroke::new(1.5_f32, pal().t0);
        ui.painter().circle_stroke(rect.center(), 11.0, line);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}
