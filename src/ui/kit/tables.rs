//! Lists and tables, which only draw the rows in view.

use super::*;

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
