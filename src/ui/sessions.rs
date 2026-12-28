//! Sessions: how to log in, what other requests get from it, and how to
//! notice that it is over.

use egui::{pos2, vec2, Align, Key, Modifiers, Rect, Sense, Ui};
use std::sync::Arc;

use super::access::page_switch;
use super::grpc::{view_switch, Side};
use super::intercept::draft_edit;
use super::kit::*;
use super::settings::controls;
use crate::extract::{Place, Rule};
use crate::models::*;
use crate::net::message::message_text;
use crate::net::Draft;
use crate::session::{self, names_in, value_in, Put, Run, Session, Shown, Spot, Step, StepId};

const PAD: f32 = 18.0;
const ROW: f32 = 38.0;

pub fn render(ui: &mut Ui, rect: Rect, state: &mut SessionsState, entries: &[Arc<HttpEntry>]) {
    state.active = state.active.min(state.list.len().saturating_sub(1));
    let parts = split_y(rect, &[88.0, 0.0], pal().gap);
    let (top, rest) = (parts[0], parts[1]);
    if state.list.is_empty() {
        let mut add = false;
        let parts = split_y(rect, &[46.0, 0.0], pal().gap);
        pane(ui, parts[0], "session", |ui| {
            let place = parts[0].with_min_x(rect.left() + 10.0);
            flow(ui, place, 0.0, |ui| page_switch(ui, &mut state.part));
        });
        let rect = parts[1];
        pane(ui, rect, "sessions", |ui| {
            let hint = "A session logs in for you and keeps the requests of Repeater, Intruder and the proxy logged in. Right-click the request that logs in, in History, and choose “Use to log in”.";
            empty(ui, rect, icon::KEY, "No session yet", hint);
            let button = Rect::from_center_size(rect.center() + vec2(0.0, 92.0), vec2(124.0, 30.0));
            place(ui, button, "add", |ui| {
                add = ui.add(btn("New session").icon(icon::PLUS)).clicked();
            });
        });
        if add {
            state.add_session();
        }
        return;
    }

    let live = session::find(state.list[state.active].id);
    let shown = live.as_ref().map(|live| live.shown()).unwrap_or_default();
    pane(ui, top, "session", |ui| {
        let (strip, bar) = top.split_top_bottom_at_y(top.top() + 42.0);
        tab_strip(ui, strip, state);
        hline(ui, bar.x_range(), bar.top());
        if let Some(session) = state.list.get_mut(state.active) {
            settings_bar(ui, bar, session, &shown);
        }
    });
    if state.active >= state.list.len() {
        return;
    }

    let [left, right] = draggable(ui, "sessions", rest, false, 396.0, 330.0);
    let [steps_place, puts_place] = draggable(ui, "sessions_left", left, true, 330.0, 150.0);
    pane(ui, steps_place, "steps", |ui| {
        steps(ui, steps_place, state, &shown)
    });
    let session = &mut state.list[state.active];
    pane(ui, puts_place, "puts", |ui| {
        scroll(ui, "session_puts", puts_place, |ui, space| {
            let y = puts(ui, space, session, &shown);
            hline(ui, space.x_range(), y);
            ended(ui, space, y + 1.0, session)
        });
    });

    let Some(chosen) = state.chosen.filter(|id| step_of(session, *id).is_some()) else {
        return pane(ui, right, "no_step", |ui| {
            let hint = "Right-click a request in History, or a tab of Repeater, and choose “Use to log in”. Requests are sent in the order of the list.";
            empty(ui, right, icon::PAPER_PLANE_TILT, "No request chosen", hint);
        });
    };
    let [messages, values_place] = draggable(ui, "sessions_right", right, true, -190.0, 120.0);
    let [request_place, answer_place] = draggable(ui, "session", messages, false, 0.5, 260.0);
    pane(ui, request_place, "request", |ui| {
        request(ui, request_place, state, chosen)
    });
    let session = &mut state.list[state.active];
    let run = run_of(&shown, chosen);
    pane(ui, answer_place, "answer", |ui| {
        answer(ui, answer_place, session, chosen, run.as_deref(), entries)
    });
    pane(ui, values_place, "values", |ui| {
        values(ui, values_place, session, chosen, run.as_deref())
    });
}

fn step_of(session: &mut Session, id: StepId) -> Option<&mut Step> {
    let list = match id.is_fresh {
        true => &mut session.fresh,
        false => &mut session.steps,
    };
    list.get_mut(id.index)
}

fn run_of(shown: &Shown, id: StepId) -> Option<Arc<Run>> {
    let runs = match id.is_fresh {
        true => &shown.fresh_runs,
        false => &shown.runs,
    };
    runs.get(id.index).cloned().flatten()
}

fn tab_strip(ui: &mut Ui, rect: Rect, state: &mut SessionsState) {
    let names: Vec<String> = state.list.iter().map(|s| s.name.clone()).collect();
    let mut close = None;
    let mut double = None;
    let left = flow(ui, rect.with_min_x(rect.left() + 10.0), 0.0, |ui| {
        page_switch(ui, &mut state.part);
        ui.min_rect().right() + 12.0
    });
    let space = Rect::from_min_max(pos2(left, rect.top()), rect.max - vec2(10.0, 0.0));
    let list = &mut state.list;
    let result = tabs(ui, space, "session_tabs", &names, state.active, |ui, i| {
        rename(ui, &mut list[i].name);
        if item_icon(ui, icon::COPY, "Duplicate", "") {
            double = Some(i);
        }
        if item_icon(ui, icon::TRASH, "Delete", "") {
            close = Some(i);
        }
    });
    if let Some(i) = result.select {
        (state.active, state.chosen) = (i, None);
    }
    if result.add {
        state.add_session();
    }
    if let Some(copy) = double.map(|i| state.list[i].clone()) {
        let new = state.add_session();
        *new = Session {
            id: new.id,
            name: format!("{} copy", copy.name),
            ..copy
        };
    }
    if let Some(i) = close.or(result.close) {
        state.list.remove(i);
        if i < state.active || state.active == state.list.len() {
            state.active = state.active.saturating_sub(1);
        }
        state.chosen = None;
    }
}

fn settings_bar(ui: &mut Ui, rect: Rect, session: &mut Session, shown: &Shown) {
    let p = pal();
    let mut end = rect.right();
    let right = Rect::from_min_max(rect.min, rect.max - vec2(10.0, 0.0));
    flow_right(ui, right, 9.0, |ui| {
        let ready = !session.steps.is_empty() && !shown.is_logging_in;
        let button = btn("Log in").icon(icon::KEY).primary();
        let response = ui.add(button.enabled(ready)).on_hover_text(if ready {
            "Ctrl+Enter. Requests also log in by themselves when they have to."
        } else {
            "Add the request that logs in first"
        });
        let shortcut = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        if ready && (response.clicked() || shortcut) {
            if let Some(live) = session::find(session.id) {
                live.change(session);
                std::thread::spawn(move || live.log_in_now());
            }
        }
        let (glyph_name, text, color, detail) = match &shown.outcome {
            _ if shown.is_logging_in => (icon::HOURGLASS, "Logging in", p.t2, String::new()),
            _ if session.steps.is_empty() => return,
            None => (
                icon::CIRCLE_DASHED,
                "Not logged in yet",
                p.t2,
                String::new(),
            ),
            Some(Ok(())) => {
                let mut held: Vec<&str> = shown.values.keys().map(String::as_str).collect();
                held.extend(shown.cookies.iter().map(String::as_str));
                let detail = match held.is_empty() {
                    true => "No value and no cookie was found".into(),
                    false => format!("Holds {}", held.join(", ")),
                };
                (icon::CHECK_CIRCLE, "Logged in", p.ok, detail)
            }
            Some(Err(reason)) => {
                let more = match shown.gave_up {
                    true => ". There is no other try until you log in, as many wrong ones could lock the account.",
                    false => "",
                };
                (
                    icon::WARNING,
                    "Login failed",
                    status_text(500),
                    format!("{reason}{more}"),
                )
            }
        };
        let mut text = muted(ui, text);
        glyph_label(ui, glyph_name, 16.0, color);
        if !detail.is_empty() {
            text = text.on_hover_text(detail);
        }
        if text.clicked() {
            text.request_focus();
        }
        end = ui.min_rect().left();
    });
    let left = Rect::from_min_max(rect.min + vec2(12.0, 0.0), pos2(end - 10.0, rect.bottom()));
    flow(ui, left, 9.0, |ui| {
        toggle(ui, &mut session.is_on, false).on_hover_text("Use this session");
        muted(ui, "for");
        // Those that it already talks to are the likely ones.
        let mut used: Vec<String> = session
            .steps
            .iter()
            .map(|step| step.target.host.clone())
            .collect();
        used.sort_unstable();
        used.dedup();
        let offer = Offer {
            title: "Used to log in",
            hosts: used,
        };
        hosts_menu(
            ui,
            "session",
            "choose hosts",
            &mut session.hosts,
            Some(offer),
        )
        .on_hover_text("Only these hosts get the values");
        ui.add_space(3.0);
        muted(ui, "in");
        check(ui, &mut session.in_repeater, "Repeater");
        check(ui, &mut session.in_intruder, "Intruder");
        check(ui, &mut session.in_proxy, "Proxy")
            .on_hover_text("Also changes the requests of the browser");
    });
}

fn steps(ui: &mut Ui, rect: Rect, state: &mut SessionsState, shown: &Shown) {
    enum Line {
        Title(&'static str, &'static str),
        Step(StepId),
    }

    let p = pal();
    let session = &mut state.list[state.active];
    let mut add = false;
    let rest = header(ui, rect, "Requests", Tone::Plain, |ui| {
        let button = btn("Add").icon(icon::PLUS).small();
        let hint = "An empty request. Those from History and Repeater are easier.";
        add = ui.add(button).on_hover_text(hint).clicked();
    });
    let mut lines = vec![Line::Title("To log in", "one after the other")];
    let ids = |is_fresh, count: usize| {
        (0..count).map(move |index| Line::Step(StepId { is_fresh, index }))
    };
    lines.extend(ids(false, session.steps.len()));
    if !session.fresh.is_empty() {
        let hint = "for values that work only once";
        lines.push(Line::Title("Before every request", hint));
        lines.extend(ids(true, session.fresh.len()));
    }
    enum Change {
        Move(StepId, usize),
        Turn(StepId),
        Remove(StepId),
    }
    let mut change = None;
    scroll(ui, "session_steps", rest, |ui, space| {
        let mut y = space.top();
        for line in &lines {
            let id = match line {
                Line::Title(title, hint) => {
                    let at = Rect::from_min_size(
                        pos2(space.left() + PAD, y),
                        vec2(space.width() - 2.0 * PAD, 26.0),
                    );
                    let title = cell(ui, at, Align::Min, title, font(W::Semi, 12.5), p.t1);
                    let at = at.with_min_x(title.right() + 8.0);
                    cell(ui, at, Align::Min, hint, font(W::Regular, 12.0), p.t2);
                    y += 26.0;
                    continue;
                }
                Line::Step(id) => *id,
            };
            let count = match id.is_fresh {
                true => session.fresh.len(),
                false => session.steps.len(),
            };
            let at = Rect::from_min_size(pos2(space.left(), y), vec2(space.width(), 53.0));
            y += 53.0;
            let Some(step) = step_of(session, id) else {
                continue;
            };
            let response = row(ui, id, at, state.chosen == Some(id));
            hline(ui, at.x_range(), at.top());
            if response.clicked() {
                state.chosen = Some(id);
            }
            step_row(ui, at, id, step, run_of(shown, id).as_deref());
            response.context_menu(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if id.index > 0 && item_icon(ui, icon::ARROW_UP, "Move up", "") {
                    change = Some(Change::Move(id, id.index - 1));
                }
                if id.index + 1 < count && item_icon(ui, icon::ARROW_DOWN, "Move down", "") {
                    change = Some(Change::Move(id, id.index + 1));
                }
                let text = match id.is_fresh {
                    true => "Send only to log in",
                    false => "Send before every request",
                };
                if item_icon(ui, icon::REPEAT, text, "") {
                    change = Some(Change::Turn(id));
                }
                if item_icon(ui, icon::TRASH, "Remove", "") {
                    change = Some(Change::Remove(id));
                }
            });
        }
        if session.steps.is_empty() {
            let at = pos2(space.left() + PAD, y + 2.0);
            let hint = "Right-click a request in History, or a tab of Repeater, and choose “Use to log in”.";
            y += paragraph(ui, at, space.width() - 2.0 * PAD, hint, 12.5, p.t2) + 12.0;
        }
        y
    });
    if add {
        let host = session.hosts.split(',').next().unwrap_or("").trim();
        // Nothing is sent before somebody says where to.
        let host = host.trim_start_matches("*.");
        let text = format!("GET /login HTTP/1.1\r\nHost: {host}\r\nAccept: */*\r\n\r\n");
        let step = Step {
            target: Target::from_url(&format!("https://{host}")).unwrap_or_default(),
            draft: Draft {
                text,
                binary_body: None,
            },
            ..Default::default()
        };
        state.add_step(step);
        return;
    }
    let Some(change) = change else {
        return;
    };
    let (Change::Move(id, _) | Change::Turn(id) | Change::Remove(id)) = change;
    let (list, other) = match id.is_fresh {
        true => (&mut session.fresh, &mut session.steps),
        false => (&mut session.steps, &mut session.fresh),
    };
    let step = list.remove(id.index);
    state.chosen = match change {
        Change::Move(_, to) => {
            list.insert(to, step);
            Some(StepId { index: to, ..id })
        }
        Change::Turn(_) => {
            other.push(step);
            Some(StepId {
                is_fresh: !id.is_fresh,
                index: other.len() - 1,
            })
        }
        Change::Remove(_) => None,
    };
}

fn step_row(ui: &Ui, at: Rect, id: StepId, step: &Step, run: Option<&Run>) {
    let p = pal();
    let half = |from: f32, to: f32, y: f32| {
        Rect::from_min_max(pos2(from, at.top() + y), pos2(to, at.top() + y + 18.0))
    };
    let (left, right) = (at.left() + PAD, at.right() - 14.0);
    let (answer, time, color) = match run.map(|run| (&run.result, run.duration)) {
        None => (String::new(), "not sent yet".to_string(), p.t2),
        Some((Err(_), time)) => (
            "none".into(),
            short_duration(time.as_millis() as u64),
            status_text(0),
        ),
        Some((Ok(response), time)) => (
            status_label(response.status()),
            short_duration(time.as_millis() as u64),
            status_text(response.status()),
        ),
    };
    let mono = || font(W::Mono, 12.5);
    let small = || font(W::Regular, 12.0);
    let number = (id.index + 1).to_string();
    let number = cell(
        ui,
        half(left, right, 9.0),
        Align::Min,
        &number,
        mono(),
        p.t2,
    );
    let left = number.right().max(left + 7.0) + 11.0;
    let answer_place = half(left, right, 9.0);
    let mut room = right;
    if !answer.is_empty() {
        let bold = font(W::MonoBold, 12.5);
        room = cell(ui, answer_place, Align::Max, &answer, bold, color).left() - 11.0;
    }
    let time = cell(
        ui,
        half(left, right, 27.0),
        Align::Max,
        &time,
        small(),
        p.t2,
    );

    let mut words = step.draft.text.split_whitespace();
    let (name, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let (method_font, method_color) = method_font(name);
    let name = cell(
        ui,
        half(left, room, 9.0),
        Align::Min,
        name,
        method_font,
        method_color,
    );
    let path_place = half(name.right() + 9.0, room, 9.0);
    cell(ui, path_place, Align::Min, path, mono(), p.t0);

    // What went wrong matters more than where it was sent.
    let missing = run.and_then(|run| run.values.iter().find(|(_, value)| value.is_none()));
    let names: Vec<&str> = step.rules.iter().map(|rule| rule.name.as_str()).collect();
    let (text, color) = match missing {
        Some((name, _)) => (format!("{name} was not found"), status_text(500)),
        None if names.is_empty() => (step.target.host.clone(), p.t2),
        None => (format!("gives {}", names.join(", ")), p.t2),
    };
    let place = half(left, time.left() - 11.0, 27.0);
    cell(ui, place, Align::Min, &text, small(), color);
}

/// A title in a pane with several parts, and a small button beside it.
fn part(ui: &mut Ui, space: Rect, y: f32, title: &str, hint: &str, button: &str) -> (f32, bool) {
    let mut clicked = false;
    let place = Rect::from_min_size(
        pos2(space.left(), y + 7.0),
        vec2(space.width() - 10.0, 26.0),
    );
    if !button.is_empty() {
        flow_right(ui, place, 0.0, |ui| {
            clicked = ui
                .add(btn(button).icon(icon::PLUS).small())
                .on_hover_text(hint)
                .clicked();
        });
    }
    let at = Rect::from_min_size(
        pos2(space.left() + PAD, y + 7.0),
        vec2(space.width() - 2.0 * PAD, 26.0),
    );
    cell(ui, at, Align::Min, title, font(W::Wide, 13.5), pal().t0);
    (y + 40.0, clicked)
}

/// What other requests get. Returns where it ends.
fn puts(ui: &mut Ui, space: Rect, session: &mut Session, shown: &Shown) -> f32 {
    let hint = "Puts a value into every request";
    let (mut y, add) = part(ui, space, space.top(), "Requests get", hint, "Add");
    let line = |y: f32| {
        Rect::from_min_size(
            pos2(space.left() + PAD, y),
            vec2(space.width() - 2.0 * PAD, 26.0),
        )
    };
    flow(ui, line(y), 0.0, |ui| {
        check(ui, &mut session.keeps_cookies, "The cookies of the login")
            .on_hover_text("Each one only where the server wants it");
    });
    y += 32.0;
    let rules = session
        .steps
        .iter()
        .chain(&session.fresh)
        .flat_map(|step| &step.rules);
    let known: Vec<String> = rules.map(|rule| rule.name.trim().to_string()).collect();
    let mut removed = None;
    for (i, put) in session.puts.iter_mut().enumerate() {
        controls(
            ui,
            space,
            y,
            |ui| {
                let button = ui.add(icon_btn(icon::TRASH).small().ghost());
                if button.on_hover_text("Remove").clicked() {
                    removed = Some(i);
                }
            },
            |ui, width| {
                let name = Spot::ALL.iter().find(|(spot, _)| *spot == put.spot);
                let name = name.map_or("", |(_, name)| *name);
                pick(ui, ("spot", i), name, Some(100.0), false, |ui| {
                    for (spot, name) in Spot::ALL {
                        if item(ui, name, put.spot == spot) {
                            put.spot = spot;
                            close_popup(ui);
                        }
                    }
                })
                .on_hover_text("Parameters are only replaced where a request has them, in the URL, a form or JSON");
                field(width - 100.0 - 9.0)
                    .mono()
                    .hint("Name")
                    .show(ui, &mut put.name);
            },
        );
        y += ROW - 4.0;
        controls(
            ui,
            space,
            y,
            |ui| {
                ui.add_space(25.0);
            },
            |ui, width| {
                let unknown = names_in(&put.value)
                    .into_iter()
                    .find(|name| !known.iter().any(|known| known == name))
                    .map(String::from);
                let response = field(width)
                    .mono()
                    .hint("{{token}}")
                    .wrong(unknown.is_some())
                    .show(ui, &mut put.value);
                if let Some(unknown) = unknown {
                    response.on_hover_text(format!("No request gives a value called {unknown}"));
                } else if let Some(value) = names_in(&put.value)
                    .first()
                    .and_then(|n| shown.values.get(*n))
                {
                    response.on_hover_text(format!("Now {}", start_of(value)));
                }
            },
        );
        y += ROW + 6.0;
    }
    if let Some(i) = removed {
        session.puts.remove(i);
    }
    if add {
        let value = known.last().map(|name| format!("Bearer {{{{{name}}}}}"));
        session.puts.push(Put {
            spot: Spot::Header,
            name: if value.is_some() { "Authorization" } else { "" }.into(),
            value: value.unwrap_or_default(),
        });
    }
    let hint = "In Repeater and Intruder you can also write {{name}} anywhere in a request.";
    let at = pos2(space.left() + PAD, y + 3.0);
    y + paragraph(ui, at, space.width() - 2.0 * PAD, hint, 12.0, pal().t2) + 15.0
}

fn start_of(value: &str) -> String {
    match value.char_indices().nth(120) {
        Some((end, _)) => format!("{}…", &value[..end]),
        None => value.to_string(),
    }
}

/// When to log in again. Returns where it ends.
fn ended(ui: &mut Ui, space: Rect, y: f32, session: &mut Session) -> f32 {
    let (mut y, _) = part(ui, space, y, "Log in again when", "", "");
    let ended = &mut session.ended;
    let is_wrong = ended.statuses().any(|status| status.is_none());
    let lines: [(&str, &mut String, &str, bool); 3] = [
        ("the status is", &mut ended.statuses, "401, 419", is_wrong),
        ("it leads to", &mut ended.location, "/login", false),
        ("the answer has", &mut ended.text, "Please sign in", false),
    ];
    for (name, value, hint, is_wrong) in lines {
        let place = Rect::from_min_size(
            pos2(space.left() + PAD, y),
            vec2(space.width() - 2.0 * PAD, ROW - 4.0),
        );
        let label = place.with_max_x(place.left() + 100.0);
        cell(
            ui,
            label,
            Align::Min,
            name,
            font(W::Regular, 13.0),
            pal().t1,
        );
        let place = place.with_min_x(label.right());
        flow(ui, place, 0.0, |ui| {
            field(place.width())
                .mono()
                .hint(hint)
                .wrong(is_wrong)
                .show(ui, value);
        });
        y += ROW - 4.0;
    }
    let hint = "The refused request is then sent once more.";
    let at = pos2(space.left() + PAD, y + 5.0);
    y + paragraph(ui, at, space.width() - 2.0 * PAD, hint, 12.0, pal().t2) + 16.0
}

fn address_of(target: &Target) -> String {
    match target.host.is_empty() {
        true => String::new(),
        false => target.url(),
    }
}

fn request(ui: &mut Ui, rect: Rect, state: &mut SessionsState, id: StepId) {
    let session = &mut state.list[state.active];
    let session_id = session.id;
    let Some(step) = step_of(session, id) else {
        return;
    };
    let written = state.address.as_ref().filter(|(of, _)| *of == id);
    let mut address = written.map_or_else(|| address_of(&step.target), |(_, text)| text.clone());
    let view = &mut state.view;
    let mut now = None;
    let rest = header(ui, rect, "Request", Tone::Request, |ui| {
        view_switch(ui, view, &step.draft);
        let width = (ui.available_width() - 14.0).clamp(80.0, 230.0);
        let target = Target::from_url(address.trim());
        let response = field(width)
            .mono()
            .small()
            .hint("https://example.com")
            .wrong(target.is_none())
            .show(ui, &mut address);
        if response.changed() {
            step.target = Target::from_url(address.trim()).unwrap_or(step.target.clone());
        }
        if response.has_focus() {
            now = Some((id, address.clone()));
        }
    });
    state.address = now;
    let name = format!("session_{session_id}_{}_{}", id.is_fresh, id.index);
    draft_edit(
        ui,
        rest,
        &name,
        &mut step.draft,
        Side::Request,
        state.view,
        &Notes::default(),
    );
}

/// The answer of the last login, or else the recorded one.
fn shown_answer(step: &Step, run: Option<&Run>) -> Option<String> {
    match run.map(|run| &run.result) {
        Some(Ok(response)) => Some(message_text(&response.head, &response.body)),
        _ => step.answer.clone(),
    }
}

fn answer(
    ui: &mut Ui,
    rect: Rect,
    session: &mut Session,
    id: StepId,
    run: Option<&Run>,
    entries: &[Arc<HttpEntry>],
) {
    let Some(step) = step_of(session, id) else {
        return;
    };
    let recorded = step.answer.clone();
    let text = shown_answer(step, run);
    let error = run.and_then(|run| run.result.as_ref().err());
    let mut takes_value = false;
    let rest = header(ui, rect, "Response", Tone::Response, |ui| {
        if text.is_none() || error.is_some() {
            return;
        }
        let button = ui.add(btn("Take value").small().primary());
        let hint = "Mark a value in the response first. It is then taken out of every new answer, and goes where the recorded traffic had it.";
        takes_value = button.on_hover_text(hint).clicked();
        match run {
            None => drop(muted(ui, "as recorded")),
            Some(run) => {
                if let Ok(response) = &run.result {
                    if ui.available_width() > 110.0 {
                        muted(ui, short_duration(run.duration.as_millis() as u64));
                    }
                    status_in_row(ui, response.status());
                }
            }
        }
    });
    if let Some(error) = error {
        return empty(ui, rest, icon::WARNING, "The request failed", error);
    }
    let Some(text) = text else {
        let hint = "Press Log in to send the requests and see their answers.";
        return empty(ui, rest, icon::PAPER_PLANE_TILT, "Not sent yet", hint);
    };
    let marked = super::traffic::message(ui, rest, "session_answer", &text);
    if !takes_value {
        return;
    }
    let marked = marked.and_then(|marked| {
        let value = marked.text.get(marked.range.clone())?.to_string();
        Some((Rule::for_selection(&marked.text, marked.range)?, value))
    });
    let Some((rule, value)) = marked else {
        return toast(ui.ctx(), "Mark a value in the response first");
    };
    // The other requests were recorded with the value from back then.
    let old = recorded.and_then(|answer| value_in(&rule, &answer));
    let entries = entries.iter().rev().map(|entry| &**entry);
    let (name, linked) = session.take(id, rule, &old.unwrap_or(value), entries);
    toast(ui.ctx(), linked.tell(&name));
}

/// What the rules find, remembered until something changes.
fn found(ui: &Ui, step: &Step, run: Option<&Run>) -> Arc<Vec<Option<String>>> {
    type Cached = (u64, Arc<Vec<Option<String>>>);

    let answer = shown_answer(step, run);
    let rules: Vec<_> = step
        .rules
        .iter()
        .map(|rule| (rule.place as u8, &rule.what))
        .collect();
    let key = egui::util::hash((&answer, rules));
    let id = ui.id().with("found");
    if let Some((_, found)) = ui
        .data(|d| d.get_temp::<Cached>(id))
        .filter(|(old, _)| *old == key)
    {
        return found;
    }
    let find = |rule: &Rule| value_in(rule, answer.as_deref()?);
    let found = Arc::new(step.rules.iter().map(find).collect::<Vec<_>>());
    ui.data_mut(|d| d.insert_temp::<Cached>(id, (key, found.clone())));
    found
}

fn values(ui: &mut Ui, rect: Rect, session: &mut Session, id: StepId, run: Option<&Run>) {
    let p = pal();
    let Some(step) = step_of(session, id) else {
        return;
    };
    let mut add = false;
    let rest = header(ui, rect, "Values from this answer", Tone::Plain, |ui| {
        add = ui.add(btn("Add").icon(icon::PLUS).small()).clicked();
    });
    if add {
        step.rules.push(Rule::default());
    }
    if step.rules.is_empty() {
        let hint = "Mark a token in the response and press Take value. Cookies are kept anyway.";
        let at = pos2(rest.left() + PAD, rest.top() + 2.0);
        paragraph(ui, at, rest.width() - 2.0 * PAD, hint, 12.5, p.t2);
        return;
    }
    let found = found(ui, step, run);
    let has_answer = shown_answer(step, run).is_some();
    let mut removed = None;
    scroll(ui, "session_values", rest, |ui, space| {
        let mut y = space.top();
        for (i, rule) in step.rules.iter_mut().enumerate() {
            let problem = rule.finder().err();
            controls(
                ui,
                space,
                y,
                |ui| {
                    let button = ui.add(icon_btn(icon::TRASH).small().ghost());
                    if button.on_hover_text("Remove").clicked() {
                        removed = Some(i);
                    }
                },
                |ui, width| {
                    field(120.0).mono().hint("Name").show(ui, &mut rule.name);
                    let name = Place::ALL.iter().find(|(place, _)| *place == rule.place);
                    let name = name.map_or("", |(_, name)| *name);
                    pick(ui, ("place", i), name, Some(92.0), false, |ui| {
                        for (place, name) in Place::ALL {
                            if item(ui, name, rule.place == place) {
                                rule.place = place;
                                close_popup(ui);
                            }
                        }
                    });
                    let rest = width - 120.0 - 92.0 - 3.0 * 9.0;
                    let what = field((rest * 0.5).floor())
                        .mono()
                        .hint(rule.place.example())
                        .wrong(problem.is_some() && !rule.what.is_empty())
                        .show(ui, &mut rule.what);
                    if let Some(problem) = &problem {
                        what.on_hover_text(problem);
                    }
                    let (at, response) =
                        ui.allocate_exact_size(vec2((rest * 0.5).floor(), 26.0), Sense::hover());
                    let (text, color) = match found.get(i).cloned().flatten() {
                        Some(value) => {
                            response.on_hover_text(start_of(&value));
                            (value, p.t0)
                        }
                        None if has_answer && problem.is_none() => {
                            ("not found".to_string(), status_text(500))
                        }
                        None => (String::new(), p.t2),
                    };
                    // Long values are cut anyway, so nobody has to lay them out.
                    let text = start_of(text.lines().next().unwrap_or(""));
                    cell(ui, at, Align::Min, &text, font(W::Mono, 12.5), color);
                },
            );
            y += ROW;
        }
        y + 4.0
    });
    if let Some(i) = removed {
        step.rules.remove(i);
    }
}
