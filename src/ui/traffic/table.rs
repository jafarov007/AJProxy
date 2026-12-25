use std::sync::Arc;

use egui::{Label, RichText, Sense, Ui};
use egui_extras::{Column, TableBuilder};

use crate::models::*;
use crate::theme::*;
use crate::ui::widgets::*;

const ROW_HEIGHT: f32 = 26.0;

pub fn method_label(method: &str) -> Label {
    Label::new(
        RichText::new(method)
            .monospace()
            .color(method_color(method)),
    )
}

/// `application/json; charset=utf-8` reads better as `json`.
fn short_type(content_type: &str) -> &str {
    let mime = content_type.split(';').next().unwrap_or_default().trim();
    mime.rsplit('/').next().unwrap_or(mime)
}

pub fn render(
    ui: &mut Ui,
    entries: &[Arc<HttpEntry>],
    selected: &mut Option<u32>,
    filter: &mut FilterState,
    action: &mut TrafficAction,
) {
    let selected_before = *selected;
    let moved_by_keyboard =
        ui.input(|i| i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::ArrowUp));
    let mut table = TableBuilder::new(ui)
        .striped(false)
        .resizable(true)
        .sense(Sense::click())
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(58.0))
        .column(Column::exact(76.0))
        .column(Column::initial(170.0).at_least(100.0).clip(true))
        .column(Column::remainder().at_least(160.0).clip(true))
        .column(Column::exact(66.0))
        .column(Column::exact(96.0))
        .column(Column::exact(84.0))
        .column(Column::exact(76.0))
        .column(Column::exact(80.0));

    if moved_by_keyboard {
        if let Some(row) = selected.and_then(|id| entries.iter().position(|e| e.id == id)) {
            table = table.scroll_to_row(row, None);
        }
    }

    table
        .header(32.0, |mut header| {
            for (column, label) in [
                (SortColumn::Id, "#"),
                (SortColumn::Method, "Method"),
                (SortColumn::Host, "Host"),
                (SortColumn::Path, "Path"),
                (SortColumn::Status, "Status"),
                (SortColumn::Type, "Type"),
                (SortColumn::Size, "Size"),
                (SortColumn::Time, "Time"),
            ] {
                header.col(|ui| column_header(ui, filter, column, label));
            }
            header.col(|ui| {
                ui.label(muted("Captured"));
            });
        })
        .body(|body| {
            body.rows(ROW_HEIGHT, entries.len(), |mut row| {
                let entry = &entries[row.index()];
                row.set_selected(selected_before == Some(entry.id));
                row.col(|ui| {
                    cell(ui, mono(entry.id.to_string()).color(TEXT_2), true);
                });
                row.col(|ui| {
                    ui.add(method_label(&entry.method));
                });
                row.col(|ui| {
                    cell(ui, RichText::new(&entry.host).color(TEXT_0), false);
                });
                row.col(|ui| {
                    cell(ui, mono(&entry.path), false);
                });
                row.col(|ui| {
                    let color = status_color(entry.status_code);
                    let label = cell(ui, mono(entry.status_label()).color(color), false);
                    if !entry.error.is_empty() {
                        label.on_hover_text(&entry.error);
                    }
                });
                row.col(|ui| {
                    cell(ui, muted(short_type(&entry.content_type)), false);
                });
                row.col(|ui| {
                    cell(ui, muted(format_size(entry.length)), false);
                });
                row.col(|ui| {
                    cell(ui, muted(format!("{} ms", entry.duration_ms)), false);
                });
                row.col(|ui| {
                    cell(
                        ui,
                        muted(entry.timestamp.get(..8).unwrap_or(&entry.timestamp)),
                        false,
                    );
                });

                let response = row.response();
                if response.clicked() || response.secondary_clicked() {
                    *selected = Some(entry.id);
                }
                response.context_menu(|ui| row_menu(ui, entry, action));
            });
        });
}

fn cell(ui: &mut Ui, text: RichText, indent: bool) -> egui::Response {
    if indent {
        ui.add_space(10.0);
    }
    ui.add(Label::new(text).truncate(true))
}

fn column_header(ui: &mut Ui, filter: &mut FilterState, column: SortColumn, label: &str) {
    if column == SortColumn::Id {
        ui.add_space(10.0);
    }
    let direction = (filter.sort == column).then_some(filter.sort_ascending);
    if sort_header(ui, label, direction) {
        filter.sort_ascending = !direction.unwrap_or(false);
        filter.sort = column;
    }
}

fn row_menu(ui: &mut Ui, entry: &HttpEntry, action: &mut TrafficAction) {
    ui.set_min_width(190.0);
    if ui
        .button(with_icon(icon::REPEAT, "Send to Repeater"))
        .clicked()
    {
        action.send_to = Some((entry.id, Tool::Repeater));
        ui.close_menu();
    }
    if ui
        .button(with_icon(icon::CROSSHAIR, "Send to Intruder"))
        .clicked()
    {
        action.send_to = Some((entry.id, Tool::Intruder));
        ui.close_menu();
    }
    ui.separator();
    type Text = fn(&HttpEntry) -> String;
    let items: [(&str, Text); 3] = [
        ("Copy URL", |entry| entry.url.clone()),
        ("Copy request", HttpEntry::raw_request),
        ("Copy response", HttpEntry::raw_response),
    ];
    for (label, text) in items {
        if ui.button(with_icon(icon::COPY, label)).clicked() {
            copy(ui, text(entry), label.trim_start_matches("Copy "));
            ui.close_menu();
        }
    }
}
