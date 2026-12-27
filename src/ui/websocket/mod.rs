pub mod history;
pub mod intercept;
pub mod repeater;

use egui::{pos2, vec2, Color32, Painter, Rect, Shape, Stroke, Ui};

use super::kit::*;
use crate::codec::json;
use crate::models::*;
use crate::proxy::{history as captured, holding};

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
        WsSubTab::Intercept => intercept::render(ui, rect, page, intercept_state, connections),
        WsSubTab::Repeater => {
            repeater::render(
                ui,
                rect,
                page,
                repeater_tabs,
                active_repeater_tab,
                connections,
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

/// The path of an address without its query, to name it.
fn short_url(url: &str) -> &str {
    let url = url.split_once("://").map_or(url, |(_, rest)| rest);
    url.split('?').next().unwrap_or(url)
}

fn tab_for(connection: &WsConnection, opcode: WsOpcode, payload: String) -> WsRepeaterTab {
    let mut tab = WsRepeaterTab::new(connection.url.clone(), opcode, payload);
    let path = short_url(&connection.url);
    if let Some(name) = path
        .split('/')
        .skip(1)
        .filter(|part| !part.is_empty())
        .last()
    {
        tab.name = name.to_string();
    }
    tab
}
