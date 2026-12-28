use egui::{Label, Margin, RichText, Rounding, ScrollArea, Sense, Ui, Vec2};

use super::{direction, direction_label, opcode_name};
use crate::models::*;
use crate::proxy::store::{
    set_ws_intercept_enabled, PendingWsFrame, WsDecision, PENDING_WS_FRAMES,
};
use crate::proxy::websocket::protocol::WsRawFrame;
use crate::theme::*;
use crate::ui::widgets::*;

/// Takes the frames picked by `which` out of the queue and answers each one.
fn resolve(
    which: impl Fn(&PendingWsFrame) -> bool,
    answer: impl Fn(&PendingWsFrame) -> WsDecision,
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

/// The user's changes to a held message, if there are any.
fn edited(state: &WsInterceptState, original: &WsRawFrame) -> Option<(u8, Vec<u8>)> {
    let opcode = original.to_opcode();
    let is_unchanged = state.edited_opcode == opcode
        && state.edited_payload == opcode.payload_text(&original.payload);
    (!is_unchanged).then(|| {
        let payload = state.edited_opcode.payload_bytes(&state.edited_payload);
        (state.edited_opcode.code(), payload)
    })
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
                resolve(|_| true, |_| WsDecision::Forward(None));
            }
        }
        if !pending.is_empty() {
            ui.label(RichText::new(format!("{} held", pending.len())).color(ACCENT_ORANGE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(danger("Drop all")).clicked() {
                    resolve(|_| true, |_| WsDecision::Drop);
                }
                if ui
                    .add(secondary(with_icon(icon::FAST_FORWARD, "Forward all")))
                    .clicked()
                {
                    resolve(|_| true, |_| WsDecision::Forward(None));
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
    state.edited_opcode = item.frame.to_opcode();
    state.edited_payload = state.edited_opcode.payload_text(&item.frame.payload);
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
                        let start = &item.frame.payload[..item.frame.payload.len().min(200)];
                        let preview = item.frame.to_opcode().payload_text(start);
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
                    |p| WsDecision::Forward(edited(state, &p.frame)),
                );
            }
            if ui.add(danger(with_icon(icon::X, "Drop"))).clicked() {
                resolve(|p| p.id == item.id, |_| WsDecision::Drop);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_changed_messages_are_replaced() {
        let frame = WsRawFrame {
            fin: true,
            reserved: 0,
            opcode_u8: 2,
            mask_key: None,
            payload: vec![0, 255],
        };
        let mut state = WsInterceptState {
            edited_opcode: WsOpcode::Binary,
            edited_payload: "00 FF".into(),
            ..Default::default()
        };
        assert_eq!(edited(&state, &frame), None);
        state.edited_payload = "00 FE".into();
        assert_eq!(edited(&state, &frame), Some((2, vec![0, 254])));
    }
}
