use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use super::MessageView;
use crate::codec::json;
use crate::graphql::socket;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WsSubTab {
    #[default]
    History,
    Intercept,
    Repeater,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WsOpcode {
    #[default]
    Text,
    Binary,
    Ping,
    Pong,
    Close,
    Continuation,
    Unknown(u8),
}

impl WsOpcode {
    pub fn code(&self) -> u8 {
        match self {
            WsOpcode::Continuation => 0x0,
            WsOpcode::Text => 0x1,
            WsOpcode::Binary => 0x2,
            WsOpcode::Close => 0x8,
            WsOpcode::Ping => 0x9,
            WsOpcode::Pong => 0xA,
            WsOpcode::Unknown(code) => *code,
        }
    }

    /// Payload as shown and edited on screen: binary data as hex.
    pub fn payload_text(&self, payload: &[u8]) -> String {
        if *self == WsOpcode::Binary {
            let hex: Vec<String> = payload.iter().map(|b| format!("{b:02x}")).collect();
            return hex.join(" ");
        }
        String::from_utf8_lossy(payload).to_string()
    }

    /// Undoes `payload_text`. Anything that is not hex is taken as text.
    pub fn payload_bytes(&self, text: &str) -> Vec<u8> {
        if *self == WsOpcode::Binary {
            let digits: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            if let Ok(bytes) = hex::decode(&digits) {
                return bytes;
            }
        }
        text.as_bytes().to_vec()
    }

    pub fn label(&self) -> &'static str {
        match self {
            WsOpcode::Text => "TEXT",
            WsOpcode::Binary => "BINARY",
            WsOpcode::Ping => "PING",
            WsOpcode::Pong => "PONG",
            WsOpcode::Close => "CLOSE",
            WsOpcode::Continuation => "CONT",
            WsOpcode::Unknown(_) => "UNKNOWN",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WsDirection {
    ClientToServer, // ⬆️
    ServerToClient, // ⬇️
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WsFrameEntry {
    pub id: u64,
    pub connection_id: u32,
    pub timestamp: String,
    pub direction: WsDirection,
    pub opcode: WsOpcode,
    pub length: usize,
    pub payload: String,
    pub payload_bytes: Vec<u8>,
    pub is_final: bool,
    /// What it says in GraphQL, once somebody has asked for it.
    #[serde(skip)]
    pub graphql: OnceLock<Option<Arc<socket::Message>>>,
}

impl WsFrameEntry {
    pub fn new(
        connection_id: u32,
        direction: WsDirection,
        frame: &crate::proxy::websocket::protocol::WsRawFrame,
    ) -> Self {
        let opcode = frame.to_opcode();
        let payload = match &opcode {
            WsOpcode::Close => crate::proxy::websocket::protocol::parse_close_code(&frame.payload),
            opcode => opcode.payload_text(&frame.payload),
        };
        Self {
            id: crate::proxy::history::next_ws_frame_id(),
            connection_id,
            timestamp: crate::models::now(),
            direction,
            opcode,
            length: frame.payload.len(),
            payload,
            payload_bytes: frame.payload.clone(),
            is_final: true,
            graphql: OnceLock::new(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WsConnection {
    pub id: u32,
    pub url: String,
    pub host: String,
    pub path: String,
    pub client_addr: String,
    pub connected_at: String,
    pub status: String, // "Active", "Closed"
    pub message_count: usize,
    /// The head of the request that opened it. The file has it in a record of
    /// its own, and exports do not have it, as it can hold a login.
    #[serde(skip)]
    pub request: Arc<str>,
}

/// What the history shows as the client of connections of the Repeater.
pub const WS_REPEATER: &str = "Repeater";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PayloadView {
    Text,
    /// Text for anything that is not JSON.
    Json,
    /// JSON for anything that asks for nothing in GraphQL.
    #[default]
    GraphQl,
    Hex,
}

/// Search text, connection and type a message has to match.
pub type WsFilter = (String, Option<u32>, Option<WsOpcode>);

/// How a message relates to the others of its connection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WsFact {
    /// The position in the list, from one.
    pub number: usize,
    /// Milliseconds since the message before it.
    pub gap: Option<i64>,
    /// The last message of the other side, with the milliseconds since then.
    pub cause: Option<(u64, i64)>,
    /// What it means in GraphQL. The cause is the question then.
    pub link: Option<socket::Link>,
}

/// Facts by message, with the version and the connection they belong to.
pub type WsFacts = (u64, Option<u32>, Arc<HashMap<u64, WsFact>>);

#[derive(Default)]
pub struct WsHistoryState {
    pub selected_connection_id: Option<u32>,
    pub search_query: String,
    pub filter_opcode: Option<WsOpcode>,
    pub selected_frame_id: Option<u64>,
    pub payload_view: PayloadView,
    pub shown: crate::capture::Filtered<WsFrameEntry, WsFilter, ()>,
    pub facts: Option<WsFacts>,
}

/// A held message while it is edited.
#[derive(Clone, Debug, PartialEq)]
pub struct WsDraft {
    pub opcode: WsOpcode,
    /// What is sent.
    pub bytes: Vec<u8>,
    /// The same to edit, with JSON on several lines.
    pub text: String,
}

#[derive(Default)]
pub struct WsInterceptState {
    pub enabled: bool,
    pub selected_frame_id: Option<u64>,
    /// Only messages that differ from what arrived.
    pub edits: HashMap<u64, WsDraft>,
    pub view: MessageView,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WsState {
    #[default]
    Closed,
    Connecting,
    Open,
}

/// A line of the conversation in the Repeater.
#[derive(Clone, Debug)]
pub enum WsLogLine {
    Message(WsFrameEntry),
    /// Why there is no connection any more.
    Note(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WsRepeaterTab {
    /// Identifies the tab's socket. Positions change when tabs are closed.
    #[serde(skip, default = "next_socket_id")]
    pub id: usize,
    pub name: String,
    pub target_url: String,
    pub send_opcode: WsOpcode,
    pub payload_input: String,
    /// JSON is sent without the line breaks that make it easy to edit.
    #[serde(default = "yes")]
    pub one_line: bool,
    /// Lines that are sent when the connection opens.
    #[serde(default)]
    pub headers: String,
    /// A message that goes out before all others, if there is one.
    #[serde(default)]
    pub opening: String,
    #[serde(skip)]
    pub view: MessageView,
    #[serde(skip)]
    pub log: Vec<WsLogLine>,
    #[serde(skip)]
    pub state: WsState,
    /// The connection in the history.
    #[serde(skip)]
    pub connection_id: u32,
    /// The line of the conversation that is shown in full.
    #[serde(skip)]
    pub shown: Option<usize>,
}

fn yes() -> bool {
    true
}

fn next_socket_id() -> usize {
    static NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
    NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// What the file of the WebSocket history consists of.
#[derive(Serialize, Deserialize)]
pub enum WsRecord {
    /// Written when a connection opens and again when it closes.
    Connection(WsConnection),
    Message(Arc<WsFrameEntry>),
    /// The head of the request that opened the connection with this number.
    Request(u32, Arc<str>),
}

impl WsRepeaterTab {
    pub fn new(target_url: String, send_opcode: WsOpcode, payload_input: String) -> Self {
        let id = next_socket_id();
        Self {
            id,
            name: format!("Socket {id}"),
            target_url: websocket_url(&target_url),
            payload_input: match send_opcode {
                WsOpcode::Text => json::indent(&payload_input).unwrap_or(payload_input),
                _ => payload_input,
            },
            send_opcode,
            one_line: true,
            headers: String::new(),
            opening: String::new(),
            view: MessageView::Text,
            log: vec![],
            state: WsState::Closed,
            connection_id: 0,
            shown: None,
        }
    }
}

/// Captured connections are stored with the scheme of their HTTP upgrade.
pub fn websocket_url(url: &str) -> String {
    match url.strip_prefix("http") {
        Some(rest) => format!("ws{rest}"),
        None => url.to_string(),
    }
}

impl Default for WsRepeaterTab {
    fn default() -> Self {
        Self::new(
            String::new(),
            WsOpcode::Text,
            "{\"event\":\"ping\",\"data\":\"hello_ajproxy\"}".into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_payload_is_read_as_hex_only_when_valid() {
        let binary = WsOpcode::Binary;
        assert_eq!(
            binary.payload_bytes("de ad BE ef"),
            [0xDE, 0xAD, 0xBE, 0xEF]
        );
        assert_eq!(
            binary.payload_bytes(&binary.payload_text(&[0, 255])),
            [0, 255]
        );
        assert_eq!(binary.payload_bytes("hello"), b"hello");
        assert_eq!(WsOpcode::Text.payload_bytes("dead"), b"dead");
    }

    #[test]
    fn upgrade_urls_become_websocket_urls() {
        assert_eq!(websocket_url("http://a/x"), "ws://a/x");
        assert_eq!(websocket_url("https://a/x"), "wss://a/x");
        assert_eq!(websocket_url("wss://a/x"), "wss://a/x");
    }
}
