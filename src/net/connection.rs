use std::io::{self, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use openssl::ssl::{SslConnector, SslMethod, SslStream, SslVerifyMode};

use crate::models::Target;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

pub enum Stream {
    Plain(TcpStream),
    Tls(Box<SslStream<TcpStream>>),
}

impl Stream {
    pub fn tcp(&self) -> &TcpStream {
        match self {
            Self::Plain(stream) => stream,
            Self::Tls(stream) => stream.get_ref(),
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

/// Opens a connection to the target. Certificates are not verified, because
/// test systems often use self-signed ones.
pub fn connect(target: &Target, io_timeout: Duration) -> io::Result<BufReader<Stream>> {
    let port: u16 = target
        .port
        .trim()
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "the port is not a number"))?;
    let host = target
        .host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']');

    let mut last_error = io::Error::new(io::ErrorKind::NotFound, "the host has no address");
    let mut stream = None;
    for address in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, CONNECT_TIMEOUT) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(error) => last_error = error,
        }
    }
    let stream = stream.ok_or(last_error)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(io_timeout))?;
    stream.set_write_timeout(Some(io_timeout))?;

    let stream = if target.is_tls {
        Stream::Tls(Box::new(start_tls(host, stream)?))
    } else {
        Stream::Plain(stream)
    };
    Ok(BufReader::with_capacity(16 * 1024, stream))
}

fn start_tls(host: &str, stream: TcpStream) -> io::Result<SslStream<TcpStream>> {
    let mut builder = SslConnector::builder(SslMethod::tls())?;
    builder.set_verify(SslVerifyMode::NONE);
    let is_ip = host.parse::<std::net::IpAddr>().is_ok();
    builder
        .build()
        .configure()?
        .use_server_name_indication(!is_ip)
        .verify_hostname(false)
        .connect(host, stream)
        .map_err(|error| {
            io::Error::new(
                io::ErrorKind::Other,
                format!("TLS handshake failed: {error}"),
            )
        })
}
