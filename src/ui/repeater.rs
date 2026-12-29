use egui::{pos2, vec2, Align, Key, Modifiers, Rect, Stroke, Ui};
use std::sync::Arc;

use super::grpc::{comparable, view_switch, Side};
use super::intercept::draft_edit;
use super::kit::*;
use super::syntax::Language;
use crate::changes::Change;
use crate::codec::json;
use crate::models::*;
use crate::net::message::{message_text, split_text};
use crate::net::together::Spread;
use crate::net::Draft;
use crate::proxy::landing;
use crate::repeater::{as_curl, InFlight, Outgoing};
use crate::session::{self, Origin};
use crate::targets;
use crate::{graphql, grpc};

/// More would only fill the memory. The first one always stays.
const MAX_SENDS: usize = 200;

/// Returns a request for another tool.
/// What another page should do.
pub enum Wish {
    Open(Tool, OutgoingRequest),
    /// The text of a description, and its address.
    Describe(Vec<u8>, String),
    /// Asks a server of gRPC for its schema, like this request.
    AskGrpc(Outgoing),
}

pub fn render(
    ui: &mut Ui,
    rect: Rect,
    tabs: &mut Vec<RepeaterTab>,
    active: &mut usize,
    scope: &Scope,
) -> Option<Wish> {
    if tabs.is_empty() {
        tabs.push(RepeaterTab::blank(1));
    }
    *active = (*active).min(tabs.len() - 1);
    tabs.iter_mut().for_each(receive);

    let parts = split_y(rect, &[88.0, 0.0], pal().gap);
    let (top, rest) = (parts[0], parts[1]);
    let mut to = None;
    pane(ui, top, "target", |ui| {
        let (strip, bar) = top.split_top_bottom_at_y(top.top() + 42.0);
        let end = group_bar(ui, strip, tabs, *active, scope);
        if let Some(i) = tab_strip(ui, strip.with_max_x(end), tabs, active) {
            to = Some(Wish::Open(Tool::Session, outgoing(&tabs[i])));
        }
        hline(ui, bar.x_range(), bar.top());
        if let Some(tool) = target_bar(ui, bar, &mut tabs[*active], scope) {
            to = Some(Wish::Open(tool, outgoing(&tabs[*active])));
        }
    });

    let tab = &mut tabs[*active];
    let [left, rest] = draggable(ui, "repeater_sends", rest, false, 286.0, 220.0);
    let [middle, right] = draggable(ui, "repeater", rest, false, 0.5, 260.0);
    pane(ui, left, "sends", |ui| sends(ui, left, tab));
    pane(ui, middle, "request", |ui| {
        if request(ui, middle, tab) {
            to = ask_schema(ui, tab, scope).or(to.take());
        }
    });
    pane(ui, right, "response", |ui| {
        if let (true, Some(answer)) = (response(ui, right, tab), outgoing(tab).answer) {
            let request = tab.draft.to_request();
            let from = format!("{}{}", tab.target().url(), request.target());
            let body = split_text(&answer).1.as_bytes().to_vec();
            to = Some(Wish::Describe(body, from));
        }
    });

    to
}

/// A new tab with the question for everything that a server can do. For gRPC
/// that takes several requests, which are sent right away.
fn ask_schema(ui: &Ui, tab: &RepeaterTab, scope: &Scope) -> Option<Wish> {
    if super::grpc::can_edit(&tab.draft) {
        if let Some(reason) = scope.refusal(&tab.target()) {
            toast_error(ui.ctx(), reason);
            return None;
        }
        return Some(Wish::AskGrpc(Outgoing {
            number: 0,
            target: tab.target(),
            request: tab.draft.to_request(),
            with_session: !tab.without_session,
        }));
    }
    let mut request = outgoing(tab);
    request.draft.text = graphql::ask_schema(&request.draft.text)?;
    request.answer = None;
    Some(Wish::Open(Tool::Repeater, request))
}

fn outgoing(tab: &RepeaterTab) -> OutgoingRequest {
    let shown = tab.shown.and_then(|number| tab.find(number));
    let answer = shown.and_then(|send| send.answer.as_ref());
    OutgoingRequest {
        target: tab.target(),
        draft: tab.draft.clone(),
        entry: None,
        answer: answer
            .filter(|answer| !answer.is_error)
            .map(|answer| answer.numbered.as_ref().unwrap_or(&answer.text).clone()),
    }
}

fn receive(tab: &mut RepeaterTab) {
    let path = |number| {
        let send = tab.sends.iter().find(|send| send.number == number);
        send.map(|send| send.draft.to_request().target().to_string())
    };
    let waiting = tab.in_flight.iter().flat_map(|flight| flight.waiting());
    let paths: Vec<_> = waiting.map(|number| (*number, path(*number))).collect();
    let Some(flight) = &mut tab.in_flight else {
        return;
    };
    while let Some(reply) = flight.poll() {
        let duration_ms = reply.duration.as_millis() as u64;
        let answer = match reply.result {
            Ok(response) => {
                let own = paths.iter().find(|(number, _)| *number == reply.number);
                let path = own.and_then(|(_, path)| path.as_deref()).unwrap_or("/");
                let text = grpc::message_text(path, false, &response.head, &response.body);
                RepeaterAnswer {
                    numbered: grpc::is_one(&response.head)
                        .then(|| message_text(&response.head, &response.body)),
                    call: grpc::status(&response.head, &response.body),
                    indented: json::indent_message(&text),
                    text,
                    status: response.status(),
                    size: response.body.len(),
                    duration_ms,
                    is_error: false,
                    session: None,
                    spread: None,
                }
            }
            Err(error) => RepeaterAnswer::failed(error, duration_ms),
        };
        if let Some(send) = tab.sends.iter_mut().find(|s| s.number == reply.number) {
            send.answer = Some(RepeaterAnswer {
                session: reply.session,
                spread: reply.spread,
                ..answer
            });
        }
    }
    if flight.is_over() {
        tab.in_flight = None;
    }
}

/// Notes a send in the list of the tab.
fn prepare(tab: &mut RepeaterTab) -> Outgoing {
    let target = tab.target();
    let mut draft = tab.draft.clone();
    let mut request = draft.to_request();
    if tab.fix_content_length {
        request.fix_content_length();
        // The number on screen follows the one that is sent.
        if draft.binary_body.is_none() {
            draft = Draft::new(&request.head, &request.body);
            tab.draft = draft.clone();
        }
    }
    let parts = graphql::read(&request.head, &request.body);
    let operations: Vec<_> = parts.into_iter().map(|part| part.operation).collect();
    targets::note_test(&target, request.target(), &operations);
    let number = tab.sends.last().map_or(1, |s| s.number + 1);
    tab.sends.push(RepeaterSend {
        number,
        draft,
        target: target.url(),
        answer: None,
    });
    if tab.sends.len() > MAX_SENDS {
        tab.sends.remove(1);
    }
    tab.shown = Some(number);
    tab.unsent = None;
    Outgoing {
        number,
        target,
        request,
        with_session: !tab.without_session,
    }
}

fn send(ui: &Ui, tab: &mut RepeaterTab) {
    let ctx = ui.ctx().clone();
    let outgoing = prepare(tab);
    landing::note(landing::Step::Repeater);
    tab.in_flight = Some(InFlight::send(outgoing, move || ctx.request_repaint()));
}

fn send_group(ui: &Ui, tabs: &mut [RepeaterTab]) {
    let mut group: Vec<_> = tabs.iter_mut().filter(|tab| tab.in_group).collect();
    let outgoing = group.iter_mut().map(|tab| {
        let copies = tab.copies().unwrap_or(1);
        (0..copies).map(|_| prepare(tab)).collect()
    });
    let outgoing = outgoing.collect();
    let ctx = ui.ctx().clone();
    let flights = InFlight::send_together(outgoing, move || ctx.request_repaint());
    for (tab, flight) in group.into_iter().zip(flights) {
        tab.in_flight = Some(flight);
    }
}

/// How close together the requests were, in words.
fn describe_spread(spread: &Spread) -> String {
    let took = spread.took.as_micros();
    match (spread.packets, took) {
        (1, _) => format!("{} ends in one packet", spread.count),
        (_, 0..=999) => format!("{} ends within {took} µs", spread.count),
        _ => format!(
            "{} ends within {:.1} ms",
            spread.count,
            took as f64 / 1000.0
        ),
    }
}

/// Which tabs are sent at once, and the button for it. Returns where the
/// room for the tabs ends.
fn group_bar(
    ui: &mut Ui,
    rect: Rect,
    tabs: &mut [RepeaterTab],
    active: usize,
    scope: &Scope,
) -> f32 {
    let right = Rect::from_min_max(rect.min, rect.max - vec2(10.0, 0.0));
    let mut end = right.right();
    flow_right(ui, right, 7.0, |ui| {
        let group = || tabs.iter().filter(|tab| tab.in_group);
        let count: usize = group().map(|tab| tab.copies().unwrap_or(0)).sum();
        let is_busy = group().any(|tab| tab.in_flight.is_some());
        let outside = group().find_map(|tab| scope.refusal(&tab.target()));
        let is_incomplete = |tab: &RepeaterTab| tab.target_host.trim().is_empty();
        let problem = match () {
            () if is_busy => Some("Answers are still coming".to_string()),
            () if outside.is_some() => outside,
            () if group().any(is_incomplete) => Some("Enter a host in every tab first".into()),
            () if group().any(|tab| tab.copies().is_none()) => {
                Some("Each one can be sent 1 to 100 times".into())
            }
            () => None,
        };
        let spread = tabs[active]
            .shown
            .and_then(|number| tabs[active].find(number));
        let spread = spread.and_then(|send| send.answer.as_ref()?.spread);
        let has_group = count > 1 || group().count() > 1;
        if has_group {
            let button = btn(format!("Send {count} at once"))
                .icon(icon::LIGHTNING)
                .small();
            let response = ui.add(button.enabled(problem.is_none()));
            let hint = "Holds back the end of each request until the server has all the rest, and then sends all ends at the same moment";
            if response.hint(problem.as_deref().unwrap_or(hint)).clicked() {
                send_group(ui, tabs);
            }
        }
        let button = btn("At once").small().ghost().caret();
        menu(ui, "group", button, |ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            muted(ui, "Send these at the same moment, for race conditions");
            for tab in tabs.iter_mut() {
                ui.horizontal(|ui| {
                    ui.set_height(30.0);
                    let name = own(&tab.name.chars().take(26).collect::<String>());
                    check(ui, &mut tab.in_group, &name);
                    if tab.in_group {
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            muted(ui, "times");
                            let is_wrong = tab.copies().is_none();
                            field(46.0).mono().wrong(is_wrong).show(ui, &mut tab.copies);
                        });
                    }
                });
            }
        });
        if let Some(spread) = &spread {
            let hint = match spread.packets {
                1 => "The server got the ends of all requests with one packet, whatever happened on the way",
                _ => "With HTTP/2, the ends of all requests to a server fit into one packet",
            };
            muted(ui, describe_spread(spread)).hint(hint);
        }
        end = ui.min_rect().left();
    });
    end
}

/// Returns the tab that becomes a part of a login.
fn tab_strip(
    ui: &mut Ui,
    rect: Rect,
    tabs: &mut Vec<RepeaterTab>,
    active: &mut usize,
) -> Option<usize> {
    let mut to_session = None;
    let names: Vec<String> = tabs.iter().map(|t| t.name.clone()).collect();
    let count = tabs.len();
    let mut swap = None;
    let mut close = None;
    let space = Rect::from_min_max(rect.min + vec2(10.0, 0.0), rect.max - vec2(10.0, 0.0));
    let marked: Vec<bool> = tabs.iter().map(|tab| tab.in_group).collect();
    let mut join = None;
    let result = marked_tabs(
        ui,
        space,
        "repeater_tabs",
        &names,
        *active,
        &marked,
        |ui, i| {
            rename(ui, &mut tabs[i].name);
            let text = match marked[i] {
                true => "Do not send at once",
                false => "Send at once with others",
            };
            if item_icon(ui, icon::LIGHTNING, text, "") {
                join = Some(i);
            }
            if item_icon(ui, icon::COPY, "Copy request", "") {
                copy(ui, tabs[i].draft.text.clone(), "Request");
            }
            if item_icon(ui, icon::TERMINAL_WINDOW, "Copy as cURL", "") {
                copy(
                    ui,
                    as_curl(&tabs[i].target(), &tabs[i].draft),
                    "cURL command",
                );
            }
            if item_icon(ui, icon::KEY, "Use to log in", "") {
                to_session = Some(i);
            }
            if i > 0 && item_icon(ui, icon::ARROW_LEFT, "Move left", "") {
                swap = Some((i, i - 1));
            }
            if i + 1 < count && item_icon(ui, icon::ARROW_RIGHT, "Move right", "") {
                swap = Some((i, i + 1));
            }
            if item_icon(ui, icon::X, "Close", "") {
                close = Some(i);
            }
        },
    );

    if let Some(i) = join {
        tabs[i].in_group = !tabs[i].in_group;
    }
    if let Some(i) = result.select {
        *active = i;
    }
    if result.add {
        tabs.push(RepeaterTab::blank(free_number(tabs)));
        *active = tabs.len() - 1;
    }
    if let Some((from, to)) = swap {
        tabs.swap(from, to);
        if *active == from {
            *active = to;
        } else if *active == to {
            *active = from;
        }
    }
    if let Some(i) = close.or(result.close) {
        tabs.remove(i);
        if tabs.is_empty() {
            tabs.push(RepeaterTab::blank(1));
        }
        if i < *active {
            *active -= 1;
        }
        *active = (*active).min(tabs.len() - 1);
    }
    to_session.filter(|i| *i < tabs.len())
}

fn target_bar(ui: &mut Ui, rect: Rect, tab: &mut RepeaterTab, scope: &Scope) -> Option<Tool> {
    let mut to = None;
    let session = session::for_request(Origin::Repeater, &tab.target());
    let left = Rect::from_min_max(rect.min + vec2(12.0, 0.0), rect.max);
    flow(ui, left, 7.0, |ui| {
        if seg(
            ui,
            &mut tab.is_tls,
            &[(true, "HTTPS"), (false, "HTTP")],
            false,
        ) {
            tab.target_port = if tab.is_tls { "443" } else { "80" }.into();
        }
        let taken = if session.is_some() { 920.0 } else { 780.0 };
        let width = (rect.width() - taken).clamp(120.0, 300.0);
        field(width)
            .mono()
            .hint("example.com")
            .show(ui, &mut tab.target_host);
        let is_port = tab.target_port.trim().parse::<u16>().is_ok();
        field(58.0)
            .mono()
            .hint("443")
            .wrong(!is_port)
            .show(ui, &mut tab.target_port);

        // The request line decides, so that both always say the same.
        let before = protocol(&tab.draft.text).to_string();
        pick(ui, "protocol", &before, None, false, |ui| {
            for version in ["HTTP/1.1", "HTTP/2", "HTTP/3"] {
                if item(ui, version, version == before) {
                    set_protocol(&mut tab.draft.text, version);
                }
            }
        });
        ui.add_space(8.0);
        check(ui, &mut tab.fix_content_length, "Update Content-Length");
        if let Some(session) = &session {
            let name = &session.session().name;
            let shown = own(&name.chars().take(16).collect::<String>());
            let mut is_used = !tab.without_session;
            check(ui, &mut is_used, &shown)
                .hint(format!("Send it with the values of the session “{name}”"));
            tab.without_session = !is_used;
        }
    });
    let right = Rect::from_min_max(rect.min, rect.max - vec2(10.0, 0.0));
    flow_right(ui, right, 7.0, |ui| {
        if tab.in_flight.is_some() {
            if ui.add(btn("Cancel").icon(icon::X).danger()).clicked() {
                tab.in_flight = None;
                for send in tab.sends.iter_mut().filter(|send| send.answer.is_none()) {
                    send.answer = Some(RepeaterAnswer::failed("cancelled".into(), 0));
                }
            }
        } else {
            let ready = !tab.target_host.trim().is_empty();
            let button = btn("Send").icon(icon::PAPER_PLANE_RIGHT).primary();
            let response = ui.add(button.enabled(ready)).hint(if ready {
                "Ctrl+Enter"
            } else {
                "Enter a host first"
            });
            let shortcut = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
            if ready && (response.clicked() || shortcut) {
                match scope.refusal(&tab.target()) {
                    Some(reason) => toast_error(ui.ctx(), reason),
                    None => send(ui, tab),
                }
            }
        }
        if ui.add(btn("Intruder").icon(icon::CROSSHAIR)).clicked() {
            to = Some(Tool::Intruder);
        }
        let button = ui.add(icon_btn(icon::SCAN));
        let hint = "Scan this request for problems. Nothing is sent before you start it";
        if button.hint(hint).clicked() {
            to = Some(Tool::Scanner);
        }
    });
    to
}

/// What a send differs in from the one that all are compared with.
struct Line {
    old: String,
    new: String,
    note: String,
}

/// What `changes` calls the parts of a first line.
const PARTS: [&str; 3] = ["method", "path", "protocol"];

fn describe(changes: &[Change]) -> Line {
    let name = |change: &Change| match change.name.as_str() {
        "" => t("text").into_owned(),
        // The others are keys of the body or the address.
        name if PARTS.contains(&name) || name.contains(' ') => t(name).into_owned(),
        name => name.to_string(),
    };
    let first = &changes[0];
    let (old, new) = match (first.old.as_str(), first.new.as_str()) {
        (_, "") => (String::new(), "removed".to_string()),
        ("", new) => (String::new(), format!("+ {new}")),
        (old, new) => {
            let unquoted = |text: &str| text.trim_matches('"').to_string();
            (unquoted(old), unquoted(new))
        }
    };
    let note = match changes {
        [one] => own(&name(one)),
        [a, b] => say("{} and {}", &[&name(a), &name(b)]),
        [a, rest @ ..] => say("{} and {} more", &[&name(a), &rest.len()]),
        [] => unreachable!(),
    };
    Line { old, new, note }
}

fn line(ui: &Ui, tab: &RepeaterTab, send: &RepeaterSend) -> Line {
    let plain = |new: &str, note: String| Line {
        old: String::new(),
        new: new.into(),
        note,
    };
    let base = tab.against.and_then(|number| tab.find(number));
    let base = match base {
        Some(base) if base.number != send.number => {
            Some((comparable(ui, &base.draft), Some(&base.target)))
        }
        // The first one is compared with the traffic it comes from.
        _ => {
            let origin = tab.origin.as_ref().map(|(_, text)| Draft {
                text: text.clone(),
                binary_body: tab.origin_body.clone(),
            });
            origin.map(|draft| (comparable(ui, &draft), None))
        }
    };
    let Some((base, target)) = base else {
        let request = send.draft.to_request();
        return plain(request.method(), request.target().to_string());
    };
    if target.is_some_and(|target| *target != send.target) {
        return plain(&send.target, "target".into());
    }
    let changes = compare(ui, &base, &comparable(ui, &send.draft), true);
    match (changes.as_slice(), &tab.origin, tab.against) {
        ([], Some((id, _)), _) if target.is_none() => {
            plain("as captured", say("Request {}", &[&id]))
        }
        ([], _, Some(number)) => plain("no change", format!("same as send {number}")),
        ([], ..) => plain("no change", String::new()),
        (changes, ..) => describe(changes),
    }
}

fn sends(ui: &mut Ui, rect: Rect, tab: &mut RepeaterTab) {
    let p = pal();
    let rest = header(ui, rect, "Sends", Tone::Plain, |ui| {
        let button = btn("Copy as cURL").icon(icon::TERMINAL_WINDOW).small();
        if ui.add(button.ghost()).clicked() {
            copy(ui, as_curl(&tab.target(), &tab.draft), "cURL command");
        }
    });
    if tab.sends.is_empty() {
        let hint = "Every send is kept here with what you changed, so you can go back to it.";
        return empty(ui, rest, icon::PAPER_PLANE_TILT, "Nothing sent yet", hint);
    }
    let mut show = None;
    let extra = usize::from(tab.unsent.is_some());
    rows(
        ui,
        "sends",
        rest,
        53.0,
        tab.sends.len() + extra,
        |ui, i, at| {
            let is_unsent = i < extra;
            let send = (!is_unsent).then(|| &tab.sends[tab.sends.len() - 1 - (i - extra)]);
            let number = send.map(|s| s.number);
            let response = row(
                ui,
                ("send", number),
                at,
                number.is_some() && tab.shown == number,
            );
            if i > 0 {
                hline(ui, at.x_range(), at.top());
            }
            if response.clicked() {
                show = Some(number);
            }
            let half = |from: f32, to: f32, y: f32| {
                Rect::from_min_max(pos2(from, at.top() + y), pos2(to, at.top() + y + 18.0))
            };
            let (left, right) = (at.left() + 18.0, at.right() - 14.0);
            let text = number.map_or("•".to_string(), |n| n.to_string());
            let end = cell(
                ui,
                half(left, right, 9.0),
                Align::Min,
                &text,
                font(W::Mono, 12.5),
                p.t2,
            );
            let left = end.right().max(left + 7.0) + 11.0;
            let Some(send) = send else {
                cell(
                    ui,
                    half(left, right, 9.0),
                    Align::Min,
                    "not sent yet",
                    font(W::Mono, 12.5),
                    p.t0,
                );
                let note = "your last edits";
                cell(
                    ui,
                    half(left, right, 27.0),
                    Align::Min,
                    note,
                    font(W::Regular, 12.0),
                    p.t2,
                );
                return;
            };
            let (answer, detail, color) = match &send.answer {
                None => ("…".to_string(), "waiting".to_string(), p.t2),
                Some(a) if a.is_error => {
                    ("none".into(), short_duration(a.duration_ms), status_text(0))
                }
                Some(a) => {
                    let detail =
                        format!("{}, {}", short_size(a.size), short_duration(a.duration_ms));
                    match a.call.as_ref().filter(|call| !call.is_ok()) {
                        Some(call) => (call.name(), detail, status_text(call.like_http())),
                        None => (status_label(a.status), detail, status_text(a.status)),
                    }
                }
            };
            let a = cell(
                ui,
                half(left, right, 9.0),
                Align::Max,
                &answer,
                font(W::MonoBold, 12.5),
                color,
            );
            let b = cell(
                ui,
                half(left, right, 27.0),
                Align::Max,
                &detail,
                font(W::Regular, 12.0),
                p.t2,
            );
            let mut line = line(ui, tab, send);
            let session = send.answer.as_ref().and_then(|a| a.session.as_ref());
            if session.is_some_and(|(_, note)| note.was_repeated) {
                line.note = format!("logged in again, {}", line.note);
            }
            if let Some(spread) = send.answer.as_ref().and_then(|a| a.spread) {
                line.note = format!("one of {} at once", spread.count);
            }
            let mut x = left;
            if !line.old.is_empty() {
                let room = half(x, a.left() - 11.0, 9.0);
                let old = layout_cut(ui, &line.old, font(W::Mono, 12.5), p.t0, room.width() * 0.6);
                let at = pos2(x, room.center().y - old.size().y / 2.0);
                x += old.size().x;
                let y = room.center().y;
                ui.painter().galley(at, old, p.t0);
                ui.painter().hline(at.x..=x, y, Stroke::new(1.0_f32, p.t0));
                x += 7.5;
            }
            cell(
                ui,
                half(x, a.left() - 11.0, 9.0),
                Align::Min,
                &line.new,
                font(W::Mono, 12.5),
                p.t0,
            );
            cell(
                ui,
                half(left, b.left() - 11.0, 27.0),
                Align::Min,
                &line.note,
                font(W::Regular, 12.0),
                p.t2,
            );
        },
    );
    match show {
        Some(Some(number)) if tab.shown != Some(number) => {
            // Edits that were not sent are kept.
            let is_edited = tab
                .shown
                .and_then(|shown| tab.find(shown))
                .is_some_and(|s| s.draft != tab.draft);
            if is_edited {
                tab.unsent = Some(tab.draft.clone());
            }
            if let Some(send) = tab.find(number) {
                tab.draft = send.draft.clone();
                tab.shown = Some(number);
            }
        }
        Some(None) => {
            if let Some(draft) = tab.unsent.take() {
                tab.draft = draft;
            }
        }
        _ => {}
    }
}

fn compare(ui: &Ui, old: &str, new: &str, is_request: bool) -> Arc<Vec<Change>> {
    changes_between(
        ui,
        old,
        new,
        if is_request {
            Compared::Request
        } else {
            Compared::Response
        },
    )
}

/// Returns whether somebody wants the schema of the server.
fn request(ui: &mut Ui, rect: Rect, tab: &mut RepeaterTab) -> bool {
    let base = tab.against.and_then(|number| tab.find(number));
    let changes = match base {
        Some(base) => {
            let (base, own) = (comparable(ui, &base.draft), comparable(ui, &tab.draft));
            compare(ui, &base, &own, true)
        }
        None => Default::default(),
    };
    let text = base.map(|base| format!("compared with send {}", base.number));
    let mut wants_schema = false;
    let rest = header(ui, rect, "Request", Tone::Request, |ui| {
        let button = ui.add(icon_btn(icon::COPY).small().ghost());
        if button.hint("Copy request").clicked() {
            copy(ui, tab.draft.text.clone(), "Request");
        }
        view_switch(ui, &mut tab.view, &tab.draft);
        let hint = match tab.view {
            MessageView::GraphQl => "Opens a tab with the question for everything that this server can do. It goes out when you send it.",
            MessageView::Grpc if super::grpc::can_edit(&tab.draft) => "Asks the server for the names of everything that it can do, with the headers of this request. Many servers do not tell.",
            _ => "",
        };
        if !hint.is_empty() && ui.available_width() > 90.0 {
            let button = btn("Get schema").small().ghost();
            wants_schema = ui.add(button).hint(hint).clicked();
        }
        if let (Some(text), false) = (text, changes.is_empty()) {
            muted(ui, text);
        }
    });
    let notes = Notes::of(&changes, Tone::Request);
    draft_edit(
        ui,
        rest,
        "repeater_request",
        &mut tab.draft,
        Side::Request,
        tab.view,
        &notes,
    );
    wants_schema
}

/// Returns whether to open the answer as a description of an API.
fn response(ui: &mut Ui, rect: Rect, tab: &mut RepeaterTab) -> bool {
    let shown = tab.shown.and_then(|number| tab.find(number));
    let base = tab
        .against
        .filter(|number| Some(*number) != tab.shown)
        .and_then(|number| tab.find(number))
        .and_then(|send| Some((send.number, send.answer.as_ref()?)))
        .filter(|(_, answer)| !answer.is_error);
    let answer = shown.and_then(|s| s.answer.as_ref());
    let text = |answer: &RepeaterAnswer| match (&answer.indented, tab.is_raw) {
        (Some(text), false) => text.clone(),
        _ => answer.text.clone(),
    };
    let mut against = tab.against;
    let mut is_opened = false;
    let mut is_raw = tab.is_raw;
    let rest = header(ui, rect, "Response", Tone::Response, |ui| {
        if let Some(answer) = answer.filter(|a| !a.is_error) {
            let button = ui.add(icon_btn(icon::COPY).small().ghost());
            if button.hint("Copy response").clicked() {
                copy(ui, answer.text.clone(), "Response");
            }
            if answer.indented.is_some() {
                let button = ui.add(icon_btn(icon::BRACKETS_CURLY).small().ghost());
                let hint = if is_raw {
                    "Indent JSON"
                } else {
                    "Show JSON as it was sent"
                };
                if button.hint(hint).clicked() {
                    is_raw = !is_raw;
                }
            }
        }
        let body = answer.map_or("", |answer| split_text(&answer.text).1);
        if crate::openapi::looks_like_one(body.as_bytes()) {
            let button = btn("Open as API").icon(icon::BRACKETS_CURLY).small();
            let hint = "Shows everything in it as ready requests, on the page Target map";
            is_opened = ui.add(button).hint(hint).clicked();
        }
        if tab.sends.len() > 1 {
            let title = match against {
                Some(number) => format!("Against send {number}"),
                None => "Compare".to_string(),
            };
            menu(ui, "against", btn(title).small().caret(), |ui| {
                if item(ui, "Nothing", against.is_none()) {
                    against = None;
                }
                for send in tab.sends.iter().rev().take(30) {
                    let text = say("Send {}", &[&send.number]);
                    if item(ui, &text, against == Some(send.number)) {
                        against = Some(send.number);
                    }
                }
            });
        }
        if let Some(answer) = answer.filter(|a| !a.is_error) {
            let text = format!(
                "{}, {}",
                format_size(answer.size),
                short_duration(answer.duration_ms)
            );
            // The status matters more where there is no room for both.
            if ui.available_width() > 150.0 {
                muted(ui, text);
            }
            if let Some(session) = &answer.session {
                let (name, note) = session;
                let hint = match note.was_repeated {
                    true => format!("The session “{name}” was over, so it logged in again and sent the request once more"),
                    false => format!("Sent with the session “{name}”"),
                };
                glyph_label(ui, icon::KEY, 14.0, pal().t2).hint(hint);
            }
            status_in_row(ui, answer.status);
        }
    });
    match (shown, answer) {
        (Some(_), None) => {
            let waited = tab
                .in_flight
                .as_ref()
                .map_or(0, |f| f.started.elapsed().as_secs());
            empty(
                ui,
                rest,
                icon::HOURGLASS,
                "Waiting for the response",
                &say("{} s", &[&waited]),
            );
        }
        (_, Some(answer)) if answer.is_error => {
            empty(ui, rest, icon::WARNING, "The request failed", &answer.text);
        }
        (_, Some(answer)) => {
            let new = text(answer);
            let notes = match base {
                Some((_, base)) => {
                    Notes::of(&compare(ui, &text(base), &new, false), Tone::Response)
                }
                None => Notes::default(),
            };
            code_view(ui, rest, "repeater_response", &new, Language::Http, &notes);
        }
        (None, None) => {
            let hint = "Set the target and press Send, or Ctrl+Enter.";
            empty(ui, rest, icon::PAPER_PLANE_TILT, "No response yet", hint);
        }
    }
    tab.against = against;
    tab.is_raw = is_raw;
    is_opened
}

/// For the name of a new tab, so that no two are called the same.
fn free_number(tabs: &[RepeaterTab]) -> usize {
    let is_free = |number: &usize| {
        tabs.iter()
            .all(|tab| tab.name != format!("Request {number}"))
    };
    (tabs.len() + 1..).find(is_free).unwrap_or(1)
}

/// The version at the end of the request line.
fn protocol(request: &str) -> &str {
    let line = request.lines().next().unwrap_or_default();
    line.rfind(" HTTP/")
        .map_or("HTTP/1.1", |start| line[start..].trim())
}

/// Replaces the version at the end of the request line and nothing else.
fn set_protocol(request: &mut String, protocol: &str) {
    let end = request.find(['\r', '\n']).unwrap_or(request.len());
    if let Some(start) = request[..end].rfind(" HTTP/") {
        request.replace_range(start + 1..end, protocol);
    }
}

/// A short name for a request, such as `Refund 1042` for
/// `/api/orders/1042/refund`.
pub fn tab_name(path: &str, host: &str) -> String {
    let path = path.split(['?', '#']).next().unwrap_or("");
    let parts: Vec<_> = path.split('/').filter(|part| !part.is_empty()).collect();
    let is_id = |part: &&&str| crate::insight::is_id(part);
    let Some(name) = parts.iter().rev().find(|part| !is_id(part)) else {
        return host.to_string();
    };
    let mut letters = name.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    let name = format!("{}{}", first.unwrap_or_default(), letters.as_str());
    match parts.iter().rev().find(is_id) {
        Some(id) if id.len() <= 8 => format!("{name} {id}"),
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_change_only_touches_the_request_line() {
        let mut request = String::from("GET /a HTTP/1.1\r\nX: HTTP/1.1\r\n\r\nbody HTTP/1.1");
        set_protocol(&mut request, "HTTP/2");
        assert_eq!(request, "GET /a HTTP/2\r\nX: HTTP/1.1\r\n\r\nbody HTTP/1.1");
        assert_eq!(protocol(&request), "HTTP/2");
    }

    #[test]
    fn tabs_are_named_after_the_path() {
        assert_eq!(tab_name("/api/orders/1042/refund?x=1", "a"), "Refund 1042");
        assert_eq!(tab_name("/oauth/token", "a"), "Token");
        assert_eq!(tab_name("/", "a.test"), "a.test");
    }

    #[test]
    fn a_send_is_described_by_its_changes() {
        let old = "POST /orders/1 HTTP/2\r\nCookie: a=b\r\n\r\n{\n  \"x\": \"EUR\"\n}";
        let line = |new: &str| {
            let line = describe(&crate::changes::of_request(old, new));
            [line.old, line.new, line.note]
        };
        assert_eq!(line(&old.replace("EUR", "USD")), ["EUR", "USD", "x"]);
        assert_eq!(
            line(&old.replace("Cookie: a=b\r\n", "")),
            ["", "removed", "Cookie header"]
        );
        assert_eq!(
            line(&old.replace("EUR", "USD").replace("/1", "/2")),
            ["1", "2", "order in the path and x"]
        );
    }
}
