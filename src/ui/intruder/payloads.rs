//! Which texts go into the markers.

use super::*;

fn count_payloads(set: &PayloadSet) -> usize {
    set.payloads_text.lines().filter(|l| !l.is_empty()).count()
}

pub(super) fn payloads(ui: &mut Ui, rect: Rect, state: &mut IntruderState, positions: &[String]) {
    let p = pal();
    let IntruderState {
        payload_sets: sets,
        active_set_index: active,
        position_set_indices: assigned,
        url_encode,
        ..
    } = state;
    *active = (*active).min(sets.len().saturating_sub(1));
    let rest = header(ui, rect, "Payloads", Tone::Plain, |ui| {
        if ui.add(btn("New set").icon(icon::PLUS).small()).clicked() {
            let is_free =
                |number: &usize| sets.iter().all(|set| set.name != format!("Set {number}"));
            let number = (sets.len() + 1..).find(is_free).unwrap_or(1);
            sets.push(PayloadSet {
                name: format!("Set {number}"),
                payloads_text: String::new(),
            });
            *active = sets.len() - 1;
        }
        let trash = icon_btn(icon::TRASH).small().ghost();
        if !sets.is_empty() && ui.add(trash).on_hover_text("Delete this set").clicked() {
            sets.remove(*active);
            *active = (*active).min(sets.len().saturating_sub(1));
            let last = sets.len().saturating_sub(1);
            assigned.iter_mut().for_each(|i| *i = (*i).min(last));
        }
    });
    if sets.is_empty() {
        let hint = "Create a set and enter one payload per line.";
        return empty(ui, rest, icon::LIST_BULLETS, "No payloads yet", hint);
    }
    let left = rest.left() + 18.0;
    let mut y = rest.top() + 4.0;
    // Long lists of positions scroll, so that the payloads stay in view.
    let name_font = font(W::Mono, 12.5);
    let height = positions.len() as f32 * 32.0;
    let room = Rect::from_min_size(
        pos2(rest.left(), y),
        vec2(rest.width(), height.min((rest.height() - 200.0).max(64.0))),
    );
    scroll(ui, "intruder_positions", room, |ui, space| {
        let mut y = space.top();
        for (position, name) in positions.iter().enumerate() {
            let line = Rect::from_min_size(pos2(left, y), vec2(rest.width() - 28.0, 25.0));
            flow(ui, line, 9.0, |ui| {
                let galley = layout_cut(ui, name, name_font.clone(), p.t0, 170.0);
                galley_label(ui, galley);
                glyph_label(ui, icon::ARROW_RIGHT, 13.0, p.t1);
                let chosen = assigned[position].min(sets.len() - 1);
                let text = |set: &PayloadSet| format!("{}, {}", set.name, count_payloads(set));
                pick(
                    ui,
                    ("set", position),
                    &text(&sets[chosen]),
                    None,
                    true,
                    |ui| {
                        for (i, set) in sets.iter().enumerate() {
                            if item(ui, &text(set), i == chosen) {
                                assigned[position] = i;
                            }
                        }
                    },
                );
            });
            y += 32.0;
        }
        y
    });
    y += room.height() + if positions.is_empty() { 0.0 } else { 5.0 };

    let names: Vec<String> = sets.iter().map(|s| s.name.clone()).collect();
    let strip = Rect::from_min_size(pos2(left, y), vec2(rest.width() - 28.0, 26.0));
    if let Some(i) = plain_tabs(ui, strip, "intruder_sets", &names, *active, |ui, i| {
        rename(ui, &mut sets[i].name);
    }) {
        *active = i;
    }
    y += 34.0;

    let bottom = Rect::from_min_max(pos2(left, rest.bottom() - 34.0), rest.max);
    let list = Rect::from_min_max(pos2(rest.left(), y), pos2(rest.right(), bottom.top()));
    let used = payload_list(ui, list, *active, &mut sets[*active]);
    let line = Rect::from_min_size(
        pos2(left, (list.top() + used + 14.0).min(bottom.top() + 6.0)),
        vec2(rest.width() - 28.0, 22.0),
    );
    flow(ui, line, 0.0, |ui| {
        check(ui, url_encode, "URL-encode in URLs and forms")
    });
}

/// Shows short lists in two columns until they are clicked, then as text to
/// edit. Returns the height in use.
fn payload_list(ui: &mut Ui, rect: Rect, index: usize, set: &mut PayloadSet) -> f32 {
    const LINE: f32 = 19.5;
    let p = pal();
    let id = ui.id().with(("editing", index));
    let lines: Vec<_> = set
        .payloads_text
        .lines()
        .filter(|l| !l.is_empty())
        .collect();
    let rows = lines.len().div_ceil(2);
    let is_editing = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    if is_editing || lines.is_empty() || rows as f32 * LINE > rect.height() {
        let name = format!("payloads_{index}");
        let area = rect.translate(vec2(0.0, -8.0));
        let area = Rect::from_min_max(area.min, rect.max);
        let text = &mut set.payloads_text;
        let output = code_edit(ui, area, &name, text, Language::Plain, &Notes::default());
        if is_editing
            && ui
                .data(|d| d.get_temp::<bool>(id.with("focus")))
                .unwrap_or(false)
        {
            output.response.request_focus();
            ui.data_mut(|d| d.remove::<bool>(id.with("focus")));
        } else if output.response.lost_focus() {
            ui.data_mut(|d| d.insert_temp(id, false));
        }
        return rect.height();
    }
    let used = rows as f32 * LINE;
    let area = Rect::from_min_size(rect.min, vec2(rect.width(), used));
    let response = ui
        .interact(area, id, Sense::click())
        .on_hover_cursor(CursorIcon::Text)
        .on_hover_text("Click to edit");
    if response.clicked() {
        ui.data_mut(|d| {
            d.insert_temp(id, true);
            d.insert_temp(id.with("focus"), true);
        });
    }
    let width = (rect.width() - 36.0 + 13.0) / 2.0;
    for (i, line) in lines.iter().enumerate() {
        let x = rect.left() + 18.0 + (i / rows) as f32 * width;
        let y = rect.top() + (i % rows) as f32 * LINE;
        let number = Rect::from_min_size(pos2(x, y), vec2(22.0, LINE));
        cell(
            ui,
            number,
            Align::Max,
            &(i + 1).to_string(),
            font(W::Mono, 11.0),
            p.t2,
        );
        let text = Rect::from_min_size(pos2(x + 36.0, y), vec2(width - 50.0, LINE));
        cell(ui, text, Align::Min, line, font(W::Mono, 12.5), p.t0);
    }
    used
}
