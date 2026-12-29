//! The table of answers, and one of them in full.

use super::*;
use crate::extract::{Place, Rule};
use crate::net::Draft;

pub(super) fn results(ui: &mut Ui, rect: Rect, state: &mut IntruderState) {
    let p = pal();
    let is_wide = rect.width() > 700.0;
    let rest = header(ui, rect, "Results", Tone::Plain, |ui| {
        let title = match state.sort {
            SortColumn::Rarity => "Rare first",
            SortColumn::Status => "By status",
            SortColumn::Size => "By size",
            SortColumn::Time => "By time",
            SortColumn::Value(_) => "By value",
            _ => "In order",
        };
        menu(ui, "sort", btn(title).small().caret(), |ui| {
            for (column, text) in [
                (SortColumn::Rarity, "Rare first"),
                (SortColumn::Id, "In the order sent"),
                (SortColumn::Status, "By status"),
                (SortColumn::Size, "By size"),
                (SortColumn::Time, "By time"),
            ] {
                if item(ui, text, state.sort == column) {
                    state.sort = column;
                    state.sort_ascending = true;
                }
            }
        });
        if ui
            .add(icon_btn(icon::COPY).small().ghost())
            .hint("Copy this table for a spreadsheet")
            .clicked()
        {
            copy(ui, as_table(state), "Table");
        }
        field(if is_wide { 150.0 } else { 110.0 })
            .search()
            .small()
            .hint("Payload or size")
            .show(ui, &mut state.search_filter);
        values_menu(ui, state);
        if is_wide {
            for (text, hint, value) in [
                ("Hide", "404,5xx", &mut state.ignore_status_code),
                ("Status", "200,3xx", &mut state.filter_status_code),
            ] {
                field(80.0).mono().small().hint(hint).show(ui, value);
                muted(ui, text);
            }
        }
    });
    if state.results.is_empty() {
        let hint = "Every request of the attack is listed here with its answer.";
        return empty(ui, rest, icon::LIST_BULLETS, "No results yet", hint);
    }
    let query = Query {
        text: state.search_filter.clone(),
        status: state.filter_status_code.clone(),
        hidden_status: state.ignore_status_code.clone(),
        hidden: state.hidden.clone(),
    };
    let is_running = state.attack.is_some();
    if !state.results.take_values(&state.rules) {
        ui.ctx().request_repaint();
    }
    let order = (state.sort, state.sort_ascending);
    let plan = state.plan.as_deref();
    let view = &mut state.view;
    if !view.update(&state.results, plan, &query, order, is_running) {
        ui.ctx().request_repaint();
    }
    let shown = &state.view.shown;

    let names = &state.columns;
    let is_narrow = rect.width() < 640.0;
    let mut widths = vec![if is_narrow { 52.0 } else { 70.0 }];
    // The last position takes the space that is left.
    widths.extend(names.iter().skip(1).map(|_| {
        if names.len() > 4 || is_narrow {
            74.0
        } else {
            130.0
        }
    }));
    widths.push(0.0);
    let rules = &state.rules;
    widths.extend(rules.iter().map(|_| if is_narrow { 74.0 } else { 130.0 }));
    widths.extend(match is_narrow {
        true => [56.0, 54.0, 70.0],
        false => [80.0, 100.0, 100.0],
    });
    let (head, body) = rest.split_top_bottom_at_y(rest.top() + 27.0);
    let table = Table::resizable(ui, "intruder", head, &widths);
    let first_value = names.len() + 1;
    let count = names.len() + rules.len();
    let titles: Vec<String> = names.iter().map(|name| own(name)).collect();
    let title_of = |rule: &Rule| match rule.name.as_str() {
        "" => "Value".to_string(),
        name => own(name),
    };
    let rules_shown: Vec<String> = rules.iter().map(title_of).collect();
    let titles = std::iter::once(("#", Some(SortColumn::Id)))
        .chain(titles.iter().map(|name| (name.as_str(), None)))
        .chain((0..rules.len()).map(|i| (rules_shown[i].as_str(), Some(SortColumn::Value(i)))))
        .chain([
            ("Status", Some(SortColumn::Status)),
            (">Size", Some(SortColumn::Size)),
            (">Time", Some(SortColumn::Time)),
        ]);
    let (mut new_sort, mut ascending) = (state.sort, state.sort_ascending);
    for (i, (title, column)) in titles.enumerate() {
        let place = table.cell(head, i);
        let Some(column) = column else {
            cell(ui, place, Align::Min, title, font(W::Medium, 12.0), p.t2);
            continue;
        };
        let direction = (state.sort == column).then_some(state.sort_ascending);
        if sort_title(ui, ("sort", i), place, title, direction) {
            ascending = !direction.unwrap_or(false);
            new_sort = column;
        }
    }
    (state.sort, state.sort_ascending) = (new_sort, ascending);
    if shown.is_empty() {
        let hint = "Change the filters above or check a group again.";
        return empty(ui, body, icon::FUNNEL, "No result matches", hint);
    }
    let mut show = None;
    if std::mem::take(&mut state.scroll_to_selected) {
        show = shown
            .iter()
            .position(|place| Some(state.results[*place].id) == state.selected);
    }
    let mut clicked = None;
    rows_to(
        ui,
        "intruder_rows",
        body,
        27.0,
        shown.len(),
        show,
        |ui, i, at| {
            let result = &state.results[shown[i]];
            let is_on = state.selected == Some(result.id);
            if row(ui, ("result", result.id), at, is_on).clicked() {
                clicked = Some(result.id);
            }
            let weak = if is_on { p.t0 } else { p.t2 };
            let mono = font(W::Mono, 12.5);
            let small = font(W::Regular, 12.5);
            cell(
                ui,
                table.cell(at, 0),
                Align::Min,
                &result.id.to_string(),
                mono.clone(),
                weak,
            );
            let payloads = plan.map_or(vec![], |plan| plan.payloads_of(result.id - 1));
            for (i, payload) in payloads.iter().enumerate() {
                let text = payload.as_deref().unwrap_or("");
                cell(
                    ui,
                    table.cell(at, i + 1),
                    Align::Min,
                    text,
                    mono.clone(),
                    p.t0,
                );
            }
            for (i, value) in result.values.iter().enumerate() {
                let text = value.as_deref().unwrap_or("");
                let text = text.lines().next().unwrap_or("");
                let place = table.cell(at, first_value + i);
                cell(ui, place, Align::Min, text, mono.clone(), p.t0);
            }
            status(ui, table.cell(at, count + 1), result.status_code);
            cell(
                ui,
                table.cell(at, count + 2),
                Align::Max,
                &short_size(result.length),
                small.clone(),
                weak,
            );
            cell(
                ui,
                table.cell(at, count + 3),
                Align::Max,
                &short_duration(result.duration_ms),
                small,
                weak,
            );
        },
    );
    if clicked.is_some() {
        state.selected = clicked;
        state.is_open = true;
    }
}

/// The rules that take values out of the answers.
fn values_menu(ui: &mut Ui, state: &mut IntruderState) {
    let p = pal();
    let title = match state.rules.len() {
        0 => "Values".to_string(),
        count => say("Values, {}", &[&count]),
    };
    let button = menu(ui, "values", btn(title).small().caret(), |ui| {
        let width = 560.0;
        ui.set_min_width(width);
        ui.spacing_mut().item_spacing.y = 6.0;
        let mut removed = None;
        for (i, rule) in state.rules.iter_mut().enumerate() {
            let (line, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
            let problem = rule.finder().err();
            flow(ui, line, 7.0, |ui| {
                field(96.0).small().hint("Name").show(ui, &mut rule.name);
                ui.push_id(i, |ui| seg(ui, &mut rule.place, &Place::ALL, true));
                let what = field((line.right() - ui.min_rect().right() - 40.0).max(60.0))
                    .mono()
                    .small()
                    .hint(rule.place.example())
                    .wrong(problem.is_some() && !rule.what.is_empty())
                    .show(ui, &mut rule.what);
                if let Some(problem) = problem {
                    what.hint(problem);
                }
                let button = ui.add(icon_btn(icon::X).small().ghost());
                if button.hint("Remove this value").clicked() {
                    removed = Some(i);
                }
            });
        }
        if let Some(i) = removed {
            state.rules.remove(i);
        }
        let (line, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
        flow(ui, line, 9.0, |ui| {
            if ui.add(btn("Add value").icon(icon::PLUS).small()).clicked() {
                state.rules.push(Rule::default());
            }
            let hint = "Or mark it in a response and press Take value.";
            ui.label(
                egui::RichText::new(t(hint))
                    .font(font(W::Regular, 12.0))
                    .color(p.t2),
            );
        });
    });
    button.hint("Shows a part of every answer in a column of its own");
}

/// What is shown, for a spreadsheet.
fn as_table(state: &IntruderState) -> String {
    let clean = |text: &str| text.replace(['\t', '\r', '\n'], " ");
    let mut out = vec!["#".to_string()];
    out.extend(state.columns.iter().map(|name| clean(name)));
    out.extend(state.rules.iter().map(|rule| clean(&rule.name)));
    out.extend(["Status", "Size", "Milliseconds"].map(String::from));
    let mut lines = vec![out.join("\t")];
    let shown = state.view.shown.iter().map(|place| &state.results[*place]);
    lines.extend(shown.map(|result| {
        let mut out = vec![result.id.to_string()];
        let payloads = match &state.plan {
            Some(plan) => plan.payloads_of(result.id - 1),
            None => vec![],
        };
        out.extend(payloads.iter().map(|p| clean(p.as_deref().unwrap_or(""))));
        let values = (0..state.rules.len()).map(|i| result.values.get(i));
        out.extend(values.map(|v| clean(v.and_then(|v| v.as_deref()).unwrap_or(""))));
        out.push(result.status_code.to_string());
        out.push(result.length.to_string());
        out.push(result.duration_ms.to_string());
        out.join("\t")
    }));
    lines.join("\n")
}

pub(super) fn detail(
    ui: &mut Ui,
    rect: Rect,
    state: &mut IntruderState,
    id: usize,
) -> Option<OutgoingRequest> {
    let result = state.results.find(id)?;
    let plan = state.plan.clone()?;
    let draft = || {
        let request = plan.request(id - 1);
        Draft::new(&request.head, &request.body)
    };
    let text = match (result.response.as_deref(), state.show_request) {
        (_, true) => draft().text,
        (Some(Ok(response)), false) => message_text(&response.head, &response.body),
        (Some(Err(error)), false) => error.clone(),
        (None, false) => String::new(),
    };
    let tone = if state.show_request {
        Tone::Request
    } else {
        Tone::Response
    };
    let mut to_repeater = false;
    let mut takes_value = false;
    let is_narrow = rect.width() < 400.0;
    let title = match is_narrow {
        true => result.id.to_string(),
        false => say("Request {}", &[&result.id]),
    };
    let rest = header(ui, rect, &title, tone, |ui| {
        let close = ui.add(icon_btn(icon::X).small().ghost());
        if close.hint("Close").clicked() {
            state.is_open = false;
        }
        let button = ui.add(icon_btn(icon::COPY).small().ghost());
        if button.hint("Copy").clicked() {
            copy(ui, text.clone(), "Message");
        }
        let button = btn(if is_narrow { "" } else { "Repeater" })
            .icon(icon::REPEAT)
            .small();
        to_repeater = ui.add(button).hint("Open in Repeater").clicked();
        if !state.show_request && !is_narrow {
            let button = ui.add(btn("Take value").small());
            let hint = "Mark a value in the response first. It then has a column in the results.";
            takes_value = button.hint(hint).clicked();
        }
        let sides = [(true, "Request"), (false, "Response")];
        seg(ui, &mut state.show_request, &sides, true);
    });
    match result.response.as_deref() {
        None if !state.show_request => {
            let hint = "The answers of this attack take too much space to keep all of them. Send the request again in Repeater.";
            empty(ui, rest, icon::FILE, "This answer was not kept", hint);
        }
        Some(Err(error)) if !state.show_request => {
            empty(ui, rest, icon::WARNING, "The request failed", error);
        }
        Some(Ok(_)) if !state.show_request => {
            let marked = crate::ui::traffic::message(ui, rest, "intruder_detail", &text);
            if takes_value {
                let rule = marked.and_then(|m| Rule::for_selection(&m.text, m.range));
                match rule {
                    Some(rule) => {
                        toast(ui.ctx(), format!("{} is a column now", rule.name));
                        state.rules.push(rule);
                    }
                    None => toast(ui.ctx(), "Mark a value in the response first"),
                }
            }
        }
        _ => {
            code_view(
                ui,
                rest,
                "intruder_detail",
                &text,
                Language::Http,
                &Notes::default(),
            );
        }
    }
    to_repeater.then(|| OutgoingRequest {
        answer: None,
        target: plan.target.clone(),
        draft: draft(),
        entry: None,
    })
}
