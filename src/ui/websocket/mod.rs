pub mod history;
pub mod intercept;
pub mod repeater;

use egui::{RichText, Ui};

use super::status_bar::plural;
use super::widgets::*;
use crate::models::*;
use crate::proxy::store;
use crate::theme::*;

#[allow(clippy::too_many_arguments)]
pub fn render(
    ui: &mut Ui,
    sub_tab: &mut WsSubTab,
    history_state: &mut WsHistoryState,
    intercept_state: &mut WsInterceptState,
    repeater_tabs: &mut Vec<WsRepeaterTab>,
    active_repeater_tab: &mut usize,
    connections: &[WsConnection],
    frames: &crate::capture::Snapshot<WsFrameEntry>,
) {
    ui.horizontal(|ui| {
        segmented(
            ui,
            sub_tab,
            &[
                (WsSubTab::History, "History"),
                (WsSubTab::Intercept, "Intercept"),
                (WsSubTab::Repeater, "Repeater"),
            ],
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            scope_menu(ui);
            let mut capture = store::is_ws_proxy_enabled();
            if switch(ui, &mut capture, "Capture WebSockets", ACCENT_BLUE_FILL).changed() {
                store::set_ws_proxy_enabled(capture);
            }
        });
    });
    ui.add_space(2.0);

    let to_repeater = match sub_tab {
        WsSubTab::History => history::render(ui, history_state, connections, frames),
        WsSubTab::Intercept => intercept::render(ui, intercept_state, connections),
        WsSubTab::Repeater => {
            repeater::render(ui, repeater_tabs, active_repeater_tab);
            None
        }
    };
    if let Some(tab) = to_repeater {
        repeater_tabs.push(tab);
        *active_repeater_tab = repeater_tabs.len() - 1;
        *sub_tab = WsSubTab::Repeater;
    }
}

fn scope_menu(ui: &mut Ui) {
    let Ok(mut hosts) = store::WS_SCOPE_HOSTS.lock() else {
        return;
    };
    let title = match hosts.len() {
        0 => format!("All hosts  {}", icon::CARET_DOWN),
        n => format!("{}  {}", plural(n, "host"), icon::CARET_DOWN),
    };
    ui.menu_button(title, |ui| {
        ui.set_min_width(250.0);
        ui.label(muted("Only hold frames from hosts that contain:"));
        let input_id = ui.id().with("ws_scope_input");
        let mut input: String = ui.data_mut(|d| d.get_temp(input_id)).unwrap_or_default();
        ui.horizontal(|ui| {
            let response = field(ui, &mut input, "example.com", 170.0);
            let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add(secondary("Add")).clicked() || entered {
                let host = input.trim().to_lowercase();
                if !host.is_empty() && !hosts.contains(&host) {
                    hosts.push(host);
                }
                input.clear();
            }
        });
        ui.data_mut(|d| d.insert_temp(input_id, input));
        hosts.retain(|host| !chip(ui, host));
    });
}

/// Direction arrow with its colour and a spoken name.
pub fn direction(direction: &WsDirection) -> (&'static str, egui::Color32, &'static str) {
    match direction {
        WsDirection::ClientToServer => (icon::ARROW_UP, ACCENT_BLUE, "Client to server"),
        WsDirection::ServerToClient => (icon::ARROW_DOWN, ACCENT_GREEN, "Server to client"),
    }
}

pub fn direction_label(ui: &mut Ui, value: &WsDirection) {
    let (glyph, color, name) = direction(value);
    ui.label(RichText::new(glyph).size(14.0).color(color))
        .on_hover_text(name);
}

pub fn opcode_color(opcode: &WsOpcode) -> egui::Color32 {
    match opcode {
        WsOpcode::Text => TEXT_1,
        WsOpcode::Binary => ACCENT_VIOLET,
        WsOpcode::Close => ACCENT_RED,
        WsOpcode::Ping | WsOpcode::Pong => TEXT_2,
        _ => ACCENT_AMBER,
    }
}

pub fn opcode_name(opcode: &WsOpcode) -> &'static str {
    match opcode {
        WsOpcode::Text => "Text",
        WsOpcode::Binary => "Binary",
        WsOpcode::Ping => "Ping",
        WsOpcode::Pong => "Pong",
        WsOpcode::Close => "Close",
        WsOpcode::Continuation => "Continuation",
        WsOpcode::Unknown(_) => "Unknown",
    }
}
