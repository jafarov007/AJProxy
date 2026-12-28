//! The WebSocket client behind the Repeater.

use std::io;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use base64::Engine;

use super::protocol::{read_ws_frame, WsRawFrame};
use crate::models::{Target, WsDirection, WsFrameEntry, WsOpcode};
use crate::net::connection::{connect, Offer};
use crate::net::duplex::{split, Reader, Writer};
use crate::net::message::{read_head, status_of};

pub enum Event {
    Connected,
    Frame(WsFrameEntry),
    /// The connection ended or could not be opened.
    Closed(String),
}

/// An open or opening connection. Dropping it closes the connection.
pub struct Socket {
    frames: Sender<(WsOpcode, Vec<u8>)>,
    writer: Arc<OnceLock<Arc<Writer>>>,
}

impl Socket {
    /// Connects in the background. Frames sent meanwhile wait.
    pub fn open(url: String, on_event: impl Fn(Event) + Send + 'static) -> Self {
        let (frames, queue) = channel();
        let writer = Arc::new(OnceLock::new());
        let slot = writer.clone();
        thread::spawn(move || {
            let reason = match handshake(&url) {
                Ok((reader, writer)) => {
                    let _ = slot.set(writer.clone());
                    on_event(Event::Connected);
                    let for_sending = writer.clone();
                    thread::spawn(move || send_frames(queue, &for_sending));
                    let error = receive(reader, &writer, &on_event);
                    writer.close();
                    error.map_or("Connection closed".to_string(), |e| describe(&e))
                }
                Err(error) => format!("Could not connect: {error}"),
            };
            on_event(Event::Closed(reason));
        });
        Self { frames, writer }
    }

    pub fn send(&self, opcode: WsOpcode, payload: Vec<u8>) -> bool {
        self.frames.send((opcode, payload)).is_ok()
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        if let Some(writer) = self.writer.get() {
            writer.close();
        }
    }
}

fn describe(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::UnexpectedEof => "The server closed the connection.".into(),
        _ => format!("The connection ended: {error}"),
    }
}

fn handshake(url: &str) -> io::Result<(Reader, Arc<Writer>)> {
    let http_url = match url.trim().strip_prefix("ws") {
        Some(rest) => format!("http{rest}"),
        None => url.trim().to_string(),
    };
    let invalid = |message: String| io::Error::new(io::ErrorKind::InvalidInput, message);
    let target = Target::from_url(&http_url)
        .ok_or_else(|| invalid("the address must look like wss://example.com/path".into()))?;
    let parsed = url::Url::parse(&http_url).map_err(|e| invalid(e.to_string()))?;
    let path = &parsed[url::Position::BeforePath..url::Position::AfterQuery];
    let host = &parsed[url::Position::BeforeHost..url::Position::AfterPort];
    let scheme = parsed.scheme();
    let mut key = [0; 16];
    openssl::rand::rand_bytes(&mut key)?;
    let key = base64::engine::general_purpose::STANDARD.encode(key);
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Origin: {scheme}://{host}\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );

    let mut connection = connect(&target, Duration::from_secs(15), Offer::Http1)?;
    io::Write::write_all(connection.get_mut(), request.as_bytes())?;
    let head = read_head(&mut connection)?.ok_or(io::ErrorKind::UnexpectedEof)?;
    if status_of(&head) != 101 {
        let line = head.lines().next().unwrap_or_default();
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!("the server answered \"{line}\""),
        ));
    }
    split(connection)
}

fn send_frames(queue: Receiver<(WsOpcode, Vec<u8>)>, writer: &Writer) {
    for (opcode, payload) in queue {
        if send(writer, opcode, payload).is_err() {
            return;
        }
    }
}

fn send(writer: &Writer, opcode: WsOpcode, payload: Vec<u8>) -> io::Result<()> {
    let mut mask = [0; 4];
    openssl::rand::rand_bytes(&mut mask)?;
    let frame = WsRawFrame {
        fin: true,
        reserved: 0,
        opcode_u8: opcode.code(),
        mask_key: Some(mask),
        payload,
    };
    writer.write_all(&frame.to_bytes())
}

/// Reports frames until the connection ends. Pings are answered, or servers
/// would drop the connection after a while.
fn receive(mut reader: Reader, writer: &Writer, on_event: &impl Fn(Event)) -> Option<io::Error> {
    loop {
        let frame = match read_ws_frame(&mut reader) {
            Ok(frame) => frame,
            Err(error) => return Some(error),
        };
        on_event(Event::Frame(WsFrameEntry::new(
            0,
            WsDirection::ServerToClient,
            &frame,
        )));
        match frame.to_opcode() {
            WsOpcode::Ping => {
                let _ = send(writer, WsOpcode::Pong, frame.payload);
            }
            WsOpcode::Close => {
                let _ = send(writer, WsOpcode::Close, frame.payload);
                return None;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::connection::Stream;
    use crate::net::message::header;
    use std::io::{BufReader, Write};
    use std::net::TcpListener;

    #[test]
    fn connects_sends_answers_pings_and_reports_the_end() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let mut stream = BufReader::new(Stream::Plain(listener.accept().unwrap().0));
            let head = read_head(&mut stream).unwrap().unwrap();
            let expected = format!("127.0.0.1:{port}");
            assert_eq!(header(&head, "host"), Some(expected.as_str()));
            assert!(head.starts_with("GET /a?b=c HTTP/1.1\r\n"));
            // The first frame arrives together with the head.
            let ping = WsRawFrame {
                fin: true,
                reserved: 0,
                opcode_u8: 9,
                mask_key: None,
                payload: b"p".to_vec(),
            };
            let mut answer = b"HTTP/1.1 101 Switching Protocols\r\n\r\n".to_vec();
            answer.extend(ping.to_bytes());
            stream.get_mut().write_all(&answer).unwrap();
            let mut frames = [
                read_ws_frame(&mut stream).unwrap(),
                read_ws_frame(&mut stream).unwrap(),
            ];
            frames.sort_by_key(|f| f.opcode_u8);
            assert!(frames.iter().all(|f| f.mask_key.is_some()));
            assert_eq!(
                (frames[0].opcode_u8, frames[0].payload.as_slice()),
                (1, &b"hi"[..])
            );
            assert_eq!(
                (frames[1].opcode_u8, frames[1].payload.as_slice()),
                (10, &b"p"[..])
            );
        });
        let (sender, events) = channel();
        let socket = Socket::open(format!("ws://127.0.0.1:{port}/a?b=c"), move |event| {
            let _ = sender.send(event);
        });
        assert!(socket.send(WsOpcode::Text, b"hi".to_vec()));
        let next = || events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(next(), Event::Connected));
        assert!(matches!(next(), Event::Frame(f) if f.opcode == WsOpcode::Ping));
        assert!(matches!(next(), Event::Closed(_)));
        server.join().unwrap();
    }
}
