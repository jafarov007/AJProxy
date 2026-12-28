//! Reading and writing one connection from two threads. A single stream of an
//! HTTP/2 connection can be used the same way.

use std::io::{self, BufReader, Cursor, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use h2::SendStream;

use super::connection::Stream;
use super::http2::{self, StreamBody};

/// How long one side may keep the TLS session before the other gets a turn.
const TURN: Duration = Duration::from_millis(100);
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);

/// Something that carries bytes in both directions.
pub enum Line {
    Connection(BufReader<Stream>),
    /// A stream next to others in the same connection.
    Part {
        body: http2::Body,
        sender: SendStream<Bytes>,
        peer: Option<SocketAddr>,
    },
}

impl From<BufReader<Stream>> for Line {
    fn from(connection: BufReader<Stream>) -> Self {
        Self::Connection(connection)
    }
}

impl Line {
    pub fn peer(&self) -> Option<SocketAddr> {
        match self {
            Self::Connection(connection) => connection.get_ref().tcp().peer_addr().ok(),
            Self::Part { peer, .. } => *peer,
        }
    }

    pub fn split(self) -> io::Result<(Reader, Arc<Writer>)> {
        match self {
            Self::Connection(connection) => split(connection),
            Self::Part { body, sender, .. } => {
                let writer = Arc::new(Writer(Way::Part {
                    sender: Mutex::new(sender),
                    is_closed: AtomicBool::new(false),
                }));
                Ok((Reader(Source::Part(body), writer.clone()), writer))
            }
        }
    }
}

pub struct Writer(Way);

enum Way {
    Connection {
        tcp: TcpStream,
        /// Reading and writing change the same TLS state, so they take turns.
        /// Plain connections need no lock.
        tls: Option<Mutex<Stream>>,
    },
    Part {
        sender: Mutex<SendStream<Bytes>>,
        /// Tells the reading side, too.
        is_closed: AtomicBool,
    },
}

pub struct Reader(Source, Arc<Writer>);

enum Source {
    /// Bytes that arrived together with the HTTP head.
    Connection(Cursor<Vec<u8>>),
    Part(http2::Body),
}

fn split(connection: BufReader<Stream>) -> io::Result<(Reader, Arc<Writer>)> {
    let early = Cursor::new(connection.buffer().to_vec());
    let stream = connection.into_inner();
    let tcp = stream.tcp().try_clone()?;
    take_turns(&tcp)?;
    let tls = matches!(stream, Stream::Tls(_)).then(|| Mutex::new(stream));
    let shared = Arc::new(Writer(Way::Connection { tcp, tls }));
    Ok((Reader(Source::Connection(early), shared.clone()), shared))
}

/// Makes everything that waits return after a while.
#[cfg(not(windows))]
fn take_turns(tcp: &TcpStream) -> io::Result<()> {
    tcp.set_read_timeout(Some(TURN))?;
    tcp.set_write_timeout(Some(TURN))
}

/// Windows does not tell how much was sent when that has timed out, so bytes
/// could be lost or sent twice. Here nothing waits but `wait_for_data`.
#[cfg(windows)]
fn take_turns(tcp: &TcpStream) -> io::Result<()> {
    tcp.set_nonblocking(true)
}

/// Waits a while for something to read, or for the end of the connection.
/// Reading does that by itself where it can.
#[cfg(not(windows))]
fn wait_for_data(_: &TcpStream) {}

#[cfg(windows)]
fn wait_for_data(tcp: &TcpStream) {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{WSAPoll, POLLRDNORM, WSAPOLLFD};
    let mut asked = WSAPOLLFD {
        fd: tcp.as_raw_socket() as _,
        events: POLLRDNORM,
        revents: 0,
    };
    // SAFETY: It gets one entry, which lives until it returns.
    if unsafe { WSAPoll(&mut asked, 1, TURN.as_millis() as i32) } < 0 {
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl Read for Reader {
    /// Waits as long as needed. Zero bytes mean that the connection ended.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let (early, tcp, tls) = match (&mut self.0, &self.1 .0) {
            (Source::Connection(early), Way::Connection { tcp, tls }) => (early, tcp, tls),
            (Source::Part(body), Way::Part { is_closed, .. }) => loop {
                match body.read(buf, TURN) {
                    _ if is_closed.load(Ordering::SeqCst) => return Ok(0),
                    Err(error) if is_timeout(&error) => {}
                    result => return result,
                }
            },
            _ => return Err(poisoned()),
        };
        let early = early.read(buf)?;
        if early > 0 || buf.is_empty() {
            return Ok(early);
        }
        let Some(tls) = tls else {
            loop {
                wait_for_data(tcp);
                match (&*tcp).read(buf) {
                    Err(error) if is_timeout(&error) => {}
                    result => return result,
                }
            }
        };
        loop {
            // Wait for data without holding the lock, or writing would stall.
            let decrypted = match tls.lock() {
                Ok(stream) => stream.has_pending(),
                Err(_) => return Err(poisoned()),
            };
            if !decrypted {
                wait_for_data(tcp);
                match tcp.peek(&mut [0]) {
                    Err(error) if is_timeout(&error) => continue,
                    Err(error) => return Err(error),
                    Ok(_) => {}
                }
            }
            let result = tls.lock().map_err(|_| poisoned())?.read(buf);
            match result {
                Err(error) if is_timeout(&error) => {}
                result => return result,
            }
        }
    }
}

impl Writer {
    pub fn write_all(&self, mut data: &[u8]) -> io::Result<()> {
        let mut last_progress = Instant::now();
        while !data.is_empty() {
            let result = match &self.0 {
                Way::Connection { tls: Some(tls), .. } => {
                    tls.lock().map_err(|_| poisoned())?.write(data)
                }
                Way::Connection { tcp, .. } => (&*tcp).write(data),
                Way::Part { sender, .. } => {
                    let mut sender = sender.lock().map_err(|_| poisoned())?;
                    http2::send_some(&mut sender, data, TURN)
                }
            };
            match result {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(written) => {
                    data = &data[written..];
                    last_progress = Instant::now();
                }
                Err(error) if is_timeout(&error) && last_progress.elapsed() < WRITE_TIMEOUT => {
                    // Let the reading side have the lock.
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Ends the connection. Waiting reads return.
    pub fn close(&self) {
        match &self.0 {
            Way::Connection { tcp, tls } => {
                if let Some(Ok(mut stream)) = tls.as_ref().map(Mutex::try_lock) {
                    stream.close_tls();
                }
                let _ = tcp.shutdown(Shutdown::Both);
            }
            Way::Part { sender, is_closed } => {
                if is_closed.swap(true, Ordering::SeqCst) {
                    return;
                }
                // What was written before still arrives.
                if let Ok(mut sender) = sender.lock() {
                    let _ = sender.send_data(Bytes::new(), true);
                }
            }
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        // Connections end on their own, streams would be cut off.
        if let Way::Part { .. } = self.0 {
            self.close();
        }
    }
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

fn poisoned() -> io::Error {
    io::Error::other("another thread failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Target;
    use crate::net::connection::{connect, Offer, Wire};
    use std::net::TcpListener;
    use std::thread;

    /// Both ends of a connection.
    fn pair(is_tls: bool) -> (BufReader<Stream>, BufReader<Stream>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let server = thread::spawn(move || {
            let tcp = listener.accept().unwrap().0;
            if !is_tls {
                return Stream::Plain(tcp);
            }
            let authority = crate::proxy::cert::Authority::create().unwrap();
            let acceptor = authority.acceptor("127.0.0.1", false).unwrap();
            Stream::Tls(Box::new(acceptor.accept(Wire::new(tcp)).unwrap()))
        });
        let target = Target {
            host: "127.0.0.1".into(),
            port,
            is_tls,
        };
        let client = connect(&target, Duration::from_secs(5), Offer::Http1).unwrap();
        (client, BufReader::new(server.join().unwrap()))
    }

    #[test]
    fn both_directions_work_at_the_same_time() {
        const SIZE: usize = 8 * 1024 * 1024;
        for is_tls in [false, true] {
            let (a, b) = pair(is_tls);
            let ends = [split(a).unwrap(), split(b).unwrap()];
            // More data than the sockets can buffer goes both ways at once.
            let threads: Vec<_> = ends
                .into_iter()
                .flat_map(|(mut reader, writer)| {
                    let send = thread::spawn(move || {
                        writer.write_all(&vec![7; SIZE]).unwrap();
                        writer
                    });
                    let receive = thread::spawn(move || {
                        let mut data = vec![0; SIZE];
                        reader.read_exact(&mut data).unwrap();
                        assert!(data.iter().all(|b| *b == 7));
                        reader.1
                    });
                    [send, receive]
                })
                .collect();
            let writers: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
            drop(writers);
        }
    }

    #[test]
    fn a_waiting_reader_does_not_block_writing_or_closing() {
        for is_tls in [false, true] {
            let (a, b) = pair(is_tls);
            let (mut reader, writer) = split(a).unwrap();
            let (mut other, _other_writer) = split(b).unwrap();
            let waiting = thread::spawn(move || reader.read(&mut [0; 8]).unwrap_or(0));
            thread::sleep(Duration::from_millis(30));
            let started = Instant::now();
            writer.write_all(b"ping").unwrap();
            let mut data = [0; 4];
            other.read_exact(&mut data).unwrap();
            assert_eq!(&data, b"ping");
            writer.close();
            assert_eq!(waiting.join().unwrap(), 0);
            assert!(started.elapsed() < Duration::from_secs(1));
        }
    }
}
