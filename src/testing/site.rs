//! A website for the tests, on this computer only. What it answers depends
//! on the path, and it remembers what it received.

use std::io::{self, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openssl::nid::Nid;
use openssl::ssl::{Ssl, SslVerifyMode};

use super::members::Members;
use super::{holes, maze};
use crate::net::body::BodyState;
use crate::net::body::Framing;
use crate::net::connection::{Stream, Wire};
use crate::net::convert;
use crate::net::duplex::Line;
use crate::net::http2::{runtime, AsyncStream, Body};
use crate::net::message::{header, read_head, Request};
use crate::proxy::cert::Authority;
use crate::proxy::websocket::protocol::{read_ws_frame, WsRawFrame};

pub struct Site {
    pub port: u16,
    pub is_tls: bool,
    pub authority: Arc<Authority>,
    received: Arc<Mutex<Vec<Request>>>,
    arrived: Arc<Mutex<Vec<(String, Instant)>>>,
    pub connections: Arc<AtomicUsize>,
    /// Names in the certificates that clients have shown.
    pub visitors: Arc<Mutex<Vec<String>>>,
    pub members: Arc<Mutex<Members>>,
    pub card: Arc<GiftCard>,
}

/// How a site with HTTP/2 takes WebSockets.
#[derive(Clone, Copy, PartialEq)]
enum Sockets {
    /// In connections with HTTP/1.1, as most sites do.
    Http1,
    Both,
    /// The site speaks nothing but HTTP/2.
    Http2,
}

#[derive(Clone)]
struct Shared {
    authority: Option<Arc<Authority>>,
    has_http2: bool,
    sockets: Sockets,
    received: Arc<Mutex<Vec<Request>>>,
    arrived: Arc<Mutex<Vec<(String, Instant)>>>,
    connections: Arc<AtomicUsize>,
    visitors: Arc<Mutex<Vec<String>>>,
    members: Arc<Mutex<Members>>,
    card: Arc<GiftCard>,
    /// How often the busy page of the maze was asked for.
    busy: Arc<AtomicUsize>,
    only_members: bool,
}

/// A gift card that may be redeemed once. Like many real servers, the site
/// first looks whether it was used, and notes that it is used a moment
/// later. Requests that come within that moment all get the money.
pub struct GiftCard {
    is_used: AtomicBool,
    /// How long the site takes between looking and writing.
    pub window: Duration,
    redeemed: AtomicUsize,
}

impl GiftCard {
    /// About as long as a database needs to answer twice.
    const WINDOW: Duration = Duration::from_millis(30);

    fn new() -> Self {
        Self {
            is_used: AtomicBool::new(false),
            window: Self::WINDOW,
            redeemed: AtomicUsize::new(0),
        }
    }

    fn redeem(&self) -> bool {
        if self.is_used.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(self.window);
        self.is_used.store(true, Ordering::SeqCst);
        self.redeemed.fetch_add(1, Ordering::SeqCst);
        true
    }

    /// How often it was paid out.
    pub fn redeemed(&self) -> usize {
        self.redeemed.load(Ordering::SeqCst)
    }
}

impl Site {
    pub fn http() -> Self {
        Self::start(false, false, false, Sockets::Http1)
    }

    /// Over TLS, with HTTP/1.1 only.
    pub fn https() -> Self {
        Self::start(true, false, false, Sockets::Http1)
    }

    /// Over TLS, with HTTP/2 for clients that want it.
    pub fn http2() -> Self {
        Self::start(true, true, false, Sockets::Http1)
    }

    /// Without TLS, with HTTP/2 for clients that begin with it, as many
    /// servers for gRPC inside of a network do.
    pub fn open_http2() -> Self {
        Self::start(false, true, false, Sockets::Http1)
    }

    /// The same, but only for clients with a certificate.
    pub fn for_members() -> Self {
        Self::start(true, true, true, Sockets::Http1)
    }

    /// Takes WebSockets inside of HTTP/2 connections, and in others.
    pub fn with_http2_sockets() -> Self {
        Self::start(true, true, false, Sockets::Both)
    }

    /// The same, but without HTTP/1.1.
    pub fn only_http2() -> Self {
        Self::start(true, true, false, Sockets::Http2)
    }

    fn start(is_tls: bool, has_http2: bool, only_members: bool, sockets: Sockets) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let authority = Arc::new(Authority::create().unwrap());
        let shared = Shared {
            authority: is_tls.then(|| authority.clone()),
            has_http2,
            sockets,
            received: Arc::default(),
            arrived: Arc::default(),
            connections: Arc::default(),
            visitors: Arc::default(),
            members: Arc::default(),
            card: Arc::new(GiftCard::new()),
            busy: Arc::default(),
            only_members,
        };
        let site = Self {
            port,
            is_tls,
            authority,
            received: shared.received.clone(),
            arrived: shared.arrived.clone(),
            connections: shared.connections.clone(),
            visitors: shared.visitors.clone(),
            members: shared.members.clone(),
            card: shared.card.clone(),
        };
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let shared = shared.clone();
                shared.connections.fetch_add(1, Ordering::SeqCst);
                std::thread::spawn(move || shared.serve(client));
            }
        });
        site
    }

    pub fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// The file with the certificate that this server is signed with.
    pub fn certificate(&self) -> std::path::PathBuf {
        let file = home::home_dir()
            .unwrap()
            .join(format!("site-{}.pem", self.port));
        std::fs::write(&file, self.authority.cert.to_pem().unwrap()).unwrap();
        file
    }

    pub fn url(&self, path: &str) -> String {
        let scheme = if self.is_tls { "https" } else { "http" };
        format!("{scheme}://{}{path}", self.host())
    }

    pub fn received(&self) -> Vec<Request> {
        self.received.lock().unwrap().clone()
    }

    /// Requests whose path starts like this.
    pub fn received_at(&self, path: &str) -> Vec<Request> {
        let mut requests = self.received();
        requests.retain(|request| request.target().starts_with(path));
        requests
    }

    /// When the last byte of each request whose path starts like this came,
    /// in the order in which they came.
    pub fn arrivals(&self, path: &str) -> Vec<Instant> {
        let arrived = self.arrived.lock().unwrap();
        let at = arrived
            .iter()
            .filter(|(target, _)| target.starts_with(path));
        at.map(|(_, at)| *at).collect()
    }

    /// Waits for a request, as clients may still be sending it.
    #[track_caller]
    pub fn wait_for(&self, path: &str) -> Request {
        let started = Instant::now();
        loop {
            if let Some(request) = self.received_at(path).pop() {
                return request;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "nobody asked for {path}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

pub struct Answer {
    status: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

pub fn answer(kind: &str, body: impl Into<Vec<u8>>) -> Answer {
    Answer {
        status: "200 OK",
        headers: vec![("Content-Type", kind.to_string())],
        body: body.into(),
    }
}

impl Answer {
    pub fn status(mut self, status: &'static str) -> Self {
        self.status = status;
        self
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

impl From<maze::Page> for Answer {
    fn from(page: maze::Page) -> Self {
        let mut own = answer(page.kind, page.body).status(page.status);
        own.headers.extend(page.headers);
        own
    }
}

pub const PAGE: &str = "<!DOCTYPE html><title>Home</title><h1>Hello from the site</h1>";

/// Everything that a server may answer at once.
fn respond(shared: &Shared, request: &Request) -> Answer {
    let (members, card) = (&*shared.members, &*shared.card);
    let target = request.target().to_string();
    let path = target.split('?').next().unwrap_or("/");
    let parts: Vec<&str> = path.split('/').skip(1).collect();
    let json = |text: &str| answer("application/json", text);
    let packed = |encoding: &str, body: Vec<u8>| {
        answer("text/plain", body).header("Content-Encoding", encoding)
    };
    let text = "The same text, packed. ".repeat(50);
    match parts[..] {
        [""] => answer("text/html; charset=utf-8", PAGE),
        ["echo", ..] => answer("text/plain", request.to_bytes()),
        ["json"] => json(
            r#"{"id":1042,"status":"paid","items":[{"sku":"A-1","count":2}],"note":"thank you"}"#,
        ),
        ["api", "orders", id] => json(&format!(
            r#"{{"id":{id:?},"status":"open","total":"129.95","currency":"EUR"}}"#
        )),
        ["docs", "openapi.json"] => json(
            r#"{"openapi":"3.0.0","info":{"title":"Orders"},"servers":[{"url":"/"}],"paths":{
            "/api/orders/{id}":{"get":{"summary":"One order","parameters":[
              {"name":"id","in":"path","example":7},{"name":"debug","in":"query","schema":{"type":"boolean"}}]}},
            "/api/orders/{id}/refund":{"post":{"summary":"Give the money back","requestBody":{"content":
              {"application/json":{"example":{"amount":5}}}}}},
            "/api/export":{"get":{"summary":"All orders as a file"}}}}"#,
        ),
        // Everything that a scanner should notice.
        ["careless", ..] => {
            let query = target.split_once('?').map_or("", |(_, query)| query);
            let value = url::form_urlencoded::parse(query.as_bytes()).next();
            let value = value
                .map(|(_, value)| value.into_owned())
                .unwrap_or_default();
            let page = format!("<!DOCTYPE html><title>Shop</title>\n<p>Results for {value}</p>\n<script>\nvar key = \"AKIAIOSFODNN7EXAMPLE\";\n</script>");
            answer("text/html", page)
                .header("Server", "nginx/1.18.0")
                .header("Set-Cookie", "sid=4f1c; Path=/")
        }
        ["holes", ref parts @ ..] => holes::respond(request, parts),
        ["status", "404"] => answer("text/plain", "not here").status("404 Not Found"),
        ["status", "403"] => json(r#"{"error":"forbidden"}"#).status("403 Forbidden"),
        ["status", "500"] => answer("text/plain", "it broke").status("500 Internal Server Error"),
        ["status", "204"] => answer("text/plain", "").status("204 No Content"),
        ["moved"] => answer("text/plain", "")
            .status("302 Found")
            .header("Location", "/"),
        ["robots.txt"] => maze::robots().into(),
        ["sitemap.xml"] => maze::site_map(header(&request.head, "host").unwrap_or_default()).into(),
        ["maze", ref parts @ ..] => {
            let query = target.split_once('?').map_or("", |(_, query)| query);
            maze::respond(query, parts, &shared.busy).into()
        }
        ["login"] => {
            let is_right = request.body.windows(6).any(|part| part == b"secret");
            match is_right {
                true => json(r#"{"token":"welcome back, here is your token"}"#)
                    .header("Set-Cookie", "session=1; HttpOnly"),
                false => json(r#"{"error":"wrong password"}"#).status("401 Unauthorized"),
            }
        }
        ["big", megabytes] => {
            let size = megabytes.parse::<usize>().unwrap() << 20;
            answer(
                "application/octet-stream",
                (0..size).map(|i| (i / 7) as u8).collect::<Vec<_>>(),
            )
        }
        ["gzip"] => {
            let mut packer = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
            packer.write_all(text.as_bytes()).unwrap();
            packed("gzip", packer.finish().unwrap())
        }
        ["deflate"] => {
            let mut packer = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::fast());
            packer.write_all(text.as_bytes()).unwrap();
            packed("deflate", packer.finish().unwrap())
        }
        // There is no packer for this one here, so these are the bytes of Node.js.
        ["br"] => packed(
            "br",
            hex::decode("1b7d04401ca9539fbb70091206576364cde252b6260539c4c0baa0aa686c42c0b902")
                .unwrap(),
        ),
        ["zstd"] => packed("zstd", zstd::encode_all(text.as_bytes(), 1).unwrap()),
        ["members", ref parts @ ..] if !parts.is_empty() => {
            let reply = members.lock().unwrap().respond(request, parts);
            Answer {
                status: reply.status,
                headers: reply.headers,
                body: reply.body.into(),
            }
        }
        ["gift-card"] if request.method() == "POST" => match card.redeem() {
            true => json(r#"{"redeemed":"50.00"}"#),
            false => json(r#"{"error":"already redeemed"}"#).status("409 Conflict"),
        },
        ["shop.v1.Orders", _] | ["grpc.reflection.v1alpha.ServerReflection", _] => {
            let (body, status, message) = super::orders_grpc::respond(request);
            answer("application/grpc", body)
                .header("grpc-status", status.to_string())
                .header("grpc-message", message)
        }
        [service, _] if service.starts_with("grpc.reflection.") => {
            answer("application/grpc", "").header("grpc-status", "12")
        }
        ["style.css"] => answer("text/css", "h1 { color: red }"),
        ["logo.png"] => answer("image/png", b"\x89PNG\r\n\x1a\n\0\0".to_vec()),
        ["slow", ms] => {
            std::thread::sleep(Duration::from_millis(ms.parse().unwrap()));
            answer("text/plain", "finally")
        }
        _ => answer("text/plain", format!("You asked for {target}")),
    }
}

impl Shared {
    fn serve(&self, client: TcpStream) {
        let _ = client.set_nodelay(true);
        let stream = match &self.authority {
            None => Stream::Plain(client),
            Some(authority) => {
                let acceptor = authority.acceptor("127.0.0.1", self.has_http2).unwrap();
                let mut ssl = Ssl::new(acceptor.context()).unwrap();
                // Everybody is asked, to notice who shows a certificate.
                let mut mode = SslVerifyMode::PEER;
                if self.only_members {
                    mode |= SslVerifyMode::FAIL_IF_NO_PEER_CERT;
                }
                ssl.set_verify_callback(mode, |_, _| true);
                match ssl.accept(Wire::new(client)) {
                    Ok(stream) => {
                        if let Some(cert) = stream.ssl().peer_certificate() {
                            let subject = cert.subject_name();
                            let name = subject.entries_by_nid(Nid::COMMONNAME).next();
                            let name = name.unwrap().data().to_string().unwrap();
                            self.visitors.lock().unwrap().push(name);
                        }
                        Stream::Tls(Box::new(stream))
                    }
                    Err(_) => return,
                }
            }
        };
        let begins_with_http2 = self.has_http2 && {
            let mut start = [0; 4];
            let read = stream.tcp().peek(&mut start);
            read.is_ok_and(|read| read == 4) && &start == b"PRI "
        };
        if stream.is_http2() || begins_with_http2 {
            return self.serve_http2(stream);
        }
        if self.sockets == Sockets::Http2 {
            return;
        }
        let mut client = BufReader::new(stream);
        while let Ok(Some(head)) = read_head(&mut client) {
            let framing = Framing::of_request(&head).unwrap();
            let body = BodyState::new(framing).read_to_end(&mut client).unwrap();
            let request = Request { head, body };
            self.arrive(&request);
            self.received.lock().unwrap().push(request.clone());
            match self.reply(&mut client, &request) {
                Ok(true) => {}
                _ => break,
            }
        }
        let _ = client.get_ref().tcp().shutdown(Shutdown::Both);
    }

    /// Returns whether the connection stays open.
    fn reply(&self, client: &mut BufReader<Stream>, request: &Request) -> io::Result<bool> {
        let path = request.target().to_string();
        let out = client.get_mut();
        match path.as_str() {
            "/no-answer" => return Ok(false),
            "/half" => {
                out.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nonly the start")?;
                return Ok(false);
            }
            "/until-close" => {
                out.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\nends with the connection",
                )?;
                return Ok(false);
            }
            "/chunked" => {
                out.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\nTrailer: X-End\r\n\r\n6\r\nchunk \r\n8;note=1\r\nby chunk\r\n0\r\nX-End: yes\r\n\r\n")?;
                return Ok(true);
            }
            "/events" => {
                out.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n")?;
                for i in 1.. {
                    out.write_all(format!("data: event {i}\n\n").as_bytes())?;
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
            _ => {}
        }
        if header(&request.head, "upgrade")
            .is_some_and(|value| value.eq_ignore_ascii_case("websocket"))
        {
            serve_socket(client, request)?;
            return Ok(false);
        }
        let answer = respond(self, request);
        let mut head = format!("HTTP/1.1 {}\r\n", answer.status);
        for (name, value) in &answer.headers {
            head += &format!("{name}: {value}\r\n");
        }
        head += &format!("Content-Length: {}\r\n\r\n", answer.body.len());
        out.write_all(head.as_bytes())?;
        if request.method() != "HEAD" {
            out.write_all(&answer.body)?;
        }
        out.flush()?;
        Ok(true)
    }

    fn arrive(&self, request: &Request) {
        let at = (request.target().to_string(), Instant::now());
        self.arrived.lock().unwrap().push(at);
    }

    fn serve_http2(&self, stream: Stream) {
        let stream = AsyncStream::new(stream).unwrap();
        runtime().block_on(async move {
            let mut settings = h2::server::Builder::new();
            if self.sockets != Sockets::Http1 {
                settings.enable_connect_protocol();
            }
            let Ok(mut connection) = settings.handshake(stream).await else {
                return;
            };
            while let Some(Ok((request, mut response))) = connection.accept().await {
                let shared = self.clone();
                tokio::spawn(async move {
                    let (parts, mut stream) = request.into_parts();
                    if let path @ ("/talk" | "/watch") = parts.uri.path() {
                        return talk(stream, response, path == "/watch").await;
                    }
                    if convert::protocol(&parts) == Some("websocket") {
                        let head = convert::request_head("HTTP/2", &parts);
                        let request = Request { head, body: vec![] };
                        shared.arrive(&request);
                        shared.received.lock().unwrap().push(request);
                        let head = convert::to_response("HTTP/2 200").unwrap();
                        let sender = response.send_response(head, false).unwrap();
                        let (body, peer) = (Body::new(stream), None);
                        let line = Line::Part { body, sender, peer };
                        std::thread::spawn(move || {
                            let (mut reader, writer) = line.split().unwrap();
                            let send =
                                |_: &mut _, frame: WsRawFrame| writer.write_all(&frame.to_bytes());
                            greet_and_talk(&mut reader, send)
                        });
                        return;
                    }
                    let mut body = vec![];
                    while let Some(Ok(part)) = stream.data().await {
                        let _ = stream.flow_control().release_capacity(part.len());
                        body.extend_from_slice(&part);
                    }
                    let head = convert::request_head("HTTP/2", &parts);
                    let request = Request { head, body };
                    shared.arrive(&request);
                    shared.received.lock().unwrap().push(request.clone());
                    // Some answers take a while, which would hold up the others.
                    let answer = tokio::task::spawn_blocking(move || respond(&shared, &request));
                    let Ok(answer) = answer.await else { return };
                    let code = answer.status.split(' ').next().unwrap();
                    let mut head = format!("HTTP/2 {code}");
                    // How a call of gRPC ended comes after its messages.
                    let (last, first): (Vec<_>, Vec<_>) = answer
                        .headers
                        .iter()
                        .partition(|(name, _)| name.starts_with("grpc-"));
                    for (name, value) in first {
                        head += &format!("\r\n{}: {value}", name.to_lowercase());
                    }
                    let mut trailers = http::HeaderMap::new();
                    for (name, value) in last {
                        trailers.insert(*name, value.parse().unwrap());
                    }
                    let head = convert::to_response(&head).unwrap();
                    if let Ok(mut stream) = response.send_response(head, false) {
                        let _ = stream.send_data(answer.body.into(), trailers.is_empty());
                        if !trailers.is_empty() {
                            let _ = stream.send_trailers(trailers);
                        }
                    }
                });
            }
        });
    }
}

/// Answers every part of a body as soon as it comes.
async fn talk(
    mut body: h2::RecvStream,
    mut response: h2::server::SendResponse<bytes::Bytes>,
    is_watch: bool,
) {
    let head = "HTTP/2 200\r\ncontent-type: application/grpc";
    let head = convert::to_response(head).unwrap();
    let mut stream = response.send_response(head, false).unwrap();
    if is_watch {
        // Like a call that tells about news, of which there are no more.
        let _ = stream.send_data("the only news".into(), false);
        let _ = std::future::poll_fn(|cx| stream.poll_reset(cx)).await;
        return;
    }
    while let Some(Ok(part)) = body.data().await {
        let _ = body.flow_control().release_capacity(part.len());
        let _ = stream.send_data(part, false);
    }
    let _ = stream.send_data("bye".into(), true);
}

// ── WebSockets ────────────────────────────────────────────────────

pub fn frame(opcode: u8, payload: impl Into<Vec<u8>>) -> WsRawFrame {
    WsRawFrame {
        fin: true,
        reserved: 0,
        opcode_u8: opcode,
        mask_key: None,
        payload: payload.into(),
    }
}

/// Greets, repeats what it gets, and does some things on request.
fn serve_socket(client: &mut BufReader<Stream>, request: &Request) -> io::Result<()> {
    if crate::graphql::socket::is_offered(&request.head) {
        return super::orders_graphql::talk(client, request);
    }
    if header(&request.head, "sec-websocket-protocol")
        .is_some_and(|names| names.contains(crate::graphql::socket::CABLE))
    {
        return super::orders_graphql::cable(client, request);
    }
    upgrade(client, request, "")?;
    let send = |client: &mut BufReader<Stream>, frame: WsRawFrame| {
        client.get_mut().write_all(&frame.to_bytes())?;
        client.get_mut().flush()
    };
    greet_and_talk(client, send)
}

/// Agrees to speak WebSocket, with the lines `more` in the answer.
pub fn upgrade(client: &mut BufReader<Stream>, request: &Request, more: &str) -> io::Result<()> {
    use base64::Engine;
    let key = header(&request.head, "sec-websocket-key").unwrap_or_default();
    let digest =
        openssl::sha::sha1(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
    let accept = base64::engine::general_purpose::STANDARD.encode(digest);
    let head = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n{more}\r\n"
    );
    client.get_mut().write_all(head.as_bytes())
}

fn greet_and_talk<R: Read>(
    client: &mut R,
    send: impl Fn(&mut R, WsRawFrame) -> io::Result<()>,
) -> io::Result<()> {
    send(client, frame(1, r#"{"type":"welcome","version":3}"#))?;
    loop {
        let received = read_ws_frame(client)?;
        assert!(
            received.mask_key.is_some(),
            "clients have to mask their messages"
        );
        match (received.opcode_u8, received.payload.as_slice()) {
            (1, b"ping me") => send(client, frame(9, "are you there"))?,
            (1, b"say goodbye") => {
                send(
                    client,
                    frame(8, [&1001_u16.to_be_bytes()[..], b"closing time"].concat()),
                )?;
                return Ok(());
            }
            (1, b"hang up") => return Ok(()),
            (1, text) => send(client, frame(1, [b"echo: ", text].concat()))?,
            (2, bytes) => send(client, frame(2, bytes))?,
            (9, payload) => send(client, frame(10, payload))?,
            (8, payload) => {
                send(client, frame(8, payload))?;
                return Ok(());
            }
            _ => {}
        }
    }
}

/// Reads everything that is left.
pub fn read_rest(mut from: impl Read) -> String {
    let mut out = vec![];
    let _ = from.read_to_end(&mut out);
    String::from_utf8_lossy(&out).into_owned()
}
