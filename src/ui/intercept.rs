use std::collections::HashMap;

use egui::{Margin, RichText, Rounding, ScrollArea, Sense, Ui, Vec2};

use super::widgets::*;
use crate::models::*;
use crate::net::Draft;
use crate::proxy::listener::{self, InterceptDecision, PendingIntercept};
use crate::theme::*;

type Handoff = Option<(Tool, OutgoingRequest)>;

pub fn render(ui: &mut Ui, state: &mut InterceptState, settings: &mut AppSettings) -> Handoff {
    let mut handoff = None;
    let pending = listener::get_pending_intercepts();
    if !pending
        .iter()
        .any(|p| Some(p.id) == state.selected_paused_id)
    {
        state.selected_paused_id = pending.first().map(|p| p.id);
    }
    state
        .edits
        .retain(|id, _| pending.iter().any(|p| p.id == *id));

    ui.horizontal(|ui| {
        if ui
            .add(secondary(with_icon(
                icon::SLIDERS_HORIZONTAL,
                "Rules and scope",
            )))
            .clicked()
        {
            state.show_rules_modal = true;
        }
        if !pending.is_empty() {
            ui.label(RichText::new(format!("{} held", pending.len())).color(ACCENT_ORANGE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(danger("Drop all")).clicked() {
                    for item in &pending {
                        listener::resolve_pending_intercept(item.id, InterceptDecision::Drop);
                    }
                }
                if ui
                    .add(secondary(with_icon(icon::FAST_FORWARD, "Forward all")))
                    .clicked()
                {
                    forward_all(state);
                }
            });
        }
    });
    ui.add_space(2.0);

    if pending.is_empty() {
        surface().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            if state.enabled {
                empty_state(
                    ui,
                    icon::HAND_PALM,
                    "Waiting for the next message",
                    "It will be held here until you forward or drop it.",
                );
            } else {
                empty_state(
                    ui,
                    icon::HAND_PALM,
                    "Intercept is off",
                    "Requests pass straight through. Turn the switch on to hold them here.",
                );
            }
        });
    } else {
        egui::SidePanel::left("intercept_queue")
            .resizable(true)
            .show_separator_line(false)
            .default_width(360.0)
            .width_range(240.0..=600.0)
            .frame(egui::Frame::none().inner_margin(Margin {
                right: 8.0,
                ..Margin::ZERO
            }))
            .show_inside(ui, |ui| {
                pane(ui, "Queue", |_| {}, |ui| queue(ui, &pending, state));
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::none())
            .show_inside(ui, |ui| {
                if let Some(item) = pending
                    .iter()
                    .find(|p| Some(p.id) == state.selected_paused_id)
                {
                    handoff = held_message(ui, item, &mut state.edits);
                }
            });
    }

    rules_window(ui.ctx(), state, settings);
    handoff
}

/// Releases every held message, with the edits made so far.
pub fn forward_all(state: &mut InterceptState) {
    for item in listener::get_pending_intercepts() {
        let edited = state.edits.remove(&item.id);
        listener::resolve_pending_intercept(item.id, InterceptDecision::Forward(edited));
    }
}

fn queue(ui: &mut Ui, pending: &[PendingIntercept], state: &mut InterceptState) {
    ScrollArea::vertical()
        .id_source("intercept_queue_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::none()
                .inner_margin(Margin::same(6.0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for item in pending {
                        let is_selected = state.selected_paused_id == Some(item.id);
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 46.0),
                            Sense::click(),
                        );
                        let fill = match (is_selected, response.hovered()) {
                            (true, _) => ROW_SELECTED,
                            (_, true) => BG_RAISED,
                            _ => BG_SURFACE,
                        };
                        ui.painter().rect_filled(rect, Rounding::same(RADIUS), fill);
                        let mut row = ui.child_ui(
                            rect.shrink2(Vec2::new(10.0, 5.0)),
                            egui::Layout::top_down(egui::Align::Min),
                        );
                        row.spacing_mut().item_spacing.y = 2.0;
                        row.horizontal(|ui| {
                            ui.set_height(17.0);
                            match item.response_status {
                                Some(status) => {
                                    badge(ui, &status.to_string(), status_color(status));
                                }
                                None => {
                                    ui.add(super::traffic::table::method_label(&item.method));
                                }
                            }
                            ui.add(
                                egui::Label::new(RichText::new(&item.host).color(TEXT_0))
                                    .truncate(true),
                            );
                        });
                        row.add(egui::Label::new(mono(&item.path).color(TEXT_2)).truncate(true));
                        if response.on_hover_text(&item.url).clicked() {
                            state.selected_paused_id = Some(item.id);
                        }
                    }
                });
        });
}

fn held_message(ui: &mut Ui, item: &PendingIntercept, edits: &mut HashMap<u32, Draft>) -> Handoff {
    let is_request = item.response_status.is_none();
    let mut draft = edits.get(&item.id).unwrap_or(&item.draft).clone();
    let is_edited = edits.contains_key(&item.id);
    let mut decision = None;
    let mut revert = false;
    let mut tool = None;
    pane_with(
        ui,
        if is_request {
            "Held request"
        } else {
            "Held response"
        },
        &mut draft,
        |ui, draft| {
            if ui.add(primary(with_icon(icon::PLAY, "Forward"))).clicked() {
                let edited = is_edited.then(|| draft.clone());
                decision = Some(InterceptDecision::Forward(edited));
            }
            if ui.add(danger(with_icon(icon::X, "Drop"))).clicked() {
                decision = Some(InterceptDecision::Drop);
            }
            if is_request {
                if icon_button(ui, icon::CROSSHAIR, "Send to Intruder").clicked() {
                    tool = Some(Tool::Intruder);
                }
                if icon_button(ui, icon::REPEAT, "Send to Repeater").clicked() {
                    tool = Some(Tool::Repeater);
                }
            }
            if is_edited {
                revert = icon_button(ui, icon::ARROW_COUNTER_CLOCKWISE, "Undo all edits").clicked();
                ui.label(RichText::new("Edited").color(ACCENT_ORANGE));
            }
        },
        |ui, draft| draft_edit(ui, "intercept_message", draft),
    );
    if let Some(decision) = decision {
        listener::resolve_pending_intercept(item.id, decision);
        edits.remove(&item.id);
    } else if revert || draft == item.draft {
        edits.remove(&item.id);
    } else {
        edits.insert(item.id, draft.clone());
    }
    let target = Target::from_url(&item.url)?;
    Some((tool?, OutgoingRequest { target, draft }))
}

fn rules_window(ctx: &egui::Context, state: &mut InterceptState, settings: &mut AppSettings) {
    egui::Window::new(strong("Intercept rules and scope").size(15.0))
        .open(&mut state.show_rules_modal)
        .collapsible(false)
        .resizable(false)
        .fixed_size([460.0, 240.0])
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            checkbox(ui, &mut settings.intercept_requests, "Hold requests");
            checkbox(ui, &mut settings.intercept_responses, "Hold responses");
            ui.label(muted(
                "Event streams and responses above 10 MB are never held.",
            ));
            ui.add_space(8.0);
            ui.label(strong("Never decrypt these hosts"));
            ui.label(muted(
                "Their TLS traffic is passed through untouched. Separate with commas.",
            ));
            mono_field(
                ui,
                &mut settings.passthrough_hosts,
                "*.example.com, bank.com",
                f32::INFINITY,
            );
            ui.add_space(8.0);
            ui.label(muted(
                "Match and replace rules apply to all traffic and live in Settings.",
            ));
        });
}
