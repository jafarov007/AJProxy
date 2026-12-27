use std::sync::Arc;

use egui::text::LayoutJob;
use egui::{
    pos2, vec2, Align, CursorIcon, Rect, Rounding, ScrollArea, Sense, TextEdit, TextFormat, Ui,
};

use super::kit::*;
use super::syntax::Language;
use crate::codec::{self, json, jwt};
use crate::models::*;
use crate::net::message::hex_dump;

pub fn render(ui: &mut Ui, rect: Rect, state: &mut DecoderState, entries: &[Arc<HttpEntry>]) {
    if !state.is_manual && !state.is_encoding {
        let steps = codec::find_steps(&state.input);
        if steps != state.steps {
            state.steps = steps;
            state.selected = None;
        }
    }
    let results = run(state);
    let gap = pal().gap;
    let parts = split_y(rect, &[70.0, 0.0], gap);
    pane(ui, parts[0], "steps", |ui| {
        steps(ui, parts[0], state, &results)
    });
    // The steps may be others now.
    let results = run(state);

    let [left, right] = draggable(ui, "decoder", parts[1], false, 470.0, 260.0);
    let [top, bottom] = draggable(ui, "decoder_right", right, true, 330.0, 130.0);

    let shown = state.selected.unwrap_or(usize::MAX).min(results.len());
    let result = match shown.checked_sub(1) {
        Some(step) => results[step].clone(),
        None => Ok(state.input.clone().into_bytes()),
    };
    // What a token says is shown for the step that opened it.
    let before = match shown {
        0 | 1 => Some(state.input.as_bytes()),
        n => results[n - 2].as_deref().ok(),
    };
    let is_token_step =
        shown > 0 && !state.is_encoding && state.steps[shown - 1] == EncodingType::JWT;
    let token = if is_token_step {
        before
    } else {
        result.as_deref().ok()
    }
    .and_then(|bytes| std::str::from_utf8(bytes).ok())
    .and_then(|text| jwt::parse(text).ok());

    pane(ui, left, "input", |ui| {
        input(ui, left, state, token.as_ref(), &result)
    });
    pane(ui, top, "output", |ui| {
        let opened = token.as_ref().filter(|_| is_token_step);
        output(ui, top, state, &result, opened);
    });
    pane(ui, bottom, "facts", |ui| match (&token, &result) {
        (Some(token), _) => token_facts(ui, bottom, state, token, entries),
        (None, Ok(bytes)) => facts(ui, bottom, bytes),
        (None, Err(_)) => {
            header(ui, bottom, "What it says", Tone::Plain, |_| {});
        }
    });
}

fn run(state: &mut DecoderState) -> Arc<Vec<Result<Vec<u8>, String>>> {
    let key = egui::util::hash((&state.input, &state.steps, state.is_encoding, &state.secret));
    match &state.cache {
        Some((old, results)) if *old == key => results.clone(),
        _ => {
            let results = codec::run(&state.input, &state.steps, state.is_encoding, &state.secret);
            let results = Arc::new(results);
            state.cache = Some((key, results.clone()));
            results
        }
    }
}

/// Bytes as text, binary data as hexadecimal numbers.
fn as_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => hex_dump(&bytes[..bytes.len().min(64 * 1024)]),
    }
}

fn describe(
    kind: EncodingType,
    result: Option<&Result<Vec<u8>, String>>,
    is_encoding: bool,
) -> String {
    let Some(result) = result else {
        return "not reached".into();
    };
    let Ok(bytes) = result else {
        return "failed".into();
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return format!("binary, {}", short_size(bytes.len()));
    };
    if kind == EncodingType::JWT && !is_encoding {
        return "3 parts".into();
    }
    let count = text.chars().count();
    let start: String = text
        .chars()
        .take(9)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let more = if count > 9 { "…" } else { "" };
    format!("{start}{more}, {} characters", thousands(count))
}

fn steps(ui: &mut Ui, rect: Rect, state: &mut DecoderState, results: &[Result<Vec<u8>, String>]) {
    let p = pal();
    let mut end = rect.right() - 10.0;
    let right = Rect::from_min_max(rect.min, pos2(end, rect.bottom()));
    flow_right(ui, right, 9.0, |ui| {
        let clear = ui.add(icon_btn(icon::ERASER).ghost());
        if clear.on_hover_text("Clear").clicked() {
            *state = DecoderState {
                is_encoding: state.is_encoding,
                steps: std::mem::take(&mut state.steps),
                is_manual: state.is_encoding,
                ..Default::default()
            };
        }
        let ways = [(false, "Decode"), (true, "Encode")];
        if seg(ui, &mut state.is_encoding, &ways, false) {
            turn_around(state);
        }
        ui.add_space(4.0);
        if state.is_manual && !state.is_encoding {
            if text_link(ui, "Find the steps automatically").clicked() {
                state.is_manual = false;
            }
        } else if !state.is_encoding && !state.steps.is_empty() {
            muted(ui, "Steps were found automatically");
        }
        end = ui.min_rect().left();
    });

    let space = Rect::from_min_max(
        pos2(rect.left() + 18.0, rect.top()),
        pos2(end - 12.0, rect.bottom()),
    );
    let mut remove = None;
    place(ui, space, "chain", |ui| {
        ScrollArea::horizontal().id_source("chain").show(ui, |ui| {
            let line =
                Rect::from_min_size(ui.max_rect().min, vec2(ui.available_width(), rect.height()));
            let mut row = ui.child_ui(line, egui::Layout::left_to_right(Align::Center));
            row.spacing_mut().item_spacing = vec2(9.0, 0.0);
            let count = format!("{} characters", thousands(state.input.chars().count()));
            let shown = state.selected.unwrap_or(usize::MAX).min(state.steps.len());
            if step(&mut row, "Input", &count, shown == 0, false).clicked() {
                state.selected = Some(0);
            }
            for (i, kind) in state.steps.iter().enumerate() {
                glyph_label(&mut row, icon::ARROW_RIGHT, 13.0, p.t1);
                let result = results.get(i);
                let way = if state.is_encoding {
                    "encode"
                } else {
                    "decode"
                };
                let name = match kind.is_hash() {
                    true => kind.name().to_string(),
                    false => format!("{} {way}", kind.name()),
                };
                let info = describe(*kind, result, state.is_encoding);
                let failed = result.is_some_and(Result::is_err);
                let response = step(&mut row, &name, &info, shown == i + 1, failed)
                    .on_hover_text("Click to see this result. Right-click to remove the step.");
                if response.clicked() {
                    state.selected = Some(i + 1);
                }
                response.context_menu(|ui| {
                    if item_icon(ui, icon::TRASH, "Remove this step", "") {
                        remove = Some(i);
                    }
                });
            }
            glyph_label(&mut row, icon::ARROW_RIGHT, 13.0, p.t1);
            menu(
                &mut row,
                "add_step",
                btn("Add step").icon(icon::PLUS).caret(),
                |ui| {
                    for kind in EncodingType::ALL {
                        let name = match (kind.is_hash(), state.is_encoding) {
                            (true, _) => format!("{} hash", kind.name()),
                            (false, true) => format!("{} encode", kind.name()),
                            (false, false) => format!("{} decode", kind.name()),
                        };
                        if item(ui, &name, false) {
                            state.steps.push(kind);
                            state.is_manual = true;
                            state.selected = None;
                        }
                    }
                },
            );
            let used = row.min_rect();
            ui.allocate_rect(used, Sense::hover());
        });
    });
    if let Some(step) = remove {
        state.steps.remove(step);
        state.is_manual = true;
        state.selected = None;
    }
}

fn step(ui: &mut Ui, name: &str, info: &str, is_on: bool, failed: bool) -> egui::Response {
    let p = pal();
    let (fill, color, weak) = match is_on {
        true => (p.t0, p.on, mix(p.t0, p.on, 0.75)),
        false => (p.raise, p.t0, p.t2),
    };
    let weak = if failed && !is_on {
        status_text(500)
    } else {
        weak
    };
    let name = layout(ui, name, font(W::Semi, 13.0), color);
    let info = layout(ui, info, font(W::Regular, 12.0), weak);
    let size = vec2(name.size().x.max(info.size().x) + 26.0, 50.0);
    let (at, response) = ui.allocate_exact_size(size, Sense::click());
    let fill = if response.hovered() && !is_on {
        mix(fill, p.t0, 0.06)
    } else {
        fill
    };
    ui.painter().rect_filled(at, Rounding::same(p.radius), fill);
    let y = |center: f32, height: f32| at.top() + center - height / 2.0;
    let (name_y, info_y) = (y(16.8, name.size().y), y(34.0, info.size().y));
    ui.painter()
        .galley(pos2(at.left() + 13.0, name_y), name, color);
    ui.painter()
        .galley(pos2(at.left() + 13.0, info_y), info, weak);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Decoding becomes encoding with the steps in the other order.
fn turn_around(state: &mut DecoderState) {
    state.steps.reverse();
    state
        .steps
        .retain(|kind| !kind.is_hash() || state.is_encoding);
    if state.is_encoding && state.steps.is_empty() {
        state.steps.push(EncodingType::Base64);
    }
    state.is_manual = state.is_encoding;
    state.selected = None;
}

fn input(
    ui: &mut Ui,
    rect: Rect,
    state: &mut DecoderState,
    token: Option<&jwt::Token>,
    result: &Result<Vec<u8>, String>,
) {
    let mut swap = false;
    let rest = header(ui, rect, "Input", Tone::Request, |ui| {
        let button = ui.add(icon_btn(icon::ARROWS_LEFT_RIGHT).small().ghost());
        swap = button.on_hover_text("Use the output as input").clicked();
        muted(
            ui,
            format!("{} characters", thousands(state.input.chars().count())),
        );
    });
    let mut layouter = |ui: &Ui, text: &str, width: f32| {
        let mut job = token.map_or_else(|| plain(text, pal().t0), |token| colored(text, token));
        job.wrap.max_width = width;
        job.wrap.break_anywhere = true;
        ui.fonts(|f| f.layout_job(job))
    };
    place(ui, rest, "input", |ui| {
        ScrollArea::vertical()
            .id_source("decoder_input")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let inner = Rect::from_min_max(
                    ui.max_rect().min + vec2(18.0, 8.0),
                    pos2(rest.right() - 18.0, f32::INFINITY),
                );
                let mut child = ui.child_ui(inner, *ui.layout());
                let hint = layout(
                    ui,
                    "Paste something encoded",
                    font(W::Regular, 13.0),
                    pal().t2,
                );
                if state.input.is_empty() {
                    ui.painter()
                        .galley(inner.min + vec2(0.0, 2.0), hint, pal().t2);
                }
                let edit = TextEdit::multiline(&mut state.input)
                    .id_source("decoder_input")
                    .frame(false)
                    .margin(egui::Margin::ZERO)
                    .layouter(&mut layouter)
                    .desired_width(inner.width())
                    .min_size(vec2(0.0, rest.height() - 16.0));
                child.add(edit);
                let used =
                    Rect::from_min_max(ui.max_rect().min, child.min_rect().max + vec2(0.0, 8.0));
                ui.allocate_rect(used, Sense::hover());
            });
    });
    if let (true, Ok(bytes)) = (swap, result) {
        state.input = match String::from_utf8(bytes.clone()) {
            Ok(text) => text,
            Err(_) => {
                return toast_error(
                    ui.ctx(),
                    "The output is binary and cannot be edited as text",
                )
            }
        };
        state.selected = None;
        if !state.is_encoding {
            state.is_manual = false;
        }
    }
}

fn format(color: egui::Color32) -> TextFormat {
    let mut format = TextFormat::simple(font(W::Mono, 12.5), color);
    format.line_height = Some(21.0);
    format
}

fn plain(text: &str, color: egui::Color32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.append(text, 0.0, format(color));
    job
}

/// The parts of a token in the colours that the output uses, too.
fn colored(text: &str, token: &jwt::Token) -> LayoutJob {
    let p = pal();
    let whole = token.parts.join(".");
    let Some(start) = text.find(&whole) else {
        return plain(text, p.t0);
    };
    let mut job = plain(&text[..start], p.t2);
    let [header, payload, signature] = &token.parts;
    for (part, color) in [
        (header.as_str(), p.req),
        (".", p.t1),
        (payload, p.t0),
        (".", p.t1),
        (signature, status_text(0)),
    ] {
        job.append(part, 0.0, format(color));
    }
    let end = start + whole.len();
    // A token without a signature may have no second dot.
    job.append(text.get(end..).unwrap_or(""), 0.0, format(p.t2));
    job
}

fn output(
    ui: &mut Ui,
    rect: Rect,
    state: &mut DecoderState,
    result: &Result<Vec<u8>, String>,
    token: Option<&jwt::Token>,
) {
    let p = pal();
    let text = result
        .as_ref()
        .map(|bytes| as_text(bytes))
        .unwrap_or_default();
    let is_text = result
        .as_ref()
        .is_ok_and(|bytes| std::str::from_utf8(bytes).is_ok());
    let steps = state.selected.unwrap_or(usize::MAX).min(state.steps.len());
    let mut edit = false;
    let rest = header(ui, rect, "Output", Tone::Response, |ui| {
        if ui
            .add(icon_btn(icon::COPY).small().ghost())
            .on_hover_text("Copy output")
            .clicked()
        {
            copy(ui, text.clone(), "Output");
        }
        let can_turn = !state.is_encoding && is_text && steps > 0;
        if can_turn {
            edit = ui
                .add(
                    btn("Edit and encode again")
                        .icon(icon::PENCIL_SIMPLE)
                        .small(),
                )
                .on_hover_text("Turns the steps around, so that you get it back in the same form")
                .clicked();
        }
    });
    if edit {
        state.steps.truncate(steps);
        state.input = text;
        state.is_encoding = true;
        turn_around(state);
        return;
    }
    if let Err(error) = result {
        return empty(ui, rest, icon::WARNING, "This step failed", error);
    }
    if state.input.is_empty() {
        let hint = "AJProxy finds out how it was encoded and undoes every step.";
        return empty(
            ui,
            rest,
            icon::BRACKETS_CURLY,
            "Paste something on the left",
            hint,
        );
    }
    let Some(token) = token else {
        let pretty = json::indent(&text).filter(|_| !state.is_encoding);
        let is_json = pretty.is_some();
        let language = if is_json {
            Language::Body
        } else {
            Language::Plain
        };
        let shown = pretty.as_deref().unwrap_or(&text);
        code_view(
            ui,
            rest,
            "decoder_output",
            shown,
            language,
            &Notes::default(),
        );
        return;
    };
    for (left, width, title, color, json_text) in [
        (0.0, 234.0, "Header", p.req, &token.header),
        (216.0, rest.width() - 216.0, "Payload", p.t0, &token.payload),
    ] {
        let at = Rect::from_min_size(rest.min + vec2(left, 0.0), vec2(width, rest.height()));
        let name = at.translate(vec2(18.0, 8.0)).with_max_y(at.top() + 25.5);
        cell(ui, name, Align::Min, title, font(W::Semi, 13.0), color);
        let pretty = json::indent(json_text);
        let shown = pretty.as_deref().unwrap_or(json_text);
        let at = at.with_min_y(at.top() + 23.5);
        code_view(ui, at, title, shown, Language::Body, &Notes::default());
    }
}

type Fact = (String, String, String);

fn fact(name: &str, value: impl Into<String>, note: impl Into<String>) -> Fact {
    (name.into(), value.into(), note.into())
}

fn table(ui: &mut Ui, space: Rect, facts: &[Fact]) -> f32 {
    let p = pal();
    let widths = if space.width() < 620.0 {
        [110.0, 0.0, 170.0]
    } else {
        [130.0, 210.0, 0.0]
    };
    let table = Table::new(space.x_range(), &widths);
    let mut y = space.top();
    for (name, value, note) in facts {
        let line = Rect::from_min_size(pos2(space.left(), y), vec2(space.width(), 33.0));
        cell(
            ui,
            table.cell(line, 0),
            Align::Min,
            name,
            font(W::Regular, 12.5),
            p.t2,
        );
        let mut place = table.cell(line, 1);
        if note.is_empty() {
            place.max.x = line.right() - 18.0;
        }
        let shown = cell(ui, place, Align::Min, value, font(W::Semi, 13.0), p.t0);
        if ui
            .interact(shown, ui.id().with((name, y as i32)), Sense::click())
            .on_hover_cursor(CursorIcon::Copy)
            .on_hover_text(format!("{value}\nClick to copy"))
            .clicked()
        {
            copy(ui, value.clone(), name);
        }
        cell(
            ui,
            table.cell(line, 2),
            Align::Min,
            note,
            font(W::Regular, 12.5),
            p.t2,
        );
        y += 33.0;
    }
    y
}

/// A time in seconds since 1970 as local time.
fn local_time(seconds: i64) -> Option<String> {
    let time = jiff::Timestamp::from_second(seconds).ok()?;
    let time = time.to_zoned_datetime(jiff::tz::TimeZone::system());
    Some(time.strftime("%Y-%m-%d %H:%M:%S").to_string())
}

/// How far a local time is from now.
fn distance(time: &str) -> String {
    let Some(at) = millis(time) else {
        return String::new();
    };
    let seconds = ((at - now_millis()) as f64 / 1000.0).round() as i64;
    let (count, unit) = match seconds.unsigned_abs() {
        s if s < 90 => (s, "second"),
        s if s < 90 * 60 && s.div_ceil(60) != 60 => (s.div_ceil(60), "minute"),
        s if s < 36 * 3600 => ((s + 1800) / 3600, "hour"),
        s if s < 730 * 86_400 => ((s + 43_200) / 86_400, "day"),
        s => (s / (365 * 86_400), "year"),
    };
    let text = plural(count as usize, unit);
    if seconds < 0 {
        format!("{text} ago")
    } else {
        format!("in {text}")
    }
}

fn claims(token: &jwt::Token, seen: Option<&str>) -> Vec<Fact> {
    let algorithm = token.algorithm();
    let mut facts = vec![match algorithm.get(..2).unwrap_or("") {
        "HS" => fact(
            "Signed with",
            format!("{algorithm}, a shared secret"),
            "Anyone who knows the secret can make tokens",
        ),
        "RS" | "PS" | "ES" | "Ed" => fact(
            "Signed with",
            format!("{algorithm}, a private key"),
            "Only the holder of the private key can make tokens",
        ),
        "" | "no" | "No" | "NO" => fact("Signed with", "nothing", "Anyone can change this token"),
        _ => fact("Signed with", algorithm, ""),
    }];
    let mut claims = token.claims();
    let as_text = |value: serde_json::Value| match value {
        serde_json::Value::String(text) => text,
        serde_json::Value::Array(items) => {
            let text =
                |item: &serde_json::Value| item.as_str().map_or(item.to_string(), String::from);
            items.iter().map(text).collect::<Vec<_>>().join(", ")
        }
        other => other.to_string(),
    };
    for (key, name) in [
        ("iat", "Issued"),
        ("nbf", "Valid from"),
        ("exp", "Expires"),
        ("auth_time", "Signed in"),
    ] {
        let time = claims.get(key).and_then(|v| v.as_f64());
        let Some(time) = time.and_then(|t| local_time(t as i64)) else {
            continue;
        };
        claims.remove(key);
        let note = match (key, seen) {
            ("iat", Some(seen)) => format!("First seen in {seen}"),
            _ => distance(&time),
        };
        facts.push(fact(name, time, note));
    }
    for (key, name) in [
        ("sub", "User"),
        ("name", "Name"),
        ("email", "Email"),
        ("role", "Role"),
        ("roles", "Roles"),
        ("scope", "May do"),
        ("scp", "May do"),
        ("iss", "Issued by"),
        ("aud", "Meant for"),
        ("jti", "Token number"),
    ] {
        if let Some(value) = claims.remove(key) {
            let mut value = as_text(value);
            if name == "May do" && !value.contains(", ") {
                value = value.split_whitespace().collect::<Vec<_>>().join(", ");
            }
            facts.push(fact(name, value, key));
        }
    }
    facts.extend(
        claims
            .into_iter()
            .map(|(key, value)| (key, as_text(value), String::new())),
    );
    let header: serde_json::Map<_, _> = serde_json::from_str(&token.header).unwrap_or_default();
    for (key, value) in header {
        if key != "alg" && key != "typ" {
            facts.push((key, as_text(value), "in the header".into()));
        }
    }
    facts
}

/// The oldest message with the token.
fn first_seen(token: &jwt::Token, entries: &[Arc<HttpEntry>]) -> Option<String> {
    let needle = memchr::memmem::Finder::new(&token.parts[1]).into_owned();
    let has = |bytes: &[u8]| needle.find(bytes).is_some();
    let mut found: Option<(&Arc<HttpEntry>, &str)> = None;
    for entry in entries {
        if found.is_some_and(|(first, _)| first.id < entry.id) {
            continue;
        }
        if has(entry.request_headers.as_bytes()) || has(&entry.request_body) {
            found = Some((entry, "request"));
        } else if has(entry.response_headers.as_bytes()) || has(&entry.response_body) {
            found = Some((entry, "response"));
        }
    }
    found.map(|(entry, kind)| {
        let path = entry.path.split('?').next().unwrap_or("");
        format!("{kind} {}, {path}", entry.id)
    })
}

fn token_facts(
    ui: &mut Ui,
    rect: Rect,
    state: &mut DecoderState,
    token: &jwt::Token,
    entries: &[Arc<HttpEntry>],
) {
    let p = pal();
    let hash = egui::util::hash(&token.parts);
    if state.seen.as_ref().map(|(old, _)| *old) != Some(hash) {
        state.seen = Some((hash, first_seen(token, entries)));
    }
    let seen = state.seen.as_ref().and_then(|(_, seen)| seen.as_deref());
    let facts = claims(token, seen);
    let rest = header(ui, rect, "What it says", Tone::Plain, |_| {});
    scroll(ui, "token_facts", rest, |ui, space| {
        let y = table(ui, space, &facts);
        let line = Rect::from_min_size(
            pos2(space.left() + 18.0, y + 12.0),
            vec2(space.width() - 28.0, 30.0),
        );
        flow(ui, line, 9.0, |ui| {
            label(ui, "Signature", W::Semi, 13.0, status_text(0));
            if token.parts[2].is_empty() {
                muted(
                    ui,
                    "is missing. A server that accepts this token does not check it.",
                );
                return;
            }
            let key = egui::util::hash((&token.parts, &state.secret));
            match state
                .checked
                .as_ref()
                .filter(|(checked, _)| *checked == key)
            {
                None => muted(ui, "not checked"),
                Some((_, Ok(true))) => label(ui, "correct", W::Semi, 12.0, p.ok),
                Some((_, Ok(false))) => {
                    label(ui, "does not match", W::Semi, 12.0, status_text(500))
                }
                Some((_, Err(error))) => label(ui, error, W::Regular, 12.0, status_text(500)),
            };
            let is_shared = token.algorithm().starts_with("HS");
            let hint = if is_shared {
                "Secret to check it with"
            } else {
                "Public key (PEM)"
            };
            let response = field(230.0)
                .icon(icon::KEY)
                .hint(hint)
                .show(ui, &mut state.secret);
            let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add(btn("Check")).clicked() || entered {
                // One line fields drop the line breaks of a key.
                let secret = match is_shared {
                    true => state.secret.clone(),
                    false => with_line_breaks(&state.secret),
                };
                let key = egui::util::hash((&token.parts, &state.secret));
                state.checked = Some((key, token.check(&secret)));
            }
        });
        line.bottom() + 12.0
    });
}

fn with_line_breaks(pem: &str) -> String {
    let mut parts = pem
        .split("-----")
        .map(str::trim)
        .filter(|part| !part.is_empty());
    match (parts.next(), parts.next(), parts.next()) {
        (Some(begin), Some(body), Some(end)) => {
            let body: String = body.split_whitespace().collect();
            let lines: Vec<_> = body
                .as_bytes()
                .chunks(64)
                .map(String::from_utf8_lossy)
                .collect();
            format!("-----{begin}-----\n{}\n-----{end}-----\n", lines.join("\n"))
        }
        _ => pem.to_string(),
    }
}

/// What can be said about a result that is not a token.
fn describe_bytes(bytes: &[u8]) -> Vec<Fact> {
    let size = short_size(bytes.len());
    let Ok(text) = std::str::from_utf8(bytes) else {
        let kind = codec::kind_of_file(bytes).unwrap_or("Binary data");
        return vec![fact("Kind", kind, ""), fact("Size", size, "")];
    };
    let text = text.trim();
    let mut facts = vec![];
    let hex_digits = text.bytes().all(|b| b.is_ascii_hexdigit());
    let hash = match text.len() {
        32 => Some("MD5 or NTLM"),
        40 => Some("SHA-1"),
        64 => Some("SHA-256"),
        128 => Some("SHA-512"),
        _ => None,
    };
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
        match value {
            serde_json::Value::Object(map) => {
                let keys = map.keys().cloned().collect::<Vec<_>>().join(", ");
                facts.push(fact("Kind", "JSON object", plural(map.len(), "value")));
                facts.push(fact("Keys", keys, ""));
            }
            serde_json::Value::Array(items) => {
                facts.push(fact(
                    "Kind",
                    "JSON list",
                    plural(items.len(), "entry").replace("entrys", "entries"),
                ));
            }
            serde_json::Value::Number(number) => {
                facts.push(fact("Kind", "Number", ""));
                let number = number.as_f64().unwrap_or(0.0);
                // Times between 2001 and 2100, in seconds or milliseconds.
                let seconds = if number > 1e12 {
                    number / 1000.0
                } else {
                    number
                };
                if (1e9..4.1e9).contains(&seconds) {
                    if let Some(time) = local_time(seconds as i64) {
                        let note = distance(&time);
                        facts.push(fact("As a time", time, note));
                    }
                }
            }
            _ => facts.push(fact("Kind", "JSON value", "")),
        }
    } else if let (true, Some(name)) = (hex_digits, hash) {
        facts.push(fact("Kind", format!("Looks like {name}"), "by its length"));
    } else if text.contains('=') && !text.contains(char::is_whitespace) {
        let query = text.split_once('?').map_or(text, |(_, query)| query);
        facts.push(fact("Kind", "Parameters", ""));
        for pair in query.split('&').take(100) {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            facts.push(fact(name, value, ""));
        }
    } else {
        facts.push(fact("Kind", "Text", plural(text.lines().count(), "line")));
    }
    facts.push(fact("Size", size, ""));
    facts
}

fn facts(ui: &mut Ui, rect: Rect, bytes: &[u8]) {
    let rest = header(ui, rect, "What it says", Tone::Plain, |_| {});
    if bytes.is_empty() {
        let at = rest.min + vec2(18.0, 4.0);
        let text = "Tokens, times, hashes, parameters and files are explained here.";
        paragraph(ui, at, rest.width() - 36.0, text, 12.0, pal().t2);
        return;
    }
    let facts = describe_bytes(bytes);
    scroll(ui, "facts", rest, |ui, space| {
        table(ui, space, &facts) + 12.0
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_get_their_line_breaks_back() {
        let pem = format!(
            "-----BEGIN PUBLIC KEY-----\n{}\nabc\n-----END PUBLIC KEY-----\n",
            "A".repeat(64)
        );
        assert_eq!(with_line_breaks(&pem.replace('\n', "")), pem);
        assert_eq!(with_line_breaks("secret"), "secret");
    }

    #[test]
    fn results_are_explained() {
        let kind = |text: &[u8]| describe_bytes(text)[0].1.clone();
        assert_eq!(kind(b"{\"a\":1}"), "JSON object");
        assert_eq!(
            kind(b"85e116c92d51a1a2c5947d4eeaa7afb8"),
            "Looks like MD5 or NTLM"
        );
        assert_eq!(kind(b"a=1&b=2"), "Parameters");
        assert_eq!(kind(b"\x89PNG\xff"), "PNG image");
        assert_eq!(describe_bytes(b"1798371127")[1].0, "As a time");
    }
}
