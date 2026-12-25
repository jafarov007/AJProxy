use egui::{Margin, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};
use std::time::Duration;

use super::status_bar::plural;
use super::widgets::*;
use crate::intruder::{self, Attack, AttackType, Outcome, Plan};
use crate::models::*;
use crate::theme::*;

pub fn render(ui: &mut Ui, state: &mut BruteForceState) {
    let positions = intruder::count_positions(&state.template.text);
    let sets = state.payload_sets.len().max(1);
    state.position_set_indices.truncate(positions);
    while state.position_set_indices.len() < positions {
        state
            .position_set_indices
            .push(state.position_set_indices.len() % sets);
    }

    collect(state);
    config_bar(ui, state);
    ui.add_space(2.0);

    egui::TopBottomPanel::bottom("intruder_results")
        .resizable(true)
        .show_separator_line(false)
        .default_height(ui.available_height() * 0.5)
        .height_range(160.0..=(ui.available_height() - 200.0).max(170.0))
        .frame(egui::Frame::none().inner_margin(Margin {
            top: 8.0,
            ..Margin::ZERO
        }))
        .show_inside(ui, |ui| results(ui, state));

    egui::CentralPanel::default()
        .frame(egui::Frame::none())
        .show_inside(ui, |ui| {
            let BruteForceState {
                template,
                payload_sets,
                active_set_index,
                position_set_indices,
                url_encode,
                ..
            } = state;
            split(
                ui,
                "intruder_split",
                |ui| template_pane(ui, template, positions),
                |ui| {
                    payloads(
                        ui,
                        payload_sets,
                        active_set_index,
                        position_set_indices,
                        url_encode,
                    )
                },
            );
        });
}

/// Moves finished requests into the result list.
fn collect(state: &mut BruteForceState) {
    let Some((finished, more)) = state.attack.as_ref().map(Attack::poll) else {
        return;
    };
    for outcome in finished {
        let result = store(outcome, &mut state.stored_bytes);
        state.results.push(result);
    }
    if !more {
        state.attack = None;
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
        payload: outcome.label,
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

fn config_bar(ui: &mut Ui, state: &mut BruteForceState) {
    ui.horizontal(|ui| {
        let width = flexible_width(ui, 830.0, 240.0);
        mono_field(ui, &mut state.target_url, "https://example.com", width);
        segmented(
            ui,
            &mut state.attack_type,
            &[
                (AttackType::Sniper, "Sniper"),
                (AttackType::BatteringRam, "Battering ram"),
                (AttackType::Pitchfork, "Pitchfork"),
                (AttackType::ClusterBomb, "Cluster bomb"),
            ],
        );
        ui.label("Delay");
        ui.add(
            egui::DragValue::new(&mut state.delay_seconds)
                .clamp_range(0.0..=60.0)
                .speed(0.05)
                .max_decimals(2)
                .suffix(" s"),
        )
        .on_hover_text("Pause of each worker between two requests");
        ui.label("Parallel");
        ui.add(
            egui::DragValue::new(&mut state.parallel)
                .clamp_range(1..=64)
                .speed(0.1),
        )
        .on_hover_text("Requests sent at the same time");

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if state.attack.is_some() {
                if ui.add(danger(with_icon(icon::STOP, "Stop"))).clicked() {
                    state.attack = None;
                }
                return;
            }
            // Building the plan copies the payloads, so only do it when needed.
            let button = primary(with_icon(icon::PLAY, "Start attack"));
            if !ui.add(button).clicked() {
                return;
            }
            match plan(state) {
                Ok(plan) => {
                    let ctx = ui.ctx().clone();
                    let delay = Duration::from_secs_f32(state.delay_seconds);
                    state.results.clear();
                    state.stored_bytes = 0;
                    state.selected = None;
                    let attack =
                        Attack::start(plan, state.parallel, delay, move || ctx.request_repaint());
                    state.total = attack.total;
                    state.attack = Some(attack);
                }
                Err(reason) => toast_error(ui.ctx(), reason),
            }
        });
    });
}

fn template_pane(ui: &mut Ui, draft: &mut crate::net::Draft, positions: usize) {
    let request = &mut draft.text;
    let mut add_marker = false;
    let mut selection = None;
    let mut change: Option<fn(&mut String)> = None;
    pane(
        ui,
        "Request template",
        |ui| {
            if ui
                .add(secondary("Clear §"))
                .on_hover_text("Remove all markers")
                .clicked()
            {
                change = Some(intruder::clear_markers);
            }
            if ui
                .add(secondary("Auto §"))
                .on_hover_text("Mark every parameter value")
                .clicked()
            {
                change = Some(intruder::auto_mark);
            }
            add_marker = ui
                .add(secondary("Add §"))
                .on_hover_text("Mark the selected text")
                .clicked();
            ui.label(muted(plural(positions, "position")));
        },
        |ui| {
            let output = code_edit(ui, "intruder_template", request);
            if let Some(range) = output.state.cursor.char_range() {
                let [start, end] = range.sorted();
                selection = Some(byte_at(request, start.index)..byte_at(request, end.index));
            }
        },
    );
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

fn payloads(
    ui: &mut Ui,
    sets: &mut Vec<PayloadSet>,
    active: &mut usize,
    assigned: &mut [usize],
    url_encode: &mut bool,
) {
    pane_with(
        ui,
        "Payloads",
        &mut (sets, active, assigned),
        |ui, (sets, active, assigned)| {
            if ui
                .add(secondary(with_icon(icon::PLUS, "New set")))
                .clicked()
            {
                sets.push(PayloadSet {
                    name: format!("Set {}", sets.len() + 1),
                    payloads_text: String::new(),
                });
                **active = sets.len() - 1;
            }
            if !sets.is_empty() && icon_button(ui, icon::TRASH, "Delete this set").clicked() {
                sets.remove(**active);
                **active = (**active).min(sets.len().saturating_sub(1));
                let last = sets.len().saturating_sub(1);
                assigned.iter_mut().for_each(|i| *i = (*i).min(last));
            }
        },
        |ui, (sets, active, assigned)| {
            let (sets, active) = (&mut **sets, &mut **active);
            if sets.is_empty() {
                empty_state(
                    ui,
                    icon::LIST_BULLETS,
                    "No payloads yet",
                    "Create a set and enter one payload per line.",
                );
                return;
            }
            egui::Frame::none()
                .inner_margin(Margin {
                    left: 12.0,
                    right: 12.0,
                    top: 8.0,
                    bottom: 0.0,
                })
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let current = sets[*active].name.clone();
                        egui::ComboBox::from_id_source("intruder_set")
                            .selected_text(current)
                            .show_ui(ui, |ui| {
                                for (i, set) in sets.iter().enumerate() {
                                    ui.selectable_value(active, i, &set.name);
                                }
                            });
                        field(ui, &mut sets[*active].name, "Name", 120.0);
                        let count = sets[*active]
                            .payloads_text
                            .lines()
                            .filter(|l| !l.is_empty())
                            .count();
                        ui.label(muted(plural(count, "payload")));
                        checkbox(ui, url_encode, "URL-encode in URLs and forms");
                    });
                    if sets.len() > 1 {
                        ui.horizontal_wrapped(|ui| {
                            for (position, set_index) in assigned.iter_mut().enumerate() {
                                ui.label(muted(format!("Position {}", position + 1)));
                                let name =
                                    sets.get(*set_index).map_or("Choose", |s| s.name.as_str());
                                egui::ComboBox::from_id_source(("intruder_position", position))
                                    .selected_text(name)
                                    .show_ui(ui, |ui| {
                                        for (i, set) in sets.iter().enumerate() {
                                            ui.selectable_value(set_index, i, &set.name);
                                        }
                                    });
                            }
                        });
                    }
                });
            plain_edit(ui, "intruder_payloads", &mut sets[*active].payloads_text);
        },
    );
}

fn results(ui: &mut Ui, state: &mut BruteForceState) {
    let done = state.results.len();
    let title = match (&state.attack, state.total) {
        (Some(_), total) => format!("Results ({done} of {total})"),
        (None, total) if done < total => format!("Results ({done} of {total}, stopped)"),
        _ => format!("Results ({done})"),
    };
    let selected = state
        .selected
        .filter(|id| state.results.iter().any(|r| r.id == *id));
    match selected {
        Some(id) => {
            let shared = std::cell::RefCell::new(&mut *state);
            split(
                ui,
                "intruder_results_split",
                |ui| results_pane(ui, &title, &mut shared.borrow_mut()),
                |ui| result_detail(ui, id, &mut shared.borrow_mut()),
            );
        }
        None => results_pane(ui, &title, state),
    }
}

fn results_pane(ui: &mut Ui, title: &str, state: &mut BruteForceState) {
    pane_with(
        ui,
        title,
        state,
        |ui, state| {
            // Leave out what does not fit next to the title.
            search(ui, &mut state.search_filter, "Payload or size", 130.0);
            mono_field(ui, &mut state.ignore_status_code, "404,5xx", 64.0);
            ui.label(muted("Hide"));
            mono_field(ui, &mut state.filter_status_code, "200,3xx", 64.0);
            ui.label(muted("Status"));
        },
        |ui, state| {
            let mut shown: Vec<usize> = (0..state.results.len())
                .filter(|i| is_shown(state, &state.results[*i]))
                .collect();
            sort(state, &mut shown);
            if state.results.is_empty() {
                empty_state(
                    ui,
                    icon::CROSSHAIR,
                    "No results yet",
                    "Mark positions in the request, add payloads and start the attack.",
                );
            } else if shown.is_empty() {
                empty_state(
                    ui,
                    icon::FUNNEL,
                    "No result matches the filters",
                    "Change the filters above.",
                );
            } else {
                table_frame(ui, |ui| results_table(ui, state, &shown));
            }
        },
    );
}

fn is_shown(state: &BruteForceState, result: &BruteResult) -> bool {
    let query = state.search_filter.to_lowercase();
    (state.filter_status_code.trim().is_empty()
        || matches_status(&state.filter_status_code, result.status_code))
        && !matches_status(&state.ignore_status_code, result.status_code)
        && (query.is_empty()
            || result.payload.to_lowercase().contains(&query)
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

fn sort(state: &BruteForceState, shown: &mut [usize]) {
    let results = &state.results;
    shown.sort_by_key(|i| {
        let r = &results[*i];
        let key = match state.sort {
            SortColumn::Status => r.status_code as u64,
            SortColumn::Size => r.length as u64,
            SortColumn::Time => r.duration_ms,
            _ => r.id as u64,
        };
        (key, r.id)
    });
    if !state.sort_ascending {
        shown.reverse();
    }
}

fn results_table(ui: &mut Ui, state: &mut BruteForceState, shown: &[usize]) {
    TableBuilder::new(ui)
        .sense(Sense::click())
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(60.0))
        .column(Column::remainder().clip(true))
        .column(Column::exact(64.0))
        .column(Column::exact(80.0))
        .column(Column::exact(80.0))
        .header(30.0, |mut header| {
            header.col(|ui| {
                ui.add_space(10.0);
                sort_label(ui, state, SortColumn::Id, "#");
            });
            header.col(|ui| {
                ui.label(muted("Payload"));
            });
            header.col(|ui| sort_label(ui, state, SortColumn::Status, "Status"));
            header.col(|ui| sort_label(ui, state, SortColumn::Size, "Size"));
            header.col(|ui| sort_label(ui, state, SortColumn::Time, "Time"));
        })
        .body(|body| {
            body.rows(25.0, shown.len(), |mut row| {
                let r = &state.results[shown[row.index()]];
                row.set_selected(state.selected == Some(r.id));
                row.col(|ui| {
                    ui.add_space(10.0);
                    ui.label(mono(r.id.to_string()).color(TEXT_2));
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(mono(&r.payload).color(TEXT_0)).truncate(true));
                });
                row.col(|ui| {
                    if r.response.is_ok() {
                        ui.label(
                            mono(r.status_code.to_string()).color(status_color(r.status_code)),
                        );
                    } else {
                        ui.label(RichText::new("Error").size(12.0).color(ACCENT_RED));
                    }
                });
                row.col(|ui| {
                    ui.label(muted(format_size(r.length)));
                });
                row.col(|ui| {
                    ui.label(muted(format!("{} ms", r.duration_ms)));
                });
                let id = r.id;
                if row.response().clicked() {
                    state.selected = Some(id);
                }
            });
        });
}

fn sort_label(ui: &mut Ui, state: &mut BruteForceState, column: SortColumn, label: &str) {
    if sort_header(
        ui,
        label,
        (state.sort == column).then_some(state.sort_ascending),
    ) {
        state.sort_ascending = state.sort != column || !state.sort_ascending;
        state.sort = column;
    }
}

fn result_detail(ui: &mut Ui, id: usize, state: &mut BruteForceState) {
    let Some(result) = state.results.iter().find(|r| r.id == id) else {
        return;
    };
    let text = match (&result.response, state.show_request) {
        (_, true) => result.request.text.clone(),
        (Ok(response), false) => message_text(&response.head, &response.body),
        (Err(error), false) => error.clone(),
    };
    let mut close = false;
    pane(
        ui,
        &format!("Request {id}"),
        |ui| {
            close = icon_button(ui, icon::X, "Close details").clicked();
            if icon_button(ui, icon::COPY, "Copy").clicked() {
                copy(ui, text.clone(), "Message");
            }
            segmented(
                ui,
                &mut state.show_request,
                &[(true, "Request"), (false, "Response")],
            );
        },
        |ui| {
            code_view(ui, "intruder_detail", &text);
        },
    );
    if close {
        state.selected = None;
    }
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
}
