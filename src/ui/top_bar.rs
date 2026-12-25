use egui::{Align, Layout, Ui};

use super::widgets::*;
use crate::models::*;
use crate::theme::*;

pub fn render(ui: &mut Ui, tab: Tab, intercept: &mut InterceptState, settings: &AppSettings) {
    ui.horizontal_centered(|ui| {
        ui.label(strong(super::sidebar::title(tab)).size(17.0));

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let open = ui
                .add(primary(with_icon(icon::GLOBE, "Open browser")))
                .on_hover_text(format!(
                    "Start a browser that sends its traffic through 127.0.0.1:{}",
                    settings.main_listener().map_or(8080, |l| l.bind_port)
                ));
            if open.clicked() {
                open_browser(ui.ctx(), settings);
            }

            ui.add_space(8.0);
            let label = if intercept.enabled {
                "Intercept on"
            } else {
                "Intercept off"
            };
            if switch(ui, &mut intercept.enabled, label, ACCENT_ORANGE)
                .on_hover_text("Hold messages until you forward or drop it")
                .changed()
            {
                crate::proxy::listener::set_intercept_enabled(intercept.enabled);
                if !intercept.enabled {
                    super::intercept::forward_all(intercept);
                }
            }
        });
    });
}

pub fn open_browser(ctx: &egui::Context, settings: &AppSettings) {
    let Some(listener) = settings.main_listener() else {
        toast_error(ctx, "Enable a proxy listener in Settings first");
        return;
    };
    let result = crate::browser::webview::launch_embedded_browser(
        listener.bind_port,
        Some("https://jafarov007.github.io/"),
    );
    match result {
        Ok(()) => toast(ctx, "Browser started"),
        Err(e) => toast_error(ctx, format!("Could not start a browser: {e}")),
    }
}
