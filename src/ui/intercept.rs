use egui::{pos2, vec2, Align, Rect, Ui};

use super::graphql::{self, Source};
use super::grpc::{self, view_switch, Side};
use super::hex::hex_edit;
use super::kit::*;
use super::syntax::Language;
use crate::models::*;
use crate::net::Draft;
use crate::proxy::holding::{self, HeldMessage, HttpDecision};

type Handoff = Option<(Tool, OutgoingRequest)>;

const HELD_ROW: f32 = 55.0;

pub fn render(
    ui: &mut Ui,
    rect: Rect,
    state: &mut InterceptState,
    settings: &mut AppSettings,
    noise: usize,
) -> Handoff {
    let pending = holding::REQUESTS.list();
    if !pending
        .iter()
        .any(|p| Some(p.id) == state.selected_paused_id)
    {
        state.selected_paused_id = pending.first().map(|p| p.id);
    }
    state
        .edits
        .retain(|id, _| pending.iter().any(|p| p.id == *id));

    let [left, right] = draggable(ui, "intercept", rect, false, 380.0, 330.0);
    let parts = split_y(left, &[0.0, 225.0], pal().gap);
    pane(ui, parts[0], "queue", |ui| {
        queue(ui, parts[0], &pending, state)
    });
    pane(ui, parts[1], "held", |ui| {
        rules(ui, parts[1], settings, noise)
    });
    pane(ui, right, "message", |ui| {
        let selected = pending
            .iter()
            .find(|p| Some(p.id) == state.selected_paused_id);
        match selected {
            Some(item) => message(ui, right, item, state),
            None => {
                let (title, hint) = match state.enabled {
                    true => (
                        "Waiting for the next message",
                        "It will be held here until you forward or drop it.",
                    ),
                    false => (
                        "Intercept is off",
                        "Requests pass straight through. Turn the switch at the top on to hold them here.",
                    ),
                };
                empty(ui, right, icon::HAND_PALM, title, hint);
                None
            }
        }
    })
}

/// Releases every held message, with the edits made so far.
pub fn forward_all(state: &mut InterceptState) {
    for item in holding::REQUESTS.list() {
        let edited = state.edits.remove(&item.id);
        holding::REQUESTS.answer_one(item.id, HttpDecision::Forward(edited));
    }
}

fn queue(ui: &mut Ui, rect: Rect, pending: &[HeldMessage], state: &mut InterceptState) {
    let rest = header(ui, rect, "Queue", Tone::Plain, |ui| {
        if pending.is_empty() {
            return;
        }
        if ui.add(btn("Drop all").small().danger()).clicked() {
            for item in pending {
                holding::REQUESTS.answer_one(item.id, HttpDecision::Drop);
            }
        }
        let forward = btn("Forward all").icon(icon::FAST_FORWARD).small();
        if ui.add(forward).clicked() {
            forward_all(state);
        }
    });
    if pending.is_empty() {
        let line = Rect::from_min_size(rest.min + vec2(18.0, 0.0), vec2(rest.width() - 36.0, 24.0));
        cell(
            ui,
            line,
            Align::Min,
            "Nothing is held",
            font(W::Regular, 13.0),
            pal().t2,
        );
        return;
    }
    rows(ui, "queue", rest, HELD_ROW, pending.len(), |ui, i, at| {
        let item = &pending[i];
        let is_on = state.selected_paused_id == Some(item.id);
        let status = item.response_status.map(status_label);
        let (first, place) = match &status {
            Some(status) => (status.as_str(), "Response from"),
            None => (item.method.as_str(), "Request to"),
        };
        let response = held_row(
            ui,
            ("held", item.id),
            at,
            is_on,
            status.is_none(),
            &[(first, W::MonoBold), (&item.path, W::Mono)],
            &format!("{place} {}", item.host),
            &format!("{} s", time_since(item.since).as_secs()),
        );
        if response.on_hover_text(&item.url).clicked() {
            state.selected_paused_id = Some(item.id);
        }
    });
}

fn rules(ui: &mut Ui, rect: Rect, settings: &mut AppSettings, noise: usize) {
    let rest = header(ui, rect, "What is held", Tone::Plain, |_| {});
    let left = rest.left() + 18.0;
    let width = rest.width() - 36.0;
    let line =
        |y: f32, height: f32| Rect::from_min_size(pos2(left, rest.top() + y), vec2(width, height));
    flow(ui, line(0.0, 32.0), 0.0, |ui| {
        toggle_with(ui, &mut settings.intercept_requests, true, "Requests", 9.0)
    });
    flow(ui, line(32.0, 32.0), 0.0, |ui| {
        toggle_with(
            ui,
            &mut settings.intercept_responses,
            true,
            "Responses",
            9.0,
        )
    });
    let title = "Never decrypt these hosts";
    cell(
        ui,
        line(74.0, 17.0),
        Align::Min,
        title,
        font(W::Regular, 12.0),
        pal().t2,
    );
    flow(ui, line(97.0, 30.0), 0.0, |ui| {
        field(width)
            .mono()
            .hint("*.example.com, bank.com")
            .show(ui, &mut settings.passthrough_hosts)
            .on_hover_text(
                "Their TLS traffic passes through untouched, also of everything below them. Separate hosts with commas.",
            )
    });
    let mut text = "Answers without an end or above 10 MB are never held.".to_string();
    if noise > 0 {
        text += &format!(" {} passed as noise.", plural(noise, "request"));
    }
    paragraph(ui, line(137.0, 0.0).min, width, &text, 12.0, pal().t2);
}

fn message(ui: &mut Ui, rect: Rect, item: &HeldMessage, state: &mut InterceptState) -> Handoff {
    let p = pal();
    let is_request = item.response_status.is_none();
    let is_edited = state.edits.contains_key(&item.id);
    let mut draft = state.edits.get(&item.id).unwrap_or(&item.draft).clone();
    let mut decision = None;
    let mut revert = false;
    let mut tool = None;

    let (bar, rest) = rect.split_top_bottom_at_y(rect.top() + 56.0);
    let space = Rect::from_min_max(bar.min, pos2(bar.right() - 10.0, bar.bottom()));
    let mut end = space.right();
    flow_right(ui, space, 7.0, |ui| {
        let forward = ui.add(btn("Forward").icon(icon::PLAY).warm());
        if forward.clicked() {
            decision = Some(HttpDecision::Forward(is_edited.then(|| draft.clone())));
        }
        if ui.add(btn("Drop").icon(icon::X).danger()).clicked() {
            decision = Some(HttpDecision::Drop);
        }
        if is_request {
            if ui.add(btn("Intruder").icon(icon::CROSSHAIR)).clicked() {
                tool = Some(Tool::Intruder);
            }
            if ui.add(btn("Repeater").icon(icon::REPEAT)).clicked() {
                tool = Some(Tool::Repeater);
            }
        }
        if is_edited {
            let undo = btn("Undo edits").icon(icon::ARROW_COUNTER_CLOCKWISE);
            revert = ui.add(undo.ghost()).clicked();
        }
        end = ui.min_rect().left();
    });
    let line = |y: f32| {
        Rect::from_min_max(
            pos2(bar.left() + 18.0, bar.top() + y),
            pos2(end - 12.0, bar.top() + y + 19.0),
        )
    };
    let title = match item.response_status {
        Some(status) => format!("{} from {}", status_label(status), item.host),
        None => format!("{} to {}", item.method, item.host),
    };
    cell(ui, line(9.0), Align::Min, &title, font(W::Semi, 14.0), p.t0);
    let waiting = time_since(item.since).as_secs();
    let text = format!("The browser has been waiting for {waiting} s");
    cell(
        ui,
        line(27.5),
        Align::Min,
        &text,
        font(W::Regular, 12.0),
        p.t2,
    );

    let changes = changes_between(ui, &item.draft.text, &draft.text, Compared::Request);
    let (title, tone) = match is_request {
        true => ("Request", Tone::Request),
        false => ("Response", Tone::Response),
    };
    let path = url::Url::parse(&item.url).map_or_else(|_| "/".into(), |url| url.path().to_string());
    let side = match is_request {
        true => Side::Request,
        false => Side::Answer(&path),
    };
    let rest = header(ui, rest, title, tone, |ui| {
        view_switch(ui, &mut state.view, &draft);
        if !changes.is_empty() {
            label(ui, count_changes(&changes), W::Semi, 12.5, tone.color());
        } else if is_edited {
            label(ui, "Edited", W::Semi, 12.5, tone.color());
        }
    });
    draft_edit(
        ui,
        rest,
        "intercept_message",
        &mut draft,
        side,
        state.view,
        &Notes::of(&changes, tone),
    );

    if let Some(decision) = decision {
        holding::REQUESTS.answer_one(item.id, decision);
        state.edits.remove(&item.id);
    } else if revert || draft == item.draft {
        state.edits.remove(&item.id);
    } else {
        state.edits.insert(item.id, draft.clone());
    }
    let target = Target::from_url(&item.url)?;
    Some((
        tool?,
        OutgoingRequest {
            answer: None,
            target,
            draft,
            entry: None,
        },
    ))
}

/// A message to edit. The bytes of a binary body can only be changed as hex.
pub fn draft_edit(
    ui: &mut Ui,
    rect: Rect,
    id: &str,
    draft: &mut Draft,
    side: Side<'_>,
    view: MessageView,
    notes: &Notes,
) {
    if view == MessageView::GraphQl && graphql::edit(ui, rect, id, &mut draft.text, Source::Request)
    {
        return;
    }
    if view == MessageView::Grpc && grpc::edit(ui, rect, id, draft, side) {
        return;
    }
    if view == MessageView::Hex {
        let request = draft.to_request();
        let mut bytes = request.head.into_bytes();
        bytes.extend_from_slice(b"\r\n\r\n");
        bytes.extend_from_slice(&request.body);
        if hex_edit(ui, rect, id, &mut bytes, true) {
            *draft = from_bytes(&bytes);
        }
        return;
    }
    let mut rest = rect;
    if let Some(body) = &draft.binary_body {
        let text = format!(
            "Binary body, {}. Switch to {} to change it.",
            format_size(body.len()),
            if grpc::can_edit(draft) { "gRPC" } else { "Hex" },
        );
        let at = rect.min + vec2(12.0, 10.0);
        rest.min.y += notice(ui, at, rect.width() - 24.0, icon::FILE, &text, pal().res) + 12.0;
    }
    code_edit(ui, rest, id, &mut draft.text, Language::Http, notes);
}

fn from_bytes(bytes: &[u8]) -> Draft {
    let end = memchr::memmem::find(bytes, b"\r\n\r\n");
    let (head, body) = match end {
        Some(end) => (&bytes[..end], &bytes[end + 4..]),
        None => (bytes, &[][..]),
    };
    Draft::new(&String::from_utf8_lossy(head), body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edited_bytes_become_a_message() {
        let draft = from_bytes(b"POST / HTTP/1.1\r\nA: b\r\n\r\n\xff\x00");
        assert_eq!(draft.binary_body.as_deref(), Some(&[0xff, 0][..]));
        let draft = from_bytes(b"POST / HTTP/1.1\r\nA: b\r\n\r\nx=1");
        assert_eq!(draft.to_request().body, b"x=1");
        assert_eq!(draft.to_request().head, "POST / HTTP/1.1\r\nA: b");
    }
}
