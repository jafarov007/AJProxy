//! Tabs, which can be closed, renamed and moved.

use super::*;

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
    list: impl FnMut(&mut Ui, usize),
) -> TabStrip {
    marked_tabs(ui, rect, id, names, active, &[], list)
}

/// The same with a line below those that belong together.
pub fn marked_tabs(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    names: &[String],
    active: usize,
    marked: &[bool],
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
                let text = layout_cut(&row, &own(name), font(weight, 13.0), color, 200.0);
                let cross = if is_on { 20.0 } else { 0.0 };
                let size = vec2(text.size().x + 22.0 + cross, 30.0);
                let (place, tab) = row.allocate_exact_size(size, Sense::click());
                let tab = tab.on_hover_cursor(CursorIcon::PointingHand);
                let color = if tab.hovered() { p.t0 } else { color };
                if is_on {
                    row.painter()
                        .rect_filled(place, Rounding::same(p.radius), p.raise);
                }
                if marked.get(i) == Some(&true) {
                    let line = place.shrink2(vec2(11.0, 0.0)).x_range();
                    let stroke = Stroke::new(2.0_f32, p.res);
                    row.painter().hline(line, place.bottom() + 3.0, stroke);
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
            out.add = add.hint("New tab").clicked();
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
                    let text = layout_cut(ui, &own(name), font(weight, 13.0), color, 160.0);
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
