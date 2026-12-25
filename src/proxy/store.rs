use crate::capture::{Log, Snapshot};
use crate::models::{HeaderInjectionRule, HttpEntry, InterceptRule, WsConnection, WsFrameEntry};
use crate::net::Draft;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};

static NEXT_ID: AtomicU32 = AtomicU32::new(1);
static NEXT_HOLD_ID: AtomicU32 = AtomicU32::new(1);
static NEXT_WS_CONN_ID: AtomicU32 = AtomicU32::new(1);
static NEXT_WS_FRAME_ID: AtomicU32 = AtomicU32::new(1);
static INTERCEPT_ENABLED: AtomicBool = AtomicBool::new(false); // DEFAULT OFF!
static HOLD_REQUESTS: AtomicBool = AtomicBool::new(true);
static HOLD_RESPONSES: AtomicBool = AtomicBool::new(false);
static WS_INTERCEPT_ENABLED: AtomicBool = AtomicBool::new(false); // DEFAULT OFF!
static WS_PROXY_ENABLED: AtomicBool = AtomicBool::new(true); // DEFAULT ON!

pub fn next_entry_id() -> u32 {
    NEXT_ID.fetch_add(1, Ordering::SeqCst)
}

/// A request and its response are held separately, so each gets its own id.
pub fn next_hold_id() -> u32 {
    NEXT_HOLD_ID.fetch_add(1, Ordering::SeqCst)
}

pub fn next_ws_conn_id() -> u32 {
    NEXT_WS_CONN_ID.fetch_add(1, Ordering::SeqCst)
}

pub fn next_ws_frame_id() -> u64 {
    NEXT_WS_FRAME_ID.fetch_add(1, Ordering::SeqCst) as u64
}

pub fn set_intercept_enabled(enabled: bool) {
    INTERCEPT_ENABLED.store(enabled, Ordering::SeqCst);
}

pub fn is_intercept_enabled() -> bool {
    INTERCEPT_ENABLED.load(Ordering::SeqCst)
}

/// Chooses what Intercept holds while it is on.
pub fn set_intercept_scope(requests: bool, responses: bool) {
    HOLD_REQUESTS.store(requests, Ordering::SeqCst);
    HOLD_RESPONSES.store(responses, Ordering::SeqCst);
}

pub fn holds_requests() -> bool {
    is_intercept_enabled() && HOLD_REQUESTS.load(Ordering::SeqCst)
}

pub fn holds_responses() -> bool {
    is_intercept_enabled() && HOLD_RESPONSES.load(Ordering::SeqCst)
}

pub fn set_ws_intercept_enabled(enabled: bool) {
    WS_INTERCEPT_ENABLED.store(enabled, Ordering::SeqCst);
}

pub fn is_ws_intercept_enabled() -> bool {
    WS_INTERCEPT_ENABLED.load(Ordering::SeqCst)
}

pub fn set_ws_proxy_enabled(enabled: bool) {
    WS_PROXY_ENABLED.store(enabled, Ordering::SeqCst);
}

pub fn is_ws_proxy_enabled() -> bool {
    WS_PROXY_ENABLED.load(Ordering::SeqCst)
}

pub fn is_ws_host_in_scope(host: &str) -> bool {
    if let Ok(lock) = WS_SCOPE_HOSTS.lock() {
        if lock.is_empty() {
            return true; // Empty scope means ALL hosts are in scope
        }
        let host_lower = host.to_lowercase();
        lock.iter()
            .any(|h| host_lower.contains(h) || h.contains(&host_lower))
    } else {
        true
    }
}

pub fn is_ws_conn_in_scope(conn_id: u32) -> bool {
    if let Ok(lock) = WS_SCOPE_HOSTS.lock() {
        if lock.is_empty() {
            return true;
        }
    }
    if let Ok(conns) = WS_CONNECTIONS.lock() {
        if let Some(conn) = conns.iter().find(|c| c.id == conn_id) {
            return is_ws_host_in_scope(&conn.host);
        }
    }
    true
}

pub enum InterceptDecision {
    /// Carries the message when the user changed it.
    Forward(Option<Draft>),
    Drop,
}

#[derive(Clone)]
pub struct PendingIntercept {
    pub id: u32,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    /// Set when a response is held instead of a request.
    pub response_status: Option<u16>,
    pub draft: Draft,
    pub responder: Arc<Mutex<Option<Sender<InterceptDecision>>>>,
}

pub enum WsDecision {
    /// Carries opcode and payload when the user changed the message.
    Forward(Option<(u8, Vec<u8>)>),
    Drop,
}

#[derive(Clone)]
pub struct PendingWsFrame {
    pub id: u64,
    pub connection_id: u32,
    pub direction: crate::models::WsDirection,
    pub frame: crate::proxy::websocket::protocol::WsRawFrame,
    pub responder: Arc<Mutex<Option<Sender<WsDecision>>>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NoiseFilterFlags {
    pub filter_scripts_styles_fonts: bool,
    pub filter_images_media: bool,
    pub filter_noisy_domains: bool,
}

impl Default for NoiseFilterFlags {
    fn default() -> Self {
        Self {
            filter_scripts_styles_fonts: true,
            filter_images_media: true,
            filter_noisy_domains: true,
        }
    }
}

lazy_static::lazy_static! {
    static ref TRAFFIC: Mutex<Log<HttpEntry>> = Mutex::new(Log::new(512 << 20, 50_000));
    pub static ref PENDING_INTERCEPTS: Arc<Mutex<Vec<PendingIntercept>>> = Arc::new(Mutex::new(Vec::new()));
    pub static ref MATCH_REPLACE_RULES: Arc<Mutex<Vec<InterceptRule>>> = Arc::new(Mutex::new(Vec::new()));
    pub static ref HEADER_INJECTION_RULES: Arc<Mutex<Vec<HeaderInjectionRule>>> = Arc::new(Mutex::new(Vec::new()));
    pub static ref NOISE_FILTER_SETTINGS: Arc<Mutex<NoiseFilterFlags>> = Arc::new(Mutex::new(NoiseFilterFlags::default()));
    pub static ref PASSTHROUGH_HOSTS: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    pub static ref WS_SCOPE_HOSTS: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    static ref WS_CONNECTIONS: Mutex<Vec<WsConnection>> = Mutex::default();
    static ref WS_FRAMES: Mutex<Log<WsFrameEntry>> = Mutex::new(Log::new(256 << 20, 50_000));
    pub static ref PENDING_WS_FRAMES: Arc<Mutex<Vec<PendingWsFrame>>> = Arc::new(Mutex::new(Vec::new()));
}

/// Notes why a connection ended. The first reason stays.
pub fn set_closed(id: u32, reason: &str) {
    if let Ok(mut connections) = WS_CONNECTIONS.lock() {
        let open = connections
            .iter_mut()
            .find(|c| c.id == id && c.status == "Active");
        if let Some(connection) = open {
            connection.status = reason.to_string();
        }
    }
    wake_ui();
}

/// Releases the threads that wait for a decision about a closed connection.
pub fn drop_pending_ws_frames(connection_id: u32) {
    if let Ok(mut queue) = PENDING_WS_FRAMES.lock() {
        queue.retain(|frame| frame.connection_id != connection_id);
    }
}

pub fn push_ws_connection(conn: WsConnection) {
    if let Ok(mut lock) = WS_CONNECTIONS.lock() {
        lock.push(conn);
    }
    wake_ui();
}

/// Set once by the UI, to be told about new traffic instead of polling.
static WAKER: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

pub fn set_waker(waker: impl Fn() + Send + Sync + 'static) {
    let _ = WAKER.set(Box::new(waker));
}

/// Tells the UI that there is something new to show.
pub fn wake_ui() {
    if let Some(waker) = WAKER.get() {
        waker();
    }
}

pub fn push_ws_frame(frame: WsFrameEntry) {
    if let Ok(mut connections) = WS_CONNECTIONS.lock() {
        if let Some(connection) = connections.iter_mut().find(|c| c.id == frame.connection_id) {
            connection.message_count += 1;
        }
    }
    let size = frame.payload.len() + frame.payload_bytes.len() + 256;
    if let Ok(mut frames) = WS_FRAMES.lock() {
        frames.push(frame, size);
    }
    wake_ui();
}

pub fn get_ws_connections() -> Vec<WsConnection> {
    WS_CONNECTIONS
        .lock()
        .map(|connections| connections.clone())
        .unwrap_or_default()
}

pub fn update_ws_frames(copy: &mut Snapshot<WsFrameEntry>) -> bool {
    WS_FRAMES.lock().is_ok_and(|frames| frames.update(copy))
}

/// Forgets all messages and closed connections. Open ones stay listed.
pub fn clear_ws_history() {
    if let Ok(mut connections) = WS_CONNECTIONS.lock() {
        connections.retain(|c| c.status == "Active");
        connections.iter_mut().for_each(|c| c.message_count = 0);
    }
    if let Ok(mut frames) = WS_FRAMES.lock() {
        frames.clear();
    }
}

pub fn update_passthrough_hosts(hosts_csv: &str) {
    let hosts: Vec<String> = hosts_csv
        .split(',')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if let Ok(mut lock) = PASSTHROUGH_HOSTS.lock() {
        *lock = hosts;
    }
}

pub fn update_noise_filter_settings(flags: NoiseFilterFlags) {
    if let Ok(mut lock) = NOISE_FILTER_SETTINGS.lock() {
        *lock = flags;
    }
}

pub fn update_match_rules(rules: Vec<InterceptRule>) {
    if let Ok(mut lock) = MATCH_REPLACE_RULES.lock() {
        *lock = rules;
    }
}

pub fn update_header_injection_rules(rules: Vec<HeaderInjectionRule>) {
    if let Ok(mut lock) = HEADER_INJECTION_RULES.lock() {
        *lock = rules;
    }
}

pub fn push_captured_entry(entry: HttpEntry) {
    let size = entry.request_headers.len()
        + entry.request_body.len()
        + entry.response_headers.len()
        + entry.response_body.len()
        + 512;
    if let Ok(mut traffic) = TRAFFIC.lock() {
        traffic.push(entry, size);
    }
    wake_ui();
}

pub fn update_captured_entries(copy: &mut Snapshot<HttpEntry>) -> bool {
    TRAFFIC.lock().is_ok_and(|traffic| traffic.update(copy))
}

pub fn clear_captured_entries() {
    if let Ok(mut traffic) = TRAFFIC.lock() {
        traffic.clear();
    }
}

pub fn get_pending_intercepts() -> Vec<PendingIntercept> {
    if let Ok(lock) = PENDING_INTERCEPTS.lock() {
        lock.clone()
    } else {
        Vec::new()
    }
}

pub fn pending_intercept_count() -> usize {
    PENDING_INTERCEPTS.lock().map_or(0, |lock| lock.len())
}

pub fn pending_ws_frame_count() -> usize {
    PENDING_WS_FRAMES.lock().map_or(0, |lock| lock.len())
}

pub fn resolve_pending_intercept(id: u32, decision: InterceptDecision) {
    let mut sender_opt = None;
    if let Ok(mut lock) = PENDING_INTERCEPTS.lock() {
        if let Some(pos) = lock.iter().position(|p| p.id == id) {
            let item = lock.remove(pos);
            let responder = item.responder.clone();
            if let Ok(mut s_lock) = responder.lock() {
                sender_opt = s_lock.take();
            };
        }
    }
    if let Some(sender) = sender_opt {
        let _ = sender.send(decision);
    }
}
