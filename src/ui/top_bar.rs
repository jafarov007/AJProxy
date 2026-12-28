use egui::{Align, Layout, Ui};

use super::widgets::*;
use crate::browser::{self, Proxy, START_PAGE};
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
    let proxy = Proxy::new(&listener.bind_address, listener.bind_port);
    let ctx = ctx.clone();
    toast(&ctx, "Starting the browser");
    std::thread::spawn(move || {
        match browser::open(&proxy, START_PAGE) {
            Ok(message) => toast(&ctx, message),
            Err(error) => toast_error(&ctx, format!("Could not start a browser: {error}")),
        }
        ctx.request_repaint();
    });
}
