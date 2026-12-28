use std::sync::Arc;

use egui::{Align, Layout, RichText, ScrollArea, Sense, Ui};
use egui_extras::{Column, TableBuilder};

use super::widgets::*;
use crate::extensions::{self, Extension, Finding};
use crate::theme::*;

#[derive(Clone, Copy, Default, PartialEq)]
enum View {
    #[default]
    Installed,
    Findings,
    Log,
}

pub struct ExtensionsState {
    list: Vec<Arc<Extension>>,
    view: View,
    selected: Option<String>,
    /// The source of the selected extension while it is edited.
    draft: String,
}

impl ExtensionsState {
    pub fn new(enabled: &[String]) -> Self {
        let mut state = Self {
            list: Vec::new(),
            view: View::default(),
            selected: None,
            draft: String::new(),
        };
        state.reload(enabled);
        state
    }

    fn reload(&mut self, enabled: &[String]) {
        self.list = extensions::load();
        extensions::set_active(&self.list, enabled);
        let selected = self
            .selected
            .take()
            .or(self.list.first().map(|e| e.id.clone()));
        self.select(selected);
    }

    fn select(&mut self, id: Option<String>) {
        let found = self.list.iter().find(|e| Some(&e.id) == id.as_ref());
        self.draft = found.map(|e| e.source.clone()).unwrap_or_default();
        self.selected = found.map(|e| e.id.clone());
    }
}

/// Returns the request that the user wants to see.
pub fn render(ui: &mut Ui, state: &mut ExtensionsState, enabled: &mut Vec<String>) -> Option<u32> {
    let mut show_request = None;
    let findings = extensions::output().findings.len();
    ui.horizontal(|ui| {
        segmented(
            ui,
            &mut state.view,
            &[
                (View::Installed, "Installed"),
                (View::Findings, &format!("Findings ({findings})")),
                (View::Log, "Log"),
            ],
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match state.view {
                View::Installed => toolbar(ui, state, enabled),
                View::Findings => {
                    if ui.add(secondary(with_icon(icon::TRASH, "Clear"))).clicked() {
                        extensions::output().findings.clear();
                    }
                }
                View::Log => {
                    if ui.add(secondary(with_icon(icon::TRASH, "Clear"))).clicked() {
                        extensions::output().log.clear();
                    }
                }
            }
        });
    });
    ui.add_space(6.0);
    match state.view {
        View::Installed => installed(ui, state, enabled),
        View::Findings => show_request = findings_table(ui),
        View::Log => log(ui),
    }
    show_request
}

fn toolbar(ui: &mut Ui, state: &mut ExtensionsState, enabled: &[String]) {
    if ui
        .add(primary(with_icon(icon::PLUS, "New extension")))
        .clicked()
    {
        match extensions::create("extension", None) {
            Ok(id) => {
                state.selected = Some(id);
                state.reload(enabled);
            }
            Err(error) => toast_error(ui.ctx(), format!("Could not create a file: {error}")),
        }
    }
    let reload = ui.add(secondary(with_icon(icon::ARROW_CLOCKWISE, "Reload")));
    if reload.on_hover_text("Read the files again").clicked() {
        state.reload(enabled);
        toast(ui.ctx(), "Extensions reloaded");
    }
    ui.label(muted(extensions::dir().to_string_lossy()));
}

fn installed(ui: &mut Ui, state: &mut ExtensionsState, enabled: &mut Vec<String>) {
    let mut selected = None;
    let mut copied = None;
    let (list, current, draft) = (&state.list, &state.selected, &mut state.draft);
    let mut change = None;
    let mut reload = false;
    split(
        ui,
        "extensions_split",
        |ui| {
            pane(
                ui,
                "Extensions",
                |_| {},
                |ui| {
                    ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for extension in list {
                                let is_current = current.as_ref() == Some(&extension.id);
                                if row(ui, extension, is_current, enabled, &mut change) {
                                    selected = Some(extension.id.clone());
                                }
                            }
                        });
                },
            );
        },
        |ui| {
            let Some(extension) = list.iter().find(|e| current.as_ref() == Some(&e.id)) else {
                return;
            };
            reload = editor(ui, extension, draft, &mut copied);
        },
    );
    if let Some((id, on)) = change {
        enabled.retain(|other| *other != id);
        if on {
            enabled.push(id);
        }
        extensions::set_active(&state.list, enabled);
    }
    if reload {
        if copied.is_some() {
            state.selected = copied;
        }
        state.reload(enabled);
    } else if selected.is_some() {
        state.select(selected);
    }
}

/// Returns whether the row was clicked.
fn row(
    ui: &mut Ui,
    extension: &Extension,
    is_current: bool,
    enabled: &[String],
    change: &mut Option<(String, bool)>,
) -> bool {
    let fill = if is_current { ROW_SELECTED } else { BG_SURFACE };
    let frame = egui::Frame::none()
        .fill(fill)
        .rounding(6.0)
        .inner_margin(10.0);
    let row = frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(strong(&extension.name));
            if extension.hooks.request || extension.hooks.response {
                badge(ui, "Changes traffic", ACCENT_AMBER);
            } else if extension.hooks.captured {
                badge(ui, "Watches", ACCENT_BLUE);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let mut on = enabled.contains(&extension.id);
                ui.add_enabled_ui(extension.error().is_none(), |ui| {
                    if switch(ui, &mut on, "", ACCENT_BLUE_FILL)
                        .on_hover_text("Enabled")
                        .changed()
                    {
                        *change = Some((extension.id.clone(), on));
                    }
                });
            });
        });
        let running_error = extensions::output().errors.get(&extension.id).cloned();
        match extension.error().map(str::to_string).or(running_error) {
            Some(error) => ui.label(RichText::new(error).color(ACCENT_RED)),
            None => ui.label(RichText::new(&extension.description).color(TEXT_1)),
        };
    });
    // The switch lies on top and keeps its own clicks.
    let area = row.response.rect;
    let pointer = ui.input(|i| {
        i.pointer
            .interact_pos()
            .filter(|_| i.pointer.primary_clicked())
    });
    ui.interact(area, ui.id().with(&extension.id), Sense::hover());
    pointer.is_some_and(|at| area.contains(at) && ui.clip_rect().contains(at) && change.is_none())
}

/// Returns whether the files changed. The id of a new copy is put into `copied`.
fn editor(
    ui: &mut Ui,
    extension: &Extension,
    draft: &mut String,
    copied: &mut Option<String>,
) -> bool {
    let mut has_changed = false;
    let about = [&extension.version, &extension.author]
        .into_iter()
        .filter(|text| !text.is_empty())
        .cloned()
        .collect::<Vec<_>>()
        .join(" by ");
    pane_with(
        ui,
        &extension.name,
        draft,
        |ui, draft| {
            let ctx = ui.ctx().clone();
            if extension.is_built_in {
                let button = ui.add(secondary(with_icon(icon::COPY, "Edit a copy")));
                if button
                    .on_hover_text("Included extensions cannot be changed")
                    .clicked()
                {
                    match extensions::create(&extension.id, Some(&extension.source)) {
                        Ok(id) => {
                            *copied = Some(id);
                            has_changed = true;
                        }
                        Err(error) => toast_error(&ctx, format!("Could not copy it: {error}")),
                    }
                }
            } else {
                let is_edited = *draft != extension.source;
                let save = ui.add_enabled(is_edited, primary(with_icon(icon::FLOPPY_DISK, "Save")));
                if save.clicked() {
                    match extensions::save(&extension.id, draft) {
                        Ok(()) => has_changed = true,
                        Err(error) => toast_error(&ctx, format!("Could not save it: {error}")),
                    }
                }
            }
            ui.label(muted(&about));
        },
        |ui, draft| {
            if extension.is_built_in {
                plain_edit(ui, "extension_source", &mut draft.as_str());
            } else {
                plain_edit(ui, "extension_source", draft);
            }
        },
    );
    has_changed
}

fn severity_color(severity: &str) -> egui::Color32 {
    match severity {
        "high" => ACCENT_RED,
        "medium" => ACCENT_ORANGE,
        "low" => ACCENT_AMBER,
        _ => ACCENT_BLUE,
    }
}

fn findings_table(ui: &mut Ui) -> Option<u32> {
    let findings: Vec<Finding> = {
        let mut findings = extensions::output().findings.clone();
        let order = ["high", "medium", "low", "info"];
        findings.sort_by_key(|f| order.iter().position(|s| *s == f.severity));
        findings
    };
    if findings.is_empty() {
        surface().show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            empty_state(
                ui,
                icon::PUZZLE_PIECE,
                "No findings",
                "Enabled extensions list here what they find in new traffic.",
            );
        });
        return None;
    }
    let mut clicked = None;
    table_frame(ui, |ui| {
        TableBuilder::new(ui)
            .striped(false)
            .sense(Sense::click())
            .cell_layout(Layout::left_to_right(Align::Center))
            .column(Column::exact(76.0))
            .column(Column::initial(240.0).resizable(true).clip(true))
            .column(Column::initial(330.0).resizable(true).clip(true))
            .column(Column::initial(170.0).resizable(true).clip(true))
            .column(Column::exact(60.0))
            .column(Column::remainder().clip(true))
            .header(26.0, |mut header| {
                for title in ["Severity", "Finding", "Detail", "Host", "Seen", "Extension"] {
                    header.col(|ui| {
                        ui.label(muted(title));
                    });
                }
            })
            .body(|body| {
                body.rows(28.0, findings.len(), |mut row| {
                    let finding = &findings[row.index()];
                    row.col(|ui| {
                        badge(ui, &finding.severity, severity_color(&finding.severity));
                    });
                    row.col(|ui| {
                        ui.label(strong(&finding.title));
                    });
                    row.col(|ui| {
                        ui.label(&finding.detail);
                    });
                    row.col(|ui| {
                        ui.label(&finding.host);
                    });
                    row.col(|ui| {
                        ui.label(muted(finding.count.to_string()));
                    });
                    row.col(|ui| {
                        ui.label(muted(&finding.extension));
                    });
                    let row = row.response();
                    if row.on_hover_text(format!("Show {}", finding.url)).clicked() {
                        clicked = Some(finding.entry_id);
                    }
                });
            });
    });
    clicked
}

fn log(ui: &mut Ui) {
    let text = extensions::output()
        .log
        .iter()
        .map(|(extension, text)| format!("[{extension}] {text}\n"))
        .collect::<String>();
    pane(
        ui,
        "Log",
        |_| {},
        |ui| {
            if text.is_empty() {
                empty_state(
                    ui,
                    icon::PUZZLE_PIECE,
                    "Nothing yet",
                    "Texts of log() appear here.",
                );
            } else {
                plain_edit(ui, "extension_log", &mut text.as_str());
            }
        },
    );
}
