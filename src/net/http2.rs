//! HTTP/2 connections. The library is asynchronous, the rest of AJProxy uses
//! one thread per request, so this module connects the two.

use std::future::Future;
use std::io::{self, Read, Write};
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::{ready, Context, Poll, Waker};
use std::time::{Duration, Instant};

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
/// How often to look whether the client is still there.
pub const GLANCE: Duration = Duration::from_secs(1);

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
    io::Error::other(error)
}

/// A connection after the handshake, for use by asynchronous code.
pub struct AsyncStream(Kind, Option<Gate>);

/// Holds back what a connection writes, so that it leaves in one piece.
#[derive(Clone, Default)]
pub struct Gate(Arc<(Mutex<GateState>, Condvar)>);

#[derive(Default)]
struct GateState {
    is_closed: bool,
    waker: Option<Waker>,
    /// When something was written after it was opened.
    written: Option<Instant>,
    /// The task that packs what was queued.
    packer: Option<Waker>,
    packing: Packing,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Packing {
    #[default]
    Idle,
    Asked,
    Done,
    /// The connection is gone.
    Over,
}

impl Gate {
    fn state(&self) -> MutexGuard<'_, GateState> {
        self.0 .0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn close(&self) {
        let mut state = self.state();
        (state.is_closed, state.written) = (true, None);
    }

    pub fn open(&self) {
        let mut state = self.state();
        state.is_closed = false;
        if let Some(waker) = state.waker.take() {
            waker.wake();
        }
    }

    /// Waits until everything that was queued so far is packed together.
    /// Otherwise the task could be in the middle of that when the gate opens,
    /// and send the first part alone.
    pub fn pack(&self, timeout: Duration) {
        let mut state = self.state();
        if state.packing == Packing::Over {
            return;
        }
        state.packing = Packing::Asked;
        if let Some(packer) = &state.packer {
            packer.wake_by_ref();
        }
        let is_missing = |state: &mut GateState| state.packing == Packing::Asked;
        let _ = self.0 .1.wait_timeout_while(state, timeout, is_missing);
    }

    /// Runs the connection, and tells `pack` about it.
    async fn run(self, mut connection: impl Future + Unpin) {
        std::future::poll_fn(|cx| {
            let was_asked = {
                let mut state = self.state();
                state.packer = Some(cx.waker().clone());
                state.packing == Packing::Asked
            };
            let result = Pin::new(&mut connection).poll(cx).map(drop);
            if was_asked || result.is_ready() {
                self.state().packing = match result {
                    Poll::Ready(()) => Packing::Over,
                    Poll::Pending => Packing::Done,
                };
                self.0 .1.notify_all();
            }
            result
        })
        .await;
    }

    /// Waits until something was written after it was opened.
    pub fn written(&self, timeout: Duration) -> Option<Instant> {
        let is_missing = |state: &mut GateState| state.written.is_none();
        let waited = self
            .0
             .1
            .wait_timeout_while(self.state(), timeout, is_missing);
        waited.map_or(None, |(state, _)| state.written)
    }

    fn lets_through(&self, cx: &Context<'_>) -> bool {
        let mut state = self.state();
        if state.is_closed {
            state.waker = Some(cx.waker().clone());
        }
        !state.is_closed
    }

    fn note(&self) {
        let mut state = self.state();
        if state.written.is_none() {
            state.written = Some(Instant::now());
            self.0 .1.notify_all();
        }
    }
}

enum Kind {
    Plain(tokio::net::TcpStream),
    Tls(Box<openssl::ssl::SslStream<super::connection::Wire>>),
}

impl AsyncStream {
    pub fn new(stream: Stream) -> io::Result<Self> {
        let _context = runtime().enter();
        Ok(Self(
            match stream {
                Stream::Plain(tcp) => {
                    tcp.set_nonblocking(true)?;
                    Kind::Plain(tokio::net::TcpStream::from_std(tcp)?)
                }
                Stream::Tls(mut tls) => {
                    tls.get_mut().make_async()?;
                    Kind::Tls(tls)
                }
            },
            None,
        ))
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
        let Self(kind, gate) = self.get_mut();
        if gate.as_ref().is_some_and(|gate| !gate.lets_through(cx)) {
            return Poll::Pending;
        }
        let result = ready!(match kind {
            Kind::Plain(tcp) => Pin::new(tcp).poll_write(cx, buf),
            Kind::Tls(tls) => {
                tls.get_mut().set_waker(cx.waker());
                poll(tls.write(buf))
            }
        });
        if let Some(gate) = gate {
            gate.note();
        }
        Poll::Ready(result)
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
pub struct Connection(SendRequest<Bytes>, Arc<Mutex<Pinger>>);

/// Why there is no response.
pub enum Failure {
    /// The server did not process the request, so it can be sent again.
    Unused(io::Error),
    Final(io::Error),
}

impl Connection {
    pub fn open(stream: Stream, timeout: Duration) -> io::Result<Self> {
        let (sender, pinger) = Self::open_on(AsyncStream::new(stream)?, timeout)?;
        Ok(Self(sender, Arc::new(Mutex::new(pinger))))
    }

    /// Opens one whose writes can be held back.
    pub fn open_gated(stream: Stream, timeout: Duration) -> io::Result<(Self, Gate, Pinger)> {
        let mut stream = AsyncStream::new(stream)?;
        let gate = Gate::default();
        stream.1 = Some(gate.clone());
        let (sender, pinger) = Self::open_on(stream, timeout)?;
        Ok((
            Self(sender, Arc::new(Mutex::new(Pinger(None)))),
            gate,
            pinger,
        ))
    }

    fn open_on(stream: AsyncStream, timeout: Duration) -> io::Result<(SendRequest<Bytes>, Pinger)> {
        let gate = stream.1.clone();
        wait(timeout, async {
            let (sender, mut connection) = h2::client::Builder::new()
                .enable_push(false)
                .initial_window_size(STREAM_WINDOW)
                .initial_connection_window_size(CONNECTION_WINDOW)
                .max_header_list_size(MAX_HEADERS)
                .handshake(stream)
                .await?;
            let pinger = Pinger(connection.ping_pong());
            // Ends when nobody uses the connection any more.
            match gate {
                Some(gate) => tokio::spawn(gate.run(connection)),
                None => tokio::spawn(async move { drop(connection.await) }),
            };
            Ok((sender, pinger))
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

impl Connection {
    /// Sends a request whose client is not done with it, and waits for the
    /// head of the response as long as the client does. Takes the upload
    /// once nothing can be tried again.
    pub fn send_open(
        &self,
        target: &Target,
        request: &Request,
        upload: &mut Option<Upload>,
        timeout: Duration,
        has_left: &mut dyn FnMut() -> bool,
    ) -> Result<(String, Body), Failure> {
        let message = convert::to_request(target, request).map_err(Failure::Final)?;
        let sender = self.0.clone();
        let mut sender = wait(timeout, sender.ready()).map_err(Failure::Unused)?;
        let (mut response, server) = sender
            .send_request(message, false)
            .map_err(|error| Failure::Final(to_io(error)))?;
        if let Some(upload) = upload.take() {
            let first = Bytes::copy_from_slice(&request.body);
            runtime().spawn(upload.pass_on(first, server));
        }
        let response = loop {
            match wait_for(GLANCE, &mut response) {
                Ok(response) => break response.map_err(|e| Failure::Final(to_io(e)))?,
                Err(_) if has_left() => return Err(Failure::Final(client_left())),
                Err(_) => {}
            }
        };
        let (parts, body) = response.into_parts();
        Ok((convert::response_head("HTTP/2", &parts), Body::new(body)))
    }
}

/// A WebSocket that a server has accepted, and what it answered.
pub type Opened = (String, Body, Option<SendStream<Bytes>>);

impl Connection {
    /// Whether the server is known to take WebSockets (RFC 8441).
    pub fn takes_sockets(&self) -> bool {
        self.0.is_extended_connect_protocol_enabled()
    }

    /// The same, but waits until the server has said it.
    pub fn asks_for_sockets(&self, timeout: Duration) -> bool {
        if !self.takes_sockets() {
            // The answer comes after the settings, which are always first.
            let mut pinger = self.1.lock().unwrap_or_else(PoisonError::into_inner);
            let _ = pinger.wait(timeout);
        }
        self.takes_sockets()
    }

    /// Opens a WebSocket. Without a way to send the server has refused, and
    /// the body says why.
    pub fn open_socket(
        &self,
        target: &Target,
        request: &Request,
        timeout: Duration,
    ) -> Result<Opened, Failure> {
        let message = convert::to_socket(target, request).map_err(Failure::Final)?;
        let sender = self.0.clone();
        let mut sender = wait(timeout, sender.ready()).map_err(Failure::Unused)?;
        let (response, stream) = sender
            .send_request(message, false)
            .map_err(|error| Failure::Final(to_io(error)))?;
        let (parts, body) = match wait_for(timeout, response).map_err(Failure::Final)? {
            Ok(response) => response.into_parts(),
            Err(error) if is_unused(&error) => return Err(Failure::Unused(to_io(error))),
            Err(error) => return Err(Failure::Final(to_io(error))),
        };
        let head = convert::response_head("HTTP/2", &parts);
        let stream = parts.status.is_success().then_some(stream);
        Ok((head, Body::new(body), stream))
    }
}

/// Asks whether everything has arrived.
pub struct Pinger(Option<h2::PingPong>);

impl Pinger {
    pub fn wait(&mut self, timeout: Duration) -> io::Result<()> {
        match &mut self.0 {
            Some(ping) => wait(timeout, ping.ping(h2::Ping::opaque())).map(|_| ()),
            None => Ok(()),
        }
    }
}

/// The most bytes that the end of a request takes: a frame with one byte.
pub const END_LEN: usize = 9 + 1;

/// A request that was sent but for its end.
pub struct Started {
    response: h2::client::ResponseFuture,
    stream: SendStream<Bytes>,
    last: Bytes,
}

impl Started {
    pub fn end(&mut self) -> io::Result<()> {
        let last = std::mem::take(&mut self.last);
        self.stream.send_data(last, true).map_err(to_io)
    }

    pub fn response(self, timeout: Duration) -> io::Result<(String, Body)> {
        let (parts, body) = wait(timeout, self.response)?.into_parts();
        Ok((convert::response_head("HTTP/2", &parts), Body::new(body)))
    }
}

impl Connection {
    /// How many requests the server takes at once.
    pub fn most_streams(&self) -> usize {
        self.0.current_max_send_streams()
    }

    /// Sends a request without its end: the last byte of the body, or only
    /// the note that there is none.
    pub fn begin(
        &self,
        target: &Target,
        request: &Request,
        timeout: Duration,
    ) -> io::Result<Started> {
        let message = convert::to_request(target, request)?;
        let sender = self.0.clone();
        let mut sender = wait(timeout, sender.ready())?;
        let (response, mut stream) = sender.send_request(message, false).map_err(to_io)?;
        let mut body = Bytes::copy_from_slice(&request.body);
        let last = body.split_off(body.len().saturating_sub(1));
        wait(timeout, async {
            send_all(&mut stream, body).await?;
            // The last byte needs room as well.
            stream.reserve_capacity(last.len());
            while stream.capacity() < last.len() {
                std::future::poll_fn(|cx| stream.poll_capacity(cx))
                    .await
                    .unwrap_or_else(|| Err(h2::Reason::CANCEL.into()))?;
            }
            Ok(())
        })?;
        Ok(Started {
            response,
            stream,
            last,
        })
    }
}

pub fn client_left() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "the client ended it")
}

/// The rest of a request that its client is still sending, as in gRPC calls
/// where both sides talk at the same time.
pub struct Upload {
    client: RecvStream,
    copy: UploadCopy,
}

/// What has passed of an upload.
#[derive(Clone, Default)]
pub struct UploadCopy(Arc<(Mutex<Passed>, Condvar)>);

#[derive(Default)]
struct Passed {
    data: Vec<u8>,
    limit: usize,
    is_over: bool,
}

impl UploadCopy {
    fn passed(&self) -> MutexGuard<'_, Passed> {
        self.0 .0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The start of the data. Waits a moment for the end, as the last bytes
    /// may still be on their way when the response is complete.
    pub fn take(&self) -> Vec<u8> {
        let (_, over) = &*self.0;
        let mut passed = over
            .wait_timeout_while(self.passed(), GLANCE, |passed| !passed.is_over)
            .map_or_else(|error| error.into_inner().0, |(passed, _)| passed);
        // Nobody looks at what still comes.
        passed.limit = 0;
        std::mem::take(&mut passed.data)
    }
}

impl Upload {
    /// Keeps up to `limit` bytes for display.
    pub fn new(client: RecvStream, limit: usize) -> Self {
        let copy = UploadCopy::default();
        copy.passed().limit = limit;
        Self { client, copy }
    }

    pub fn copy(&self) -> UploadCopy {
        self.copy.clone()
    }

    /// Sends what comes from the client, after the `first` bytes, and as
    /// fast as the server reads.
    async fn pass_on(mut self, first: Bytes, mut server: SendStream<Bytes>) {
        if self.pass_all(first, &mut server).await.is_err() {
            // The client has left, or the server wants no more.
            server.send_reset(h2::Reason::CANCEL);
        }
        self.copy.passed().is_over = true;
        self.copy.0 .1.notify_all();
    }

    async fn pass_all(
        &mut self,
        first: Bytes,
        server: &mut SendStream<Bytes>,
    ) -> Result<(), h2::Error> {
        send_all(server, first).await?;
        while let Some(data) = self.client.data().await {
            let data = data?;
            {
                let mut passed = self.copy.passed();
                let keep = data
                    .len()
                    .min(passed.limit.saturating_sub(passed.data.len()));
                passed.data.extend_from_slice(&data[..keep]);
            }
            let length = data.len();
            send_all(server, data).await?;
            self.client.flow_control().release_capacity(length)?;
        }
        match self.client.trailers().await? {
            Some(trailers) => server.send_trailers(trailers),
            None => server.send_data(Bytes::new(), true),
        }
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

impl Body {
    /// What has arrived but was not read, and the rest.
    pub fn into_rest(self) -> (Bytes, RecvStream) {
        (self.current, self.stream)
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
    wait(timeout, send_all(stream, Bytes::copy_from_slice(data)))
}

/// Sends a part of the data and returns how much.
pub fn send_some(
    stream: &mut SendStream<Bytes>,
    data: &[u8],
    timeout: Duration,
) -> io::Result<usize> {
    wait(timeout, async {
        let some = data.len().min(64 * 1024);
        let available = room(stream, some).await?.min(some);
        stream.send_data(Bytes::copy_from_slice(&data[..available]), false)?;
        Ok(available)
    })
}

/// How much the peer takes, once it is something.
async fn room(stream: &mut SendStream<Bytes>, wanted: usize) -> Result<usize, h2::Error> {
    stream.reserve_capacity(wanted);
    match stream.capacity() {
        0 => std::future::poll_fn(|cx| stream.poll_capacity(cx))
            .await
            .unwrap_or_else(|| Err(h2::Reason::CANCEL.into())),
        available => Ok(available),
    }
}

pub async fn send_all(stream: &mut SendStream<Bytes>, mut data: Bytes) -> Result<(), h2::Error> {
    while !data.is_empty() {
        let available = room(stream, data.len()).await?;
        stream.send_data(data.split_to(available.min(data.len())), false)?;
    }
    Ok(())
}
