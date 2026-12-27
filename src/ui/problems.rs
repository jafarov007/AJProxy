//! The list of problems that opens from the top bar.

use egui::{pos2, vec2, Align, Sense, Ui};

use super::kit::*;
use crate::models::{short_time, AppSettings};
use crate::problems::{self, Problem};

const WIDTH: f32 = 460.0;

/// Is only there when something went wrong.
pub fn chip(ui: &mut Ui, settings: &mut AppSettings) {
    let list = problems::list();
    if list.is_empty() {
        return;
    }
    let button = btn(plural(list.len(), "problem"))
        .icon(icon::WARNING)
        .fill(pal().top_button);
    menu(ui, "problems", button, |ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(WIDTH, 34.0), Sense::hover());
        flow(ui, rect.shrink2(vec2(10.0, 0.0)), 0.0, |ui| {
            strong(ui, "What went wrong");
        });
        flow_right(ui, rect.shrink2(vec2(10.0, 0.0)), 4.0, |ui| {
            if ui.add(btn("Clear").small()).clicked() {
                problems::clear();
                close_popup(ui);
            }
            if ui.add(btn("Copy all").small()).clicked() {
                copy(ui, as_text(&list), "Problems");
            }
        });
        for (index, problem) in list.iter().enumerate() {
            show(ui, index, problem, settings);
        }
    });
}

fn as_text(list: &[Problem]) -> String {
    list.iter()
        .map(|p| format!("{} {} ({}x): {}\n", p.last, p.text, p.count, p.detail))
        .collect()
}

fn show(ui: &mut Ui, index: usize, problem: &Problem, settings: &mut AppSettings) {
    let p = pal();
    let host = problem.host.as_deref();
    let can_pass = host.is_some_and(|host| !passes(settings, host));
    let top = ui.cursor().min + vec2(10.0, 8.0);
    let width = WIDTH - 20.0;
    hline(ui, egui::Rangef::new(top.x, top.x + width), top.y - 8.0);

    let when = match problem.count {
        1 => short_time(&problem.last).to_string(),
        n => format!("{}, {}", short_time(&problem.last), times(n)),
    };
    let when = layout(ui, when, font(W::Regular, 12.0), p.t2);
    let text_width = width - when.size().x - 16.0;
    let mut y = top.y;
    ui.painter()
        .galley(pos2(top.x + width - when.size().x, y + 1.0), when, p.t2);
    y += paragraph(ui, top, text_width, &problem.text, 13.0, p.t0) + 3.0;
    y += paragraph(ui, pos2(top.x, y), width, &problem.detail, 12.0, p.t2) + 8.0;
    if can_pass {
        let rect = egui::Rect::from_min_size(pos2(top.x, y), vec2(width, 26.0));
        place(ui, rect, ("pass", index), |ui| {
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                let button = ui.add(btn("Pass it on undecrypted").small());
                if button
                    .on_hover_text(
                        "The program works again, but its traffic to this host is not shown",
                    )
                    .clicked()
                {
                    let host = host.unwrap_or_default();
                    let hosts = settings.passthrough_hosts.trim().trim_end_matches(',');
                    settings.passthrough_hosts = match hosts {
                        "" => host.to_string(),
                        hosts => format!("{hosts}, {host}"),
                    };
                    toast(ui.ctx(), format!("{host} is no longer decrypted"));
                }
            });
        });
        y += 34.0;
    }
    ui.allocate_exact_size(vec2(WIDTH, y - top.y + 8.0), Sense::hover());
}

fn times(count: usize) -> String {
    format!("{} times", thousands(count))
}

fn passes(settings: &AppSettings, host: &str) -> bool {
    let mut hosts = settings.passthrough_hosts.split(',').map(str::trim);
    hosts.any(|known| known.eq_ignore_ascii_case(host))
}
