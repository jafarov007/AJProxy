//! Which texts go into the markers.

use super::*;
use crate::intruder::{Change, Files, Payloads, Source};
use crate::ui::dialog;

type Content = Option<Result<Payloads, String>>;

/// How many payloads a set has, for the lists of sets.
fn amount(set: &PayloadSet, content: &Content) -> String {
    match content {
        None => "reading".into(),
        Some(Ok(payloads)) => thousands(payloads.len()),
        Some(Err(_)) if set.source == PayloadSource::File && set.file.is_empty() => {
            "no file".into()
        }
        Some(Err(_)) => "not usable".into(),
    }
}

pub(super) fn payloads(ui: &mut Ui, rect: Rect, state: &mut IntruderState, positions: &[String]) {
    let p = pal();
    let IntruderState {
        payload_sets: sets,
        active_set_index: active,
        position_set_indices: assigned,
        url_encode,
        files,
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
                ..Default::default()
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
        let hint = "Create a set of payloads. They can be typed, read from a file or counted.";
        return empty(ui, rest, icon::LIST_BULLETS, "No payloads yet", hint);
    }
    let contents: Vec<Content> = sets
        .iter()
        .map(|set| set.payloads(files, waker(ui)))
        .collect();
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
                let text =
                    |i: usize| format!("{}, {}", sets[i].name, amount(&sets[i], &contents[i]));
                pick(ui, ("set", position), &text(chosen), None, true, |ui| {
                    for i in 0..sets.len() {
                        if item(ui, &text(i), i == chosen) {
                            assigned[position] = i;
                        }
                    }
                });
            });
            y += 32.0;
        }
        y
    });
    y += room.height() + if positions.is_empty() { 0.0 } else { 5.0 };

    let names: Vec<String> = sets.iter().map(|s| s.name.clone()).collect();
    let strip = Rect::from_min_size(pos2(left, y), vec2(rest.width() - 28.0, 26.0));
    let mut end = strip.right();
    flow_right(ui, strip, 0.0, |ui| {
        let source = &mut sets[*active].source;
        let kinds = [
            (PayloadSource::List, "List"),
            (PayloadSource::File, "File"),
            (PayloadSource::Numbers, "Numbers"),
        ];
        let name = kinds.iter().find(|(kind, _)| kind == source);
        let name = name.map_or("", |(_, name)| name);
        pick(ui, "source", name, None, true, |ui| {
            for (kind, name) in kinds {
                if item(ui, name, kind == *source) {
                    *source = kind;
                }
            }
        })
        .on_hover_text("Where the payloads of this set come from");
        end = ui.min_rect().left();
    });
    let strip = strip.with_max_x(end - 8.0);
    if let Some(i) = plain_tabs(ui, strip, "intruder_sets", &names, *active, |ui, i| {
        rename(ui, &mut sets[i].name);
    }) {
        *active = i;
    }
    y += 34.0;

    let is_changed = !sets[*active].changes.is_empty();
    let space = 34.0 + if is_changed { CHANGES } else { 0.0 };
    let bottom = Rect::from_min_max(pos2(left, rest.bottom() - space), rest.max);
    let list = Rect::from_min_max(pos2(rest.left(), y), pos2(rest.right(), bottom.top()));
    let set = &mut sets[*active];
    // A click on a tab or a new source shows its content in the next frame.
    let content = contents.get(*active).unwrap_or(&None);
    let used = match set.source {
        PayloadSource::List => payload_list(ui, list, *active, set),
        PayloadSource::File => file(ui, list, set, files, content),
        PayloadSource::Numbers => numbers(ui, list, set, content),
    };
    let mut line = Rect::from_min_size(
        pos2(left, (list.top() + used + 14.0).min(bottom.top() + 6.0)),
        vec2(rest.width() - 28.0, 22.0),
    );
    if is_changed {
        changes(ui, line, &mut set.changes, content);
        line = line.translate(vec2(0.0, CHANGES));
    }
    flow_right(ui, line, 0.0, |ui| {
        menu(ui, "add_change", btn("Add step").small().caret(), |ui| {
            add_change(ui, &mut set.changes)
        })
        .on_hover_text("Changes every payload of this set before it is sent");
    });
    flow(ui, line, 0.0, |ui| {
        check(ui, url_encode, "URL-encode in URLs and forms")
    });
}

/// Height of the steps and the example below them.
const CHANGES: f32 = 54.0;

fn add_change(ui: &mut Ui, changes: &mut Vec<Change>) {
    let texts = [
        ("Text before", Change::Before(String::new())),
        ("Text after", Change::After(String::new())),
        ("Lowercase", Change::Lowercase),
        ("Uppercase", Change::Uppercase),
    ];
    for (name, change) in texts {
        if item(ui, name, false) {
            changes.push(change);
        }
    }
    // Tokens need more than a payload.
    for kind in EncodingType::ALL {
        let name = match kind.is_hash() {
            true => format!("{} hash", kind.name()),
            false => format!("{} encode", kind.name()),
        };
        if kind != EncodingType::JWT && item(ui, &name, false) {
            changes.push(Change::Encode(kind));
        }
    }
}

/// The steps in their order, and what becomes of the first payload.
fn changes(ui: &mut Ui, line: Rect, changes: &mut Vec<Change>, content: &Content) {
    let p = pal();
    let mut removed = None;
    let chips = Rect::from_min_size(line.min - vec2(0.0, 4.0), vec2(line.width(), 30.0));
    place(ui, chips, "changes", |ui| {
        egui::ScrollArea::horizontal()
            .id_source("changes")
            .show(ui, |ui| {
                let space = Rect::from_min_size(ui.max_rect().min, chips.size());
                let mut row = ui.child_ui(space, egui::Layout::left_to_right(Align::Center));
                row.spacing_mut().item_spacing = vec2(5.0, 0.0);
                for (i, change) in changes.iter_mut().enumerate() {
                    if i > 0 {
                        glyph_label(&mut row, icon::ARROW_RIGHT, 13.0, p.t1);
                    }
                    let text = |ui: &mut Ui, name, hint, text: &mut String| {
                        strong(ui, name);
                        field(76.0).mono().small().hint(hint).show(ui, text);
                    };
                    match change {
                        Change::Before(value) => text(&mut row, "Before", "admin:", value),
                        Change::After(value) => text(&mut row, "After", "!", value),
                        Change::Lowercase => drop(strong(&mut row, "Lowercase")),
                        Change::Uppercase => drop(strong(&mut row, "Uppercase")),
                        Change::Encode(kind) => drop(strong(&mut row, kind.name())),
                    }
                    let button = icon_btn(icon::X).small().ghost();
                    if row.add(button).on_hover_text("Remove this step").clicked() {
                        removed = Some(i);
                    }
                }
                let used = row.min_rect();
                ui.allocate_rect(used, Sense::hover());
            });
    });
    if let Some(i) = removed {
        changes.remove(i);
    }
    if let Some(Ok(payloads)) = content {
        if let Some(first) = payloads.get(0) {
            let changed = payloads.changed(first.clone());
            let example = line.translate(vec2(0.0, 26.0));
            let first: String = first.chars().take(24).collect();
            let text = format!("{first} is sent as {changed}");
            cell(ui, example, Align::Min, &text, font(W::Mono, 12.0), p.t1);
        }
    }
}

/// Chooses a file and shows how it starts.
fn file(
    ui: &mut Ui,
    rect: Rect,
    set: &mut PayloadSet,
    files: &mut Files,
    content: &Content,
) -> f32 {
    let p = pal();
    let line = Rect::from_min_size(rect.min + vec2(18.0, 0.0), vec2(rect.width() - 28.0, 30.0));
    flow_right(ui, line, 8.0, |ui| {
        let button = btn("Choose file").icon(icon::FOLDER_OPEN).small();
        if ui.add(button).clicked() {
            if let Some(path) = dialog::open("Payloads, one per line", ("Lists", &[])) {
                set.file = path.to_string_lossy().into_owned();
                files.check();
            }
        }
        let name = std::path::Path::new(&set.file).file_name();
        let name = name.map_or("No file chosen".into(), |name| name.to_string_lossy());
        let color = if set.file.is_empty() { p.t2 } else { p.t0 };
        let place = Rect::from_min_max(line.min, pos2(ui.min_rect().left() - 10.0, line.bottom()));
        cell(ui, place, Align::Min, &name, font(W::Semi, 13.0), color);
        if !set.file.is_empty() {
            let id = ui.id().with("file");
            ui.interact(place, id, Sense::hover())
                .on_hover_text(&set.file);
        }
    });
    let below = Rect::from_min_max(pos2(rect.left(), line.bottom() + 2.0), rect.max);
    let note = match content {
        None => "Reading the file".to_string(),
        Some(Ok(Payloads {
            source: Source::Lines(lines),
            ..
        })) => {
            let count = plural(lines.len(), "line");
            format!("{count}, {}", format_size(lines.size()))
        }
        _ if set.file.is_empty() => {
            "One payload per line. The file stays where it is, so large lists are no problem."
                .into()
        }
        _ => String::new(),
    };
    30.0 + 2.0 + content_below(ui, below, &note, content)
}

/// Numbers from one to another.
fn numbers(ui: &mut Ui, rect: Rect, set: &mut PayloadSet, content: &Content) -> f32 {
    let line = Rect::from_min_size(rect.min + vec2(18.0, 0.0), vec2(rect.width() - 28.0, 30.0));
    let is_number = |text: &str| text.trim().is_empty() || text.trim().parse::<i64>().is_ok();
    flow(ui, line, 7.0, |ui| {
        let width = ((line.width() - 110.0) / 3.0).clamp(44.0, 84.0);
        for (name, hint, value) in [
            ("From", "1", &mut set.from),
            ("To", "1000", &mut set.to),
            ("Step", "1", &mut set.step),
        ] {
            muted(ui, name);
            let is_wrong = !is_number(value);
            field(width)
                .mono()
                .small()
                .hint(hint)
                .wrong(is_wrong)
                .show(ui, value);
        }
    });
    let below = Rect::from_min_max(pos2(rect.left(), line.bottom() + 6.0), rect.max);
    let note = match content {
        Some(Ok(payloads)) => plural(payloads.len(), "number"),
        _ if set.from.is_empty() || set.to.is_empty() => {
            "Write 001 to keep the zeros in front.".into()
        }
        _ => String::new(),
    };
    30.0 + 6.0 + content_below(ui, below, &note, content)
}

/// A line about the content, the reason why there is none, and the start of
/// it. Returns the height in use.
fn content_below(ui: &mut Ui, rect: Rect, note: &str, content: &Content) -> f32 {
    let p = pal();
    let at = rect.min + vec2(18.0, 0.0);
    let width = rect.width() - 36.0;
    let (text, color) = match (note, content) {
        ("", Some(Err(reason))) => (reason.as_str(), p.chart[3]),
        (note, _) => (note, p.t2),
    };
    let mut used = paragraph(ui, at, width, text, 12.0, color) + 10.0;
    if let Some(Ok(payloads)) = content {
        let lines = ((rect.height() - used) / LINE).max(0.0) as usize;
        let shown: Vec<_> = (0..payloads.len().min(lines * 2))
            .filter_map(|i| payloads.get(i))
            .collect();
        let rows = shown.len().div_ceil(2);
        let top = rect.top() + used;
        two_columns(
            ui,
            Rect::from_min_max(pos2(rect.left(), top), rect.max),
            rows,
            &shown,
        );
        used += rows as f32 * LINE;
    }
    used
}

const LINE: f32 = 19.5;

/// Numbered texts, first down and then to the right.
fn two_columns(ui: &mut Ui, rect: Rect, rows: usize, lines: &[impl AsRef<str>]) {
    let p = pal();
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
        cell(
            ui,
            text,
            Align::Min,
            line.as_ref(),
            font(W::Mono, 12.5),
            p.t0,
        );
    }
}

/// Shows short lists in two columns until they are clicked, then as text to
/// edit. Returns the height in use.
fn payload_list(ui: &mut Ui, rect: Rect, index: usize, set: &mut PayloadSet) -> f32 {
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
    two_columns(ui, rect, rows, &lines);
    used
}
