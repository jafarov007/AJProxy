//! The WebSocket client behind the Repeater.

use std::io;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use super::protocol::{read_ws_frame, WsRawFrame};
use crate::graphql::socket;
use crate::models::{Target, WsDirection, WsFrameEntry, WsOpcode};
use crate::net::connection::{connect, Offer};
use crate::net::duplex::{Line, Reader, Writer};
use crate::net::message::{header, headers, read_head, status_of, Request};
use crate::net::Client;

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

/// How to open a connection.
#[derive(Default)]
pub struct Opening {
    pub url: String,
    /// Lines of the request, in place of the usual ones or besides them.
    pub headers: String,
    /// Whether the first message is a greeting in GraphQL. Servers hang up
    /// when anything else comes before they have accepted that.
    pub is_greeted: bool,
}

/// How long a server may take to accept a greeting.
const PATIENCE: Duration = Duration::from_secs(10);

impl Socket {
    /// Connects in the background. Frames sent meanwhile wait.
    pub fn open(opening: Opening, on_event: impl Fn(Event) + Send + 'static) -> Self {
        let (frames, queue) = channel();
        let (accept, accepted) = channel();
        let accepted = opening.is_greeted.then_some(accepted);
        let speaks_cable = opening.headers.contains("actioncable");
        let speaks_graphql = opening.is_greeted || socket::is_offered(&head_of(&opening.headers));
        let writer = Arc::new(OnceLock::new());
        let slot = writer.clone();
        thread::spawn(move || {
            let reason = match handshake(&opening) {
                Ok((reader, writer)) => {
                    let _ = slot.set(writer.clone());
                    on_event(Event::Connected);
                    let for_sending = writer.clone();
                    thread::spawn(move || send_frames(queue, accepted, &for_sending));
                    let on_frame = |frame: WsFrameEntry| {
                        let message = frame.graphql().filter(|_| speaks_graphql);
                        match message {
                            Some(message) if message.accepts() => drop(accept.send(())),
                            // Like the pings of WebSockets themselves. Those
                            // of Action Cable want no answer.
                            Some(message) if message.kind == "ping" && !speaks_cable => {
                                let pong = br#"{"type":"pong"}"#.to_vec();
                                let _ = send(&writer, WsOpcode::Text, pong);
                            }
                            _ => {}
                        }
                        on_event(Event::Frame(frame));
                    };
                    let error = receive(reader, &writer, &on_frame);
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

fn head_of(headers: &str) -> String {
    format!("GET / HTTP/1.1\n{headers}")
}

/// The headers of a captured request that a new connection should have, too.
pub fn own_headers(head: &str) -> String {
    const MADE_ANEW: [&str; 6] = [
        "host",
        "upgrade",
        "connection",
        "sec-websocket-key",
        "sec-websocket-version",
        "sec-websocket-extensions",
    ];
    let own = headers(head).filter(|(name, _)| {
        let name = name.to_ascii_lowercase();
        !MADE_ANEW.contains(&name.as_str()) && !name.starts_with("proxy-")
    });
    let lines: Vec<String> = own
        .map(|(name, value)| format!("{name}: {value}"))
        .collect();
    lines.join("\n")
}

fn handshake(opening: &Opening) -> io::Result<(Reader, Arc<Writer>)> {
    let url = &opening.url;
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
    let key = super::new_key()?;
    let own = head_of(&opening.headers);
    let mut request = format!("GET {path} HTTP/1.1\r\n");
    for (name, value) in [
        ("Host", host),
        ("Upgrade", "websocket"),
        ("Connection", "Upgrade"),
        ("Origin", &format!("{scheme}://{host}")),
        ("Sec-WebSocket-Key", &key),
        ("Sec-WebSocket-Version", "13"),
    ] {
        if header(&own, name).is_none() {
            request += &format!("{name}: {value}\r\n");
        }
    }
    let lines = opening.headers.lines().map(str::trim);
    for line in lines.filter(|line| !line.is_empty()) {
        if !line.contains(':') {
            return Err(invalid(format!("the header \"{line}\" has no colon")));
        }
        request += &format!("{line}\r\n");
    }
    let (head, line) = match over_http1(&target, &request) {
        Err(error) if target.is_tls => over_http2(&target, &request).map_err(|_| error)?,
        result => result?,
    };
    let Some(line) = line else {
        let line = head.lines().next().unwrap_or_default();
        return Err(io::Error::other(format!("the server answered \"{line}\"")));
    };
    line.split()
}

const TIMEOUT: Duration = Duration::from_secs(15);

/// The answer, and the open connection if the server agreed.
type Answer = (String, Option<Line>);

fn over_http1(target: &Target, request: &str) -> io::Result<Answer> {
    let mut connection = connect(target, TIMEOUT, Offer::Http1)?;
    io::Write::write_all(connection.get_mut(), format!("{request}\r\n").as_bytes())?;
    let head = read_head(&mut connection)?.ok_or(io::ErrorKind::UnexpectedEof)?;
    let is_open = status_of(&head) == 101;
    Ok((head, is_open.then(|| connection.into())))
}

/// For servers that speak nothing else.
fn over_http2(target: &Target, request: &str) -> io::Result<Answer> {
    let mut request = Request {
        head: request.trim_end().to_string(),
        body: vec![],
    };
    request.set_version("HTTP/2");
    let exchange = Client::new(TIMEOUT).start(target, &request)?;
    Ok((exchange.head.clone(), exchange.into_line()))
}

/// With `accepted` everything after the first message waits for that.
fn send_frames(
    queue: Receiver<(WsOpcode, Vec<u8>)>,
    mut accepted: Option<Receiver<()>>,
    writer: &Writer,
) {
    for (opcode, payload) in queue {
        if send(writer, opcode, payload).is_err() {
            return;
        }
        if let Some(accepted) = accepted.take() {
            let _ = accepted.recv_timeout(PATIENCE);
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
fn receive(
    mut reader: Reader,
    writer: &Writer,
    on_frame: &impl Fn(WsFrameEntry),
) -> Option<io::Error> {
    loop {
        let frame = match read_ws_frame(&mut reader) {
            Ok(frame) => frame,
            Err(error) => return Some(error),
        };
        on_frame(WsFrameEntry::new(0, WsDirection::ServerToClient, &frame));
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
            // Own ones take the place of the usual ones.
            assert_eq!(header(&head, "cookie"), Some("a=b"));
            assert_eq!(header(&head, "origin"), Some("https://evil.test"));
            assert_eq!(head.to_lowercase().matches("origin:").count(), 1);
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
        let opening = Opening {
            url: format!("ws://127.0.0.1:{port}/a?b=c"),
            headers: "Cookie: a=b\n\norigin: https://evil.test\n".into(),
            is_greeted: false,
        };
        let socket = Socket::open(opening, move |event| {
            let _ = sender.send(event);
        });
        assert!(socket.send(WsOpcode::Text, b"hi".to_vec()));
        let next = || events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(next(), Event::Connected));
        assert!(matches!(next(), Event::Frame(f) if f.opcode == WsOpcode::Ping));
        assert!(matches!(next(), Event::Closed(_)));
        server.join().unwrap();
    }

    /// Speaks with the servers of others: `SERVERS="new=ws://… old=ws://…"`.
    #[test]
    #[ignore = "needs servers of others"]
    fn other_graphql_servers() {
        for server in std::env::var("SERVERS").unwrap().split(' ') {
            let (way, url) = server.split_once('=').unwrap();
            let is_old = way == "old";
            let name = if is_old { socket::OLD } else { socket::NEW };
            for (token, is_let_in) in [("x", true), ("y", false)] {
                let (sender, events) = channel();
                let opening = Opening {
                    url: url.into(),
                    headers: format!("Sec-WebSocket-Protocol: {name}"),
                    is_greeted: true,
                };
                let client = Socket::open(opening, move |event| {
                    let _ = sender.send(event);
                });
                let init =
                    format!(r#"{{"type":"connection_init","payload":{{"token":"{token}"}}}}"#);
                client.send(WsOpcode::Text, init.into_bytes());
                let body = r#"{"query":"subscription C($to: Int!) { count(to: $to) }","variables":{"to":3}}"#;
                client.send(WsOpcode::Text, socket::ask(body, is_old).into_bytes());
                let mut kinds = vec![];
                while let Ok(Event::Connected | Event::Frame(_)) = events
                    .recv_timeout(Duration::from_secs(2))
                    .inspect(|event| {
                        if let Event::Frame(frame) = event {
                            println!("{way} {token}: {}", frame.payload);
                            kinds.extend(frame.graphql().map(|message| message.kind));
                        }
                    })
                {}
                let answers = kinds.iter().filter(|kind| ["next", "data"].contains(kind));
                assert_eq!(answers.count(), if is_let_in { 3 } else { 0 }, "{kinds:?}");
                assert_eq!(kinds.contains(&"complete"), is_let_in);
            }
        }
    }

    /// The same with Rails: `CABLE=ws://…`, which lets in the user `ada`.
    #[test]
    #[ignore = "needs servers of others"]
    fn other_action_cable_servers() {
        for (user, is_let_in) in [("ada", true), ("bob", false)] {
            let (sender, events) = channel();
            let opening = Opening {
                url: std::env::var("CABLE").unwrap(),
                headers: format!(
                    "Sec-WebSocket-Protocol: {}\nCookie: user={user}",
                    socket::CABLE
                ),
                is_greeted: true,
            };
            let client = Socket::open(opening, move |event| {
                let _ = sender.send(event);
            });
            let name = r#"{"channel":"GraphqlChannel","channelId":"1"}"#;
            let open = serde_json::json!({ "command": "subscribe", "identifier": name });
            client.send(WsOpcode::Text, open.to_string().into_bytes());
            let body =
                r#"{"query":"subscription C($to: Int!) { count(to: $to) }","variables":{"to":3}}"#;
            let ask = socket::ask_cable(body, name).unwrap();
            client.send(WsOpcode::Text, ask.into_bytes());
            let mut kinds = vec![];
            // Longer than its pings are apart.
            let end = std::time::Instant::now() + Duration::from_secs(8);
            while std::time::Instant::now() < end {
                if let Ok(Event::Frame(frame)) = events.recv_timeout(Duration::from_millis(200)) {
                    println!("cable {user}: {}", frame.payload);
                    kinds.extend(frame.graphql().map(|message| message.kind));
                }
            }
            let count = |word| kinds.iter().filter(|kind| **kind == word).count();
            assert_eq!(count("result"), if is_let_in { 2 } else { 0 }, "{kinds:?}");
            assert_eq!(count("complete"), usize::from(is_let_in), "{kinds:?}");
            assert_eq!(count("disconnect"), usize::from(!is_let_in), "{kinds:?}");
        }
    }
}
