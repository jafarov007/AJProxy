pub mod export;

use std::sync::Arc;

use egui::{
    pos2, vec2, Align, Align2, CursorIcon, Key, Modifiers, Rangef, Rect, Rounding, Sense, Ui,
};

use super::dashboard::kind_of;
use super::kit::*;
use super::syntax::Language;
use crate::capture::contains;
use crate::codec::json;
use crate::models::*;
use crate::net::message::split_text;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DetailView {
    Request,
    Response,
    #[default]
    Both,
}

const METHODS: [&str; 8] = [
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "CONNECT",
];
const ROW: f32 = 27.0;
/// Space of the bars that show when each request was running.
const FLOW: f32 = 236.0;
const COLUMNS: [f32; 10] = [64.0, 74.0, 142.0, 0.0, 62.0, 86.0, 74.0, 78.0, FLOW, 84.0];

pub struct View<'a> {
    pub entries: &'a [Arc<HttpEntry>],
    pub version: u64,
    pub hidden_as_noise: usize,
    pub older_removed: usize,
}

pub fn render(
    ui: &mut Ui,
    rect: Rect,
    data: &View,
    selected: &mut Option<u32>,
    filter: &mut FilterState,
    view: &mut DetailView,
) -> TrafficAction {
    let mut action = TrafficAction::default();
    let shown = filter.update_shown(data.entries, data.version);
    let moved = keyboard(ui, &shown, selected, &mut action);
    let current = selected.and_then(|id| data.entries.iter().find(|e| e.id == id));
    let (list, detail) = match current {
        Some(_) => {
            let [list, detail] = draggable(ui, "history", rect, true, 456.0, 180.0);
            (list, Some(detail))
        }
        None => (rect, None),
    };
    pane(ui, list, "history", |ui| {
        let mut top = list.top();
        let bar = Rect::from_min_size(list.min, vec2(list.width(), 46.0));
        toolbar(ui, bar, data, filter, &mut action);
        top += 46.0;
        if filter.active_count() > 0 {
            let bar = Rect::from_min_size(pos2(list.left(), top), vec2(list.width(), 32.0));
            active_filters(ui, bar, filter);
            top += 34.0;
        }
        if data.entries.is_empty() {
            let rest = Rect::from_min_max(pos2(list.left(), top), list.max);
            let hint = if data.hidden_as_noise > 0 {
                "Everything captured so far is hidden by the noise filters in Settings."
            } else {
                "Open the browser or point a client at the proxy to start capturing."
            };
            return empty(ui, rest, icon::LIST_BULLETS, "Nothing captured yet", hint);
        }
        let strip = Rect::from_min_size(pos2(list.left(), top), vec2(list.width(), 54.0));
        time_strip(ui, strip, data, filter);
        top += 54.0;
        let rest = Rect::from_min_max(pos2(list.left(), top), list.max);
        table(ui, rest, &shown, selected, moved, filter, &mut action);
    });
    if let (Some(entry), Some(rect)) = (current, detail) {
        details(ui, rect, entry, selected, view, &mut action);
    }
    action
}

fn toolbar(
    ui: &mut Ui,
    rect: Rect,
    data: &View,
    filter: &mut FilterState,
    action: &mut TrafficAction,
) {
    let mut right = rect.right();
    let has_entries = !data.entries.is_empty();
    let place = Rect::from_min_max(rect.min, pos2(rect.right() - 10.0, rect.bottom()));
    flow_right(ui, place, 7.0, |ui| {
        let clear = btn("Clear").icon(icon::TRASH).ghost().enabled(has_entries);
        menu(ui, "clear", clear, |ui| {
            muted(ui, "This removes all captured requests.");
            ui.add_space(4.0);
            if ui.add(btn("Clear history").danger()).clicked() {
                action.clear_history = true;
                close_popup(ui);
            }
        });
        let export = btn("Export").icon(icon::EXPORT).enabled(has_entries);
        menu(ui, "export", export, |ui| export::menu(ui, data.entries));
        ui.add_space(6.0);
        if data.hidden_as_noise > 0 {
            let text = format!("{} hidden as noise", thousands(data.hidden_as_noise));
            let hint = "The noise filters are in Settings";
            if text_link(ui, &text).on_hover_text(hint).clicked() {
                action.open_settings = true;
            }
        }
        if data.older_removed > 0 {
            muted(
                ui,
                format!("{} older removed", thousands(data.older_removed)),
            )
            .on_hover_text("The oldest requests are removed to limit the memory use.");
        }
        right = ui.min_rect().left();
    });

    let place = Rect::from_min_max(
        pos2(rect.left() + 18.0, rect.top()),
        pos2(right - 8.0, rect.bottom()),
    );
    flow(ui, place, 7.0, |ui| {
        let width = (place.width() - 500.0).clamp(140.0, 270.0);
        let search = field(width)
            .search()
            .hint("Search URL, headers and bodies")
            .show(ui, &mut filter.search_query);
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            search.request_focus();
        }
        menu(
            ui,
            "method",
            title("Method", filter.method_filters.len()),
            |ui| {
                for method in METHODS {
                    let mut on = filter.method_filters.iter().any(|m| m == method);
                    if check(ui, &mut on, method).changed() {
                        switch(&mut filter.method_filters, method.to_string());
                    }
                }
                let input = &mut filter.new_method_filter_input;
                add_filter(ui, input, &mut filter.method_filters, "Other method", |v| {
                    v.to_uppercase()
                });
            },
        );
        menu(
            ui,
            "status",
            title("Status", filter.status_classes.len()),
            |ui| {
                for (class, label) in [
                    (2, "2xx success"),
                    (3, "3xx redirect"),
                    (4, "4xx client error"),
                    (5, "5xx server error"),
                    (0, "No response"),
                ] {
                    let mut on = filter.status_classes.contains(&class);
                    if check(ui, &mut on, label).changed() {
                        switch(&mut filter.status_classes, class);
                    }
                }
            },
        );
        menu(ui, "host", title("Host", filter.host_filters.len()), |ui| {
            muted(ui, "Show hosts that contain:");
            let input = &mut filter.new_host_filter_input;
            add_filter(
                ui,
                input,
                &mut filter.host_filters,
                "api.example.com",
                str::to_string,
            );
            ui.add_space(6.0);
            check(ui, &mut filter.only_in_scope, "Only hosts in scope")
                .on_hover_text("The scope is set in Target map");
        });
        menu(ui, "path", title("Path", filter.path_filters.len()), |ui| {
            muted(ui, "Show paths that contain:");
            let input = &mut filter.new_path_filter_input;
            add_filter(ui, input, &mut filter.path_filters, "/api/", str::to_string);
        });
        ui.add_space(6.0);
        check(ui, &mut filter.hide_zero_size, "Hide empty responses");
    });
}

fn title(label: &str, active: usize) -> Btn {
    let text = match active {
        0 => label.to_string(),
        n => format!("{label} ({n})"),
    };
    btn(text).caret()
}

fn switch<T: PartialEq>(list: &mut Vec<T>, value: T) {
    match list.iter().position(|v| *v == value) {
        Some(i) => {
            list.remove(i);
        }
        None => list.push(value),
    }
}

fn add_filter(
    ui: &mut Ui,
    input: &mut String,
    list: &mut Vec<String>,
    hint: &str,
    normalize: impl Fn(&str) -> String,
) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let response = field(170.0).hint(hint).show(ui, input);
        let entered = response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if ui.add(btn("Add")).clicked() || entered {
            let value = normalize(input.trim());
            if !value.is_empty() && !list.contains(&value) {
                list.push(value);
            }
            input.clear();
        }
    });
}

fn active_filters(ui: &mut Ui, rect: Rect, filter: &mut FilterState) {
    let place = Rect::from_min_max(pos2(rect.left() + 18.0, rect.top()), rect.max);
    flow(ui, place, 7.0, |ui| {
        filter.method_filters.retain(|m| !filter_chip(ui, m));
        filter
            .status_classes
            .retain(|c| !filter_chip(ui, &class_label(*c)));
        filter
            .host_filters
            .retain(|h| !filter_chip(ui, &format!("Host: {h}")));
        filter
            .path_filters
            .retain(|p| !filter_chip(ui, &format!("Path: {p}")));
        if let Some((name, _)) = &filter.only {
            if filter_chip(ui, name) {
                filter.only = None;
            }
        }
        if filter.only_in_scope && filter_chip(ui, "In scope") {
            filter.only_in_scope = false;
        }
        if ui.add(btn("Clear filters").small().ghost()).clicked() {
            filter.only_in_scope = false;
            filter.method_filters.clear();
            filter.status_classes.clear();
            filter.host_filters.clear();
            filter.path_filters.clear();
            filter.only = None;
        }
    });
}

fn class_label(class: u16) -> String {
    match class {
        0 => "No response".into(),
        class => format!("{class}xx"),
    }
}

/// Requests over time. Dragging over it limits the list to that time.
fn time_strip(ui: &mut Ui, rect: Rect, data: &View, filter: &mut FilterState) {
    let p = pal();
    let id = ui.id().with("time_strip");
    let chart = Rect::from_min_max(
        pos2(rect.left() + 18.0, rect.top()),
        pos2(rect.right() - 10.0, rect.top() + 36.0),
    );
    let count = (chart.width() / 8.0) as usize;
    let key = (data.version, count);
    let cached: Option<Arc<Strip>> = ui.data(|d| d.get_temp(id));
    let strip = match cached.filter(|strip| strip.key == key) {
        Some(strip) => strip,
        None => {
            let strip = Arc::new(Strip::new(data.entries, key));
            ui.data_mut(|d| d.insert_temp(id, strip.clone()));
            strip
        }
    };
    let most = strip.bins.iter().map(|b| b.iter().sum::<u32>()).max();
    let most = most.unwrap_or(0).max(4) as f32;
    let opacity = if p.is_light { 0.6 } else { 0.62 };
    stacked(ui, chart, &strip.bins, most, 1.5, opacity);

    let span = (strip.end - strip.start) as f32;
    let to_x = |at: i64| chart.left() + (at - strip.start) as f32 / span * chart.width();
    let to_time = |x: f32| strip.start + ((x - chart.left()) / chart.width() * span) as i64;
    let response = ui
        .interact(chart.expand2(vec2(0.0, 2.0)), id, Sense::click_and_drag())
        .on_hover_cursor(CursorIcon::Text);
    let from = ui.data(|d| d.get_temp::<i64>(id.with("from")));
    if response.drag_started() {
        let at = ui
            .input(|i| i.pointer.press_origin())
            .map_or(0.0, |at| at.x);
        ui.data_mut(|d| d.insert_temp(id.with("from"), to_time(at)));
    } else if let (true, Some(from), Some(at)) =
        (response.dragged(), from, response.interact_pointer_pos())
    {
        let to = to_time(at.x).clamp(strip.start, strip.end);
        // At least one second, so that a click by hand still selects something.
        filter.time = Some((from.min(to), from.max(to).max(from.min(to) + 1000)));
    } else if response.clicked() {
        filter.time = None;
    }

    let label = font(W::Medium, 11.5);
    let y = chart.top() + 45.5;
    let mut right = (clock(strip.end, false), W::Medium, p.t2);
    if let Some((from, to)) = filter.time {
        let (a, b) = (
            to_x(from).clamp(chart.left(), chart.right()),
            to_x(to).clamp(chart.left(), chart.right()),
        );
        let frame =
            Rect::from_x_y_ranges(a..=b.max(a + 2.0), chart.top() - 1.0..=chart.bottom() + 1.0);
        ui.painter()
            .rect_filled(frame, Rounding::ZERO, p.t0.gamma_multiply(0.16));
        for x in [frame.left(), frame.right() - 2.0] {
            block(
                ui,
                Rect::from_min_size(pos2(x, frame.top()), vec2(2.0, frame.height())),
                p.t0,
            );
        }
        right = (
            format!("{} to {}", clock(from, true), clock(to, true)),
            W::Semi,
            p.t0,
        );
    }
    let painter = ui.painter();
    painter.text(
        pos2(chart.left(), y),
        Align2::LEFT_CENTER,
        clock(strip.start, false),
        label.clone(),
        p.t2,
    );
    let hint = match filter.time {
        Some(_) => "Click to show all times again",
        None => "Drag to show only a part of the time",
    };
    painter.text(
        pos2(chart.left() + 332.0, y),
        Align2::CENTER_CENTER,
        hint,
        label,
        p.t2,
    );
    painter.text(
        pos2(chart.right(), y),
        Align2::RIGHT_CENTER,
        right.0,
        font(right.1, 11.5),
        right.2,
    );
}

#[derive(Default)]
struct Strip {
    key: (u64, usize),
    start: i64,
    end: i64,
    bins: Vec<Counts>,
}

impl Strip {
    /// Shows the time since the last long pause, as traffic of other days
    /// would leave no room for that of today.
    fn new(entries: &[Arc<HttpEntry>], key: (u64, usize)) -> Self {
        const PAUSE: i64 = 30 * 60 * 1000;
        const LEAST: i64 = 5 * 60 * 1000;

        let mut times: Vec<_> = entries
            .iter()
            .filter_map(|e| Some((millis(&e.timestamp)?, status_class(e.status_code))))
            .collect();
        times.sort_unstable();
        let end = times.last().map_or(0, |last| last.0) + 1000;
        let first = (1..times.len())
            .rev()
            .find(|i| times[*i].0 - times[i - 1].0 > PAUSE)
            .unwrap_or(0);
        let start = times
            .get(first)
            .map_or(end, |first| first.0)
            .min(end - LEAST);
        let mut bins = vec![[0; 5]; key.1.max(1)];
        let count = bins.len();
        for (at, class) in &times[first..] {
            let bin = (at - start) * count as i64 / (end - start);
            bins[(bin as usize).min(count - 1)][*class] += 1;
        }
        Self {
            key,
            start,
            end,
            bins,
        }
    }
}

/// Arrow keys move the selection, Ctrl+R and Ctrl+I hand it to a tool.
/// Returns whether the selection moved.
fn keyboard(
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

fn table(
    ui: &mut Ui,
    rect: Rect,
    shown: &[Arc<HttpEntry>],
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
            cell(ui, table.cell(at, 3), Align::Min, &entry.path, mono, text);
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
                "" => response,
                error => response.on_hover_text(error),
            };
            response.context_menu(|ui| row_menu(ui, entry, action));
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
    fn new(entries: &[Arc<HttpEntry>]) -> Self {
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

    fn x(&self, space: Rangef, at: i64) -> f32 {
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
    if item_icon(ui, icon::GIT_DIFF, "Compare the response", "") {
        action.compare = Some(entry.id);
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

fn details(
    ui: &mut Ui,
    rect: Rect,
    entry: &HttpEntry,
    selected: &mut Option<u32>,
    view: &mut DetailView,
    action: &mut TrafficAction,
) {
    let (left, right) = match view {
        DetailView::Request => (Some(rect), None),
        DetailView::Response => (None, Some(rect)),
        DetailView::Both => {
            let [left, right] = draggable(ui, "history_detail", rect, false, 0.5, 340.0);
            (Some(left), Some(right))
        }
    };
    let has_both = *view == DetailView::Both;
    if let Some(rect) = left {
        pane(ui, rect, "request", |ui| {
            let raw = entry.raw_request();
            let rest = header(ui, rect, "Request", Tone::Request, |ui| {
                if !has_both {
                    close_button(ui, selected);
                }
                resize_button(ui, view, DetailView::Request);
                copy_menu(ui, entry, &raw, "Request");
                if ui
                    .add(btn("Intruder").icon(icon::CROSSHAIR).small())
                    .on_hover_text("Send to Intruder (Ctrl+I)")
                    .clicked()
                {
                    action.send_to = Some((entry.id, Tool::Intruder));
                }
                if ui
                    .add(btn("Repeater").icon(icon::REPEAT).small())
                    .on_hover_text("Send to Repeater (Ctrl+R)")
                    .clicked()
                {
                    action.send_to = Some((entry.id, Tool::Repeater));
                }
            });
            message(ui, rest, "history_request", &raw);
        });
    }
    if let Some(rect) = right {
        pane(ui, rect, "response", |ui| {
            let raw = entry.raw_response();
            let rest = header(ui, rect, "Response", Tone::Response, |ui| {
                close_button(ui, selected);
                resize_button(ui, view, DetailView::Response);
                if ui
                    .add(icon_btn(icon::COPY).small().ghost())
                    .on_hover_text("Copy response")
                    .clicked()
                {
                    copy(ui, raw.clone(), "Response");
                }
                if ui
                    .add(btn("Compare").icon(icon::GIT_DIFF).small())
                    .on_hover_text("Compare this response with another one")
                    .clicked()
                {
                    action.compare = Some(entry.id);
                }
                muted(ui, short_duration(entry.duration_ms));
                muted(ui, format_size(entry.length));
                status_in_row(ui, entry.status_code);
            });
            let mut rest = rest;
            if !entry.error.is_empty() {
                let at = rest.min + vec2(12.0, 10.0);
                let height = notice(
                    ui,
                    at,
                    rest.width() - 24.0,
                    icon::WARNING,
                    &entry.error,
                    pal().chart[3],
                );
                rest.min.y += height + 10.0;
            }
            if entry.status_code != 0 {
                message(ui, rest, "history_response", &raw);
            }
        });
    }
}

fn close_button(ui: &mut Ui, selected: &mut Option<u32>) {
    let close = ui.add(icon_btn(icon::X).small().ghost());
    if close.on_hover_text("Close").clicked() {
        *selected = None;
    }
}

fn resize_button(ui: &mut Ui, view: &mut DetailView, own: DetailView) {
    let (glyph, hint, next) = match view {
        DetailView::Both => (icon::ARROWS_OUT_SIMPLE, "Show only this", own),
        _ => (
            icon::ARROWS_IN_SIMPLE,
            "Show request and response",
            DetailView::Both,
        ),
    };
    let button = ui.add(icon_btn(glyph).small().ghost());
    if button.on_hover_text(hint).clicked() {
        *view = next;
    }
}

fn copy_menu(ui: &mut Ui, entry: &HttpEntry, raw: &str, what: &str) {
    menu(ui, "copy", icon_btn(icon::COPY).small().ghost(), |ui| {
        if item(ui, &format!("Copy {}", what.to_lowercase()), false) {
            copy(ui, raw.to_string(), what);
        }
        if item(ui, "Copy URL", false) {
            copy(ui, entry.url.clone(), "URL");
        }
    })
    .on_hover_text("Copy");
}

/// A captured message. JSON on a single line is shown indented, with a
/// button to see it as it was sent.
pub fn message(ui: &mut Ui, rect: Rect, id: &str, raw: &str) {
    let key = ui.id().with((id, "indented"));
    let (head, body) = split_text(raw);
    let body = Some(body).filter(|body| !body.is_empty());
    let is_compact =
        body.is_some_and(|b| b.len() > 40 && b.len() < 512 * 1024 && !b.trim().contains('\n'));
    let indented = is_compact
        .then(|| cached_indent(ui, key, body.unwrap_or("")))
        .flatten();
    let is_plain = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let notes = Notes::default();
    match indented {
        Some(body) if !is_plain => {
            code_view(
                ui,
                rect,
                id,
                &format!("{head}\r\n\r\n{body}"),
                Language::Http,
                &notes,
            );
        }
        _ => {
            code_view(ui, rect, id, raw, Language::Http, &notes);
        }
    }
    if is_compact && cached_indent(ui, key, body.unwrap_or("")).is_some() {
        let place = Rect::from_min_size(
            pos2(rect.left(), rect.top() + 6.0),
            vec2(rect.width() - 10.0, 25.0),
        );
        flow_right(ui, place, 0.0, |ui| {
            let button = ui.add(icon_btn(icon::BRACKETS_CURLY).small().on(!is_plain));
            if button
                .on_hover_text("Indent JSON. Copies always contain the original.")
                .clicked()
            {
                ui.data_mut(|d| d.insert_temp(key, !is_plain));
            }
        });
    }
}

fn cached_indent(ui: &Ui, key: egui::Id, body: &str) -> Option<Arc<str>> {
    type Cached = (u64, Option<Arc<str>>);
    let hash = egui::util::hash(body);
    let cached: Option<Cached> = ui.data(|d| d.get_temp(key.with("text")));
    if let Some((_, text)) = cached.filter(|cached| cached.0 == hash) {
        return text;
    }
    let text = json::indent(body).map(Arc::from);
    ui.data_mut(|d| d.insert_temp::<Cached>(key.with("text"), (hash, text.clone())));
    text
}

impl FilterCriteria {
    pub fn matches(&self, e: &HttpEntry) -> bool {
        let any = |list: &[String], text: &str| {
            list.is_empty() || list.iter().any(|needle| contains(text.as_bytes(), needle))
        };

        !(self.hide_zero_size && e.length == 0)
            && (self.out_of_scope.is_empty() || {
                let origin = Target::from_url(&e.url).map(|target| target.url());
                !origin.is_some_and(|origin| self.out_of_scope.contains(&origin))
            })
            && self
                .only
                .as_ref()
                .is_none_or(|(_, ids)| ids.contains(&e.id))
            && self.time.is_none_or(|(from, to)| {
                millis(&e.timestamp).is_some_and(|at| (from..to).contains(&at))
            })
            && any(&self.host_filters, &e.host)
            && any(&self.path_filters, &e.path)
            && (self.method_filters.is_empty()
                || self
                    .method_filters
                    .iter()
                    .any(|m| m.eq_ignore_ascii_case(&e.method)))
            && (self.status_classes.is_empty()
                || self.status_classes.contains(&(e.status_code / 100))
                // A connection that changed to another protocol went well.
                || (e.status_code / 100 == 1 && self.status_classes.contains(&2)))
            && [
                e.url.as_bytes(),
                e.method.as_bytes(),
                e.request_headers.as_bytes(),
            ]
            .into_iter()
            .chain([
                e.response_headers.as_bytes(),
                &e.request_body,
                &e.response_body,
            ])
            .any(|part| contains(part, &self.search_query))
    }
}

impl FilterState {
    fn active_count(&self) -> usize {
        self.method_filters.len()
            + self.status_classes.len()
            + self.host_filters.len()
            + self.path_filters.len()
            + usize::from(self.only.is_some())
            + usize::from(self.only_in_scope)
    }

    fn criteria(&self) -> FilterCriteria {
        FilterCriteria {
            search_query: self.search_query.clone(),
            status_classes: self.status_classes.clone(),
            hide_zero_size: self.hide_zero_size,
            host_filters: self.host_filters.clone(),
            method_filters: self.method_filters.clone(),
            path_filters: self.path_filters.clone(),
            time: self.time,
            out_of_scope: match self.only_in_scope {
                true => self.out_of_scope.clone(),
                false => Default::default(),
            },
            only: self.only.clone(),
        }
    }

    fn update_shown(
        &mut self,
        entries: &[Arc<HttpEntry>],
        version: u64,
    ) -> Arc<Vec<Arc<HttpEntry>>> {
        let criteria = self.criteria();
        let mut cache = std::mem::take(&mut self.shown);
        let shown = cache.get(
            entries,
            version,
            criteria.clone(),
            (self.sort, self.sort_ascending),
            |entry| entry.id.into(),
            |entry| criteria.matches(entry),
            |shown| self.sort_entries(shown),
        );
        self.shown = cache;
        shown
    }

    /// Newest first unless a column header was clicked.
    pub fn sort_entries(&self, entries: &mut [Arc<HttpEntry>]) {
        entries.sort_by(|a, b| {
            let order = match self.sort {
                SortColumn::Id | SortColumn::Rarity => a.id.cmp(&b.id),
                SortColumn::Method => a.method.cmp(&b.method),
                SortColumn::Host => a.host.cmp(&b.host),
                SortColumn::Path => a.path.cmp(&b.path),
                SortColumn::Status => a.status_code.cmp(&b.status_code),
                SortColumn::Type => a.content_type.cmp(&b.content_type),
                SortColumn::Size => a.length.cmp(&b.length),
                SortColumn::Time => a.duration_ms.cmp(&b.duration_ms),
            };
            let order = if self.sort_ascending {
                order
            } else {
                order.reverse()
            };
            order.then(b.id.cmp(&a.id))
        });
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
    fn the_strip_starts_after_the_last_long_pause() {
        let entries = [
            at("08:00:00.000", 1),
            at("10:00:00.000", 1),
            at("10:20:00.000", 1),
        ];
        let strip = Strip::new(&entries, (1, 100));
        assert_eq!(clock(strip.start, true), "10:00:00");
        assert_eq!(strip.bins.iter().map(|b| b[0]).sum::<u32>(), 2);
        assert_eq!(strip.bins[0][0], 1);
        // Little traffic is not stretched over the whole width.
        let strip = Strip::new(&entries[2..], (1, 100));
        assert_eq!(strip.end - strip.start, 5 * 60 * 1000);
    }

    #[test]
    fn running_times_fit_into_the_scale() {
        let flow = Flow::new(&[at("10:00:00.000", 126), at("10:00:00.490", 918)]);
        assert_eq!((flow.step, flow.span), (500, 1500));
        let space = Rangef::new(0.0, 151.0);
        assert_eq!(flow.x(space, 1500), 150.0);
        assert_eq!(Flow::new(&[]).span, 10);
    }

    fn entry(
        id: u32,
        method: &str,
        host: &str,
        path: &str,
        status: u16,
        length: usize,
    ) -> HttpEntry {
        HttpEntry {
            id,
            method: method.into(),
            host: host.into(),
            path: path.into(),
            url: format!("https://{host}{path}"),
            status_code: status,
            length,
            response_body: b"Token=ABC".to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn filters_combine() {
        let e = entry(1, "POST", "api.example.com", "/login", 401, 0);
        let mut f = FilterState::default();
        assert!(f.criteria().matches(&e));
        f.host_filters = vec!["EXAMPLE".into()];
        f.status_classes = vec![4];
        f.method_filters = vec!["post".into()];
        f.search_query = "token=abc".into();
        assert!(f.criteria().matches(&e));
        f.path_filters = vec!["/admin".into()];
        assert!(!f.criteria().matches(&e));
        f.path_filters.clear();
        f.hide_zero_size = true;
        assert!(!f.criteria().matches(&e));
    }

    #[test]
    fn newest_first_by_default_and_ties_stay_stable() {
        let (a, b, c) = (
            entry(1, "GET", "a", "/", 200, 5),
            entry(2, "GET", "a", "/", 500, 5),
            entry(3, "GET", "a", "/", 200, 1),
        );
        let ids = |f: &FilterState| {
            let mut list = [&a, &b, &c].map(|e| Arc::new(e.clone()));
            f.sort_entries(&mut list);
            list.iter().map(|e| e.id).collect::<Vec<_>>()
        };
        let mut f = FilterState::default();
        assert_eq!(ids(&f), [3, 2, 1]);
        f.sort = SortColumn::Size;
        assert_eq!(ids(&f), [2, 1, 3]);
        f.sort_ascending = true;
        assert_eq!(ids(&f), [3, 2, 1]);
    }
}
