//! The table of answers, and one of them in full.

use super::*;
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
        field(if is_wide { 150.0 } else { 110.0 })
            .search()
            .small()
            .hint("Payload or size")
            .show(ui, &mut state.search_filter);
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
    widths.extend(match is_narrow {
        true => [0.0, 56.0, 54.0, 70.0],
        false => [0.0, 80.0, 100.0, 100.0],
    });
    let (head, body) = rest.split_top_bottom_at_y(rest.top() + 27.0);
    let table = Table::resizable(ui, "intruder", head, &widths);
    let count = names.len();
    let titles = std::iter::once(("#", Some(SortColumn::Id)))
        .chain(names.iter().map(|name| (name.as_str(), None)))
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
    let is_narrow = rect.width() < 400.0;
    let title = match is_narrow {
        true => result.id.to_string(),
        false => format!("Request {}", result.id),
    };
    let rest = header(ui, rect, &title, tone, |ui| {
        let close = ui.add(icon_btn(icon::X).small().ghost());
        if close.on_hover_text("Close").clicked() {
            state.is_open = false;
        }
        let button = ui.add(icon_btn(icon::COPY).small().ghost());
        if button.on_hover_text("Copy").clicked() {
            copy(ui, text.clone(), "Message");
        }
        let button = btn(if is_narrow { "" } else { "Repeater" })
            .icon(icon::REPEAT)
            .small();
        to_repeater = ui.add(button).on_hover_text("Open in Repeater").clicked();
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
            crate::ui::traffic::message(ui, rest, "intruder_detail", &text);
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
        target: plan.target.clone(),
        draft: draft(),
        entry: None,
    })
}
