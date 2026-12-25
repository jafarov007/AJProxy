use std::io::{self, BufReader, Write};
use std::time::Duration;

use super::body::{BodyState, Framing};
use super::connection::{connect, Stream};
use super::message::{header_has_token, read_head, status_of, Request, Response};
use crate::models::Target;

/// Sends requests one after another and reuses the connection when the
/// server allows it.
pub struct Client {
    timeout: Duration,
    idle: Option<(Target, BufReader<Stream>)>,
}

/// A response whose body is still being received.
pub struct Exchange<'a> {
    pub head: String,
    body: BodyState,
    reusable: bool,
    target: Target,
    connection: Option<BufReader<Stream>>,
    client: &'a mut Client,
}

impl Client {
    pub fn new(timeout: Duration) -> Self {
        Self {
            timeout,
            idle: None,
        }
    }

    /// Sends a request and waits for the head of the response.
    pub fn start(&mut self, target: &Target, request: &Request) -> io::Result<Exchange<'_>> {
        let bytes = request.to_bytes();
        let idle = self
            .idle
            .take()
            .filter(|(t, _)| t == target)
            .map(|(_, connection)| connection);

        let mut result = None;
        if let Some(mut connection) = idle {
            // The server may have closed the idle connection in the meantime.
            // Without a single response byte it is safe to use a new one.
            match round_trip(&mut connection, &bytes) {
                Ok(Some(head)) => result = Some((connection, head)),
                Ok(None) => {}
                Err(error) if is_disconnect(&error) => {}
                Err(error) => return Err(error),
            }
        }
        let (connection, head) = match result {
            Some(found) => found,
            None => {
                let mut connection = connect(target, self.timeout)?;
                let head = round_trip(&mut connection, &bytes)?.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the server closed the connection",
                    )
                })?;
                (connection, head)
            }
        };

        let framing = Framing::of_response(request.method(), &head)?;
        let reusable = framing != Framing::UntilClose
            && head.starts_with("HTTP/1.1")
            && !header_has_token(&head, "connection", "close")
            && !header_has_token(&request.head, "connection", "close");
        Ok(Exchange {
            body: BodyState::new(framing),
            head,
            reusable,
            target: target.clone(),
            connection: Some(connection),
            client: self,
        })
    }

    pub fn send(&mut self, target: &Target, request: &Request) -> io::Result<Response> {
        let mut exchange = self.start(target, request)?;
        let body = exchange.read_to_end()?;
        Ok(Response {
            head: std::mem::take(&mut exchange.head),
            body,
        })
    }
}

impl Exchange<'_> {
    pub fn framing(&self) -> Framing {
        self.body.framing()
    }

    /// Takes over the connection after the server switched protocols.
    pub fn into_connection(mut self) -> Option<BufReader<Stream>> {
        self.connection.take()
    }

    pub fn set_read_timeout(&self, timeout: Duration) {
        if let Some(connection) = &self.connection {
            let _ = connection.get_ref().tcp().set_read_timeout(Some(timeout));
        }
    }

    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.connection {
            Some(connection) => self.body.read(connection, buf),
            None => Ok(0),
        }
    }

    pub fn read_to_end(&mut self) -> io::Result<Vec<u8>> {
        match &mut self.connection {
            Some(connection) => self.body.read_to_end(connection),
            None => Ok(Vec::new()),
        }
    }
}

impl Drop for Exchange<'_> {
    fn drop(&mut self) {
        if self.reusable && self.body.is_done() {
            self.set_read_timeout(self.client.timeout);
            self.client.idle = self.connection.take().map(|c| (self.target.clone(), c));
        }
    }
}

fn round_trip(connection: &mut BufReader<Stream>, request: &[u8]) -> io::Result<Option<String>> {
    connection.get_mut().write_all(request)?;
    connection.get_mut().flush()?;
    loop {
        let head = read_head(connection)?;
        // Interim responses such as 100 Continue come before the real one.
        if !head
            .as_deref()
            .is_some_and(|h| matches!(status_of(h), 100 | 102..=199))
        {
            return Ok(head);
        }
    }
}

fn is_disconnect(error: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        error.kind(),
        BrokenPipe | ConnectionReset | ConnectionAborted | UnexpectedEof
    )
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, Read};
    use std::net::TcpListener;
    use std::sync::mpsc::{channel, Receiver};

    /// Answers one connection per entry with the given replies and reports
    /// the raw bytes of every request.
    pub fn serve(connections: Vec<Vec<&'static [u8]>>) -> (Target, Receiver<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let (sender, receiver) = channel();
        std::thread::spawn(move || {
            for replies in connections {
                let mut stream = BufReader::new(listener.accept().unwrap().0);
                for reply in replies {
                    let mut raw = Vec::new();
                    while !raw.ends_with(b"\r\n\r\n") {
                        if stream.read_until(b'\n', &mut raw).unwrap() == 0 {
                            return;
                        }
                    }
                    let head = String::from_utf8_lossy(&raw).to_string();
                    if let Framing::Length(length) = Framing::of_request(&head).unwrap() {
                        let mut body = vec![0; length as usize];
                        stream.read_exact(&mut body).unwrap();
                        raw.extend(body);
                    }
                    sender.send(raw).unwrap();
                    stream.get_mut().write_all(reply).unwrap();
                }
            }
        });
        (
            Target {
                host: "127.0.0.1".into(),
                port,
                is_tls: false,
            },
            receiver,
        )
    }

    fn client() -> Client {
        Client::new(Duration::from_secs(5))
    }

    const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";

    #[test]
    fn request_reaches_the_server_unchanged() {
        let (target, requests) = serve(vec![vec![OK]]);
        let request = Request {
            head: "POST /a?b=c HTTP/1.1\r\nhOST: other.example\r\nX-A: 1\r\nX-A: 2\r\nContent-Length: 3".into(),
            body: vec![0, 255, 10],
        };
        let response = client().send(&target, &request).unwrap();
        assert_eq!((response.status(), response.body), (200, b"ok".to_vec()));
        assert_eq!(requests.recv().unwrap(), request.to_bytes());
    }

    #[test]
    fn connection_is_reused_and_replaced_when_closed() {
        let (target, _requests) = serve(vec![vec![OK, OK], vec![OK]]);
        let request = Request {
            head: "GET / HTTP/1.1\r\nHost: a".into(),
            body: vec![],
        };
        let mut client = client();
        for _ in 0..3 {
            assert_eq!(client.send(&target, &request).unwrap().body, b"ok");
        }
    }

    #[test]
    fn duplicate_headers_unknown_status_and_interim_responses() {
        let (target, _requests) = serve(vec![vec![
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 799 Odd\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n",
        ]]);
        let request = Request {
            head: "GET / HTTP/1.1".into(),
            body: vec![],
        };
        let response = client().send(&target, &request).unwrap();
        assert_eq!(response.status(), 799);
        assert_eq!(response.head.matches("Set-Cookie").count(), 2);
        assert_eq!(response.body, b"abc");
    }

    #[test]
    fn connection_errors_are_reported() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let target = Target {
            host: "127.0.0.1".into(),
            port: port.to_string(),
            is_tls: false,
        };
        assert!(client().send(&target, &Request::default()).is_err());
        let bad = Target {
            host: "a".into(),
            port: "x".into(),
            is_tls: false,
        };
        assert!(client().send(&bad, &Request::default()).is_err());
    }
}
