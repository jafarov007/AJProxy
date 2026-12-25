use egui::{Align, Layout, RichText, Ui};

use super::widgets::*;
use crate::capture::Snapshot;
use crate::models::{AppSettings, HttpEntry};
use crate::proxy::listener::{state, State};
use crate::theme::*;

pub fn render(
    ui: &mut Ui,
    settings: &AppSettings,
    history: &Snapshot<HttpEntry>,
    visible: usize,
    paused: usize,
    open_sockets: usize,
) {
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let addresses = |wanted: fn(&State) -> bool| {
            let mut found = settings.listeners.iter().filter(|l| wanted(&state(l)));
            let first = found.next()?.address();
            Some(match found.count() {
                0 => first,
                more => format!("{first} and {more} more"),
            })
        };
        if let Some(running) = addresses(|s| *s == State::Running) {
            dot(ui, ACCENT_GREEN);
            ui.label(muted(format!("Listening on {running}")).color(TEXT_1));
        }
        if let Some(failed) = addresses(|s| matches!(s, State::Failed(_))) {
            dot(ui, ACCENT_RED);
            ui.label(muted(format!("Not listening on {failed}")).color(ACCENT_RED));
        }
        if settings.main_listener().is_none() {
            dot(ui, ACCENT_RED);
            ui.label(muted("No proxy listener is enabled").color(ACCENT_RED));
        }

        ui.add_space(12.0);
        let total = history.entries.len();
        ui.label(muted(plural(total, "request")));
        if history.dropped > 0 {
            ui.label(muted(format!("({} older removed)", history.dropped)))
                .on_hover_text("The oldest requests are removed to limit the memory use.");
        }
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
    settings
        .listeners
        .iter()
        .any(|listener| state(listener) == State::Running)
}

pub fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}
