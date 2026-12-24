use egui::{Label, Margin, RichText, Rounding, ScrollArea, Sense, Ui, Vec2};

use super::{direction, direction_label, opcode_name};
use crate::models::*;
use crate::proxy::store::{set_ws_intercept_enabled, PendingWsFrame, PENDING_WS_FRAMES};
use crate::proxy::websocket::protocol::WsRawFrame;
use crate::theme::*;
use crate::ui::widgets::*;

fn build_raw_frame(
    opcode: &WsOpcode,
    payload_text: &str,
    _raw_bytes: &[u8],
    fallback_opcode_u8: u8,
) -> WsRawFrame {
    let opcode_u8 = match opcode {
        WsOpcode::Text => 0x1,
        WsOpcode::Binary => 0x2,
        WsOpcode::Close => 0x8,
        WsOpcode::Ping => 0x9,
        WsOpcode::Pong => 0xA,
        WsOpcode::Continuation => 0x0,
        WsOpcode::Unknown(_) => fallback_opcode_u8,
    };

    let payload = match opcode {
        WsOpcode::Binary => {
            let clean_hex: String = payload_text
                .chars()
                .filter(|c| c.is_ascii_hexdigit())
                .collect();
            if clean_hex.len() % 2 == 0 && !clean_hex.is_empty() {
                (0..clean_hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&clean_hex[i..i + 2], 16).unwrap_or(0))
                    .collect()
            } else {
                payload_text.as_bytes().to_vec()
            }
        }
        _ => payload_text.as_bytes().to_vec(),
    };

    WsRawFrame {
        fin: true,
        opcode_u8,
        masked: false,
        mask_key: None,
        payload,
    }
}

fn original_frame(pending: &PendingWsFrame) -> WsRawFrame {
    build_raw_frame(
        &pending.opcode,
        &pending.payload,
        &pending.payload_bytes,
        pending.raw_opcode_u8,
    )
}

/// Takes the frames picked by `which` out of the queue and answers each one.
/// A `None` answer drops the frame.
fn resolve(
    which: impl Fn(&PendingWsFrame) -> bool,
    answer: impl Fn(&PendingWsFrame) -> Option<WsRawFrame>,
) {
    let Ok(mut queue) = PENDING_WS_FRAMES.lock() else {
        return;
    };
    queue.retain(|pending| {
        if !which(pending) {
            return true;
        }
        if let Some(sender) = pending.responder.lock().ok().and_then(|mut r| r.take()) {
            let _ = sender.send(answer(pending));
        }
        false
    });
}

/// Returns a tab to open when a frame is sent to the repeater.
pub fn render(
    ui: &mut Ui,
    state: &mut WsInterceptState,
    connections: &[WsConnection],
) -> Option<WsRepeaterTab> {
    let pending: Vec<PendingWsFrame> = PENDING_WS_FRAMES
        .lock()
        .map(|queue| queue.clone())
        .unwrap_or_default();

    ui.horizontal(|ui| {
        let label = if state.enabled {
            "Holding frames"
        } else {
            "Hold frames"
        };
        if switch(ui, &mut state.enabled, label, ACCENT_ORANGE).changed() {
            set_ws_intercept_enabled(state.enabled);
            if !state.enabled {
                resolve(|_| true, |p| Some(original_frame(p)));
            }
        }
        if !pending.is_empty() {
            ui.label(RichText::new(format!("{} held", pending.len())).color(ACCENT_ORANGE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(danger("Drop all")).clicked() {
                    resolve(|_| true, |_| None);
                }
                if ui
                    .add(secondary(with_icon(icon::FAST_FORWARD, "Forward all")))
                    .clicked()
                {
                    resolve(|_| true, |p| Some(original_frame(p)));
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
                    "Waiting for the next frame",
                    "It will be held here so you can edit, forward or drop it.",
                );
            } else {
                empty_state(
                    ui,
                    icon::HAND_PALM,
                    "Frames pass straight through",
                    "Turn on Hold frames to edit messages in both directions.",
                );
            }
        });
        return None;
    }

    if !pending
        .iter()
        .any(|p| Some(p.id) == state.selected_frame_id)
    {
        select(state, &pending[0]);
    }
    egui::SidePanel::left("ws_intercept_queue")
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

    let mut to_repeater = None;
    egui::CentralPanel::default()
        .frame(egui::Frame::none())
        .show_inside(ui, |ui| {
            if let Some(item) = pending
                .iter()
                .find(|p| Some(p.id) == state.selected_frame_id)
            {
                to_repeater = editor(ui, state, item, connections);
            }
        });
    to_repeater
}

fn select(state: &mut WsInterceptState, item: &PendingWsFrame) {
    state.selected_frame_id = Some(item.id);
    state.edited_payload = item.payload.clone();
    state.edited_opcode = item.opcode.clone();
}

fn queue(ui: &mut Ui, pending: &[PendingWsFrame], state: &mut WsInterceptState) {
    ScrollArea::vertical()
        .id_source("ws_queue")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::none()
                .inner_margin(Margin::same(6.0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for item in pending {
                        let (rect, response) = ui.allocate_exact_size(
                            Vec2::new(ui.available_width(), 30.0),
                            Sense::click(),
                        );
                        let is_selected = state.selected_frame_id == Some(item.id);
                        if is_selected || response.hovered() {
                            let fill = if is_selected { ROW_SELECTED } else { BG_RAISED };
                            ui.painter().rect_filled(rect, Rounding::same(RADIUS), fill);
                        }
                        let mut row = ui.child_ui(
                            rect.shrink2(Vec2::new(8.0, 0.0)),
                            egui::Layout::left_to_right(egui::Align::Center),
                        );
                        direction_label(&mut row, &item.direction);
                        row.label(muted(format!("#{}", item.connection_id)));
                        let preview: String = item.payload.chars().take(200).collect();
                        row.add(Label::new(mono(preview.replace('\n', " "))).truncate(true));
                        if response.clicked() {
                            select(state, item);
                        }
                    }
                });
        });
}

fn editor(
    ui: &mut Ui,
    state: &mut WsInterceptState,
    item: &PendingWsFrame,
    connections: &[WsConnection],
) -> Option<WsRepeaterTab> {
    let mut to_repeater = None;
    let (_, _, title) = direction(&item.direction);
    pane_with(
        ui,
        title,
        state,
        |ui, state| {
            if ui.add(primary(with_icon(icon::PLAY, "Forward"))).clicked() {
                resolve(
                    |p| p.id == item.id,
                    |p| {
                        Some(build_raw_frame(
                            &state.edited_opcode,
                            &state.edited_payload,
                            &p.payload_bytes,
                            p.raw_opcode_u8,
                        ))
                    },
                );
            }
            if ui.add(danger(with_icon(icon::X, "Drop"))).clicked() {
                resolve(|p| p.id == item.id, |_| None);
            }
            if icon_button(ui, icon::REPEAT, "Send to Repeater").clicked() {
                to_repeater = connections
                    .iter()
                    .find(|c| c.id == item.connection_id)
                    .map(|c| {
                        WsRepeaterTab::new(
                            c.url.clone(),
                            state.edited_opcode.clone(),
                            state.edited_payload.clone(),
                        )
                    });
            }
            egui::ComboBox::from_id_source("ws_edit_opcode")
                .selected_text(opcode_name(&state.edited_opcode))
                .show_ui(ui, |ui| {
                    for opcode in [
                        WsOpcode::Text,
                        WsOpcode::Binary,
                        WsOpcode::Ping,
                        WsOpcode::Pong,
                        WsOpcode::Close,
                        WsOpcode::Continuation,
                    ] {
                        let name = opcode_name(&opcode);
                        ui.selectable_value(&mut state.edited_opcode, opcode, name);
                    }
                });
        },
        |ui, state| {
            plain_edit(ui, "ws_edit_payload", &mut state.edited_payload);
        },
    );
    to_repeater
}
