//! The table of answers, and one of them in full.

use super::*;

pub(super) fn results(ui: &mut Ui, rect: Rect, state: &mut IntruderState, groups: &Groups) {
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
    let mut shown: Vec<usize> = (0..state.results.len())
        .filter(|i| {
            let result = &state.results[*i];
            is_shown(state, result) && !state.hidden.contains(&groups.key(result))
        })
        .collect();
    sort(state, groups, &mut shown);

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
            .position(|i| Some(state.results[*i].id) == state.selected);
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
            for (i, payload) in result.payloads.iter().enumerate() {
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

pub(super) fn is_shown(state: &IntruderState, result: &AttackResult) -> bool {
    let query = state.search_filter.to_lowercase();
    let mut payloads = result.payloads.iter().flatten();
    (state.filter_status_code.trim().is_empty()
        || matches_status(&state.filter_status_code, result.status_code))
        && !matches_status(&state.ignore_status_code, result.status_code)
        && (query.is_empty()
            || payloads.any(|payload| payload.to_lowercase().contains(&query))
            || result.length.to_string().contains(&query))
}

/// Matches lists such as `200,302` and classes such as `4xx`.
fn matches_status(list: &str, status: u16) -> bool {
    let status = status.to_string();
    list.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .any(|pattern| {
            pattern.len() == status.len()
                && pattern
                    .chars()
                    .zip(status.chars())
                    .all(|(p, s)| p == s || p.eq_ignore_ascii_case(&'x'))
        })
}

fn sort(state: &IntruderState, groups: &Groups, shown: &mut [usize]) {
    let results = &state.results;
    shown.sort_by_cached_key(|i| {
        let r = &results[*i];
        let key = match state.sort {
            SortColumn::Status => r.status_code as u64,
            SortColumn::Size => r.length as u64,
            SortColumn::Time => r.duration_ms,
            SortColumn::Rarity => groups.rank(r) as u64,
            _ => r.id as u64,
        };
        (key, r.id)
    });
    if !state.sort_ascending {
        shown.reverse();
    }
}

pub(super) fn detail(
    ui: &mut Ui,
    rect: Rect,
    state: &mut IntruderState,
    index: usize,
) -> Option<OutgoingRequest> {
    let result = &state.results[index];
    let text = match (&result.response, state.show_request) {
        (_, true) => result.request.text.clone(),
        (Ok(response), false) => message_text(&response.head, &response.body),
        (Err(error), false) => error.clone(),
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
    match &result.response {
        Err(error) if !state.show_request => {
            empty(ui, rest, icon::WARNING, "The request failed", error);
        }
        Ok(_) if !state.show_request => {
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
    let target = state.plan.as_ref()?.target.clone();
    to_repeater.then(|| OutgoingRequest {
        target,
        draft: result.request.clone(),
        entry: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_patterns() {
        assert!(matches_status("200, 4xx", 404));
        assert!(matches_status("200", 200));
        assert!(!matches_status("200,4xx", 500));
        assert!(!matches_status("", 200));
    }
}
