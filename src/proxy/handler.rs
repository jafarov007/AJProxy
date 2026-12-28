//! Reads requests from a client, forwards them and records both sides.

use std::io::{self, BufReader, Read, Write};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use super::filters::{apply_header_injection_rules, apply_match_replace_rules, is_noise_request};
use super::history::*;
use super::holding::{self, HeldMessage, HttpDecision};
use super::{landing, websocket};
use crate::extensions;
use crate::models::{origin_form, HttpEntry, Target};
use crate::net::body::{decode_content, write_chunk, BodyState, Framing};
use crate::net::client::Exchange;
use crate::net::connection::Stream;
use crate::net::convert::{as_http1_response, header_lines};
use crate::net::duplex::Line;
use crate::net::message::*;
use crate::net::upload::Upload;
use crate::net::{Client, Draft};
use crate::session::{self, Origin, Session};

const CLIENT_IDLE: Duration = Duration::from_secs(120);
pub const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
/// Event streams can stay silent for a long time.
const BODY_TIMEOUT: Duration = Duration::from_secs(600);
/// Calls between programs can be silent for hours, and end with either side.
const CALL_TIMEOUT: Duration = Duration::from_secs(24 * 60 * 60);
/// Bytes of a response kept for display. All of it reaches the client.
pub const MAX_CAPTURE: usize = 5 * 1024 * 1024;
/// Larger responses are not held, since holding needs the whole body.
const MAX_HELD: usize = 10 * 1024 * 1024;
const DROPPED: &str = "Dropped in AJProxy Intercept.";

/// The server of a decrypted CONNECT tunnel.
pub struct Tunnel {
    pub target: Target,
    pub upstream: Client,
    /// Whether to use HTTP/2 although the client does not.
    pub to_http2: bool,
    /// Where the client wanted to go, if only the requests say the name.
    pub address: Option<SocketAddr>,
}

/// Where responses go.
pub trait ClientSide {
    /// `Chunked` means that the length is not known in advance.
    fn send_head(&mut self, head: &str, framing: Framing) -> io::Result<()>;
    fn send_data(&mut self, data: &[u8]) -> io::Result<()>;
    fn finish(&mut self, trailers: Option<http::HeaderMap>) -> io::Result<()>;
    /// Says yes to an upgrade, which the server did with this head. After
    /// this the client speaks the other protocol.
    fn accept(&mut self, head: &str, request: &str) -> io::Result<()>;
    /// Whether nobody waits for the response any more, if that is known.
    fn has_left(&mut self) -> bool {
        false
    }
}

struct Http1<'a> {
    client: &'a mut Stream,
    /// HTTP/1.0 clients do not know chunked encoding.
    is_old: bool,
    is_chunked: bool,
}

impl ClientSide for Http1<'_> {
    fn send_head(&mut self, head: &str, framing: Framing) -> io::Result<()> {
        let mut head = as_http1_response(head);
        self.is_chunked = framing == Framing::Chunked && !self.is_old;
        if self.is_chunked {
            if !header_has_token(&head, "transfer-encoding", "chunked") {
                set_header(&mut head, "Transfer-Encoding", "chunked");
            }
        } else if framing == Framing::Chunked {
            remove_header(&mut head, "Transfer-Encoding");
            set_header(&mut head, "Connection", "close");
        }
        self.client
            .write_all(format!("{head}\r\n\r\n").as_bytes())?;
        self.client.flush()
    }

    fn send_data(&mut self, data: &[u8]) -> io::Result<()> {
        if self.is_chunked {
            write_chunk(self.client, data)?;
        } else {
            self.client.write_all(data)?;
        }
        self.client.flush()
    }

    fn accept(&mut self, head: &str, request: &str) -> io::Result<()> {
        let mut head = head.to_string();
        if status_of(&head) != 101 {
            // The server did it in HTTP/2, which has other words for it.
            let (_, lines) = head.split_once("\r\n").unwrap_or_default();
            let more = if lines.is_empty() { "" } else { "\r\n" };
            let key = header(request, "sec-websocket-key").unwrap_or_default();
            head = format!(
                "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\n\
                 Upgrade: websocket\r\nSec-WebSocket-Accept: {}{more}{lines}",
                websocket::answer_to(key)
            );
        }
        // Whatever follows is not HTTP.
        self.send_head(&head, Framing::UntilClose)
    }

    fn finish(&mut self, _trailers: Option<http::HeaderMap>) -> io::Result<()> {
        if self.is_chunked {
            self.client.write_all(b"0\r\n\r\n")?;
        }
        self.client.flush()
    }
}

impl<'a> Http1<'a> {
    fn new(client: &'a mut BufReader<Stream>, request: &Request) -> Self {
        Self {
            client: client.get_mut(),
            is_old: request.version() == "HTTP/1.0",
            is_chunked: false,
        }
    }
}

/// Serves an HTTP/1.1 connection until it ends. Outside of tunnels every
/// request names its own server.
pub fn serve(mut client: BufReader<Stream>, tunnel: Option<Tunnel>) {
    let _ = client.get_ref().tcp().set_read_timeout(Some(CLIENT_IDLE));
    let _ = client
        .get_ref()
        .tcp()
        .set_write_timeout(Some(Duration::from_secs(60)));
    let _ = client.get_ref().tcp().set_nodelay(true);
    let upstream = match &tunnel {
        Some(tunnel) => tunnel.upstream.clone(),
        None => Client::new(RESPONSE_TIMEOUT),
    };

    while let Ok(Some(mut request)) = read_request(&mut client) {
        let mut target = target_of(&request.head, tunnel.as_ref().map(|tunnel| &tunnel.target));
        let mut upstream = upstream.clone();
        if let Some((address, target)) = tunnel
            .as_ref()
            .and_then(|tunnel| tunnel.address)
            .zip(target.as_mut())
        {
            name_target(target, &request.head);
            upstream = upstream.at(target, address);
        }
        if tunnel.is_none() {
            let local = client.get_ref().tcp().local_addr();
            if local.is_ok_and(|local| landing::is_own_address(&request, target.as_ref(), local)) {
                if let Ok(local) = client.get_ref().tcp().local_addr() {
                    let _ = landing::respond(client.get_mut(), &request.head, local);
                }
                return;
            }
        }
        let Some(target) = target else {
            let _ = reply(
                &mut Http1::new(&mut client, &request),
                "400 Bad Request",
                "The request does not name a host.",
            );
            return;
        };
        // Only HTTP/1.1 can switch to another protocol.
        if tunnel.as_ref().is_some_and(|tunnel| tunnel.to_http2)
            && header(&request.head, "upgrade").is_none()
        {
            request.set_version("HTTP/2");
        }

        let mut side = Http1::new(&mut client, &request);
        match forward(&mut side, &upstream, &target, request, None) {
            Ok(Next::KeepOpen) => {}
            Ok(Next::Upgraded(upgrade)) => {
                let _ = match upgrade.websocket {
                    Some(entry) => websocket::relay(client, upgrade.server, &entry),
                    None => websocket::relay_raw(client.into(), upgrade.server),
                };
                return;
            }
            Ok(Next::Close) | Err(_) => return,
        }
    }
}

/// What happens to the client connection after a request.
pub enum Next {
    KeepOpen,
    Close,
    Upgraded(Box<Upgrade>),
}

pub struct Upgrade {
    pub server: Line,
    /// The request that opened a WebSocket, unless it is not captured.
    pub websocket: Option<HttpEntry>,
}

/// Reads one request. Chunked bodies are decoded and sent on with a length.
pub fn read_request(client: &mut BufReader<Stream>) -> io::Result<Option<Request>> {
    let Some(mut head) = read_head(client)? else {
        return Ok(None);
    };
    if header_has_token(&head, "expect", "100-continue") {
        client
            .get_mut()
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")?;
        client.get_mut().flush()?;
        remove_header(&mut head, "Expect");
    }
    let framing = Framing::of_request(&head)?;
    let body = BodyState::new(framing).read_to_end(client)?;
    if framing == Framing::Chunked {
        remove_header(&mut head, "Transfer-Encoding");
        set_header(&mut head, "Content-Length", &body.len().to_string());
    }
    Ok(Some(Request { head, body }))
}

fn target_of(head: &str, tunnel: Option<&Target>) -> Option<Target> {
    if let Some(tunnel) = tunnel {
        return Some(tunnel.clone());
    }
    let target = head.split_whitespace().nth(1)?;
    if target.starts_with('/') {
        return Target::from_url(&format!("http://{}", header(head, "host")?));
    }
    Target::from_url(target)
}

/// Takes over the name that a request has for its server. The port is the one
/// where the client really went.
pub fn name_target(target: &mut Target, head: &str) {
    let named = header(head, "host").and_then(|host| Target::from_url(&format!("http://{host}")));
    if let Some(named) = named {
        target.host = named.host;
    }
}

fn apply_rules(request: Request, host: &str) -> Request {
    let length = request.body.len();
    let mut request = apply_match_replace_rules(request);
    if request.body.len() != length {
        request.fix_content_length();
    }
    let head = apply_header_injection_rules(host, request.head);
    request.head = head.trim_end_matches(['\r', '\n']).to_string();
    request
}

/// Handles one request. With an upload, its body is only what has come so
/// far, and the length is not known.
pub fn forward(
    client: &mut impl ClientSide,
    upstream: &Client,
    target: &Target,
    request: Request,
    upload: Option<Upload>,
) -> io::Result<Next> {
    let started = Instant::now();
    let is_http2 = |request: &Request| request.version().starts_with("HTTP/2");
    let came_over_http2 = is_http2(&request);
    let came_over_http3 = request.version() == "HTTP/3";
    let mut target = target.clone();
    let mut request = apply_rules(request, &target.host);
    let url = new_entry(0, &target, &request).url;
    request = extensions::change_request(request, &target.host, &url);
    let is_open = upload.is_some();
    if is_open {
        remove_header(&mut request.head, "Content-Length");
    }
    let mut entry = new_entry(next_entry_id(), &target, &request);
    let is_noise = is_noise_request(&entry.host, &entry.path, &request.head);
    if holding::holds_requests() && !is_noise {
        match hold(&entry, None, Draft::new(&request.head, &request.body)) {
            HttpDecision::Forward(None) => {}
            HttpDecision::Forward(Some(draft)) => {
                request = apply_edit(request, &draft);
                if is_open {
                    remove_header(&mut request.head, "Content-Length");
                }
                if !request.target().starts_with('/') {
                    target = Target::from_url(request.target()).unwrap_or(target);
                }
                entry = new_entry(entry.id, &target, &request);
            }
            HttpDecision::Drop => {
                entry.error = "Dropped in Intercept".into();
                record(entry, started);
                reply(client, "502 Bad Gateway", DROPPED)?;
                return Ok(Next::Close);
            }
        }
    }

    let mut outgoing = request;
    outgoing.head = origin_form(&outgoing.head);
    remove_header(&mut outgoing.head, "Proxy-Connection");
    remove_header(&mut outgoing.head, "Proxy-Authorization");
    if came_over_http3 && outgoing.version() == "HTTP/3" {
        outgoing.set_version(upstream.version_for(&target));
    }

    let asked = outgoing.head.clone();
    let opens_socket = asks_for_websocket(&asked);
    let is_websocket = captures_frames() && opens_socket;
    if is_websocket {
        outgoing.head = websocket::without_extensions(outgoing.head);
    }
    if opens_socket && is_http2(&outgoing) && !upstream.takes_sockets(&target).unwrap_or(false) {
        outgoing.set_version("HTTP/1.1");
    }
    if opens_socket && came_over_http2 && !is_http2(&outgoing) {
        websocket::add_key(&mut outgoing.head)?;
    }

    let copy = upload.as_ref().map(Upload::copy);
    let add_upload = |entry: &mut HttpEntry| {
        if let Some(copy) = &copy {
            entry.request_body.extend(copy.take());
        }
    };
    let mut upload = upload;
    let mut start = |outgoing: &Request| match upload.take() {
        None => upstream.start(&target, outgoing),
        Some(upload) => upstream.start_open(&target, outgoing, upload, &mut || client.has_left()),
    };
    let exchange = match session::for_request(Origin::Proxy, &target) {
        None => start(&outgoing),
        Some(session) => {
            // What the client is still sending cannot be sent twice.
            let has_ended = |session: &Session, exchange: &mut Exchange| {
                !is_open && !exchange.is_upgraded() && has_ended(session, exchange)
            };
            let (exchange, sent, _) =
                session.send(Origin::Proxy, &target, &outgoing, start, has_ended);
            if sent != outgoing {
                let id = entry.id;
                outgoing = sent;
                entry = new_entry(id, &target, &outgoing);
            }
            exchange
        }
    };
    let mut exchange = match exchange {
        Ok(exchange) => exchange,
        Err(error) => {
            add_upload(&mut entry);
            entry.error = error.to_string();
            record(entry, started);
            reply(
                client,
                "502 Bad Gateway",
                &format!("AJProxy Upstream Error: {error}"),
            )?;
            return Ok(Next::Close);
        }
    };
    if exchange.is_upgraded() {
        entry.status_code = status_of(&exchange.head);
        entry.response_headers = exchange.head.clone();
        let version = exchange.head.split(' ').next();
        entry.protocol = version.unwrap_or_default().into();
        if is_websocket {
            entry.content_type = "websocket".into();
        }
        client.accept(&exchange.head, &asked)?;
        let websocket = is_websocket.then(|| entry.clone());
        record(entry, started);
        return Ok(match exchange.into_line() {
            Some(server) => Next::Upgraded(Box::new(Upgrade { server, websocket })),
            None => Next::Close,
        });
    }
    let patience = if is_open { CALL_TIMEOUT } else { BODY_TIMEOUT };
    exchange.set_read_timeout(patience);

    let keep_open = !header_has_token(&outgoing.head, "connection", "close");
    let may_change = !is_open;
    let may_hold = !is_noise;
    let delivered = deliver(
        client,
        &mut exchange,
        &outgoing.head,
        &mut entry,
        may_change,
        may_hold,
    );
    add_upload(&mut entry);
    if let Err(error) = &delivered {
        entry.error = format!("The transfer stopped early: {error}");
    }
    record(entry, started);
    Ok(if delivered? && keep_open {
        Next::KeepOpen
    } else {
        Next::Close
    })
}

fn record(mut entry: HttpEntry, started: Instant) {
    entry.duration_ms = started.elapsed().as_millis() as u64;
    // Browsers load other things on their own.
    if entry.status_code / 100 == 2 && entry.content_type.starts_with("text/html") {
        landing::note(landing::Step::OpenSite);
    }
    push_captured_entry(entry);
}

/// Streams the response to the client while keeping a copy of its start.
/// Returns whether the client can tell where the response ended.
fn deliver(
    client: &mut impl ClientSide,
    exchange: &mut Exchange,
    request_head: &str,
    entry: &mut HttpEntry,
    may_change: bool,
    may_hold: bool,
) -> io::Result<bool> {
    let mut head = exchange.head.clone();
    entry.status_code = status_of(&head);
    entry.content_type = header(&head, "content-type")
        .unwrap_or_default()
        .to_string();
    entry.protocol = head.split(' ').next().unwrap_or_default().to_string();
    entry.response_headers = head.clone();

    let is_old_client = request_head
        .lines()
        .next()
        .is_some_and(|line| line.ends_with("HTTP/1.0"));
    let mut framing = exchange.framing();
    // Bytes already read from the server because the response may change.
    let mut buffered = Vec::new();
    let is_stream = entry.content_type.starts_with("text/event-stream");
    let may_hold = may_hold && holding::holds_responses();
    if may_change && !is_stream && (may_hold || extensions::change_responses()) {
        let complete = read_up_to(exchange, &mut buffered, MAX_HELD, is_call(&head))?;
        if complete {
            let body = decode_content(&head, &buffered).unwrap_or_else(|| buffered.clone());
            let mut response = Request {
                head: head.clone(),
                body,
            };
            let mut has_changed = false;
            if let Some(changed) = extensions::change_response(entry, &head, &response.body) {
                response = changed;
                has_changed = true;
            }
            if may_hold && holding::holds_responses() {
                let status = status_of(&response.head);
                match hold(
                    entry,
                    Some(status),
                    Draft::new(&response.head, &response.body),
                ) {
                    HttpDecision::Forward(None) => {}
                    HttpDecision::Forward(Some(draft)) => {
                        response = apply_edit(response, &draft);
                        has_changed = true;
                    }
                    HttpDecision::Drop => {
                        entry.error = "Response dropped in Intercept".into();
                        reply(client, "502 Bad Gateway", DROPPED)?;
                        return Ok(false);
                    }
                }
            }
            if has_changed {
                head = response.head;
                buffered = response.body;
                remove_header(&mut head, "Transfer-Encoding");
                remove_header(&mut head, "Content-Encoding");
                // HEAD, 204 and 304 answers have no body to measure.
                if framing != Framing::Length(0) || !buffered.is_empty() {
                    set_header(&mut head, "Content-Length", &buffered.len().to_string());
                }
                framing = Framing::Length(buffered.len() as u64);
                entry.status_code = status_of(&head);
                entry.content_type = header(&head, "content-type")
                    .unwrap_or_default()
                    .to_string();
                entry.response_headers = head.clone();
            }
        }
    }
    if framing == Framing::UntilClose {
        set_header(&mut head, "Connection", "close");
    }

    let mut captured = Vec::new();
    let mut length = 0;
    let mut buffered = io::Cursor::new(buffered);
    let mut trailers = String::new();
    let mut transfer = || -> io::Result<()> {
        client.send_head(&head, framing)?;
        let mut buf = [0; 16 * 1024];
        loop {
            let mut read = buffered.read(&mut buf)?;
            if read == 0 {
                read = exchange.read_for(&mut || client.has_left(), &mut buf)?;
            }
            if read == 0 {
                break;
            }
            length += read;
            let keep = read.min(MAX_CAPTURE - captured.len());
            captured.extend_from_slice(&buf[..keep]);
            client.send_data(&buf[..read])?;
        }
        let received = exchange.trailers()?;
        trailers = received.as_ref().map(header_lines).unwrap_or_default();
        client.finish(received)
    };
    let result = transfer();
    entry.length = length;
    entry.response_body = decode_content(&entry.response_headers, &captured).unwrap_or(captured);
    entry.response_headers += &trailers;
    result?;
    let ends_with_connection =
        framing == Framing::UntilClose || framing == Framing::Chunked && is_old_client;
    Ok(!ends_with_connection && !header_has_token(&head, "connection", "close"))
}

pub fn new_entry(id: u32, target: &Target, request: &Request) -> HttpEntry {
    let sent = origin_form(&request.head);
    let path = sent.split_whitespace().nth(1).unwrap_or("/").to_string();
    HttpEntry {
        id,
        timestamp: crate::models::now(),
        method: request.method().to_string(),
        host: target.host.clone(),
        url: format!("{}{path}", target.url()),
        path,
        request_headers: request.head.clone(),
        request_body: request.body.clone(),
        ..Default::default()
    }
}

/// Whether the body has the messages of a gRPC or Connect call, which may
/// come one by one over a long time.
pub fn is_call(head: &str) -> bool {
    header(head, "content-type").is_some_and(|kind| {
        let kind = kind.to_ascii_lowercase();
        kind.starts_with("application/grpc") || kind.starts_with("application/connect+")
    })
}

/// Whether an answer says that a session is over.
fn has_ended(session: &Session, exchange: &mut Exchange) -> bool {
    const MOST: usize = 512 * 1024;

    let head = exchange.head.clone();
    let kind = header(&head, "content-type").unwrap_or("text/plain");
    let kind = kind.to_ascii_lowercase();
    let is_page = ["text/", "json", "xml"].iter().any(|k| kind.contains(k));
    let is_stream = kind.starts_with("text/event-stream");
    if session.ended.fits_head(&head) {
        return true;
    }
    session.ended.needs_body() && is_page && !is_stream && {
        let body = exchange.look_ahead(MOST);
        let decoded = decode_content(&head, body);
        let text = String::from_utf8_lossy(decoded.as_deref().unwrap_or(body));
        session.ended.fits_body(&text)
    }
}

/// Reads until the body ends or `limit` is reached. Returns whether it ended.
/// The body of a call also counts as open when nothing comes for a moment.
fn read_up_to(
    exchange: &mut Exchange,
    out: &mut Vec<u8>,
    limit: usize,
    is_call: bool,
) -> io::Result<bool> {
    let mut buf = [0; 16 * 1024];
    let started = Instant::now();
    while out.len() < limit {
        let mut is_late = || is_call && started.elapsed() > Duration::from_millis(500);
        match exchange.read_for(&mut is_late, &mut buf) {
            Ok(0) => return Ok(true),
            Ok(read) => out.extend_from_slice(&buf[..read]),
            Err(_) if is_late() => return Ok(false),
            Err(error) => return Err(error),
        }
        if is_late() {
            return Ok(false);
        }
    }
    Ok(false)
}

/// Takes over an edited message. The length follows a changed body, unless
/// the user also set the length by hand.
fn apply_edit(original: Request, draft: &Draft) -> Request {
    let mut edited = draft.to_request();
    let length = |head: &str| header(head, "content-length").map(str::to_string);
    if edited.body != original.body && length(&edited.head) == length(&original.head) {
        edited.fix_content_length();
    }
    edited
}

/// Queues a message in Intercept and waits for the user's decision.
fn hold(entry: &HttpEntry, response_status: Option<u16>, draft: Draft) -> HttpDecision {
    let message = HeldMessage {
        id: holding::next_id(),
        method: entry.method.clone(),
        host: entry.host.clone(),
        path: entry.path.clone(),
        url: entry.url.clone(),
        response_status,
        draft,
        since: std::time::Instant::now(),
    };
    holding::REQUESTS
        .ask(message, holding::holds_http)
        .unwrap_or(HttpDecision::Forward(None))
}

/// Answers the client directly and closes the connection.
fn reply(client: &mut impl ClientSide, status: &str, message: &str) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close",
        message.len()
    );
    client.send_head(&head, Framing::Length(message.len() as u64))?;
    client.send_data(message.as_bytes())?;
    client.finish(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::client::tests::serve as serve_origin;
    use std::io::Read;
    use std::net::{TcpListener, TcpStream};

    /// A connected pair: the test's end and the end given to the proxy.
    fn client_pair(tunnel: Option<Target>) -> TcpStream {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let (server, _) = listener.accept().unwrap();
        let tunnel = tunnel.map(|target| Tunnel {
            target,
            upstream: Client::new(RESPONSE_TIMEOUT),
            to_http2: false,
            address: None,
        });
        std::thread::spawn(move || serve(BufReader::new(Stream::Plain(server)), tunnel));
        client
    }

    fn exchange(client: &mut TcpStream, request: &[u8], end: &[u8]) -> Vec<u8> {
        client.write_all(request).unwrap();
        let mut answer = Vec::new();
        let mut buf = [0; 4096];
        while !answer.ends_with(end) {
            match client.read(&mut buf).unwrap() {
                0 => break,
                read => answer.extend_from_slice(&buf[..read]),
            }
        }
        answer
    }

    #[test]
    fn binary_bodies_and_odd_headers_pass_unchanged() {
        const REPLY: &[u8] = b"HTTP/1.1 299 Custom Reason\r\nSet-Cookie: a\r\nSet-Cookie: b\r\nContent-Length: 4\r\n\r\n\x00\xff\xfe\x80";
        let (target, received) = serve_origin(vec![vec![REPLY]]);
        let mut client = client_pair(Some(target));
        let request = b"POST /up?x=1 HTTP/1.1\r\nhoST: name:81\r\nX: 1\r\nX: 2\r\nContent-Length: 5\r\n\r\n\x00\x80\xff\r\n";
        assert_eq!(exchange(&mut client, request, b"\xfe\x80"), REPLY);
        assert_eq!(received.recv().unwrap(), request);
    }

    #[test]
    fn plain_requests_use_the_path_and_port_of_the_url() {
        let (target, received) = serve_origin(vec![vec![
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\n\r\n",
        ]]);
        let mut client = client_pair(None);
        let request = format!(
            "PUT http://127.0.0.1:{0}/a?b HTTP/1.1\r\nHost: 127.0.0.1:{0}\r\nProxy-Connection: keep-alive\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
            target.port
        );
        let answer = exchange(&mut client, request.as_bytes(), b"0\r\n\r\n");
        assert!(answer.ends_with(b"\r\n\r\n2\r\nhi\r\n0\r\n\r\n"));
        let sent = String::from_utf8(received.recv().unwrap()).unwrap();
        assert_eq!(
            sent,
            format!(
                "PUT /a?b HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Length: 3\r\n\r\nabc",
                target.port
            )
        );
    }

    #[test]
    fn unreachable_servers_are_recorded() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut client = client_pair(None);
        let request = format!("GET http://127.0.0.1:{port}/gone HTTP/1.1\r\nHost: a\r\n\r\n");
        let answer = exchange(&mut client, request.as_bytes(), b"never");
        assert!(answer.starts_with(b"HTTP/1.1 502"));
        let url = format!("http://127.0.0.1:{port}/gone");
        let mut history = Default::default();
        update_captured_entries(&mut history);
        let entry = history.entries.into_iter().find(|e| e.url == url).unwrap();
        assert_eq!(
            (entry.status_code, entry.status_label()),
            (0, "Failed".into())
        );
        assert!(!entry.error.is_empty());
    }

    #[test]
    fn edited_messages_keep_a_matching_length() {
        let original = || Request {
            head: "POST / HTTP/1.1\r\nContent-Length: 2".into(),
            body: b"ab".to_vec(),
        };
        let edit = |text: &str| {
            let draft = Draft {
                text: text.into(),
                binary_body: None,
            };
            String::from_utf8(apply_edit(original(), &draft).to_bytes()).unwrap()
        };
        assert_eq!(
            edit("POST /x HTTP/1.1\nContent-Length: 2\n\nabc"),
            "POST /x HTTP/1.1\r\nContent-Length: 3\r\n\r\nabc"
        );
        let by_hand = "POST / HTTP/1.1\r\nContent-Length: 9\r\n\r\nabc";
        assert_eq!(edit(by_hand), by_hand);
    }

    #[test]
    fn requests_and_responses_can_be_held_and_edited() {
        let (target, received) = serve_origin(vec![vec![
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nhi\r\n0\r\n\r\n",
        ]]);
        let mut client = client_pair(Some(target));
        // Other tests share the switch, so only touch this test's messages.
        let decide = |path: &str, change: fn(&mut String)| loop {
            for item in holding::REQUESTS.list() {
                if item.path == path {
                    let mut draft = item.draft.clone();
                    change(&mut draft.text);
                    let decision = HttpDecision::Forward(Some(draft));
                    holding::REQUESTS.answer_one(item.id, decision);
                    return;
                }
                if !item.path.starts_with("/held") {
                    holding::REQUESTS.answer_one(item.id, HttpDecision::Forward(None));
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        holding::choose_http(true, true);
        holding::hold_http(true);
        client
            .write_all(b"GET /held HTTP/1.1\r\nHost: a\r\n\r\n")
            .unwrap();
        decide("/held", |text| *text = text.replace("/held", "/held2"));
        decide("/held2", |text| *text = text.replace("hi", "hello"));
        holding::hold_http(false);
        holding::REQUESTS.answer(|_| true, |_| HttpDecision::Forward(None));
        let answer = exchange(&mut client, b"", b"hello");
        assert_eq!(answer, b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
        assert!(received
            .recv()
            .unwrap()
            .starts_with(b"GET /held2 HTTP/1.1\r\n"));
    }

    #[test]
    fn head_and_unframed_responses() {
        let _stays = crate::net::identity::STAYS
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let (target, _received) = serve_origin(vec![vec![
            b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n",
            b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 1\r\n\r\nx",
        ]]);
        let mut client = client_pair(Some(target));
        let head = exchange(
            &mut client,
            b"HEAD / HTTP/1.1\r\nHost: a\r\n\r\n",
            b"\r\n\r\n",
        );
        assert_eq!(head, b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n");
        let last = exchange(&mut client, b"GET / HTTP/1.1\r\nHost: a\r\n\r\n", b"never");
        assert!(last.ends_with(b"\r\n\r\nx"));
    }
}
