use egui::{Align, Layout, RichText, Ui};

use super::widgets::*;
use crate::models::AppSettings;
use crate::theme::*;

pub fn render(
    ui: &mut Ui,
    settings: &AppSettings,
    total: usize,
    visible: usize,
    paused: usize,
    open_sockets: usize,
) {
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let address = format!("{}:{}", settings.listen_address, settings.listen_port);
        if is_listening(settings) {
            dot(ui, ACCENT_GREEN);
            ui.label(muted(format!("Listening on {address}")).color(TEXT_1));
        } else {
            dot(ui, ACCENT_RED);
            ui.label(muted(format!("Not listening on {address}")).color(ACCENT_RED));
        }

        ui.add_space(12.0);
        ui.label(muted(plural(total, "request")));
        if visible < total {
            ui.label(muted(format!("({} hidden as noise)", total - visible)));
        }
        if open_sockets > 0 {
            ui.add_space(12.0);
            ui.label(muted(plural(open_sockets, "open WebSocket")));
        }
        if paused > 0 {
            ui.add_space(12.0);
            ui.label(
                RichText::new(format!("{paused} held"))
                    .size(12.0)
                    .color(ACCENT_ORANGE),
            );
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(muted(concat!("v", env!("CARGO_PKG_VERSION"))));
        });
    });
}

pub fn is_listening(settings: &AppSettings) -> bool {
    crate::proxy::listener::is_listener_running(&settings.listen_address, settings.listen_port)
}

pub fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}
