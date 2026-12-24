use egui::text::LayoutJob;
use egui::{FontId, Margin, ScrollArea, TextFormat, Ui};
use similar::ChangeTag;

use super::widgets::*;
use crate::comparer::{self, DiffItem};
use crate::models::*;
use crate::theme::*;

pub fn render(ui: &mut Ui, state: &mut ComparerState) {
    ui.horizontal(|ui| {
        segmented(
            ui,
            &mut state.diff_mode,
            &[
                (DiffMode::Words, "Words"),
                (DiffMode::Lines, "Lines"),
                (DiffMode::Bytes, "Bytes"),
            ],
        );
        checkbox(ui, &mut state.ignore_case, "Ignore case");
        checkbox(ui, &mut state.ignore_whitespace, "Ignore whitespace");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icon_button(ui, icon::ERASER, "Clear both sides").clicked() {
                state.left_text.clear();
                state.right_text.clear();
            }
            if icon_button(ui, icon::ARROWS_LEFT_RIGHT, "Swap sides").clicked() {
                std::mem::swap(&mut state.left_text, &mut state.right_text);
            }
        });
    });
    ui.add_space(2.0);

    let has_text = !state.left_text.is_empty() || !state.right_text.is_empty();
    let diff = comparer::compute_diff(state);

    egui::TopBottomPanel::bottom("comparer_diff")
        .resizable(true)
        .show_separator_line(false)
        .default_height(ui.available_height() * 0.5)
        .height_range(140.0..=(ui.available_height() - 140.0).max(150.0))
        .frame(egui::Frame::none().inner_margin(Margin {
            top: 8.0,
            ..Margin::ZERO
        }))
        .show_inside(ui, |ui| {
            pane(
                ui,
                "Differences",
                |ui| {
                    if has_text {
                        ui.label(muted(format!("{:.1}% similar", diff.match_percentage)));
                        badge(ui, &format!("{} added", diff.added_count), ACCENT_GREEN);
                        badge(ui, &format!("{} removed", diff.deleted_count), ACCENT_RED);
                    }
                },
                |ui| {
                    if !has_text {
                        empty_state(
                            ui,
                            icon::GIT_DIFF,
                            "Nothing to compare",
                            "Paste two texts above to see what changed.",
                        );
                        return;
                    }
                    ui.columns(2, |cols| {
                        diff_view(&mut cols[0], "comparer_diff_left", &diff.left_items);
                        diff_view(&mut cols[1], "comparer_diff_right", &diff.right_items);
                    });
                },
            );
        });

    egui::CentralPanel::default()
        .frame(egui::Frame::none())
        .show_inside(ui, |ui| {
            split(
                ui,
                "comparer_split",
                |ui| editor(ui, "Original", "comparer_left", &mut state.left_text),
                |ui| editor(ui, "Changed", "comparer_right", &mut state.right_text),
            );
        });
}

fn editor(ui: &mut Ui, title: &str, id: &str, text: &mut String) {
    let count = text.chars().count();
    pane(
        ui,
        title,
        |ui| {
            ui.label(muted(format!("{count} characters")));
        },
        |ui| {
            plain_edit(ui, id, text);
        },
    );
}

fn diff_view(ui: &mut Ui, id: &str, items: &[DiffItem]) {
    let mut job = LayoutJob::default();
    for item in items {
        let color = match item.tag {
            ChangeTag::Delete => Some(ACCENT_RED),
            ChangeTag::Insert => Some(ACCENT_GREEN),
            ChangeTag::Equal => None,
        };
        let mut format = TextFormat::simple(FontId::monospace(12.5), color.unwrap_or(TEXT_1));
        if let Some(color) = color {
            format.background = tint(color);
        }
        job.append(&item.text, 0.0, format);
    }
    ScrollArea::vertical()
        .id_source(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::none()
                .inner_margin(Margin::same(12.0))
                .show(ui, |ui| {
                    ui.add(egui::Label::new(job).wrap(true));
                });
        });
}
