//! Another proxy that carries all connections, if the user has chosen one.
//!
//! A connection never goes out directly because something is wrong with the
//! chosen proxy. It fails instead, as the server must not see who is there.

use std::io::{self, BufReader, Read, Write};
use std::net::{IpAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;

use super::hosts;
use super::message::{header, read_head, status_of, Request};
use crate::models::{ProxyKind, Target, UpstreamProxy};

/// The proxy has to reach the server in this time.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

static CHOSEN: Mutex<Option<Chosen>> = Mutex::new(None);

struct Chosen {
    settings: UpstreamProxy,
    own_ports: Vec<u16>,
    proxy: Result<Arc<Proxy>, String>,
    direct: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Proxy {
    kind: ProxyKind,
    host: String,
    port: u16,
    user: String,
    password: String,
}

/// How to get to a server.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Direct,
    /// The proxy only passes bytes on.
    Tunnel(Arc<Proxy>),
    /// The proxy reads the requests, as is usual without TLS.
    Forward(Arc<Proxy>),
}

/// `own_ports` are the ones that AJProxy itself listens on.
pub fn choose(settings: &UpstreamProxy, own_ports: &[u16]) {
    let mut chosen = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    if !settings.enabled {
        *chosen = None;
        return;
    }
    if chosen
        .as_ref()
        .is_some_and(|c| c.settings == *settings && c.own_ports == own_ports)
    {
        return;
    }
    *chosen = Some(Chosen {
        settings: settings.clone(),
        own_ports: own_ports.to_vec(),
        proxy: Proxy::new(settings, own_ports).map(Arc::new),
        direct: settings
            .direct_hosts
            .split(',')
            .map(|host| host.trim().to_lowercase())
            .filter(|host| !host.is_empty())
            .collect(),
    });
}

/// What is wrong with the settings.
pub fn problem() -> Option<String> {
    let chosen = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    chosen.as_ref()?.proxy.as_ref().err().cloned()
}

/// The way for connections that do not only carry plain requests.
pub fn route(target: &Target) -> io::Result<Route> {
    let chosen = CHOSEN.lock().unwrap_or_else(|e| e.into_inner());
    let Some(chosen) = chosen.as_ref() else {
        return Ok(Route::Direct);
    };
    let host = target.host_and_port();
    if chosen.direct.iter().any(|own| hosts::matches(own, &host)) {
        return Ok(Route::Direct);
    }
    match &chosen.proxy {
        Ok(proxy) => Ok(Route::Tunnel(proxy.clone())),
        Err(problem) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("upstream proxy: {problem}"),
        )),
    }
}

/// The way for a single request with HTTP/1.
pub fn route_of_request(target: &Target, request: &Request) -> io::Result<Route> {
    Ok(match route(target)? {
        Route::Tunnel(proxy)
            if proxy.kind == ProxyKind::Http
                && !target.is_tls
                && header(&request.head, "upgrade").is_none() =>
        {
            Route::Forward(proxy)
        }
        route => route,
    })
}

/// Splits `host:port`, also with an IPv6 address in brackets.
fn split_address(address: &str) -> Option<(String, u16)> {
    let (host, port) = address.trim().rsplit_once(':')?;
    let port = port.parse().ok().filter(|port| *port != 0)?;
    let is_bracketed = host.starts_with('[') && host.ends_with(']');
    let host = match is_bracketed {
        true => &host[1..host.len() - 1],
        false => host,
    };
    let is_valid = !host.is_empty()
        && (is_bracketed || !host.contains(':'))
        && !host.contains(|c: char| c.is_whitespace() || matches!(c, '/' | '@' | '[' | ']'));
    is_valid.then(|| (host.to_string(), port))
}

impl Proxy {
    fn new(settings: &UpstreamProxy, own_ports: &[u16]) -> Result<Self, String> {
        let (host, port) = split_address(&settings.address)
            .ok_or("The address has to look like proxy.example.com:8080")?;
        let is_here = host.eq_ignore_ascii_case("localhost")
            || host
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified());
        if is_here && own_ports.contains(&port) {
            return Err("This is the address of AJProxy itself".into());
        }
        let too_long = settings.user.len() > 255 || settings.password.len() > 255;
        if settings.kind == ProxyKind::Socks5 && too_long {
            return Err("SOCKS5 has no names or passwords with more than 255 bytes".into());
        }
        if settings.kind == ProxyKind::Http && settings.user.contains(':') {
            return Err("The user name cannot contain a colon".into());
        }
        Ok(Self {
            kind: settings.kind,
            host,
            port,
            user: settings.user.clone(),
            password: settings.password.clone(),
        })
    }

    pub fn addresses(&self) -> io::Result<impl Iterator<Item = std::net::SocketAddr>> {
        (self.host.as_str(), self.port).to_socket_addrs()
    }

    /// Makes clear who has a problem, as the request names somebody else.
    pub fn explain(&self, error: io::Error) -> io::Error {
        let (host, port) = (&self.host, self.port);
        io::Error::new(
            error.kind(),
            format!("upstream proxy {host}:{port}: {error}"),
        )
    }

    fn credentials(&self) -> Option<String> {
        if self.user.is_empty() && self.password.is_empty() {
            return None;
        }
        let pair = format!("{}:{}", self.user, self.password);
        let pair = base64::engine::general_purpose::STANDARD.encode(pair);
        Some(format!("Proxy-Authorization: Basic {pair}\r\n"))
    }

    /// Asks the proxy to connect to the target.
    pub fn open_tunnel(&self, stream: &TcpStream, target: &Target) -> io::Result<()> {
        stream.set_read_timeout(Some(ANSWER_TIMEOUT))?;
        stream.set_write_timeout(Some(ANSWER_TIMEOUT))?;
        let port: u16 =
            target.port.trim().parse().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "the port is not a number")
            })?;
        match self.kind {
            ProxyKind::Http => self.connect_http(stream, target.host_name(), port),
            ProxyKind::Socks5 => self.connect_socks(stream, target.host_name(), port),
        }
        .map_err(|error| match error.kind() {
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => {
                io::Error::new(io::ErrorKind::TimedOut, "no answer in time")
            }
            io::ErrorKind::UnexpectedEof => {
                io::Error::new(error.kind(), "it closed the connection")
            }
            _ => error,
        })
        .map_err(|error| self.explain(error))
    }

    fn connect_http(&self, mut stream: &TcpStream, host: &str, port: u16) -> io::Result<()> {
        let authority = match host.contains(':') {
            true => format!("[{host}]:{port}"),
            false => format!("{host}:{port}"),
        };
        let credentials = self.credentials().unwrap_or_default();
        let request =
            format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n{credentials}\r\n");
        stream.write_all(request.as_bytes())?;
        // Byte by byte, as what follows already belongs to the server.
        let head = read_head(&mut BufReader::with_capacity(1, stream))?
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        match status_of(&head) {
            200..=299 => Ok(()),
            407 if self.credentials().is_none() => {
                Err(io::Error::other("it asks for a user name and password"))
            }
            407 => Err(io::Error::other("it refused the user name or password")),
            _ => {
                let line = head.lines().next().unwrap_or_default();
                Err(io::Error::other(format!("it answered \"{line}\"")))
            }
        }
    }

    /// RFC 1928, and RFC 1929 for the password.
    fn connect_socks(&self, mut stream: &TcpStream, host: &str, port: u16) -> io::Result<()> {
        let read = |buf: &mut [u8]| (&*stream).read_exact(buf);
        let has_password = !self.user.is_empty() || !self.password.is_empty();
        let hello: &[u8] = match has_password {
            true => &[5, 2, 0, 2],
            false => &[5, 1, 0],
        };
        stream.write_all(hello)?;
        let mut choice = [0; 2];
        read(&mut choice)?;
        match choice {
            [5, 0] => {}
            [5, 2] if has_password => {
                let mut login = vec![1, self.user.len() as u8];
                login.extend_from_slice(self.user.as_bytes());
                login.push(self.password.len() as u8);
                login.extend_from_slice(self.password.as_bytes());
                stream.write_all(&login)?;
                let mut result = [0; 2];
                read(&mut result)?;
                if result[1] != 0 {
                    return Err(io::Error::other("it refused the user name or password"));
                }
            }
            [5, 255] if !has_password => {
                return Err(io::Error::other("it asks for a user name and password"));
            }
            [5, _] => return Err(io::Error::other("it has no way to log in that is known")),
            _ => return Err(io::Error::other("it does not speak SOCKS5")),
        }

        let mut request = vec![5, 1, 0];
        match host.parse() {
            Ok(IpAddr::V4(ip)) => {
                request.push(1);
                request.extend_from_slice(&ip.octets());
            }
            Ok(IpAddr::V6(ip)) => {
                request.push(4);
                request.extend_from_slice(&ip.octets());
            }
            Err(_) => {
                let length = u8::try_from(host.len()).map_err(|_| {
                    io::Error::new(io::ErrorKind::InvalidInput, "the host name is too long")
                })?;
                request.extend_from_slice(&[3, length]);
                request.extend_from_slice(host.as_bytes());
            }
        }
        request.extend_from_slice(&port.to_be_bytes());
        stream.write_all(&request)?;

        let mut answer = [0; 4];
        read(&mut answer)?;
        if answer[0] != 5 {
            return Err(io::Error::other("it does not speak SOCKS5"));
        }
        if answer[1] != 0 {
            return Err(io::Error::other(match answer[1] {
                2 => "its rules forbid this connection",
                3 => "it cannot reach the network of the server",
                4 => "it cannot reach the server",
                5 => "the server refused the connection",
                6 => "the server did not answer",
                _ => "it could not connect to the server",
            }));
        }
        // The address that it uses, which nobody needs.
        let length = match answer[3] {
            1 => 4,
            4 => 16,
            3 => {
                let mut length = [0];
                read(&mut length)?;
                length[0] as usize
            }
            _ => return Err(io::Error::other("its answer makes no sense")),
        };
        read(&mut vec![0; length + 2])
    }

    /// The request as a proxy wants it: with the whole address.
    pub fn address_request(&self, target: &Target, request: &Request) -> Vec<u8> {
        let (line, headers) = request
            .head
            .split_once("\r\n")
            .unwrap_or((&request.head, ""));
        let mut parts = line.splitn(3, ' ');
        let line = match (parts.next(), parts.next(), parts.next()) {
            (Some(method), Some("*"), Some(version)) => {
                format!("{method} {} {version}", target.url())
            }
            (Some(method), Some(path), Some(version)) if path.starts_with('/') => {
                format!("{method} {}{path} {version}", target.url())
            }
            _ => line.to_string(),
        };
        let credentials = self.credentials().unwrap_or_default();
        let separator = if headers.is_empty() { "" } else { "\r\n" };
        let head = match credentials.trim_end() {
            "" => format!("{line}{separator}{headers}"),
            credentials => format!("{line}\r\n{credentials}{separator}{headers}"),
        };
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(b"\r\n\r\n");
        bytes.extend_from_slice(&request.body);
        bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn proxy(kind: ProxyKind, user: &str, password: &str) -> Proxy {
        let settings = UpstreamProxy {
            kind,
            address: "proxy.test:3128".into(),
            user: user.into(),
            password: password.into(),
            ..Default::default()
        };
        Proxy::new(&settings, &[]).unwrap()
    }

    fn target(host: &str) -> Target {
        Target {
            host: host.into(),
            port: "443".into(),
            is_tls: true,
        }
    }

    /// Plays the proxy: expects bytes and answers, one after the other.
    fn talk(proxy: &Proxy, target: &Target, script: &[(&[u8], &[u8])]) -> Result<(), String> {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut far = listener.accept().unwrap().0;
        std::thread::scope(|scope| {
            scope.spawn(move || {
                for (expected, answer) in script {
                    let mut got = vec![0; expected.len()];
                    far.read_exact(&mut got).unwrap();
                    assert_eq!(got, *expected);
                    far.write_all(answer).unwrap();
                }
            });
            let result = proxy.open_tunnel(&near, target).map_err(|e| e.to_string());
            if result.is_ok() {
                // The first words of the server are still there.
                let mut rest = String::new();
                (&near).read_to_string(&mut rest).unwrap();
                assert_eq!(rest, "SSH-2.0");
            }
            result
        })
    }

    #[test]
    fn addresses_are_understood() {
        let of = |text: &str| split_address(text).map(|(host, port)| format!("{host} {port}"));
        assert_eq!(of(" proxy.test:3128 ").unwrap(), "proxy.test 3128");
        assert_eq!(of("[::1]:1080").unwrap(), "::1 1080");
        for wrong in [
            "",
            "a",
            "a:",
            ":1",
            "a:0",
            "a:70000",
            "::1:80",
            "http://a:80",
            "u@a:1",
            "[::1:80",
            "::1]:80",
            "a b:1",
        ] {
            assert_eq!(of(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn ajproxy_is_not_its_own_proxy() {
        let new = |address: &str| {
            let settings = UpstreamProxy {
                address: address.into(),
                ..Default::default()
            };
            Proxy::new(&settings, &[8080]).is_ok()
        };
        assert!(!new("127.0.0.1:8080") && !new("LOCALHOST:8080") && !new("[::1]:8080"));
        assert!(new("127.0.0.1:8081") && new("10.0.0.1:8080"));
    }

    #[test]
    fn logins_that_cannot_be_sent_are_refused() {
        let new = |kind, user: &str, password: &str| {
            let settings = UpstreamProxy {
                kind,
                address: "proxy.test:3128".into(),
                user: user.into(),
                password: password.into(),
                ..Default::default()
            };
            Proxy::new(&settings, &[])
        };
        let long = "x".repeat(256);
        assert!(new(ProxyKind::Socks5, &long, "").is_err());
        assert!(new(ProxyKind::Socks5, "me", &long).is_err());
        assert!(new(ProxyKind::Socks5, &long[1..], &long[1..]).is_ok());
        assert!(new(ProxyKind::Http, "me", &long).is_ok());
        assert!(new(ProxyKind::Http, "a:b", "").is_err());
        assert!(new(ProxyKind::Socks5, "a:b", "").is_ok());
        for (user, password, sent) in [("me", "", "bWU6"), ("", "pw", "OnB3")] {
            let proxy = new(ProxyKind::Http, user, password).unwrap();
            let line = format!("Proxy-Authorization: Basic {sent}\r\n");
            assert_eq!(proxy.credentials(), Some(line));
        }
    }

    #[test]
    fn http_proxies_open_tunnels() {
        let open: &[u8] = b"CONNECT a.test:443 HTTP/1.1\r\nHost: a.test:443\r\n\r\n";
        let free = proxy(ProxyKind::Http, "", "");
        let ok = b"HTTP/1.1 200 OK\r\nX: y\r\n\r\nSSH-2.0";
        assert_eq!(talk(&free, &target("a.test"), &[(open, ok)]), Ok(()));
        let six = b"CONNECT [::2]:443 HTTP/1.1\r\nHost: [::2]:443\r\n\r\n";
        assert_eq!(talk(&free, &target("[::2]"), &[(six, ok)]), Ok(()));

        let refused = talk(
            &free,
            &target("a.test"),
            &[(open, b"HTTP/1.1 407 No\r\n\r\n")],
        );
        let text = "upstream proxy proxy.test:3128: it asks for a user name and password";
        assert_eq!(refused, Err(text.into()));
        let refused = talk(
            &free,
            &target("a.test"),
            &[(open, b"HTTP/1.1 503 Busy\r\n\r\n")],
        );
        assert!(refused
            .unwrap_err()
            .ends_with("it answered \"HTTP/1.1 503 Busy\""));
        let gone = talk(&free, &target("a.test"), &[(open, b"")]);
        assert!(gone.unwrap_err().ends_with("it closed the connection"));

        let known = proxy(ProxyKind::Http, "me", "pw");
        let open = b"CONNECT a.test:443 HTTP/1.1\r\nHost: a.test:443\r\n\
                     Proxy-Authorization: Basic bWU6cHc=\r\n\r\n";
        assert_eq!(talk(&known, &target("a.test"), &[(open, ok)]), Ok(()));
        let refused = talk(
            &known,
            &target("a.test"),
            &[(open, b"HTTP/1.1 407 No\r\n\r\n")],
        );
        assert!(refused
            .unwrap_err()
            .ends_with("refused the user name or password"));
    }

    #[test]
    fn socks_proxies_open_tunnels() {
        let free = proxy(ProxyKind::Socks5, "", "");
        let hello: (&[u8], &[u8]) = (&[5, 1, 0], &[5, 0]);
        let name = b"\x05\x01\x00\x03\x06a.test\x01\xbb";
        for ok in [
            &b"\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00SSH-2.0"[..],
            b"\x05\x00\x00\x03\x03abc\x00\x00SSH-2.0",
            b"\x05\x00\x00\x04aaaabbbbccccdddd\x00\x00SSH-2.0",
        ] {
            assert_eq!(talk(&free, &target("a.test"), &[hello, (name, ok)]), Ok(()));
        }
        let four = b"\x05\x01\x00\x01\x0a\x00\x00\x07\x01\xbb";
        let refused = talk(
            &free,
            &target("10.0.0.7"),
            &[hello, (four, b"\x05\x05\x00\x01")],
        );
        assert!(refused
            .unwrap_err()
            .ends_with("the server refused the connection"));
        let refused = talk(&free, &target("a.test"), &[(&[5, 1, 0], &[5, 255])]);
        assert!(refused
            .unwrap_err()
            .ends_with("asks for a user name and password"));
        let other = talk(&free, &target("a.test"), &[(&[5, 1, 0], b"HT")]);
        assert!(other.unwrap_err().ends_with("does not speak SOCKS5"));

        let known = proxy(ProxyKind::Socks5, "me", "pw");
        let hello: (&[u8], &[u8]) = (&[5, 2, 0, 2], &[5, 2]);
        let login = b"\x01\x02me\x02pw";
        let ok = b"\x05\x00\x00\x01\x00\x00\x00\x00\x00\x00SSH-2.0";
        let script: [(&[u8], &[u8]); 3] = [hello, (login, &[1, 0]), (name, ok)];
        assert_eq!(talk(&known, &target("a.test"), &script), Ok(()));
        let refused = talk(&known, &target("a.test"), &[hello, (login, &[1, 1])]);
        assert!(refused
            .unwrap_err()
            .ends_with("refused the user name or password"));
    }

    #[test]
    fn plain_requests_get_the_whole_address() {
        let plain = Target {
            is_tls: false,
            port: "80".into(),
            ..target("a.test")
        };
        let sent = |proxy: &Proxy, head: &str| {
            let request = Request {
                head: head.into(),
                body: b"abc".to_vec(),
            };
            String::from_utf8(proxy.address_request(&plain, &request)).unwrap()
        };
        let free = proxy(ProxyKind::Http, "", "");
        assert_eq!(
            sent(&free, "GET /x?y HTTP/1.1\r\nHost: a.test"),
            "GET http://a.test/x?y HTTP/1.1\r\nHost: a.test\r\n\r\nabc"
        );
        assert_eq!(
            sent(&free, "OPTIONS * HTTP/1.1"),
            "OPTIONS http://a.test HTTP/1.1\r\n\r\nabc"
        );
        let whole = "GET http://b.test/ HTTP/1.1\r\nHost: b.test";
        assert_eq!(sent(&free, whole), format!("{whole}\r\n\r\nabc"));
        assert_eq!(
            sent(&proxy(ProxyKind::Http, "me", "pw"), "GET / HTTP/1.1\r\nHost: a.test"),
            "GET http://a.test/ HTTP/1.1\r\nProxy-Authorization: Basic bWU6cHc=\r\nHost: a.test\r\n\r\nabc"
        );
    }
}
