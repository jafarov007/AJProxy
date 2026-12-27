use egui::{pos2, vec2, Align, Rect, Ui};

use super::*;
use crate::proxy::store::{
    set_ws_intercept_enabled, PendingWsFrame, WsDecision, PENDING_WS_FRAMES,
};
use crate::proxy::websocket::protocol::WsRawFrame;
use crate::ui::hex::hex_edit;
use crate::ui::syntax::Language;

/// Takes the frames picked by `which` out of the queue and answers each one.
fn resolve(
    which: impl Fn(&PendingWsFrame) -> bool,
    mut answer: impl FnMut(&PendingWsFrame) -> WsDecision,
) {
    let Ok(mut queue) = PENDING_WS_FRAMES.lock() else {
        return;
    };
    queue.retain(|pending| {
        if !which(pending) {
            return true;
        }
        if let Some(sender) = pending.responder.lock().ok().and_then(|mut r| r.take()) {
            let _ = sender.send(answer(pending));
        }
        false
    });
}

impl WsDraft {
    pub fn of(frame: &WsRawFrame) -> Self {
        let mut draft = Self {
            opcode: frame.to_opcode(),
            bytes: vec![],
            text: String::new(),
        };
        draft.set_bytes(frame.payload.clone());
        draft
    }

    fn set_bytes(&mut self, bytes: Vec<u8>) {
        self.text = readable(&String::from_utf8_lossy(&bytes));
        self.bytes = bytes;
    }

    /// The message goes out the way it came, so JSON is on one line again.
    pub fn set_text(&mut self, text: String) {
        self.bytes = json::compact(&text)
            .unwrap_or_else(|| text.clone())
            .into_bytes();
        self.text = text;
    }

    fn decision(self) -> WsDecision {
        WsDecision::Forward(Some((self.opcode.code(), self.bytes)))
    }
}

/// Lets everything pass that is held, with the edits made so far.
fn forward_all(state: &mut WsInterceptState) {
    let edits = std::mem::take(&mut state.edits);
    resolve(
        |_| true,
        |p| match edits.get(&p.id) {
            Some(draft) => draft.clone().decision(),
            None => WsDecision::Forward(None),
        },
    );
}

/// Returns a tab to open when a message is sent to the Repeater.
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    page: &mut WsSubTab,
    state: &mut WsInterceptState,
    connections: &[WsConnection],
) -> Option<WsRepeaterTab> {
    let pending: Vec<PendingWsFrame> = PENDING_WS_FRAMES
        .lock()
        .map(|queue| queue.clone())
        .unwrap_or_default();
    if !pending
        .iter()
        .any(|p| Some(p.id) == state.selected_frame_id)
    {
        state.selected_frame_id = pending.first().map(|p| p.id);
    }
    state
        .edits
        .retain(|id, _| pending.iter().any(|p| p.id == *id));

    let parts = split_y(rect, &[BAR, 0.0], pal().gap);
    pane(ui, parts[0], "ws_bar", |ui| {
        toolbar(ui, parts[0], page, state, connections, pending.len())
    });
    let [left, right] = draggable(ui, "ws_queue", parts[1], false, 420.0, 280.0);
    pane(ui, left, "ws_queue", |ui| queue(ui, left, &pending, state));
    pane(ui, right, "ws_held", |ui| {
        let selected = pending
            .iter()
            .find(|p| Some(p.id) == state.selected_frame_id);
        match selected {
            Some(item) => message(ui, right, item, state, connections),
            None => {
                let (title, hint) = match state.enabled {
                    true => (
                        "Waiting for the next message",
                        "It will be held here until you forward or drop it.",
                    ),
                    false => (
                        "Messages pass straight through",
                        "Turn on Hold frames to edit messages in both directions.",
                    ),
                };
                empty(ui, right, icon::HAND_PALM, title, hint);
                None
            }
        }
    })
}

fn toolbar(
    ui: &mut Ui,
    rect: Rect,
    page: &mut WsSubTab,
    state: &mut WsInterceptState,
    connections: &[WsConnection],
    held: usize,
) {
    bar(ui, rect, page, |ui| {
        if toggle_with(ui, &mut state.enabled, true, "Hold frames from", 9.0).changed() {
            set_ws_intercept_enabled(state.enabled);
            if !state.enabled {
                forward_all(state);
            }
        }
        scope_menu(ui, connections);
    });
    if held == 0 {
        return;
    }
    let right = Rect::from_min_max(rect.min, rect.max - vec2(10.0, 0.0));
    flow_right(ui, right, 7.0, |ui| {
        if ui.add(btn("Drop all").danger()).clicked() {
            resolve(|_| true, |_| WsDecision::Drop);
        }
        if ui
            .add(btn("Forward all").icon(icon::FAST_FORWARD))
            .clicked()
        {
            forward_all(state);
        }
        ui.add_space(4.0);
        label(ui, format!("{held} held"), W::Semi, 13.0, pal().req);
    });
}

fn queue(ui: &mut Ui, rect: Rect, pending: &[PendingWsFrame], state: &mut WsInterceptState) {
    let rest = header(ui, rect, "Queue", Tone::Plain, |_| {});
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
    rows(
        ui,
        "ws_queue_rows",
        rest,
        54.0,
        pending.len(),
        |ui, i, at| {
            let item = &pending[i];
            let is_up = item.direction == WsDirection::ClientToServer;
            let opcode = item.frame.to_opcode();
            let start = &item.frame.payload[..item.frame.payload.len().min(200)];
            let preview = opcode.payload_text(start);
            let to = if is_up {
                "to the server"
            } else {
                "to the client"
            };
            let response = held_row(
                ui,
                ("held", item.id),
                at,
                state.selected_frame_id == Some(item.id),
                is_up,
                &[(&preview, W::Mono)],
                &format!("{} {to}", opcode_name(&opcode)),
                &format!("{} s", time_since(item.since).as_secs()),
            );
            if response.clicked() {
                state.selected_frame_id = Some(item.id);
            }
        },
    );
}

fn message(
    ui: &mut Ui,
    rect: Rect,
    item: &PendingWsFrame,
    state: &mut WsInterceptState,
    connections: &[WsConnection],
) -> Option<WsRepeaterTab> {
    let p = pal();
    let original = WsDraft::of(&item.frame);
    let is_edited = state.edits.contains_key(&item.id);
    let mut draft = state.edits.get(&item.id).unwrap_or(&original).clone();
    let connection = connections.iter().find(|c| c.id == item.connection_id);
    let mut decision = None;
    let mut revert = false;
    let mut to_repeater = None;

    let (top, rest) = rect.split_top_bottom_at_y(rect.top() + 56.0);
    let space = Rect::from_min_max(top.min, pos2(top.right() - 10.0, top.bottom()));
    let mut end = space.right();
    flow_right(ui, space, 7.0, |ui| {
        if ui.add(btn("Forward").icon(icon::PLAY).warm()).clicked() {
            decision = Some(match is_edited {
                true => draft.clone().decision(),
                false => WsDecision::Forward(None),
            });
        }
        if ui.add(btn("Drop").icon(icon::X).danger()).clicked() {
            decision = Some(WsDecision::Drop);
        }
        if let Some(connection) = connection {
            if ui.add(btn("Repeater").icon(icon::REPEAT)).clicked() {
                let text = draft.opcode.payload_text(&draft.bytes);
                to_repeater = Some(tab_for(connection, draft.opcode.clone(), text));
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
            pos2(top.left() + 18.0, top.top() + y),
            pos2(end - 12.0, top.top() + y + 19.0),
        )
    };
    let way = match item.direction {
        WsDirection::ClientToServer => "to",
        WsDirection::ServerToClient => "from",
    };
    let place = connection.map_or("a closed connection", |c| short_url(&c.url));
    let title = format!("{} {way} {place}", opcode_name(&item.frame.to_opcode()));
    cell(ui, line(9.0), Align::Min, &title, font(W::Semi, 14.0), p.t0);
    let text = format!(
        "Held for {} s. Later messages wait too, so the order stays the same.",
        time_since(item.since).as_secs()
    );
    cell(
        ui,
        line(27.5),
        Align::Min,
        &text,
        font(W::Regular, 12.0),
        p.t2,
    );

    let is_text = std::str::from_utf8(&draft.bytes).is_ok();
    let mut as_hex = state.as_hex || !is_text;
    let changes = match is_text {
        true => changes_between(ui, &original.text, &draft.text, Compared::Body),
        false => Default::default(),
    };
    let tone = tone(&item.direction);
    let rest = header(ui, rest, "Message", tone, |ui| {
        if seg(ui, &mut as_hex, &[(false, "Text"), (true, "Hex")], true) {
            if !as_hex && !is_text {
                toast_error(
                    ui.ctx(),
                    "These bytes are not text, they can only be edited as hex",
                );
            }
            state.as_hex = as_hex;
        }
        let name = opcode_name(&draft.opcode);
        pick(ui, "ws_opcode", name, None, true, |ui| {
            for opcode in [
                WsOpcode::Text,
                WsOpcode::Binary,
                WsOpcode::Ping,
                WsOpcode::Pong,
                WsOpcode::Close,
            ] {
                if item_of(ui, &opcode, &draft.opcode) {
                    draft.opcode = opcode;
                }
            }
        });
        if !changes.is_empty() {
            label(ui, count_changes(&changes), W::Semi, 12.5, tone.color());
        } else if is_edited {
            label(ui, "Edited", W::Semi, 12.5, tone.color());
        }
    });
    let id = format!("ws_held_{}", item.id);
    if state.as_hex || !is_text {
        let mut bytes = draft.bytes.clone();
        if hex_edit(ui, rest, &id, &mut bytes, true) {
            draft.set_bytes(bytes);
        }
    } else {
        let mut text = draft.text.clone();
        code_edit(
            ui,
            rest,
            &id,
            &mut text,
            Language::Body,
            &Notes::of(&changes, tone),
        );
        if text != draft.text {
            draft.set_text(text);
        }
    }

    if let Some(decision) = decision {
        let mut decision = Some(decision);
        resolve(
            |p| p.id == item.id,
            |_| decision.take().unwrap_or(WsDecision::Drop),
        );
        state.edits.remove(&item.id);
    } else if revert || is_same(&draft, &original) {
        state.edits.remove(&item.id);
    } else {
        state.edits.insert(item.id, draft);
    }
    to_repeater
}

/// JSON that was spaced out differently counts as unchanged when its text is.
fn is_same(draft: &WsDraft, original: &WsDraft) -> bool {
    let is_text = std::str::from_utf8(&draft.bytes).is_ok();
    draft.opcode == original.opcode
        && (draft.bytes == original.bytes || (is_text && draft.text == original.text))
}

fn item_of(ui: &mut Ui, opcode: &WsOpcode, current: &WsOpcode) -> bool {
    item(ui, opcode_name(opcode), opcode == current)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(opcode_u8: u8, payload: &[u8]) -> WsRawFrame {
        WsRawFrame {
            fin: true,
            reserved: 0,
            opcode_u8,
            mask_key: None,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn json_is_edited_on_several_lines_and_sent_on_one() {
        let mut draft = WsDraft::of(&frame(1, br#"{"a":1,"b":[2]}"#));
        assert_eq!(draft.text.lines().count(), 6);
        assert_eq!(draft.bytes, br#"{"a":1,"b":[2]}"#);
        draft.set_text(draft.text.replace('1', "9"));
        assert_eq!(draft.bytes, br#"{"a":9,"b":[2]}"#);
        // Broken JSON is sent as it was typed.
        draft.set_text("{\"a\":\n".into());
        assert_eq!(draft.bytes, b"{\"a\":\n");
    }

    #[test]
    fn bytes_that_are_no_text_stay_as_they_are() {
        let mut draft = WsDraft::of(&frame(2, &[0, 255]));
        assert_eq!(
            (draft.opcode.clone(), &draft.bytes[..]),
            (WsOpcode::Binary, &[0, 255][..])
        );
        draft.set_bytes(vec![0, 254]);
        assert!(
            matches!(draft.decision(), WsDecision::Forward(Some((2, bytes))) if bytes == [0, 254])
        );
    }
}
