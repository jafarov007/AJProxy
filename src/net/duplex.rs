//! Reading and writing one connection from two threads.

use std::io::{self, BufReader, Cursor, ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::connection::Stream;

/// How long one side may keep the TLS session before the other gets a turn.
const TURN: Duration = Duration::from_millis(100);
const WRITE_TIMEOUT: Duration = Duration::from_secs(60);

pub struct Writer {
    tcp: TcpStream,
    /// Reading and writing change the same TLS state, so they take turns.
    /// Plain connections need no lock.
    tls: Option<Mutex<Stream>>,
}

pub struct Reader {
    /// Bytes that arrived together with the HTTP head.
    early: Cursor<Vec<u8>>,
    shared: Arc<Writer>,
}

pub fn split(connection: BufReader<Stream>) -> io::Result<(Reader, Arc<Writer>)> {
    let early = Cursor::new(connection.buffer().to_vec());
    let stream = connection.into_inner();
    let tcp = stream.tcp().try_clone()?;
    tcp.set_read_timeout(Some(TURN))?;
    tcp.set_write_timeout(Some(TURN))?;
    let tls = matches!(stream, Stream::Tls(_)).then(|| Mutex::new(stream));
    let shared = Arc::new(Writer { tcp, tls });
    Ok((
        Reader {
            early,
            shared: shared.clone(),
        },
        shared,
    ))
}

impl Read for Reader {
    /// Waits as long as needed. Zero bytes mean that the connection ended.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let early = self.early.read(buf)?;
        if early > 0 || buf.is_empty() {
            return Ok(early);
        }
        let Some(tls) = &self.shared.tls else {
            loop {
                match (&self.shared.tcp).read(buf) {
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
                match self.shared.tcp.peek(&mut [0]) {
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
            let result = match &self.tls {
                Some(tls) => tls.lock().map_err(|_| poisoned())?.write(data),
                None => (&self.tcp).write(data),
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
        if let Some(Ok(mut stream)) = self.tls.as_ref().map(Mutex::try_lock) {
            stream.close_tls();
        }
        let _ = self.tcp.shutdown(Shutdown::Both);
    }
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

fn poisoned() -> io::Error {
    io::Error::new(ErrorKind::Other, "another thread failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Target;
    use crate::net::connection::connect;
    use openssl::ssl::{SslAcceptor, SslMethod};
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
            let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
            let mut acceptor = SslAcceptor::mozilla_intermediate(SslMethod::tls()).unwrap();
            let key = cert.serialize_private_key_pem();
            let key = openssl::pkey::PKey::private_key_from_pem(key.as_bytes()).unwrap();
            let pem = cert.serialize_pem().unwrap();
            let cert = openssl::x509::X509::from_pem(pem.as_bytes()).unwrap();
            acceptor.set_private_key(&key).unwrap();
            acceptor.set_certificate(&cert).unwrap();
            Stream::Tls(Box::new(acceptor.build().accept(tcp).unwrap()))
        });
        let target = Target {
            host: "127.0.0.1".into(),
            port,
            is_tls,
        };
        let client = connect(&target, Duration::from_secs(5)).unwrap();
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
                        reader.shared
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
