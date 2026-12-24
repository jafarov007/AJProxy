use egui::{Label, Margin, RichText, ScrollArea, Ui};
use std::collections::HashMap;
use std::sync::mpsc::Sender;
use std::sync::Mutex;

use super::{direction_label, opcode_color, opcode_name};
use crate::models::*;
use crate::proxy::store;
use crate::proxy::websocket::protocol::WsRawFrame;
use crate::proxy::websocket::repeater_client::spawn_repeater_client;
use crate::theme::*;
use crate::ui::widgets::*;

// Sockets and their events, keyed by tab id. The receiver threads write to
// the queues and the UI drains them on every frame.
lazy_static::lazy_static! {
    static ref SOCKETS: Mutex<HashMap<usize, Sender<WsRawFrame>>> = Mutex::new(HashMap::new());
    static ref INCOMING: Mutex<Vec<(usize, WsFrameEntry)>> = Mutex::new(Vec::new());
    static ref DISCONNECTED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
}

fn is_connected(tab_id: usize) -> bool {
    SOCKETS
        .lock()
        .is_ok_and(|sockets| sockets.contains_key(&tab_id))
}

fn forget_socket(tab_id: usize) -> bool {
    SOCKETS
        .lock()
        .is_ok_and(|mut sockets| sockets.remove(&tab_id).is_some())
}

fn log_event(tab: &mut WsRepeaterTab, text: String, opcode: WsOpcode) {
    tab.log_messages.push(WsFrameEntry {
        id: store::next_ws_frame_id(),
        connection_id: 0,
        timestamp: chrono::Local::now().format("%H:%M:%S%.3f").to_string(),
        direction: WsDirection::ServerToClient,
        opcode,
        length: 0,
        payload: text,
        payload_bytes: vec![],
        is_final: true,
    });
}

fn drain_events(tabs: &mut [WsRepeaterTab]) {
    let incoming = INCOMING
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for (tab_id, frame) in incoming {
        if let Some(tab) = tabs.iter_mut().find(|t| t.id == tab_id) {
            tab.log_messages.push(frame);
        }
    }
    let closed = DISCONNECTED
        .lock()
        .map(|mut q| std::mem::take(&mut *q))
        .unwrap_or_default();
    for tab_id in closed {
        if forget_socket(tab_id) {
            if let Some(tab) = tabs.iter_mut().find(|t| t.id == tab_id) {
                log_event(
                    tab,
                    "The server closed the connection.".into(),
                    WsOpcode::Close,
                );
            }
        }
    }
}

fn connect(tab: &mut WsRepeaterTab) -> bool {
    let id = tab.id;
    let result = spawn_repeater_client(
        tab.target_url.clone(),
        move |frame| {
            if let Ok(mut queue) = INCOMING.lock() {
                queue.push((id, frame));
            }
        },
        move || {
            if let Ok(mut queue) = DISCONNECTED.lock() {
                queue.push(id);
            }
        },
    );
    match result {
        Ok(handle) => {
            if let Ok(mut sockets) = SOCKETS.lock() {
                sockets.insert(id, handle.tx);
            }
            log_event(
                tab,
                format!("Connected to {}", tab.target_url),
                WsOpcode::Text,
            );
            true
        }
        Err(e) => {
            log_event(tab, format!("Could not connect: {e}"), WsOpcode::Close);
            false
        }
    }
}

/// Binary payloads are typed as hex. Anything that is not hex is sent as is.
fn payload_bytes(opcode: &WsOpcode, text: &str) -> Vec<u8> {
    if *opcode == WsOpcode::Binary {
        let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        if let Ok(bytes) = hex::decode(&digits) {
            return bytes;
        }
    }
    text.as_bytes().to_vec()
}

fn send(tab: &mut WsRepeaterTab, connections: &[WsConnection]) {
    if !is_connected(tab.id) && !connect(tab) {
        return;
    }
    let bytes = payload_bytes(&tab.send_opcode, &tab.payload_input);
    let frame = WsRawFrame {
        fin: true,
        opcode_u8: match tab.send_opcode {
            WsOpcode::Binary => 0x2,
            WsOpcode::Close => 0x8,
            WsOpcode::Ping => 0x9,
            WsOpcode::Pong => 0xA,
            _ => 0x1,
        },
        masked: true,
        mask_key: Some([0x12, 0x34, 0x56, 0x78]),
        payload: bytes.clone(),
    };
    let sent = SOCKETS.lock().is_ok_and(|sockets| {
        sockets
            .get(&tab.id)
            .is_some_and(|tx| tx.send(frame).is_ok())
    });
    if !sent {
        forget_socket(tab.id);
        log_event(
            tab,
            "The connection is no longer open.".into(),
            WsOpcode::Close,
        );
        return;
    }
    let entry = WsFrameEntry {
        id: store::next_ws_frame_id(),
        connection_id: connections
            .iter()
            .find(|c| c.url == tab.target_url)
            .map_or(0, |c| c.id),
        timestamp: chrono::Local::now().format("%H:%M:%S%.3f").to_string(),
        direction: WsDirection::ClientToServer,
        opcode: tab.send_opcode.clone(),
        length: bytes.len(),
        payload: tab.payload_input.clone(),
        payload_bytes: bytes,
        is_final: true,
    };
    store::push_ws_frame(entry.clone());
    tab.log_messages.push(entry);
}

pub fn render(ui: &mut Ui, tabs: &mut Vec<WsRepeaterTab>, active: &mut usize) {
    if tabs.is_empty() {
        tabs.push(WsRepeaterTab::default());
    }
    *active = (*active).min(tabs.len() - 1);
    drain_events(tabs);

    let names: Vec<String> = tabs.iter().map(|t| t.name.clone()).collect();
    let strip = tab_strip(ui, "ws_repeater_tabs", &names, *active, |ui, i| {
        ui.horizontal(|ui| {
            ui.label("Name");
            field(ui, &mut tabs[i].name, "", 140.0);
        });
    });
    if let Some(i) = strip.select {
        *active = i;
    }
    if strip.add {
        tabs.push(WsRepeaterTab::default());
        *active = tabs.len() - 1;
    }
    if let Some(i) = strip.close {
        forget_socket(tabs.remove(i).id);
        if tabs.is_empty() {
            tabs.push(WsRepeaterTab::default());
        }
        if i < *active {
            *active -= 1;
        }
        *active = (*active).min(tabs.len() - 1);
    }
    ui.add_space(4.0);

    let connections = store::get_ws_connections();
    let tab = &mut tabs[*active];
    target_bar(ui, tab, &connections);
    ui.add_space(2.0);

    let mut clear_log = false;
    let WsRepeaterTab {
        payload_input,
        send_opcode,
        log_messages,
        ..
    } = &mut *tab;
    split(
        ui,
        "ws_repeater_split",
        |ui| {
            pane(
                ui,
                "Message",
                |ui| {
                    segmented(
                        ui,
                        send_opcode,
                        &[
                            (WsOpcode::Text, "Text"),
                            (WsOpcode::Binary, "Binary"),
                            (WsOpcode::Ping, "Ping"),
                            (WsOpcode::Pong, "Pong"),
                        ],
                    );
                },
                |ui| {
                    plain_edit(ui, "ws_repeater_payload", payload_input);
                },
            );
        },
        |ui| {
            pane(
                ui,
                "Conversation",
                |ui| {
                    clear_log = icon_button(ui, icon::ERASER, "Clear conversation").clicked();
                },
                |ui| conversation(ui, log_messages),
            );
        },
    );
    if clear_log {
        tab.log_messages.clear();
    }
}

fn target_bar(ui: &mut Ui, tab: &mut WsRepeaterTab, connections: &[WsConnection]) {
    let online = is_connected(tab.id);
    ui.horizontal(|ui| {
        dot(ui, if online { ACCENT_GREEN } else { TEXT_2 });
        ui.add_enabled_ui(!online, |ui| {
            mono_field(ui, &mut tab.target_url, "wss://example.com/socket", 420.0);
        });
        ui.add_enabled_ui(!online && !connections.is_empty(), |ui| {
            ui.menu_button(format!("Captured  {}", icon::CARET_DOWN), |ui| {
                for connection in connections.iter().rev().take(20) {
                    let url = websocket_url(&connection.url);
                    if ui.button(&url).clicked() {
                        tab.target_url = url;
                        ui.close_menu();
                    }
                }
            });
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let ready = !tab.target_url.trim().is_empty();
            let button = primary(with_icon(icon::PAPER_PLANE_RIGHT, "Send"));
            let shortcut =
                ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
            if ui
                .add_enabled(ready, button)
                .on_hover_text("Ctrl+Enter")
                .clicked()
                || (shortcut && ready)
            {
                send(tab, connections);
            }
            if online {
                if ui.add(secondary("Disconnect")).clicked() {
                    forget_socket(tab.id);
                    log_event(tab, "Disconnected.".into(), WsOpcode::Close);
                }
            } else if ui.add_enabled(ready, secondary("Connect")).clicked() {
                connect(tab);
            }
        });
    });
}

fn conversation(ui: &mut Ui, messages: &[WsFrameEntry]) {
    if messages.is_empty() {
        empty_state(
            ui,
            icon::PLUGS_CONNECTED,
            "Nothing sent yet",
            "Press Send to connect and send the message.",
        );
        return;
    }
    ScrollArea::vertical()
        .id_source("ws_conversation")
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            egui::Frame::none()
                .inner_margin(Margin::same(12.0))
                .show(ui, |ui| {
                    for frame in messages {
                        ui.horizontal(|ui| {
                            ui.set_height(18.0);
                            direction_label(ui, &frame.direction);
                            ui.label(mono(&frame.timestamp).color(TEXT_2));
                            let color = opcode_color(&frame.opcode);
                            ui.label(
                                RichText::new(opcode_name(&frame.opcode))
                                    .size(12.0)
                                    .color(color),
                            );
                        });
                        ui.add(Label::new(mono(&frame.payload).color(TEXT_0)).wrap(true));
                        ui.add_space(4.0);
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_payload_is_read_as_hex_only_when_valid() {
        assert_eq!(
            payload_bytes(&WsOpcode::Binary, "de ad BE ef"),
            [0xDE, 0xAD, 0xBE, 0xEF]
        );
        assert_eq!(payload_bytes(&WsOpcode::Binary, "hello"), b"hello");
        assert_eq!(payload_bytes(&WsOpcode::Text, "dead"), b"dead");
    }
}
