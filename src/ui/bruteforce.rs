use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use egui::{pos2, vec2, Align, Align2, CursorIcon, Rect, Rounding, Sense, Stroke, Ui};

use super::kit::*;
use super::syntax::Language;
use crate::intruder::{self, Attack, AttackType, Outcome, Plan};
use crate::models::*;
use crate::net::message::message_text;
use crate::targets;

/// Returns a request that goes to Repeater.
pub fn render(ui: &mut Ui, rect: Rect, state: &mut BruteForceState) -> Option<OutgoingRequest> {
    let positions = intruder::position_names(&state.template.text);
    let sets = state.payload_sets.len().max(1);
    state.position_set_indices.truncate(positions.len());
    while state.position_set_indices.len() < positions.len() {
        state
            .position_set_indices
            .push(state.position_set_indices.len() % sets);
    }
    collect(state);

    let gap = pal().gap;
    let parts = split_y(rect, &[46.0, 0.0], gap);
    pane(ui, parts[0], "attack", |ui| {
        config_bar(ui, parts[0], state, &positions)
    });
    let [left, right] = draggable(ui, "intruder", parts[1], false, 396.0, 330.0);
    let [template, payloads_place] = draggable(ui, "intruder_left", left, true, 352.0, 150.0);
    pane(ui, template, "template", |ui| {
        template_pane(ui, template, state)
    });
    pane(ui, payloads_place, "payloads", |ui| {
        payloads(ui, payloads_place, state, &positions)
    });

    let [top, bottom] = draggable(ui, "intruder_right", right, true, 252.0, 160.0);
    let groups = Groups::new(&state.results);
    let share = if pal().is_light { 0.6374 } else { 0.6265 };
    let columns = split_x(top, &[(top.width() * share).round(), 0.0], gap_x());
    pane(ui, columns[0], "matrix", |ui| {
        matrix(ui, columns[0], state, &groups)
    });
    pane(ui, columns[1], "groups", |ui| {
        groups_pane(ui, columns[1], state, &groups)
    });

    let selected = state
        .selected
        .filter(|_| state.is_open)
        .and_then(|id| state.results.iter().position(|r| r.id == id));
    let Some(selected) = selected else {
        pane(ui, bottom, "results", |ui| {
            results(ui, bottom, state, &groups)
        });
        return None;
    };
    let [left, right] = draggable(ui, "intruder_results", bottom, false, 0.52, 330.0);
    pane(ui, left, "results", |ui| results(ui, left, state, &groups));
    pane(ui, right, "result", |ui| detail(ui, right, state, selected))
}

/// Moves finished requests into the result list.
fn collect(state: &mut BruteForceState) {
    let Some((finished, more)) = state.attack.as_ref().map(Attack::poll) else {
        return;
    };
    for outcome in finished {
        if let Some(plan) = &state.plan {
            let path = outcome.request.text.split(' ').nth(1).unwrap_or("/");
            targets::note_test(&plan.target, path);
        }
        let result = store(outcome, &mut state.stored_bytes);
        state.results.push(result);
    }
    if !more {
        state.attack = None;
        state.took = state.started.map(|started| started.elapsed());
    }
}

fn store(outcome: Outcome, stored_bytes: &mut usize) -> BruteResult {
    /// Responses beyond this total keep their size but not their body.
    const MAX_STORED: usize = 256 * 1024 * 1024;

    let mut response = outcome.result;
    let (mut status_code, mut length) = (0, 0);
    if let Ok(response) = &mut response {
        status_code = response.status();
        length = response.body.len();
        if *stored_bytes + length > MAX_STORED {
            response.body.clear();
        } else {
            *stored_bytes += length;
        }
    }
    BruteResult {
        id: outcome.index + 1,
        payloads: outcome.payloads,
        status_code,
        length,
        duration_ms: outcome.duration.as_millis() as u64,
        request: outcome.request,
        response,
    }
}

fn plan(state: &BruteForceState) -> Result<Plan, &'static str> {
    if state.position_set_indices.is_empty() {
        return Err("Mark at least one position in the request first");
    }
    let target = Target::from_url(state.target_url.trim())
        .ok_or("Enter a target such as https://example.com")?;
    let payloads = state
        .position_set_indices
        .iter()
        .map(|i| {
            state
                .payload_sets
                .get(*i)
                .map_or("", |s| s.payloads_text.as_str())
        })
        .map(Plan::payloads_from_text)
        .collect();
    let plan = Plan {
        kind: state.attack_type,
        target,
        template: state.template.clone(),
        payloads,
        url_encode: state.url_encode,
    };
    if plan.len() == 0 {
        return Err("Add payloads for the marked positions first");
    }
    Ok(plan)
}

fn start(ui: &Ui, state: &mut BruteForceState, positions: &[String]) {
    // Building the plan copies the payloads, so only do it when needed.
    match plan(state) {
        Ok(plan) => {
            let ctx = ui.ctx().clone();
            let delay = Duration::from_secs_f32(state.delay_seconds);
            state.results.clear();
            state.hidden.clear();
            state.stored_bytes = 0;
            state.selected = None;
            state.took = None;
            state.started = Some(std::time::Instant::now());
            state.columns = positions.to_vec();
            let used = state.position_set_indices.iter();
            state.set_names = used
                .map(|i| {
                    state
                        .payload_sets
                        .get(*i)
                        .map_or(String::new(), |s| s.name.clone())
                })
                .collect();
            let plan = Arc::new(plan);
            state.plan = Some(plan.clone());
            let wake = move || ctx.request_repaint_after(Duration::from_millis(30));
            let attack = Attack::start(plan, state.parallel, delay, wake);
            state.total = attack.total;
            state.attack = Some(attack);
        }
        Err(reason) => toast_error(ui.ctx(), reason),
    }
}

fn config_bar(ui: &mut Ui, rect: Rect, state: &mut BruteForceState, positions: &[String]) {
    let p = pal();
    let mut end = rect.right() - 10.0;
    let done = state.results.len();
    let space = Rect::from_min_max(rect.min, pos2(end, rect.bottom()));
    flow_right(ui, space, 7.0, |ui| {
        if state.attack.is_some() {
            if ui.add(btn("Stop").icon(icon::STOP).danger()).clicked() {
                state.attack = None;
                state.took = state.started.map(|started| started.elapsed());
            }
            let elapsed = state.started.map_or(0.0, |s| time_since(s).as_secs_f32());
            if done > 0 {
                let left = elapsed / done as f32 * (state.total - done.min(state.total)) as f32;
                muted(ui, format!("{} left", span(left)));
            }
        } else {
            if ui
                .add(btn("Start attack").icon(icon::PLAY).primary())
                .clicked()
            {
                start(ui, state, positions);
            }
            if let (Some(took), true) = (state.took, state.total > 0) {
                muted(ui, format!("in {}", span(took.as_secs_f32())));
            }
        }
        if state.total > 0 {
            let text = format!("{} of {}", thousands(done), thousands(state.total));
            strong(ui, text);
            let room = (ui.available_width() - 850.0).clamp(0.0, 150.0);
            if room >= 40.0 {
                let (bar, _) = ui.allocate_exact_size(vec2(room, 8.0), Sense::hover());
                let rounding = Rounding::same(2.0);
                ui.painter().rect_filled(bar, rounding, p.raise);
                let mut full = bar;
                full.set_width(bar.width() * done as f32 / state.total as f32);
                ui.painter().rect_filled(full, rounding, p.t0);
            }
        }
        end = ui.min_rect().left();
    });
    let space = Rect::from_min_max(
        pos2(rect.left() + 18.0, rect.top()),
        pos2(end - 8.0, rect.bottom()),
    );
    flow(ui, space, 7.0, |ui| {
        field((space.width() - 560.0).clamp(130.0, 240.0))
            .mono()
            .hint("https://example.com")
            .show(ui, &mut state.target_url);
        let kinds = [
            (AttackType::Sniper, "Sniper"),
            (AttackType::BatteringRam, "Battering ram"),
            (AttackType::Pitchfork, "Pitchfork"),
            (AttackType::ClusterBomb, "Cluster bomb"),
        ];
        seg(ui, &mut state.attack_type, &kinds, false);
        ui.add_space(6.0);
        muted(ui, "Delay");
        let delay = egui::DragValue::new(&mut state.delay_seconds)
            .clamp_range(0.0..=60.0)
            .speed(0.05)
            .max_decimals(2)
            .suffix(" s");
        number(ui, 48.0, delay).on_hover_text("Pause of each worker between two requests");
        muted(ui, "Parallel");
        let parallel = egui::DragValue::new(&mut state.parallel)
            .clamp_range(1..=64)
            .speed(0.1);
        number(ui, 42.0, parallel).on_hover_text("Requests sent at the same time");
    });
}

fn span(seconds: f32) -> String {
    match seconds {
        s if s < 60.0 => format!("{} s", s.ceil()),
        s if s < 3600.0 => format!("{} min", (s / 60.0).round()),
        s => format!("{:.1} h", s / 3600.0),
    }
}

fn template_pane(ui: &mut Ui, rect: Rect, state: &mut BruteForceState) {
    let mut add_marker = false;
    let mut selection = None;
    let mut change: Option<fn(&mut String)> = None;
    let rest = header(ui, rect, "Request template", Tone::Request, |ui| {
        let button = |text: &str| btn(text).small();
        if ui
            .add(button("Clear").ghost())
            .on_hover_text("Remove all markers")
            .clicked()
        {
            change = Some(intruder::clear_markers);
        }
        if ui
            .add(button("Auto §"))
            .on_hover_text("Mark every parameter value")
            .clicked()
        {
            change = Some(intruder::auto_mark);
        }
        add_marker = ui
            .add(button("Add §"))
            .on_hover_text("Mark the selected text")
            .clicked();
    });
    let request = &mut state.template.text;
    let output = code_edit(
        ui,
        rest,
        "intruder_template",
        request,
        Language::Http,
        &Notes::default(),
    );
    if let Some(range) = output.state.cursor.char_range() {
        let [start, end] = range.sorted();
        selection = Some(byte_at(request, start.index)..byte_at(request, end.index));
    }
    if add_marker {
        match selection {
            Some(range) => intruder::add_marker(request, range.start, range.end),
            None => toast(ui.ctx(), "Click into the request or select a value first"),
        }
    }
    if let Some(change) = change {
        change(request);
    }
}

/// The editor counts characters while string slicing needs bytes.
fn byte_at(text: &str, char_index: usize) -> usize {
    text.char_indices()
        .nth(char_index)
        .map_or(text.len(), |(at, _)| at)
}

fn count_payloads(set: &PayloadSet) -> usize {
    set.payloads_text.lines().filter(|l| !l.is_empty()).count()
}

fn payloads(ui: &mut Ui, rect: Rect, state: &mut BruteForceState, positions: &[String]) {
    let p = pal();
    let BruteForceState {
        payload_sets: sets,
        active_set_index: active,
        position_set_indices: assigned,
        url_encode,
        ..
    } = state;
    *active = (*active).min(sets.len().saturating_sub(1));
    let rest = header(ui, rect, "Payloads", Tone::Plain, |ui| {
        if ui.add(btn("New set").icon(icon::PLUS).small()).clicked() {
            let is_free =
                |number: &usize| sets.iter().all(|set| set.name != format!("Set {number}"));
            let number = (sets.len() + 1..).find(is_free).unwrap_or(1);
            sets.push(PayloadSet {
                name: format!("Set {number}"),
                payloads_text: String::new(),
            });
            *active = sets.len() - 1;
        }
        let trash = icon_btn(icon::TRASH).small().ghost();
        if !sets.is_empty() && ui.add(trash).on_hover_text("Delete this set").clicked() {
            sets.remove(*active);
            *active = (*active).min(sets.len().saturating_sub(1));
            let last = sets.len().saturating_sub(1);
            assigned.iter_mut().for_each(|i| *i = (*i).min(last));
        }
    });
    if sets.is_empty() {
        let hint = "Create a set and enter one payload per line.";
        return empty(ui, rest, icon::LIST_BULLETS, "No payloads yet", hint);
    }
    let left = rest.left() + 18.0;
    let mut y = rest.top() + 4.0;
    // Long lists of positions scroll, so that the payloads stay in view.
    let name_font = font(W::Mono, 12.5);
    let height = positions.len() as f32 * 32.0;
    let room = Rect::from_min_size(
        pos2(rest.left(), y),
        vec2(rest.width(), height.min((rest.height() - 200.0).max(64.0))),
    );
    scroll(ui, "intruder_positions", room, |ui, space| {
        let mut y = space.top();
        for (position, name) in positions.iter().enumerate() {
            let line = Rect::from_min_size(pos2(left, y), vec2(rest.width() - 28.0, 25.0));
            flow(ui, line, 9.0, |ui| {
                let galley = layout_cut(ui, name, name_font.clone(), p.t0, 170.0);
                galley_label(ui, galley);
                glyph_label(ui, icon::ARROW_RIGHT, 13.0, p.t1);
                let chosen = assigned[position].min(sets.len() - 1);
                let text = |set: &PayloadSet| format!("{}, {}", set.name, count_payloads(set));
                pick(
                    ui,
                    ("set", position),
                    &text(&sets[chosen]),
                    None,
                    true,
                    |ui| {
                        for (i, set) in sets.iter().enumerate() {
                            if item(ui, &text(set), i == chosen) {
                                assigned[position] = i;
                            }
                        }
                    },
                );
            });
            y += 32.0;
        }
        y
    });
    y += room.height() + if positions.is_empty() { 0.0 } else { 5.0 };

    let names: Vec<String> = sets.iter().map(|s| s.name.clone()).collect();
    let strip = Rect::from_min_size(pos2(left, y), vec2(rest.width() - 28.0, 26.0));
    if let Some(i) = plain_tabs(ui, strip, "intruder_sets", &names, *active, |ui, i| {
        rename(ui, &mut sets[i].name);
    }) {
        *active = i;
    }
    y += 34.0;

    let bottom = Rect::from_min_max(pos2(left, rest.bottom() - 34.0), rest.max);
    let list = Rect::from_min_max(pos2(rest.left(), y), pos2(rest.right(), bottom.top()));
    let used = payload_list(ui, list, *active, &mut sets[*active]);
    let line = Rect::from_min_size(
        pos2(left, (list.top() + used + 14.0).min(bottom.top() + 6.0)),
        vec2(rest.width() - 28.0, 22.0),
    );
    flow(ui, line, 0.0, |ui| {
        check(ui, url_encode, "URL-encode in URLs and forms")
    });
}

/// Shows short lists in two columns until they are clicked, then as text to
/// edit. Returns the height in use.
fn payload_list(ui: &mut Ui, rect: Rect, index: usize, set: &mut PayloadSet) -> f32 {
    const LINE: f32 = 19.5;
    let p = pal();
    let id = ui.id().with(("editing", index));
    let lines: Vec<_> = set
        .payloads_text
        .lines()
        .filter(|l| !l.is_empty())
        .collect();
    let rows = lines.len().div_ceil(2);
    let is_editing = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if is_editing || lines.is_empty() || rows as f32 * LINE > rect.height() {
        let name = format!("payloads_{index}");
        let area = rect.translate(vec2(0.0, -8.0));
        let area = Rect::from_min_max(area.min, rect.max);
        let text = &mut set.payloads_text;
        let output = code_edit(ui, area, &name, text, Language::Plain, &Notes::default());
        if is_editing
            && ui
                .data(|d| d.get_temp::<bool>(id.with("focus")))
                .unwrap_or(false)
        {
            output.response.request_focus();
            ui.data_mut(|d| d.remove::<bool>(id.with("focus")));
        } else if output.response.lost_focus() {
            ui.data_mut(|d| d.insert_temp(id, false));
        }
        return rect.height();
    }
    let used = rows as f32 * LINE;
    let area = Rect::from_min_size(rect.min, vec2(rect.width(), used));
    let response = ui
        .interact(area, id, Sense::click())
        .on_hover_cursor(CursorIcon::Text)
        .on_hover_text("Click to edit");
    if response.clicked() {
        ui.data_mut(|d| {
            d.insert_temp(id, true);
            d.insert_temp(id.with("focus"), true);
        });
    }
    let width = (rect.width() - 36.0 + 13.0) / 2.0;
    for (i, line) in lines.iter().enumerate() {
        let x = rect.left() + 18.0 + (i / rows) as f32 * width;
        let y = rect.top() + (i % rows) as f32 * LINE;
        let number = Rect::from_min_size(pos2(x, y), vec2(22.0, LINE));
        cell(
            ui,
            number,
            Align::Max,
            &(i + 1).to_string(),
            font(W::Mono, 11.0),
            p.t2,
        );
        let text = Rect::from_min_size(pos2(x + 36.0, y), vec2(width - 50.0, LINE));
        cell(ui, text, Align::Min, line, font(W::Mono, 12.5), p.t0);
    }
    used
}

/// Status and size. No size stands for several ones.
type Key = (u16, Option<usize>);

/// Results with the same status and size, the rare ones first.
struct Groups {
    list: Vec<(Key, usize)>,
    /// Statuses whose sizes differ too much to tell them apart.
    mixed: Vec<u16>,
}

impl Groups {
    fn new(results: &[BruteResult]) -> Self {
        const MAX_SIZES: usize = 6;
        let mut counts: BTreeMap<u16, BTreeMap<usize, usize>> = BTreeMap::new();
        for result in results {
            let sizes = counts.entry(result.status_code).or_default();
            *sizes.entry(result.length).or_default() += 1;
        }
        let mut list = vec![];
        let mut mixed = vec![];
        for (status, sizes) in counts {
            if sizes.len() > MAX_SIZES {
                mixed.push(status);
                list.push(((status, None), sizes.values().sum()));
            } else {
                list.extend(sizes.into_iter().map(|(size, n)| ((status, Some(size)), n)));
            }
        }
        list.sort_by_key(|(key, count)| (*count, *key));
        Self { list, mixed }
    }

    fn key(&self, result: &BruteResult) -> Key {
        let is_mixed = self.mixed.contains(&result.status_code);
        (result.status_code, (!is_mixed).then_some(result.length))
    }

    fn rank(&self, result: &BruteResult) -> usize {
        let key = self.key(result);
        self.list
            .iter()
            .position(|(other, _)| *other == key)
            .unwrap_or(0)
    }

    /// The usual answer is grey, so that the others stand out.
    fn color(&self, key: Key) -> egui::Color32 {
        let p = pal();
        let is_usual =
            self.list.len() > 1 && self.list.last().is_some_and(|(last, _)| *last == key);
        match status_class(key.0) {
            _ if is_usual => p.chart[0],
            0 => p.ok,
            class => p.chart[class],
        }
    }
}

/// Places of the requests in the matrix.
struct Grid {
    columns: usize,
    rows: usize,
}

impl Grid {
    fn new(plan: &Plan) -> Self {
        let columns = match plan.kind {
            AttackType::ClusterBomb => plan.payloads.last().map_or(1, Vec::len),
            AttackType::Sniper => plan.payloads.iter().map(Vec::len).max().unwrap_or(1),
            _ => 30.min(plan.len()),
        };
        let columns = columns.max(1);
        let rows = match plan.kind {
            AttackType::Sniper => plan.payloads.len(),
            _ => plan.len().div_ceil(columns),
        };
        Self { columns, rows }
    }

    fn place(&self, plan: &Plan, index: usize) -> (usize, usize) {
        if plan.kind != AttackType::Sniper {
            return (index % self.columns, index / self.columns);
        }
        let mut left = index;
        for (row, set) in plan.payloads.iter().enumerate() {
            if left < set.len() {
                return (left, row);
            }
            left -= set.len();
        }
        (0, 0)
    }

    fn index(&self, plan: &Plan, column: usize, row: usize) -> Option<usize> {
        if plan.kind != AttackType::Sniper {
            return Some(row * self.columns + column).filter(|i| *i < plan.len());
        }
        let before: usize = plan.payloads.iter().take(row).map(Vec::len).sum();
        (column < plan.payloads.get(row)?.len()).then_some(before + column)
    }
}

fn matrix(ui: &mut Ui, rect: Rect, state: &mut BruteForceState, groups: &Groups) {
    let p = pal();
    let kind = state
        .plan
        .as_ref()
        .map_or(state.attack_type, |plan| plan.kind);
    let title = match kind {
        AttackType::ClusterBomb => "Every combination",
        _ => "Every request",
    };
    let rest = header(ui, rect, title, Tone::Plain, |ui| {
        muted(ui, "Each cell is a request");
    });
    let Some(plan) = state.plan.clone() else {
        let hint = "Mark positions in the request, add payloads and start the attack.";
        return empty(ui, rest, icon::CROSSHAIR, "No attack yet", hint);
    };
    let grid = Grid::new(&plan);
    let small = font(W::Medium, 11.5);
    let row_name = |row: usize| -> String {
        match plan.kind {
            AttackType::Sniper => state.columns.get(row).cloned().unwrap_or_default(),
            AttackType::ClusterBomb if plan.payloads.len() > 1 => {
                let payloads = plan.payloads_of(row * grid.columns);
                let names: Vec<_> = payloads[..payloads.len() - 1]
                    .iter()
                    .map(|p| p.unwrap_or_default())
                    .collect();
                names.join(" | ")
            }
            _ => (row * grid.columns + 1).to_string(),
        }
    };
    let widest = (0..grid.rows.min(200))
        .map(|row| layout(ui, row_name(row), small.clone(), p.t2).size().x)
        .fold(0.0, f32::max);
    let left = rect.left() + 14.0 + (widest + 13.0).clamp(62.0, 150.0);
    let top = rest.top() + 22.0;
    let room = vec2(rect.right() - 21.0 - left, rect.bottom() - 10.0 - top);
    let step = vec2(
        (room.x / grid.columns as f32).clamp(4.0, 17.0),
        (room.y / grid.rows as f32).clamp(if grid.rows > 40 { 5.0 } else { 9.0 }, 15.0),
    );
    let fit = (room.x / step.x) as usize;
    let title = match plan.kind {
        AttackType::ClusterBomb | AttackType::Sniper => {
            let name = match state.set_names.last() {
                Some(name) if plan.kind == AttackType::ClusterBomb => name.as_str(),
                _ => "Payloads",
            };
            let note = if fit < grid.columns {
                ", more to the right"
            } else {
                ""
            };
            format!("{name} 1 to {}{note}", thousands(grid.columns))
        }
        _ => format!(
            "{} in the order they are sent",
            plural(plan.len(), "request")
        ),
    };
    ui.painter().text(
        pos2(left, rest.top() + 9.0),
        Align2::LEFT_CENTER,
        title,
        small.clone(),
        p.t2,
    );

    let by_index: std::collections::HashMap<usize, &BruteResult> =
        state.results.iter().map(|r| (r.id - 1, r)).collect();
    let selected = state.selected.map(|id| grid.place(&plan, id - 1));
    let mut clicked = None;
    let mut hovered = None;
    let area = Rect::from_min_max(pos2(rect.left(), top - 2.0), rect.max - vec2(4.0, 6.0));
    place(ui, area, "cells", |ui| {
        let size = vec2(
            left - rect.left() + grid.columns as f32 * step.x,
            grid.rows as f32 * step.y + 4.0,
        );
        egui::ScrollArea::both()
            .id_source("cells")
            .auto_shrink([false, false])
            .show_viewport(ui, |ui, view| {
                ui.set_min_size(size);
                let origin = ui.max_rect().min + vec2(left - rect.left(), 2.0);
                let start = pos2(left, top) + vec2(0.0, 0.0);
                let first = (view.top() / step.y).max(0.0) as usize;
                let last = ((view.bottom() / step.y).ceil() as usize).min(grid.rows);
                let first_column = (view.left() / step.x).max(0.0) as usize;
                let last_column = (((view.right()) / step.x).ceil() as usize).min(grid.columns);
                let space = Rect::from_min_size(origin, size);
                let response = ui.interact(space, ui.id().with("cell"), Sense::click());
                let at = response.hover_pos().map(|at| {
                    let at = (at - origin) / 1.0;
                    ((at.x / step.x) as usize, (at.y / step.y) as usize)
                });
                let painter = ui.painter().with_clip_rect(
                    ui.clip_rect()
                        .intersect(Rect::everything_right_of(start.x - 3.0)),
                );
                let cell_size = vec2(step.x - 2.0, step.y - 2.0).max(vec2(2.0, 2.0));
                let rounding = Rounding::same(if step.x > 8.0 { 1.5 } else { 0.0 });
                let mut rings = vec![];
                for row in first..last {
                    let y = origin.y + row as f32 * step.y;
                    if step.y >= 11.0 || row % 3 == 0 {
                        let is_on = selected.is_some_and(|(_, r)| r == row);
                        let (weight, color) = if is_on {
                            (W::Semi, p.t0)
                        } else {
                            (W::Medium, p.t2)
                        };
                        let name = layout_cut(ui, &row_name(row), font(weight, 11.5), color, 140.0);
                        let at = pos2(
                            left - 8.0 - name.size().x,
                            y + (step.y - 2.0) / 2.0 - name.size().y / 2.0,
                        );
                        ui.painter().galley(at, name, color);
                    }
                    for column in first_column..last_column {
                        let Some(index) = grid.index(&plan, column, row) else {
                            continue;
                        };
                        let place = Rect::from_min_size(
                            pos2(origin.x + column as f32 * step.x, y),
                            cell_size,
                        );
                        match by_index.get(&index) {
                            Some(result) => {
                                let key = groups.key(result);
                                let mut color = groups.color(key);
                                if groups.list.last().is_some_and(|(last, _)| *last == key) {
                                    color = mix(p.panel, color, 0.55);
                                }
                                if state.hidden.contains(&key) {
                                    color = mix(p.panel, color, 0.3);
                                }
                                painter.rect_filled(place, rounding, color);
                            }
                            None => {
                                let line = Stroke::new(1.0_f32, p.line);
                                painter.rect_stroke(place.shrink(0.5), rounding, line);
                            }
                        }
                        if selected == Some((column, row)) || at == Some((column, row)) {
                            rings.push(place.expand(2.0));
                        }
                        if at == Some((column, row)) {
                            hovered = Some((index, place));
                        }
                    }
                }
                for ring in rings {
                    painter.rect_stroke(ring, Rounding::same(3.0), Stroke::new(2.0_f32, p.t0));
                }
                if response.clicked() {
                    clicked = hovered.map(|(index, _)| index + 1);
                }
            });
    });
    if let Some((index, place)) = hovered {
        let payloads: Vec<_> = plan.payloads_of(index).into_iter().flatten().collect();
        // Stars mark strong text in tips.
        let names = payloads.join(", ").replace('*', "∗");
        let answer = match by_index.get(&index) {
            Some(r) => format!(
                "*{}*, {}, {}",
                status_label(r.status_code),
                format_size(r.length),
                short_duration(r.duration_ms)
            ),
            None => "not sent yet".to_string(),
        };
        let names: String = names.chars().take(80).collect();
        tip(
            ui,
            pos2(place.center().x, place.top() - 6.0),
            Align2::CENTER_BOTTOM,
            &[&format!("*{names}*"), &answer],
        );
    }
    if let Some(id) = clicked.filter(|id| by_index.contains_key(&(id - 1))) {
        state.selected = Some(id);
        state.is_open = true;
        state.scroll_to_selected = true;
    }
}

fn groups_pane(ui: &mut Ui, rect: Rect, state: &mut BruteForceState, groups: &Groups) {
    let p = pal();
    let rest = header(ui, rect, "Answers that look the same", Tone::Plain, |ui| {
        if ui.available_width() > 54.0 {
            muted(ui, "rare first");
        }
    });
    if groups.list.is_empty() {
        let line = Rect::from_min_size(rest.min + vec2(18.0, 0.0), vec2(rest.width() - 36.0, 40.0));
        let text = "Answers are grouped by status and size, so the odd ones stand out.";
        paragraph(ui, line.min, line.width(), text, 12.0, p.t2);
        return;
    }
    let most = groups.list.last().map_or(1, |(_, count)| *count) as f32;
    let list = Rect::from_min_max(rest.min, pos2(rest.right(), rest.bottom() - 6.0));
    scroll(ui, "answer_groups", list, |ui, space| {
        let mut y = space.top();
        for (i, (key, count)) in groups.list.iter().enumerate() {
            let line = Rect::from_min_size(pos2(space.left(), y), vec2(space.width(), 44.0));
            if i > 0 {
                hline(ui, line.x_range(), y);
            }
            y += 44.0;
            let inner = line.shrink2(vec2(18.0, 0.0));
            status(ui, inner, key.0);
            let size = key.1.map_or("mixed".to_string(), short_size);
            let place = inner.translate(vec2(34.0, 0.0));
            cell(ui, place, Align::Min, &size, font(W::Regular, 12.0), p.t2);
            let mut is_shown = !state.hidden.contains(key);
            let place = Rect::from_min_max(pos2(inner.right() - 15.0, line.top()), inner.max);
            if flow(ui, place, 0.0, |ui| check(ui, &mut is_shown, "")).changed() {
                match is_shown {
                    true => state.hidden.remove(key),
                    false => state.hidden.insert(*key),
                };
            }
            let mut place = inner;
            place.max.x -= 26.0;
            let number = cell(
                ui,
                place,
                Align::Max,
                &thousands(*count),
                font(W::Semi, 13.0),
                p.t0,
            );
            let left = inner.left() + 91.0;
            let room = (number.left().min(inner.right() - 48.0) - 11.0 - left).max(3.0);
            let width = (*count as f32 / most * room).max(3.0);
            let bar = Rect::from_min_size(pos2(left, line.center().y - 5.0), vec2(width, 10.0));
            ui.painter()
                .rect_filled(bar, Rounding::same(1.5), groups.color(*key));
        }
        let at = pos2(space.left() + 18.0, y + 8.0);
        let text = "Uncheck a group to hide it below.";
        y + 16.0 + paragraph(ui, at, space.width() - 36.0, text, 12.0, p.t2)
    });
}

fn results(ui: &mut Ui, rect: Rect, state: &mut BruteForceState, groups: &Groups) {
    let p = pal();
    let is_wide = rect.width() > 700.0;
    let rest = header(ui, rect, "Results", Tone::Plain, |ui| {
        let title = match state.sort {
            SortColumn::Rarity => "Rare first",
            SortColumn::Status => "By status",
            SortColumn::Size => "By size",
            SortColumn::Time => "By time",
            _ => "In order",
        };
        menu(ui, "sort", btn(title).small().caret(), |ui| {
            for (column, text) in [
                (SortColumn::Rarity, "Rare first"),
                (SortColumn::Id, "In the order sent"),
                (SortColumn::Status, "By status"),
                (SortColumn::Size, "By size"),
                (SortColumn::Time, "By time"),
            ] {
                if item(ui, text, state.sort == column) {
                    state.sort = column;
                    state.sort_ascending = true;
                }
            }
        });
        field(if is_wide { 150.0 } else { 110.0 })
            .search()
            .small()
            .hint("Payload or size")
            .show(ui, &mut state.search_filter);
        if is_wide {
            for (text, hint, value) in [
                ("Hide", "404,5xx", &mut state.ignore_status_code),
                ("Status", "200,3xx", &mut state.filter_status_code),
            ] {
                field(80.0).mono().small().hint(hint).show(ui, value);
                muted(ui, text);
            }
        }
    });
    if state.results.is_empty() {
        let hint = "Every request of the attack is listed here with its answer.";
        return empty(ui, rest, icon::LIST_BULLETS, "No results yet", hint);
    }
    let mut shown: Vec<usize> = (0..state.results.len())
        .filter(|i| {
            let result = &state.results[*i];
            is_shown(state, result) && !state.hidden.contains(&groups.key(result))
        })
        .collect();
    sort(state, groups, &mut shown);

    let names = &state.columns;
    let is_narrow = rect.width() < 640.0;
    let mut widths = vec![if is_narrow { 52.0 } else { 70.0 }];
    // The last position takes the space that is left.
    widths.extend(names.iter().skip(1).map(|_| {
        if names.len() > 4 || is_narrow {
            74.0
        } else {
            130.0
        }
    }));
    widths.extend(match is_narrow {
        true => [0.0, 56.0, 54.0, 70.0],
        false => [0.0, 80.0, 100.0, 100.0],
    });
    let (head, body) = rest.split_top_bottom_at_y(rest.top() + 27.0);
    let table = Table::resizable(ui, "intruder", head, &widths);
    let count = names.len();
    let titles = std::iter::once(("#", Some(SortColumn::Id)))
        .chain(names.iter().map(|name| (name.as_str(), None)))
        .chain([
            ("Status", Some(SortColumn::Status)),
            (">Size", Some(SortColumn::Size)),
            (">Time", Some(SortColumn::Time)),
        ]);
    let (mut new_sort, mut ascending) = (state.sort, state.sort_ascending);
    for (i, (title, column)) in titles.enumerate() {
        let place = table.cell(head, i);
        let Some(column) = column else {
            cell(ui, place, Align::Min, title, font(W::Medium, 12.0), p.t2);
            continue;
        };
        let direction = (state.sort == column).then_some(state.sort_ascending);
        if sort_title(ui, ("sort", i), place, title, direction) {
            ascending = !direction.unwrap_or(false);
            new_sort = column;
        }
    }
    (state.sort, state.sort_ascending) = (new_sort, ascending);
    if shown.is_empty() {
        let hint = "Change the filters above or check a group again.";
        return empty(ui, body, icon::FUNNEL, "No result matches", hint);
    }
    let mut show = None;
    if std::mem::take(&mut state.scroll_to_selected) {
        show = shown
            .iter()
            .position(|i| Some(state.results[*i].id) == state.selected);
    }
    let mut clicked = None;
    rows_to(
        ui,
        "intruder_rows",
        body,
        27.0,
        shown.len(),
        show,
        |ui, i, at| {
            let result = &state.results[shown[i]];
            let is_on = state.selected == Some(result.id);
            if row(ui, ("result", result.id), at, is_on).clicked() {
                clicked = Some(result.id);
            }
            let weak = if is_on { p.t0 } else { p.t2 };
            let mono = font(W::Mono, 12.5);
            let small = font(W::Regular, 12.5);
            cell(
                ui,
                table.cell(at, 0),
                Align::Min,
                &result.id.to_string(),
                mono.clone(),
                weak,
            );
            for (i, payload) in result.payloads.iter().enumerate() {
                let text = payload.as_deref().unwrap_or("");
                cell(
                    ui,
                    table.cell(at, i + 1),
                    Align::Min,
                    text,
                    mono.clone(),
                    p.t0,
                );
            }
            status(ui, table.cell(at, count + 1), result.status_code);
            cell(
                ui,
                table.cell(at, count + 2),
                Align::Max,
                &short_size(result.length),
                small.clone(),
                weak,
            );
            cell(
                ui,
                table.cell(at, count + 3),
                Align::Max,
                &short_duration(result.duration_ms),
                small,
                weak,
            );
        },
    );
    if clicked.is_some() {
        state.selected = clicked;
        state.is_open = true;
    }
}

fn is_shown(state: &BruteForceState, result: &BruteResult) -> bool {
    let query = state.search_filter.to_lowercase();
    let mut payloads = result.payloads.iter().flatten();
    (state.filter_status_code.trim().is_empty()
        || matches_status(&state.filter_status_code, result.status_code))
        && !matches_status(&state.ignore_status_code, result.status_code)
        && (query.is_empty()
            || payloads.any(|payload| payload.to_lowercase().contains(&query))
            || result.length.to_string().contains(&query))
}

/// Matches lists such as `200,302` and classes such as `4xx`.
fn matches_status(list: &str, status: u16) -> bool {
    let status = status.to_string();
    list.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .any(|pattern| {
            pattern.len() == status.len()
                && pattern
                    .chars()
                    .zip(status.chars())
                    .all(|(p, s)| p == s || p.eq_ignore_ascii_case(&'x'))
        })
}

fn sort(state: &BruteForceState, groups: &Groups, shown: &mut [usize]) {
    let results = &state.results;
    shown.sort_by_cached_key(|i| {
        let r = &results[*i];
        let key = match state.sort {
            SortColumn::Status => r.status_code as u64,
            SortColumn::Size => r.length as u64,
            SortColumn::Time => r.duration_ms,
            SortColumn::Rarity => groups.rank(r) as u64,
            _ => r.id as u64,
        };
        (key, r.id)
    });
    if !state.sort_ascending {
        shown.reverse();
    }
}

fn detail(
    ui: &mut Ui,
    rect: Rect,
    state: &mut BruteForceState,
    index: usize,
) -> Option<OutgoingRequest> {
    let result = &state.results[index];
    let text = match (&result.response, state.show_request) {
        (_, true) => result.request.text.clone(),
        (Ok(response), false) => message_text(&response.head, &response.body),
        (Err(error), false) => error.clone(),
    };
    let tone = if state.show_request {
        Tone::Request
    } else {
        Tone::Response
    };
    let mut to_repeater = false;
    let is_narrow = rect.width() < 400.0;
    let title = match is_narrow {
        true => result.id.to_string(),
        false => format!("Request {}", result.id),
    };
    let rest = header(ui, rect, &title, tone, |ui| {
        let close = ui.add(icon_btn(icon::X).small().ghost());
        if close.on_hover_text("Close").clicked() {
            state.is_open = false;
        }
        let button = ui.add(icon_btn(icon::COPY).small().ghost());
        if button.on_hover_text("Copy").clicked() {
            copy(ui, text.clone(), "Message");
        }
        let button = btn(if is_narrow { "" } else { "Repeater" })
            .icon(icon::REPEAT)
            .small();
        to_repeater = ui.add(button).on_hover_text("Open in Repeater").clicked();
        let sides = [(true, "Request"), (false, "Response")];
        seg(ui, &mut state.show_request, &sides, true);
    });
    match &result.response {
        Err(error) if !state.show_request => {
            empty(ui, rest, icon::WARNING, "The request failed", error);
        }
        Ok(_) if !state.show_request => {
            super::traffic::message(ui, rest, "intruder_detail", &text);
        }
        _ => {
            code_view(
                ui,
                rest,
                "intruder_detail",
                &text,
                Language::Http,
                &Notes::default(),
            );
        }
    }
    let target = state.plan.as_ref()?.target.clone();
    to_repeater.then(|| OutgoingRequest {
        target,
        draft: result.request.clone(),
        entry: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_can_be_added_after_non_ascii_text() {
        let mut request = String::from("§ü§ value");
        let (start, end) = (byte_at(&request, 4), byte_at(&request, 9));
        intruder::add_marker(&mut request, start, end);
        assert_eq!(request, "§ü§ §value§");
    }

    #[test]
    fn status_patterns() {
        assert!(matches_status("200, 4xx", 404));
        assert!(matches_status("200", 200));
        assert!(!matches_status("200,4xx", 500));
        assert!(!matches_status("", 200));
    }

    fn result(id: usize, status_code: u16, length: usize) -> BruteResult {
        BruteResult {
            id,
            payloads: vec![],
            status_code,
            length,
            duration_ms: 1,
            request: Default::default(),
            response: Err(String::new()),
        }
    }

    #[test]
    fn rare_answers_come_first() {
        let mut results: Vec<_> = (1..=9).map(|id| result(id, 401, 198)).collect();
        results.push(result(10, 302, 640));
        let groups = Groups::new(&results);
        assert_eq!(groups.list, [((302, Some(640)), 1), ((401, Some(198)), 9)]);
        // Pages that contain the payload differ in size every time.
        let results: Vec<_> = (1..=20).map(|id| result(id, 200, id)).collect();
        assert_eq!(Groups::new(&results).list, [((200, None), 20)]);
    }

    #[test]
    fn requests_have_their_place_in_the_matrix() {
        let set = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>();
        for (kind, columns, rows) in [
            (AttackType::ClusterBomb, 5, 3),
            (AttackType::Sniper, 5, 2),
            (AttackType::Pitchfork, 3, 1),
        ] {
            let plan = Plan {
                kind,
                target: Target::from_url("http://a").unwrap(),
                template: Default::default(),
                payloads: vec![set(3), set(5)],
                url_encode: false,
            };
            let grid = Grid::new(&plan);
            assert_eq!((grid.columns, grid.rows), (columns, rows));
            for index in 0..plan.len() {
                let (column, row) = grid.place(&plan, index);
                assert_eq!(grid.index(&plan, column, row), Some(index));
            }
        }
    }
}
