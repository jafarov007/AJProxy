//! Clients that speak HTTP/2 to the proxy.

use std::future::{poll_fn, Future};
use std::io;
use std::net::SocketAddr;
use std::pin::pin;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use bytes::Bytes;
use h2::server::SendResponse;
use h2::{RecvStream, SendStream};
use tokio::sync::Notify;

use super::handler::{self, ClientSide, Next};
use super::websocket;
use crate::models::Target;
use crate::net::body::Framing;
use crate::net::connection::Stream;
use crate::net::convert;
use crate::net::duplex::Line;
use crate::net::http2::{self, to_io, AsyncStream, Body, StreamBody};
use crate::net::message::{header, remove_header, status_of, Request};
use crate::net::upload::{Rest, Upload};
use crate::net::Client;

pub(super) const IDLE: Duration = Duration::from_secs(300);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);
/// Silence after which a request without a length counts as open.
const PAUSE: Duration = Duration::from_secs(1);
const CALL_PAUSE: Duration = Duration::from_millis(100);
pub(super) const SEND_TIMEOUT: Duration = Duration::from_secs(60);

/// Serves a connection until it ends, every request on its own thread.
///
/// With an address, the client went there without saying a name, and only the
/// requests have it.
pub fn serve(
    client: Stream,
    target: Target,
    upstream: Client,
    address: Option<SocketAddr>,
) -> io::Result<()> {
    let server = Arc::new(Server {
        peer: client.tcp().peer_addr().ok(),
        takes_sockets: Notify::new(),
        has_told: Default::default(),
        target,
        upstream,
        address,
    });
    let client = AsyncStream::new(client)?;
    let result: Result<(), h2::Error> = http2::runtime().block_on(async {
        let mut settings = h2::server::Builder::new();
        // Browsers would no longer try HTTP/1.1, so only if the server does.
        let mut takes_sockets = server.is_known_to_take_sockets();
        if takes_sockets {
            settings.enable_connect_protocol();
            server.note_told();
        }
        let mut connection = settings
            .max_concurrent_streams(100)
            .initial_window_size(http2::STREAM_WINDOW)
            .initial_connection_window_size(http2::CONNECTION_WINDOW)
            .max_header_list_size(http2::MAX_HEADERS)
            .handshake(client)
            .await?;
        loop {
            let mut learned = pin!(server.takes_sockets.notified());
            // Whether the server takes WebSockets, or else the next request.
            let event = poll_fn(|cx| {
                if !takes_sockets && learned.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(None);
                }
                connection.poll_accept(cx).map(Some)
            });
            let next = match tokio::time::timeout(IDLE, event).await {
                Ok(Some(next)) => next,
                Ok(None) => {
                    // Fails while the client has not confirmed the settings
                    // before. The next answer brings us here again.
                    takes_sockets = connection.enable_connect_protocol().is_ok();
                    if takes_sockets {
                        // Goes out before what the requests send from now on.
                        server.note_told();
                    }
                    continue;
                }
                Err(_) => {
                    // Every running request holds a reference.
                    if Arc::strong_count(&server) == 1 {
                        connection.graceful_shutdown();
                    }
                    continue;
                }
            };
            let Some(next) = next else { return Ok(()) };
            let (request, response) = next?;
            let server = server.clone();
            std::thread::spawn(move || {
                // On errors the stream is reset, and the client knows.
                let _ = serve_request(request, response, &server);
            });
        }
    });
    match result {
        // Clients often leave without a goodbye.
        Err(error) if !error.is_io() => Err(to_io(error)),
        _ => Ok(()),
    }
}

/// What the requests of a connection have in common.
struct Server {
    target: Target,
    upstream: Client,
    peer: Option<SocketAddr>,
    address: Option<SocketAddr>,
    /// Told when it turns out that WebSockets are possible over HTTP/2.
    takes_sockets: Notify,
    /// Whether the client was told as well.
    has_told: (Mutex<bool>, Condvar),
}

impl Server {
    fn is_known_to_take_sockets(&self) -> bool {
        self.upstream.is_known_to_take_sockets(&self.target)
    }

    fn note_told(&self) {
        let told = self.has_told.0.lock();
        *told.unwrap_or_else(PoisonError::into_inner) = true;
        self.has_told.1.notify_all();
    }

    /// Tells the client about WebSockets. A page may open one as soon as it is
    /// there, so its answer waits a moment for this.
    fn tell_about_sockets(&self) {
        let (told, change) = &self.has_told;
        let mut told = told.lock().unwrap_or_else(PoisonError::into_inner);
        for _ in 0..20 {
            if *told {
                return;
            }
            // Not possible before the client has confirmed the settings.
            self.takes_sockets.notify_one();
            let waited = change.wait_timeout(told, Duration::from_millis(5));
            told = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// The server of a request, and how to reach it.
    fn way(&self, head: &str) -> (Client, Target) {
        let (mut target, upstream) = (self.target.clone(), self.upstream.clone());
        let Some(address) = self.address else {
            return (upstream, target);
        };
        handler::name_target(&mut target, head);
        (upstream.at(&target, address), target)
    }
}

fn serve_request(
    request: http::Request<RecvStream>,
    mut response: SendResponse<Bytes>,
    server: &Server,
) -> io::Result<()> {
    let (parts, body) = request.into_parts();
    let head = convert::request_head("HTTP/2", &parts);
    match convert::protocol(&parts) {
        None => {}
        Some("websocket") => {
            let request = Request { head, body: vec![] };
            return serve_socket(request, body, response, server);
        }
        Some(_) => {
            let head = convert::to_response("HTTP/2 501")?;
            return response.send_response(head, true).map(drop).map_err(to_io);
        }
    }
    let (body, upload) = receive(&head, Body::new(body))?;
    let mut client = Http2 {
        response,
        stream: None,
        server,
    };
    let (upstream, target) = server.way(&head);
    let request = Request { head, body };
    handler::forward(&mut client, &upstream, &target, request, upload).map(drop)
}

/// Other requests go on in the same connection meanwhile.
fn serve_socket(
    request: Request,
    body: RecvStream,
    response: SendResponse<Bytes>,
    server: &Server,
) -> io::Result<()> {
    let mut client = Http2 {
        response,
        stream: None,
        server,
    };
    let (upstream, target) = server.way(&request.head);
    let next = handler::forward(&mut client, &upstream, &target, request, None)?;
    let (Next::Upgraded(upgrade), Some(sender)) = (next, client.stream) else {
        return Ok(());
    };
    let line = Line::Part {
        body: Body::new(body),
        sender,
        peer: server.peer,
    };
    match upgrade.websocket {
        Some(entry) => websocket::relay(line, upgrade.server, &entry),
        None => websocket::relay_raw(line, upgrade.server),
    }
}

/// Reads the body. If the client stops in the middle without saying how much
/// will come, it may wait for an answer first. Then the rest is returned as
/// well, to be passed on as it comes.
pub(super) fn receive(
    head: &str,
    mut body: impl StreamBody + Rest,
) -> io::Result<(Vec<u8>, Option<Upload>)> {
    let is_call = handler::is_call(head);
    let patience = match header(head, "content-length") {
        Some(_) => UPLOAD_TIMEOUT,
        None if is_call => CALL_PAUSE,
        None => PAUSE,
    };
    let started = Instant::now();
    let mut data = Vec::new();
    let mut buf = [0; 16 * 1024];
    loop {
        match body.read(&mut buf, patience) {
            Ok(0) => return Ok((data, None)),
            Ok(read) => data.extend_from_slice(&buf[..read]),
            Err(error) if error.kind() == io::ErrorKind::TimedOut && patience < UPLOAD_TIMEOUT => {
                break;
            }
            Err(error) => return Err(error),
        }
        // Some never stop sending, and expect answers all the same.
        if is_call && patience < UPLOAD_TIMEOUT && started.elapsed() > 4 * CALL_PAUSE {
            break;
        }
    }
    let (unread, rest) = body.into_rest();
    data.extend_from_slice(&unread);
    let limit = handler::MAX_CAPTURE.saturating_sub(data.len());
    Ok((data, Some(Upload::new(rest, limit))))
}

struct Http2<'a> {
    server: &'a Server,
    response: SendResponse<Bytes>,
    /// Missing until the head is sent, and when there is no body.
    stream: Option<SendStream<Bytes>>,
}

impl ClientSide for Http2<'_> {
    fn send_head(&mut self, head: &str, framing: Framing) -> io::Result<()> {
        if self.server.is_known_to_take_sockets() {
            self.server.tell_about_sockets();
        }
        let is_empty = framing == Framing::Length(0);
        let head = convert::to_response(head)?;
        let stream = self.response.send_response(head, is_empty).map_err(to_io)?;
        self.stream = (!is_empty).then_some(stream);
        Ok(())
    }

    fn send_data(&mut self, data: &[u8]) -> io::Result<()> {
        match &mut self.stream {
            Some(stream) => http2::send(stream, data, SEND_TIMEOUT),
            None => Ok(()),
        }
    }

    fn accept(&mut self, head: &str, _request: &str) -> io::Result<()> {
        let mut head = head.to_string();
        if status_of(&head) == 101 {
            let lines = head.find("\r\n").map_or("", |end| &head[end..]);
            head = format!("HTTP/2 200{lines}");
            remove_header(&mut head, "Sec-WebSocket-Accept");
        }
        self.send_head(&head, Framing::UntilClose)
    }

    fn finish(&mut self, trailers: Option<http::HeaderMap>) -> io::Result<()> {
        let Some(mut stream) = self.stream.take() else {
            return Ok(());
        };
        match trailers {
            Some(trailers) => stream.send_trailers(trailers),
            None => stream.send_data(Bytes::new(), true),
        }
        .map_err(to_io)
    }

    fn has_left(&mut self) -> bool {
        // Only asked between two steps, when no other waker is needed.
        let mut context = Context::from_waker(Waker::noop());
        match &mut self.stream {
            Some(stream) => stream.poll_reset(&mut context),
            None => self.response.poll_reset(&mut context),
        }
        .is_ready()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::connection::{connect, Offer};
    use crate::net::http2::Connection;
    use std::net::TcpListener;

    // Long, as megabytes are sent here and the computer may be busy.
    const TIMEOUT: Duration = Duration::from_secs(60);

    fn listen() -> (TcpListener, Target) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let target = Target {
            host: "127.0.0.1".into(),
            port,
            is_tls: false,
        };
        (listener, target)
    }

    /// Echoes the body after its request head, and sends trailers. Takes any
    /// number of connections, as a new one is opened when another test
    /// changes the client certificates.
    fn origin() -> Target {
        let (listener, target) = listen();
        std::thread::spawn(move || loop {
            let stream = AsyncStream::new(Stream::Plain(listener.accept().unwrap().0)).unwrap();
            http2::runtime().spawn(async move {
                let mut connection = h2::server::handshake(stream).await.unwrap();
                while let Some(Ok((request, mut response))) = connection.accept().await {
                    tokio::spawn(async move {
                        let (parts, mut body) = request.into_parts();
                        let mut data = convert::request_head("HTTP/2", &parts).into_bytes();
                        while let Some(Ok(part)) = body.data().await {
                            body.flow_control().release_capacity(part.len()).unwrap();
                            data.extend_from_slice(&part);
                        }
                        let head = convert::to_response("HTTP/2 207\r\nx-a: 1\r\nx-a: 2").unwrap();
                        let mut stream = response.send_response(head, false).unwrap();
                        stream.send_data(data.into(), false).unwrap();
                        let mut trailers = http::HeaderMap::new();
                        trailers.insert("grpc-status", "0".parse().unwrap());
                        stream.send_trailers(trailers).unwrap();
                    });
                }
            });
        });
        target
    }

    #[test]
    fn requests_pass_in_parallel_with_bodies_and_trailers() {
        let origin = origin();
        let (listener, proxy) = listen();
        let served = origin.clone();
        std::thread::spawn(move || {
            let client = Stream::Plain(listener.accept().unwrap().0);
            serve(client, served, Client::new(TIMEOUT), None).unwrap();
        });
        let stream = connect(&proxy, TIMEOUT, Offer::Http2).unwrap().into_inner();
        let connection = Connection::open(stream, TIMEOUT).unwrap();
        // More than fits into the windows, so that flow control has to work.
        let threads: Vec<_> = (0..20)
            .map(|i| {
                let (connection, origin) = (connection.clone(), origin.clone());
                std::thread::spawn(move || {
                    let request = Request {
                        head: format!("POST /http2/{i} HTTP/2\r\nHost: a.test\r\nx-b: 1"),
                        body: vec![i as u8; 1_000_000 * (i % 4)],
                    };
                    let (head, mut body) = match connection.send(&origin, &request, TIMEOUT) {
                        Ok(answer) => answer,
                        Err(http2::Failure::Final(e) | http2::Failure::Unused(e)) => panic!("{e}"),
                    };
                    assert_eq!(head, "HTTP/2 207\r\nx-a: 1\r\nx-a: 2");
                    let mut data = Vec::new();
                    let mut buf = [0; 5000];
                    loop {
                        match body.read(&mut buf, TIMEOUT).unwrap() {
                            0 => break,
                            read => data.extend_from_slice(&buf[..read]),
                        }
                    }
                    let mut expected = request.head.into_bytes();
                    expected.extend(request.body);
                    assert!(data == expected, "{i}: {} bytes", data.len());
                    let trailers = body.trailers(TIMEOUT).unwrap().unwrap();
                    assert_eq!(trailers["grpc-status"], "0");
                })
            })
            .collect();
        threads
            .into_iter()
            .for_each(|thread| thread.join().unwrap());

        let mut history = Default::default();
        super::super::history::update_captured_entries(&mut history);
        let entry = history
            .entries
            .iter()
            .find(|e| e.path == "/http2/0")
            .unwrap();
        assert_eq!(
            (entry.status_code, entry.protocol.as_str()),
            (207, "HTTP/2")
        );
        assert!(entry.response_headers.ends_with("\r\ngrpc-status: 0"));
    }

    /// Answers every part at once, and says when a client has left.
    fn talker() -> (Target, std::sync::mpsc::Receiver<&'static str>) {
        let (listener, target) = listen();
        let (left, has_left) = std::sync::mpsc::channel();
        std::thread::spawn(move || loop {
            let stream = AsyncStream::new(Stream::Plain(listener.accept().unwrap().0)).unwrap();
            let left = left.clone();
            http2::runtime().spawn(async move {
                let mut connection = h2::server::handshake(stream).await.unwrap();
                while let Some(Ok((request, mut response))) = connection.accept().await {
                    let left = left.clone();
                    tokio::spawn(async move {
                        let path = request.uri().path().to_string();
                        let mut body = request.into_body();
                        let first = body.data().await.unwrap().unwrap();
                        body.flow_control().release_capacity(first.len()).unwrap();
                        if path == "/silent" {
                            // The end of the body or the client itself.
                            let is_over = loop {
                                match body.data().await {
                                    Some(Ok(part)) if part.is_empty() => {}
                                    next => break next.is_none(),
                                }
                            };
                            let gone = std::future::poll_fn(|cx| response.poll_reset(cx)).await;
                            let reason = gone.map(|reason| reason == h2::Reason::CANCEL);
                            assert!(reason.unwrap_or(true));
                            let _ = left.send(if is_over { "waiting" } else { "sending" });
                            return;
                        }
                        // The head comes with the first answer, as in gRPC.
                        let head = "HTTP/2 200\r\ncontent-type: application/grpc";
                        let head = convert::to_response(head).unwrap();
                        let mut stream = response.send_response(head, false).unwrap();
                        stream.send_data(first, false).unwrap();
                        while let Some(part) = body.data().await {
                            if path == "/enough" {
                                break;
                            }
                            let part = part.unwrap();
                            body.flow_control().release_capacity(part.len()).unwrap();
                            http2::send_all(&mut stream, part).await.unwrap();
                        }
                        let mut trailers = http::HeaderMap::new();
                        trailers.insert("grpc-status", "0".parse().unwrap());
                        stream.send_trailers(trailers).unwrap();
                    });
                }
            });
        });
        (target, has_left)
    }

    type Call = (h2::client::ResponseFuture, SendStream<Bytes>);

    /// A client of a proxy in front of the server.
    fn caller(origin: &Target) -> h2::client::SendRequest<Bytes> {
        let (listener, proxy) = listen();
        let served = origin.clone();
        std::thread::spawn(move || {
            let client = Stream::Plain(listener.accept().unwrap().0);
            let _ = serve(client, served, Client::new(TIMEOUT), None);
        });
        let stream = connect(&proxy, TIMEOUT, Offer::Http2).unwrap().into_inner();
        let stream = AsyncStream::new(stream).unwrap();
        http2::wait(TIMEOUT, async {
            let (sender, connection) = h2::client::handshake(stream).await?;
            tokio::spawn(connection);
            Ok(sender)
        })
        .unwrap()
    }

    fn call(caller: &h2::client::SendRequest<Bytes>, path: &str, kind: &str) -> Call {
        let request = http::Request::post(format!("http://a.test{path}"))
            .header("content-type", kind)
            .body(())
            .unwrap();
        let caller = caller.clone();
        http2::wait(TIMEOUT, async {
            caller.ready().await?.send_request(request, false)
        })
        .unwrap()
    }

    fn captured(path: &str) -> std::sync::Arc<crate::models::HttpEntry> {
        let started = Instant::now();
        loop {
            let mut history = Default::default();
            super::super::history::update_captured_entries(&mut history);
            if let Some(entry) = history.entries.iter().find(|e| e.path == path) {
                return entry.clone();
            }
            assert!(started.elapsed() < TIMEOUT, "{path} is not there");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn both_sides_can_talk_at_the_same_time() {
        let (origin, _) = talker();
        let caller = caller(&origin);
        // The second one says nothing about its body, so it takes longer.
        for (path, kind) in [
            ("/talk", "application/grpc+proto"),
            ("/other", "text/plain"),
        ] {
            let (response, mut sending) = call(&caller, path, kind);
            sending.send_data("one,".into(), false).unwrap();
            let response = http2::wait(TIMEOUT, response).unwrap();
            assert_eq!(response.status(), 200);
            let mut body = Body::new(response.into_body());
            let mut buf = [0; 100];
            let mut hear = |expected: &str| {
                let read = body.read(&mut buf, TIMEOUT).unwrap();
                assert_eq!(std::str::from_utf8(&buf[..read]).unwrap(), expected);
            };
            hear("one,");
            for word in ["two,", "three"] {
                sending.send_data(word.into(), false).unwrap();
                hear(word);
            }
            sending.send_data(Bytes::new(), true).unwrap();
            hear("");
            let trailers = body.trailers(TIMEOUT).unwrap().unwrap();
            assert_eq!(trailers["grpc-status"], "0");
            let entry = captured(path);
            assert_eq!(entry.request_body, b"one,two,three");
            assert_eq!(entry.response_body, b"one,two,three");
            assert!(entry.response_headers.ends_with("\r\ngrpc-status: 0"));
            assert_eq!(entry.error, "");
        }
    }

    #[test]
    fn clients_that_never_pause_are_answered_as_well() {
        let (origin, _) = talker();
        let caller = caller(&origin);
        let (response, mut sending) = call(&caller, "/restless", "application/grpc");
        let (is_answered, answered) = std::sync::mpsc::channel::<()>();
        let sender = std::thread::spawn(move || loop {
            sending.send_data("tick ".into(), false).unwrap();
            match answered.recv_timeout(CALL_PAUSE / 10) {
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                _ => return sending.send_data(Bytes::new(), true).unwrap(),
            }
        });
        let response = http2::wait(TIMEOUT, response).unwrap();
        assert_eq!(response.status(), 200);
        drop(is_answered);
        sender.join().unwrap();
        drop(response);
    }

    #[test]
    fn calls_with_much_data_wait_for_the_slower_side() {
        let (origin, _) = talker();
        let caller = caller(&origin);
        let (response, mut sending) = call(&caller, "/much", "application/grpc");
        let data: Vec<u8> = (0..9_000_000_u32).map(|i| (i / 7) as u8).collect();
        let sent = data.clone();
        let sender = std::thread::spawn(move || {
            for (i, part) in sent.chunks(100_000).enumerate() {
                http2::send(&mut sending, part, TIMEOUT).unwrap();
                if i == 0 {
                    std::thread::sleep(3 * CALL_PAUSE);
                }
            }
            sending.send_data(Bytes::new(), true).unwrap();
        });
        let mut body = Body::new(http2::wait(TIMEOUT, response).unwrap().into_body());
        let mut heard = Vec::new();
        let mut buf = [0; 50_000];
        loop {
            match body.read(&mut buf, TIMEOUT).unwrap() {
                0 => break,
                read => heard.extend_from_slice(&buf[..read]),
            }
        }
        sender.join().unwrap();
        assert!(heard == data, "{} bytes", heard.len());
        let entry = captured("/much");
        assert_eq!(entry.request_body.len(), handler::MAX_CAPTURE);
        assert!(data.starts_with(&entry.request_body));
    }

    #[test]
    fn servers_can_end_a_call_early() {
        let (origin, _) = talker();
        let caller = caller(&origin);
        let (response, mut sending) = call(&caller, "/enough", "application/grpc");
        sending.send_data("one".into(), false).unwrap();
        let mut body = Body::new(http2::wait(TIMEOUT, response).unwrap().into_body());
        let mut buf = [0; 100];
        assert_eq!(body.read(&mut buf, TIMEOUT).unwrap(), 3);
        sending.send_data("two".into(), false).unwrap();
        assert_eq!(body.read(&mut buf, TIMEOUT).unwrap(), 0);
        assert!(body.trailers(TIMEOUT).unwrap().is_some());
        // The client never says that it is done.
        assert_eq!(captured("/enough").status_code, 200);
    }

    #[test]
    fn servers_hear_when_a_client_leaves() {
        let (origin, has_left) = talker();
        let caller = caller(&origin);
        for (is_done, state) in [(false, "sending"), (true, "waiting")] {
            let (response, mut sending) = call(&caller, "/silent", "application/grpc");
            sending.send_data("hello".into(), false).unwrap();
            // Longer than the pause, so that the call is on its way.
            std::thread::sleep(3 * CALL_PAUSE);
            if is_done {
                sending.send_data(Bytes::new(), true).unwrap();
                std::thread::sleep(CALL_PAUSE);
            }
            sending.send_reset(h2::Reason::CANCEL);
            drop(response);
            assert_eq!(has_left.recv_timeout(TIMEOUT).unwrap(), state);
        }
        assert!(!captured("/silent").error.is_empty());
    }

    #[test]
    fn servers_without_http2_are_reported() {
        let ok = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
        let (target, _requests) = crate::net::client::tests::serve(vec![vec![ok]]);
        let request = Request {
            head: "GET / HTTP/2\r\nHost: a".into(),
            body: vec![],
        };
        assert!(Client::new(TIMEOUT).send(&target, &request).is_err());
    }
}
