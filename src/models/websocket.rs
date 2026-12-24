#![allow(dead_code)]
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WsSubTab {
    #[default]
    History,
    Intercept,
    Repeater,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WsOpcode {
    Text,
    Binary,
    Ping,
    Pong,
    Close,
    Continuation,
    Unknown(u8),
}

impl Default for WsOpcode {
    fn default() -> Self {
        WsOpcode::Text
    }
}

impl WsOpcode {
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
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WsConnection {
    pub id: u32,
    pub url: String,
    pub host: String,
    pub path: String,
    pub client_addr: String,
    pub connected_at: String,
    pub status: String, // "Active", "Closed"
    pub message_count: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PayloadView {
    #[default]
    Text,
    Json,
    Hex,
}

#[derive(Clone, Debug, Default)]
pub struct WsHistoryState {
    pub selected_connection_id: Option<u32>,
    pub search_query: String,
    pub filter_opcode: Option<WsOpcode>,
    pub selected_frame_id: Option<u64>,
    pub payload_view: PayloadView,
}

#[derive(Clone, Default)]
pub struct WsInterceptState {
    pub enabled: bool,
    pub selected_frame_id: Option<u64>,
    pub edited_payload: String,
    pub edited_opcode: WsOpcode,
}

#[derive(Clone, Debug)]
pub struct WsRepeaterTab {
    /// Identifies the tab's socket. Positions change when tabs are closed.
    pub id: usize,
    pub name: String,
    pub target_url: String,
    pub send_opcode: WsOpcode,
    pub payload_input: String,
    pub log_messages: Vec<WsFrameEntry>,
}

impl WsRepeaterTab {
    pub fn new(target_url: String, send_opcode: WsOpcode, payload_input: String) -> Self {
        static NEXT_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1);
        let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self {
            id,
            name: format!("Socket {id}"),
            target_url: websocket_url(&target_url),
            send_opcode,
            payload_input,
            log_messages: vec![],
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
            "wss://echo.websocket.events".into(),
            WsOpcode::Text,
            "{\"event\":\"ping\",\"data\":\"hello_ajproxy\"}".into(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::websocket_url;

    #[test]
    fn upgrade_urls_become_websocket_urls() {
        assert_eq!(websocket_url("http://a/x"), "ws://a/x");
        assert_eq!(websocket_url("https://a/x"), "wss://a/x");
        assert_eq!(websocket_url("wss://a/x"), "wss://a/x");
    }
}
