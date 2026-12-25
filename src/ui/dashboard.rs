use std::sync::Arc;

use egui::{Color32, Margin, RichText, Rounding, ScrollArea, Sense, Ui, Vec2};
use std::collections::HashMap;

use super::status_bar::is_listening;
use super::traffic::table::method_label;
use super::widgets::*;
use crate::models::*;
use crate::theme::*;

/// Returns the tab to switch to when the user follows a link.
pub fn render(ui: &mut Ui, entries: &[Arc<HttpEntry>], settings: &AppSettings) -> Option<Tab> {
    let mut go_to = None;
    let mut hosts: HashMap<&str, usize> = HashMap::new();
    for entry in entries {
        *hosts.entry(&entry.host).or_default() += 1;
    }
    let bytes: usize = entries.iter().map(|e| e.length).sum();
    let average = if entries.is_empty() {
        "–".to_string()
    } else {
        let total: u64 = entries.iter().map(|e| e.duration_ms).sum();
        format!("{} ms", total / entries.len() as u64)
    };

    ui.columns(4, |cols| {
        stat(&mut cols[0], "Requests", &entries.len().to_string());
        stat(&mut cols[1], "Hosts", &hosts.len().to_string());
        stat(&mut cols[2], "Received", &format_size(bytes));
        stat(&mut cols[3], "Average response time", &average);
    });
    ui.add_space(4.0);

    egui::SidePanel::right("dashboard_side")
        .resizable(false)
        .show_separator_line(false)
        .exact_width(332.0)
        .frame(egui::Frame::none())
        .show_inside(ui, |ui| {
            egui::TopBottomPanel::top("dashboard_status")
                .resizable(false)
                .show_separator_line(false)
                .exact_height(214.0)
                .frame(egui::Frame::none().inner_margin(Margin {
                    bottom: 8.0,
                    ..Margin::ZERO
                }))
                .show_inside(ui, |ui| {
                    pane(ui, "Responses", |_| {}, |ui| status_breakdown(ui, entries));
                });
            egui::CentralPanel::default()
                .frame(egui::Frame::none())
                .show_inside(ui, |ui| {
                    pane(ui, "Busiest hosts", |_| {}, |ui| top_hosts(ui, hosts));
                });
        });

    let main = egui::Frame::none().inner_margin(Margin {
        right: 8.0,
        ..Margin::ZERO
    });
    egui::CentralPanel::default()
        .frame(main)
        .show_inside(ui, |ui| {
            pane_with(
                ui,
                "Latest requests",
                &mut go_to,
                |ui, go_to| {
                    if !entries.is_empty() && ui.add(secondary("Open history")).clicked() {
                        *go_to = Some(Tab::Traffic);
                    }
                },
                |ui, go_to| {
                    if entries.is_empty() {
                        *go_to = getting_started(ui, settings);
                    } else {
                        latest(ui, entries);
                    }
                },
            );
        });
    go_to
}

fn stat(ui: &mut Ui, label: &str, value: &str) {
    surface()
        .inner_margin(Margin::symmetric(14.0, 12.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(muted(label));
            ui.label(strong(value).size(22.0));
        });
}

fn getting_started(ui: &mut Ui, settings: &AppSettings) -> Option<Tab> {
    let mut go_to = None;
    egui::Frame::none()
        .inner_margin(Margin::same(20.0))
        .show(ui, |ui| {
            ui.label(strong("No traffic yet").size(15.0));
            ui.label(muted(
                "Send something through the proxy and it will show up here.",
            ));
            ui.add_space(14.0);
            let port = settings.main_listener().map_or(8080, |l| l.bind_port);
            let address = format!("127.0.0.1:{port}");
            if !is_listening(settings) {
                notice(
                    ui,
                    icon::WARNING,
                    "The proxy could not open its port. Pick another one in Settings.",
                    ACCENT_RED,
                );
                ui.add_space(8.0);
            }
            step(ui, "1", "Start a browser that is already set up", |ui| {
                if ui
                    .add(secondary(with_icon(icon::GLOBE, "Open browser")))
                    .clicked()
                {
                    super::top_bar::open_browser(ui.ctx(), settings);
                }
            });
            step(ui, "2", "Or point your own client at the proxy", |ui| {
                if ui
                    .add(secondary(format!("{address}  {}", icon::COPY)))
                    .clicked()
                {
                    copy(ui, address.clone(), "Proxy address");
                }
            });
            step(ui, "3", "For HTTPS, trust the AJProxy certificate", |ui| {
                if ui.add(secondary("Certificate settings")).clicked() {
                    go_to = Some(Tab::Settings);
                }
            });
        });
    go_to
}

fn step(ui: &mut Ui, number: &str, text: &str, action: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 11.0, BG_RAISED);
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            number,
            egui::FontId::new(12.0, semibold()),
            TEXT_1,
        );
        ui.label(RichText::new(text).color(TEXT_0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), action);
    });
    ui.add_space(6.0);
}

fn latest(ui: &mut Ui, entries: &[Arc<HttpEntry>]) {
    ScrollArea::vertical()
        .id_source("dashboard_latest")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::none()
                .inner_margin(Margin::symmetric(12.0, 6.0))
                .show(ui, |ui| {
                    for entry in entries.iter().rev().take(60) {
                        ui.horizontal(|ui| {
                            ui.set_height(24.0);
                            ui.label(
                                mono(entry.timestamp.get(..8).unwrap_or(&entry.timestamp))
                                    .color(TEXT_2),
                            );
                            ui.add_sized([56.0, 20.0], method_label(&entry.method));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        mono(entry.status_label())
                                            .color(status_color(entry.status_code)),
                                    );
                                    ui.with_layout(
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.label(RichText::new(&entry.host).color(TEXT_0));
                                            ui.add(
                                                egui::Label::new(mono(&entry.path).color(TEXT_2))
                                                    .truncate(true),
                                            );
                                        },
                                    );
                                },
                            );
                        });
                    }
                });
        });
}

fn status_breakdown(ui: &mut Ui, entries: &[Arc<HttpEntry>]) {
    let rows: [(&str, u16, Color32); 5] = [
        ("2xx success", 2, status_color(200)),
        ("3xx redirect", 3, status_color(300)),
        ("4xx client error", 4, status_color(400)),
        ("5xx server error", 5, status_color(500)),
        ("No response", 0, status_color(0)),
    ];
    egui::Frame::none()
        .inner_margin(Margin::symmetric(14.0, 10.0))
        .show(ui, |ui| {
            for (label, class, color) in rows {
                let count = entries
                    .iter()
                    .filter(|e| e.status_code / 100 == class)
                    .count();
                bar_row(ui, label, count, entries.len(), color);
            }
        });
}

fn top_hosts(ui: &mut Ui, hosts: HashMap<&str, usize>) {
    if hosts.is_empty() {
        empty_state(
            ui,
            icon::GLOBE,
            "No hosts yet",
            "Hosts appear as soon as traffic arrives.",
        );
        return;
    }
    let mut hosts: Vec<_> = hosts.into_iter().collect();
    hosts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    let largest = hosts[0].1;
    ScrollArea::vertical()
        .id_source("dashboard_hosts")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::none()
                .inner_margin(Margin::symmetric(14.0, 10.0))
                .show(ui, |ui| {
                    for (host, count) in hosts.into_iter().take(30) {
                        bar_row(ui, host, count, largest, ACCENT_BLUE);
                    }
                });
        });
}

fn bar_row(ui: &mut Ui, label: &str, count: usize, max: usize, color: Color32) {
    ui.horizontal(|ui| {
        ui.set_height(18.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(mono(count.to_string()).color(TEXT_0));
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(label).color(TEXT_1)).truncate(true));
            });
        });
    });
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 4.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, Rounding::same(2.0), BG_RAISED);
    if count > 0 {
        let share = count as f32 / max.max(1) as f32;
        let filled = egui::Rect::from_min_size(rect.min, Vec2::new(rect.width() * share, 4.0));
        ui.painter().rect_filled(filled, Rounding::same(2.0), color);
    }
}
