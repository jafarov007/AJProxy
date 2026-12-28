use std::io::{self, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::pin::Pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use openssl::ssl::{SslConnector, SslMethod, SslStream, SslVerifyMode};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::identity;
use super::upstream::{self, Route};
use crate::models::Target;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub enum Stream {
    Plain(TcpStream),
    Tls(Box<SslStream<Wire>>),
}

impl Stream {
    pub fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(stream) => stream,
            Self::Tls(stream) => stream.get_ref().tcp(),
        }
    }

    /// Whether both sides agreed on HTTP/2.
    pub fn is_http2(&self) -> bool {
        match self {
            Self::Plain(_) => false,
            Self::Tls(stream) => stream.ssl().selected_alpn_protocol() == Some(b"h2"),
        }
    }

    /// Whether decrypted bytes wait inside the TLS session.
    pub fn has_pending(&self) -> bool {
        match self {
            Self::Plain(_) => false,
            Self::Tls(stream) => stream.ssl().pending() > 0,
        }
    }

    /// Tells the peer that the TLS session ends here.
    pub fn close_tls(&mut self) {
        if let Self::Tls(stream) = self {
            let _ = stream.shutdown();
        }
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(buf),
            Self::Tls(stream) => stream.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write(buf),
            Self::Tls(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

/// The connection below a TLS session. It starts out blocking. Asynchronous
/// code can take it over, OpenSSL then sees `WouldBlock` errors.
#[derive(Debug)]
pub struct Wire {
    tcp: TcpStream,
    asynchronous: Option<(tokio::net::TcpStream, Waker)>,
}

impl Wire {
    pub fn new(tcp: TcpStream) -> Self {
        Self {
            tcp,
            asynchronous: None,
        }
    }

    pub fn tcp(&self) -> &TcpStream {
        &self.tcp
    }

    pub fn make_async(&mut self) -> io::Result<()> {
        let tcp = self.tcp.try_clone()?;
        tcp.set_nonblocking(true)?;
        let tcp = tokio::net::TcpStream::from_std(tcp)?;
        self.asynchronous = Some((tcp, Waker::noop().clone()));
        Ok(())
    }

    /// Sets who is told when the next operation can go on.
    pub fn set_waker(&mut self, waker: &Waker) {
        if let Some((_, current)) = &mut self.asynchronous {
            current.clone_from(waker);
        }
    }
}

/// Tries again when a signal came in between. OpenSSL would give up the
/// connection.
fn uninterrupted<T>(mut action: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    loop {
        match action() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            // Windows has an own error for this, and OpenSSL would give up the
            // connection as well.
            Err(error) if cfg!(windows) && error.kind() == io::ErrorKind::TimedOut => {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            result => return result,
        }
    }
}

fn or_would_block<T>(result: Poll<io::Result<T>>) -> io::Result<T> {
    match result {
        Poll::Ready(result) => result,
        Poll::Pending => Err(io::ErrorKind::WouldBlock.into()),
    }
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let Some((tcp, waker)) = &mut self.asynchronous else {
            return uninterrupted(|| self.tcp.read(buf));
        };
        let mut buf = ReadBuf::new(buf);
        let mut context = Context::from_waker(waker);
        or_would_block(Pin::new(tcp).poll_read(&mut context, &mut buf))?;
        Ok(buf.filled().len())
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let Some((tcp, waker)) = &mut self.asynchronous else {
            return uninterrupted(|| self.tcp.write(buf));
        };
        or_would_block(Pin::new(tcp).poll_write(&mut Context::from_waker(waker), buf))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Which versions a TLS server gets to choose from.
#[derive(Clone, Copy, PartialEq)]
pub enum Offer {
    Http1,
    Http2,
    Both,
}

pub fn addresses(target: &Target) -> io::Result<impl Iterator<Item = SocketAddr>> {
    let port: u16 = target
        .port
        .trim()
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the port is not a number"))?;
    (target.host_name(), port).to_socket_addrs()
}

/// Opens a connection to the target, through the upstream proxy if there is
/// one. Certificates are not verified, because test systems often use
/// self-signed ones.
pub fn connect(
    target: &Target,
    io_timeout: Duration,
    offer: Offer,
) -> io::Result<BufReader<Stream>> {
    connect_by(&upstream::route(target)?, target, None, io_timeout, offer)
}

/// With an address, names are not looked up. Upstream proxies do that anyway.
pub fn connect_by(
    route: &Route,
    target: &Target,
    address: Option<SocketAddr>,
    io_timeout: Duration,
    offer: Offer,
) -> io::Result<BufReader<Stream>> {
    let stream = match route {
        Route::Direct => match address {
            Some(address) => dial([address].into_iter())?,
            None => dial(addresses(target)?)?,
        },
        Route::Tunnel(proxy) | Route::Forward(proxy) => proxy
            .addresses()
            .and_then(dial)
            .map_err(|error| proxy.explain(error))?,
    };
    stream.set_nodelay(true)?;
    if let Route::Tunnel(proxy) = route {
        proxy.open_tunnel(&stream, target)?;
    }
    stream.set_read_timeout(Some(io_timeout))?;
    stream.set_write_timeout(Some(io_timeout))?;

    let stream = if target.is_tls {
        Stream::Tls(Box::new(start_tls(target, stream, offer)?))
    } else {
        Stream::Plain(stream)
    };
    Ok(BufReader::with_capacity(16 * 1024, stream))
}

fn dial(addresses: impl Iterator<Item = SocketAddr>) -> io::Result<TcpStream> {
    let mut last_error = io::Error::new(io::ErrorKind::NotFound, "the host has no address");
    for address in addresses {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(connected) => return Ok(connected),
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

fn start_tls(target: &Target, stream: TcpStream, offer: Offer) -> io::Result<SslStream<Wire>> {
    let host = target.host_name();
    let mut builder = SslConnector::builder(SslMethod::tls())?;
    if let Some(identity) = identity::of(target)? {
        builder.set_certificate(&identity.cert)?;
        builder.set_private_key(&identity.key)?;
        for cert in &identity.chain {
            builder.add_extra_chain_cert(cert.clone())?;
        }
    }
    builder.set_verify(SslVerifyMode::NONE);
    match offer {
        // Old servers never see the extension this way.
        Offer::Http1 => {}
        Offer::Http2 => builder.set_alpn_protos(b"\x02h2")?,
        Offer::Both => builder.set_alpn_protos(b"\x02h2\x08http/1.1")?,
    }
    let is_ip = host.parse::<std::net::IpAddr>().is_ok();
    identity::watch(target, builder, |builder| {
        builder
            .build()
            .configure()?
            .use_server_name_indication(!is_ip)
            .verify_hostname(false)
            .connect(host, Wire::new(stream))
            .map_err(|error| io::Error::other(format!("TLS handshake failed: {error}")))
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn signals_do_not_end_a_connection() {
        use std::os::unix::thread::JoinHandleExt;
        extern "C" fn ignore(_: i32) {}
        extern "C" {
            fn signal(number: i32, handler: extern "C" fn(i32)) -> usize;
            fn pthread_kill(thread: std::os::unix::thread::RawPthread, number: i32) -> i32;
        }
        const SIGWINCH: i32 = 28;
        unsafe { signal(SIGWINCH, ignore) };

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut far = listener.accept().unwrap().0;
        // With a time limit, the system does not go on by itself.
        near.set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let reader = std::thread::spawn(move || Wire::new(near).read(&mut [0; 4]));
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(5));
            unsafe { pthread_kill(reader.as_pthread_t(), SIGWINCH) };
        }
        far.write_all(b"ping").unwrap();
        assert_eq!(reader.join().unwrap().unwrap(), 4);
    }
}
