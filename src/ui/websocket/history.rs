use egui::{Label, Margin, RichText, Rounding, ScrollArea, Sense, Ui, Vec2};
use egui_extras::{Column, TableBuilder};
use serde::Serialize;

use super::{direction_label, opcode_color, opcode_name};
use crate::models::*;
use crate::proxy::store;
use crate::theme::*;
use crate::ui::status_bar::plural;
use crate::ui::traffic::export::{csv_row, save};
use crate::ui::widgets::*;

/// Returns a tab to open when a frame is sent to the repeater.
pub fn render(
    ui: &mut Ui,
    state: &mut WsHistoryState,
    connections: &[WsConnection],
    frames: &[WsFrameEntry],
) -> Option<WsRepeaterTab> {
    let mut to_repeater = None;

    egui::SidePanel::left("ws_connections")
        .resizable(true)
        .show_separator_line(false)
        .default_width(280.0)
        .width_range(200.0..=440.0)
        .frame(egui::Frame::none().inner_margin(Margin {
            right: 8.0,
            ..Margin::ZERO
        }))
        .show_inside(ui, |ui| {
            pane_with(
                ui,
                "Connections",
                state,
                |ui, state| {
                    if state.selected_connection_id.is_some()
                        && ui.add(secondary("Show all")).clicked()
                    {
                        state.selected_connection_id = None;
                    }
                },
                |ui, state| connection_list(ui, state, connections),
            );
        });

    egui::CentralPanel::default()
        .frame(egui::Frame::none())
        .show_inside(ui, |ui| {
            toolbar(ui, state, connections, frames);
            ui.add_space(2.0);

            let shown: Vec<&WsFrameEntry> = frames
                .iter()
                .filter(|f| is_shown(state, connections, f))
                .collect();
            let selected = frames
                .iter()
                .find(|f| Some(f.id) == state.selected_frame_id);

            if let Some(frame) = selected {
                egui::TopBottomPanel::bottom("ws_frame_detail")
                    .resizable(true)
                    .show_separator_line(false)
                    .default_height(260.0)
                    .height_range(140.0..=(ui.available_height() - 140.0).max(150.0))
                    .frame(egui::Frame::none().inner_margin(Margin {
                        top: 8.0,
                        ..Margin::ZERO
                    }))
                    .show_inside(ui, |ui| {
                        to_repeater = frame_detail(ui, state, connections, frame);
                    });
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show_inside(ui, |ui| {
                    surface().show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        if frames.is_empty() {
                            empty_state(
                        ui,
                        icon::PLUGS_CONNECTED,
                        "No frames yet",
                        "Messages appear here once a page opens a WebSocket through the proxy.",
                    );
                        } else if shown.is_empty() {
                            empty_state(
                                ui,
                                icon::FUNNEL,
                                "No frame matches the filters",
                                "Change the search text, type or connection.",
                            );
                        } else {
                            table_frame(ui, |ui| frame_table(ui, &shown, state));
                        }
                    });
                });
        });
    to_repeater
}

fn is_shown(state: &WsHistoryState, connections: &[WsConnection], frame: &WsFrameEntry) -> bool {
    if state
        .selected_connection_id
        .is_some_and(|id| id != frame.connection_id)
    {
        return false;
    }
    let opcode_ok = match &state.filter_opcode {
        None => true,
        Some(WsOpcode::Ping) => matches!(frame.opcode, WsOpcode::Ping | WsOpcode::Pong),
        Some(opcode) => *opcode == frame.opcode,
    };
    let query = state.search_query.to_lowercase();
    opcode_ok
        && (query.is_empty()
            || frame.payload.to_lowercase().contains(&query)
            || connections
                .iter()
                .any(|c| c.id == frame.connection_id && c.url.to_lowercase().contains(&query)))
}

fn connection_list(ui: &mut Ui, state: &mut WsHistoryState, connections: &[WsConnection]) {
    if connections.is_empty() {
        empty_state(
            ui,
            icon::PLUGS_CONNECTED,
            "No connections",
            "None captured so far.",
        );
        return;
    }
    ScrollArea::vertical()
        .id_source("ws_connection_list")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::none()
                .inner_margin(Margin::same(6.0))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for connection in connections.iter().rev() {
                        connection_row(ui, state, connection);
                    }
                });
        });
}

fn connection_row(ui: &mut Ui, state: &mut WsHistoryState, connection: &WsConnection) {
    let is_selected = state.selected_connection_id == Some(connection.id);
    let is_open = connection.status.starts_with("Active");
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 48.0), Sense::click());
    if is_selected || response.hovered() {
        let fill = if is_selected { ROW_SELECTED } else { BG_RAISED };
        ui.painter().rect_filled(rect, Rounding::same(RADIUS), fill);
    }
    let mut row = ui.child_ui(
        rect.shrink2(Vec2::new(8.0, 5.0)),
        egui::Layout::right_to_left(egui::Align::Center),
    );
    let closed = is_open && icon_button(&mut row, icon::X, "Close this connection").clicked();
    row.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        ui.horizontal(|ui| {
            ui.set_height(17.0);
            dot(ui, if is_open { ACCENT_GREEN } else { TEXT_2 });
            ui.add(Label::new(RichText::new(&connection.host).color(TEXT_0)).truncate(true));
        });
        let summary = format!(
            "{}  {}",
            plural(connection.message_count, "message"),
            connection.path
        );
        ui.add(Label::new(muted(summary)).truncate(true));
    });
    let response = response.on_hover_text(format!("{}\n{}", connection.url, connection.status));
    if closed {
        store::close_ws_connection(connection.id);
    } else if response.clicked() {
        state.selected_connection_id = if is_selected {
            None
        } else {
            Some(connection.id)
        };
    }
}

fn toolbar(
    ui: &mut Ui,
    state: &mut WsHistoryState,
    connections: &[WsConnection],
    frames: &[WsFrameEntry],
) {
    ui.horizontal(|ui| {
        let width = flexible_width(ui, 540.0, 220.0);
        search(ui, &mut state.search_query, "Search messages", width);
        segmented(
            ui,
            &mut state.filter_opcode,
            &[
                (None, "All"),
                (Some(WsOpcode::Text), "Text"),
                (Some(WsOpcode::Binary), "Binary"),
                (Some(WsOpcode::Ping), "Ping/pong"),
                (Some(WsOpcode::Close), "Close"),
            ],
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(!connections.is_empty(), |ui| {
                ui.menu_button(with_icon(icon::TRASH, "Clear"), |ui| {
                    ui.label(muted("This removes all captured messages."));
                    if ui.add(danger("Clear history")).clicked() {
                        store::clear_ws_history();
                        state.selected_connection_id = None;
                        state.selected_frame_id = None;
                        ui.close_menu();
                    }
                });
                ui.menu_button(with_icon(icon::EXPORT, "Export"), |ui| {
                    export_menu(ui, connections, frames);
                });
            });
        });
    });
}

fn frame_table(ui: &mut Ui, frames: &[&WsFrameEntry], state: &mut WsHistoryState) {
    TableBuilder::new(ui)
        .sense(Sense::click())
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(60.0))
        .column(Column::exact(28.0))
        .column(Column::exact(96.0))
        .column(Column::remainder().clip(true))
        .column(Column::exact(80.0))
        .column(Column::exact(80.0))
        .header(32.0, |mut header| {
            for label in ["#", "", "Type", "Message", "Size", "Captured"] {
                header.col(|ui| {
                    if label == "#" {
                        ui.add_space(10.0);
                    }
                    ui.label(muted(label));
                });
            }
        })
        .body(|body| {
            body.rows(26.0, frames.len(), |mut row| {
                let frame = frames[frames.len() - 1 - row.index()];
                row.set_selected(state.selected_frame_id == Some(frame.id));
                row.col(|ui| {
                    ui.add_space(10.0);
                    ui.label(mono(frame.id.to_string()).color(TEXT_2));
                });
                row.col(|ui| direction_label(ui, &frame.direction));
                row.col(|ui| {
                    let color = opcode_color(&frame.opcode);
                    ui.label(
                        RichText::new(opcode_name(&frame.opcode))
                            .size(12.0)
                            .color(color),
                    );
                });
                row.col(|ui| {
                    let preview = preview(frame);
                    ui.add(Label::new(mono(preview)).truncate(true));
                });
                row.col(|ui| {
                    ui.label(muted(format_size(frame.length)));
                });
                row.col(|ui| {
                    ui.label(muted(frame.timestamp.get(..8).unwrap_or(&frame.timestamp)));
                });
                if row.response().clicked() {
                    state.selected_frame_id = Some(frame.id);
                }
            });
        });
}

fn preview(frame: &WsFrameEntry) -> String {
    if frame.opcode == WsOpcode::Binary {
        let hex: Vec<String> = frame
            .payload_bytes
            .iter()
            .take(64)
            .map(|b| format!("{b:02X}"))
            .collect();
        return hex.join(" ");
    }
    frame
        .payload
        .chars()
        .take(300)
        .map(|c| if c == '\n' { ' ' } else { c })
        .collect()
}

fn frame_detail(
    ui: &mut Ui,
    state: &mut WsHistoryState,
    connections: &[WsConnection],
    frame: &WsFrameEntry,
) -> Option<WsRepeaterTab> {
    let mut to_repeater = None;
    let content = match state.payload_view {
        PayloadView::Text => frame.payload.clone(),
        PayloadView::Hex => hex_dump(&frame.payload_bytes),
        PayloadView::Json => serde_json::from_str::<serde_json::Value>(&frame.payload)
            .and_then(|value| serde_json::to_string_pretty(&value))
            .unwrap_or_else(|_| frame.payload.clone()),
    };
    pane(
        ui,
        "Message",
        |ui| {
            if icon_button(ui, icon::X, "Close details").clicked() {
                state.selected_frame_id = None;
            }
            if ui
                .add(secondary(with_icon(icon::REPEAT, "Repeater")))
                .clicked()
            {
                if let Some(connection) = connections.iter().find(|c| c.id == frame.connection_id) {
                    to_repeater = Some(WsRepeaterTab::new(
                        connection.url.clone(),
                        frame.opcode.clone(),
                        frame.payload.clone(),
                    ));
                } else {
                    toast_error(
                        ui.ctx(),
                        "The connection of this message is no longer known",
                    );
                }
            }
            if icon_button(ui, icon::COPY, "Copy message").clicked() {
                copy(ui, content.clone(), "Message");
            }
            segmented(
                ui,
                &mut state.payload_view,
                &[
                    (PayloadView::Text, "Text"),
                    (PayloadView::Json, "JSON"),
                    (PayloadView::Hex, "Hex"),
                ],
            );
        },
        |ui| {
            plain_edit(ui, "ws_frame_content", &mut content.as_str());
        },
    );
    to_repeater
}

fn export_menu(ui: &mut Ui, connections: &[WsConnection], frames: &[WsFrameEntry]) {
    type Render = fn(&[WsConnection], &[WsFrameEntry]) -> String;
    let formats: [(&str, &str, Render); 3] = [
        ("JSON with connections", "json", to_json),
        ("CSV table", "csv", to_csv),
        ("Plain text log", "log", to_log),
    ];
    for (label, extension, render) in formats {
        if ui.button(label).clicked() {
            ui.close_menu();
            save(ui.ctx(), "ajproxy_ws_history", extension, || {
                render(connections, frames)
            });
        }
    }
}

fn to_json(connections: &[WsConnection], frames: &[WsFrameEntry]) -> String {
    #[derive(Serialize)]
    struct Export<'a> {
        connections: &'a [WsConnection],
        frames: &'a [WsFrameEntry],
    }
    serde_json::to_string_pretty(&Export {
        connections,
        frames,
    })
    .unwrap_or_default()
}

fn arrow(direction: &WsDirection) -> &'static str {
    match direction {
        WsDirection::ClientToServer => "Client->Server",
        WsDirection::ServerToClient => "Server->Client",
    }
}

fn to_csv(_: &[WsConnection], frames: &[WsFrameEntry]) -> String {
    let mut out = String::from("FrameID,Timestamp,ConnID,Direction,Opcode,Length,Payload\n");
    for f in frames {
        out += &csv_row(&[
            &f.id.to_string(),
            &f.timestamp,
            &f.connection_id.to_string(),
            arrow(&f.direction),
            f.opcode.label(),
            &f.length.to_string(),
            &f.payload,
        ]);
    }
    out
}

fn to_log(connections: &[WsConnection], frames: &[WsFrameEntry]) -> String {
    let mut out = String::new();
    for c in connections {
        out += &format!(
            "#{} {} ({}), connected at {}\n",
            c.id, c.url, c.status, c.connected_at
        );
    }
    for f in frames {
        out += &format!(
            "\n[{}] #{} {} {} {} B\n{}\n",
            f.timestamp,
            f.connection_id,
            arrow(&f.direction),
            f.opcode.label(),
            f.length,
            f.payload
        );
    }
    out
}

fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02X}")).collect();
        let text: String = chunk
            .iter()
            .map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        out += &format!("{:04X}  {:<47}  {}\n", row * 16, hex.join(" "), text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::hex_dump;

    #[test]
    fn hex_dump_aligns_short_rows() {
        let dump = hex_dump(b"0123456789abcdef\x00Z");
        let rows: Vec<&str> = dump.lines().collect();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].ends_with("0123456789abcdef"));
        assert!(rows[1].starts_with("0010  00 5A"));
        assert_eq!(rows[1].find(".Z"), rows[0].find("0123456789abcdef"));
    }
}
