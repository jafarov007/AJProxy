//! Clients that speak HTTP/2 to the proxy.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use h2::server::SendResponse;
use h2::{RecvStream, SendStream};

use super::handler::{self, ClientSide};
use crate::models::Target;
use crate::net::body::Framing;
use crate::net::connection::Stream;
use crate::net::convert;
use crate::net::http2::{self, to_io, AsyncStream, Body, StreamBody};
use crate::net::message::Request;
use crate::net::Client;

const IDLE: Duration = Duration::from_secs(300);
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const SEND_TIMEOUT: Duration = Duration::from_secs(60);

/// Serves a connection until it ends, every request on its own thread.
pub fn serve(client: Stream, target: Target, upstream: Client) -> io::Result<()> {
    let client = AsyncStream::new(client)?;
    let target = Arc::new(target);
    let result: Result<(), h2::Error> = http2::runtime().block_on(async {
        let mut connection = h2::server::Builder::new()
            .max_concurrent_streams(100)
            .initial_window_size(http2::STREAM_WINDOW)
            .initial_connection_window_size(http2::CONNECTION_WINDOW)
            .max_header_list_size(http2::MAX_HEADERS)
            .handshake(client)
            .await?;
        loop {
            let next = match tokio::time::timeout(IDLE, connection.accept()).await {
                Ok(next) => next,
                Err(_) => {
                    // Every running request holds a reference.
                    if Arc::strong_count(&target) == 1 {
                        connection.graceful_shutdown();
                    }
                    continue;
                }
            };
            let Some(next) = next else { return Ok(()) };
            let (request, response) = next?;
            let (target, upstream) = (target.clone(), upstream.clone());
            std::thread::spawn(move || {
                // On errors the stream is reset, and the client knows.
                let _ = serve_request(request, response, &target, &upstream);
            });
        }
    });
    match result {
        // Clients often leave without a goodbye.
        Err(error) if !error.is_io() => Err(to_io(error)),
        _ => Ok(()),
    }
}

fn serve_request(
    request: http::Request<RecvStream>,
    response: SendResponse<Bytes>,
    target: &Target,
    upstream: &Client,
) -> io::Result<()> {
    let (parts, body) = request.into_parts();
    let mut body = Body::new(body);
    let mut request = Request {
        head: convert::request_head("HTTP/2", &parts),
        body: Vec::new(),
    };
    let mut buf = [0; 16 * 1024];
    loop {
        match body.read(&mut buf, UPLOAD_TIMEOUT)? {
            0 => break,
            read => request.body.extend_from_slice(&buf[..read]),
        }
    }
    let mut client = Http2 {
        response,
        stream: None,
    };
    handler::forward(&mut client, upstream, target, request).map(drop)
}

struct Http2 {
    response: SendResponse<Bytes>,
    /// Missing until the head is sent, and when there is no body.
    stream: Option<SendStream<Bytes>>,
}

impl ClientSide for Http2 {
    fn send_head(&mut self, head: &str, framing: Framing) -> io::Result<()> {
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
            serve(client, served, Client::new(TIMEOUT)).unwrap();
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
