//! Sends a request many times with other texts in its markers.

mod matrix;
mod payloads;
mod results;
use std::sync::Arc;
use std::time::Duration;

use egui::{pos2, vec2, Align, Align2, CursorIcon, Rect, Rounding, Sense, Stroke, Ui};

use super::kit::*;
use super::syntax::Language;
use crate::graphql;
use crate::intruder::{self, Attack, AttackType, Groups, Key, Plan, Query, Results};
use crate::models::*;
use crate::net::message::message_text;
use crate::targets;

use matrix::*;
use payloads::*;
use results::*;

/// Returns a request that goes to Repeater.
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    state: &mut IntruderState,
    scope: &Scope,
) -> Option<OutgoingRequest> {
    let positions = intruder::position_names(&state.template.text);
    let sets = state.payload_sets.len().max(1);
    state.position_set_indices.truncate(positions.len());
    while state.position_set_indices.len() < positions.len() {
        state
            .position_set_indices
            .push(state.position_set_indices.len() % sets);
    }
    read_files(ui, state);
    collect(ui, state);
    if state.starts_when_read {
        start(ui, state, &positions, scope);
    }
    // Somebody may take the host out while the attack runs.
    let target = state.attack.as_ref().and(state.plan.as_ref());
    if let Some(reason) = target.and_then(|plan| scope.refusal(&plan.target)) {
        stop(state);
        toast_error(ui.ctx(), reason);
    }

    let gap = pal().gap;
    let parts = split_y(rect, &[46.0, 0.0], gap);
    pane(ui, parts[0], "attack", |ui| {
        config_bar(ui, parts[0], state, &positions, scope)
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
    let share = if pal().is_light { 0.6374 } else { 0.6265 };
    let columns = split_x(top, &[(top.width() * share).round(), 0.0], gap_x());
    pane(ui, columns[0], "matrix", |ui| matrix(ui, columns[0], state));
    pane(ui, columns[1], "groups", |ui| {
        groups_pane(ui, columns[1], state)
    });

    let selected = state
        .selected
        .filter(|id| state.is_open && state.results.find(*id).is_some());
    let Some(selected) = selected else {
        pane(ui, bottom, "results", |ui| results(ui, bottom, state));
        return None;
    };
    let [left, right] = draggable(ui, "intruder_results", bottom, false, 0.52, 330.0);
    pane(ui, left, "results", |ui| results(ui, left, state));
    pane(ui, right, "result", |ui| detail(ui, right, state, selected))
}

/// Moves finished requests into the result list.
fn collect(ui: &Ui, state: &mut IntruderState) {
    let Some((finished, more)) = state.attack.as_ref().map(Attack::poll) else {
        return;
    };
    let has_new = !finished.is_empty();
    // The payloads hardly ever change what is asked for.
    let asked: Vec<_> = match &state.plan {
        Some(plan) if has_new => {
            let mut text = plan.template.text.clone();
            intruder::clear_markers(&mut text);
            let parts = graphql::read_draft(&text).into_iter();
            parts.map(|part| part.operation).collect()
        }
        _ => vec![],
    };
    for outcome in finished {
        if let Some(plan) = &state.plan {
            targets::note_test(&plan.target, &outcome.path, &asked);
        }
        state.results.add(outcome);
    }
    if has_new {
        // More may be waiting, and nobody else asks for the next picture.
        ui.ctx().request_repaint_after(Duration::from_millis(16));
        state.results.groups.order();
    }
    if !more {
        state.attack = None;
        state.took = state.started.map(|started| started.elapsed());
    }
}

/// Lists on the disk are read as soon as a set uses them.
fn read_files(ui: &Ui, state: &mut IntruderState) {
    let used: Vec<&str> = state
        .payload_sets
        .iter()
        .filter(|set| set.source == PayloadSource::File)
        .map(|set| set.file.as_str())
        .collect();
    state.files.keep_only(&used);
    for path in used.iter().filter(|path| !path.is_empty()) {
        state.files.get(path, waker(ui));
    }
}

fn waker(ui: &Ui) -> impl Fn() + Clone + Send + Sync + 'static {
    let ctx = ui.ctx().clone();
    move || ctx.request_repaint_after(Duration::from_millis(30))
}

/// `None` as long as a list is being read.
fn plan(ui: &Ui, state: &mut IntruderState) -> Option<Result<Plan, String>> {
    if state.position_set_indices.is_empty() {
        return Some(Err("Mark at least one position in the request first".into()));
    }
    let Some(target) = Target::from_url(state.target_url.trim()) else {
        return Some(Err("Enter a target such as https://example.com".into()));
    };
    // A set can be used by several positions.
    let mut sets = vec![None; state.payload_sets.len()];
    let mut payloads = vec![];
    for index in &state.position_set_indices {
        let Some(set) = state.payload_sets.get(*index) else {
            payloads.push(intruder::Payloads::from_text(""));
            continue;
        };
        if sets[*index].is_none() {
            match set.payloads(&mut state.files, waker(ui))? {
                Ok(payloads) => sets[*index] = Some(payloads),
                Err(reason) => return Some(Err(format!("{}: {reason}", set.name))),
            }
        }
        payloads.extend(sets[*index].clone());
    }
    let plan = Plan {
        kind: state.attack_type,
        target,
        template: state.template.clone(),
        payloads,
        url_encode: state.url_encode,
        finders: intruder::finders(&state.rules),
    };
    if plan.len() == 0 {
        return Some(Err("Add payloads for the marked positions first".into()));
    }
    Some(Ok(plan))
}

fn stop(state: &mut IntruderState) {
    state.attack = None;
    state.took = state.started.map(|started| started.elapsed());
}

fn start(ui: &Ui, state: &mut IntruderState, positions: &[String], scope: &Scope) {
    let mut plan = plan(ui, state);
    state.starts_when_read = plan.is_none();
    if let Some(Ok(ready)) = &plan {
        if let Some(reason) = scope.refusal(&ready.target) {
            plan = Some(Err(reason));
        }
    }
    match plan {
        None => {}
        Some(Ok(plan)) => {
            let delay = Duration::from_secs_f32(state.delay_seconds);
            state.results = Results::new(&state.rules);
            state.hidden.clear();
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
            let attack = Attack::start(plan, state.parallel, delay, waker(ui));
            state.total = attack.total;
            state.attack = Some(attack);
        }
        Some(Err(reason)) => toast_error(ui.ctx(), reason),
    }
}

fn config_bar(
    ui: &mut Ui,
    rect: Rect,
    state: &mut IntruderState,
    positions: &[String],
    scope: &Scope,
) {
    let p = pal();
    let mut end = rect.right() - 10.0;
    let done = state.results.len();
    let space = Rect::from_min_max(rect.min, pos2(end, rect.bottom()));
    flow_right(ui, space, 7.0, |ui| {
        if state.attack.is_some() {
            if ui.add(btn("Stop").icon(icon::STOP).danger()).clicked() {
                stop(state);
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
                // Somebody may have changed the lists since they were read.
                state.files.check();
                start(ui, state, positions, scope);
            }
            if state.starts_when_read {
                muted(ui, "Reading the list");
            } else if let (Some(took), true) = (state.took, state.total > 0) {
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

fn template_pane(ui: &mut Ui, rect: Rect, state: &mut IntruderState) {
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
}
