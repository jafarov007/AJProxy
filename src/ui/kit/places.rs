//! Where things go on a page.

use super::*;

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
