//! Lists that open below a button.

use super::*;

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
        .constrain_to(screen.shrink(8.0))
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
