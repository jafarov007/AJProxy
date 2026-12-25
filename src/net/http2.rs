//! HTTP/2 connections. The library is asynchronous, the rest of AJProxy uses
//! one thread per request, so this module connects the two.

use std::future::Future;
use std::io::{self, Read, Write};
use std::pin::Pin;
use std::sync::OnceLock;
use std::task::{ready, Context, Poll};
use std::time::Duration;

use bytes::{Buf, Bytes};
use h2::client::SendRequest;
use h2::{RecvStream, SendStream};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::runtime::Runtime;

use super::connection::Stream;
use super::convert;
use super::message::Request;
use crate::models::Target;

/// Bytes that a peer may send before we have read them.
pub const STREAM_WINDOW: u32 = 2 * 1024 * 1024;
pub const CONNECTION_WINDOW: u32 = 16 * 1024 * 1024;
pub const MAX_HEADERS: u32 = 256 * 1024;

pub fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("the system can start threads")
    })
}

/// Waits for a result on a normal thread.
pub fn wait<T>(
    timeout: Duration,
    future: impl Future<Output = Result<T, h2::Error>>,
) -> io::Result<T> {
    wait_for(timeout, future)?.map_err(to_io)
}

pub fn wait_for<T>(timeout: Duration, future: impl Future<Output = T>) -> io::Result<T> {
    runtime()
        .block_on(async { tokio::time::timeout(timeout, future).await })
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "no answer in time"))
}

/// A body that arrives on its own stream, in HTTP/2 or HTTP/3.
pub trait StreamBody {
    /// Whether it is known already that nothing will come.
    fn is_empty(&self) -> bool;
    /// Returns zero at the end.
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize>;
    /// Headers after the body, which gRPC uses for its status.
    fn trailers(&mut self, timeout: Duration) -> io::Result<Option<http::HeaderMap>>;
}

pub fn to_io(error: h2::Error) -> io::Error {
    if error.is_io() {
        if let Some(error) = error.into_io() {
            return error;
        }
        return io::ErrorKind::ConnectionReset.into();
    }
    io::Error::new(io::ErrorKind::Other, error)
}

/// A connection after the handshake, for use by asynchronous code.
pub struct AsyncStream(Kind);

enum Kind {
    Plain(tokio::net::TcpStream),
    Tls(Box<openssl::ssl::SslStream<super::connection::Wire>>),
}

impl AsyncStream {
    pub fn new(stream: Stream) -> io::Result<Self> {
        let _context = runtime().enter();
        Ok(Self(match stream {
            Stream::Plain(tcp) => {
                tcp.set_nonblocking(true)?;
                Kind::Plain(tokio::net::TcpStream::from_std(tcp)?)
            }
            Stream::Tls(mut tls) => {
                tls.get_mut().make_async()?;
                Kind::Tls(tls)
            }
        }))
    }
}

fn poll<T>(result: io::Result<T>) -> Poll<io::Result<T>> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Poll::Pending,
        result => Poll::Ready(result),
    }
}

impl AsyncRead for AsyncStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match &mut self.get_mut().0 {
            Kind::Plain(tcp) => Pin::new(tcp).poll_read(cx, buf),
            Kind::Tls(tls) => {
                tls.get_mut().set_waker(cx.waker());
                let read = ready!(poll(tls.read(buf.initialize_unfilled())))?;
                buf.advance(read);
                Poll::Ready(Ok(()))
            }
        }
    }
}

impl AsyncWrite for AsyncStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match &mut self.get_mut().0 {
            Kind::Plain(tcp) => Pin::new(tcp).poll_write(cx, buf),
            Kind::Tls(tls) => {
                tls.get_mut().set_waker(cx.waker());
                poll(tls.write(buf))
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // Neither TCP nor OpenSSL keeps written data back.
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match &mut self.get_mut().0 {
            Kind::Plain(tcp) => Pin::new(tcp).poll_shutdown(cx),
            Kind::Tls(tls) => {
                tls.get_mut().set_waker(cx.waker());
                let _ = tls.shutdown();
                // Fails when the peer was faster.
                let _ = tls.get_ref().tcp().shutdown(std::net::Shutdown::Write);
                Poll::Ready(Ok(()))
            }
        }
    }
}

/// A connection to a server that takes many requests at once.
#[derive(Clone)]
pub struct Connection(SendRequest<Bytes>);

/// Why there is no response.
pub enum Failure {
    /// The server did not process the request, so it can be sent again.
    Unused(io::Error),
    Final(io::Error),
}

impl Connection {
    pub fn open(stream: Stream, timeout: Duration) -> io::Result<Self> {
        let stream = AsyncStream::new(stream)?;
        wait(timeout, async {
            let (sender, connection) = h2::client::Builder::new()
                .enable_push(false)
                .initial_window_size(STREAM_WINDOW)
                .initial_connection_window_size(CONNECTION_WINDOW)
                .max_header_list_size(MAX_HEADERS)
                .handshake(stream)
                .await?;
            // Ends when nobody uses the connection any more.
            tokio::spawn(connection);
            Ok(Self(sender))
        })
    }

    /// Sends a request and waits for the head of the response.
    pub fn send(
        &self,
        target: &Target,
        request: &Request,
        timeout: Duration,
    ) -> Result<(String, Body), Failure> {
        let message = convert::to_request(target, request).map_err(Failure::Final)?;
        let sender = self.0.clone();
        let mut sender = wait(timeout, sender.ready()).map_err(Failure::Unused)?;
        let result = wait(timeout, async {
            let is_empty = request.body.is_empty();
            let (response, mut body) = sender.send_request(message, is_empty)?;
            if !is_empty {
                body.send_data(Bytes::copy_from_slice(&request.body), true)?;
            }
            match response.await {
                Err(error) if is_unused(&error) => Ok(Err(error)),
                result => result.map(Ok),
            }
        });
        let response = match result {
            Ok(Ok(response)) => response,
            Ok(Err(error)) => return Err(Failure::Unused(to_io(error))),
            Err(error) => return Err(Failure::Final(error)),
        };
        let (parts, body) = response.into_parts();
        Ok((convert::response_head("HTTP/2", &parts), Body::new(body)))
    }
}

fn is_unused(error: &h2::Error) -> bool {
    error.reason() == Some(h2::Reason::REFUSED_STREAM)
        || error.is_go_away() && error.is_remote() && error.reason() == Some(h2::Reason::NO_ERROR)
}

/// The body of a message that is being received.
pub struct Body {
    stream: RecvStream,
    current: Bytes,
}

impl Body {
    pub fn new(stream: RecvStream) -> Self {
        Self {
            stream,
            current: Bytes::new(),
        }
    }
}

impl StreamBody for Body {
    fn is_empty(&self) -> bool {
        self.current.is_empty() && self.stream.is_end_stream()
    }

    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        while self.current.is_empty() {
            let next = wait(timeout, async { self.stream.data().await.transpose() })?;
            let Some(data) = next else { return Ok(0) };
            // Allows the peer to send as much again.
            self.stream
                .flow_control()
                .release_capacity(data.len())
                .map_err(to_io)?;
            self.current = data;
        }
        let read = buf.len().min(self.current.len());
        self.current.copy_to_slice(&mut buf[..read]);
        Ok(read)
    }

    fn trailers(&mut self, timeout: Duration) -> io::Result<Option<http::HeaderMap>> {
        wait(timeout, self.stream.trailers())
    }
}

/// Sends as fast as the peer reads.
pub fn send(stream: &mut SendStream<Bytes>, data: &[u8], timeout: Duration) -> io::Result<()> {
    let mut data = Bytes::copy_from_slice(data);
    wait(timeout, async {
        while !data.is_empty() {
            stream.reserve_capacity(data.len());
            let available = match stream.capacity() {
                0 => std::future::poll_fn(|cx| stream.poll_capacity(cx))
                    .await
                    .unwrap_or_else(|| Err(h2::Reason::CANCEL.into()))?,
                available => available,
            };
            stream.send_data(data.split_to(available.min(data.len())), false)?;
        }
        Ok(())
    })
}
