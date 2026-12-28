//! Who may see what: every request, sent as each user.

use egui::{pos2, vec2, Align, Rect, Ui};
use std::collections::BTreeSet;
use std::sync::Arc;

use super::graphql::path_cell;
use super::kit::*;
use super::syntax::Language;
use crate::access::{Answer, Case, Row, Verdict};
use crate::codec::json;
use crate::grpc::message_text;
use crate::models::*;
use crate::targets;

const ROW: f32 = 30.0;

/// The switch between the two parts of the page.
pub fn page_switch(ui: &mut Ui, part: &mut SessionsPart) {
    let parts = [
        (SessionsPart::Logins, "Logins"),
        (SessionsPart::Access, "Access test"),
    ];
    seg(ui, part, &parts, false);
}

/// Returns a request for another tool.
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    sessions: &mut SessionsState,
    state: &mut AccessState,
    entries: &[Arc<HttpEntry>],
    scope: &Scope,
) -> Option<(Tool, OutgoingRequest)> {
    if sessions
        .list
        .iter()
        .all(|session| session.id != state.owner)
    {
        state.owner = sessions.list.first().map_or(0, |session| session.id);
    }
    for id in state.receive() {
        if let Some(case) = state.cases.iter().find(|case| case.id == id) {
            targets::note_test(&case.target, case.path(), case.operations());
        }
    }
    let parts = split_y(rect, &[46.0, 0.0], pal().gap);
    pane(ui, parts[0], "access", |ui| {
        bar(ui, parts[0], sessions, state, entries, scope)
    });
    let rest = parts[1];
    if state.cases.is_empty() {
        pane(ui, rest, "cases", |ui| {
            let hint = "Sends requests of one user as the others, and as nobody, and compares the answers. Add them all from History, or right-click one there and choose “Test who can see it”.";
            empty(ui, rest, icon::USERS, "No request to test", hint);
        });
        return None;
    }
    let is_chosen = |state: &AccessState| {
        let row = state.chosen.and_then(|(case, _)| state.rows.get(&case));
        row.is_some_and(|row| row.answers.len() > 1)
    };
    if !is_chosen(state) {
        return pane(ui, rest, "cases", |ui| cases(ui, rest, state));
    }
    let [top, bottom] = draggable(ui, "access", rest, true, 0.45, 140.0);
    let to = pane(ui, top, "cases", |ui| cases(ui, top, state));
    let [left, right] = draggable(ui, "access_answers", bottom, false, 0.5, 260.0);
    answers(ui, left, right, state);
    to
}

fn bar(
    ui: &mut Ui,
    rect: Rect,
    sessions: &mut SessionsState,
    state: &mut AccessState,
    entries: &[Arc<HttpEntry>],
    scope: &Scope,
) {
    let mut end = rect.right();
    let right = Rect::from_min_max(rect.min, rect.max - vec2(10.0, 0.0));
    let count = state.cases.iter().filter(|case| case.is_on).count();
    let people = state.everybody(sessions);
    flow_right(ui, right, 9.0, |ui| {
        if let Some(run) = &state.run {
            let total = run.total;
            if ui.add(btn("Stop").icon(icon::STOP).danger()).clicked() {
                state.run = None;
            }
            strong(ui, format!("{} of {total}", state.rows.len()));
        } else {
            let hint = match (sessions.list.is_empty(), count, people.len()) {
                (true, ..) => "Make a session for the owner of the requests first",
                (_, 0, _) => "Tick a request first",
                (_, _, 0 | 1) => "Choose somebody to test against",
                _ => "Sends the ticked requests as everybody",
            };
            let is_ready = count > 0 && people.len() > 1 && !sessions.list.is_empty();
            let button = btn("Start test").icon(icon::PLAY).primary();
            if ui
                .add(button.enabled(is_ready))
                .on_hover_text(hint)
                .clicked()
            {
                let ctx = ui.ctx().clone();
                state.start(sessions, scope, move || ctx.request_repaint());
            }
        }
        menu(ui, "add_cases", btn("Add").icon(icon::PLUS), |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if item_icon(ui, icon::LIST_BULLETS, "One for every path in History", "") {
                let text = match state.add_from_history(entries, sessions, scope) {
                    0 => "History has nothing new from the hosts of this session".to_string(),
                    count => format!("{} added", plural(count, "request")),
                };
                toast(ui.ctx(), text);
                close_popup(ui);
            }
            if !state.cases.is_empty() && item_icon(ui, icon::TRASH, "Remove all", "") {
                state.cases.clear();
                state.rows.clear();
                state.chosen = None;
                close_popup(ui);
            }
        });
        end = ui.min_rect().left();
    });
    let left = Rect::from_min_max(rect.min + vec2(10.0, 0.0), pos2(end - 10.0, rect.bottom()));
    flow(ui, left, 9.0, |ui| {
        page_switch(ui, &mut sessions.part);
        if sessions.list.is_empty() {
            return;
        }
        ui.add_space(6.0);
        muted(ui, "Requests of");
        let owner = sessions.list.iter().find(|s| s.id == state.owner);
        let name = owner.map_or("", |session| &session.name).to_string();
        pick(ui, "owner", &name, Some(170.0), false, |ui| {
            for session in &sessions.list {
                if item(ui, &session.name, session.id == state.owner) {
                    state.owner = session.id;
                    close_popup(ui);
                }
            }
        });
        muted(ui, "sent as");
        let title = match people.len() - 1 {
            0 => "nobody else".to_string(),
            1 => "one other".to_string(),
            count => format!("{count} others"),
        };
        menu(ui, "others", btn(title).caret(), |ui| {
            let others = sessions.list.iter().map(|s| (Some(s.id), s.name.as_str()));
            for (who, name) in others.chain([(None, "No session")]) {
                if who == Some(state.owner) {
                    continue;
                }
                let is_in = !state.left_out.contains(&who);
                if item(ui, name, is_in) {
                    match is_in {
                        true => state.left_out.insert(who),
                        false => state.left_out.remove(&who),
                    };
                }
            }
        });
    });
}

/// What a cell says, how important that is, and what it means.
fn describe(row: &Row, people: &[Who], answer: &Answer) -> (String, W, egui::Color32, String) {
    let p = pal();
    let error = |reason: &String| ("failed".into(), W::Regular, status_text(0), reason.clone());
    if let Err(reason) = &answer.result {
        return error(reason);
    }
    let status = answer.status();
    match &answer.verdict {
        None => {
            let hint = "The owner got no good answer, so there is nothing to compare with";
            (status_label(status), W::Regular, p.t2, hint.into())
        }
        Some(Verdict::Refused) => (
            "refused".into(),
            W::Regular,
            p.ok,
            match status {
                200..=299 => format!("Status {status}, but with errors in the answer"),
                _ => format!("Status {status}"),
            },
        ),
        Some(Verdict::Same) if row.is_public(people) => {
            let hint = "Everybody gets this, even without a session";
            ("open to all".into(), W::Regular, p.t2, hint.into())
        }
        Some(Verdict::Same) => {
            let hint = "The same answer as for the owner, apart from what changes every time";
            ("same".into(), W::Bold, status_text(500), hint.into())
        }
        Some(Verdict::Different(alike)) => {
            let hint = format!("Status {status}. {alike} % is the same as for the owner");
            (format!("different, {alike} %"), W::Regular, p.t0, hint)
        }
    }
}

fn cases(ui: &mut Ui, rect: Rect, state: &mut AccessState) -> Option<(Tool, OutgoingRequest)> {
    let p = pal();
    let open = state.count_open();
    let waiting = state
        .cases
        .iter()
        .filter(|c| c.may_change() && !c.is_on)
        .count();
    let rest = header(ui, rect, "Requests", Tone::Plain, |ui| {
        if open > 0 {
            check(ui, &mut state.only_open, "Only these");
            let text = match open {
                1 => "1 request gives others the same answer".to_string(),
                count => format!("{count} requests give others the same answer"),
            };
            let text = layout(ui, text, font(W::Semi, 13.0), status_text(500));
            galley_label(ui, text);
        } else if waiting > 0 {
            state.only_open = false;
            let hint = "They may change data or end the session. Tick those that you want to send.";
            muted(
                ui,
                format!(
                    "{} may change something and wait for you",
                    plural(waiting, "request")
                ),
            )
            .on_hover_text(hint);
        } else {
            state.only_open = false;
        }
    });
    let names = state.names.clone();
    let mut widths = vec![36.0, 74.0, 0.0];
    let width = ((rect.width() - 460.0) / names.len().max(1) as f32).clamp(96.0, 150.0);
    widths.extend(names.iter().map(|_| width));
    let (head, body) = rest.split_top_bottom_at_y(rest.top() + 27.0);
    let table = Table::new(head.x_range(), &widths);
    let mut titles = vec!["", "Method", "Path"];
    titles.extend(names.iter().map(String::as_str));
    table.head(ui, head, &titles);

    let shown: Vec<usize> = (0..state.cases.len())
        .filter(|i| {
            let row = state.rows.get(&state.cases[*i].id);
            !state.only_open || row.is_some_and(|row| row.is_open(&state.people))
        })
        .collect();
    let hosts = state.cases.iter().map(|case| case.target.host.as_str());
    let has_hosts = hosts.collect::<BTreeSet<_>>().len() > 1;
    let mut to = None;
    let mut removed = None;
    let (rows_of, people) = (&state.rows, &state.people);
    let (list, chosen) = (&mut state.cases, &mut state.chosen);
    rows(ui, "access_cases", body, ROW, shown.len(), |ui, i, at| {
        let case = &mut list[shown[i]];
        let result = rows_of.get(&case.id);
        let is_on = chosen.is_some_and(|(id, _)| id == case.id);
        let response = row(ui, ("case", case.id), at, is_on);
        let person =
            |x: f32| (0..names.len()).find(|i| table.cell(at, 3 + i).x_range().contains(x));
        if response.clicked() {
            let place = response.interact_pointer_pos().and_then(|at| person(at.x));
            let interesting = result.and_then(|row| {
                let is_same = |a: &Answer| a.verdict == Some(Verdict::Same);
                row.answers.iter().position(is_same)
            });
            let place = place.filter(|person| *person > 0);
            *chosen = Some((case.id, place.or(interesting).unwrap_or(1)));
        }
        let tick = Rect::from_min_size(at.min + vec2(14.0, 0.0), vec2(26.0, ROW));
        place(ui, tick, ("tick", case.id), |ui| {
            let place = tick.shrink2(vec2(3.0, 0.0));
            flow(ui, place, 0.0, |ui| {
                check(ui, &mut case.is_on, "").on_hover_text(match case.may_change() {
                    true => "It may change data or end the session",
                    false => "Send this request",
                });
            });
        });
        method(ui, table.cell(at, 1), case.method());
        let mono = || font(W::Mono, 12.5);
        let color = if case.is_on || result.is_some() {
            p.t0
        } else {
            p.t2
        };
        let mut path = table.cell(at, 2);
        if has_hosts {
            let host = cell(ui, path, Align::Min, &case.target.host, mono(), p.t2);
            path.min.x = host.right();
        }
        path_cell(ui, path, case.path(), case.operations(), color);
        if let Some(reason) = result.and_then(|row| row.skipped.as_ref()) {
            let place = table.cell(at, 3).with_max_x(at.right() - 14.0);
            let text = format!("not sent, {reason}");
            cell(ui, place, Align::Min, &text, font(W::Regular, 12.5), p.t2);
        }
        let answers = result.map_or(&[][..], |row| &row.answers);
        let mut hint = format!("{}{}", case.target.url(), case.path());
        for (i, answer) in answers.iter().enumerate() {
            let place = table.cell(at, 3 + i);
            let pointer = ui.input(|input| input.pointer.hover_pos());
            let is_under = pointer.is_some_and(|at| place.expand(4.0).contains(at));
            if i == 0 {
                status(ui, place, answer.status());
                if let (Err(reason), true) = (&answer.result, is_under) {
                    hint.clone_from(reason);
                }
                continue;
            }
            let row = &rows_of[&case.id];
            let (text, weight, color, meaning) = describe(row, people, answer);
            if is_on && chosen.is_some_and(|(_, person)| person == i) {
                let line = egui::Stroke::new(1.5_f32, color);
                let y = place.center().y + 10.0;
                let width = layout(ui, text.as_str(), font(weight, 12.5), color)
                    .size()
                    .x;
                ui.painter()
                    .hline(place.left()..=place.left() + width, y, line);
            }
            cell(ui, place, Align::Min, &text, font(weight, 12.5), color);
            if is_under {
                hint = meaning;
            }
        }
        response.clone().on_hover_text(hint);
        response.context_menu(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if item_icon(ui, icon::REPEAT, "Send to Repeater", "") {
                to = Some((Tool::Repeater, outgoing(case)));
            }
            if item_icon(ui, icon::TRASH, "Remove", "") {
                removed = Some(case.id);
            }
        });
    });
    if let Some(id) = removed {
        state.cases.retain(|case| case.id != id);
        state.rows.remove(&id);
    }
    to
}

fn outgoing(case: &Case) -> OutgoingRequest {
    OutgoingRequest {
        target: case.target.clone(),
        draft: case.draft.clone(),
        entry: None,
        answer: case.answer.clone(),
    }
}

/// What the owner got beside what somebody else got.
fn answers(ui: &mut Ui, left: Rect, right: Rect, state: &mut AccessState) {
    let Some((case, person)) = state.chosen else {
        return;
    };
    let Some(row) = state.rows.get(&case) else {
        return;
    };
    let person = person.clamp(1, row.answers.len() - 1);
    let own = state.cases.iter().find(|own| own.id == case);
    let path = own.map_or("/".to_string(), |case| match case.may_change() {
        // Recorded answers of gRPC have only the numbers of the fields.
        true => String::new(),
        false => case.path().to_string(),
    });
    let text = |answer: &Answer| match &answer.result {
        Ok(response) => {
            let text = message_text(&path, false, &response.head, &response.body);
            Ok(json::indent_message(&text).unwrap_or(text))
        }
        Err(reason) => Err(reason.clone()),
    };
    let texts = [&row.answers[0], &row.answers[person]].map(text);
    let changes = match &texts {
        [Ok(own), Ok(other)] => changes_between(ui, own, other, Compared::Response),
        _ => Default::default(),
    };
    let mut close = false;
    for (i, (place, who)) in [(left, 0), (right, person)].into_iter().enumerate() {
        let answer = &row.answers[who];
        pane(ui, place, ("answer", i), |ui| {
            let title = state.names.get(who).map_or("", String::as_str);
            let title: String = title.chars().take(24).collect();
            let rest = header(ui, place, &title, Tone::Response, |ui| {
                if i == 1 {
                    let button = ui.add(icon_btn(icon::X).small().ghost());
                    close = button.on_hover_text("Close").clicked();
                }
                if answer.result.is_ok() {
                    match answer.duration.is_zero() {
                        true => muted(ui, "as recorded"),
                        false => muted(ui, short_duration(answer.duration.as_millis() as u64)),
                    };
                    status_in_row(ui, answer.status());
                }
            });
            match &texts[i] {
                Err(reason) => empty(ui, rest, icon::WARNING, "No answer", reason),
                Ok(text) => {
                    let notes = match i {
                        0 => Notes::default(),
                        _ => Notes::of(&changes, Tone::Response),
                    };
                    let id = if i == 0 { "access_own" } else { "access_other" };
                    code_view(ui, rest, id, text, Language::Http, &notes);
                }
            }
        });
    }
    if close {
        state.chosen = None;
    }
}
