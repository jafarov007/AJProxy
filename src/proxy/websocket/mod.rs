//! Relays WebSocket connections frame by frame.

pub mod protocol;
pub mod repeater_client;

use std::collections::HashMap;
use std::io::{self, BufReader};
use std::sync::mpsc::channel;
use std::sync::{Arc, LazyLock, Mutex};
use std::thread;

use self::protocol::{parse_close_code, read_ws_frame, WsRawFrame};
use super::store::*;
use crate::models::{WsConnection, WsDirection, WsFrameEntry, WsOpcode};
use crate::net::connection::Stream;
use crate::net::duplex::{split, Reader, Writer};
use crate::net::message::{header, header_has_token};

/// Every open connection, to close it or to send something from the UI.
static OPEN: LazyLock<Mutex<HashMap<u32, Sides>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Clone)]
struct Sides {
    client: Arc<Writer>,
    server: Arc<Writer>,
    upload: Arc<InParts>,
}

/// Whether only a part of a message was sent on so far. No other message may
/// come in between.
type InParts = Mutex<bool>;

pub fn is_websocket_upgrade(head: &str) -> bool {
    header_has_token(head, "connection", "upgrade")
        && header_has_token(head, "upgrade", "websocket")
}

/// Relays both directions until the connection ends. The server has already
/// accepted the upgrade and the client has been told.
pub fn relay(
    client: BufReader<Stream>,
    server: BufReader<Stream>,
    url: &str,
    host: &str,
    path: &str,
) -> io::Result<()> {
    let peer = client.get_ref().tcp().peer_addr();
    let (client_reader, client_writer) = split(client)?;
    let (server_reader, server_writer) = split(server)?;
    let id = next_ws_conn_id();
    let upload_parts = Arc::new(InParts::default());
    if let Ok(mut open) = OPEN.lock() {
        let sides = Sides {
            client: client_writer.clone(),
            server: server_writer.clone(),
            upload: upload_parts.clone(),
        };
        open.insert(id, sides);
    }
    push_ws_connection(WsConnection {
        id,
        url: url.to_string(),
        host: host.to_string(),
        path: path.to_string(),
        client_addr: peer.map(|a| a.to_string()).unwrap_or_default(),
        connected_at: crate::models::now(),
        status: "Active".to_string(),
        message_count: 0,
    });

    let upload = {
        let (from, to) = (client_writer.clone(), server_writer.clone());
        thread::spawn(move || {
            let direction = WsDirection::ClientToServer;
            finish(
                id,
                forward_frames(id, direction, client_reader, &to, &upload_parts),
                &from,
                &to,
            );
        })
    };
    let result = forward_frames(
        id,
        WsDirection::ServerToClient,
        server_reader,
        &client_writer,
        &InParts::default(),
    );
    finish(id, result, &client_writer, &server_writer);
    let _ = upload.join();

    if let Ok(mut open) = OPEN.lock() {
        open.remove(&id);
    }
    Ok(())
}

/// Passes on an upgraded connection that is not a captured WebSocket.
pub fn relay_raw(client: BufReader<Stream>, server: BufReader<Stream>) -> io::Result<()> {
    fn copy(mut from: Reader, to: &Writer, back: &Writer) {
        let mut buf = [0; 16 * 1024];
        while let Ok(read) = io::Read::read(&mut from, &mut buf) {
            if read == 0 || to.write_all(&buf[..read]).is_err() {
                break;
            }
        }
        to.close();
        back.close();
    }
    let (client_reader, client_writer) = split(client)?;
    let (server_reader, server_writer) = split(server)?;
    let (from, to) = (client_writer.clone(), server_writer.clone());
    let upload = thread::spawn(move || copy(client_reader, &to, &from));
    copy(server_reader, &client_writer, &server_writer);
    let _ = upload.join();
    Ok(())
}

pub fn close_connection(id: u32) {
    set_closed(id, "Closed by you");
    if let Some(sides) = OPEN.lock().ok().and_then(|mut open| open.remove(&id)) {
        sides.client.close();
        sides.server.close();
    }
    drop_pending_ws_frames(id);
}

/// Sends a message to the server as if the client had sent it. Returns whether
/// the connection is still open.
pub fn send_as_client(id: u32, opcode: &WsOpcode, payload: Vec<u8>) -> bool {
    let Some(sides) = OPEN.lock().ok().and_then(|open| open.get(&id).cloned()) else {
        return false;
    };
    let mut mask = [0; 4];
    if openssl::rand::rand_bytes(&mut mask).is_err() {
        return false;
    }
    let frame = WsRawFrame {
        fin: true,
        reserved: 0,
        opcode_u8: opcode.code(),
        mask_key: Some(mask),
        payload,
    };
    // A slow server must not stop the window.
    thread::spawn(move || {
        for _ in 0..500 {
            if let Ok(in_parts) = sides.upload.lock() {
                if !*in_parts {
                    record(id, WsDirection::ClientToServer, &frame);
                    let _ = sides.server.write_all(&frame.to_bytes());
                    return;
                }
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
    });
    true
}

/// Called when one direction ends. After a close frame the other direction
/// may still answer, otherwise the connection is gone.
fn finish(id: u32, result: io::Result<()>, client: &Writer, server: &Writer) {
    if let Err(error) = result {
        let reason = match error.kind() {
            io::ErrorKind::InvalidData => format!("Closed ({error})"),
            _ => "Closed without a close message".to_string(),
        };
        set_closed(id, &reason);
        client.close();
        server.close();
        drop_pending_ws_frames(id);
    }
}

/// Returns `Ok` after a close frame, which is the last frame of a direction.
fn forward_frames(
    id: u32,
    direction: WsDirection,
    mut from: Reader,
    to: &Writer,
    in_parts: &InParts,
) -> io::Result<()> {
    let send = |frames: &[&WsRawFrame]| {
        let mut in_parts = in_parts.lock().unwrap_or_else(|e| e.into_inner());
        for frame in frames {
            to.write_all(&frame.to_bytes())?;
            *in_parts = !frame.fin;
        }
        io::Result::Ok(())
    };
    let mut fragments: Vec<WsRawFrame> = Vec::new();
    let mut holding = false;
    loop {
        let frame = read_ws_frame(&mut from)?;
        if frame.is_control() {
            let is_close = frame.to_opcode() == WsOpcode::Close;
            if is_close {
                set_closed(id, &format!("Closed: {}", parse_close_code(&frame.payload)));
            }
            record(id, direction.clone(), &frame);
            to.write_all(&frame.to_bytes())?;
            if is_close {
                return Ok(());
            }
            continue;
        }

        // The parts of a message are sent on as they arrive, unless the
        // whole message is going to be held.
        if fragments.is_empty() {
            holding = is_ws_intercept_enabled() && is_ws_conn_in_scope(id);
        }
        let is_last = frame.fin;
        if !holding && !is_last {
            send(&[&frame])?;
        }
        fragments.push(frame);
        if !is_last {
            continue;
        }

        let parts = std::mem::take(&mut fragments);
        let mut message = join(&parts);
        let mut edit = None;
        if holding {
            match hold(id, direction.clone(), message.clone()) {
                WsDecision::Drop => continue,
                WsDecision::Forward(edited) => edit = edited,
            }
        }
        let is_edited = edit.is_some();
        if let Some((opcode, payload)) = edit {
            message.opcode_u8 = opcode;
            message.payload = payload;
        }
        // The answer can be faster than this thread, so the message has to be
        // in the history before its end is on the way.
        record(id, direction.clone(), &message);
        if is_edited {
            send(&[&message])?;
        } else if holding {
            send(&parts.iter().collect::<Vec<_>>())?;
        } else {
            send(&[&parts[parts.len() - 1]])?;
        }
    }
}

fn join(parts: &[WsRawFrame]) -> WsRawFrame {
    let mut message = parts[0].clone();
    message.fin = true;
    for part in &parts[1..] {
        message.payload.extend_from_slice(&part.payload);
    }
    message
}

fn record(id: u32, direction: WsDirection, frame: &WsRawFrame) {
    push_ws_frame(WsFrameEntry::new(id, direction, frame));
}

fn hold(connection_id: u32, direction: WsDirection, frame: WsRawFrame) -> WsDecision {
    let (sender, decision) = channel();
    let id = next_ws_frame_id();
    let pending = PendingWsFrame {
        id,
        connection_id,
        direction,
        frame,
        responder: Arc::new(Mutex::new(Some(sender))),
        since: std::time::Instant::now(),
    };
    if let Ok(mut queue) = PENDING_WS_FRAMES.lock() {
        queue.push(pending);
    }
    wake_ui();
    // Holding may have been turned off, and the queue emptied, meanwhile.
    if !is_ws_intercept_enabled() {
        if let Ok(mut queue) = PENDING_WS_FRAMES.lock() {
            queue.retain(|p| p.id != id);
        }
    }
    decision.recv().unwrap_or(WsDecision::Forward(None))
}

/// Compressed frames could neither be read nor edited, so the server is not
/// told that the client supports compression.
pub fn without_extensions(mut head: String) -> String {
    if header(&head, "sec-websocket-extensions").is_some() {
        crate::net::message::remove_header(&mut head, "Sec-WebSocket-Extensions");
    }
    head
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    fn pair() -> (TcpStream, BufReader<Stream>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        near.set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        (
            near,
            BufReader::new(Stream::Plain(listener.accept().unwrap().0)),
        )
    }

    fn frame(fin: bool, opcode_u8: u8, mask_key: Option<[u8; 4]>, payload: &[u8]) -> WsRawFrame {
        WsRawFrame {
            fin,
            reserved: 0,
            opcode_u8,
            mask_key,
            payload: payload.to_vec(),
        }
    }

    #[test]
    fn upgrade_needs_both_headers() {
        assert!(is_websocket_upgrade(
            "GET / HTTP/1.1\r\nconnection: keep-alive, Upgrade\r\nUpgrade: WebSocket"
        ));
        assert!(!is_websocket_upgrade(
            "GET / HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: h2c"
        ));
        assert!(!is_websocket_upgrade(
            "GET / HTTP/1.1\r\nUpgrade: websocket"
        ));
    }

    #[test]
    fn frames_pass_unchanged_and_messages_are_joined() {
        let (mut client, near_client) = pair();
        let (mut server, near_server) = pair();
        let relay =
            thread::spawn(move || relay(near_client, near_server, "ws://t/one", "t", "/one"));

        let key = Some([1, 2, 3, 4]);
        let sent = [
            frame(false, 1, key, b"he"),
            frame(true, 9, key, b"!"),
            frame(true, 0, key, b"llo"),
            frame(true, 8, key, &[3, 232]),
        ];
        let bytes: Vec<u8> = sent.iter().flat_map(|f| f.to_bytes()).collect();
        // Arrives in pieces with pauses, which must not lose anything.
        for piece in bytes.chunks(5) {
            client.write_all(piece).unwrap();
            thread::sleep(std::time::Duration::from_millis(5));
        }
        let mut received = vec![0; bytes.len()];
        server.read_exact(&mut received).unwrap();
        assert_eq!(received, bytes);

        let answer = [frame(true, 10, None, b"!"), frame(true, 8, None, &[3, 232])];
        let bytes: Vec<u8> = answer.iter().flat_map(|f| f.to_bytes()).collect();
        server.write_all(&bytes).unwrap();
        let mut received = vec![0; bytes.len()];
        client.read_exact(&mut received).unwrap();
        assert_eq!(received, bytes);
        relay.join().unwrap().unwrap();

        let connection = get_ws_connections()
            .into_iter()
            .find(|c| c.url == "ws://t/one")
            .unwrap();
        assert!(connection.status.contains("1000"), "{}", connection.status);
        let mut frames = Default::default();
        update_ws_frames(&mut frames);
        let frames: Vec<_> = frames
            .entries
            .into_iter()
            .filter(|f| f.connection_id == connection.id && f.opcode == WsOpcode::Text)
            .collect();
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].payload, "hello");
    }

    #[test]
    fn messages_are_in_the_history_before_they_arrive() {
        let (mut client, near_client) = pair();
        let (mut server, near_server) = pair();
        thread::spawn(move || relay(near_client, near_server, "ws://t/four", "t", "/four"));
        let mut history = Default::default();
        for number in 0..300 {
            let text = format!("four {number}");
            let sent = frame(true, 1, Some([1, 2, 3, 4]), text.as_bytes()).to_bytes();
            client.write_all(&sent).unwrap();
            server.read_exact(&mut vec![0; sent.len()]).unwrap();
            update_ws_frames(&mut history);
            assert!(history.entries.iter().any(|f| f.payload == text), "{text}");
        }
    }

    #[test]
    fn a_message_can_be_sent_for_the_client() {
        let (mut client, near_client) = pair();
        let (mut server, near_server) = pair();
        thread::spawn(move || relay(near_client, near_server, "ws://t/three", "t", "/three"));
        let key = Some([1, 2, 3, 4]);
        let parts = [frame(false, 1, key, b"he"), frame(true, 0, key, b"llo")];
        client.write_all(&parts[0].to_bytes()).unwrap();
        let mut received = vec![0; parts[0].to_bytes().len()];
        server.read_exact(&mut received).unwrap();

        // It waits until the client has finished its own message.
        let id = get_ws_connections()
            .iter()
            .find(|c| c.url == "ws://t/three")
            .unwrap()
            .id;
        assert!(send_as_client(id, &WsOpcode::Text, b"again".to_vec()));
        thread::sleep(std::time::Duration::from_millis(50));
        client.write_all(&parts[1].to_bytes()).unwrap();
        let first = read_ws_frame(&mut server).unwrap();
        assert_eq!((first.opcode_u8, &first.payload[..]), (0, &b"llo"[..]));
        let second = read_ws_frame(&mut server).unwrap();
        assert_eq!((second.opcode_u8, &second.payload[..]), (1, &b"again"[..]));
        assert!(second.mask_key.is_some());
        assert!(!send_as_client(u32::MAX, &WsOpcode::Text, vec![]));
    }

    #[test]
    fn a_lost_connection_ends_both_sides() {
        let (client, near_client) = pair();
        let (mut server, near_server) = pair();
        let relay =
            thread::spawn(move || relay(near_client, near_server, "ws://t/two", "t", "/two"));
        drop(client);
        assert_eq!(server.read(&mut [0; 8]).unwrap(), 0);
        relay.join().unwrap().unwrap();
        let connections = get_ws_connections();
        let connection = connections.iter().find(|c| c.url == "ws://t/two").unwrap();
        assert!(connection.status.starts_with("Closed"));
    }
}
