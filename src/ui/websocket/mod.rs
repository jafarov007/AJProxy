pub mod history;
pub mod intercept;
pub mod repeater;

use egui::{pos2, vec2, Align, Color32, Painter, Rect, Shape, Stroke, Ui};

use super::graphql::{edit as edit_query, is_graphql, view_switch, Source};
use super::kit::*;
use crate::codec::json;
use crate::graphql::socket::{self, Link};
use crate::graphql::Kind;
use crate::models::*;
use crate::proxy::websocket::repeater_client::own_headers;
use crate::proxy::{history as captured, holding};
use std::sync::Arc;

const BAR: f32 = 46.0;

#[allow(clippy::too_many_arguments)]
pub fn render(
    ui: &mut Ui,
    rect: Rect,
    page: &mut WsSubTab,
    history_state: &mut WsHistoryState,
    intercept_state: &mut WsInterceptState,
    repeater_tabs: &mut Vec<WsRepeaterTab>,
    active_repeater_tab: &mut usize,
    connections: &[WsConnection],
    frames: &crate::capture::Snapshot<WsFrameEntry>,
    scope: &Scope,
) {
    let to_repeater = match page {
        WsSubTab::History => history::render(ui, rect, page, history_state, connections, frames),
        WsSubTab::Intercept => {
            let frames = &frames.entries;
            intercept::render(ui, rect, page, intercept_state, connections, frames)
        }
        WsSubTab::Repeater => {
            repeater::render(
                ui,
                rect,
                page,
                repeater_tabs,
                active_repeater_tab,
                connections,
                &frames.entries,
                scope,
            );
            None
        }
    };
    if let Some(tab) = to_repeater {
        repeater_tabs.push(tab);
        *active_repeater_tab = repeater_tabs.len() - 1;
        *page = WsSubTab::Repeater;
    }
}

/// The bar with the three pages. Returns where `left` ends.
fn bar(ui: &mut Ui, rect: Rect, page: &mut WsSubTab, left: impl FnOnce(&mut Ui)) -> f32 {
    let place = rect.with_min_x(rect.left() + 18.0);
    flow(ui, place, 7.0, |ui| {
        let pages = [
            (WsSubTab::History, "History"),
            (WsSubTab::Intercept, "Intercept"),
            (WsSubTab::Repeater, "Repeater"),
        ];
        seg(ui, page, &pages, false);
        ui.add_space(10.0);
        left(ui);
        ui.min_rect().right()
    })
}

/// Which hosts are held.
fn scope_menu(ui: &mut Ui, connections: &[WsConnection]) {
    let chosen = holding::frame_hosts();
    let mut hosts = chosen.clone();
    let title = match &hosts[..] {
        [] => "all hosts".to_string(),
        [host] => host.clone(),
        more => plural(more.len(), "host"),
    };
    menu(ui, "ws_scope", btn(title).caret(), |ui| {
        ui.set_width(280.0);
        muted(ui, "Only from these hosts and those below them");
        ui.add_space(6.0);
        let input_id = ui.id().with("ws_scope_input");
        let mut input: String = ui.data(|d| d.get_temp(input_id)).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 7.0;
            let response = field(190.0).mono().hint("example.com").show(ui, &mut input);
            let entered = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.add(btn("Add")).clicked() || entered {
                let host = input.trim().to_lowercase();
                if !host.is_empty() && !hosts.contains(&host) {
                    hosts.push(host);
                }
                input.clear();
            }
        });
        ui.data_mut(|d| d.insert_temp(input_id, input));
        if !hosts.is_empty() {
            ui.add_space(6.0);
            hosts.retain(|host| !filter_chip(ui, host));
        }
        let mut known: Vec<&str> = connections.iter().rev().map(|c| c.host.as_str()).collect();
        known.sort_unstable();
        known.dedup();
        known.retain(|known| !hosts.iter().any(|host| host == known));
        if !known.is_empty() {
            ui.add_space(6.0);
            muted(ui, "Captured");
        }
        for host in known.into_iter().take(8) {
            if item(ui, host, false) {
                hosts.push(host.to_lowercase());
            }
        }
    });
    if hosts != chosen {
        holding::choose_frame_hosts(hosts);
    }
}

/// Both sides of a connection as lines, and one message between them.
struct Lanes {
    left: f32,
    width: f32,
}

impl Lanes {
    /// Only the two sides.
    fn sides(&self, painter: &Painter, row: Rect) {
        let line = Stroke::new(1.5_f32, pal().line2);
        painter.vline(self.left + 12.0, row.y_range(), line);
        painter.vline(self.left + self.width - 12.0, row.y_range(), line);
    }

    fn message(&self, painter: &Painter, row: Rect, frame: &WsFrameEntry, is_selected: bool) {
        self.sides(painter, row);
        let y = row.center().y;
        let is_up = frame.direction == WsDirection::ClientToServer;
        let (client, server) = (self.left + 12.0, self.left + self.width - 12.0);
        let (from, to, way) = match is_up {
            true => (client, server, 1.0),
            false => (server, client, -1.0),
        };
        let color = tone(&frame.direction).color();
        let line = Stroke::new(if is_selected { 2.6_f32 } else { 1.7 }, color);
        let ends = [pos2(from + way * 5.0, y), pos2(to - way * 3.0, y)];
        if matches!(frame.opcode, WsOpcode::Ping | WsOpcode::Pong) {
            painter.extend(Shape::dashed_line(&ends, line, 3.0, 4.0));
        } else {
            painter.line_segment(ends, line);
        }
        let tip = pos2(to - way * 3.0, y);
        let head = [-5.0, 5.0].map(|side| tip + vec2(-way * 7.0, side));
        painter.add(Shape::line(vec![head[0], tip, head[1]], line));
        painter.circle_filled(pos2(from, y), 3.5, color);
    }
}

fn tone(direction: &WsDirection) -> Tone {
    match direction {
        WsDirection::ClientToServer => Tone::Request,
        WsDirection::ServerToClient => Tone::Response,
    }
}

fn opcode_name(opcode: &WsOpcode) -> &'static str {
    match opcode {
        WsOpcode::Text => "Text",
        WsOpcode::Binary => "Binary",
        WsOpcode::Ping => "Ping",
        WsOpcode::Pong => "Pong",
        WsOpcode::Close => "Close",
        WsOpcode::Continuation => "Part",
        WsOpcode::Unknown(_) => "Unknown",
    }
}

/// Servers report most problems in a normal message.
fn is_error(frame: &WsFrameEntry) -> bool {
    frame.direction == WsDirection::ServerToClient
        && (frame.payload.contains("\"error\"") || frame.payload.contains("\"errors\""))
}

fn message_color(frame: &WsFrameEntry, usual: Color32) -> Color32 {
    if is_error(frame) {
        status_text(400)
    } else {
        usual
    }
}

/// Text to edit, with JSON on several lines.
fn readable(payload: &str) -> String {
    json::indent(payload).unwrap_or_else(|| payload.to_string())
}

/// One line that says what a message is.
fn message_cell(ui: &Ui, place: Rect, frame: &WsFrameEntry, link: Option<&Link>, color: Color32) {
    let mono = || font(W::Mono, 12.5);
    let Some(link) = link else {
        // Several lines would not fit into the list.
        let start: String = frame.payload.chars().take(300).collect();
        cell(ui, place, Align::Min, &start, mono(), color);
        return;
    };
    let kind = match link.message.failed {
        true => status_text(500),
        false => pal().t2,
    };
    let mut place = place;
    let mut add = |text: &str, font, color| {
        if place.width() > 30.0 && !text.is_empty() {
            place.min.x = cell(ui, place, Align::Min, text, font, color).right() + 10.0;
        }
    };
    add(link.message.kind, mono(), kind);
    if let Some(operation) = &link.operation {
        // Most are subscriptions, so that is not said in each line.
        let is_usual = operation.kind == Some(Kind::Subscription);
        let word = operation.kind.filter(|_| !is_usual).map_or("", Kind::word);
        match operation.name.as_str() {
            "" => add(&operation.label(), font(W::Medium, 12.5), pal().t0),
            name => {
                add(name, font(W::Medium, 12.5), pal().t0);
                add(word, font(W::Regular, 12.5), pal().t2);
            }
        }
    }
    add(&link.message.detail, mono(), color);
}

/// The path of an address without its query, to name it.
fn short_url(url: &str) -> &str {
    let url = url.split_once("://").map_or(url, |(_, rest)| rest);
    url.split('?').next().unwrap_or(url)
}

/// A tab that connects like a captured connection, to send a message.
fn tab_for(
    connection: &WsConnection,
    opcode: WsOpcode,
    payload: String,
    frames: &[Arc<WsFrameEntry>],
) -> WsRepeaterTab {
    let asked = socket::read(&payload).filter(|_| opcode == WsOpcode::Text);
    let mut tab = WsRepeaterTab::new(connection.url.clone(), opcode, payload);
    let path = short_url(&connection.url);
    let parts = path.split('/').skip(1);
    if let Some(name) = parts.filter(|part| !part.is_empty()).last() {
        tab.name = name.to_string();
    }
    let channel = asked.as_ref().map(|own| own.id.as_str());
    connect_like(&mut tab, connection, frames, channel);
    if asked.as_ref().is_some_and(|own| own.greets) {
        // It is what the tab sends itself, and servers take it only once.
        tab.opening.clear();
    }
    if let Some(operation) = asked.and_then(|own| own.operation) {
        tab.view = MessageView::GraphQl;
        if !operation.name.is_empty() {
            tab.name.clone_from(&operation.name);
        }
    }
    tab
}

/// Takes over what the client of a captured connection said to be let in, for
/// the channel with that name if there are several.
fn connect_like(
    tab: &mut WsRepeaterTab,
    connection: &WsConnection,
    frames: &[Arc<WsFrameEntry>],
    channel: Option<&str>,
) {
    tab.target_url = websocket_url(&connection.url);
    tab.headers = own_headers(&connection.request);
    tab.opening.clear();
    let own = || {
        let own = frames.iter().filter(|f| f.connection_id == connection.id);
        own.filter_map(|frame| Some((frame, frame.graphql()?)))
    };
    let mut greetings = own().filter(|(_, message)| message.greets && message.is_certain);
    let first = greetings.next();
    let of_channel = first
        .into_iter()
        .chain(greetings)
        .find(|(_, message)| Some(message.id.as_str()) == channel);
    let greeting = of_channel.or(first);
    if let Some((greeting, _)) = greeting {
        tab.opening = readable(&greeting.payload);
    }
    // Traffic of older versions has no headers.
    if connection.request.is_empty() && greeting.is_some() {
        let name = match way_of(connection, frames) {
            Way::New => socket::NEW,
            Way::Old => socket::OLD,
            Way::Cable(_) => socket::CABLE,
        };
        tab.headers = format!("{PROTOCOL}: {name}");
    }
}

const PROTOCOL: &str = "Sec-WebSocket-Protocol";

/// The ways to send GraphQL over a WebSocket.
enum Way {
    New,
    Old,
    /// With a channel that was open.
    Cable(String),
}

fn way_of(connection: &WsConnection, frames: &[Arc<WsFrameEntry>]) -> Way {
    let own = frames.iter().filter(|f| f.connection_id == connection.id);
    let own = own.filter_map(|frame| frame.graphql());
    for message in own {
        match message.kind {
            "start" | "ka" => return Way::Old,
            "next" => return Way::New,
            "subscribe" if message.asks() => return Way::New,
            "subscribe" if message.is_certain => return Way::Cable(message.id.clone()),
            _ => {}
        }
    }
    let offer = crate::net::message::header(&connection.request, PROTOCOL).unwrap_or_default();
    match offer.contains(socket::OLD) && !offer.contains(socket::NEW) {
        true => Way::Old,
        false => Way::New,
    }
}

/// A tab that asks for what the body of a request asks for. If somebody has
/// done that with this server before, it connects in the same way.
pub fn tab_asking(
    url: &str,
    body: &str,
    connections: &[WsConnection],
    frames: &[Arc<WsFrameEntry>],
) -> WsRepeaterTab {
    let target = Target::from_url(url);
    let speaks = |connection: &&WsConnection| {
        socket::is_offered(&connection.request)
            || frames
                .iter()
                .filter(|frame| frame.connection_id == connection.id)
                .filter_map(|frame| frame.graphql())
                .any(|message| message.greets && message.is_certain)
    };
    let of_host = connections.iter().rev().filter(|connection| {
        connection.client_addr != WS_REPEATER
            && Target::from_url(&connection.url) == target
            && target.is_some()
    });
    let mut known: Vec<&WsConnection> = of_host.filter(speaks).collect();
    known.sort_by_key(|connection| short_url(&connection.url) != short_url(url));
    if let Some(connection) = known.first() {
        let message = match way_of(connection, frames) {
            Way::New => socket::ask(body, false),
            Way::Old => socket::ask(body, true),
            Way::Cable(channel) => {
                socket::ask_cable(body, &channel).unwrap_or_else(|| socket::ask(body, false))
            }
        };
        return tab_for(connection, WsOpcode::Text, message, frames);
    }
    let mut tab = WsRepeaterTab::new(url.into(), WsOpcode::Text, socket::ask(body, false));
    tab.headers = format!("{PROTOCOL}: {}", socket::NEW);
    tab.opening = format!(r#"{{"type":"{}"}}"#, socket::INIT);
    tab.view = MessageView::GraphQl;
    let asked = socket::read(&tab.payload_input).and_then(|own| own.operation);
    if let Some(asked) = asked.filter(|own| !own.name.is_empty()) {
        tab.name.clone_from(&asked.name);
    }
    tab
}

/// A tab with a captured message.
pub fn tab_of(
    frame_id: u64,
    connections: &[WsConnection],
    frames: &[Arc<WsFrameEntry>],
) -> Option<WsRepeaterTab> {
    let frame = frames.iter().find(|f| f.id == frame_id)?;
    let connection = connections.iter().find(|c| c.id == frame.connection_id)?;
    let (opcode, payload) = (frame.opcode.clone(), frame.payload.clone());
    Some(tab_for(connection, opcode, payload, frames))
}
