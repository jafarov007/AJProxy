//! Everything that was captured, and the files that keep it.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use crate::capture::{Log, Snapshot};
use crate::models::{HttpEntry, WsConnection, WsFrameEntry, WsRecord};
use crate::storage::{Archive, Backlog};
use crate::wake::wake_ui;

static NEXT_ID: AtomicU32 = AtomicU32::new(1);
/// Requests with lower numbers belong to traffic that was put aside.
static FIRST_ID: AtomicU32 = AtomicU32::new(1);
static HAS_CRAWLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static NEXT_WS_CONN_ID: AtomicU32 = AtomicU32::new(1);
static NEXT_WS_FRAME_ID: AtomicU32 = AtomicU32::new(1);
static CAPTURES_FRAMES: AtomicBool = AtomicBool::new(true);
static ARCHIVES: LazyLock<Mutex<Archives>> = LazyLock::new(Mutex::default);
static TRAFFIC: LazyLock<Mutex<Log<HttpEntry>>> =
    LazyLock::new(|| Mutex::new(Log::new(512 << 20, 50_000)));
static WS_CONNECTIONS: Mutex<Vec<WsConnection>> = Mutex::new(Vec::new());
static WS_FRAMES: LazyLock<Mutex<Log<WsFrameEntry>>> =
    LazyLock::new(|| Mutex::new(Log::new(256 << 20, 50_000)));

/// The files behind the histories, while traffic is kept.
#[derive(Default)]
struct Archives {
    traffic: Option<Archive<HttpEntry>>,
    sockets: Option<Archive<WsRecord>>,
}

pub fn next_entry_id() -> u32 {
    NEXT_ID.fetch_add(1, Ordering::SeqCst)
}

pub fn next_ws_conn_id() -> u32 {
    NEXT_WS_CONN_ID.fetch_add(1, Ordering::SeqCst)
}

pub fn next_ws_frame_id() -> u64 {
    NEXT_WS_FRAME_ID.fetch_add(1, Ordering::SeqCst) as u64
}

/// Whether new WebSocket messages are recorded.
pub fn capture_frames(is_on: bool) {
    CAPTURES_FRAMES.store(is_on, Ordering::SeqCst);
}

pub fn captures_frames() -> bool {
    CAPTURES_FRAMES.load(Ordering::SeqCst)
}

pub fn host_of(connection_id: u32) -> Option<String> {
    let connections = WS_CONNECTIONS.lock().ok()?;
    let connection = connections.iter().find(|c| c.id == connection_id)?;
    Some(connection.host.clone())
}

/// Loads the traffic of earlier sessions and saves new traffic from now on.
/// Returns where the files were kept that could not be read completely.
pub fn start_archives(dir: &Path) -> io::Result<Vec<PathBuf>> {
    // New traffic does not have to wait while the files are read.
    let (opened, kept) = Opened::open(dir)?;
    let mut archives = ARCHIVES
        .lock()
        .map_err(|_| io::Error::other("not available"))?;
    *archives = opened.load();
    crate::scanner::wake();
    Ok(kept)
}

/// Puts the traffic of another folder in place of the current one, which is
/// saved until then. If that folder cannot be used, nothing changes.
pub fn switch_archives(dir: &Path) -> io::Result<Vec<PathBuf>> {
    // New traffic waits for this lock, so it belongs to one or the other.
    let mut archives = ARCHIVES
        .lock()
        .map_err(|_| io::Error::other("not available"))?;
    let (opened, kept) = Opened::open(dir)?;
    if let (Some(sockets), Ok(connections)) = (&archives.sockets, WS_CONNECTIONS.lock()) {
        for connection in connections.iter().filter(|c| c.status == "Active") {
            let mut record = connection.clone();
            record.status = "Went on in another project".into();
            append(sockets, [WsRecord::Connection(record)]);
        }
    }
    // This waits until everything is written.
    *archives = Archives::default();
    if let Ok(mut traffic) = TRAFFIC.lock() {
        traffic.clear();
    }
    if let (Ok(mut connections), Ok(mut frames)) = (WS_CONNECTIONS.lock(), WS_FRAMES.lock()) {
        forget_sockets(&mut connections, &mut frames);
    }
    *archives = opened.load();
    crate::scanner::restart();
    wake_ui();
    Ok(kept)
}

/// Files that nobody else uses, with their content.
struct Opened {
    traffic: (Archive<HttpEntry>, Vec<HttpEntry>),
    sockets: (Archive<WsRecord>, Vec<WsRecord>),
}

impl Opened {
    fn open(dir: &Path) -> io::Result<(Self, Vec<PathBuf>)> {
        let (traffic, entries, kept_traffic) = Archive::open(dir.join("http_history.dat"))?;
        let (sockets, records, kept_sockets) = Archive::open(dir.join("websocket_history.dat"))?;
        let opened = Self {
            traffic: (traffic, entries),
            sockets: (sockets, records),
        };
        Ok((
            opened,
            kept_traffic.into_iter().chain(kept_sockets).collect(),
        ))
    }

    fn load(self) -> Archives {
        let (traffic, entries) = self.traffic;
        if let Ok(mut log) = TRAFFIC.lock() {
            let current = log.entries();
            for entry in entries {
                NEXT_ID.fetch_max(entry.id + 1, Ordering::SeqCst);
                note_crawled(&entry);
                let size = entry_size(&entry);
                log.push(Arc::new(entry), size);
            }
            FIRST_ID.store(NEXT_ID.load(Ordering::SeqCst), Ordering::SeqCst);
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
        let (sockets, records) = self.sockets;
        if let (Ok(mut connections), Ok(mut log)) = (WS_CONNECTIONS.lock(), WS_FRAMES.lock()) {
            load_sockets(&sockets, records, &mut connections, &mut log);
        }
        Archives {
            traffic: Some(traffic),
            sockets: Some(sockets),
        }
    }
}

fn load_sockets(
    archive: &Archive<WsRecord>,
    records: Vec<WsRecord>,
    connections: &mut Vec<WsConnection>,
    log: &mut Log<WsFrameEntry>,
) {
    let mut current: Vec<_> = connections.iter().flat_map(connection_records).collect();
    current.extend(log.entries().into_iter().map(WsRecord::Message));

    // Connections that are still open keep their numbers, as their threads
    // know them. The ones in the file may have to get others.
    let open: Vec<u32> = connections.iter().map(|c| c.id).collect();
    for record in &records {
        match record {
            WsRecord::Connection(c) => NEXT_WS_CONN_ID.fetch_max(c.id + 1, Ordering::SeqCst),
            WsRecord::Request(id, _) => NEXT_WS_CONN_ID.fetch_max(id + 1, Ordering::SeqCst),
            WsRecord::Message(f) => NEXT_WS_FRAME_ID.fetch_max(f.id as u32 + 1, Ordering::SeqCst),
        };
    }
    let mut renamed = std::collections::HashMap::new();
    let mut number = |id: u32| match open.contains(&id) {
        true => *renamed.entry(id).or_insert_with(next_ws_conn_id),
        false => id,
    };
    for record in records {
        match record {
            WsRecord::Connection(mut connection) => {
                connection.id = number(connection.id);
                if connection.status == "Active" {
                    connection.status = "Closed when AJProxy ended".into();
                }
                connection.message_count = 0;
                // It is there twice, when it opens and when it closes.
                match connections.iter_mut().find(|c| c.id == connection.id) {
                    Some(known) => {
                        connection.request = known.request.clone();
                        *known = connection;
                    }
                    None => connections.push(connection),
                }
            }
            WsRecord::Request(id, request) => {
                let id = number(id);
                if let Some(connection) = connections.iter_mut().find(|c| c.id == id) {
                    connection.request = request;
                }
            }
            WsRecord::Message(mut frame) => {
                let id = number(frame.connection_id);
                if id != frame.connection_id {
                    Arc::make_mut(&mut frame).connection_id = id;
                }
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
    if log.has_dropped() || !renamed.is_empty() {
        archive.replace(socket_records(connections, log), log.bytes());
    } else {
        archive.set_size(log.bytes());
        append(archive, current);
    }
}

/// All messages and closed connections. Open ones stay listed.
fn forget_sockets(connections: &mut Vec<WsConnection>, frames: &mut Log<WsFrameEntry>) {
    frames.clear();
    connections.retain(|c| c.status == "Active");
    connections.iter_mut().for_each(|c| c.message_count = 0);
}

/// Writes what is left and closes the files.
pub fn stop_archives(delete: bool) {
    let Ok(mut lock) = ARCHIVES.lock() else {
        return;
    };
    let archives = std::mem::take(&mut *lock);
    // The rest can take long on a busy disk, and the traffic goes on.
    drop(lock);
    if delete {
        archives.traffic.into_iter().for_each(Archive::delete);
        archives.sockets.into_iter().for_each(Archive::delete);
    }
}

fn record_size(record: &WsRecord) -> usize {
    match record {
        WsRecord::Connection(_) => 256,
        WsRecord::Message(frame) => frame_size(frame),
        WsRecord::Request(_, head) => head.len() + 64,
    }
}

fn append(archive: &Archive<WsRecord>, records: impl IntoIterator<Item = WsRecord>) {
    for record in records {
        let size = record_size(&record);
        archive.append(Arc::new(record), size);
    }
}

fn connection_records(connection: &WsConnection) -> impl Iterator<Item = WsRecord> {
    let request = connection.request.clone();
    let request = (!request.is_empty()).then(|| WsRecord::Request(connection.id, request));
    std::iter::once(WsRecord::Connection(connection.clone())).chain(request)
}

/// Everything about WebSockets that the file has to hold.
fn socket_records(connections: &[WsConnection], frames: &Log<WsFrameEntry>) -> Vec<Arc<WsRecord>> {
    let connections = connections.iter().flat_map(connection_records);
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
        vec![WsRecord::Message(frame)]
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
    forget_sockets(&mut connections, &mut frames);
    if let Some(archive) = archives.as_ref().ok().and_then(|a| a.sockets.as_ref()) {
        archive.clear();
        append(archive, connections.iter().flat_map(connection_records));
    }
}

/// Notes why a connection ended. The first reason stays.
pub fn set_closed(id: u32, reason: &str) {
    change_sockets(|connections, _| {
        let mut open = connections.iter_mut().filter(|c| c.status == "Active");
        let Some(connection) = open.find(|c| c.id == id) else {
            return vec![];
        };
        connection.status = reason.to_string();
        vec![WsRecord::Connection(connection.clone())]
    });
}

/// Changes the WebSocket history, and with it the file.
fn change_sockets(
    change: impl FnOnce(&mut Vec<WsConnection>, &mut Log<WsFrameEntry>) -> Vec<WsRecord>,
) -> Option<Backlog> {
    // Always in this order, and together, so that nothing is only shown or
    // only saved.
    let archives = ARCHIVES.lock();
    let mut connections = WS_CONNECTIONS.lock().ok()?;
    let mut frames = WS_FRAMES.lock().ok()?;
    let records = change(&mut connections, &mut frames);
    if records.is_empty() {
        return None;
    }
    wake_ui();
    let archive = archives.as_ref().ok()?.sockets.as_ref()?;
    append(archive, records);
    if frames.has_dropped() && archive.is_bloated(frames.bytes()) {
        archive.replace(socket_records(&connections, &frames), frames.bytes());
    }
    Some(archive.backlog())
}

pub fn push_ws_connection(conn: WsConnection) {
    change_sockets(|connections, _| {
        let records = connection_records(&conn).collect();
        connections.push(conn);
        records
    });
}

/// Whether there may be requests of the crawler.
pub fn has_crawled() -> bool {
    HAS_CRAWLED.load(Ordering::Relaxed)
}

fn note_crawled(entry: &HttpEntry) {
    if entry.is_crawled() {
        HAS_CRAWLED.store(true, Ordering::Relaxed);
    }
}

pub fn push_captured_entry(mut entry: HttpEntry) {
    note_crawled(&entry);
    // It was already on its way when other traffic was put in place, which
    // may have the same number.
    if entry.id < FIRST_ID.load(Ordering::SeqCst) {
        entry.id = next_entry_id();
    }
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
    crate::scanner::wake();
    wake_ui();
    if let Some(backlog) = backlog {
        backlog.wait();
    }
}

/// Adds traffic of an earlier session under new numbers.
pub fn import_entries(entries: Vec<HttpEntry>) -> Vec<Arc<HttpEntry>> {
    let mut added = Vec::with_capacity(entries.len());
    let archives = ARCHIVES.lock();
    if let Ok(mut traffic) = TRAFFIC.lock() {
        for mut entry in entries {
            entry.id = next_entry_id();
            note_crawled(&entry);
            let size = entry_size(&entry);
            let entry = Arc::new(entry);
            if let Some(archive) = archives.as_ref().ok().and_then(|a| a.traffic.as_ref()) {
                archive.append(entry.clone(), size);
            }
            traffic.push(entry.clone(), size);
            added.push(entry);
        }
    }
    crate::scanner::wake();
    wake_ui();
    added
}

pub fn update_captured_entries(copy: &mut Snapshot<HttpEntry>) -> bool {
    TRAFFIC.lock().is_ok_and(|traffic| traffic.update(copy))
}

/// The entries that came after the first `seen` ones.
pub fn entries_after(seen: &mut usize) -> Vec<Arc<HttpEntry>> {
    let traffic = TRAFFIC.lock();
    traffic.map_or_else(|_| vec![], |traffic| traffic.after(seen))
}

pub fn clear_captured_entries() {
    let archives = ARCHIVES.lock();
    if let Some(archive) = archives.as_ref().ok().and_then(|a| a.traffic.as_ref()) {
        archive.clear();
    }
    if let Ok(mut traffic) = TRAFFIC.lock() {
        traffic.clear();
    }
    crate::scanner::restart();
}
