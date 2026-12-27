use std::collections::HashMap;
use std::sync::Arc;

use egui::{pos2, vec2, Align, Key, Rect, Ui};
use serde::Serialize;

use super::*;
use crate::capture::{contains, Snapshot};
use crate::proxy::websocket;
use crate::ui::hex::{hex_edit, hex_height};
use crate::ui::syntax::{self, Language};
use crate::ui::traffic::export::{csv_row, save};

const ROW: f32 = 31.0;
const LANES: f32 = 150.0;

/// Returns a tab to open when a message is sent to the Repeater.
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    page: &mut WsSubTab,
    state: &mut WsHistoryState,
    connections: &[WsConnection],
    history: &Snapshot<WsFrameEntry>,
) -> Option<WsRepeaterTab> {
    let parts = split_y(rect, &[BAR, 0.0], pal().gap);
    pane(ui, parts[0], "ws_bar", |ui| {
        toolbar(ui, parts[0], page, state, connections, &history.entries)
    });
    if state
        .selected_connection_id
        .is_some_and(|id| connections.iter().all(|c| c.id != id))
    {
        state.selected_connection_id = None;
    }
    let shown = update_shown(state, connections, history);
    let facts = update_facts(state, history);
    let moved = keyboard(ui, &shown, &mut state.selected_frame_id);

    let [left, rest] = draggable(ui, "ws_connections", parts[1], false, 226.0, 170.0);
    let mut to_repeater = None;
    pane(ui, left, "connections", |ui| {
        to_repeater = connection_list(ui, left, state, connections, &history.entries);
    });
    let selected = history
        .entries
        .iter()
        .find(|f| Some(f.id) == state.selected_frame_id);
    let (list, detail) = match selected {
        Some(_) => {
            let [list, detail] = draggable(ui, "ws_message", rest, false, -316.0, 260.0);
            (list, Some(detail))
        }
        None => (rest, None),
    };
    pane(ui, list, "messages", |ui| {
        if history.entries.is_empty() {
            let hint = "Messages appear here once a page opens a WebSocket through the proxy.";
            empty(ui, list, icon::PLUGS_CONNECTED, "No messages yet", hint);
        } else if shown.is_empty() {
            let hint = "Change the search text, the type or the connection.";
            empty(ui, list, icon::FUNNEL, "No message matches", hint);
        } else {
            messages(ui, list, &shown, &facts, state, connections, moved);
        }
    });
    if let (Some(frame), Some(detail)) = (selected, detail) {
        let tab = pane(ui, detail, "message", |ui| {
            message(
                ui,
                detail,
                frame,
                &facts,
                state,
                connections,
                &history.entries,
            )
        });
        to_repeater = tab.or(to_repeater);
    }
    to_repeater
}

fn toolbar(
    ui: &mut Ui,
    rect: Rect,
    page: &mut WsSubTab,
    state: &mut WsHistoryState,
    connections: &[WsConnection],
    frames: &[Arc<WsFrameEntry>],
) {
    let end = bar(ui, rect, page, |ui| {
        let mut capture = captured::captures_frames();
        let switch = toggle_with(ui, &mut capture, false, "Capture WebSockets", 9.0);
        if switch
            .on_hover_text("Off: new WebSocket connections pass through unread")
            .changed()
        {
            captured::capture_frames(capture);
        }
    });
    let right = Rect::from_min_max(pos2(end, rect.top()), rect.max - vec2(10.0, 0.0));
    flow_right(ui, right, 7.0, |ui| {
        let has_data = !connections.is_empty();
        menu(
            ui,
            "ws_clear",
            btn("Clear").icon(icon::TRASH).ghost().enabled(has_data),
            |ui| {
                muted(ui, "Removes all messages and closed connections.");
                ui.add_space(6.0);
                if ui.add(btn("Clear history").danger()).clicked() {
                    captured::clear_ws_history();
                    state.selected_connection_id = None;
                    state.selected_frame_id = None;
                    close_popup(ui);
                }
            },
        );
        menu(
            ui,
            "ws_export",
            btn("Export").icon(icon::EXPORT).enabled(has_data),
            |ui| {
                export_menu(ui, connections, frames);
            },
        );
        let types = [
            (None, "All"),
            (Some(WsOpcode::Text), "Text"),
            (Some(WsOpcode::Binary), "Binary"),
            (Some(WsOpcode::Ping), "Ping/pong"),
            (Some(WsOpcode::Close), "Close"),
        ];
        seg(ui, &mut state.filter_opcode, &types, false);
        let width = (ui.available_width() - 14.0).clamp(90.0, 220.0);
        field(width)
            .search()
            .hint("Search messages")
            .show(ui, &mut state.search_query);
    });
}

fn update_shown(
    state: &mut WsHistoryState,
    connections: &[WsConnection],
    history: &Snapshot<WsFrameEntry>,
) -> Arc<Vec<Arc<WsFrameEntry>>> {
    let filter: WsFilter = (
        state.search_query.clone(),
        state.selected_connection_id,
        state.filter_opcode.clone(),
    );
    // A search for a host or path shows all messages of its connections.
    let by_url: Vec<u32> = connections
        .iter()
        .filter(|c| contains(c.url.as_bytes(), &filter.0))
        .map(|c| c.id)
        .collect();
    let matches = |frame: &WsFrameEntry| {
        let (query, connection, opcode) = &filter;
        connection.is_none_or(|id| id == frame.connection_id)
            && match opcode {
                None => true,
                Some(WsOpcode::Ping) => matches!(frame.opcode, WsOpcode::Ping | WsOpcode::Pong),
                Some(opcode) => *opcode == frame.opcode,
            }
            && (contains(frame.payload.as_bytes(), query) || by_url.contains(&frame.connection_id))
    };
    let mut cache = std::mem::take(&mut state.shown);
    let shown = cache.get(
        &history.entries,
        history.version,
        filter.clone(),
        (),
        |frame| frame.id,
        matches,
        |_| {},
    );
    state.shown = cache;
    shown
}

fn update_facts(
    state: &mut WsHistoryState,
    history: &Snapshot<WsFrameEntry>,
) -> Arc<HashMap<u64, WsFact>> {
    let only = state.selected_connection_id;
    match &state.facts {
        Some((version, of, facts)) if (*version, *of) == (history.version, only) => facts.clone(),
        _ => {
            let facts = Arc::new(facts(&history.entries, only));
            state.facts = Some((history.version, only, facts.clone()));
            facts
        }
    }
}

/// Numbers the messages, of one connection or of all, and finds out what each
/// one follows. Only messages of the same connection are related.
fn facts(frames: &[Arc<WsFrameEntry>], only: Option<u32>) -> HashMap<u64, WsFact> {
    #[derive(Default)]
    struct Last {
        time: Option<i64>,
        /// By side, data and ping or pong.
        messages: [[Option<(u64, i64)>; 2]; 2],
    }

    let mut last: HashMap<u32, Last> = HashMap::new();
    let mut links = socket::Links::default();
    let mut questions = HashMap::new();
    let mut facts = HashMap::new();
    let frames = frames
        .iter()
        .filter(|f| only.is_none_or(|id| id == f.connection_id));
    for (index, frame) in frames.enumerate() {
        let time = millis(&frame.timestamp).unwrap_or(0);
        let last = last.entry(frame.connection_id).or_default();
        let side = usize::from(frame.direction == WsDirection::ServerToClient);
        let kind = usize::from(matches!(frame.opcode, WsOpcode::Ping | WsOpcode::Pong));
        let link = links.next(frame);
        let mut cause = last.messages[1 - side][kind];
        if let Some(link) = &link {
            if link.message.asks() {
                questions.insert(frame.id, time);
            }
            // Many can be open at once, so the last one is often another.
            let question = link.question.filter(|_| side == 1);
            cause = question
                .and_then(|id| Some((id, *questions.get(&id)?)))
                .or(cause);
        }
        let fact = WsFact {
            number: index + 1,
            gap: last.time.map(|before| (time - before).max(0)),
            cause: cause.map(|(id, at)| (id, (time - at).max(0))),
            link,
        };
        facts.insert(frame.id, fact);
        last.time = Some(time);
        last.messages[side][kind] = Some((frame.id, time));
    }
    facts
}

/// Returns whether the selection moved.
fn keyboard(ui: &Ui, shown: &[Arc<WsFrameEntry>], selected: &mut Option<u64>) -> bool {
    if shown.is_empty() || ui.memory(|m| m.focused().is_some()) {
        return false;
    }
    let step =
        ui.input(|i| i.key_pressed(Key::ArrowDown) as isize - i.key_pressed(Key::ArrowUp) as isize);
    if step != 0 {
        let next = match selected.and_then(|id| shown.iter().position(|f| f.id == id)) {
            Some(at) => at.saturating_add_signed(step).min(shown.len() - 1),
            None => 0,
        };
        *selected = Some(shown[next].id);
    }
    step != 0
}

fn connection_list(
    ui: &mut Ui,
    rect: Rect,
    state: &mut WsHistoryState,
    connections: &[WsConnection],
    frames: &[Arc<WsFrameEntry>],
) -> Option<WsRepeaterTab> {
    let p = pal();
    let rest = header(ui, rect, "Connections", Tone::Plain, |ui| {
        if state.selected_connection_id.is_some() && ui.add(btn("Show all").small()).clicked() {
            state.selected_connection_id = None;
        }
    });
    if connections.is_empty() {
        let line = Rect::from_min_size(rest.min + vec2(18.0, 0.0), vec2(rest.width() - 36.0, 24.0));
        cell(
            ui,
            line,
            Align::Min,
            "None so far",
            font(W::Regular, 13.0),
            p.t2,
        );
        return None;
    }
    let mut to_repeater = None;
    rows(
        ui,
        "ws_connection_rows",
        rest,
        52.4,
        connections.len(),
        |ui, i, at| {
            let connection = &connections[connections.len() - 1 - i];
            let is_on = state.selected_connection_id == Some(connection.id);
            let is_open = connection.status == "Active";
            let is_own = connection.client_addr == WS_REPEATER;
            let response = row(ui, ("connection", connection.id), at, is_on);
            let is_hovered = ui.rect_contains_pointer(at);
            if i > 0 {
                hline(ui, at.x_range(), at.top());
            }
            let color = if is_open { p.ok } else { p.line2 };
            ui.painter()
                .circle_filled(pos2(at.left() + 22.0, at.center().y), 4.0, color);
            let line = |top: f32| {
                Rect::from_min_max(
                    at.min + vec2(37.0, top),
                    pos2(at.right() - 18.0, at.top() + top + 18.0),
                )
            };
            let count = thousands(connection.message_count);
            let end = cell(
                ui,
                line(8.0),
                Align::Max,
                &count,
                font(W::Regular, 13.0),
                p.t0,
            )
            .left();
            let place = line(8.0).with_max_x(end - 8.0);
            cell(
                ui,
                place,
                Align::Min,
                &connection.host,
                font(W::Semi, 13.0),
                p.t0,
            );
            let mut close = false;
            let mut end = at.right() - 18.0;
            if is_open && !is_own && is_hovered {
                let spot =
                    Rect::from_min_size(pos2(at.right() - 40.0, at.top() + 25.0), vec2(26.0, 25.0));
                let button = flow_right(ui, spot, 0.0, |ui| {
                    ui.add(icon_btn(icon::X).small().ghost())
                });
                close = button.on_hover_text("Close this connection").clicked();
                end = spot.left();
            } else {
                let text = if is_open { "open" } else { "closed" };
                end = end.min(
                    cell(
                        ui,
                        line(26.2),
                        Align::Max,
                        text,
                        font(W::Regular, 12.0),
                        p.t2,
                    )
                    .left(),
                );
            }
            let place = line(26.2).with_max_x(end - 8.0);
            cell(
                ui,
                place,
                Align::Min,
                &connection.path,
                font(W::Mono, 12.0),
                p.t2,
            );

            let status = if is_open { "Open" } else { &connection.status };
            let from = if is_own {
                "Opened by the Repeater".into()
            } else {
                format!("From {}", connection.client_addr)
            };
            let since = short_time(&connection.connected_at);
            let text = format!(
                "{}\n{status}\n{from}, {since}",
                websocket_url(&connection.url)
            );
            let response = response.on_hover_text(text);
            if response.clicked() && !close {
                state.selected_connection_id = (!is_on).then_some(connection.id);
            }
            response.context_menu(|ui| {
                if item_icon(ui, icon::REPEAT, "Open in Repeater", "") {
                    to_repeater = Some(tab_for(connection, WsOpcode::Text, String::new(), frames));
                }
                if item_icon(ui, icon::COPY, "Copy address", "") {
                    copy(ui, websocket_url(&connection.url), "Address");
                }
                if is_open && !is_own && item_icon(ui, icon::X, "Close this connection", "") {
                    close = true;
                }
            });
            if close {
                websocket::close_connection(connection.id);
            }
        },
    );
    to_repeater
}

fn messages(
    ui: &mut Ui,
    rect: Rect,
    shown: &[Arc<WsFrameEntry>],
    facts: &HashMap<u64, WsFact>,
    state: &mut WsHistoryState,
    connections: &[WsConnection],
    moved: bool,
) {
    let p = pal();
    let (head, body) = rect.split_top_bottom_at_y(rect.top() + 32.0);
    // Without a selected connection the messages of all of them are mixed.
    let paths = state.selected_connection_id.is_none();
    let small = || font(W::Regular, 12.0);
    let left = rect.left();
    let lanes = Lanes {
        left: left + 118.0,
        width: LANES,
    };
    let column = |row: Rect, from: f32, to: f32| {
        Rect::from_min_max(pos2(left + from, row.top()), pos2(left + to, row.bottom()))
    };
    let kind = 118.0 + LANES + 14.0;
    let path = kind + 48.0;
    let text = if paths { path + 130.0 } else { path };
    let end = rect.width() - 14.0;
    cell(ui, column(head, 18.0, 56.0), Align::Min, "#", small(), p.t2);
    cell(
        ui,
        column(head, 56.0, 104.0),
        Align::Max,
        "After",
        small(),
        p.t2,
    );
    let sides = column(head, 118.0, 118.0 + LANES);
    cell(ui, sides, Align::Min, "Client", font(W::Semi, 12.0), p.t0);
    cell(ui, sides, Align::Max, "Server", font(W::Semi, 12.0), p.t0);
    cell(
        ui,
        column(head, kind, path),
        Align::Min,
        "Type",
        small(),
        p.t2,
    );
    if paths {
        cell(
            ui,
            column(head, path, text - 12.0),
            Align::Min,
            "Connection",
            small(),
            p.t2,
        );
    }
    cell(
        ui,
        column(head, text, end),
        Align::Min,
        "Message",
        small(),
        p.t2,
    );
    cell(
        ui,
        column(head, end - 60.0, end),
        Align::Max,
        "Size",
        small(),
        p.t2,
    );

    let show = moved
        .then(|| {
            shown
                .iter()
                .position(|f| Some(f.id) == state.selected_frame_id)
        })
        .flatten();
    let id = format!("ws_messages_{:?}", state.selected_connection_id);
    rows_growing(ui, &id, body, ROW, shown.len(), show, |ui, i, at| {
        let frame = &shown[i];
        let is_on = state.selected_frame_id == Some(frame.id);
        let response = row(ui, ("frame", frame.id), at, is_on);
        let fact = facts.get(&frame.id).cloned().unwrap_or_default();
        let number = fact.number.to_string();
        cell(
            ui,
            column(at, 18.0, 56.0),
            Align::Min,
            &number,
            font(W::Mono, 12.0),
            p.t2,
        );
        if let Some(gap) = fact.gap {
            // Messages that belong together follow each other quickly.
            let color = if gap < 100 { p.t0 } else { p.t2 };
            let gap = short_duration(gap as u64);
            cell(
                ui,
                column(at, 50.0, 104.0),
                Align::Max,
                &gap,
                small(),
                color,
            );
        }
        lanes.message(ui.painter(), at, frame, is_on);
        let name = opcode_name(&frame.opcode);
        cell(ui, column(at, kind, path), Align::Min, name, small(), p.t2);
        if paths {
            let found = connections.iter().find(|c| c.id == frame.connection_id);
            let name = found.map_or("", |c| c.path.as_str());
            cell(
                ui,
                column(at, path, text - 12.0),
                Align::Min,
                name,
                font(W::Mono, 12.0),
                p.t2,
            );
        }
        let size = short_size(frame.length);
        let size = cell(
            ui,
            column(at, end - 60.0, end),
            Align::Max,
            &size,
            small(),
            p.t2,
        );
        let color = if is_on { p.t0 } else { p.t1 };
        let place = Rect::from_min_max(
            pos2(left + text, at.top()),
            pos2(size.left() - 12.0, at.bottom()),
        );
        message_cell(ui, place, frame, fact.link.as_ref(), color);
        if response.clicked() {
            state.selected_frame_id = (!is_on).then_some(frame.id);
        }
        response.context_menu(|ui| {
            if item_icon(ui, icon::COPY, "Copy message", "") {
                copy(ui, frame.payload.clone(), "Message");
            }
        });
    });
}

/// The query in a message, the way people write it.
fn question_in(frame: &WsFrameEntry) -> Option<String> {
    let asks = frame.graphql().is_some_and(|message| message.asks());
    asks.then(|| socket::readable(&frame.payload)).flatten()
}

/// Shows a payload as high as it is, and returns that height.
fn payload(ui: &mut Ui, rect: Rect, id: &str, frame: &WsFrameEntry, view: PayloadView) -> f32 {
    let is_shown_as_text = view == PayloadView::Text || frame.opcode != WsOpcode::Binary;
    if view == PayloadView::Hex || !is_shown_as_text {
        let height = hex_height(ui, rect.width(), frame.payload_bytes.len()).min(rect.height());
        let place = Rect::from_min_size(rect.min, vec2(rect.width(), height));
        hex_edit(ui, place, id, &mut frame.payload_bytes.clone(), false);
        return height;
    }
    let (text, language) = match view {
        PayloadView::GraphQl => match question_in(frame) {
            Some(text) => (text, Language::GraphQl),
            None => (readable(&frame.payload), Language::Body),
        },
        PayloadView::Json => (readable(&frame.payload), Language::Body),
        _ => (frame.payload.clone(), Language::Body),
    };
    let height = match text.len() {
        0..=20_000 => {
            let width = rect.width() - 68.0;
            let galley = syntax::layouter(ui, &text, language, width);
            (galley.size().y + 16.0).min(rect.height())
        }
        _ => rect.height(),
    };
    let place = Rect::from_min_size(rect.min, vec2(rect.width(), height));
    code_view(ui, place, id, &text, language, &Notes::default());
    height
}

fn message(
    ui: &mut Ui,
    rect: Rect,
    frame: &WsFrameEntry,
    facts: &HashMap<u64, WsFact>,
    state: &mut WsHistoryState,
    connections: &[WsConnection],
    frames: &[Arc<WsFrameEntry>],
) -> Option<WsRepeaterTab> {
    let p = pal();
    let mut to_repeater = None;
    let connection = connections.iter().find(|c| c.id == frame.connection_id);
    let fact = facts.get(&frame.id).cloned().unwrap_or_default();
    let title = match fact.number {
        0 => "Message".to_string(),
        number => format!("Message {number}"),
    };
    let rest = header(ui, rect, &title, tone(&frame.direction), |ui| {
        let close = ui.add(icon_btn(icon::X).small().ghost());
        if close.on_hover_text("Close").clicked() {
            state.selected_frame_id = None;
        }
        let button = ui.add(icon_btn(icon::COPY).small().ghost());
        if button.on_hover_text("Copy message").clicked() {
            let text = match state.payload_view {
                PayloadView::Text => frame.payload.clone(),
                PayloadView::GraphQl => {
                    question_in(frame).unwrap_or_else(|| readable(&frame.payload))
                }
                PayloadView::Json => readable(&frame.payload),
                PayloadView::Hex => hex::encode(&frame.payload_bytes),
            };
            copy(ui, text, "Message");
        }
        if let Some(connection) = connection {
            let button = ui.add(btn("Repeater").icon(icon::REPEAT).small());
            // Nobody sends answers, but what they answer.
            let question = fact.link.as_ref().and_then(|link| link.question);
            let question = question.and_then(|id| frames.iter().find(|f| f.id == id));
            let hint = match question {
                Some(_) => "Edit what it answers and send it over a new connection",
                None => "Edit it and send it over a new connection",
            };
            if button.on_hover_text(hint).clicked() {
                let source = question.map_or(frame, |question| question);
                let (opcode, payload) = (source.opcode.clone(), source.payload.clone());
                to_repeater = Some(tab_for(connection, opcode, payload, frames));
            }
        }
    });
    let line = Rect::from_min_size(rest.min + vec2(18.0, 10.0), vec2(rest.width() - 28.0, 25.0));
    flow(ui, line, 0.0, |ui| {
        let mut views = vec![
            (PayloadView::Text, "Text"),
            (PayloadView::Json, "JSON"),
            (PayloadView::Hex, "Hex"),
        ];
        let mut view = state.payload_view;
        if frame.graphql().is_some_and(|message| message.asks()) {
            views.insert(2, (PayloadView::GraphQl, "GraphQL"));
        } else if view == PayloadView::GraphQl {
            // The choice stays for the next message.
            view = PayloadView::Json;
        }
        if seg(ui, &mut view, &views, true) {
            state.payload_view = view;
        }
    });
    let place = rest.with_min_y(rest.top() + 38.5);
    let cause = fact
        .cause
        .and_then(|(id, gap)| Some((frames.iter().find(|f| f.id == id)?, gap)));
    let Some((cause, gap)) = cause else {
        payload(ui, place, "ws_message", frame, state.payload_view);
        return to_repeater;
    };

    let space = place.with_max_y(place.top() + place.height() * 0.55);
    let height = payload(ui, space, "ws_message", frame, state.payload_view);
    let top = place.top() + height + 8.0;
    hline(ui, rect.x_range(), top);
    let number = facts.get(&cause.id).map_or(0, |fact| fact.number);
    let is_up = frame.direction == WsDirection::ClientToServer;
    let verb = if is_up { "Sent" } else { "Came" };
    let text = format!(
        "{verb} {} after message {number}",
        short_duration(gap as u64)
    );
    let line = Rect::from_min_size(
        pos2(rect.left() + 18.0, top + 13.8),
        vec2(rect.width() - 36.0, 18.0),
    );
    cell(ui, line, Align::Min, &text, font(W::Semi, 13.0), p.t0);
    let go = ui
        .interact(line, ui.id().with("cause"), egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(
            match fact.link.is_some_and(|link| link.question.is_some()) {
                true => "What this belongs to. Click to select it.",
                false => "The last message of the other side. Click to select it.",
            },
        );
    if go.clicked() {
        state.selected_frame_id = Some(cause.id);
    }
    let bottom = rect.bottom() - if is_up { 0.0 } else { 48.0 };
    let space = Rect::from_min_max(
        pos2(rect.left(), top + 30.6),
        pos2(rect.right(), bottom.max(top + 31.0)),
    );
    let height = payload(ui, space, "ws_cause", cause, state.payload_view);
    if is_up {
        return to_repeater;
    }
    let line = Rect::from_min_size(
        pos2(rect.left() + 18.0, space.top() + height + 7.0),
        vec2(rect.width() - 28.0, 25.0),
    );
    flow(ui, line, 0.0, |ui| {
        let is_open = connection.is_some_and(|c| c.status == "Active");
        let button = btn(format!("Send message {number} again"))
            .icon(icon::REPEAT)
            .small();
        let hint = match is_open {
            true => "Sends it over the same open connection",
            false => {
                "This connection is closed. Opens it in the Repeater to send it over a new one."
            }
        };
        if !ui.add(button).on_hover_text(hint).clicked() {
            return;
        }
        if websocket::send_as_client(
            cause.connection_id,
            &cause.opcode,
            cause.payload_bytes.clone(),
        ) {
            toast(ui.ctx(), format!("Message {number} sent again"));
        } else if let Some(connection) = connection {
            to_repeater = Some(tab_for(
                connection,
                cause.opcode.clone(),
                cause.payload.clone(),
                frames,
            ));
        }
    });
    to_repeater
}

fn export_menu(ui: &mut Ui, connections: &[WsConnection], frames: &[Arc<WsFrameEntry>]) {
    type Render = fn(&[WsConnection], &[Arc<WsFrameEntry>]) -> String;
    let formats: [(&str, &str, Render); 3] = [
        ("JSON with connections", "json", to_json),
        ("CSV table", "csv", to_csv),
        ("Plain text log", "log", to_log),
    ];
    for (label, extension, render) in formats {
        if item(ui, label, false) {
            save(ui.ctx(), "ajproxy_ws_history", extension, || {
                render(connections, frames)
            });
        }
    }
}

fn to_json(connections: &[WsConnection], frames: &[Arc<WsFrameEntry>]) -> String {
    #[derive(Serialize)]
    struct Export<'a> {
        connections: &'a [WsConnection],
        frames: &'a [Arc<WsFrameEntry>],
    }
    serde_json::to_string_pretty(&Export {
        connections,
        frames,
    })
    .unwrap_or_default()
}

fn arrow(direction: &WsDirection) -> &'static str {
    match direction {
        WsDirection::ClientToServer => "Client->Server",
        WsDirection::ServerToClient => "Server->Client",
    }
}

fn to_csv(_: &[WsConnection], frames: &[Arc<WsFrameEntry>]) -> String {
    let mut out = String::from("FrameID,Timestamp,ConnID,Direction,Opcode,Length,Payload\n");
    for f in frames {
        out += &csv_row(&[
            &f.id.to_string(),
            &f.timestamp,
            &f.connection_id.to_string(),
            arrow(&f.direction),
            f.opcode.label(),
            &f.length.to_string(),
            &f.payload,
        ]);
    }
    out
}

fn to_log(connections: &[WsConnection], frames: &[Arc<WsFrameEntry>]) -> String {
    let mut out = String::new();
    for c in connections {
        out += &format!(
            "#{} {} ({}), connected at {}\n",
            c.id, c.url, c.status, c.connected_at
        );
    }
    for f in frames {
        out += &format!(
            "\n[{}] #{} {} {} {} B\n{}\n",
            f.timestamp,
            f.connection_id,
            arrow(&f.direction),
            f.opcode.label(),
            f.length,
            f.payload
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::websocket::protocol::WsRawFrame;

    fn frame(connection: u32, is_up: bool, opcode: WsOpcode, second: u32) -> Arc<WsFrameEntry> {
        let raw = WsRawFrame {
            fin: true,
            reserved: 0,
            opcode_u8: opcode.code(),
            mask_key: None,
            payload: vec![],
        };
        let direction = match is_up {
            true => WsDirection::ClientToServer,
            false => WsDirection::ServerToClient,
        };
        let mut entry = WsFrameEntry::new(connection, direction, &raw);
        entry.timestamp = format!("2026-12-27 10:00:{second:02}.000");
        Arc::new(entry)
    }

    #[test]
    fn answers_belong_to_the_last_message_of_the_other_side() {
        let frames = [
            frame(1, true, WsOpcode::Text, 0),
            frame(2, true, WsOpcode::Text, 1),
            frame(1, false, WsOpcode::Ping, 2),
            frame(1, true, WsOpcode::Pong, 3),
            frame(1, false, WsOpcode::Text, 5),
            frame(1, false, WsOpcode::Text, 6),
        ];
        let facts = facts(&frames, Some(1));
        assert!(!facts.contains_key(&frames[1].id));
        let fact = |i: usize| facts[&frames[i].id].clone();
        assert_eq!(
            fact(0),
            WsFact {
                number: 1,
                gap: None,
                cause: None,
                link: None,
            }
        );
        assert_eq!(fact(3).cause, Some((frames[2].id, 1000)));
        // The pong is no question that this could answer.
        assert_eq!(fact(4).cause, Some((frames[0].id, 5000)));
        assert_eq!((fact(5).number, fact(5).gap), (5, Some(1000)));
        assert_eq!(fact(5).cause, Some((frames[0].id, 6000)));
    }
}
