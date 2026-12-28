//! CONNECT tunnels: decrypted, or passed through untouched.

use std::io::{self, BufReader, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpStream};
use std::time::Duration;

use super::handler::{self, Tunnel};
use super::{cert, filters::is_passthrough_domain, http2, landing};
use crate::models::{Protocol, Target};
use crate::net::connection::{connect_by, Offer, Stream, Wire};
use crate::net::{upstream, Client};
use crate::problems;

const ESTABLISHED: &[u8] = b"HTTP/1.1 200 Connection Established\r\n\r\n";

/// Reads `host:port` as sent in a CONNECT request.
fn parse_authority(authority: &str) -> Option<Target> {
    let after_ipv6 = authority.rfind(']').map_or(0, |at| at + 1);
    let (host, port) = match authority[after_ipv6..].rfind(':') {
        Some(at) => (
            &authority[..after_ipv6 + at],
            &authority[after_ipv6 + at + 1..],
        ),
        None => (authority, "443"),
    };
    if host.is_empty() || port.parse::<u16>().is_err() {
        return None;
    }
    Some(Target {
        host: host.to_string(),
        port: port.to_string(),
        is_tls: true,
    })
}

pub fn handle_connect(mut client: TcpStream, authority: &str, decrypt: bool, protocol: Protocol) {
    let Some(target) = parse_authority(authority) else {
        let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let local = client.local_addr();
    let is_own = local.is_ok_and(|local| landing::is_own_tunnel(&target, local));
    if !decrypt || !is_own && is_passthrough_domain(&target.host) {
        pass_through(client, &target, None, true);
        return;
    }
    if client.write_all(ESTABLISHED).is_err() {
        return;
    }
    match detect(&client) {
        Content::Tls if is_own => landing::serve_tls(client, &target.host),
        Content::Http if is_own => landing::serve(Stream::Plain(client)),
        Content::Tls => decrypt_tls(client, target, None, protocol),
        content => serve_plain(client, content, target, None),
    }
}

/// Serves a connection that wanted to go to this address, and knows nothing
/// of a proxy.
pub fn handle_redirected(
    client: TcpStream,
    address: SocketAddr,
    decrypt: bool,
    protocol: Protocol,
) {
    let mut target = Target {
        host: match address.ip() {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{ip}]"),
        },
        port: address.port().to_string(),
        is_tls: true,
    };
    let content = detect(&client);
    if content != Content::Tls {
        serve_plain(client, content, target, Some(address));
        return;
    }
    let is_left_alone = !decrypt || is_passthrough_domain(&target.host);
    match server_name(&first_message(&client)) {
        Some(name) => target.host = name,
        None if !is_left_alone => problems::note(&format!(
            "A program did not say which host it wants at {address}, so the address is shown"
        )),
        None => {}
    }
    if is_left_alone || is_passthrough_domain(&target.host) {
        pass_through(client, &target, Some(address), false);
        return;
    }
    decrypt_tls(client, target, Some(address), protocol);
}

pub(super) fn client_for(target: &Target, address: Option<SocketAddr>) -> Client {
    let client = Client::new(handler::RESPONSE_TIMEOUT);
    match address {
        Some(address) => client.at(target, address),
        None => client,
    }
}

/// Everything but TLS.
fn serve_plain(client: TcpStream, content: Content, target: Target, address: Option<SocketAddr>) {
    let target = Target {
        is_tls: false,
        ..target
    };
    let upstream = client_for(&target, address);
    match content {
        // Browsers use tunnels for ws:// as well, not only for TLS.
        Content::Http => {
            let tunnel = Tunnel {
                target,
                upstream,
                to_http2: false,
                address,
            };
            handler::serve(BufReader::new(Stream::Plain(client)), Some(tunnel));
        }
        Content::Http2 => {
            let result = http2::serve(Stream::Plain(client), target.clone(), upstream, address);
            log_end(&target, result);
        }
        Content::Tls | Content::Other => pass_through(client, &target, address, false),
    }
}

fn decrypt_tls(client: TcpStream, target: Target, address: Option<SocketAddr>, protocol: Protocol) {
    let upstream = client_for(&target, address);
    // Offer HTTP/2 only if the server has it, too. Both sides then use the
    // same version, and nothing has to be converted.
    let use_http2 = match protocol {
        Protocol::Http1 => false,
        Protocol::Auto => offers_http2(&client),
        Protocol::Http2 => true,
    } && upstream.prefers_http2(&target).unwrap_or(false);
    let host = target.host.trim_start_matches('[').trim_end_matches(']');
    let acceptor = match cert::authority().and_then(|authority| authority.acceptor(host, use_http2))
    {
        Ok(acceptor) => acceptor,
        Err(error) => {
            problems::tell(format!("There is no certificate for {host}"), error);
            return;
        }
    };
    match acceptor.accept(Wire::new(client)) {
        Ok(stream) => {
            let stream = Stream::Tls(Box::new(stream));
            if stream.is_http2() {
                log_end(
                    &target,
                    http2::serve(stream, target.clone(), upstream, None),
                );
                return;
            }
            let tunnel = Tunnel {
                target,
                upstream,
                to_http2: use_http2,
                address: None,
            };
            handler::serve(BufReader::new(stream), Some(tunnel));
        }
        // Common with certificate pinning or before the CA is trusted.
        Err(error) => match alert_of(&error.to_string()) {
            Some(reason) => {
                let text = format!("A program refused the certificate of AJProxy for {host}");
                problems::tell_about_host(host, text, format!("Its reason: {reason}"));
            }
            // Browsers open connections in advance and leave some unused.
            None => problems::note(&format!("No TLS connection for {host}: {error}")),
        },
    }
}

/// What the other side said before it left, in an error of OpenSSL.
fn alert_of(error: &str) -> Option<&str> {
    let part = error.split(':').find(|part| part.contains(" alert "))?;
    part.split_once(" alert ").map(|(_, reason)| reason)
}

fn log_end(target: &Target, result: io::Result<()>) {
    if let Err(error) = result {
        problems::note(&format!("HTTP/2 connection to {}: {error}", target.host));
    }
}

/// Whether the client could use HTTP/2, judging by its first TLS message,
/// which is not encrypted.
fn offers_http2(client: &TcpStream) -> bool {
    const NAME: &[u8] = b"\x02h2";
    first_message(client)
        .windows(NAME.len())
        .any(|part| part == NAME)
}

/// The first TLS message, or what there is of it, without consuming it.
fn first_message(client: &TcpStream) -> Vec<u8> {
    let mut hello = vec![0; 5 + 16 * 1024];
    let mut length = 0;
    for _ in 0..200 {
        let Ok(read) = client.peek(&mut hello) else {
            break;
        };
        length = read;
        let whole = 5 + usize::from(u16::from_be_bytes([hello[3], hello[4]]));
        if read == 0 || read >= 5 && read >= whole {
            length = read.min(whole);
            break;
        }
        // The rest is still on its way.
        std::thread::sleep(Duration::from_millis(5));
    }
    hello.truncate(length);
    hello
}

/// The host that a client wants, from its first TLS message (RFC 6066).
fn server_name(hello: &[u8]) -> Option<String> {
    /// Takes what comes after a length of so many bytes.
    fn part<'a>(data: &mut &'a [u8], size: usize) -> Option<&'a [u8]> {
        let (length, rest) = data.split_at_checked(size)?;
        let length = length.iter().fold(0, |sum, b| sum << 8 | usize::from(*b));
        let (own, rest) = rest.split_at_checked(length)?;
        *data = rest;
        Some(own)
    }
    // One record with one message.
    let mut record = hello.strip_prefix(&[0x16])?.get(2..)?;
    let mut message = part(&mut record, 2)?.strip_prefix(&[1])?;
    // The version and a random number.
    let mut hello = part(&mut message, 3)?.get(34..)?;
    for size in [1, 2, 1] {
        part(&mut hello, size)?;
    }
    let mut extensions = part(&mut hello, 2)?;
    while !extensions.is_empty() {
        let (kind, rest) = extensions.split_at_checked(2)?;
        extensions = rest;
        let mut own = part(&mut extensions, 2)?;
        if kind != [0, 0] {
            continue;
        }
        let mut names = part(&mut own, 2)?.strip_prefix(&[0])?;
        let name = std::str::from_utf8(part(&mut names, 2)?).ok()?;
        let is_name = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        let is_usable = !name.is_empty() && name.len() < 254 && name.chars().all(is_name);
        return is_usable.then(|| name.to_ascii_lowercase());
    }
    None
}

#[derive(Debug, PartialEq)]
enum Content {
    Tls,
    Http,
    Http2,
    Other,
}

/// Looks at the first bytes inside a tunnel without consuming them.
fn detect(client: &TcpStream) -> Content {
    /// Clients of some protocols wait for the server to speak first.
    const PATIENCE: Duration = Duration::from_secs(3);

    let _ = client.set_read_timeout(Some(PATIENCE));
    let mut buf = [0; 8];
    for _ in 0..200 {
        let Ok(read @ 1..) = client.peek(&mut buf) else {
            return Content::Other;
        };
        if buf[0] == 0x16 {
            return Content::Tls;
        }
        if buf[..read].starts_with(b"PRI ") {
            return Content::Http2;
        }
        match http_method(&buf[..read]) {
            Some(true) => return Content::Http,
            Some(false) => return Content::Other,
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    Content::Other
}

/// Whether the bytes start an HTTP request. `None` means too short to tell.
fn http_method(start: &[u8]) -> Option<bool> {
    const METHODS: [&[u8]; 10] = [
        // Starts HTTP/2 and is recognized before this matters.
        b"PRI ",
        b"GET ",
        b"POST ",
        b"PUT ",
        b"HEAD ",
        b"DELETE ",
        b"OPTIONS ",
        b"PATCH ",
        b"TRACE ",
        b"CONNECT",
    ];
    if METHODS.iter().any(|m| start.starts_with(m)) {
        return Some(true);
    }
    if METHODS.iter().any(|m| m.starts_with(start)) {
        return None;
    }
    Some(false)
}

/// Copies bytes in both directions. `announce` tells the client that the
/// tunnel is ready.
fn pass_through(
    mut client: TcpStream,
    target: &Target,
    address: Option<SocketAddr>,
    announce: bool,
) {
    let plain = Target {
        is_tls: false,
        ..target.clone()
    };
    const PATIENCE: Duration = Duration::from_secs(600);
    let server = upstream::route(&plain)
        .and_then(|route| connect_by(&route, &plain, address, PATIENCE, Offer::Http1));
    let server = match server {
        Ok(server) => server,
        Err(error) => {
            problems::note(&format!("No connection to {}: {error}", target.host));
            if announce {
                let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
            }
            return;
        }
    };
    if !announce || client.write_all(ESTABLISHED).is_ok() {
        let _ = copy_both_ways(client, server.get_ref().tcp());
    }
}

fn copy_both_ways(client: TcpStream, server: &TcpStream) -> io::Result<()> {
    // Idle connections such as SSH sessions stay open.
    client.set_read_timeout(None)?;
    server.set_read_timeout(None)?;

    fn copy(mut from: TcpStream, mut to: TcpStream) {
        let _ = io::copy(&mut from, &mut to);
        let _ = to.shutdown(Shutdown::Write);
    }
    let (client_reader, server_writer) = (client.try_clone()?, server.try_clone()?);
    let server_reader = server.try_clone()?;
    let upload = std::thread::spawn(move || copy(client_reader, server_writer));
    copy(server_reader, client);
    let _ = upload.join();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_is_told_from_other_protocols() {
        assert_eq!(http_method(b"GET /x H"), Some(true));
        assert_eq!(http_method(b"PO"), None);
        assert_eq!(http_method(b"SSH-2.0-"), Some(false));
        assert_eq!(http_method(b"GETX"), Some(false));
    }

    #[test]
    fn alerts_are_told_from_other_errors() {
        let error = "error:0A000418:SSL routines:ssl3_read_bytes:tlsv1 alert unknown ca:rec.c:910:SSL alert number 48";
        assert_eq!(alert_of(error), Some("unknown ca"));
        assert_eq!(alert_of("the handshake failed: unexpected EOF"), None);
    }

    #[test]
    fn the_name_is_in_the_first_message() {
        use openssl::ssl::{SslConnector, SslMethod};
        use std::net::TcpListener;
        let hello = |name: &'static str, is_named: bool| {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let client = std::thread::spawn(move || {
                let tcp = TcpStream::connect(address).unwrap();
                let builder = SslConnector::builder(SslMethod::tls()).unwrap();
                let config = builder.build().configure().unwrap();
                let config = config.use_server_name_indication(is_named);
                assert!(config.connect(name, tcp).is_err());
            });
            let server = listener.accept().unwrap().0;
            let hello = first_message(&server);
            drop(server);
            client.join().unwrap();
            hello
        };
        let own = hello("Shop.test", true);
        assert_eq!(server_name(&own).as_deref(), Some("shop.test"));
        assert_eq!(server_name(&hello("shop.test", false)), None);
        // Whatever else comes, it is only no name.
        for end in 0..own.len() {
            assert_eq!(server_name(&own[..end]), None);
        }
        for at in 0..own.len() {
            for new in [0, 1, 0x7F, 0xFF] {
                let mut broken = own.clone();
                broken[at] = new;
                let _ = server_name(&broken);
            }
        }
    }

    #[test]
    fn authority_keeps_the_port() {
        let parse = |a: &str| parse_authority(a).map(|t| (t.host, t.port));
        assert_eq!(parse("a.test:8443"), Some(("a.test".into(), "8443".into())));
        assert_eq!(parse("a.test"), Some(("a.test".into(), "443".into())));
        assert_eq!(parse("[::1]:9443"), Some(("[::1]".into(), "9443".into())));
        assert_eq!(parse("a.test:x"), None);
        assert_eq!(parse(":443"), None);
    }
}
