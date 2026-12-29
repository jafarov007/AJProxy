use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{pos2, vec2, Align, Align2, CursorIcon, Rect, Rounding, Sense, Stroke, Ui};

use super::apis::ApisState;
use super::crawl::CrawlState;
use super::kit::*;
use crate::models::*;
use crate::net::hosts;
use crate::session::Session;
use crate::targets::{self, Endpoint, Host, Targets};

const METHODS: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];
const COLUMNS: [f32; 10] = [0.0, 78.0, 86.0, 86.0, 86.0, 86.0, 86.0, 74.0, 78.0, 82.0];
/// The same for small windows.
const NARROW: [f32; 10] = [0.0, 74.0, 68.0, 68.0, 68.0, 68.0, 66.0, 54.0, 76.0, 70.0];

/// The two parts of the page.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Part {
    #[default]
    Visited,
    Crawler,
    Apis,
}

pub fn page_switch(ui: &mut Ui, part: &mut Part) {
    let parts = [
        (Part::Visited, "Visited"),
        (Part::Crawler, "Crawler"),
        (Part::Apis, "API files"),
    ];
    seg(ui, part, &parts, false);
}

#[derive(Default)]
pub struct TargetMap {
    pub part: Part,
    targets: Arc<Targets>,
    /// Version of the traffic that the targets were made from.
    pub made_from: Option<(u64, Instant)>,
    query: String,
    only_untested: bool,
    only_errors: bool,
    pub collapsed: HashSet<String>,
    /// Origin and path.
    pub selected: Option<(String, String)>,
}

/// Everything that the targets are made from.
pub struct Traffic<'a> {
    pub entries: &'a [Arc<HttpEntry>],
    pub connections: &'a [WsConnection],
    pub frames: &'a [Arc<WsFrameEntry>],
    /// Another number after each change.
    pub version: u64,
}

pub enum Action {
    Requests(String, Arc<HashSet<u32>>),
    SendTo(u32, Tool),
    /// The same request with another method.
    Try(u32, String),
    /// Messages that asked for something over a WebSocket, by the newest one.
    ShowMessage(u64),
    OpenMessage(u64),
    /// Requests that nobody has sent yet.
    Open(Tool, Vec<OutgoingRequest>),
    /// A request in the history.
    Show(u32),
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    map: &mut TargetMap,
    traffic: &Traffic,
    scope: &mut Scope,
    apis: &mut ApisState,
    crawl: &mut CrawlState,
    sessions: &[Session],
) -> Option<Action> {
    // Bodies are read for this, so not after every single request.
    let is_old = map.made_from.is_none_or(|(made_from, at)| {
        made_from != traffic.version && at.elapsed() > Duration::from_secs(1)
    });
    if is_old {
        map.targets = Arc::new(Targets::with_sockets(
            traffic.entries,
            traffic.connections,
            traffic.frames,
        ));
        map.made_from = Some((traffic.version, Instant::now()));
    }
    let targets = map.targets.clone();
    if map.part == Part::Apis {
        let version = map.made_from.map_or(0, |(version, _)| version);
        return super::apis::render(ui, rect, &mut map.part, apis, &targets, version);
    }
    if map.part == Part::Crawler {
        // The site that somebody looks at, or the first one.
        let selected = map.selected.as_ref().map(|(origin, _)| origin);
        let allowed = scope.allowed_origins.first().cloned();
        let first = targets.hosts.iter().find(|host| is_in_scope(scope, host));
        let origin = selected.or(allowed.as_ref()).or(first.map(|h| &h.origin));
        let origin = origin.cloned();
        let part = &mut map.part;
        return super::crawl::render(ui, rect, part, crawl, scope, sessions, origin.as_deref());
    }
    if targets.hosts.is_empty() {
        pane(ui, rect, "map", |ui| {
            // What may be tested is often known before anything else.
            let (bar, rest) = rect.split_top_bottom_at_y(rect.top() + 46.0);
            flow(ui, bar.with_min_x(bar.left() + 10.0), 7.0, |ui| {
                page_switch(ui, &mut map.part);
                scope_menu(ui, scope)
            });
            let hint = "Hosts and paths are collected here as you browse through the proxy.";
            empty(ui, rest, icon::TREE_STRUCTURE, "No targets yet", hint);
        });
        return None;
    }
    let mut action = None;
    let [left, right] = draggable(
        ui,
        "target_map",
        rect,
        false,
        if rect.width() < 1150.0 {
            -290.0
        } else {
            -322.0
        },
        280.0,
    );
    pane(ui, left, "map", |ui| {
        let bar = Rect::from_min_size(left.min, vec2(left.width(), 46.0));
        let tests = targets::tests();
        toolbar(ui, bar, map, &targets, &tests, scope);
        let head = Rect::from_min_size(pos2(left.left(), bar.bottom()), vec2(left.width(), 27.0));
        let table = Table::new(
            head.x_range(),
            if left.width() < 900.0 {
                &NARROW
            } else {
                &COLUMNS
            },
        );
        let titles = [
            "Host and path",
            ">Requests",
            "",
            "",
            "",
            "",
            "",
            ">Inputs",
            ">Tests sent",
            ">Last seen",
        ];
        table.head(ui, head, &titles);
        for (i, method) in METHODS.iter().enumerate() {
            let place = table.cell(head, i + 2);
            let title = layout(ui, *method, font(W::Medium, 12.0), pal().t2);
            ui.painter()
                .galley(place.center() - title.size() / 2.0, title, pal().t2);
        }
        let body = Rect::from_min_max(pos2(left.left(), head.bottom()), left.max);
        action = list(ui, body, &table, map, &targets, &tests, scope);
    });
    pane(ui, right, "endpoint", |ui| {
        let selected = map.selected.as_ref();
        match selected.and_then(|(origin, path)| targets.find(origin, path)) {
            Some((host, endpoint)) => {
                action = details(ui, right, host, endpoint).or(action.take());
            }
            None => {
                let hint = "Click a path to see its inputs and answers.";
                empty(ui, right, icon::CURSOR_CLICK, "Nothing selected", hint);
            }
        }
    });
    action
}

type Tests = std::collections::BTreeMap<String, usize>;

/// Which hosts the tools may send requests to.
fn scope_menu(ui: &mut Ui, scope: &mut Scope) {
    let title = match (scope.is_nothing(), scope.only_allowed) {
        (true, _) => "Scope: nothing yet",
        (_, true) => "Scope: allowed hosts",
        _ => "Scope: all hosts",
    };
    let hint = "Which hosts Repeater, Intruder and the other tools may send requests to";
    let is_on = scope.only_allowed;
    let button = btn(title).caret().on(is_on);
    menu(ui, "scope", button, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        if item(ui, "All hosts but the unticked ones", !is_on) {
            scope.only_allowed = false;
        }
        if item(ui, "Only hosts that I allow", is_on) {
            scope.only_allowed = true;
        }
        if scope.only_allowed {
            let note = |ui: &mut Ui, text: &str| {
                ui.horizontal(|ui| {
                    ui.add_space(9.0);
                    muted(ui, text);
                });
            };
            note(ui, "Tick them in the map, or add them here:");
            let mut own = hosts::split(&scope.allowed_hosts);
            let before = own.clone();
            hosts_list(ui, &mut own, None);
            if own != before {
                scope.allowed_hosts = own.join(", ");
            }
        }
    })
    .hint(hint);
}

fn toolbar(
    ui: &mut Ui,
    rect: Rect,
    map: &mut TargetMap,
    targets: &Targets,
    tests: &Tests,
    scope: &mut Scope,
) {
    let mut left_end = 0.0;
    let space = Rect::from_min_max(rect.min + vec2(10.0, 0.0), rect.max);
    flow(ui, space, 7.0, |ui| {
        page_switch(ui, &mut map.part);
        let width = (rect.width() - 830.0).clamp(96.0, 260.0);
        let hint = match width {
            190.0.. => "Search hosts and paths",
            _ => "Search",
        };
        field(width).search().hint(hint).show(ui, &mut map.query);
        for (on, text) in [
            (&mut map.only_untested, "Not tested yet"),
            (&mut map.only_errors, "Has errors"),
        ] {
            if ui.add(btn(text).on(*on)).clicked() {
                *on = !*on;
            }
        }
        scope_menu(ui, scope);
        left_end = ui.min_rect().right();
    });
    let space = Rect::from_min_max(
        pos2(left_end, rect.top()),
        pos2(rect.right() - 10.0, rect.bottom()),
    );
    flow_right(ui, space, 7.0, |ui| {
        let is_open = |host: &Host| !map.collapsed.contains(&host.origin);
        if targets.hosts.iter().any(is_open) {
            if ui.add(btn("Collapse all")).clicked() {
                map.collapsed = targets.hosts.iter().map(|h| h.origin.clone()).collect();
            }
        } else if ui.add(btn("Expand all")).clicked() {
            map.collapsed.clear();
        }
        ui.add_space(8.0);
        let endpoints: usize = targets.hosts.iter().map(|h| h.endpoints.len()).sum();
        let tested = |host: &Host| {
            let sent = |e: &&Endpoint| targets::tests_of(tests, host, e) > 0;
            host.endpoints.iter().filter(sent).count()
        };
        let tested: usize = targets.hosts.iter().map(tested).sum();
        let text = say(
            "{}, {}, {} tested",
            &[
                &plural(targets.hosts.len(), "host"),
                &plural(endpoints, "endpoint"),
                &tested,
            ],
        );
        let galley = layout(ui, text.as_str(), font(W::Regular, 12.0), pal().t2);
        if ui.available_width() > galley.size().x + 8.0 {
            muted(ui, text);
        }
    });
}

fn list(
    ui: &mut Ui,
    rect: Rect,
    table: &Table,
    map: &mut TargetMap,
    targets: &Targets,
    tests: &Tests,
    scope: &mut Scope,
) -> Option<Action> {
    let mut action = None;
    let needle = map.query.trim().trim_matches('*').to_lowercase();
    let has_filter = !needle.is_empty() || map.only_untested || map.only_errors;
    let shown = |host: &Host, endpoint: &Endpoint| {
        let is_match = needle.is_empty()
            || host.name.to_lowercase().contains(&needle)
            || endpoint.path.to_lowercase().contains(&needle);
        is_match
            && (!map.only_untested || targets::tests_of(tests, host, endpoint) == 0)
            && (!map.only_errors || endpoint.has_errors())
    };
    let mut hosts: Vec<_> = targets
        .hosts
        .iter()
        .map(|host| {
            let endpoints: Vec<_> = host.endpoints.iter().filter(|e| shown(host, e)).collect();
            (host, endpoints)
        })
        .filter(|(_, endpoints)| !endpoints.is_empty())
        .collect();
    hosts.sort_by_key(|(host, _)| !is_in_scope(scope, host));
    if hosts.is_empty() {
        let hint = "Remove a filter or try a shorter search text.";
        empty(ui, rect, icon::FUNNEL, "No target matches", hint);
        return None;
    }
    let mut toggled = None;
    let mut selected = None;
    scroll(ui, "targets", rect, |ui, space| {
        let mut y = space.top();
        for (host, endpoints) in hosts {
            let is_open = has_filter || !map.collapsed.contains(&host.origin);
            let line = Rect::from_min_size(pos2(space.left(), y), vec2(space.width(), 34.0));
            y += 34.0;
            if ui.is_rect_visible(line) && host_row(ui, table, line, host, is_open, scope) {
                toggled = Some(host.origin.clone());
            }
            for endpoint in endpoints.into_iter().filter(|_| is_open) {
                let line = Rect::from_min_size(pos2(space.left(), y), vec2(space.width(), 33.0));
                y += 33.0;
                if !ui.is_rect_visible(line) {
                    continue;
                }
                let is_on = map
                    .selected
                    .as_ref()
                    .is_some_and(|(origin, path)| *origin == host.origin && *path == endpoint.path);
                let sent = targets::tests_of(tests, host, endpoint);
                let response = row(ui, (&host.origin, &endpoint.path), line, is_on);
                if response.clicked() {
                    selected = Some((host.origin.clone(), endpoint.path.clone()));
                }
                action =
                    endpoint_row(ui, table, line, host, endpoint, is_on, sent).or(action.take());
            }
        }
        y + 8.0
    });
    if let Some(origin) = toggled {
        if !map.collapsed.remove(&origin) {
            map.collapsed.insert(origin);
        }
    }
    if selected.is_some() {
        map.selected = selected;
    }
    action
}

fn is_in_scope(scope: &Scope, host: &Host) -> bool {
    Target::from_url(&host.origin).is_none_or(|target| scope.allows(&target))
}

/// Returns whether the row was clicked.
fn host_row(
    ui: &mut Ui,
    table: &Table,
    rect: Rect,
    host: &Host,
    is_open: bool,
    scope: &mut Scope,
) -> bool {
    let p = pal();
    let response = row(ui, &host.origin, rect, false);
    let caret = if is_open {
        icon::CARET_DOWN
    } else {
        icon::CARET_RIGHT
    };
    let left = rect.left();
    glyph(ui, pos2(left + 24.5, rect.center().y), caret, 13.0, p.t1);
    let mut in_scope = is_in_scope(scope, host);
    let place = Rect::from_min_size(pos2(left + 39.0, rect.top()), vec2(15.0, rect.height()));
    let changed = flow(ui, place, 0.0, |ui| check(ui, &mut in_scope, ""))
        .hint("In scope. The tools send nothing to other hosts, and History can leave them out.")
        .changed();
    if let (true, Some(target)) = (changed, Target::from_url(&host.origin)) {
        scope.set(&target, in_scope);
    }
    let color = if in_scope { p.t0 } else { p.t2 };
    let mut place = table.cell(rect, 0);
    place.min.x = left + 62.0;
    let name = cell(
        ui,
        place,
        Align::Min,
        &host.name,
        font(W::Semi, 13.0),
        color,
    );
    if !in_scope {
        place.min.x = name.right() + 8.0;
        cell(
            ui,
            place,
            Align::Min,
            "out of scope",
            font(W::Regular, 12.0),
            p.t2,
        );
    }
    let count = thousands(host.requests);
    cell(
        ui,
        table.cell(rect, 1),
        Align::Max,
        &count,
        font(W::Regular, 13.0),
        color,
    );
    response.clicked()
}

fn endpoint_row(
    ui: &mut Ui,
    table: &Table,
    rect: Rect,
    host: &Host,
    endpoint: &Endpoint,
    is_on: bool,
    sent: usize,
) -> Option<Action> {
    let p = pal();
    let mut action = None;
    let text = if is_on { p.t0 } else { p.t1 };
    let mut place = table.cell(rect, 0);
    place.min.x = rect.left() + 62.0;
    // The name comes first, as the end is cut in a narrow window.
    let (name, kind) = match endpoint.operation.as_ref().and_then(|own| own.kind) {
        None => (endpoint.title(), ""),
        Some(kind) => {
            let name = endpoint.title().strip_prefix(kind.word());
            (name.unwrap_or(endpoint.title()).trim_start(), kind.word())
        }
    };
    let end = cell(ui, place, Align::Min, name, font(W::Mono, 12.5), p.t0).right();
    let rest = place.with_min_x(end + 9.0);
    if rest.width() > 55.0 {
        cell(ui, rest, Align::Min, kind, font(W::Regular, 12.5), p.t2);
    }
    let right = |ui: &Ui, column: usize, value: &str, size: f32, color| {
        cell(
            ui,
            table.cell(rect, column),
            Align::Max,
            value,
            font(W::Regular, size),
            color,
        )
    };
    right(ui, 1, &thousands(endpoint.requests), 13.0, text);
    // Nothing was sent that has a method.
    let is_socket = endpoint.entries.is_empty();
    if is_socket {
        let start = table.cell(rect, 2);
        let place = start.with_max_x(table.cell(rect, 6).right());
        let answers = plural(endpoint.message_answers, "answer");
        let text = say("WebSocket, {}", &[&answers]);
        cell(ui, place, Align::Min, &text, font(W::Regular, 12.5), p.t2);
    }
    for (i, method) in METHODS.iter().enumerate().filter(|_| !is_socket) {
        let space = table.cell(rect, i + 2).expand2(vec2(5.0, 0.0));
        action = method_cell(ui, space, host, endpoint, method).or(action.take());
    }
    if !endpoint.inputs.is_empty() {
        right(ui, 7, &endpoint.inputs.len().to_string(), 13.0, text);
    }
    match sent {
        0 => right(ui, 8, "not yet", 12.0, p.t2),
        n => right(ui, 8, &thousands(n), 13.0, p.t0),
    };
    let time = short_time(&endpoint.last_seen);
    let time = if time.contains(':') { &time[..5] } else { time };
    right(ui, 9, time, 12.5, if is_on { p.t0 } else { p.t2 });
    action
}

/// The answers to one method, or an empty place to try it.
fn method_cell(
    ui: &mut Ui,
    space: Rect,
    host: &Host,
    endpoint: &Endpoint,
    method: &str,
) -> Option<Action> {
    let p = pal();
    let id = ui.id().with((&host.origin, &endpoint.path, method));
    let codes = endpoint.answers.get(method);
    // The most frequent ones, as there is not room for all.
    let mut most: Vec<_> = codes.into_iter().flatten().collect();
    most.sort_by_key(|(code, count)| (std::cmp::Reverse(**count), **code));
    most.truncate(2);
    most.sort();
    let texts: Vec<_> = most
        .iter()
        .map(|(code, _)| {
            layout(
                ui,
                status_label(**code),
                font(W::MonoBold, 12.0),
                status_text(**code),
            )
        })
        .collect();
    let gap = 7.2;
    let width = texts.iter().map(|t| t.size().x + gap).sum::<f32>() - gap + 14.0;
    let place =
        Rect::from_center_size(space.center(), vec2(width.clamp(46.0, space.width()), 21.0));
    let response = ui
        .interact(place, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let rounding = Rounding::same(3.0);
    let below = pos2(place.center().x, place.bottom() + 8.0);
    if texts.is_empty() {
        let is_hovered = response.hovered() || response.has_focus();
        if is_hovered {
            let around = place.expand(1.0);
            ui.painter()
                .rect(around, rounding, p.panel, Stroke::new(2.0_f32, p.t0));
            glyph(ui, place.center(), icon::PLUS, 12.0, p.t0);
            let text = format!("Nobody has sent *{method}* here. Click to try it in Repeater.");
            tip(ui, below, Align2::CENTER_TOP, &[&text]);
        } else {
            let line = Stroke::new(1.0_f32, p.line);
            ui.painter().rect_stroke(place.shrink(0.5), rounding, line);
        }
        let newest = endpoint.newest();
        return newest
            .filter(|_| response.clicked())
            .map(|id| Action::Try(id, method.to_string()));
    }
    let fill = if response.hovered() {
        mix(p.raise, p.t0, 0.08)
    } else {
        p.raise
    };
    ui.painter().rect_filled(place, rounding, fill);
    let mut x = place.center().x - (width - 14.0) / 2.0;
    for text in texts {
        let size = text.size();
        ui.painter()
            .galley(pos2(x, place.center().y - size.y / 2.0), text, p.t0);
        x += size.x + gap;
    }
    if response.hovered() {
        let all = codes.into_iter().flatten();
        let lines: Vec<_> = all
            .map(|(code, count)| format!("*{}* {}", status_label(*code), times(*count)))
            .collect();
        tip(ui, below, Align2::CENTER_TOP, &[&lines.join(", ")]);
    }
    response.clicked().then(|| {
        let name = format!("{method} {}", endpoint.path);
        Action::Requests(name, endpoint.entries.clone())
    })
}

fn times(count: usize) -> String {
    match count {
        1 => "once".to_string(),
        n => say("{} times", &[&thousands(n)]),
    }
}

fn details(ui: &mut Ui, rect: Rect, host: &Host, endpoint: &Endpoint) -> Option<Action> {
    let p = pal();
    let mut action = None;
    let left = rect.left() + 18.0;
    let line = |y: f32, height: f32| {
        Rect::from_min_max(pos2(left, y), pos2(rect.right() - 10.0, y + height))
    };
    cell(
        ui,
        line(rect.top() + 15.0, 19.0),
        Align::Min,
        endpoint.title(),
        font(W::MonoBold, 14.0),
        p.t0,
    );
    let place = match &endpoint.operation {
        None => host.name.clone(),
        Some(_) => {
            let path = endpoint.path.split(' ').next().unwrap_or_default();
            format!("{}{path}", host.name)
        }
    };
    let is_socket = endpoint.entries.is_empty();
    let text = match is_socket {
        true => place,
        false => say(
            "{}, median {}",
            &[&place, &short_duration(endpoint.median_ms)],
        ),
    };
    cell(
        ui,
        line(rect.top() + 34.0, 16.0),
        Align::Min,
        &text,
        font(W::Regular, 12.0),
        p.t2,
    );
    let gap = if rect.width() < 315.0 { 5.0 } else { 9.0 };
    flow(ui, line(rect.top() + 62.0, 25.0), gap, |ui| {
        let is_narrow = rect.width() < 315.0;
        let show = |text: String| match is_narrow {
            true => btn(text).small(),
            false => btn(text).icon(icon::LIST_BULLETS).small(),
        };
        if !is_socket {
            let text = plural(endpoint.requests - endpoint.messages, "request");
            if ui.add(show(text)).clicked() {
                let name = format!("{}{}", host.name, endpoint.path);
                action = Some(Action::Requests(name, endpoint.entries.clone()));
            }
        }
        if let Some(newest) = endpoint.newest_message {
            let button = ui.add(show(plural(endpoint.messages, "message")));
            if button.hint("Shows the last one of them").clicked() {
                action = Some(Action::ShowMessage(newest));
            }
            let button = btn("Repeater").icon(icon::REPEAT).small();
            if is_socket && ui.add(button).clicked() {
                action = Some(Action::OpenMessage(newest));
            }
        }
        for (text, glyph_name, tool) in [
            ("Repeater", icon::REPEAT, Tool::Repeater),
            ("Intruder", icon::CROSSHAIR, Tool::Intruder),
        ] {
            if is_socket {
                break;
            }
            let clicked = ui.add(btn(text).icon(glyph_name).small()).clicked();
            if let (true, Some(id)) = (clicked, endpoint.newest()) {
                action = Some(Action::SendTo(id, tool));
            }
        }
    });
    let top = rect.top() + 99.0;
    hline(ui, rect.x_range(), top);
    let rest = Rect::from_min_max(pos2(rect.left(), top), rect.max);
    scroll(ui, "endpoint", rest, |ui, space| {
        let mut y = space.top() + 1.0;
        let part = |y: f32| Rect::from_min_max(pos2(space.left(), y), space.max);
        header(ui, part(y), "Inputs", Tone::Plain, |ui| {
            muted(ui, "values seen");
        });
        y += 40.0;
        if endpoint.inputs.is_empty() {
            cell(
                ui,
                line(y, 20.0),
                Align::Min,
                "None",
                font(W::Regular, 13.0),
                p.t2,
            );
            y += 30.0;
        }
        for (i, input) in endpoint.inputs.iter().enumerate() {
            if i > 0 {
                hline(ui, space.x_range(), y);
            }
            let count = thousands(input.count);
            let count = cell(
                ui,
                Rect::from_min_max(pos2(left, y), pos2(space.right() - 18.0, y + 48.0)),
                Align::Max,
                &count,
                font(W::Semi, 13.0),
                p.t0,
            );
            let end = count.left() - 11.0;
            let half = |from: f32, y: f32| Rect::from_min_max(pos2(from, y), pos2(end, y + 17.0));
            let name = cell(
                ui,
                half(left, y + 7.0),
                Align::Min,
                &input.name,
                font(W::Mono, 12.5),
                p.t0,
            );
            let place = half(name.right() + 3.5, y + 7.0);
            cell(
                ui,
                place,
                Align::Min,
                input.place,
                font(W::Regular, 12.0),
                p.t2,
            );
            cell(
                ui,
                half(left, y + 24.0),
                Align::Min,
                &samples(&input.samples),
                font(W::Mono, 12.0),
                p.t2,
            );
            y += 48.5;
        }
        hline(ui, space.x_range(), y);
        header(ui, part(y), "Answers", Tone::Plain, |_| {});
        y += 40.0;
        let answers = endpoint.answers.iter();
        let mut answers: Vec<_> = answers
            .flat_map(|(method, codes)| codes.iter().map(move |(code, n)| (*code, method, *n)))
            .collect();
        answers.sort();
        let most = answers.iter().map(|a| a.2).max().unwrap_or(1) as f32;
        for (code, name, count) in answers {
            let line = Rect::from_min_max(pos2(left, y), pos2(space.right() - 18.0, y + 29.0));
            method(ui, line, name);
            status(ui, line.translate(vec2(67.0, 0.0)), code);
            cell(
                ui,
                line,
                Align::Max,
                &thousands(count),
                font(W::Regular, 13.0),
                p.t0,
            );
            let room = line.width() - 99.0 - 31.0;
            let width = (count as f32 / most * room).max(3.0);
            let bar =
                Rect::from_min_size(pos2(left + 99.0, line.center().y - 4.0), vec2(width, 8.0));
            block(ui, bar, p.chart[status_class(code)]);
            y += 29.0;
        }
        if endpoint.messages > 0 {
            let line = Rect::from_min_max(pos2(left, y), pos2(space.right() - 18.0, y + 29.0));
            let name = "Over a WebSocket";
            cell(ui, line, Align::Min, name, font(W::Regular, 13.0), p.t1);
            let count = thousands(endpoint.message_answers);
            cell(ui, line, Align::Max, &count, font(W::Regular, 13.0), p.t0);
            y += 29.0;
        }
        if endpoint.failed > 0 {
            let text = match endpoint.failed {
                1 => "1 answer tells of errors, whatever its status".to_string(),
                count => format!(
                    "{} answers tell of errors, whatever their status",
                    thousands(count)
                ),
            };
            let width = space.right() - 18.0 - left;
            y += 6.0
                + paragraph(
                    ui,
                    pos2(left, y + 6.0),
                    width,
                    &text,
                    12.5,
                    status_text(500),
                );
        }
        y + 12.0
    });
    action
}

/// A few values, or what kind of values these are.
fn samples(values: &[String]) -> String {
    let words = |text: &String| text.split_whitespace().count();
    if values.iter().any(|v| words(v) > 3) {
        return "free text".into();
    }
    let shown: Vec<_> = values
        .iter()
        .take(3)
        .map(|v| if v.is_empty() { "empty" } else { v.as_str() })
        .collect();
    shown.join(", ")
}
