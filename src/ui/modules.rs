use egui::{Margin, RichText, ScrollArea, Ui};

use super::widgets::*;
use crate::models::*;
use crate::theme::*;

pub fn render(ui: &mut Ui, modules: &mut [ModuleInfo]) {
    if modules.is_empty() {
        surface().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            empty_state(
                ui,
                icon::PUZZLE_PIECE,
                "No extensions installed",
                "Installed extensions are listed here.",
            );
        });
        return;
    }

    ScrollArea::vertical()
        .id_source("modules")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for module in modules {
                surface().inner_margin(Margin::same(14.0)).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(strong(&module.name));
                        let (label, color) = match module.category {
                            ModuleCategory::Scanner => ("Scanner", ACCENT_RED),
                            ModuleCategory::Analyzer => ("Analyzer", ACCENT_AMBER),
                            ModuleCategory::Custom => ("Custom", ACCENT_VIOLET),
                        };
                        badge(ui, label, color);
                        ui.label(muted(format!("{} by {}", module.version, module.author)));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            switch(ui, &mut module.enabled, "Enabled", ACCENT_BLUE_FILL);
                        });
                    });
                    ui.label(RichText::new(&module.description).color(TEXT_1));
                });
            }
        });
}
