use egui::{pos2, vec2, Align, Align2, CursorIcon, Rect, Rounding, Sense, Shape, Stroke, Ui};
use std::collections::HashSet;
use std::sync::Arc;

use super::kit::*;
use super::shell;
use crate::insight::{Look, Stats, BINS, SPAN};
use crate::models::*;
use crate::proxy::cert_installer::{self, Kind};
use crate::proxy::listener::{self, State};

/// What the user wants to see next.
pub enum Action {
    Open(Tab),
    History,
    /// Requests between two times.
    Time(i64, i64),
    Host(String, Option<usize>),
    /// Exactly these requests, with a name for the filter.
    Entries(String, Arc<HashSet<u32>>),
    Entry(u32),
    /// Traffic that was exported earlier.
    OpenFile,
}

pub fn render(
    ui: &mut Ui,
    rect: Rect,
    entries: &[Arc<HttpEntry>],
    stats: &Stats,
    settings: &AppSettings,
) -> Option<Action> {
    if entries.is_empty() {
        return pane(ui, rect, "start", |ui| start(ui, rect, settings));
    }
    let gap = pal().gap;
    let mut action = None;
    let parts = split_y(rect, &[196.0, 278.0, 0.0], gap);
    pane(ui, parts[0], "numbers", |ui| {
        numbers(ui, parts[0], stats, &mut action)
    });
    let middle = split_x(parts[1], &[0.0, 410.0], gap_x());
    pane(ui, middle[0], "hosts", |ui| {
        hosts(ui, middle[0], stats, &mut action)
    });
    pane(ui, middle[1], "look", |ui| {
        look(ui, middle[1], &stats.look, &mut action)
    });
    pane(ui, parts[2], "latest", |ui| {
        latest(ui, parts[2], entries, &mut action)
    });
    action
}

const CLASSES: [&str; 5] = [
    "2xx success",
    "3xx redirect",
    "4xx client error",
    "5xx server error",
    "No response",
];

fn numbers(ui: &mut Ui, rect: Rect, stats: &Stats, action: &mut Option<Action>) {
    let p = pal();
    let size = short_size(stats.bytes);
    let time = short_duration(stats.average_ms);
    let values = [
        ("Requests", thousands(stats.requests), ""),
        ("Hosts", thousands(stats.hosts.len()), ""),
        (
            "Received",
            size.split(' ').next().unwrap_or("").into(),
            size.split(' ').nth(1).unwrap_or(""),
        ),
        (
            "Average time",
            time.split(' ').next().unwrap_or("").into(),
            time.split(' ').nth(1).unwrap_or(""),
        ),
    ];
    for (i, (name, value, unit)) in values.into_iter().enumerate() {
        let x = rect.left() + 18.0 + (i % 2) as f32 * 116.0;
        let y = rect.top() + 16.0 + (i / 2) as f32 * 71.2;
        let name = layout(ui, name, font(W::Regular, 12.0), p.t2);
        ui.painter().galley(pos2(x, y + 1.5), name, p.t2);
        let mut job = egui::text::LayoutJob::simple_singleline(value, font(W::Number, 25.0), p.t0);
        job.sections[0].format.extra_letter_spacing = -0.5;
        let value = ui.fonts(|f| f.layout_job(job));
        let baseline = y + 43.0;
        let ascent = value.rows[0].glyphs.first().map_or(0.0, |g| g.ascent);
        let width = value.size().x;
        ui.painter()
            .galley(pos2(x - 1.0, baseline - ascent), value, p.t0);
        let unit = layout(ui, unit, font(W::Button, 14.0), p.t1);
        if let Some(glyph) = unit.rows[0].glyphs.first() {
            let at = pos2(x + width + 2.0, baseline - glyph.ascent);
            ui.painter().galley(at, unit.clone(), p.t1);
        }
    }

    // The timeline, with the counts of all requests as its legend.
    let left = rect.left() + 250.0;
    let legend = Rect::from_min_max(
        pos2(left + 34.0, rect.top()),
        pos2(rect.right() - 10.0, rect.top() + 40.0),
    );
    let mut x = legend.left();
    for (class, name) in CLASSES.iter().enumerate() {
        let name = layout(ui, format!("{name} "), font(W::Regular, 13.0), p.t1);
        let count = layout(
            ui,
            thousands(stats.totals[class] as usize),
            font(W::Semi, 13.0),
            p.t0,
        );
        let width = 15.0 + name.size().x + 3.5 + count.size().x;
        let place = Rect::from_min_size(pos2(x, legend.top() + 8.0), vec2(width, 24.0));
        let response = ui.interact(place, ui.id().with(("class", class)), Sense::click());
        if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            *action = Some(Action::Host(String::new(), Some(class)));
        }
        let y = legend.center().y - 0.5;
        ui.painter()
            .circle_filled(pos2(x + 4.0, y + 0.5), 4.0, p.chart[class]);
        let at = pos2(x + 15.0, y - name.size().y / 2.0);
        let next = at + vec2(name.size().x + 3.5, 0.0);
        ui.painter().galley(at, name, p.t1);
        ui.painter().galley(next, count, p.t0);
        x += width + 18.0;
    }

    let chart = Rect::from_min_max(
        pos2(left + 34.0, rect.top() + 46.0),
        pos2(rect.right() - 56.0, rect.top() + 168.0),
    );
    let most = stats
        .bins
        .iter()
        .map(|b| b.iter().sum::<u32>())
        .max()
        .unwrap_or(0)
        .max(4);
    let step = [
        1, 2, 5, 10, 15, 20, 25, 30, 50, 100, 200, 300, 500, 1000, 2000, 5000,
    ]
    .into_iter()
    .find(|step| most / step <= 2)
    .unwrap_or(10_000);
    let max = most as f32 + 1.0;
    let label = font(W::Medium, 11.5);
    for tick in (0..=most).step_by(step as usize) {
        let y = chart.bottom() - tick as f32 / max * chart.height();
        hline(ui, chart.x_range(), y - 0.5);
        ui.painter().text(
            pos2(chart.left() - 7.0, y),
            Align2::RIGHT_CENTER,
            thousands(tick as usize),
            label.clone(),
            p.t2,
        );
    }
    stacked(ui, chart, &stats.bins, max, 2.0, 1.0);
    let minute = 60_000;
    let first = (stats.start + minute - 1).div_euclid(minute) * minute;
    for at in (0..6)
        .map(|i| first + i * minute)
        .filter(|at| *at <= stats.start + SPAN)
    {
        let x = chart.left() + (at - stats.start) as f32 / SPAN as f32 * chart.width();
        let align = match x {
            x if x - chart.left() < 16.0 => Align2::LEFT_CENTER,
            x if chart.right() - x < 16.0 => Align2::RIGHT_CENTER,
            _ => Align2::CENTER_CENTER,
        };
        let x = if align == Align2::RIGHT_CENTER {
            chart.right()
        } else {
            x
        };
        ui.painter().text(
            pos2(x, chart.bottom() + 12.0),
            align,
            clock(at, false),
            label.clone(),
            p.t2,
        );
    }

    let response = ui
        .interact(chart, ui.id().with("timeline"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    if let Some(pointer) = response.hover_pos() {
        let width = chart.width() / BINS as f32;
        let bin = (((pointer.x - chart.left()) / width) as usize).min(BINS - 1);
        let x = chart.left() + (bin as f32 + 0.5) * width - 1.0;
        let line = Stroke::new(1.0_f32, p.t0);
        ui.painter().extend(Shape::dashed_line(
            &[pos2(x, chart.top() - 2.0), pos2(x, chart.bottom())],
            line,
            2.0,
            3.0,
        ));
        let counts = &stats.bins[bin];
        let from = stats.start + bin as i64 * SPAN / BINS as i64;
        let total: u32 = counts.iter().sum();
        let mut lines = vec![format!(
            "*{}*, {}",
            clock(from, true),
            plural(total as usize, "request")
        )];
        let kinds = [
            "success",
            "redirect",
            "client error",
            "server error",
            "without an answer",
        ];
        let mut problems: Vec<_> = [2, 3, 4]
            .into_iter()
            .filter(|class| counts[*class] > 0)
            .map(|class| match class {
                4 => format!("{} without an answer", counts[4]),
                _ => plural(counts[class] as usize, kinds[class]),
            })
            .collect();
        problems.truncate(3);
        if !problems.is_empty() {
            lines.push(problems.join(", "));
        }
        if total > 0 {
            lines.push("Click to see them".into());
            if response.clicked() {
                *action = Some(Action::Time(from, from + SPAN / BINS as i64));
            }
        }
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let pivot = if x > chart.center().x {
            Align2::RIGHT_TOP
        } else {
            Align2::LEFT_TOP
        };
        let side = if x > chart.center().x { -8.0 } else { 8.0 };
        tip(ui, pos2(x + side, rect.top() + 58.0), pivot, &lines);
    }
}

fn hosts(ui: &mut Ui, rect: Rect, stats: &Stats, action: &mut Option<Action>) {
    let p = pal();
    let rest = header(ui, rect, "Hosts", Tone::Plain, |ui| {
        muted(ui, "Click a host or a color to see those requests");
    });
    let (head, body) = rest.split_top_bottom_at_y(rest.top() + 27.0);
    let widths = match rect.width() < 860.0 {
        true => [128.0, 96.0, 70.0, 0.0, 58.0, 64.0, 82.0, 78.0],
        false => [158.0, 128.0, 80.0, 176.0, 74.0, 78.0, 88.0, 0.0],
    };
    let table = Table::new(head.x_range(), &widths);
    let titles = [
        "Host",
        "Last 5 minutes",
        ">Requests",
        "Answers",
        ">Errors",
        ">Median",
        ">Slowest 5%",
        ">Received",
    ];
    table.head(ui, head, &titles);
    rows(
        ui,
        "dashboard_hosts",
        body,
        31.0,
        stats.hosts.len(),
        |ui, i, at| {
            let host = &stats.hosts[i];
            let response = row(ui, ("host", i), at, false);
            let text = font(W::Regular, 13.0);
            cell(
                ui,
                table.cell(at, 0),
                Align::Min,
                &host.name,
                font(W::Semi, 13.0),
                p.t0,
            );

            let most = host
                .bins
                .iter()
                .map(|b| b.iter().sum::<u32>())
                .max()
                .unwrap_or(0)
                .max(1);
            let place = table.cell(at, 1);
            let size = vec2(place.width().min(112.0), 20.0);
            let place = Rect::from_min_size(pos2(place.left(), at.center().y - 10.0), size);
            stacked(ui, place, &host.bins, most as f32, 1.0, 1.0);

            let requests: u32 = host.counts.iter().sum();
            cell(
                ui,
                table.cell(at, 2),
                Align::Max,
                &thousands(requests as usize),
                text.clone(),
                p.t0,
            );

            let place = table.cell(at, 3);
            let place = Rect::from_center_size(place.center(), vec2(place.width(), 9.0));
            let mut picked = None;
            for (class, part) in shares(ui, place, &host.counts) {
                let part = part.expand2(vec2(0.0, 8.0));
                let part = ui
                    .interact(part, ui.id().with((i, class)), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(format!("{}: {}", CLASSES[class], host.counts[class]));
                if part.clicked() {
                    picked = Some(class);
                }
            }
            let errors: u32 = host.counts[2..].iter().sum();
            if errors > 0 {
                let (font, color) = match host.counts[3] {
                    0 => (text.clone(), p.t1),
                    _ => (font(W::Bold, 13.0), p.status[3]),
                };
                cell(
                    ui,
                    table.cell(at, 4),
                    Align::Max,
                    &thousands(errors as usize),
                    font,
                    color,
                );
            }
            let (weight, color) = match host.median_ms {
                0..=500 => (W::Regular, p.t1),
                _ => (W::Semi, p.t0),
            };
            cell(
                ui,
                table.cell(at, 5),
                Align::Max,
                &short_duration(host.median_ms),
                font(weight, 13.0),
                color,
            );
            cell(
                ui,
                table.cell(at, 6),
                Align::Max,
                &short_duration(host.slowest_ms),
                text,
                p.t1,
            );
            cell(
                ui,
                table.cell(at, 7),
                Align::Max,
                &short_size(host.bytes),
                font(W::Regular, 12.5),
                p.t2,
            );
            if picked.is_some() || response.clicked() {
                *action = Some(Action::Host(host.name.clone(), picked));
            }
        },
    );
}

fn look(ui: &mut Ui, rect: Rect, look: &[Look], action: &mut Option<Action>) {
    let p = pal();
    let rest = header(ui, rect, "Worth a look", Tone::Plain, |ui| {
        muted(ui, "from errors and extensions");
    });
    if look.is_empty() {
        let hint = "Errors, requests without an answer and findings of extensions show up here.";
        return empty(ui, rest, icon::CHECK_CIRCLE, "Nothing unusual", hint);
    }
    rows(ui, "dashboard_look", rest, 47.0, look.len(), |ui, i, at| {
        let look = &look[i];
        if i > 0 {
            hline(ui, at.x_range(), at.top());
        }
        ui.painter().circle_filled(
            pos2(at.left() + 22.0, at.center().y),
            4.0,
            p.chart[look.class],
        );
        let mut width = 0.0;
        let place = Rect::from_min_max(at.min, pos2(at.right() - 12.0, at.bottom()));
        flow_right(ui, place, 0.0, |ui| {
            let button = ui.add(btn("Show").small());
            width = button.rect.width();
            if button.clicked() {
                *action = Some(Action::Entries(look.title.clone(), look.entries.clone()));
            }
        });
        two_lines(
            ui,
            Rect::from_min_max(
                pos2(at.left() + 37.0, at.top()),
                pos2(at.right() - 23.0 - width, at.bottom()),
            ),
            &look.title,
            &look.detail,
            false,
        );
    });
}

/// A strong line with a muted one below it.
pub fn two_lines(ui: &Ui, rect: Rect, title: &str, detail: &str, mono: bool) {
    let p = pal();
    let line = |y: f32| {
        Rect::from_min_size(
            pos2(rect.left(), rect.center().y + y),
            vec2(rect.width(), 17.0),
        )
    };
    cell(
        ui,
        line(-17.0),
        Align::Min,
        title,
        font(W::Semi, 13.0),
        p.t0,
    );
    let weight = if mono { W::Mono } else { W::Regular };
    cell(ui, line(0.5), Align::Min, detail, font(weight, 12.0), p.t2);
}

fn latest(ui: &mut Ui, rect: Rect, entries: &[Arc<HttpEntry>], action: &mut Option<Action>) {
    let p = pal();
    let rest = header(ui, rect, "Latest requests", Tone::Plain, |ui| {
        if ui.add(btn("Open history").small()).clicked() {
            *action = Some(Action::History);
        }
    });
    let table = Table::new(
        rest.x_range(),
        &[92.0, 78.0, 156.0, 0.0, 70.0, 90.0, 90.0, 96.0],
    );
    let count = entries.len().min(100);
    let mut rest = rest;
    rest.max.y = rest.top() + (rest.height() / 27.0).floor() * 27.0;
    rows(ui, "dashboard_latest", rest, 27.0, count, |ui, i, at| {
        let entry = &entries[entries.len() - 1 - i];
        if row(ui, ("latest", i), at, false).clicked() {
            *action = Some(Action::Entry(entry.id));
        }
        let small = font(W::Regular, 12.5);
        cell(
            ui,
            table.cell(at, 0),
            Align::Min,
            short_time(&entry.timestamp),
            font(W::Mono, 12.5),
            p.t2,
        );
        method(ui, table.cell(at, 1), &entry.method);
        cell(
            ui,
            table.cell(at, 2),
            Align::Min,
            &entry.host,
            font(W::Regular, 13.0),
            p.t0,
        );
        cell(
            ui,
            table.cell(at, 3),
            Align::Min,
            &entry.path,
            font(W::Mono, 12.5),
            p.t1,
        );
        status(ui, table.cell(at, 4), entry.status_code);
        cell(
            ui,
            table.cell(at, 5),
            Align::Min,
            &kind_of(entry),
            small.clone(),
            p.t2,
        );
        cell(
            ui,
            table.cell(at, 6),
            Align::Max,
            &short_size(entry.length),
            small.clone(),
            p.t2,
        );
        cell(
            ui,
            table.cell(at, 7),
            Align::Max,
            &short_duration(entry.duration_ms),
            small,
            p.t2,
        );
    });
}

/// `json` instead of `application/json; charset=utf-8`.
pub fn kind_of(entry: &HttpEntry) -> String {
    if entry.status_code == 101 {
        return "websocket".into();
    }
    let kind = entry.content_type.split(';').next().unwrap_or("").trim();
    let name = kind.rsplit(['/', '+']).next().unwrap_or("");
    match name.trim_start_matches("x-") {
        "javascript" | "ecmascript" => "script".into(),
        "octet-stream" => "binary".into(),
        "www-form-urlencoded" => "form".into(),
        name => name.to_string(),
    }
}

// ── Before the first request ──────────────────────────────────────

fn start(ui: &mut Ui, rect: Rect, settings: &AppSettings) -> Option<Action> {
    let p = pal();
    let mut action = None;
    let center = rect.center().x;
    let top = rect.top() + (92.0 - (842.0 - rect.height()).max(0.0) / 2.0).max(16.0);

    let name = {
        let mut job =
            egui::text::LayoutJob::simple_singleline("AJProxy".into(), font(W::Name, 40.0), p.t0);
        job.sections[0].format.extra_letter_spacing = -1.0;
        ui.fonts(|f| f.layout_job(job))
    };
    let hint = layout(
        ui,
        "Ready. Send something through it and the traffic shows up here.",
        font(W::Regular, 15.0),
        p.t1,
    );
    let left = center - (92.0 + 22.0 + hint.size().x) / 2.0;
    shell::logo(ui, Rect::from_min_size(pos2(left, top), vec2(92.0, 92.0)));
    let x = left + 114.0;
    ui.painter()
        .galley(pos2(x, top + 34.5 - name.size().y / 2.0), name, p.t0);
    ui.painter()
        .galley(pos2(x, top + 73.0 - hint.size().y / 2.0), hint, p.t1);

    let row_top = top + 162.0;
    let node = |i: usize| {
        Rect::from_min_size(
            pos2(center - 545.0 + i as f32 * 400.0, row_top),
            vec2(290.0, 250.0),
        )
    };
    let names = ["Your browser or app", "AJProxy", "Servers"];
    for (i, name) in names.iter().enumerate() {
        let rect = node(i);
        if p.is_light {
            shadow(ui, rect, p.pane_radius);
        }
        ui.painter()
            .rect_filled(rect, Rounding::same(p.pane_radius), p.panel);
        if !p.is_light {
            let line = Stroke::new(1.0_f32, p.line2);
            ui.painter()
                .rect_stroke(rect.shrink(0.5), Rounding::ZERO, line);
        }
        let pad = node_pad();
        let place = Rect::from_min_size(rect.min + vec2(pad, pad), vec2(250.0, 19.0));
        cell(ui, place, Align::Min, name, font(W::Wide, 16.0), p.t0);
        if i > 0 {
            link(ui, pos2(rect.left() - 110.0, row_top), i > 1);
        }
    }
    let y = row_top + 50.0;
    check_line(
        ui,
        node(0),
        y,
        Mark::Open,
        "No client yet",
        "Open the browser that is already set up, or use the address with your own.",
        None,
    );
    let place = Rect::from_min_size(
        pos2(node(0).left() + node_pad(), row_top + 220.0 - node_pad()),
        vec2(260.0, 30.0),
    );
    flow(ui, place, 9.0, |ui| {
        if ui
            .add(btn("Open browser").icon(icon::GLOBE).primary())
            .clicked()
        {
            shell::open_browser(ui.ctx(), settings);
        }
        if ui.add(btn("Copy address").icon(icon::COPY)).clicked() {
            let address = settings
                .main_listener()
                .map_or("127.0.0.1:8080".into(), |l| l.address());
            copy(ui, address.replace("0.0.0.0", "127.0.0.1"), "Proxy address");
        }
    });

    let place = node(1);
    let mut y = y;
    match settings.main_listener() {
        None => {
            y = check_line(
                ui,
                place,
                y,
                Mark::Warning,
                "Not listening",
                "No proxy listener is enabled",
                None,
            )
            .0;
            if ui_button(ui, place, y - 45.0, "Settings") {
                action = Some(Action::Open(Tab::Settings));
            }
        }
        Some(listener) => match listener::state(listener) {
            State::Failed(error) => {
                let text = format!("{}: {error}", listener.address());
                let (next, clicked) = check_line(
                    ui,
                    place,
                    y,
                    Mark::Warning,
                    "Not listening",
                    &text,
                    Some("Settings"),
                );
                y = next;
                if clicked {
                    action = Some(Action::Open(Tab::Settings));
                }
            }
            _ => {
                y = check_line(
                    ui,
                    place,
                    y,
                    Mark::Done,
                    "Listening",
                    &listener.address(),
                    None,
                )
                .0
            }
        },
    }
    for store in cert_installer::stores().unwrap_or_default() {
        if y > place.bottom() - 40.0 {
            break;
        }
        let name = match store.kind {
            Kind::System => "the system",
            Kind::Chrome => "Chrome",
            Kind::Firefox => "Firefox",
        };
        // The browsers matter most, and there is room for only two.
        if store.kind == Kind::System && cfg!(target_os = "linux") {
            continue;
        }
        if store.is_trusted() {
            let title = format!("Certificate trusted in {name}");
            y = check_line(ui, place, y, Mark::Done, &title, "HTTPS can be read", None).0;
        } else {
            let title = format!("Not trusted in {name}");
            let button = (!cert_installer::is_running()).then_some("Trust");
            let (next, clicked) = check_line(
                ui,
                place,
                y,
                Mark::Warning,
                &title,
                "HTTPS pages will show a warning",
                button,
            );
            y = next;
            if clicked {
                cert_installer::start(cert_installer::Action::Trust, Some(store.kind));
            }
        }
    }
    if let Some(outcome) = cert_installer::take_outcome() {
        match outcome {
            Ok(text) => toast(ui.ctx(), text),
            Err(text) => toast_error(ui.ctx(), text),
        }
    }
    check_line(
        ui,
        node(2),
        row_top + 50.0,
        Mark::Open,
        "Nothing sent yet",
        "The hosts that you visit are listed here with their answers.",
        None,
    );

    let buttons = [
        (
            "Open earlier traffic",
            icon::FOLDER_OPEN,
            "Traffic that was exported as JSON",
        ),
        (
            "Connect a phone",
            icon::DEVICE_MOBILE,
            "Shows how, in Settings",
        ),
        ("Settings", icon::GEAR_SIX, ""),
    ];
    let widths: Vec<f32> = buttons
        .iter()
        .map(|(text, ..)| layout(ui, *text, font(W::Button, 12.5), p.t0).size().x + 43.0)
        .collect();
    let mut x = center - (widths.iter().sum::<f32>() + 52.0) / 2.0;
    for (i, (text, icon, hint)) in buttons.into_iter().enumerate() {
        let place = Rect::from_min_size(pos2(x, row_top + 306.0), vec2(widths[i], 30.0));
        let response = flow(ui, place, 0.0, |ui| ui.add(btn(text).icon(icon)));
        let response = if hint.is_empty() {
            response
        } else {
            response.on_hover_text(hint)
        };
        if response.clicked() {
            action = Some(if i == 0 {
                Action::OpenFile
            } else {
                Action::Open(Tab::Settings)
            });
        }
        x += widths[i] + 26.0;
    }
    action
}

/// Around the content of the three boxes. The dark ones have a border.
fn node_pad() -> f32 {
    if pal().is_light {
        20.0
    } else {
        21.0
    }
}

fn ui_button(ui: &mut Ui, node: Rect, y: f32, text: &str) -> bool {
    let place = Rect::from_min_size(pos2(node.left() + 20.0, y), vec2(250.0, 25.0));
    flow_right(ui, place, 0.0, |ui| ui.add(btn(text).small())).clicked()
}

/// The arrows between two nodes. Dotted until something passed.
fn link(ui: &Ui, at: egui::Pos2, all_dotted: bool) {
    let p = pal();
    let y = at.y + 66.0;
    let arrow = |points: &[egui::Pos2], color, dotted| {
        let stroke = Stroke::new(2.5_f32, color);
        if dotted {
            ui.painter()
                .extend(Shape::dashed_line(points, stroke, 3.0, 6.0));
        } else {
            ui.painter().add(Shape::line(points.to_vec(), stroke));
        }
    };
    let (right, left) = (at.x + 98.0, at.x + 12.0);
    arrow(
        &[pos2(at.x + 8.0, y + 40.0), pos2(right, y + 40.0)],
        p.req,
        all_dotted,
    );
    arrow(
        &[
            pos2(right - 8.0, y + 32.0),
            pos2(right, y + 40.0),
            pos2(right - 8.0, y + 48.0),
        ],
        p.req,
        all_dotted,
    );
    arrow(
        &[pos2(at.x + 102.0, y + 78.0), pos2(left, y + 78.0)],
        p.res,
        true,
    );
    arrow(
        &[
            pos2(left + 8.0, y + 70.0),
            pos2(left, y + 78.0),
            pos2(left + 8.0, y + 86.0),
        ],
        p.res,
        true,
    );
    for (text, y) in [("Requests", at.y + 88.0), ("Responses", at.y + 168.0)] {
        let galley = layout(ui, text, font(W::Regular, 12.0), p.t2);
        ui.painter()
            .galley(pos2(at.x + 55.0, y) - galley.size() / 2.0, galley, p.t2);
    }
}

#[derive(PartialEq)]
enum Mark {
    Done,
    Warning,
    Open,
}

/// Returns the top of the next line and whether the button was clicked.
fn check_line(
    ui: &mut Ui,
    node: Rect,
    y: f32,
    mark: Mark,
    title: &str,
    text: &str,
    button: Option<&str>,
) -> (f32, bool) {
    let p = pal();
    let left = node.left() + node_pad();
    let center = pos2(left + 9.0, y + 9.0);
    match mark {
        Mark::Done => glyph_fill(ui, center, icon_fill::CHECK_CIRCLE, 18.0, p.ok),
        Mark::Warning => glyph_fill(ui, center, icon_fill::WARNING, 18.0, p.status[2]),
        Mark::Open => glyph(ui, center, icon::CIRCLE_DASHED, 18.0, p.t2),
    }
    let mut width = 263.0 - 2.0 * node_pad();
    let mut clicked = false;
    if let Some(button) = button {
        let place = Rect::from_min_size(pos2(left, y), vec2(290.0 - 2.0 * node_pad(), 25.0));
        let response = flow_right(ui, place, 0.0, |ui| ui.add(btn(button).small()));
        clicked = response.clicked();
        width -= response.rect.width() + 9.0;
    }
    let place = Rect::from_min_size(pos2(left + 27.0, y), vec2(width, 17.5));
    cell(ui, place, Align::Min, title, font(W::Semi, 13.0), p.t0);
    let height = paragraph(ui, pos2(left + 27.0, y + 17.5), width, text, 12.0, p.t2);
    (y + 17.5 + height + 11.0, clicked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_have_short_names() {
        let kind = |content_type: &str| {
            kind_of(&HttpEntry {
                content_type: content_type.into(),
                status_code: 200,
                ..Default::default()
            })
        };
        assert_eq!(kind("application/json; charset=utf-8"), "json");
        assert_eq!(kind("application/x-javascript"), "script");
        assert_eq!(kind("image/svg+xml"), "xml");
        assert_eq!(kind("application/problem+json"), "json");
        assert_eq!(kind(""), "");
    }
}
