use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::body::{BodyState, Framing};
use super::connection::{connect_by, Offer, Stream};
use super::convert;
use super::duplex::Line;
use super::http2::{self, client_left, Failure, StreamBody, GLANCE};
use super::http3;
use super::identity;
use super::message::{
    asks_for_websocket, header_has_token, read_head, status_of, Request, Response,
};
use super::upload::Upload;
use super::upstream::{self, Route};
use crate::models::Target;

/// Sends requests and reuses connections when the server allows it. Clones
/// share the connections. The request line decides about the version.
#[derive(Clone)]
pub struct Client {
    timeout: Duration,
    pool: Arc<Pool>,
    /// Where one of the servers is, if that is known already.
    place: Option<(Target, SocketAddr)>,
}

/// Connections are only used again for the same way to the same server, and
/// with the same client certificates.
type Key = (Target, Route, u64);

#[derive(Default)]
struct Pool {
    idle: Mutex<Vec<(Key, BufReader<Stream>)>>,
    /// Shared, as each connection takes many requests at once.
    http2: Mutex<HashMap<Key, http2::Connection>>,
    http3: Mutex<HashMap<Key, http3::Connection>>,
}

/// A response whose body is still being received.
pub struct Exchange {
    pub head: String,
    body: Body,
    /// Was already looked at, and comes before the rest.
    ahead: io::Cursor<Vec<u8>>,
    read_timeout: Duration,
}

enum Body {
    Http1 {
        state: BodyState,
        connection: Option<BufReader<Stream>>,
        /// Where the connection goes once the body is complete.
        reuse: Option<(Key, Arc<Pool>)>,
        idle_timeout: Duration,
    },
    Stream {
        framing: Framing,
        body: Box<dyn StreamBody>,
    },
    /// A WebSocket inside of an HTTP/2 connection.
    Socket(Option<Line>),
}

impl Client {
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            pool: Arc::default(),
            place: None,
        }
    }

    /// The same client, which finds this server at this address, whatever its
    /// name says. For a client that has already looked it up.
    pub fn at(&self, target: &Target, address: SocketAddr) -> Self {
        Self {
            place: Some((target.clone(), address)),
            ..self.clone()
        }
    }

    fn connect(
        &self,
        route: &Route,
        target: &Target,
        offer: Offer,
    ) -> io::Result<BufReader<Stream>> {
        connect_by(route, target, self.address_of(target), self.timeout, offer)
    }

    fn address_of(&self, target: &Target) -> Option<SocketAddr> {
        let place = self.place.as_ref().filter(|(known, _)| known == target);
        place.map(|(_, address)| *address)
    }

    /// Connects and returns whether the server wants to use HTTP/2. The
    /// connection is kept for the first request.
    pub fn prefers_http2(&self, target: &Target) -> io::Result<bool> {
        let route = upstream::route(target)?;
        let connection = self.connect(&route, target, Offer::Both)?;
        let key = (target.clone(), route, identity::version());
        let is_http2 = connection.get_ref().is_http2();
        if is_http2 {
            let connection = http2::Connection::open(connection.into_inner(), self.timeout)?;
            lock(&self.pool.http2).insert(key, connection);
        } else {
            lock(&self.pool.idle).push((key, connection));
        }
        Ok(is_http2)
    }

    /// Sends a request and waits for the head of the response.
    pub fn start(&self, target: &Target, request: &Request) -> io::Result<Exchange> {
        let result = match request.version() {
            "HTTP/2" | "HTTP/2.0" if asks_for_websocket(&request.head) => {
                self.open_socket(target, request)
            }
            "HTTP/2" | "HTTP/2.0" => self.start_http2(target, request),
            "HTTP/3" => self.start_http3(target, request),
            _ => self.start_http1(target, request),
        };
        result.map_err(|error| explain(target, error))
    }

    /// Sends a request that its client is still sending, which HTTP/1.1 cannot
    /// do. Ends when `has_left` says that nobody waits any more.
    pub fn start_open(
        &self,
        target: &Target,
        request: &Request,
        upload: Upload,
        has_left: &mut dyn FnMut() -> bool,
    ) -> io::Result<Exchange> {
        let mut upload = Some(upload);
        let result = match request.version() {
            "HTTP/2" | "HTTP/2.0" => self.over_http2(target, request, |connection| {
                connection.send_open(target, request, &mut upload, self.timeout, has_left)
            }),
            "HTTP/3" => self.over_http3(target, request, |connection| {
                connection.send_open(target, request, &mut upload, has_left)
            }),
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the client is still sending, and HTTP/1.1 cannot pass that on",
            )),
        };
        result.map_err(|error| explain(target, error))
    }

    fn start_http2(&self, target: &Target, request: &Request) -> io::Result<Exchange> {
        self.over_http2(target, request, |connection| {
            connection.send(target, request, self.timeout)
        })
    }

    fn open_socket(&self, target: &Target, request: &Request) -> io::Result<Exchange> {
        let (head, body, sender) = self.on_http2(target, |connection| {
            if !connection.asks_for_sockets(self.timeout) {
                let text = "the server takes WebSockets only over HTTP/1.1";
                let error = io::Error::new(io::ErrorKind::Unsupported, text);
                return Err(Failure::Final(error));
            }
            connection.open_socket(target, request, self.timeout)
        })?;
        let Some(sender) = sender else {
            return self.streamed(request, head, Box::new(body));
        };
        let peer = None;
        let line = Line::Part { body, sender, peer };
        Ok(Exchange {
            head,
            body: Body::Socket(Some(line)),
            ahead: Default::default(),
            read_timeout: self.timeout,
        })
    }

    /// Whether the server takes WebSockets over HTTP/2.
    pub fn takes_sockets(&self, target: &Target) -> io::Result<bool> {
        let key = (
            target.clone(),
            upstream::route(target)?,
            identity::version(),
        );
        Ok(self.http2_connection(&key)?.asks_for_sockets(self.timeout))
    }

    /// The same, as far as a connection has already said it.
    pub fn is_known_to_take_sockets(&self, target: &Target) -> bool {
        lock(&self.pool.http2)
            .iter()
            .any(|((other, ..), connection)| other == target && connection.takes_sockets())
    }

    fn over_http2(
        &self,
        target: &Target,
        request: &Request,
        send: impl FnMut(&http2::Connection) -> Result<(String, http2::Body), Failure>,
    ) -> io::Result<Exchange> {
        let (head, body) = self.on_http2(target, send)?;
        self.streamed(request, head, Box::new(body))
    }

    /// Does something on the connection, and again on a new one if the
    /// server has not looked at it.
    fn on_http2<T>(
        &self,
        target: &Target,
        mut send: impl FnMut(&http2::Connection) -> Result<T, Failure>,
    ) -> io::Result<T> {
        let mut last_error: Option<io::Error> = None;
        for _ in 0..3 {
            let key = (
                target.clone(),
                upstream::route(target)?,
                identity::version(),
            );
            let connection = self.http2_connection(&key)?;
            match send(&connection) {
                Ok(done) => return Ok(done),
                Err(Failure::Final(error)) => return Err(error),
                // Servers close idle connections.
                Err(Failure::Unused(error)) => {
                    lock(&self.pool.http2).remove(&key);
                    last_error = Some(error);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| io::ErrorKind::ConnectionReset.into()))
    }

    /// The best version to reach a server with, for a client that has used
    /// HTTP/3. That may not get through from here, or not through an upstream
    /// proxy. Nothing is sent before this is known, so nothing is sent twice.
    pub fn version_for(&self, target: &Target) -> &'static str {
        /// Whoever uses HTTP/3 has reached the server already.
        const PATIENCE: Duration = Duration::from_secs(2);
        /// How long to leave a server alone that did not answer.
        const REST: Duration = Duration::from_secs(300);
        static SILENT: Mutex<Vec<(Target, Option<SocketAddr>, Instant)>> = Mutex::new(vec![]);

        // Problems with the proxy are told by whoever sends.
        let Ok(route) = upstream::route(target) else {
            return "HTTP/2";
        };
        let address = self.address_of(target);
        let is_silent = || {
            let mut silent = lock(&SILENT);
            silent.retain(|(.., since)| since.elapsed() < REST);
            silent
                .iter()
                .any(|(other, place, _)| other == target && *place == address)
        };
        if route == Route::Direct && !is_silent() {
            match self.http3_connection(target, PATIENCE) {
                Ok(_) => return "HTTP/3",
                // It speaks HTTP/3, and says no for another reason.
                Err(error) if error.kind() != io::ErrorKind::TimedOut => {}
                Err(_) => lock(&SILENT).push((target.clone(), address, Instant::now())),
            }
        }
        let key = (target.clone(), route, identity::version());
        if lock(&self.pool.http2).contains_key(&key) {
            return "HTTP/2";
        }
        let is_known = lock(&self.pool.idle).iter().any(|(known, _)| *known == key);
        match is_known || matches!(self.prefers_http2(target), Ok(false)) {
            true => "HTTP/1.1",
            false => "HTTP/2",
        }
    }

    fn http3_connection(
        &self,
        target: &Target,
        patience: Duration,
    ) -> io::Result<http3::Connection> {
        let key = (target.clone(), Route::Direct, identity::version());
        // Requests that come at the same time wait for a single connection.
        let mut connections = lock(&self.pool.http3);
        if let Some(connection) = connections.get(&key).filter(|own| own.is_open()) {
            return Ok(connection.clone());
        }
        let connection = http3::Connection::open(target, self.address_of(target), patience)?;
        connections.insert(key, connection.clone());
        Ok(connection)
    }

    fn start_http3(&self, target: &Target, request: &Request) -> io::Result<Exchange> {
        self.over_http3(target, request, |connection| {
            connection.send(target, request, self.timeout)
        })
    }

    fn over_http3(
        &self,
        target: &Target,
        request: &Request,
        mut send: impl FnMut(&http3::Connection) -> Result<(String, http3::Body), Failure>,
    ) -> io::Result<Exchange> {
        if upstream::route(target)? != Route::Direct {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the upstream proxy cannot carry HTTP/3, as it uses UDP",
            ));
        }
        let key = (target.clone(), Route::Direct, identity::version());
        let mut last_error: Option<io::Error> = None;
        for _ in 0..2 {
            let connection = self.http3_connection(target, http3::CONNECT_TIMEOUT)?;
            match send(&connection) {
                Ok((head, body)) => return self.streamed(request, head, Box::new(body)),
                Err(Failure::Final(error)) => return Err(error),
                Err(Failure::Unused(error)) => {
                    lock(&self.pool.http3).remove(&key);
                    last_error = Some(error);
                }
            }
        }
        Err(last_error.unwrap_or_else(|| io::ErrorKind::ConnectionReset.into()))
    }

    fn streamed(
        &self,
        request: &Request,
        head: String,
        body: Box<dyn StreamBody>,
    ) -> io::Result<Exchange> {
        Exchange::streamed(request, head, body, self.timeout)
    }

    fn http2_connection(&self, key: &Key) -> io::Result<http2::Connection> {
        // Requests that come at the same time wait for a single connection.
        let mut connections = lock(&self.pool.http2);
        if let Some(connection) = connections.get(key) {
            return Ok(connection.clone());
        }
        let (target, route, _) = key;
        let stream = self.connect(route, target, Offer::Http2)?.into_inner();
        if target.is_tls && !stream.is_http2() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "the server does not support HTTP/2",
            ));
        }
        let connection = http2::Connection::open(stream, self.timeout)?;
        connections.insert(key.clone(), connection.clone());
        Ok(connection)
    }

    fn start_http1(&self, target: &Target, request: &Request) -> io::Result<Exchange> {
        let route = upstream::route_of_request(target, request)?;
        let bytes = match &route {
            Route::Forward(proxy) => proxy.address_request(target, request),
            _ => request.to_bytes(),
        };
        let key = (target.clone(), route, identity::version());
        let idle = {
            let mut idle = lock(&self.pool.idle);
            let position = idle.iter().rposition(|(k, _)| *k == key);
            position.map(|position| idle.remove(position).1)
        };

        let mut result = None;
        if let Some(mut connection) = idle {
            // The server may have closed the idle connection in the meantime.
            // Without a single response byte it is safe to use a new one.
            match round_trip(&mut connection, &bytes) {
                Ok(Some(head)) => result = Some((connection, head)),
                Ok(None) => {}
                Err(error) if is_disconnect(&error) => {}
                Err(error) => return Err(error),
            }
        }
        let (connection, head) = match result {
            Some(found) => found,
            None => {
                let mut connection = self.connect(&key.1, target, Offer::Http1)?;
                let head = round_trip(&mut connection, &bytes)?.ok_or_else(closed)?;
                (connection, head)
            }
        };

        let framing = Framing::of_response(request.method(), &head)?;
        let reusable = framing != Framing::UntilClose
            && head.starts_with("HTTP/1.1")
            && !header_has_token(&head, "connection", "close")
            && !header_has_token(&request.head, "connection", "close");
        Ok(Exchange {
            head,
            body: Body::Http1 {
                state: BodyState::new(framing),
                connection: Some(connection),
                reuse: reusable.then(|| (key, self.pool.clone())),
                idle_timeout: self.timeout,
            },
            ahead: Default::default(),
            read_timeout: self.timeout,
        })
    }

    pub fn send(&self, target: &Target, request: &Request) -> io::Result<Response> {
        self.start(target, request)?.finish()
    }
}

/// Says what can be done if the server wants a client certificate.
pub fn explain(target: &Target, error: io::Error) -> io::Error {
    let text = error.to_string();
    // The second one is the same in QUIC, which has only numbers.
    let is_refused = ["certificate required", "0x174"]
        .iter()
        .any(|reason| text.contains(reason));
    if is_refused {
        let text = "the server wants a client certificate, which can be added in Settings";
        return io::Error::new(error.kind(), text);
    }
    let is_other = matches!(
        error.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::InvalidInput
    );
    if target.is_tls && !is_other && identity::asked_in_vain(target) {
        let text = format!(
            "{text}. The server asked for a client certificate, which can be added in \
                     Settings"
        );
        return io::Error::new(error.kind(), text);
    }
    error
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The complete response from a stream.
pub fn streamed(
    request: &Request,
    head: String,
    body: http2::Body,
    timeout: Duration,
) -> io::Result<Response> {
    Exchange::streamed(request, head, Box::new(body), timeout)?.finish()
}

/// The complete response from a connection that is not used again.
pub fn finish_http1(
    request: &Request,
    head: String,
    connection: BufReader<Stream>,
    timeout: Duration,
) -> io::Result<Response> {
    let state = BodyState::new(Framing::of_response(request.method(), &head)?);
    let exchange = Exchange {
        head,
        body: Body::Http1 {
            state,
            connection: Some(connection),
            reuse: None,
            idle_timeout: timeout,
        },
        ahead: Default::default(),
        read_timeout: timeout,
    };
    exchange.finish()
}

impl Exchange {
    fn finish(mut self) -> io::Result<Response> {
        let body = self.read_to_end()?;
        if let Some(trailers) = self.trailers()? {
            self.head += &convert::header_lines(&trailers);
        }
        Ok(Response {
            head: std::mem::take(&mut self.head),
            body,
        })
    }

    fn streamed(
        request: &Request,
        head: String,
        body: Box<dyn StreamBody>,
        read_timeout: Duration,
    ) -> io::Result<Self> {
        let framing = match Framing::of_response(request.method(), &head)? {
            _ if body.is_empty() => Framing::Length(0),
            // The length is unknown, but the end is not.
            Framing::UntilClose => Framing::Chunked,
            framing => framing,
        };
        Ok(Self {
            head,
            body: Body::Stream { framing, body },
            ahead: Default::default(),
            read_timeout,
        })
    }
    /// `Chunked` means that the length is not known in advance.
    pub fn framing(&self) -> Framing {
        match &self.body {
            Body::Http1 { state, .. } => state.framing(),
            Body::Stream { framing, .. } => *framing,
            Body::Socket(_) => Framing::Length(0),
        }
    }

    /// Whether both sides may now speak another protocol.
    pub fn is_upgraded(&self) -> bool {
        status_of(&self.head) == 101 || matches!(self.body, Body::Socket(_))
    }

    /// Takes over the connection after the server switched protocols.
    pub fn into_line(mut self) -> Option<Line> {
        match &mut self.body {
            Body::Http1 { connection, .. } => connection.take().map(Line::from),
            Body::Stream { .. } => None,
            Body::Socket(line) => line.take(),
        }
    }

    pub fn set_read_timeout(&mut self, timeout: Duration) {
        self.read_timeout = timeout;
        if let Body::Http1 {
            connection: Some(connection),
            ..
        } = &self.body
        {
            let _ = connection.get_ref().tcp().set_read_timeout(Some(timeout));
        }
    }

    /// Returns zero at the end.
    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.ahead.read(buf)? {
            0 => self.receive(buf),
            read => Ok(read),
        }
    }

    /// The start of the body, up to about `limit` bytes. It is still there
    /// for everybody who reads.
    pub fn look_ahead(&mut self, limit: usize) -> &[u8] {
        let mut buf = [0; 16 * 1024];
        while self.ahead.get_ref().len() < limit {
            match self.receive(&mut buf) {
                Ok(read @ 1..) => self.ahead.get_mut().extend_from_slice(&buf[..read]),
                // Whoever reads next finds out about errors.
                _ => break,
            }
        }
        self.ahead.get_ref()
    }

    fn receive(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.body {
            Body::Http1 {
                state,
                connection: Some(connection),
                ..
            } => state.read(connection, buf),
            Body::Http1 { .. } | Body::Socket(_) => Ok(0),
            Body::Stream { body, .. } => body.read(buf, self.read_timeout),
        }
    }

    /// Like `read`, but ends soon after `has_left` says that the client has.
    pub fn read_for(
        &mut self,
        has_left: &mut dyn FnMut() -> bool,
        buf: &mut [u8],
    ) -> io::Result<usize> {
        let has_rest = self.ahead.position() < self.ahead.get_ref().len() as u64;
        let Body::Stream { body, .. } = &mut self.body else {
            return self.read(buf);
        };
        if has_rest {
            return self.ahead.read(buf);
        }
        let started = Instant::now();
        loop {
            let glance = Instant::now();
            match body.read(buf, GLANCE) {
                // A broken connection has the same error, but at once.
                Err(error)
                    if error.kind() == io::ErrorKind::TimedOut
                        && glance.elapsed() >= GLANCE
                        && started.elapsed() < self.read_timeout =>
                {
                    if has_left() {
                        return Err(client_left());
                    }
                }
                result => return result,
            }
        }
    }

    pub fn read_to_end(&mut self) -> io::Result<Vec<u8>> {
        let mut body = Vec::new();
        let mut buf = [0; 16 * 1024];
        loop {
            match self.read(&mut buf)? {
                0 => return Ok(body),
                read => body.extend_from_slice(&buf[..read]),
            }
        }
    }

    /// Headers that came after the body.
    pub fn trailers(&mut self) -> io::Result<Option<http::HeaderMap>> {
        match &mut self.body {
            Body::Http1 { .. } | Body::Socket(_) => Ok(None),
            Body::Stream { body, .. } => body.trailers(self.read_timeout),
        }
    }
}

impl Drop for Exchange {
    fn drop(&mut self) {
        if let Body::Http1 {
            state,
            connection,
            reuse,
            idle_timeout,
        } = &mut self.body
        {
            if let (true, Some((target, pool)), Some(connection)) =
                (state.is_done(), reuse.take(), connection.take())
            {
                let _ = connection
                    .get_ref()
                    .tcp()
                    .set_read_timeout(Some(*idle_timeout));
                lock(&pool.idle).push((target, connection));
            }
        }
    }
}

fn round_trip(connection: &mut BufReader<Stream>, request: &[u8]) -> io::Result<Option<String>> {
    connection.get_mut().write_all(request)?;
    connection.get_mut().flush()?;
    next_head(connection)
}

/// The head of the response, for which the server may take its time.
pub fn receive_head(connection: &mut BufReader<Stream>) -> io::Result<String> {
    next_head(connection)?.ok_or_else(closed)
}

fn closed() -> io::Error {
    let text = "the server closed the connection";
    io::Error::new(io::ErrorKind::UnexpectedEof, text)
}

fn next_head(connection: &mut BufReader<Stream>) -> io::Result<Option<String>> {
    loop {
        let head = read_head(connection)?;
        // Interim responses such as 100 Continue come before the real one.
        if !head
            .as_deref()
            .is_some_and(|h| matches!(status_of(h), 100 | 102..=199))
        {
            return Ok(head);
        }
    }
}

fn is_disconnect(error: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        error.kind(),
        BrokenPipe | ConnectionReset | ConnectionAborted | UnexpectedEof
    )
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, Read};
    use std::net::TcpListener;
    use std::sync::mpsc::{channel, Receiver};

    /// Answers one connection per entry with the given replies and reports
    /// the raw bytes of every request.
    pub fn serve(connections: Vec<Vec<&'static [u8]>>) -> (Target, Receiver<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            for replies in connections {
                let mut stream = BufReader::new(listener.accept().unwrap().0);
                for reply in replies {
                    let mut raw = Vec::new();
                    while !raw.ends_with(b"\r\n\r\n") {
                        if stream.read_until(b'\n', &mut raw).unwrap() == 0 {
                            return;
                        }
                    }
                    let head = String::from_utf8_lossy(&raw).to_string();
                    if let Framing::Length(length) = Framing::of_request(&head).unwrap() {
                        let mut body = vec![0; length as usize];
                        stream.read_exact(&mut body).unwrap();
                        raw.extend(body);
                    }
                    sender.send(raw).unwrap();
                    stream.get_mut().write_all(reply).unwrap();
                }
            }
        });
        (
            Target {
                host: "127.0.0.1".into(),
                port,
                is_tls: false,
            },
            receiver,
        )
    }

    fn client() -> Client {
        Client::new(Duration::from_secs(5))
    }

    const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

    /// Asks for a certificate, reads the start of the request and leaves.
    fn leaving_server(asks: bool) -> Target {
        use openssl::ssl::{Ssl, SslVerifyMode};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        std::thread::spawn(move || {
            let authority = crate::proxy::cert::Authority::create().unwrap();
            for stream in listener.incoming().flatten() {
                let acceptor = authority.acceptor("127.0.0.1", true).unwrap();
                let mut ssl = Ssl::new(acceptor.context()).unwrap();
                if asks {
                    ssl.set_verify(SslVerifyMode::PEER);
                }
                let _ = ssl.accept(stream).unwrap().read(&mut [0; 1]);
            }
        });
        Target {
            host: "127.0.0.1".into(),
            port,
            is_tls: true,
        }
    }

    #[test]
    fn servers_that_leave_without_a_reason_may_want_a_certificate() {
        for version in ["HTTP/1.1", "HTTP/2"] {
            for asks in [true, false] {
                let target = leaving_server(asks);
                let request = Request {
                    head: format!("GET / {version}\r\nHost: a.test"),
                    body: vec![],
                };
                let client = Client::new(Duration::from_secs(20));
                let error = client.send(&target, &request).err().unwrap().to_string();
                assert_eq!(
                    error.contains("asked for a client certificate"),
                    asks,
                    "{version}: {error}"
                );
            }
        }
    }

    #[test]
    fn request_reaches_the_server_unchanged() {
        let (target, requests) = serve(vec![vec![OK]]);
        let request = Request {
            head: "POST /a?b=c HTTP/1.1\r\nhOST: other.example\r\nX-A: 1\r\nX-A: 2\r\nContent-Length: 3".into(),
            body: vec![0, 255, 10],
        };
        let response = client().send(&target, &request).unwrap();
        assert_eq!((response.status(), response.body), (200, b"ok".to_vec()));
        assert_eq!(requests.recv().unwrap(), request.to_bytes());
    }

    #[test]
    fn connection_is_reused_and_replaced_when_closed() {
        let _stays = crate::net::identity::STAYS
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let (target, _requests) = serve(vec![vec![OK, OK], vec![OK]]);
        let request = Request {
            head: "GET / HTTP/1.1\r\nHost: a".into(),
            body: vec![],
        };
        let client = client();
        for _ in 0..3 {
            assert_eq!(client.send(&target, &request).unwrap().body, b"ok");
        }
    }

    #[test]
    fn duplicate_headers_unknown_status_and_interim_responses() {
        let (target, _requests) = serve(vec![vec![
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 799 Odd\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
        ]]);
        let request = Request {
            head: "GET / HTTP/1.1".into(),
            body: vec![],
        };
        let response = client().send(&target, &request).unwrap();
        assert_eq!(response.status(), 799);
        assert_eq!(response.head.matches("Set-Cookie").count(), 2);
        assert_eq!(response.body, b"abc");
    }

    #[test]
    fn connection_errors_are_reported() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let target = Target {
            host: "127.0.0.1".into(),
            port: port.to_string(),
            is_tls: false,
        };
        assert!(client().send(&target, &Request::default()).is_err());
        let bad = Target {
            host: "a".into(),
            port: "x".into(),
            is_tls: false,
        };
        assert!(client().send(&bad, &Request::default()).is_err());
    }
}
