//! Fields to write in.

use super::*;

pub struct Field<'a> {
    hint: &'a str,
    width: f32,
    is_search: bool,
    icon: Option<&'static str>,
    is_mono: bool,
    is_small: bool,
    is_wrong: bool,
    is_secret: bool,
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
        is_secret: false,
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

    /// Only shows dots.
    pub fn secret(mut self) -> Self {
        self.is_secret = true;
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
                .password(self.is_secret)
                .text_color(pal().t0)
                .hint_text(egui::RichText::new(t(self.hint)).color(pal().t2))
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

pub(super) fn box_around(ui: &Ui, rect: Rect, has_focus: bool, hovered: bool, is_wrong: bool) {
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
