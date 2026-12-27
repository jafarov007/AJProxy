use crate::capture::{Log, Snapshot};
use crate::models::WsRecord;
use crate::models::{HeaderInjectionRule, HttpEntry, InterceptRule, WsConnection, WsFrameEntry};
use crate::net::Draft;
use crate::storage::{Archive, Backlog};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::Instant;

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
    pub since: Instant,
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
    pub since: Instant,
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

static ARCHIVES: LazyLock<Mutex<Archives>> = LazyLock::new(Mutex::default);
static TRAFFIC: LazyLock<Mutex<Log<HttpEntry>>> =
    LazyLock::new(|| Mutex::new(Log::new(512 << 20, 50_000)));
pub static PENDING_INTERCEPTS: Mutex<Vec<PendingIntercept>> = Mutex::new(Vec::new());
pub static MATCH_REPLACE_RULES: Mutex<Vec<InterceptRule>> = Mutex::new(Vec::new());
pub static HEADER_INJECTION_RULES: Mutex<Vec<HeaderInjectionRule>> = Mutex::new(Vec::new());
pub static NOISE_FILTER_SETTINGS: LazyLock<Mutex<NoiseFilterFlags>> =
    LazyLock::new(|| Mutex::new(NoiseFilterFlags::default()));
pub static PASSTHROUGH_HOSTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
pub static WS_SCOPE_HOSTS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static WS_CONNECTIONS: Mutex<Vec<WsConnection>> = Mutex::new(Vec::new());
static WS_FRAMES: LazyLock<Mutex<Log<WsFrameEntry>>> =
    LazyLock::new(|| Mutex::new(Log::new(256 << 20, 50_000)));
pub static PENDING_WS_FRAMES: Mutex<Vec<PendingWsFrame>> = Mutex::new(Vec::new());

/// Notes why a connection ended. The first reason stays.
pub fn set_closed(id: u32, reason: &str) {
    change_sockets(|connections, _| {
        let connection = connections
            .iter_mut()
            .find(|c| c.id == id && c.status == "Active")?;
        connection.status = reason.to_string();
        Some(WsRecord::Connection(connection.clone()))
    });
}

/// Changes the WebSocket history, and with it the file.
fn change_sockets(
    change: impl FnOnce(&mut Vec<WsConnection>, &mut Log<WsFrameEntry>) -> Option<WsRecord>,
) -> Option<Backlog> {
    // Always in this order, and together, so that nothing is only shown or
    // only saved.
    let archives = ARCHIVES.lock();
    let mut connections = WS_CONNECTIONS.lock().ok()?;
    let mut frames = WS_FRAMES.lock().ok()?;
    let record = change(&mut connections, &mut frames)?;
    wake_ui();
    let archive = archives.as_ref().ok()?.sockets.as_ref()?;
    let size = record_size(&record);
    archive.append(Arc::new(record), size);
    if frames.has_dropped() && archive.is_bloated(frames.bytes()) {
        archive.replace(socket_records(&connections, &frames), frames.bytes());
    }
    Some(archive.backlog())
}

/// Releases the threads that wait for a decision about a closed connection.
pub fn drop_pending_ws_frames(connection_id: u32) {
    if let Ok(mut queue) = PENDING_WS_FRAMES.lock() {
        queue.retain(|frame| frame.connection_id != connection_id);
    }
}

pub fn push_ws_connection(conn: WsConnection) {
    change_sockets(|connections, _| {
        connections.push(conn.clone());
        Some(WsRecord::Connection(conn))
    });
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

/// The files behind the histories, while traffic is kept.
#[derive(Default)]
struct Archives {
    traffic: Option<Archive<HttpEntry>>,
    sockets: Option<Archive<WsRecord>>,
}

/// Loads the traffic of earlier sessions and saves new traffic from now on.
/// Returns where the files were kept that could not be read completely.
pub fn start_archives(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut archives = ARCHIVES
        .lock()
        .map_err(|_| io::Error::other("not available"))?;
    let (traffic, entries, kept_traffic) =
        Archive::<HttpEntry>::open(dir.join("http_history.dat"))?;
    let (sockets, records, kept_sockets) =
        Archive::<WsRecord>::open(dir.join("websocket_history.dat"))?;

    if let Ok(mut log) = TRAFFIC.lock() {
        let current = log.entries();
        for entry in entries {
            NEXT_ID.fetch_max(entry.id + 1, Ordering::SeqCst);
            let size = entry_size(&entry);
            log.push(Arc::new(entry), size);
        }
        if log.has_dropped() {
            // The file has more than fits.
            traffic.replace(log.entries(), log.bytes());
        } else {
            traffic.set_size(log.bytes());
            for entry in current {
                let size = entry_size(&entry);
                traffic.append(entry, size);
            }
        }
    }
    if let (Ok(mut connections), Ok(mut log)) = (WS_CONNECTIONS.lock(), WS_FRAMES.lock()) {
        let mut current = Vec::new();
        for connection in connections.iter() {
            current.push(WsRecord::Connection(connection.clone()));
        }
        current.extend(log.entries().into_iter().map(WsRecord::Message));
        for record in records {
            match record {
                WsRecord::Connection(mut connection) => {
                    NEXT_WS_CONN_ID.fetch_max(connection.id + 1, Ordering::SeqCst);
                    if connection.status == "Active" {
                        connection.status = "Closed when AJProxy ended".into();
                    }
                    connection.message_count = 0;
                    connections.retain(|c| c.id != connection.id);
                    connections.push(connection);
                }
                WsRecord::Message(frame) => {
                    NEXT_WS_FRAME_ID.fetch_max(frame.id as u32 + 1, Ordering::SeqCst);
                    let size = frame_size(&frame);
                    log.push(frame, size);
                }
            }
        }
        let mut counts = std::collections::HashMap::new();
        for frame in log.entries() {
            *counts.entry(frame.connection_id).or_insert(0) += 1;
        }
        for connection in connections.iter_mut() {
            connection.message_count = counts.get(&connection.id).copied().unwrap_or(0);
        }
        connections.sort_by_key(|c| c.id);
        if log.has_dropped() {
            sockets.replace(socket_records(&connections, &log), log.bytes());
        } else {
            sockets.set_size(log.bytes());
            for record in current {
                let size = record_size(&record);
                sockets.append(Arc::new(record), size);
            }
        }
    }
    *archives = Archives {
        traffic: Some(traffic),
        sockets: Some(sockets),
    };
    Ok(kept_traffic.into_iter().chain(kept_sockets).collect())
}

/// Writes what is left and closes the files.
pub fn stop_archives(delete: bool) {
    let Ok(mut lock) = ARCHIVES.lock() else {
        return;
    };
    let archives = std::mem::take(&mut *lock);
    if delete {
        archives.traffic.into_iter().for_each(Archive::delete);
        archives.sockets.into_iter().for_each(Archive::delete);
    }
}

fn record_size(record: &WsRecord) -> usize {
    match record {
        WsRecord::Connection(_) => 256,
        WsRecord::Message(frame) => frame_size(frame),
    }
}

/// Everything about WebSockets that the file has to hold.
fn socket_records(connections: &[WsConnection], frames: &Log<WsFrameEntry>) -> Vec<Arc<WsRecord>> {
    let connections = connections.iter().cloned().map(WsRecord::Connection);
    let frames = frames.entries().into_iter().map(WsRecord::Message);
    connections.chain(frames).map(Arc::new).collect()
}

fn entry_size(entry: &HttpEntry) -> usize {
    entry.request_headers.len()
        + entry.request_body.len()
        + entry.response_headers.len()
        + entry.response_body.len()
        + 512
}

fn frame_size(frame: &WsFrameEntry) -> usize {
    frame.payload.len() + frame.payload_bytes.len() + 256
}

pub fn push_ws_frame(frame: WsFrameEntry) {
    let backlog = change_sockets(|connections, frames| {
        if let Some(connection) = connections.iter_mut().find(|c| c.id == frame.connection_id) {
            connection.message_count += 1;
        }
        let frame = Arc::new(frame);
        let size = frame_size(&frame);
        frames.push(frame.clone(), size);
        Some(WsRecord::Message(frame))
    });
    if let Some(backlog) = backlog {
        backlog.wait();
    }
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
    let archives = ARCHIVES.lock();
    let (Ok(mut connections), Ok(mut frames)) = (WS_CONNECTIONS.lock(), WS_FRAMES.lock()) else {
        return;
    };
    frames.clear();
    connections.retain(|c| c.status == "Active");
    connections.iter_mut().for_each(|c| c.message_count = 0);
    if let Some(archive) = archives.as_ref().ok().and_then(|a| a.sockets.as_ref()) {
        archive.clear();
        for connection in connections.iter() {
            let record = WsRecord::Connection(connection.clone());
            let size = record_size(&record);
            archive.append(Arc::new(record), size);
        }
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
    let entry = Arc::new(entry);
    let size = entry_size(&entry);
    crate::extensions::captured(&entry);
    let mut backlog = None;
    {
        // Both together, so that nothing is only shown or only saved.
        let archives = ARCHIVES.lock();
        let archive = archives.as_ref().ok().and_then(|a| a.traffic.as_ref());
        if let Some(archive) = archive {
            archive.append(entry.clone(), size);
            backlog = Some(archive.backlog());
        }
        if let Ok(mut traffic) = TRAFFIC.lock() {
            traffic.push(entry, size);
            if let Some(archive) =
                archive.filter(|a| traffic.has_dropped() && a.is_bloated(traffic.bytes()))
            {
                archive.replace(traffic.entries(), traffic.bytes());
            }
        }
    }
    wake_ui();
    if let Some(backlog) = backlog {
        backlog.wait();
    }
}

/// Adds traffic of an earlier session under new numbers.
pub fn import_entries(entries: Vec<HttpEntry>) {
    let archives = ARCHIVES.lock();
    if let Ok(mut traffic) = TRAFFIC.lock() {
        for mut entry in entries {
            entry.id = next_entry_id();
            let size = entry_size(&entry);
            let entry = Arc::new(entry);
            if let Some(archive) = archives.as_ref().ok().and_then(|a| a.traffic.as_ref()) {
                archive.append(entry.clone(), size);
            }
            traffic.push(entry, size);
        }
    }
    wake_ui();
}

pub fn update_captured_entries(copy: &mut Snapshot<HttpEntry>) -> bool {
    TRAFFIC.lock().is_ok_and(|traffic| traffic.update(copy))
}

pub fn clear_captured_entries() {
    let archives = ARCHIVES.lock();
    if let Some(archive) = archives.as_ref().ok().and_then(|a| a.traffic.as_ref()) {
        archive.clear();
    }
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
