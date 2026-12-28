//! Clients that use the proxy: curl, and WebSockets as a browser opens them.

use std::io::{self, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use openssl::ssl::{SslConnector, SslMethod};

use super::{Site, Window};
use crate::models::Target;
use crate::net::connection::{Stream, Wire};
use crate::net::duplex::{Line, Reader, Writer};
use crate::net::http2;
use crate::net::message::{header, read_head, status_of, Request};
use crate::proxy::cert::get_cert_path;
use crate::proxy::websocket::protocol::{read_ws_frame, WsRawFrame};

/// A port that no other scenario uses. Below the ones that systems give to
/// outgoing connections.
pub fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let first: u16 = std::env::var("SCENARIO_PORTS")
        .expect("scenarios need their own home folder, see src/testing/scenarios/mod.rs")
        .parse()
        .unwrap();
    loop {
        let port = first + NEXT.fetch_add(1, Ordering::Relaxed);
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub head: String,
    pub body: Vec<u8>,
    /// What curl complained about, if it did.
    pub error: String,
}

impl Answer {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.head, name)
    }
}

/// The curl of macOS cannot say in TLS 1.3 that it has no certificate, and the
/// test site asks everybody for one. For requests that go right to the site.
pub const OLD_TLS: [&str; 2] = ["--tls-max", "1.2"];

/// How long something may take. Computers of GitHub are slow and shared, so
/// there it only shows what hangs.
pub fn at_most(time: Duration) -> Duration {
    match std::env::var_os("CI") {
        Some(_) => time * 12,
        None => time,
    }
}

/// A program that most systems have. Windows and Git for Windows have a curl
/// that knows neither HTTP/2 nor certificates of its own, so there the one of
/// MSYS2 is needed. The bash of Windows is for Linux, the one of Git is not.
pub fn program(name: &str) -> Command {
    if !cfg!(windows) {
        return Command::new(name);
    }
    let folder = match name {
        "curl" => r"C:\msys64\usr\bin",
        _ => r"C:\Program Files\Git\bin",
    };
    let path = std::path::Path::new(folder).join(format!("{name}.exe"));
    assert!(path.exists(), "{} is needed", path.display());
    Command::new(path)
}

/// The file for `-K` that makes curl send this file. In an argument, the curl
/// of Windows would take the sign for a file as its own.
pub fn body_from(file: &std::path::Path) -> String {
    let path = file.display().to_string().replace('\\', "/");
    let config = format!("{path}.curl");
    std::fs::write(&config, format!("data-binary = \"@{path}\"\n")).unwrap();
    config
}

pub fn curl(args: &[&str]) -> Answer {
    let output = program("curl")
        .args([
            "-sS",
            "-i",
            "--suppress-connect-headers",
            "--max-time",
            "60",
            "--noproxy",
            "",
        ])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("curl has to be installed");
    parse(
        &output.stdout,
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    )
}

pub fn parse(mut raw: &[u8], error: String) -> Answer {
    loop {
        let Some(end) = memchr::memmem::find(raw, b"\r\n\r\n") else {
            return Answer {
                status: 0,
                head: String::new(),
                body: raw.to_vec(),
                error,
            };
        };
        let head = String::from_utf8_lossy(&raw[..end]).into_owned();
        let status = status_of(&head);
        raw = &raw[end + 4..];
        if status / 100 != 1 || status == 101 {
            return Answer {
                status,
                head,
                body: raw.to_vec(),
                error,
            };
        }
    }
}

impl Window {
    pub fn proxy_args(&self) -> [String; 4] {
        let cert = get_cert_path().to_string_lossy().into_owned();
        [
            "-x".into(),
            format!("http://127.0.0.1:{}", self.port()),
            "--cacert".into(),
            cert,
        ]
    }

    /// Sends a request through the proxy. The certificate of AJProxy has to
    /// be right, as for a browser that trusts it.
    pub fn curl(&self, args: &[&str]) -> Answer {
        let own = self.proxy_args();
        let all: Vec<&str> = own
            .iter()
            .map(String::as_str)
            .chain(args.iter().copied())
            .collect();
        curl(&all)
    }

    /// Asks for pages and waits until the history has them.
    #[track_caller]
    pub fn visit(&mut self, urls: &[String]) {
        let count = self.app.history.entries.len() + urls.len();
        for url in urls {
            self.curl(&[url]);
        }
        self.wait("the requests in the history", |w| {
            w.app.history.entries.len() >= count
        });
    }

    /// The same in the background, for requests that will be held.
    pub fn curl_later(&self, args: &[&str]) -> JoinHandle<Answer> {
        let own = self.proxy_args();
        let all: Vec<String> = own
            .into_iter()
            .chain(args.iter().map(|a| a.to_string()))
            .collect();
        std::thread::spawn(move || curl(&all.iter().map(String::as_str).collect::<Vec<_>>()))
    }

    /// The newest request to a path.
    #[track_caller]
    pub fn entry(&self, path: &str) -> std::sync::Arc<crate::models::HttpEntry> {
        let entries = &self.app.history.entries;
        let found = entries.iter().rev().find(|e| e.path.starts_with(path));
        found
            .unwrap_or_else(|| panic!("no request to {path} was captured"))
            .clone()
    }
}

const PATIENCE: Duration = Duration::from_secs(20);

/// An HTTP/2 connection through the proxy.
pub struct Http2 {
    connection: http2::Connection,
    target: Target,
}

impl Http2 {
    pub fn open(window: &Window, site: &Site) -> Self {
        let stream = Socket::connect(window, site, b"\x02h2");
        Self {
            connection: http2::Connection::open(stream, PATIENCE).unwrap(),
            target: Target::from_url(&site.url("/")).unwrap(),
        }
    }

    /// The same, but only what the client has heard so far, like a page that
    /// opens a WebSocket at once.
    pub fn has_heard_of_sockets(&self) -> bool {
        self.connection.takes_sockets()
    }

    /// Whether a browser would open WebSockets in here.
    pub fn takes_sockets(&self) -> bool {
        self.connection.asks_for_sockets(PATIENCE)
    }

    pub fn socket(&self, path: &str) -> Socket {
        let request = Request {
            head: format!(
                "GET {path} HTTP/2\r\nHost: {}\r\nSec-WebSocket-Version: 13\r\n\
                 Sec-WebSocket-Extensions: permessage-deflate",
                self.target.authority()
            ),
            body: vec![],
        };
        let opened = self
            .connection
            .open_socket(&self.target, &request, PATIENCE);
        let Ok((head, body, Some(sender))) = opened else {
            panic!("the WebSocket was refused");
        };
        assert_eq!(head, "HTTP/2 200");
        let peer = None;
        let (reader, writer) = Line::Part { body, sender, peer }.split().unwrap();
        Socket { reader, writer }
    }

    /// Returns the status.
    pub fn get(&self, path: &str) -> u16 {
        let request = Request {
            head: format!("GET {path} HTTP/2\r\nHost: {}", self.target.authority()),
            body: vec![],
        };
        match self.connection.send(&self.target, &request, PATIENCE) {
            Ok((head, _)) => status_of(&head),
            Err(http2::Failure::Final(e) | http2::Failure::Unused(e)) => panic!("{e}"),
        }
    }
}

/// A page that has a WebSocket open through the proxy.
pub struct Socket {
    reader: Reader,
    writer: Arc<Writer>,
}

impl Socket {
    pub fn open(window: &Window, site: &Site, path: &str) -> Self {
        Self::open_with(window, site, path, "")
    }

    /// With more lines in the request, which end with a line break.
    pub fn open_with(window: &Window, site: &Site, path: &str, more: &str) -> Self {
        let stream = Self::connect(window, site, b"\x08http/1.1");
        Self::upgrade(BufReader::new(stream), site, path, more)
    }

    fn connect(window: &Window, site: &Site, protocols: &[u8]) -> Stream {
        let mut tcp = TcpStream::connect(("127.0.0.1", window.port())).unwrap();
        tcp.set_read_timeout(Some(PATIENCE)).unwrap();
        let host = site.host();
        write!(tcp, "CONNECT {host} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
        let mut reply = [0; 39];
        tcp.read_exact(&mut reply).unwrap();
        assert_eq!(&reply, b"HTTP/1.1 200 Connection Established\r\n\r\n");
        match site.is_tls {
            false => Stream::Plain(tcp),
            true => {
                let mut connector = SslConnector::builder(SslMethod::tls()).unwrap();
                connector.set_ca_file(get_cert_path()).unwrap();
                connector.set_alpn_protos(protocols).unwrap();
                let stream = connector
                    .build()
                    .connect("127.0.0.1", Wire::new(tcp))
                    .unwrap();
                Stream::Tls(Box::new(stream))
            }
        }
    }

    fn upgrade(mut stream: BufReader<Stream>, site: &Site, path: &str, more: &str) -> Self {
        let host = site.host();
        let head = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Extensions: permessage-deflate\r\n{more}\r\n"
        );
        stream.get_mut().write_all(head.as_bytes()).unwrap();
        let head = read_head(&mut stream).unwrap().unwrap();
        assert_eq!(status_of(&head), 101, "{head}");
        assert_eq!(
            header(&head, "sec-websocket-accept"),
            Some("s3pPLMBiTxaQ9kYGzzhZRbK+xOo=")
        );
        let (reader, writer) = Line::from(stream).split().unwrap();
        Self { reader, writer }
    }

    pub fn send(&mut self, opcode: u8, payload: &[u8]) {
        let frame = WsRawFrame {
            fin: true,
            reserved: 0,
            opcode_u8: opcode,
            mask_key: Some([9, 8, 7, 6]),
            payload: payload.to_vec(),
        };
        self.writer.write_all(&frame.to_bytes()).unwrap();
    }

    pub fn say(&mut self, text: &str) {
        self.send(1, text.as_bytes());
    }

    /// Opcode and payload of the next message.
    pub fn receive(&mut self) -> io::Result<(u8, Vec<u8>)> {
        let frame = read_ws_frame(&mut self.reader)?;
        assert!(
            frame.mask_key.is_none(),
            "servers do not mask their messages"
        );
        Ok((frame.opcode_u8, frame.payload))
    }

    #[track_caller]
    pub fn hears(&mut self, text: &str) {
        let (_, payload) = self.receive().expect("the connection ended");
        assert_eq!(String::from_utf8_lossy(&payload), text);
    }
}
