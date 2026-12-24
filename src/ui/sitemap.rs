use egui::{Margin, RichText, Rounding, ScrollArea, Sense, Ui, Vec2};

use super::status_bar::plural;
use super::widgets::*;
use crate::models::*;
use crate::theme::*;

pub fn render(ui: &mut Ui, nodes: &mut [SiteMapNode], query: &mut String) {
    ui.horizontal(|ui| {
        search(ui, query, "Search hosts and paths", 300.0);
        let endpoints: usize = nodes.iter().map(|n| n.children.len()).sum();
        ui.label(muted(format!(
            "{}, {}",
            plural(nodes.len(), "host"),
            plural(endpoints, "endpoint")
        )));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(secondary("Collapse all")).clicked() {
                nodes.iter_mut().for_each(|n| n.expanded = false);
            }
            if ui.add(secondary("Expand all")).clicked() {
                nodes.iter_mut().for_each(|n| n.expanded = true);
            }
        });
    });
    ui.add_space(2.0);

    let needle = query.trim().trim_matches('*').to_lowercase();
    surface().show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        if nodes.is_empty() {
            empty_state(
                ui,
                icon::TREE_STRUCTURE,
                "No targets yet",
                "Hosts and paths are collected here as you browse through the proxy.",
            );
            return;
        }
        if !nodes.iter().any(|n| matches(n, &needle)) {
            empty_state(
                ui,
                icon::FUNNEL,
                "No target matches",
                "Try a shorter search text.",
            );
            return;
        }
        ScrollArea::vertical()
            .id_source("sitemap")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::none()
                    .inner_margin(Margin::same(8.0))
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for node in nodes.iter_mut().filter(|n| matches(n, &needle)) {
                            host(ui, node, &needle);
                        }
                    });
            });
    });
}

fn matches(node: &SiteMapNode, needle: &str) -> bool {
    needle.is_empty()
        || node.full_path.to_lowercase().contains(needle)
        || node.children.iter().any(|c| matches(c, needle))
}

fn host(ui: &mut Ui, node: &mut SiteMapNode, needle: &str) {
    let open = node.expanded || !needle.is_empty();
    let caret = if open {
        icon::CARET_DOWN
    } else {
        icon::CARET_RIGHT
    };
    let name = strong(&node.name);
    if row(ui, caret, name, 0.0, node.request_count, &mut node.in_scope).clicked() {
        node.expanded = !node.expanded;
    }
    if open {
        for child in node.children.iter_mut().filter(|c| matches(c, needle)) {
            let color = if child.in_scope { TEXT_1 } else { TEXT_2 };
            let name = mono(&child.name).color(color);
            row(ui, "", name, 26.0, child.request_count, &mut child.in_scope);
        }
    }
}

fn row(
    ui: &mut Ui,
    caret: &str,
    name: RichText,
    indent: f32,
    count: usize,
    in_scope: &mut bool,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, Rounding::same(RADIUS), BG_RAISED);
    }
    let mut line = ui.child_ui(
        rect.shrink2(Vec2::new(8.0, 0.0)),
        egui::Layout::right_to_left(egui::Align::Center),
    );
    checkbox(&mut line, in_scope, "").on_hover_text("In scope");
    line.label(mono(count.to_string()).color(TEXT_2))
        .on_hover_text("Requests");
    line.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add_space(indent);
        ui.label(RichText::new(caret).size(12.0).color(TEXT_2));
        ui.add(egui::Label::new(name).truncate(true));
    });
    response
}
