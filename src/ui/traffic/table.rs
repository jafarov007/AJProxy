//! The list of requests.

use super::*;

const ROW: f32 = 27.0;

/// Space of the bars that show when each request was running.
const FLOW: f32 = 236.0;

const COLUMNS: [f32; 10] = [64.0, 74.0, 142.0, 0.0, 62.0, 86.0, 74.0, 78.0, FLOW, 84.0];

/// Arrow keys move the selection, Ctrl+R and Ctrl+I hand it to a tool.
/// Returns whether the selection moved.
pub(super) fn keyboard(
    ui: &Ui,
    shown: &[Arc<HttpEntry>],
    selected: &mut Option<u32>,
    action: &mut TrafficAction,
) -> bool {
    if let Some(id) = *selected {
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::R)) {
            action.send_to = Some((id, Tool::Repeater));
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::I)) {
            action.send_to = Some((id, Tool::Intruder));
        }
    }
    if shown.is_empty() || ui.memory(|m| m.focused().is_some()) {
        return false;
    }
    let step =
        ui.input(|i| i.key_pressed(Key::ArrowDown) as isize - i.key_pressed(Key::ArrowUp) as isize);
    if step != 0 {
        let next = match selected.and_then(|id| shown.iter().position(|e| e.id == id)) {
            Some(at) => at.saturating_add_signed(step).min(shown.len() - 1),
            None => 0,
        };
        *selected = Some(shown[next].id);
    }
    step != 0
}

#[allow(clippy::too_many_arguments)]
pub(super) fn table(
    ui: &mut Ui,
    rect: Rect,
    shown: &[Arc<HttpEntry>],
    marks: &mut Marks,
    selected: &mut Option<u32>,
    moved: bool,
    filter: &mut FilterState,
    action: &mut TrafficAction,
) {
    let p = pal();
    let (head, body) = rect.split_top_bottom_at_y(rect.top() + 27.0);
    let table = Table::resizable(ui, "history", head, &COLUMNS);
    let titles = [
        ("#", Some(SortColumn::Id)),
        ("Method", Some(SortColumn::Method)),
        ("Host", Some(SortColumn::Host)),
        ("Path", Some(SortColumn::Path)),
        ("Status", Some(SortColumn::Status)),
        ("Type", Some(SortColumn::Type)),
        (">Size", Some(SortColumn::Size)),
        (">Time", Some(SortColumn::Time)),
        ("", None),
        ("Captured", Some(SortColumn::Id)),
    ];
    for (i, (label, column)) in titles.into_iter().enumerate() {
        let place = table.cell(head, i);
        let sorted = column == Some(filter.sort) && label != "Captured";
        let direction = sorted.then_some(filter.sort_ascending);
        if let (true, Some(column)) = (sort_title(ui, ("sort", i), place, label, direction), column)
        {
            filter.sort_ascending = !direction.unwrap_or(false);
            filter.sort = column;
        }
    }
    if shown.is_empty() {
        let hint = "Remove a filter or change the search text.";
        return empty(
            ui,
            body,
            icon::FUNNEL,
            "No request matches the filters",
            hint,
        );
    }

    // The bars share one scale, which depends on the rows in view.
    let id = ui.id().with("in_view");
    let in_view: (usize, usize) = ui.data(|d| d.get_temp(id)).unwrap_or((0, 20));
    let flow = Flow::new(&shown[in_view.0.min(shown.len())..in_view.1.min(shown.len())]);
    let bars = table.cell(head, 8);
    for (i, at) in flow.ticks().enumerate() {
        let text = match (i, flow.step) {
            (0, _) => "Sent".to_string(),
            (_, step) if step < 500 => format!("{at} ms"),
            _ if at < 60_000 => format!("{} s", at as f64 / 1000.0),
            _ => format!("{} min", (at as f64 / 6000.0).round() / 10.0),
        };
        let x = flow.x(bars.x_range(), at);
        if x < bars.right() - 24.0 {
            ui.painter().text(
                pos2(x, head.center().y + 1.0),
                Align2::LEFT_CENTER,
                text,
                font(W::Medium, 11.5),
                p.t2,
            );
        }
    }

    let mut seen = (usize::MAX, 0);
    let current = selected.and_then(|id| shown.iter().position(|e| e.id == id));
    let show = moved.then_some(current).flatten();
    rows_to(
        ui,
        "history_rows",
        body,
        ROW,
        shown.len(),
        show,
        |ui, i, at| {
            seen = (seen.0.min(i), seen.1.max(i + 1));
            let entry = &shown[i];
            let is_on = *selected == Some(entry.id);
            let response = row(ui, ("row", entry.id), at, is_on);
            let mark = marks.get(entry.id).cloned().unwrap_or_default();
            if let Some(color) = mark.color {
                let stripe = Rect::from_min_size(at.min + vec2(5.0, 6.0), vec2(5.0, ROW - 12.0));
                ui.painter()
                    .rect_filled(stripe, Rounding::same(1.5), mark_color(color));
            }
            let weak = if is_on { p.t0 } else { p.t2 };
            let text = if is_on { p.t0 } else { p.t1 };
            let small = font(W::Regular, 12.5);
            let mono = font(W::Mono, 12.5);
            cell(
                ui,
                table.cell(at, 0),
                Align::Min,
                &entry.id.to_string(),
                mono.clone(),
                weak,
            );
            method(ui, table.cell(at, 1), &entry.method);
            cell(
                ui,
                table.cell(at, 2),
                Align::Min,
                &entry.host,
                font(W::Regular, 13.0),
                p.t0,
            );
            let mut place = table.cell(at, 3);
            if !mark.note.is_empty() {
                let room = place.width() * 0.6;
                let note = layout_cut(ui, &mark.note, small.clone(), p.t0, room);
                let x = place.right() - note.size().x;
                let y = place.center().y;
                glyph(ui, pos2(x - 11.0, y), icon::PENCIL_SIMPLE, 12.0, weak);
                let top = y - note.size().y / 2.0;
                ui.painter().galley(pos2(x, top), note, p.t0);
                place.max.x = x - 26.0;
            }
            if entry.is_crawled() {
                let at = pos2(place.left() + 6.0, place.center().y);
                glyph(ui, at, icon::TREE_STRUCTURE, 13.0, weak);
                place.min.x += 20.0;
            }
            path_cell(ui, place, entry, text);
            status(ui, table.cell(at, 4), entry.status_code);
            cell(
                ui,
                table.cell(at, 5),
                Align::Min,
                &kind_of(entry),
                small.clone(),
                weak,
            );
            cell(
                ui,
                table.cell(at, 6),
                Align::Max,
                &short_size(entry.length),
                small.clone(),
                weak,
            );
            cell(
                ui,
                table.cell(at, 7),
                Align::Max,
                &short_duration(entry.duration_ms),
                small.clone(),
                weak,
            );
            cell(
                ui,
                table.cell(at, 9),
                Align::Min,
                short_time(&entry.timestamp),
                small,
                weak,
            );
            flow.draw(ui, table.cell(at, 8), entry, is_on);

            if response.clicked() || response.secondary_clicked() {
                *selected = Some(entry.id);
            }
            let response = match entry.error.as_str() {
                "" if !mark.note.is_empty() => response.on_hover_text(&mark.note),
                "" if entry.is_crawled() => response.on_hover_text("Sent by the crawler"),
                "" => response,
                error => response.on_hover_text(error),
            };
            response.context_menu(|ui| {
                row_menu(ui, entry, action);
                mark_menu(ui, entry, mark, marks);
            });
        },
    );
    if seen != in_view && seen.1 > 0 {
        ui.data_mut(|d| d.insert_temp(id, seen));
        ui.ctx().request_repaint();
    }
}

/// When the requests in view were running, from the first to the last.
struct Flow {
    start: i64,
    step: i64,
    span: i64,
}

impl Flow {
    pub(super) fn new(entries: &[Arc<HttpEntry>]) -> Self {
        let times = || {
            entries.iter().filter_map(|e| {
                let start = millis(&e.timestamp)?;
                Some((start, start + e.duration_ms as i64))
            })
        };
        let start = times().map(|t| t.0).min().unwrap_or(0);
        let length = times().map(|t| t.1).max().unwrap_or(0) - start;
        const STEPS: [i64; 18] = [
            10, 20, 50, 100, 200, 500, 1000, 2000, 5000, 10_000, 20_000, 60_000, 120_000, 300_000,
            600_000, 1_800_000, 3_600_000, 14_400_000,
        ];
        let step = STEPS
            .into_iter()
            .find(|step| length <= step * 3)
            .unwrap_or(length / 3 + 1);
        let span = ((length + step - 1) / step).max(1) * step;
        Self { start, step, span }
    }

    fn ticks(&self) -> impl Iterator<Item = i64> + '_ {
        (0..=self.span / self.step).map(|i| i * self.step)
    }

    pub(super) fn x(&self, space: Rangef, at: i64) -> f32 {
        space.min + at as f32 / self.span as f32 * (space.span() - 1.0)
    }

    fn draw(&self, ui: &Ui, rect: Rect, entry: &HttpEntry, is_on: bool) {
        let p = pal();
        let pixel = 1.0 / ui.ctx().pixels_per_point();
        // The last one is the edge of the column.
        for at in self.ticks().take_while(|at| *at < self.span) {
            let x = self.x(rect.x_range(), at);
            let line = Rect::from_x_y_ranges(x..=x + pixel.max(1.0), rect.y_range());
            block(ui, line, p.line);
        }
        let Some(start) = millis(&entry.timestamp) else {
            return;
        };
        let x = self.x(rect.x_range(), start - self.start);
        if x < rect.left() - 1.0 || x > rect.right() + 1.0 {
            return;
        }
        let width = entry.duration_ms as f32 / self.span as f32 * (rect.width() - 1.0);
        let bar = Rect::from_min_size(pos2(x, rect.top() + 9.0), vec2(width.max(3.0), 9.0));
        let color = match (status_class(entry.status_code), is_on) {
            (class @ 2..=4, _) => p.chart[class],
            (_, true) => p.t0,
            _ => p.chart[0],
        };
        ui.painter().rect_filled(bar, Rounding::same(1.5), color);
    }
}

fn row_menu(ui: &mut Ui, entry: &HttpEntry, action: &mut TrafficAction) {
    ui.spacing_mut().item_spacing.y = 2.0;
    if item_icon(ui, icon::REPEAT, "Send to Repeater", "Ctrl+R") {
        action.send_to = Some((entry.id, Tool::Repeater));
    }
    if item_icon(ui, icon::CROSSHAIR, "Send to Intruder", "Ctrl+I") {
        action.send_to = Some((entry.id, Tool::Intruder));
    }
    if item_icon(ui, icon::KEY, "Use to log in", "") {
        action.send_to = Some((entry.id, Tool::Session));
    }
    if item_icon(ui, icon::USERS, "Test who can see it", "") {
        action.send_to = Some((entry.id, Tool::Access));
    }
    if item_icon(ui, icon::SCAN, "Scan this request", "") {
        action.send_to = Some((entry.id, Tool::Scanner));
    }
    if item_icon(ui, icon::GIT_DIFF, "Compare the response", "") {
        action.compare = Some(entry.id);
    }
    if crate::openapi::is_in(entry)
        && item_icon(ui, icon::BRACKETS_CURLY, "Open as API description", "")
    {
        action.open_api = Some(entry.id);
    }
    type Text = fn(&HttpEntry) -> String;
    let items: [(&str, Text); 3] = [
        ("Copy URL", |entry| entry.url.clone()),
        ("Copy request", HttpEntry::raw_request),
        ("Copy response", HttpEntry::raw_response),
    ];
    for (label, text) in items {
        if item_icon(ui, icon::COPY, label, "") {
            copy(ui, text(entry), label.trim_start_matches("Copy "));
        }
    }
}

/// Colors to choose from, and a field for the note.
fn mark_menu(ui: &mut Ui, entry: &HttpEntry, mut mark: Mark, marks: &mut Marks) {
    let before = mark.clone();
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(6.0);
        ui.spacing_mut().item_spacing.x = 4.0;
        for (color, name) in MarkColor::ALL {
            let is_on = mark.color == Some(color);
            if swatch(ui, mark_color(color), is_on)
                .on_hover_text(name)
                .clicked()
            {
                mark.color = (!is_on).then_some(color);
            }
        }
    });
    ui.add_space(2.0);
    let note = field(200.0).icon(icon::PENCIL_SIMPLE).hint("Note");
    let response = note.show(ui, &mut mark.note);
    let is_done = ui.input(|i| i.key_pressed(Key::Enter) || i.key_pressed(Key::Escape));
    if response.lost_focus() && is_done {
        ui.close_menu();
    }
    if mark != before {
        marks.set(entry, mark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(time: &str, duration_ms: u64) -> Arc<HttpEntry> {
        Arc::new(HttpEntry {
            timestamp: format!("2026-12-27 {time}"),
            duration_ms,
            status_code: 200,
            ..Default::default()
        })
    }

    #[test]
    fn running_times_fit_into_the_scale() {
        let flow = Flow::new(&[at("10:00:00.000", 126), at("10:00:00.490", 918)]);
        assert_eq!((flow.step, flow.span), (500, 1500));
        let space = Rangef::new(0.0, 151.0);
        assert_eq!(flow.x(space, 1500), 150.0);
        assert_eq!(Flow::new(&[]).span, 10);
    }
}
