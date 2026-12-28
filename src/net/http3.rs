//! HTTP/3 connections to servers, which use QUIC over UDP.

use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::{Buf, Bytes};
use h3::client::{RequestStream, SendRequest};
use h3::error::{Code, StreamError};
use h3_quinn::{OpenStreams, RecvStream, SendStream};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};

use super::connection::addresses;
use super::convert;
use super::http2::{client_left, runtime, wait_for, Failure, StreamBody, GLANCE};
use super::identity;
use super::message::Request;
use super::upload::{Incoming, Outgoing, Rest, Upload};
use crate::models::Target;

/// Servers without HTTP/3 do not answer at all, so do not wait too long.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

/// The two directions of a request, seen from here.
pub type ToServer = RequestStream<SendStream<Bytes>, Bytes>;
pub type FromServer = RequestStream<RecvStream, Bytes>;
pub type ToClient = h3::server::RequestStream<SendStream<Bytes>, Bytes>;
pub type FromClient = h3::server::RequestStream<RecvStream, Bytes>;

#[derive(Clone)]
pub struct Connection {
    quic: quinn::Connection,
    sender: SendRequest<OpenStreams, Bytes>,
}

pub fn to_io(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

impl Connection {
    /// With an address, the name is not looked up.
    pub fn open(
        target: &Target,
        address: Option<SocketAddr>,
        timeout: Duration,
    ) -> io::Result<Self> {
        if !target.is_tls {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "HTTP/3 is only possible with HTTPS",
            ));
        }
        let mut last_error = io::Error::new(io::ErrorKind::NotFound, "the host has no address");
        let found: Vec<_> = match address {
            Some(address) => vec![address],
            None => addresses(target)?.collect(),
        };
        for address in found {
            match wait_for(timeout, connect(address, target)) {
                Ok(Ok(connection)) => return Ok(connection),
                Ok(Err(error)) => last_error = error,
                Err(_) => {
                    last_error = io::Error::new(
                        io::ErrorKind::TimedOut,
                        "no answer over UDP, the server probably does not support HTTP/3",
                    )
                }
            }
        }
        Err(last_error)
    }

    #[cfg(test)]
    pub fn sender(&self) -> SendRequest<OpenStreams, Bytes> {
        self.sender.clone()
    }

    /// Whether new requests can still use the connection.
    pub fn is_open(&self) -> bool {
        self.quic.close_reason().is_none()
    }

    /// Sends a request and waits for the head of the response.
    pub fn send(
        &self,
        target: &Target,
        request: &Request,
        timeout: Duration,
    ) -> Result<(String, Body), Failure> {
        let message = convert::to_request(target, request).map_err(Failure::Final)?;
        let data = Bytes::copy_from_slice(&request.body);
        let mut sender = self.sender.clone();
        let result = wait_for(timeout, async move {
            let stream = sender.send_request(message).await;
            let (mut upload, mut download) = stream.map_err(|e| Failure::Unused(to_io(e)))?.split();
            // On its own, as a server may answer before it has read everything.
            tokio::spawn(async move {
                if !data.is_empty() && upload.send_data(data).await.is_err() {
                    // A refused upload still has a response that says why.
                    return;
                }
                let _ = upload.finish().await;
            });
            let response = download.recv_response().await;
            let (parts, ()) = response.map_err(failure)?.into_parts();
            let head = convert::response_head("HTTP/3", &parts);
            Ok((head, Body::new(download)))
        });
        result.unwrap_or_else(|error| Err(Failure::Final(error)))
    }

    /// Sends a request whose client is not done with it, and waits for the
    /// head of the response as long as the client does. Takes the upload
    /// once nothing can be tried again.
    pub fn send_open(
        &self,
        target: &Target,
        request: &Request,
        upload: &mut Option<Upload>,
        has_left: &mut dyn FnMut() -> bool,
    ) -> Result<(String, Body), Failure> {
        let message = convert::to_request(target, request).map_err(Failure::Final)?;
        let mut sender = self.sender.clone();
        let stream = wait_for(CONNECT_TIMEOUT, sender.send_request(message));
        let stream = stream.map_err(Failure::Final)?;
        let (server, mut download) = stream.map_err(|e| Failure::Unused(to_io(e)))?.split();
        if let Some(upload) = upload.take() {
            let first = Bytes::copy_from_slice(&request.body);
            runtime().spawn(upload.pass_on(first, Outgoing::Http3(Box::new(server))));
        }
        let mut response = Box::pin(async move {
            let response = download.recv_response().await;
            response.map(|response| (response, download))
        });
        let (response, download) = loop {
            match wait_for(GLANCE, &mut response) {
                Ok(result) => break result.map_err(|e| Failure::Final(to_io(e)))?,
                Err(_) if has_left() => return Err(Failure::Final(client_left())),
                Err(_) => {}
            }
        };
        let (parts, ()) = response.into_parts();
        Ok((
            convert::response_head("HTTP/3", &parts),
            Body::new(download),
        ))
    }
}

/// Whether the server says that it has not looked at the request.
fn failure(error: StreamError) -> Failure {
    match error {
        StreamError::RemoteTerminate {
            code: Code::H3_REQUEST_REJECTED,
            ..
        } => Failure::Unused(to_io(error)),
        error => Failure::Final(to_io(error)),
    }
}

/// All connections share a socket for each kind of address. One for each would
/// need megabytes, which the system hardly gets back.
fn endpoint(to: SocketAddr, is_new: bool) -> io::Result<quinn::Endpoint> {
    static SHARED: Mutex<[Option<quinn::Endpoint>; 2]> = Mutex::new([None, None]);
    let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
    let (place, own) = match to {
        SocketAddr::V4(_) => (&mut shared[0], (Ipv4Addr::UNSPECIFIED, 0).into()),
        SocketAddr::V6(_) => (&mut shared[1], (Ipv6Addr::UNSPECIFIED, 0).into()),
    };
    match place {
        Some(endpoint) if !is_new => Ok(endpoint.clone()),
        _ => Ok(place.insert(quinn::Endpoint::client(own)?).clone()),
    }
}

async fn connect(address: SocketAddr, target: &Target) -> io::Result<Connection> {
    let config = tls_config(target)?;
    let begin = |endpoint: quinn::Endpoint| {
        endpoint.connect_with(config.clone(), address, target.host_name())
    };
    let connecting = match begin(endpoint(address, false)?) {
        // Its socket failed, for example while the network changed.
        Err(quinn::ConnectError::EndpointStopping) => begin(endpoint(address, true)?),
        result => result,
    };
    let quic = connecting.map_err(to_io)?.await.map_err(to_io)?;
    let (mut driver, sender) = h3::client::new(h3_quinn::Connection::new(quic.clone()))
        .await
        .map_err(to_io)?;
    runtime().spawn(async move { std::future::poll_fn(|cx| driver.poll_close(cx)).await });
    Ok(Connection { quic, sender })
}

fn tls_config(target: &Target) -> io::Result<quinn::ClientConfig> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(to_io)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAll(provider)));
    let mut config = match identity::of(target)? {
        None => config.with_no_client_auth(),
        Some(identity) => {
            let certs = std::iter::once(&identity.cert).chain(&identity.chain);
            let certs: Result<Vec<_>, _> = certs
                .map(|cert| cert.to_der().map(CertificateDer::from))
                .collect();
            let key = PrivatePkcs8KeyDer::from(identity.key.private_key_to_pkcs8()?);
            config
                .with_client_auth_cert(certs?, key.into())
                .map_err(to_io)?
        }
    };
    config.alpn_protocols = vec![b"h3".to_vec()];
    let config = quinn::crypto::rustls::QuicClientConfig::try_from(config).map_err(to_io)?;
    let mut config = quinn::ClientConfig::new(Arc::new(config));
    let mut transport = quinn::TransportConfig::default();
    // Event streams can stay silent for a long time.
    transport.keep_alive_interval(Some(Duration::from_secs(10)));
    config.transport_config(Arc::new(transport));
    Ok(config)
}

/// Accepts all certificates, as for the other versions, because test systems
/// often use self-signed ones.
#[derive(Debug)]
struct AcceptAll(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AcceptAll {
    fn verify_server_cert(
        &self,
        _certificate: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _certificate: &CertificateDer<'_>,
        _signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// What arrives of a body.
pub trait Pieces {
    /// Nothing at the end.
    fn piece(&mut self) -> impl Future<Output = io::Result<Option<Bytes>>> + Send;
}

/// The body of a message that is being received.
pub struct Body<S = FromServer> {
    stream: S,
    current: Bytes,
}

impl<S> Body<S> {
    pub fn new(stream: S) -> Self {
        Self {
            stream,
            current: Bytes::new(),
        }
    }
}

impl Rest for Body<FromClient> {
    fn into_rest(self) -> (Bytes, Incoming) {
        (self.current, Incoming::Http3(Box::new(self.stream)))
    }
}

/// The most empty pieces in a row. Nobody has a reason to send that many.
const MOST_EMPTY: usize = 1000;

/// The library has a type for each side, which do the same.
macro_rules! stream_body {
    ($side:ty) => {
        impl Pieces for $side {
            async fn piece(&mut self) -> io::Result<Option<Bytes>> {
                // Empty pieces are allowed, but the library reports them like the
                // end. Only the end stays the same however often one asks.
                for _ in 0..MOST_EMPTY {
                    if let Some(mut data) = self.recv_data().await.map_err(to_io)? {
                        return Ok(Some(data.copy_to_bytes(data.remaining())));
                    }
                }
                Ok(None)
            }
        }

        impl StreamBody for Body<$side> {
            fn is_empty(&self) -> bool {
                // Only known after trying to read.
                false
            }

            fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
                while self.current.is_empty() {
                    let next = wait_for(timeout, self.stream.piece())??;
                    let Some(data) = next else { return Ok(0) };
                    self.current = data;
                }
                let read = buf.len().min(self.current.len());
                self.current.copy_to_slice(&mut buf[..read]);
                Ok(read)
            }

            fn trailers(&mut self, timeout: Duration) -> io::Result<Option<http::HeaderMap>> {
                wait_for(timeout, self.stream.recv_trailers())?.map_err(to_io)
            }
        }
    };
}

stream_body!(FromServer);
stream_body!(FromClient);

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::net::Client;

    const TIMEOUT: Duration = Duration::from_secs(5);

    /// Echoes the body after its request head, and sends trailers.
    pub fn origin() -> Target {
        origin_for(None, (Ipv4Addr::LOCALHOST, 0).into())
    }

    /// The same at an address of one's own.
    #[cfg(target_os = "linux")]
    pub fn origin_at(own: SocketAddr) {
        origin_for(None, own);
    }

    /// How many clients have left a page that never ends.
    pub static LEFT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    async fn special(
        path: &str,
        mut stream: h3::server::RequestStream<h3_quinn::BidiStream<Bytes>, Bytes>,
    ) {
        let head = convert::to_response("HTTP/3 200\r\ncontent-type: text/plain").unwrap();
        stream.send_response(head).await.unwrap();
        match path {
            "/special/endless" => {
                stream.send_data("begin".into()).await.unwrap();
                // Silent, so only an empty piece shows whether somebody is there.
                while stream.send_data(Bytes::new()).await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                LEFT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            // Empty ones are allowed, and say nothing.
            "/special/pieces" => {
                for piece in ["", "one", "", "", "two", ""] {
                    stream.send_data(piece.into()).await.unwrap();
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                let mut trailers = http::HeaderMap::new();
                trailers.insert("x-end", "1".parse().unwrap());
                stream.send_trailers(trailers).await.unwrap();
                stream.finish().await.unwrap();
            }
            "/special/pause" => {
                stream.send_data("one".into()).await.unwrap();
                tokio::time::sleep(GLANCE * 5 / 2).await;
                stream.send_data("two".into()).await.unwrap();
                stream.finish().await.unwrap();
            }
            "/special/broken" => {
                stream.send_data("half of ".into()).await.unwrap();
                tokio::time::sleep(Duration::from_millis(50)).await;
                stream.stop_stream(Code::H3_INTERNAL_ERROR);
            }
            // Answers each piece as it comes.
            "/special/talk" => {
                while let Ok(Some(mut part)) = stream.recv_data().await {
                    let part = part.copy_to_bytes(part.remaining());
                    let answer = format!("heard {}", String::from_utf8_lossy(&part));
                    stream.send_data(answer.into()).await.unwrap();
                }
                let sent = stream.recv_trailers().await.unwrap_or_default();
                let mut trailers = sent.unwrap_or_default();
                trailers.insert("grpc-status", "0".parse().unwrap());
                stream.send_trailers(trailers).await.unwrap();
                stream.finish().await.unwrap();
            }
            _ => panic!("there is no {path}"),
        }
    }

    /// With an authority, only its clients get in.
    fn origin_for(authority: Option<&crate::proxy::cert::Authority>, own: SocketAddr) -> Target {
        use openssl::{asn1::Asn1Time, hash::MessageDigest, pkey::PKey, rsa::Rsa, x509::X509};
        let key = PKey::from_rsa(Rsa::generate(2048).unwrap()).unwrap();
        let mut cert = X509::builder().unwrap();
        cert.set_version(2).unwrap();
        cert.set_not_before(&Asn1Time::days_from_now(0).unwrap())
            .unwrap();
        cert.set_not_after(&Asn1Time::days_from_now(1).unwrap())
            .unwrap();
        cert.set_pubkey(&key).unwrap();
        cert.sign(&key, MessageDigest::sha256()).unwrap();
        let cert = CertificateDer::from(cert.build().to_der().unwrap());
        let key = PrivatePkcs8KeyDer::from(key.private_key_to_pkcs8().unwrap());

        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap();
        let config = match authority {
            None => config.with_no_client_auth(),
            Some(authority) => {
                let mut roots = rustls::RootCertStore::empty();
                let root = authority.cert.to_der().unwrap();
                roots.add(CertificateDer::from(root)).unwrap();
                let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
                    Arc::new(roots),
                    provider,
                );
                config.with_client_cert_verifier(verifier.build().unwrap())
            }
        };
        let mut config = config.with_single_cert(vec![cert], key.into()).unwrap();
        config.alpn_protocols = vec![b"h3".to_vec()];
        let config = quinn::crypto::rustls::QuicServerConfig::try_from(config).unwrap();
        let config = quinn::ServerConfig::with_crypto(Arc::new(config));
        let _context = runtime().enter();
        let endpoint = quinn::Endpoint::server(config, own).unwrap();
        let port = endpoint.local_addr().unwrap().port().to_string();
        runtime().spawn(async move {
            while let Some(incoming) = endpoint.accept().await {
                // Without the certificate that it wants, there is no connection.
                let Ok(quic) = incoming.await else {
                    continue;
                };
                let quic = h3_quinn::Connection::new(quic);
                // Other connections may come while this one is open.
                tokio::spawn(async move {
                    let mut connection =
                        h3::server::Connection::<_, Bytes>::new(quic).await.unwrap();
                    while let Ok(Some(request)) = connection.accept().await {
                        tokio::spawn(async move {
                            let (request, mut stream) = request.resolve_request().await.unwrap();
                            let (parts, ()) = request.into_parts();
                            if parts.uri.path().starts_with("/special/") {
                                return special(parts.uri.path(), stream).await;
                            }
                            let mut data = convert::request_head("HTTP/3", &parts).into_bytes();
                            while let Some(mut part) = stream.recv_data().await.unwrap() {
                                data.extend_from_slice(&part.copy_to_bytes(part.remaining()));
                            }
                            let head = convert::to_response("HTTP/3 207\r\nx-a: 1").unwrap();
                            stream.send_response(head).await.unwrap();
                            stream.send_data(data.into()).await.unwrap();
                            let mut trailers = http::HeaderMap::new();
                            trailers.insert("x-end", "1".parse().unwrap());
                            stream.send_trailers(trailers).await.unwrap();
                            stream.finish().await.unwrap();
                        });
                    }
                });
            }
        });
        Target {
            host: "127.0.0.1".into(),
            port,
            is_tls: true,
        }
    }

    #[test]
    fn requests_work_and_share_a_connection() {
        let target = origin();
        let client = Client::new(TIMEOUT);
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let (client, target) = (client.clone(), target.clone());
                std::thread::spawn(move || {
                    let request = Request {
                        head: format!("POST /{i}?a HTTP/3\r\nHost: a.test\r\nx-b: 1"),
                        body: vec![i as u8; 700_000 * (i % 3)],
                    };
                    let response = client.send(&target, &request).unwrap();
                    assert_eq!(response.head, "HTTP/3 207\r\nx-a: 1\r\nx-end: 1");
                    let mut expected = request.head.into_bytes();
                    expected.extend(request.body);
                    assert!(response.body == expected);
                })
            })
            .collect();
        threads
            .into_iter()
            .for_each(|thread| thread.join().unwrap());
    }

    #[test]
    fn servers_can_ask_for_a_certificate() {
        use crate::models::ClientCertificate;
        use crate::proxy::cert::Authority;
        let authority = Authority::create().unwrap();
        let (cert, key) = authority.client_certificate("Ann").unwrap();
        let pem = [
            cert.to_pem().unwrap(),
            key.private_key_to_pem_pkcs8().unwrap(),
        ];
        let name = format!("ajproxy-http3-{}.pem", std::process::id());
        let file = std::env::temp_dir().join(name);
        std::fs::write(&file, pem.concat()).unwrap();

        let target = origin_for(Some(&authority), (Ipv4Addr::LOCALHOST, 0).into());
        let request = Request {
            head: "GET / HTTP/3\r\nHost: a.test".into(),
            body: vec![],
        };
        let client = Client::new(TIMEOUT);
        let error = client.send(&target, &request).err().unwrap().to_string();
        assert!(error.contains("client certificate"), "{error}");
        let may_change = identity::STAYS.write().unwrap_or_else(|e| e.into_inner());
        identity::choose(&[ClientCertificate {
            // Other tests run at the same time, and must not notice it.
            host: target.host_and_port(),
            files: vec![file.display().to_string()],
            ..Default::default()
        }]);
        drop(may_change);
        let response = client.send(&target, &request).unwrap();
        assert!(response.head.starts_with("HTTP/3 207"));
        std::fs::remove_file(file).unwrap();
    }

    /// Over TCP, at the port that `target` has for HTTP/3, or at any.
    fn tcp_site(has_http2: bool) -> (Target, crate::testing::Site) {
        let site = match has_http2 {
            true => crate::testing::Site::http2(),
            false => crate::testing::Site::https(),
        };
        let target = Target::from_url(&site.url("/")).unwrap();
        (target, site)
    }

    #[test]
    fn others_are_used_where_http3_does_not_get_through() {
        let http3 = origin();
        let client = Client::new(TIMEOUT);
        assert_eq!(client.version_for(&http3), "HTTP/3");
        // Without another connection.
        let started = std::time::Instant::now();
        assert_eq!(client.version_for(&http3), "HTTP/3");
        assert!(started.elapsed() < Duration::from_millis(100));

        for (has_http2, version) in [(true, "HTTP/2"), (false, "HTTP/1.1")] {
            let (target, site) = tcp_site(has_http2);
            // Takes the packets, but never answers.
            let _silent = std::net::UdpSocket::bind(("127.0.0.1", site.port)).unwrap();
            assert_eq!(client.version_for(&target), version);
            let started = std::time::Instant::now();
            let other = Client::new(TIMEOUT);
            assert_eq!(other.version_for(&target), version);
            assert!(started.elapsed() < Duration::from_secs(1), "it forgot");
            let request = Request {
                head: format!("GET /json {version}\r\nHost: a"),
                body: vec![],
            };
            assert!(other.send(&target, &request).unwrap().body.len() > 10);
            assert_eq!(site.received().len(), 1);
        }
    }

    #[test]
    fn a_known_address_is_not_looked_up() {
        let real = origin();
        let address = SocketAddr::from(([127, 0, 0, 1], real.port.parse().unwrap()));
        let target = Target {
            host: "nowhere.test".into(),
            port: "443".into(),
            is_tls: true,
        };
        let request = Request {
            head: "GET /a HTTP/3\r\nHost: nowhere.test".into(),
            body: vec![],
        };
        let client = Client::new(TIMEOUT).at(&target, address);
        let response = client.send(&target, &request).unwrap();
        assert!(response.head.starts_with("HTTP/3 207"));
        assert!(Client::new(TIMEOUT).send(&target, &request).is_err());
    }

    #[test]
    fn empty_pieces_are_not_the_end() {
        let target = origin();
        let request = Request {
            head: "GET /special/pieces HTTP/3\r\nHost: a.test".into(),
            body: vec![],
        };
        let client = Client::new(TIMEOUT);
        for _ in 0..3 {
            let response = client.send(&target, &request).unwrap();
            assert_eq!(String::from_utf8_lossy(&response.body), "onetwo");
            assert!(response.head.ends_with("x-end: 1"), "{}", response.head);
        }
    }

    #[test]
    fn missing_support_is_explained() {
        let request = Request {
            head: "GET / HTTP/3\r\nHost: a".into(),
            body: vec![],
        };
        let target = Target {
            host: "127.0.0.1".into(),
            port: "9".into(),
            is_tls: false,
        };
        let error = Client::new(TIMEOUT).send(&target, &request).err().unwrap();
        assert!(error.to_string().contains("HTTPS"));
    }
}
