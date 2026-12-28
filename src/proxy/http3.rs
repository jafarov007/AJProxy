//! Clients that speak HTTP/3 to the proxy, which comes over UDP.
//!
//! Whoever may not or does not want to be read here is turned away at once.
//! Programs then go on over TCP, where everything else has its place.

use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use h3::error::Code;
use quinn::crypto::rustls::QuicServerConfig;
use quinn::{ConnectionError, Endpoint, EndpointConfig, Incoming, VarInt};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;

use super::filters::is_passthrough_domain;
use super::handler::{self, ClientSide};
use super::http2::{receive, IDLE, SEND_TIMEOUT};
use super::{cert, transparent, tunnel};
use crate::models::Target;
use crate::net::body::Framing;
use crate::net::http2::{runtime, wait_for, CONNECTION_WINDOW, MAX_HEADERS, STREAM_WINDOW};
use crate::net::http3::{to_io, Body, FromClient, ToClient};
use crate::net::message::Request;
use crate::net::upstream::{self, Route};
use crate::net::{convert, Client};
use crate::problems;

/// Hosts that only their clients could find. Over TCP, the system says where
/// they wanted to go, but over UDP it does not.
static UNKNOWN: Mutex<Vec<(String, Instant)>> = Mutex::new(vec![]);

fn is_unknown(host: &str) -> bool {
    const REST: Duration = Duration::from_secs(300);
    let mut unknown = UNKNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    unknown.retain(|(_, since)| since.elapsed() < REST);
    unknown.iter().any(|(other, _)| other == host)
}

/// Everybody else has to wait for others to leave, or use TCP.
const MOST_CONNECTIONS: usize = 1000;
const MOST_REQUESTS: u32 = 100;

pub struct Options {
    /// Changed while the listener is running.
    pub decrypt: Arc<AtomicBool>,
    /// Where the clients wanted to go. Without this, the name says it.
    pub place: Option<SocketAddr>,
    /// Turns away what AJProxy sends itself, which would go in circles.
    pub refuses_own: bool,
}

/// Accepts connections until it is dropped.
pub struct Listener {
    /// Missing only while it ends.
    endpoint: Option<Endpoint>,
    address: SocketAddr,
}

impl Listener {
    pub fn start(socket: UdpSocket, options: Options) -> io::Result<Self> {
        let address = socket.local_addr()?;
        // Every connection gets its own, this is only for the start.
        let config = config(Arc::new(Names::new(&options)))?;
        let _context = runtime().enter();
        let endpoint = Endpoint::new(
            EndpointConfig::default(),
            Some(config),
            socket,
            Arc::new(quinn::TokioRuntime),
        )?;
        let own = endpoint.clone();
        runtime().spawn(async move {
            while let Some(incoming) = own.accept().await {
                let is_full = own.open_connections() >= MOST_CONNECTIONS;
                if is_full || !options.decrypt.load(Ordering::Relaxed) {
                    incoming.refuse();
                    continue;
                }
                let peer = incoming.remote_address();
                if options.refuses_own && transparent::is_own_packet(peer) {
                    transparent::tell_about_loop(own.local_addr().unwrap_or(peer));
                    incoming.refuse();
                    continue;
                }
                let names = Arc::new(Names::new(&options));
                tokio::spawn(connect(incoming, names));
            }
        });
        Ok(Self {
            endpoint: Some(endpoint),
            address,
        })
    }
}

impl Drop for Listener {
    /// Returns when the port is free again.
    fn drop(&mut self) {
        if let Some(endpoint) = self.endpoint.take() {
            endpoint.close(VarInt::from_u32(0), b"");
            // Enough to say goodbye. Clients that do not answer would keep the
            // port for seconds, so the library gets other sockets for them. It
            // holds on to the one before, too, so it takes two.
            let _ = wait_for(Duration::from_millis(100), endpoint.wait_idle());
            let _context = runtime().enter();
            for _ in 0..2 {
                let other = UdpSocket::bind((self.address.ip(), 0));
                let _ = other.and_then(|other| endpoint.rebind(other));
            }
        }
        let started = Instant::now();
        while UdpSocket::bind(self.address).is_err() && started.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Finds the certificate for a connection, and keeps what was wanted.
#[derive(Debug)]
struct Names {
    place: Option<SocketAddr>,
    found: Mutex<Found>,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum Found {
    #[default]
    Nothing,
    /// The host, and whether the client has said it.
    Host(String, bool),
    /// This host must not be decrypted.
    LeftAlone,
    /// This one has no address here, as was found out before.
    Unknown,
    Failed(String),
}

impl Names {
    fn new(options: &Options) -> Self {
        Self {
            place: options.place,
            found: Mutex::default(),
        }
    }

    fn found(&self) -> Found {
        let found = self.found.lock().unwrap_or_else(PoisonError::into_inner);
        found.clone()
    }

    fn look(&self, name: Option<&str>) -> (Found, Option<Arc<CertifiedKey>>) {
        let ip = self.place.map(|place| place.ip().to_string());
        let is_left_alone = [ip.as_deref(), name]
            .into_iter()
            .flatten()
            .any(is_passthrough_domain);
        if is_left_alone {
            return (Found::LeftAlone, None);
        }
        let is_named = name.is_some();
        let Some(host) = name.map(str::to_ascii_lowercase).or(ip) else {
            let text = "it did not say which host it wants";
            return (Found::Failed(text.into()), None);
        };
        if self.place.is_none() && is_unknown(&host) {
            return (Found::Unknown, None);
        }
        match cert::authority().and_then(|authority| authority.quic_key(&host)) {
            Ok(key) => (Found::Host(host, is_named), Some(key)),
            Err(error) => (Found::Failed(error.to_string()), None),
        }
    }
}

impl ResolvesServerCert for Names {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let (found, key) = self.look(hello.server_name());
        *self.found.lock().unwrap_or_else(PoisonError::into_inner) = found;
        key
    }
}

fn config(names: Arc<Names>) -> io::Result<quinn::ServerConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    // Data that comes before the handshake is over could be repeated by
    // others, and is not accepted.
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(to_io)?
        .with_no_client_auth()
        .with_cert_resolver(names);
    config.alpn_protocols = vec![b"h3".to_vec()];
    let config = QuicServerConfig::try_from(config).map_err(to_io)?;
    let mut config = quinn::ServerConfig::with_crypto(Arc::new(config));
    let mut transport = quinn::TransportConfig::default();
    transport
        .max_concurrent_bidi_streams(MOST_REQUESTS.into())
        .stream_receive_window(STREAM_WINDOW.into())
        .receive_window(CONNECTION_WINDOW.into())
        .datagram_receive_buffer_size(None)
        // Event streams can stay silent for a long time.
        .keep_alive_interval(Some(Duration::from_secs(10)));
    config.transport_config(Arc::new(transport));
    Ok(config)
}

/// Serves a connection until it ends.
async fn connect(incoming: Incoming, names: Arc<Names>) {
    let accepted = match config(names.clone()) {
        Ok(config) => incoming.accept_with(Arc::new(config)),
        Err(error) => return problems::tell("HTTP/3 is not possible", error),
    };
    let result = match accepted {
        Ok(connecting) => connecting.await,
        Err(error) => Err(error),
    };
    let (host, is_named, quic) = match (names.found(), result) {
        (Found::Host(host, is_named), Ok(quic)) => (host, is_named, quic),
        (found, result) => return tell_about_end(&found, result.err()),
    };
    let target = Target {
        host: match host.contains(':') {
            true => format!("[{host}]"),
            false => host,
        },
        port: names.place.map_or(443, |place| place.port()).to_string(),
        is_tls: true,
    };
    if names.place.is_none() && !can_be_found(&target).await {
        let host = target.host.clone();
        problems::note(&format!(
            "HTTP/3 to {host} was turned away, as this computer does not know its address. The program may go on with HTTP/2"
        ));
        let mut unknown = UNKNOWN.lock().unwrap_or_else(PoisonError::into_inner);
        unknown.push((host, Instant::now()));
        drop(unknown);
        // Asks for another version. Whoever tries again gets no connection.
        let code = Code::H3_VERSION_FALLBACK.value() as u32;
        return quic.close(VarInt::from_u32(code), b"");
    }
    if !is_named {
        problems::note(&format!(
            "A program did not say which host it wants at {}, so the address is shown",
            target.host_and_port()
        ));
    }
    let server = Arc::new(Server {
        upstream: tunnel::client_for(&target, names.place),
        address: names.place,
        target,
    });
    if let Err(error) = serve(quic, &server).await {
        problems::note(&format!(
            "HTTP/3 connection to {}: {error}",
            server.target.host
        ));
    }
}

async fn can_be_found(target: &Target) -> bool {
    // An upstream proxy looks up names itself.
    if !matches!(upstream::route(target), Ok(Route::Direct)) {
        return true;
    }
    let found = tokio::net::lookup_host(target.host_and_port()).await;
    found.is_ok_and(|mut addresses| addresses.next().is_some())
}

/// Says why there is no connection, unless that was on purpose.
fn tell_about_end(found: &Found, error: Option<ConnectionError>) {
    match (found, error) {
        (Found::Failed(reason), _) => {
            problems::note(&format!("A program could not use HTTP/3: {reason}"));
        }
        (Found::Host(host, _), Some(error)) if is_refusal(&error) => {
            // Not a problem yet. Browsers do this with every certificate that
            // was added to the system, and nothing is lost over TCP.
            problems::note(&format!(
                "A program refused the certificate of AJProxy for {host} over HTTP/3, and may go on with HTTP/2: {error}"
            ));
        }
        (Found::Host(host, _), Some(error)) => {
            problems::note(&format!("No HTTP/3 connection for {host}: {error}"));
        }
        _ => {}
    }
}

/// Whether the client did not like the certificate, by the alerts of TLS.
fn is_refusal(error: &ConnectionError) -> bool {
    let ConnectionError::ConnectionClosed(close) = error else {
        return false;
    };
    // Bad, unsupported, revoked, expired, unknown, and from an unknown CA.
    (0x12A..=0x12E).contains(&u64::from(close.error_code)) || u64::from(close.error_code) == 0x130
}

/// What the requests of a connection have in common.
struct Server {
    target: Target,
    upstream: Client,
    address: Option<SocketAddr>,
}

impl Server {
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

/// Every request gets its own thread.
async fn serve(quic: quinn::Connection, server: &Arc<Server>) -> io::Result<()> {
    let mut connection = h3::server::builder()
        .max_field_section_size(MAX_HEADERS.into())
        .build::<_, Bytes>(h3_quinn::Connection::new(quic))
        .await
        .map_err(to_io)?;
    loop {
        let next = match tokio::time::timeout(IDLE, connection.accept()).await {
            Ok(Ok(Some(next))) => next,
            Ok(Ok(None)) => return Ok(()),
            Ok(Err(error @ h3::error::ConnectionError::Local { .. })) => return Err(to_io(error)),
            // Clients can leave at any time.
            Ok(Err(_)) => return Ok(()),
            // Every running request holds a reference, and this is one.
            Err(_) if Arc::strong_count(server) == 1 => return Ok(()),
            Err(_) => continue,
        };
        let server = server.clone();
        tokio::spawn(async move {
            // Its head may still be on the way, others go on meanwhile.
            let Ok(Ok((request, stream))) =
                tokio::time::timeout(SEND_TIMEOUT, next.resolve_request()).await
            else {
                return;
            };
            let (client, body) = stream.split();
            std::thread::spawn(move || {
                let mut client = Http3 {
                    stream: Some(client),
                    has_head: false,
                };
                // On errors the stream is reset, and the client knows.
                let _ = serve_request(request, body, &mut client, &server);
            });
        });
    }
}

fn serve_request(
    request: http::Request<()>,
    body: FromClient,
    client: &mut Http3,
    server: &Server,
) -> io::Result<()> {
    let (parts, ()) = request.into_parts();
    // Nobody was told that tunnels are possible.
    if parts.method == http::Method::CONNECT {
        return client.send_head("HTTP/3 501", Framing::Length(0));
    }
    let head = convert::request_head("HTTP/3", &parts);
    let (body, upload) = receive(&head, Body::new(body))?;
    let (upstream, target) = server.way(&head);
    let request = Request { head, body };
    handler::forward(client, &upstream, &target, request, upload).map(drop)
}

struct Http3 {
    /// Missing after the end.
    stream: Option<ToClient>,
    has_head: bool,
}

impl Http3 {
    fn stream(&mut self) -> io::Result<&mut ToClient> {
        self.stream.as_mut().ok_or(io::ErrorKind::BrokenPipe.into())
    }
}

impl ClientSide for Http3 {
    fn send_head(&mut self, head: &str, framing: Framing) -> io::Result<()> {
        let head = convert::to_response(head)?;
        let stream = self.stream()?;
        wait_for(SEND_TIMEOUT, stream.send_response(head))?.map_err(to_io)?;
        self.has_head = true;
        match framing {
            Framing::Length(0) => self.finish(None),
            _ => Ok(()),
        }
    }

    fn send_data(&mut self, data: &[u8]) -> io::Result<()> {
        // The end came with the head, when there is no body.
        let Some(stream) = &mut self.stream else {
            return Ok(());
        };
        let data = Bytes::copy_from_slice(data);
        wait_for(SEND_TIMEOUT, stream.send_data(data))?.map_err(to_io)
    }

    fn finish(&mut self, trailers: Option<http::HeaderMap>) -> io::Result<()> {
        let Some(stream) = &mut self.stream else {
            return Ok(());
        };
        let sent = wait_for(SEND_TIMEOUT, async {
            if let Some(trailers) = trailers {
                stream.send_trailers(trailers).await?;
            }
            stream.finish().await
        });
        sent?.map_err(to_io)?;
        self.stream = None;
        Ok(())
    }

    fn accept(&mut self, _head: &str, _request: &str) -> io::Result<()> {
        // Clients open WebSockets in other connections, as nobody told them
        // that it is possible here.
        Err(io::ErrorKind::Unsupported.into())
    }

    fn has_left(&mut self) -> bool {
        // Only somebody who writes is told, and an empty piece is allowed.
        let has_head = self.has_head;
        match &mut self.stream {
            Some(stream) if has_head => !matches!(
                wait_for(SEND_TIMEOUT, stream.send_data(Bytes::new())),
                Ok(Ok(()))
            ),
            Some(_) => false,
            None => true,
        }
    }
}

impl Drop for Http3 {
    fn drop(&mut self) {
        // Without this, a part would look like the whole response.
        if let Some(stream) = &mut self.stream {
            stream.stop_stream(Code::H3_INTERNAL_ERROR);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::net::http3::tests::{origin, LEFT};
    use crate::testing::Site;
    use h3_quinn::{BidiStream, OpenStreams};

    const TIMEOUT: Duration = Duration::from_secs(30);

    /// Takes the place of a server.
    pub fn engine_for(server: &Target) -> (Listener, SocketAddr) {
        let address = SocketAddr::from(([127, 0, 0, 1], server.port.parse().unwrap()));
        engine(Some(address), true)
    }

    pub fn engine(place: Option<SocketAddr>, decrypt: bool) -> (Listener, SocketAddr) {
        let options = Options {
            decrypt: Arc::new(AtomicBool::new(decrypt)),
            place,
            // The clients here are in the same process.
            refuses_own: false,
        };
        let listener = Listener::start(UdpSocket::bind("127.0.0.1:0").unwrap(), options).unwrap();
        let address = listener.address;
        (listener, address)
    }

    pub fn shop() -> Target {
        Target {
            host: "shop.test".into(),
            port: "443".into(),
            is_tls: true,
        }
    }

    fn get(path: &str) -> Request {
        Request {
            head: format!("GET {path} HTTP/3\r\nHost: shop.test"),
            body: vec![],
        }
    }

    #[test]
    fn requests_and_answers_pass_unchanged() {
        let server = origin();
        let (_listener, address) = engine_for(&server);
        let client = Client::new(TIMEOUT).at(&shop(), address);
        std::thread::scope(|scope| {
            for i in 0..24 {
                let client = &client;
                scope.spawn(move || {
                    let request = Request {
                        head: format!("POST /{i}?a HTTP/3\r\nHost: shop.test\r\nx-b: 1"),
                        body: vec![i as u8; 1_500_000 * (i % 3)],
                    };
                    let response = client.send(&shop(), &request).unwrap();
                    assert_eq!(response.head, "HTTP/3 207\r\nx-a: 1\r\nx-end: 1");
                    let text = String::from_utf8_lossy(&response.body[..40]).to_lowercase();
                    let expected = format!("post /{i}?a http/3\r\nhost: shop.");
                    assert!(text.starts_with(&expected), "{text}");
                    assert!(response.body.ends_with(&request.body));
                });
            }
        });
    }

    #[test]
    fn servers_without_http3_are_reached_over_tcp() {
        for site in [Site::http2(), Site::https()] {
            let _silent = UdpSocket::bind(("127.0.0.1", site.port)).unwrap();
            let (_listener, address) = engine_for(&Target::from_url(&site.url("/")).unwrap());
            let client = Client::new(TIMEOUT).at(&shop(), address);
            let response = client.send(&shop(), &get("/json")).unwrap();
            assert!(response.head.starts_with("HTTP/3 200"));
            assert!(response.body.starts_with(b"{\"id\""));
            let request = Request {
                head: "POST /echo/a HTTP/3\r\nHost: shop.test\r\nContent-Length: 5".into(),
                body: b"money".to_vec(),
            };
            let response = client.send(&shop(), &request).unwrap();
            assert!(response.body.ends_with(b"\r\n\r\nmoney"));
            assert_eq!(site.received().len(), 2, "each is sent once");
        }
    }

    #[test]
    fn a_silent_server_can_go_on() {
        // Meanwhile the client is asked whether it is still there.
        let (_listener, address) = engine_for(&origin());
        let client = Client::new(TIMEOUT).at(&shop(), address);
        for path in ["/special/pause", "/special/pieces"] {
            let response = client.send(&shop(), &get(path)).unwrap();
            assert_eq!(String::from_utf8_lossy(&response.body), "onetwo");
        }
    }

    #[test]
    fn a_part_does_not_look_like_the_whole() {
        let (_listener, address) = engine_for(&origin());
        let client = Client::new(TIMEOUT).at(&shop(), address);
        assert!(client.send(&shop(), &get("/special/broken")).is_err());
        // The others in this connection are fine.
        assert!(client.send(&shop(), &get("/a")).is_ok());
    }

    #[test]
    fn servers_notice_that_a_client_has_left() {
        let (_listener, address) = engine_for(&origin());
        let client = Client::new(TIMEOUT).at(&shop(), address);
        let mut exchange = client.start(&shop(), &get("/special/endless")).unwrap();
        let mut buf = [0; 5];
        assert_eq!(exchange.read(&mut buf).unwrap(), 5);
        assert_eq!(&buf, b"begin");
        assert_eq!(LEFT.load(Ordering::SeqCst), 0);
        drop(exchange);
        let started = Instant::now();
        while LEFT.load(Ordering::SeqCst) == 0 {
            assert!(started.elapsed() < TIMEOUT, "the server still sends");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    type Client3 = h3::client::SendRequest<OpenStreams, Bytes>;
    type Call = h3::client::RequestStream<BidiStream<Bytes>, Bytes>;

    /// Like a program for gRPC: the next message depends on the answer.
    async fn talk(mut client: Client3) -> http::HeaderMap {
        use bytes::Buf;
        let request = http::Request::post("https://shop.test/special/talk")
            .header("content-type", "application/grpc")
            .body(())
            .unwrap();
        let mut call: Call = client.send_request(request).await.unwrap();
        for i in 0..3 {
            call.send_data(Bytes::new()).await.unwrap();
            call.send_data(format!("word {i}").into()).await.unwrap();
            if i == 0 {
                let head = call.recv_response().await.unwrap();
                assert_eq!(head.status(), 200);
            }
            let mut said = vec![];
            while said.len() < 12 {
                // Nothing at an empty piece, too.
                let Some(mut part) = call.recv_data().await.unwrap() else {
                    continue;
                };
                said.extend_from_slice(&part.copy_to_bytes(part.remaining()));
            }
            assert_eq!(said, format!("heard word {i}").as_bytes());
        }
        let mut trailers = http::HeaderMap::new();
        trailers.insert("x-sum", "3".parse().unwrap());
        call.send_trailers(trailers).await.unwrap();
        call.finish().await.unwrap();
        while call.recv_data().await.unwrap().is_some() {}
        call.recv_trailers().await.unwrap().unwrap()
    }

    #[test]
    fn both_sides_can_talk_at_the_same_time() {
        let (_listener, address) = engine_for(&origin());
        let connection =
            crate::net::http3::Connection::open(&shop(), Some(address), TIMEOUT).unwrap();
        let trailers = wait_for(TIMEOUT, talk(connection.sender())).unwrap();
        assert_eq!(trailers["grpc-status"], "0");
        assert_eq!(trailers["x-sum"], "3");
    }

    #[test]
    fn whoever_is_turned_away_knows_it_at_once() {
        let started = Instant::now();
        // Encrypted traffic is to stay encrypted.
        let (_first, address) = engine(Some(([127, 0, 0, 1], 9).into()), false);
        let client = Client::new(TIMEOUT).at(&shop(), address);
        assert!(client.send(&shop(), &get("/")).is_err());
        // Without a name, nobody knows where it wants to go.
        let (_second, address) = engine(None, true);
        let nameless = Target {
            host: "127.0.0.1".into(),
            port: address.port().to_string(),
            is_tls: true,
        };
        assert!(Client::new(TIMEOUT).send(&nameless, &get("/")).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    /// The first packet of a real client, which nobody hears of again.
    fn half_a_start() -> Vec<u8> {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(TIMEOUT)).unwrap();
        let address = server.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let patience = Duration::from_millis(100);
            crate::net::http3::Connection::open(&shop(), Some(address), patience).is_ok()
        });
        let mut packet = vec![0; 2000];
        let length = server.recv(&mut packet).unwrap();
        packet.truncate(length);
        assert!(!client.join().unwrap());
        packet
    }

    #[test]
    fn the_port_is_free_after_the_end() {
        let server = origin();
        let (listener, address) = engine_for(&server);
        let client = Client::new(TIMEOUT).at(&shop(), address);
        client.send(&shop(), &get("/")).unwrap();
        // One that is gone in the middle of the handshake.
        let gone = UdpSocket::bind("127.0.0.1:0").unwrap();
        gone.send_to(&half_a_start(), address).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        drop(gone);
        let started = Instant::now();
        drop(listener);
        UdpSocket::bind(address).unwrap();
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(client.send(&shop(), &get("/")).is_err());
    }

    #[test]
    fn nonsense_does_no_harm() {
        let (_listener, address) = engine_for(&origin());
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut packet = [0; 1300];
        for i in 0..3000 {
            openssl::rand::rand_bytes(&mut packet).unwrap();
            // Half of them look like the start of a connection.
            if i % 2 == 0 {
                packet[..6].copy_from_slice(&[0xC3, 0, 0, 0, 1, 8]);
            }
            let _ = socket.send_to(&packet[..i % 1300], address);
        }
        let client = Client::new(TIMEOUT).at(&shop(), address);
        assert!(client.send(&shop(), &get("/after")).is_ok());
    }
}
