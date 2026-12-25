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
                    forward_all();
                }
                if ui
                    .add(secondary(with_icon(icon::FAST_FORWARD, "Forward all")))
                    .clicked()
                {
                    pending.iter().for_each(|p| {
                        listener::resolve_pending_intercept(p.id, InterceptDecision::Forward)
                    });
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
                    "Waiting for the next request",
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
                    handoff = held_request(ui, item);
                }
            });
    }

    rules_window(ui.ctx(), state, settings);
    handoff
}

/// Releases every held request unchanged.
pub fn forward_all() {
    for item in listener::get_pending_intercepts() {
        listener::resolve_pending_intercept(item.id, InterceptDecision::Forward);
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
                            ui.add(super::traffic::table::method_label(&item.method));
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

fn held_request(ui: &mut Ui, item: &PendingIntercept) -> Handoff {
    let raw = raw_request(&item.method, &item.path, &item.headers, &item.body);
    let mut tool = None;
    pane(
        ui,
        "Held request",
        |ui| {
            if ui.add(primary(with_icon(icon::PLAY, "Forward"))).clicked() {
                listener::resolve_pending_intercept(item.id, InterceptDecision::Forward);
            }
            if ui.add(danger(with_icon(icon::X, "Drop"))).clicked() {
                listener::resolve_pending_intercept(item.id, InterceptDecision::Drop);
            }
            if icon_button(ui, icon::CROSSHAIR, "Send to Intruder").clicked() {
                tool = Some(Tool::Intruder);
            }
            if icon_button(ui, icon::REPEAT, "Send to Repeater").clicked() {
                tool = Some(Tool::Repeater);
            }
        },
        |ui| {
            code_view(ui, "intercept_request", &raw);
        },
    );
    Some((
        tool?,
        OutgoingRequest {
            target: Target::from_url(&item.url)?,
            draft: Draft::new(&item.headers, item.body.as_bytes()),
        },
    ))
}

fn rules_window(ctx: &egui::Context, state: &mut InterceptState, settings: &mut AppSettings) {
    egui::Window::new(strong("Intercept rules and scope").size(15.0))
        .open(&mut state.show_rules_modal)
        .collapsible(false)
        .resizable(false)
        .fixed_size([460.0, 240.0])
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            checkbox(ui, &mut settings.intercept_responses, "Also hold responses");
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
