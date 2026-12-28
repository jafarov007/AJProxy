//! Sends a request many times with other texts in its markers.

mod matrix;
mod payloads;
mod results;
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

use matrix::*;
use payloads::*;
use results::*;

/// Returns a request that goes to Repeater.
pub fn render(ui: &mut Ui, rect: Rect, state: &mut IntruderState) -> Option<OutgoingRequest> {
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
fn collect(state: &mut IntruderState) {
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

fn store(outcome: Outcome, stored_bytes: &mut usize) -> AttackResult {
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
    AttackResult {
        id: outcome.index + 1,
        payloads: outcome.payloads,
        status_code,
        length,
        duration_ms: outcome.duration.as_millis() as u64,
        request: outcome.request,
        response,
    }
}

fn plan(state: &IntruderState) -> Result<Plan, &'static str> {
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

fn start(ui: &Ui, state: &mut IntruderState, positions: &[String]) {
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

fn config_bar(ui: &mut Ui, rect: Rect, state: &mut IntruderState, positions: &[String]) {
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
