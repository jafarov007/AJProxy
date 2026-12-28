use egui::{pos2, vec2, Align, Key, Modifiers, Rect, Ui};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use super::*;
use crate::proxy::websocket::protocol::WsRawFrame;
use crate::proxy::websocket::repeater_client::{Event, Opening, Socket};
use crate::ui::hex::hex_edit;
use crate::ui::syntax::Language;

const ROW: f32 = 46.0;
const LANES: f32 = 170.0;

// Sockets and their events, keyed by tab id. The receiver threads write to
// the queue and the UI drains it on every frame. Every socket has a serial
// number, so that late events of an old one do not touch its successor.
static SOCKETS: LazyLock<Mutex<HashMap<usize, (usize, Socket)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static EVENTS: Mutex<Vec<(usize, usize, Event)>> = Mutex::new(Vec::new());

/// Ends the connection of a tab, for the reason that the conversation shows.
fn close(tab: &mut WsRepeaterTab, reason: &str) {
    if let Ok(mut sockets) = SOCKETS.lock() {
        sockets.remove(&tab.id);
    }
    if tab.state == WsState::Open {
        captured::set_closed(tab.connection_id, reason);
    }
    tab.state = WsState::Closed;
    tab.log.push(WsLogLine::Note(reason.to_string()));
}

/// Ends the connections of tabs that will be put away.
pub fn close_all(tabs: &mut [WsRepeaterTab]) {
    for tab in tabs {
        if tab.state != WsState::Closed {
            close(tab, "Closed with the project");
        }
    }
}

/// Takes in what happened to the sockets since the last frame.
pub fn receive(tabs: &mut [WsRepeaterTab]) {
    let events = EVENTS
        .lock()
        .map(|mut queue| std::mem::take(&mut *queue))
        .unwrap_or_default();
    for (tab_id, serial, event) in events {
        let is_current = SOCKETS
            .lock()
            .is_ok_and(|sockets| sockets.get(&tab_id).is_some_and(|(s, _)| *s == serial));
        let Some(tab) = tabs.iter_mut().find(|t| t.id == tab_id) else {
            continue;
        };
        if !is_current {
            continue;
        }
        match event {
            Event::Connected => connected(tab),
            Event::Frame(mut frame) => {
                frame.connection_id = tab.connection_id;
                captured::push_ws_frame(frame.clone());
                tab.log.push(WsLogLine::Message(frame));
            }
            Event::Closed(reason) => close(tab, &reason),
        }
    }
}

/// From now on the history shows the connection, too, with the messages that
/// waited for it.
fn connected(tab: &mut WsRepeaterTab) {
    tab.state = WsState::Open;
    let url = url::Url::parse(tab.target_url.trim()).ok();
    let part = |range: fn(&url::Url) -> String| url.as_ref().map(range).unwrap_or_default();
    captured::push_ws_connection(WsConnection {
        id: tab.connection_id,
        url: tab.target_url.clone(),
        host: part(|url| url.host_str().unwrap_or_default().to_string()),
        path: part(|url| url[url::Position::BeforePath..url::Position::AfterQuery].to_string()),
        client_addr: WS_REPEATER.into(),
        connected_at: now(),
        status: "Active".into(),
        message_count: 0,
        request: format!("GET / HTTP/1.1\n{}", tab.headers).into(),
    });
    for line in &tab.log {
        if let WsLogLine::Message(frame) = line {
            if frame.connection_id == tab.connection_id {
                captured::push_ws_frame(frame.clone());
            }
        }
    }
}

fn connect(tab: &mut WsRepeaterTab) {
    static NEXT_SERIAL: AtomicUsize = AtomicUsize::new(1);
    let serial = NEXT_SERIAL.fetch_add(1, Ordering::Relaxed);
    let id = tab.id;
    tab.state = WsState::Connecting;
    tab.connection_id = captured::next_ws_conn_id();
    let greeting = tab.opening.trim();
    let greeting = json::compact(greeting).unwrap_or_else(|| greeting.to_string());
    let opening = Opening {
        url: tab.target_url.clone(),
        headers: tab.headers.clone(),
        is_greeted: socket::read(&greeting).is_some_and(|own| own.greets),
    };
    let socket = Socket::open(opening, move |event| {
        if let Ok(mut queue) = EVENTS.lock() {
            queue.push((id, serial, event));
        }
        crate::wake::wake_ui();
    });
    if let Ok(mut sockets) = SOCKETS.lock() {
        sockets.insert(id, (serial, socket));
    }
    if !greeting.is_empty() {
        transmit(tab, WsOpcode::Text, greeting.into_bytes());
    }
}

/// What the text in the editor stands for.
fn payload_of(tab: &WsRepeaterTab) -> Vec<u8> {
    if tab.one_line && tab.send_opcode == WsOpcode::Text {
        if let Some(line) = json::compact(&tab.payload_input) {
            return line.into_bytes();
        }
    }
    tab.send_opcode.payload_bytes(&tab.payload_input)
}

fn send(tab: &mut WsRepeaterTab, opcode: WsOpcode, payload: Vec<u8>) {
    if tab.state == WsState::Closed {
        connect(tab);
    }
    transmit(tab, opcode, payload);
}

/// Hands a message to the connection, which sends it as soon as it can.
fn transmit(tab: &mut WsRepeaterTab, opcode: WsOpcode, payload: Vec<u8>) {
    let frame = WsRawFrame {
        fin: true,
        reserved: 0,
        opcode_u8: opcode.code(),
        mask_key: None,
        payload: payload.clone(),
    };
    let sent = SOCKETS.lock().is_ok_and(|sockets| {
        sockets
            .get(&tab.id)
            .is_some_and(|(_, s)| s.send(opcode, payload))
    });
    if !sent && tab.state == WsState::Connecting {
        // It failed already, and the reason is on its way.
        return;
    }
    if !sent {
        return close(tab, "The connection is no longer open.");
    }
    let entry = WsFrameEntry::new(tab.connection_id, WsDirection::ClientToServer, &frame);
    if let Some(asked) = entry.graphql().and_then(|own| own.operation.as_ref()) {
        if let Some((target, path)) = place_of(&tab.target_url) {
            let asked = std::slice::from_ref(&**asked);
            crate::targets::note_test(&target, &path, asked);
        }
    }
    if tab.state == WsState::Open {
        captured::push_ws_frame(entry.clone());
    }
    tab.log.push(WsLogLine::Message(entry));
}

fn place_of(url: &str) -> Option<(Target, String)> {
    let url = url::Url::parse(url.trim()).ok()?;
    let target = Target::from_url(url.as_str())?;
    let path = &url[url::Position::BeforePath..url::Position::AfterPath];
    Some((target, path.to_string()))
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    page: &mut WsSubTab,
    tabs: &mut Vec<WsRepeaterTab>,
    active: &mut usize,
    connections: &[WsConnection],
    frames: &[Arc<WsFrameEntry>],
    scope: &Scope,
) {
    if tabs.is_empty() {
        tabs.push(WsRepeaterTab::default());
    }
    *active = (*active).min(tabs.len() - 1);
    let parts = split_y(rect, &[2.0 * BAR, 0.0], pal().gap);
    pane(ui, parts[0], "ws_target", |ui| {
        let (top, target) = parts[0].split_top_bottom_at_y(parts[0].top() + BAR);
        let end = bar(ui, top, page, |_| {});
        let space = Rect::from_min_max(pos2(end + 2.0, top.top()), top.max - vec2(10.0, 0.0));
        tab_strip(ui, space, tabs, active);
        hline(ui, target.x_range(), target.top());
        target_bar(ui, target, &mut tabs[*active], connections, frames, scope);
    });
    let tab = &mut tabs[*active];
    let [left, right] = draggable(ui, "ws_repeater", parts[1], false, 400.0, 300.0);
    pane(ui, left, "ws_payload", |ui| editor(ui, left, tab));
    pane(ui, right, "ws_conversation", |ui| {
        conversation(ui, right, tab)
    });
}

fn tab_strip(ui: &mut Ui, rect: Rect, tabs: &mut Vec<WsRepeaterTab>, active: &mut usize) {
    let names: Vec<String> = tabs.iter().map(|t| t.name.clone()).collect();
    let mut close_tab = None;
    let strip = super::super::kit::tabs(ui, rect, "ws_repeater_tabs", &names, *active, |ui, i| {
        rename(ui, &mut tabs[i].name);
        if item_icon(ui, icon::X, "Close", "") {
            close_tab = Some(i);
        }
    });
    if let Some(i) = strip.select {
        *active = i;
    }
    if strip.add {
        tabs.push(WsRepeaterTab::default());
        *active = tabs.len() - 1;
    }
    if let Some(i) = close_tab.or(strip.close) {
        close(&mut tabs[i], "The tab was closed.");
        tabs.remove(i);
        if tabs.is_empty() {
            tabs.push(WsRepeaterTab::default());
        }
        if i < *active {
            *active -= 1;
        }
        *active = (*active).min(tabs.len() - 1);
    }
}

fn target_bar(
    ui: &mut Ui,
    rect: Rect,
    tab: &mut WsRepeaterTab,
    connections: &[WsConnection],
    frames: &[Arc<WsFrameEntry>],
    scope: &Scope,
) {
    let p = pal();
    let is_closed = tab.state == WsState::Closed;
    let ready = !tab.target_url.trim().is_empty();
    let left = rect.with_min_x(rect.left() + 18.0);
    flow(ui, left, 7.0, |ui| {
        let width = (rect.width() - 480.0).clamp(160.0, 400.0);
        let mut url = tab.target_url.clone();
        let address = field(width)
            .mono()
            .hint("wss://example.com/socket")
            .show(ui, &mut url);
        if is_closed {
            tab.target_url = url;
        } else {
            address.on_hover_text("Disconnect to change the address");
        }
        menu(ui, "ws_captured", btn("Captured").caret(), |ui| {
            let mut found: Vec<(String, &WsConnection)> = vec![];
            for connection in connections.iter().rev() {
                let url = websocket_url(&connection.url);
                if found.len() < 20 && found.iter().all(|(known, _)| *known != url) {
                    found.push((url, connection));
                }
            }
            if found.is_empty() {
                muted(ui, "No connection was captured yet.");
            }
            for (url, connection) in found {
                if item(ui, &url, url == tab.target_url) && url != tab.target_url {
                    if tab.state != WsState::Closed {
                        close(tab, "Disconnected.");
                    }
                    connect_like(tab, connection, frames, None);
                }
            }
        });
        let title = match tab
            .headers
            .lines()
            .filter(|line| line.contains(':'))
            .count()
        {
            0 => "Handshake".to_string(),
            count => format!("Handshake, {}", plural(count, "header")),
        };
        let hint = "The headers of the connection, and a message that always goes first";
        menu(ui, "ws_handshake", btn(title).caret(), |ui| {
            handshake(ui, tab)
        })
        .on_hover_text(hint);
    });
    let right = Rect::from_min_max(rect.min, rect.max - vec2(10.0, 0.0));
    flow_right(ui, right, 7.0, |ui| {
        let button = btn("Send")
            .icon(icon::PAPER_PLANE_RIGHT)
            .primary()
            .enabled(ready);
        let clicked = ui.add(button).on_hover_text("Ctrl+Enter").clicked();
        let shortcut = ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
        let target = Target::from_url(tab.target_url.trim());
        let refusal = target.and_then(|target| scope.refusal(&target));
        if (clicked || shortcut) && ready {
            match &refusal {
                Some(reason) => toast_error(ui.ctx(), reason.as_str()),
                None => send(tab, tab.send_opcode.clone(), payload_of(tab)),
            }
        }
        if is_closed {
            if ui.add(btn("Connect").enabled(ready)).clicked() && ready {
                match refusal {
                    Some(reason) => toast_error(ui.ctx(), reason),
                    None => connect(tab),
                }
            }
        } else if ui.add(btn("Disconnect")).clicked() {
            close(tab, "Disconnected.");
        }
        ui.add_space(4.0);
        let (text, color) = match tab.state {
            WsState::Open => ("Connected", p.ok),
            WsState::Connecting => ("Connecting…", p.chart[2]),
            WsState::Closed => ("Not connected", p.line2),
        };
        label(ui, text, W::Regular, 13.0, p.t0);
        dot(ui, color);
    });
}

/// What is said before the messages of a tab.
fn handshake(ui: &mut Ui, tab: &mut WsRepeaterTab) {
    let mut part = |title: &str, note: &str, height: f32, text: &mut String| {
        ui.add_space(4.0);
        label(ui, title, W::Semi, 13.0, pal().t0);
        muted(ui, note);
        ui.add_space(5.0);
        let size = vec2(460.0, height);
        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let line = egui::Stroke::new(1.0_f32, pal().line2);
        ui.painter()
            .rect_stroke(rect, egui::Rounding::same(3.0), line);
        let inside = rect.shrink(1.0).with_min_x(rect.left() - 12.0);
        let id = format!("ws_{title}_{}", tab.id);
        code_edit(ui, inside, &id, text, Language::Body, &Notes::default());
        ui.add_space(6.0);
    };
    let note = "One in each line, in place of the usual ones or besides them";
    part("Headers", note, 108.0, &mut tab.headers);
    let note = "Goes out by itself after connecting. In GraphQL, the others wait for the answer";
    part("First message", note, 128.0, &mut tab.opening);
    if tab.state != WsState::Closed {
        muted(ui, "Changes count from the next connection on.");
    }
}

fn editor(ui: &mut Ui, rect: Rect, tab: &mut WsRepeaterTab) {
    let mut opcode = tab.send_opcode.clone();
    let mut rest = header(ui, rect, "Message", Tone::Request, |ui| {
        let types = [
            (WsOpcode::Text, "Text"),
            (WsOpcode::Binary, "Binary"),
            (WsOpcode::Ping, "Ping"),
            (WsOpcode::Pong, "Pong"),
        ];
        seg(ui, &mut opcode, &types, true);
    });
    if opcode != tab.send_opcode {
        // Binary data is kept as hex digits, the bytes stay the same.
        let is_hex = |opcode: &WsOpcode| *opcode == WsOpcode::Binary;
        if is_hex(&opcode) != is_hex(&tab.send_opcode) {
            let bytes = tab.send_opcode.payload_bytes(&tab.payload_input);
            tab.payload_input = opcode.payload_text(&bytes);
        }
        tab.send_opcode = opcode;
    }
    let id = format!("ws_payload_{}", tab.id);
    if tab.send_opcode == WsOpcode::Binary {
        let mut bytes = tab.send_opcode.payload_bytes(&tab.payload_input);
        if hex_edit(ui, rest, &id, &mut bytes, true) {
            tab.payload_input = tab.send_opcode.payload_text(&bytes);
        }
        return;
    }
    let is_long = tab.payload_input.trim().contains('\n');
    let is_text = tab.send_opcode == WsOpcode::Text;
    let is_query = is_text && is_graphql(ui, tab.view, &tab.payload_input, Source::Message);
    let is_split = is_query && tab.view == MessageView::GraphQl;
    let has_choice = is_long && json::compact(&tab.payload_input).is_some();
    if is_text && (has_choice || is_query) {
        let (text, foot) = rest.split_top_bottom_at_y(rest.bottom() - 40.0);
        rest = text;
        if is_split {
            hline(ui, foot.x_range(), foot.top());
        }
        let mut foot = foot.with_min_x(foot.left() + 18.0);
        if is_query {
            foot.max.x -= 10.0;
            flow_right(ui, foot, 0.0, |ui| {
                let views = [
                    (MessageView::Text, "JSON"),
                    (MessageView::GraphQl, "GraphQL"),
                ];
                seg(ui, &mut tab.view, &views, true);
                foot.max.x = ui.min_rect().left() - 8.0;
            });
        }
        if has_choice && !is_split {
            let name = match foot.width() {
                200.0.. => "Send this JSON on one line",
                _ => "Send on one line",
            };
            flow(ui, foot, 0.0, |ui| {
                check(ui, &mut tab.one_line, name)
                    .on_hover_text("The line breaks are only there to edit it")
            });
        }
    }
    let text = &mut tab.payload_input;
    if is_split && edit_query(ui, rest, &id, text, Source::Message) {
        return;
    }
    code_edit(ui, rest, &id, text, Language::Body, &Notes::default());
}

fn conversation(ui: &mut Ui, rect: Rect, tab: &mut WsRepeaterTab) {
    let p = pal();
    let messages = || {
        tab.log.iter().filter_map(|line| match line {
            WsLogLine::Message(frame) => Some(frame),
            WsLogLine::Note(_) => None,
        })
    };
    let all = messages().count();
    let sent = messages()
        .filter(|f| f.direction == WsDirection::ClientToServer)
        .count();
    let mut clear = false;
    let rest = header(ui, rect, "Conversation", Tone::Plain, |ui| {
        if tab.log.is_empty() {
            return;
        }
        let button = ui.add(icon_btn(icon::ERASER).small().ghost());
        clear = button.on_hover_text("Clear conversation").clicked();
        muted(
            ui,
            format!(
                "{} sent, {} received",
                thousands(sent),
                thousands(all - sent)
            ),
        );
    });
    if clear {
        tab.log.clear();
        tab.shown = None;
    }
    if tab.log.is_empty() {
        let hint = "Press Send to connect and send the message.";
        return empty(ui, rest, icon::PLUGS_CONNECTED, "Nothing sent yet", hint);
    }

    let shown = tab.shown.and_then(|i| match tab.log.get(i) {
        Some(WsLogLine::Message(frame)) => Some(frame.clone()),
        _ => None,
    });
    let (list, detail) = match &shown {
        Some(frame) => {
            let (list, detail) = rest.split_top_bottom_at_y(rest.top() + rest.height() * 0.6);
            (list, Some((frame, detail)))
        }
        None => (rest, None),
    };
    let (head, body) = list.split_top_bottom_at_y(list.top() + 28.0);
    let left = rect.left() + 18.0;
    let lanes = Lanes { left, width: LANES };
    let column = |row: Rect, from: f32, to: f32| {
        Rect::from_min_max(pos2(left + from, row.top()), pos2(left + to, row.bottom()))
    };
    let small = || font(W::Regular, 12.0);
    let (after, text) = (LANES + 66.0, LANES + 84.0);
    let end = rect.width() - 18.0 - 12.0;
    let sides = column(head, 0.0, LANES);
    cell(ui, sides, Align::Min, "You", font(W::Semi, 12.0), p.t0);
    cell(ui, sides, Align::Max, "Server", font(W::Semi, 12.0), p.t0);
    cell(
        ui,
        column(head, LANES, after),
        Align::Max,
        "After",
        small(),
        p.t2,
    );
    cell(
        ui,
        column(head, text, end),
        Align::Min,
        "Message",
        small(),
        p.t2,
    );

    let mut links = socket::Links::default();
    let links: Vec<Option<Link>> = tab
        .log
        .iter()
        .map(|line| match line {
            WsLogLine::Message(frame) => links.next(frame),
            WsLogLine::Note(_) => None,
        })
        .collect();
    // Answers count from the last message that was sent.
    let mut last_sent = None;
    let delays: Vec<Option<i64>> = tab
        .log
        .iter()
        .map(|line| match line {
            WsLogLine::Message(frame) => {
                let time = millis(&frame.timestamp);
                if frame.direction == WsDirection::ClientToServer {
                    last_sent = time;
                    return None;
                }
                Some((time? - last_sent?).max(0))
            }
            WsLogLine::Note(_) => None,
        })
        .collect();
    let mut again = None;
    let mut edit = None;
    let mut select = None;
    let id = format!("ws_conversation_{}", tab.id);
    rows_growing(ui, &id, body, ROW, tab.log.len(), None, |ui, i, at| {
        let frame = match &tab.log[i] {
            WsLogLine::Message(frame) => frame,
            WsLogLine::Note(note) => {
                lanes.sides(ui.painter(), at);
                cell(
                    ui,
                    column(at, text, end),
                    Align::Min,
                    note,
                    font(W::Regular, 12.5),
                    p.t2,
                );
                return;
            }
        };
        let is_on = tab.shown == Some(i);
        let response = row(ui, ("line", i), at, is_on);
        lanes.message(ui.painter(), at, frame, is_on);
        if let Some(delay) = delays[i] {
            let delay = short_duration(delay as u64);
            cell(
                ui,
                column(at, LANES, after),
                Align::Max,
                &delay,
                small(),
                p.t2,
            );
        }
        let mut place = column(at, text, end);
        if frame.direction == WsDirection::ClientToServer {
            flow_right(ui, place, 0.0, |ui| {
                if ui
                    .add(btn("Again").icon(icon::REPEAT).small().ghost())
                    .clicked()
                {
                    again = Some(i);
                }
                let button = ui.add(btn("Edit").icon(icon::PENCIL_SIMPLE).small().ghost());
                if button
                    .on_hover_text("Puts this message into the editor")
                    .clicked()
                {
                    edit = Some(i);
                }
                place.max.x = ui.min_rect().left() - 12.0;
            });
        }
        if frame.payload.is_empty() {
            let name = opcode_name(&frame.opcode);
            cell(ui, place, Align::Min, name, small(), p.t2);
        } else {
            let color = match links[i] {
                Some(_) => p.t1,
                None => message_color(frame, p.t0),
            };
            message_cell(ui, place, frame, links[i].as_ref(), color);
        }
        let kind = format!(
            "{}, {}",
            opcode_name(&frame.opcode),
            short_size(frame.length)
        );
        if response.on_hover_text(kind).clicked() {
            select = Some((!is_on).then_some(i));
        }
    });

    if let Some((frame, detail)) = detail {
        hline(ui, detail.x_range(), detail.top());
        let title = match frame.direction {
            WsDirection::ClientToServer => "Sent",
            WsDirection::ServerToClient => "Received",
        };
        let place = header(ui, detail, title, tone(&frame.direction), |ui| {
            if ui.add(icon_btn(icon::X).small().ghost()).clicked() {
                select = Some(None);
            }
            let button = ui.add(icon_btn(icon::COPY).small().ghost());
            if button.on_hover_text("Copy message").clicked() {
                copy(ui, frame.payload.clone(), "Message");
            }
        });
        if frame.opcode == WsOpcode::Binary {
            let mut bytes = frame.payload_bytes.clone();
            hex_edit(ui, place, "ws_line", &mut bytes, false);
        } else {
            let text = readable(&frame.payload);
            code_view(
                ui,
                place,
                "ws_line",
                &text,
                Language::Body,
                &Notes::default(),
            );
        }
    }

    if let Some(shown) = select {
        tab.shown = shown;
    }
    let frame = |i: Option<usize>| match tab.log.get(i?) {
        Some(WsLogLine::Message(frame)) => Some(frame.clone()),
        _ => None,
    };
    let (again, edit) = (frame(again), frame(edit));
    if let Some(frame) = again {
        send(tab, frame.opcode, frame.payload_bytes);
    }
    if let Some(frame) = edit {
        tab.payload_input = match frame.opcode {
            WsOpcode::Text => readable(&frame.payload),
            _ => frame.payload,
        };
        tab.send_opcode = frame.opcode;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_sent_on_one_line_unless_told_otherwise() {
        let mut tab = WsRepeaterTab::new(
            "https://a.test/x".into(),
            WsOpcode::Text,
            r#"{"a":1}"#.into(),
        );
        assert_eq!(tab.target_url, "wss://a.test/x");
        assert!(tab.payload_input.contains('\n'));
        assert_eq!(payload_of(&tab), br#"{"a":1}"#);
        tab.one_line = false;
        assert_eq!(payload_of(&tab), tab.payload_input.as_bytes());
        tab.one_line = true;
        tab.payload_input = "not\njson".into();
        assert_eq!(payload_of(&tab), b"not\njson");
        tab.send_opcode = WsOpcode::Binary;
        tab.payload_input = "00 ff".into();
        assert_eq!(payload_of(&tab), [0, 255]);
    }
}
