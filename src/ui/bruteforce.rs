use egui::{Margin, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use std::time::Duration;

use super::widgets::*;
use crate::intruder::IntruderEngine;
use crate::models::*;
use crate::theme::*;

pub fn render(ui: &mut Ui, state: &mut BruteForceState) {
    let positions = IntruderEngine::count_positions(&state.body_template);
    let sets = state.payload_sets.len().max(1);
    state.position_set_indices.truncate(positions);
    while state.position_set_indices.len() < positions {
        state
            .position_set_indices
            .push(state.position_set_indices.len() % sets);
    }

    run_step(ui.ctx(), state);
    config_bar(ui, state, positions);
    notice(
        ui,
        icon::WARNING,
        "Attacks are simulated for now. No request is sent and the results are placeholders.",
        ACCENT_AMBER,
    );
    ui.add_space(2.0);

    egui::TopBottomPanel::bottom("intruder_results")
        .resizable(true)
        .show_separator_line(false)
        .default_height(ui.available_height() * 0.45)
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
                body_template,
                payload_sets,
                active_set_index,
                position_set_indices,
                ..
            } = state;
            split(
                ui,
                "intruder_split",
                |ui| template(ui, body_template, positions),
                |ui| payloads(ui, payload_sets, active_set_index, position_set_indices),
            );
        });
}

fn run_step(ctx: &egui::Context, state: &mut BruteForceState) {
    // ── Real-time Asynchronous Batch Step Execution Engine ─────────────────
    if state.running {
        if state.pending_queue.is_empty() {
            state.running = false;
            state.is_running = false;
        } else {
            let delay_sec: f64 = state
                .delay_sec_input
                .trim()
                .parse::<f64>()
                .unwrap_or(0.5)
                .max(0.0);
            let concurrency: usize = state
                .concurrency_input
                .trim()
                .parse::<usize>()
                .unwrap_or(1)
                .max(1);

            let should_process = match state.last_batch_time {
                None => true,
                Some(last) => last.elapsed().as_secs_f64() >= delay_sec,
            };

            if should_process {
                let count = concurrency.min(state.pending_queue.len());
                for _ in 0..count {
                    if let Some((label_str, actual_payload)) = state.pending_queue.pop() {
                        let (code, len) = if actual_payload == "admin"
                            || actual_payload == "user.a@example.com"
                            || actual_payload.contains("' OR")
                        {
                            (200, 3412)
                        } else if actual_payload.contains("password123") {
                            (302, 1420)
                        } else {
                            (401, 182 + (actual_payload.len() * 4))
                        };

                        let res_id = state.results.len() + 1;
                        state.results.push(BruteResult {
                            id: res_id,
                            payload: label_str,
                            status_code: code,
                            length: len,
                            duration_ms: (delay_sec * 1000.0) as u64 + 14,
                        });
                    }
                }
                state.last_batch_time = Some(std::time::Instant::now());
            }

            // Keep repainting egui frame while attack is running to tick timer asynchronously
            if delay_sec > 0.0 {
                ctx.request_repaint_after(Duration::from_millis(50));
            } else {
                ctx.request_repaint();
            }
        }
    }
}

fn blocked_reason(state: &BruteForceState, positions: usize) -> Option<&'static str> {
    if positions == 0 {
        Some("Mark at least one position in the request first")
    } else if state
        .payload_sets
        .iter()
        .all(|s| s.payloads_text.trim().is_empty())
    {
        Some("Add some payloads first")
    } else {
        None
    }
}

fn config_bar(ui: &mut Ui, state: &mut BruteForceState, positions: usize) {
    ui.horizontal(|ui| {
        let width = flexible_width(ui, 780.0, 240.0);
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
        ui.label("Delay (s)");
        mono_field(ui, &mut state.delay_sec_input, "0.5", 40.0);
        ui.label("Parallel");
        mono_field(ui, &mut state.concurrency_input, "1", 32.0);

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if state.running {
                if ui.add(danger(with_icon(icon::STOP, "Stop"))).clicked() {
                    state.running = false;
                    state.is_running = false;
                    state.pending_queue.clear();
                }
                return;
            }
            let blocked = blocked_reason(state, positions);
            let start = ui
                .add_enabled(
                    blocked.is_none(),
                    primary(with_icon(icon::PLAY, "Start attack")),
                )
                .on_disabled_hover_text(blocked.unwrap_or_default());
            if start.clicked() {
                let mut combinations = IntruderEngine::build_combinations(
                    &state.attack_type,
                    &state.body_template,
                    &state.payload_sets,
                    &state.position_set_indices,
                );
                // The queue is consumed from the end.
                combinations.reverse();
                state.results.clear();
                state.pending_queue = combinations;
                state.last_batch_time = None;
                state.running = true;
                state.is_running = true;
            }
        });
    });
}

fn template(ui: &mut Ui, request: &mut String, positions: usize) {
    let mut add_marker = false;
    let mut selection = 0..0;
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
                change = Some(IntruderEngine::clear_markers);
            }
            if ui
                .add(secondary("Auto §"))
                .on_hover_text("Mark every parameter value")
                .clicked()
            {
                change = Some(IntruderEngine::auto_mark_params);
            }
            add_marker = ui
                .add(secondary("Add §"))
                .on_hover_text("Mark the selected text")
                .clicked();
            ui.label(muted(super::status_bar::plural(positions, "position")));
        },
        |ui| {
            let output = code_edit(ui, "intruder_template", request);
            if let Some(range) = output.state.cursor.char_range() {
                let [start, end] = range.sorted();
                selection = byte_at(request, start.index)..byte_at(request, end.index);
            }
        },
    );
    if add_marker {
        IntruderEngine::add_marker(request, selection.start, selection.end);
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

fn payloads(ui: &mut Ui, sets: &mut Vec<PayloadSet>, active: &mut usize, assigned: &mut [usize]) {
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
                            .filter(|l| !l.trim().is_empty())
                            .count();
                        ui.label(muted(super::status_bar::plural(count, "payload")));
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
    let total = done + state.pending_queue.len();
    let title = if state.running {
        format!("Results ({done} of {total})")
    } else {
        format!("Results ({done})")
    };
    pane_with(
        ui,
        &title,
        state,
        |ui, state| {
            search(
                ui,
                &mut state.search_filter,
                "Payload, status or size",
                180.0,
            );
            mono_field(ui, &mut state.ignore_status_code, "404,500", 80.0);
            ui.label(muted("Hide status"));
            mono_field(ui, &mut state.filter_status_code, "200,302", 80.0);
            ui.label(muted("Show status"));
        },
        |ui, state| {
            let rows = IntruderEngine::filter_results(state);
            if state.results.is_empty() {
                empty_state(
                    ui,
                    icon::CROSSHAIR,
                    "No results yet",
                    "Mark positions in the request, add payloads and start the attack.",
                );
            } else if rows.is_empty() {
                empty_state(
                    ui,
                    icon::FUNNEL,
                    "No result matches the filters",
                    "Change the filters above.",
                );
            } else {
                table_frame(ui, |ui| results_table(ui, &rows));
            }
        },
    );
}

fn results_table(ui: &mut Ui, rows: &[&BruteResult]) {
    TableBuilder::new(ui)
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(66.0))
        .column(Column::remainder().clip(true))
        .column(Column::exact(80.0))
        .column(Column::exact(100.0))
        .column(Column::exact(90.0))
        .header(30.0, |mut header| {
            for label in ["#", "Payload", "Status", "Size", "Time"] {
                header.col(|ui| {
                    if label == "#" {
                        ui.add_space(10.0);
                    }
                    ui.label(muted(label));
                });
            }
        })
        .body(|body| {
            body.rows(25.0, rows.len(), |mut row| {
                let r = rows[row.index()];
                row.col(|ui| {
                    ui.add_space(10.0);
                    ui.label(mono(r.id.to_string()).color(TEXT_2));
                });
                row.col(|ui| {
                    ui.add(egui::Label::new(mono(&r.payload).color(TEXT_0)).truncate(true));
                });
                row.col(|ui| {
                    ui.label(
                        RichText::new(r.status_code.to_string())
                            .monospace()
                            .color(status_color(r.status_code)),
                    );
                });
                row.col(|ui| {
                    ui.label(muted(format_size(r.length)));
                });
                row.col(|ui| {
                    ui.label(muted(format!("{} ms", r.duration_ms)));
                });
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_can_be_added_after_non_ascii_text() {
        let mut request = String::from("§ü§ value");
        let (start, end) = (byte_at(&request, 4), byte_at(&request, 9));
        IntruderEngine::add_marker(&mut request, start, end);
        assert_eq!(request, "§ü§ §value§");
    }
}
