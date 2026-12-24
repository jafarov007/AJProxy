use egui::{Align2, FontId, Rounding, Sense, Stroke, Ui, Vec2};

use super::widgets::{icon, icon_button};
use crate::models::Tab;
use crate::theme::*;

struct Item {
    tab: Tab,
    icon: &'static str,
    label: &'static str,
}

const fn item(tab: Tab, icon: &'static str, label: &'static str) -> Item {
    Item { tab, icon, label }
}

const GROUPS: [(&str, &[Item]); 2] = [
    (
        "Proxy",
        &[
            item(Tab::Dashboard, icon::GAUGE, "Dashboard"),
            item(Tab::Traffic, icon::LIST_BULLETS, "HTTP history"),
            item(Tab::Intercept, icon::HAND_PALM, "Intercept"),
            item(Tab::WebSockets, icon::PLUGS_CONNECTED, "WebSockets"),
            item(Tab::SiteMap, icon::TREE_STRUCTURE, "Target map"),
        ],
    ),
    (
        "Tools",
        &[
            item(Tab::Repeater, icon::REPEAT, "Repeater"),
            item(Tab::BruteForce, icon::CROSSHAIR, "Intruder"),
            item(Tab::Decoder, icon::BRACKETS_CURLY, "Decoder"),
            item(Tab::Comparer, icon::GIT_DIFF, "Comparer"),
        ],
    ),
];

const FOOTER: [Item; 2] = [
    item(Tab::Modules, icon::PUZZLE_PIECE, "Extensions"),
    item(Tab::Settings, icon::GEAR_SIX, "Settings"),
];

/// Tabs reachable with Ctrl+1 to Ctrl+9, in sidebar order.
pub fn shortcut_tabs() -> impl Iterator<Item = Tab> {
    GROUPS
        .iter()
        .flat_map(|(_, items)| items.iter().map(|i| i.tab))
}

pub fn title(tab: Tab) -> &'static str {
    GROUPS
        .iter()
        .flat_map(|(_, items)| items.iter())
        .chain(&FOOTER)
        .find(|i| i.tab == tab)
        .map_or("", |i| i.label)
}

pub fn render(
    ui: &mut Ui,
    active: &mut Tab,
    collapsed: &mut bool,
    paused_requests: usize,
    paused_frames: usize,
) {
    ui.spacing_mut().item_spacing.y = 2.0;
    brand(ui, *collapsed);
    ui.add_space(12.0);

    let mut number = 0;
    for (index, (heading, items)) in GROUPS.iter().enumerate() {
        if index > 0 {
            ui.add_space(12.0);
        }
        if *collapsed {
            if index > 0 {
                ui.separator();
            }
        } else {
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.label(egui::RichText::new(*heading).size(12.0).color(TEXT_2));
            });
        }
        for entry in *items {
            number += 1;
            let count = match entry.tab {
                Tab::Intercept => paused_requests,
                Tab::WebSockets => paused_frames,
                _ => 0,
            };
            nav_item(ui, active, entry, *collapsed, count, Some(number));
        }
    }

    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        let (glyph, tip) = if *collapsed {
            (icon::CARET_RIGHT, "Expand sidebar (Ctrl+B)")
        } else {
            (icon::CARET_LEFT, "Collapse sidebar (Ctrl+B)")
        };
        if icon_button(ui, glyph, tip).clicked() {
            *collapsed = !*collapsed;
        }
        ui.add_space(4.0);
        for entry in FOOTER.iter().rev() {
            nav_item(ui, active, entry, *collapsed, 0, None);
        }
    });
}

fn brand(ui: &mut Ui, collapsed: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 32.0), Sense::hover());
    let logo = egui::Rect::from_min_size(rect.min + Vec2::new(5.0, 1.0), Vec2::splat(30.0));
    egui::Image::new(egui::include_image!("../../logo.png"))
        .rounding(Rounding::same(7.0))
        .paint_at(ui, logo);
    if !collapsed {
        ui.painter().text(
            egui::pos2(logo.right() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            "AJProxy",
            FontId::new(16.0, semibold()),
            TEXT_0,
        );
    }
}

fn nav_item(
    ui: &mut Ui,
    active: &mut Tab,
    entry: &Item,
    collapsed: bool,
    count: usize,
    number: Option<usize>,
) {
    let is_active = *active == entry.tab;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
    let painter = ui.painter();
    if is_active {
        painter.rect_filled(rect, Rounding::same(RADIUS), ROW_SELECTED);
    } else if response.hovered() {
        painter.rect_filled(rect, Rounding::same(RADIUS), BG_RAISED);
    }
    if response.has_focus() {
        painter.rect_stroke(
            rect.shrink(0.5),
            Rounding::same(RADIUS),
            Stroke::new(1.0_f32, ACCENT_BLUE),
        );
    }

    let color = if is_active || response.hovered() {
        TEXT_0
    } else {
        TEXT_1
    };
    let icon_center = egui::pos2(rect.left() + 20.0, rect.center().y);
    painter.text(
        icon_center,
        Align2::CENTER_CENTER,
        entry.icon,
        FontId::proportional(18.0),
        if is_active { ACCENT_BLUE } else { color },
    );
    if !collapsed {
        painter.text(
            egui::pos2(rect.left() + 40.0, rect.center().y),
            Align2::LEFT_CENTER,
            entry.label,
            FontId::proportional(13.5),
            color,
        );
    }
    if count > 0 {
        if collapsed {
            painter.circle_filled(icon_center + Vec2::new(9.0, -9.0), 4.0, ACCENT_ORANGE);
        } else {
            let badge = egui::Rect::from_center_size(
                egui::pos2(rect.right() - 20.0, rect.center().y),
                Vec2::new(26.0, 18.0),
            );
            painter.rect_filled(badge, Rounding::same(9.0), ACCENT_ORANGE);
            painter.text(
                badge.center(),
                Align2::CENTER_CENTER,
                if count > 99 {
                    "99+".into()
                } else {
                    count.to_string()
                },
                FontId::new(11.5, semibold()),
                BG_BASE,
            );
        }
    }
    if response.clicked() {
        *active = entry.tab;
    }

    let shortcut = number.map(|n| format!("Ctrl+{n}"));
    match (collapsed, shortcut) {
        (true, Some(keys)) => response.on_hover_text(format!("{} ({keys})", entry.label)),
        (true, None) => response.on_hover_text(entry.label),
        (false, Some(keys)) => response.on_hover_text(keys),
        (false, None) => response,
    };
}
