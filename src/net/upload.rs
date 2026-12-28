//! Requests whose client is still sending, as in gRPC calls where both sides
//! talk at the same time. Each side may use HTTP/2 or HTTP/3.

use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use bytes::{Buf, Bytes};
use h3::error::Code;

use super::http2::{self, to_io, GLANCE};
use super::http3;

/// Where a request comes from.
pub enum Incoming {
    /// With the bytes that the client may send again.
    Http2(h2::RecvStream, usize),
    Http3(Box<http3::FromClient>),
}

/// Where a request goes.
pub enum Outgoing {
    Http2(h2::SendStream<Bytes>),
    Http3(Box<http3::ToServer>),
}

/// A body of which only the start was read.
pub trait Rest {
    /// What has arrived but was not read, and the rest.
    fn into_rest(self) -> (Bytes, Incoming);
}

impl Incoming {
    /// Nothing at the end.
    async fn data(&mut self) -> io::Result<Option<Bytes>> {
        match self {
            Self::Http2(stream, passed) => {
                let passed = std::mem::take(passed);
                let mut flow = stream.flow_control().clone();
                flow.release_capacity(passed).map_err(to_io)?;
                let data = stream.data().await.transpose().map_err(to_io)?;
                if let (Self::Http2(_, passed), Some(data)) = (self, &data) {
                    *passed = data.len();
                }
                Ok(data)
            }
            Self::Http3(stream) => {
                let data = stream.recv_data().await.map_err(http3::to_io)?;
                Ok(data.map(|mut data| data.copy_to_bytes(data.remaining())))
            }
        }
    }

    async fn trailers(&mut self) -> io::Result<Option<http::HeaderMap>> {
        match self {
            Self::Http2(stream, _) => stream.trailers().await.map_err(to_io),
            Self::Http3(stream) => stream.recv_trailers().await.map_err(http3::to_io),
        }
    }
}

impl Outgoing {
    async fn send(&mut self, data: Bytes) -> io::Result<()> {
        match self {
            Self::Http2(stream) => http2::send_all(stream, data).await.map_err(to_io),
            // Would only be an empty frame.
            Self::Http3(_) if data.is_empty() => Ok(()),
            Self::Http3(stream) => stream.send_data(data).await.map_err(http3::to_io),
        }
    }

    async fn end(&mut self, trailers: Option<http::HeaderMap>) -> io::Result<()> {
        match (self, trailers) {
            (Self::Http2(stream), Some(trailers)) => stream.send_trailers(trailers).map_err(to_io),
            (Self::Http2(stream), None) => stream.send_data(Bytes::new(), true).map_err(to_io),
            (Self::Http3(stream), trailers) => {
                if let Some(trailers) = trailers {
                    let sent = stream.send_trailers(trailers).await;
                    sent.map_err(http3::to_io)?;
                }
                stream.finish().await.map_err(http3::to_io)
            }
        }
    }

    fn cancel(&mut self) {
        match self {
            Self::Http2(stream) => stream.send_reset(h2::Reason::CANCEL),
            Self::Http3(stream) => stream.stop_stream(Code::H3_REQUEST_CANCELLED),
        }
    }
}

/// The rest of a request.
pub struct Upload {
    client: Incoming,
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
    pub fn new(client: Incoming, limit: usize) -> Self {
        let copy = UploadCopy::default();
        copy.passed().limit = limit;
        Self { client, copy }
    }

    pub fn copy(&self) -> UploadCopy {
        self.copy.clone()
    }

    /// Sends what comes from the client, after the `first` bytes, and as
    /// fast as the server reads.
    pub async fn pass_on(mut self, first: Bytes, mut server: Outgoing) {
        if self.pass_all(first, &mut server).await.is_err() {
            // The client has left, or the server wants no more.
            server.cancel();
        }
        self.copy.passed().is_over = true;
        self.copy.0 .1.notify_all();
    }

    async fn pass_all(&mut self, first: Bytes, server: &mut Outgoing) -> io::Result<()> {
        server.send(first).await?;
        while let Some(data) = self.client.data().await? {
            {
                let mut passed = self.copy.passed();
                let keep = data
                    .len()
                    .min(passed.limit.saturating_sub(passed.data.len()));
                passed.data.extend_from_slice(&data[..keep]);
            }
            server.send(data).await?;
        }
        let trailers = self.client.trailers().await?;
        server.end(trailers).await
    }
}
