//! CONNECT tunnels: decrypted, or passed through untouched.

use std::io::{self, BufReader, Write};
use std::net::{Shutdown, TcpStream};
use std::time::Duration;

use openssl::pkey::PKey;
use openssl::ssl::{SslAcceptor, SslMethod};
use openssl::x509::X509;

use super::{cert, filters::is_passthrough_domain, handler};
use crate::models::Target;
use crate::net::connection::Stream;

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

pub fn handle_connect(mut client: TcpStream, authority: &str, decrypt: bool) {
    let Some(target) = parse_authority(authority) else {
        let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    if !decrypt || is_passthrough_domain(&target.host) {
        pass_through(client, &target);
        return;
    }
    if client.write_all(ESTABLISHED).is_err() {
        return;
    }
    let host = target.host.trim_start_matches('[').trim_end_matches(']');
    let acceptor = match acceptor(host) {
        Ok(acceptor) => acceptor,
        Err(error) => {
            eprintln!("[AJProxy] No certificate for {host}: {error}");
            return;
        }
    };
    match acceptor.accept(client) {
        Ok(stream) => {
            handler::serve(BufReader::new(Stream::Tls(Box::new(stream))), Some(target));
        }
        // Common with certificate pinning or before the CA is trusted.
        Err(error) => eprintln!("[AJProxy] {host} refused the TLS connection: {error}"),
    }
}

fn acceptor(host: &str) -> Result<SslAcceptor, Box<dyn std::error::Error>> {
    let (cert, key) = cert::generate_leaf_cert(host)?;
    let mut builder = SslAcceptor::mozilla_intermediate(SslMethod::tls())?;
    builder.set_private_key(PKey::private_key_from_pem(key.as_bytes())?.as_ref())?;
    builder.set_certificate(X509::from_pem(cert.as_bytes())?.as_ref())?;
    Ok(builder.build())
}

fn pass_through(mut client: TcpStream, target: &Target) {
    let plain = Target {
        is_tls: false,
        ..target.clone()
    };
    let server = match crate::net::connection::connect(&plain, Duration::from_secs(600)) {
        Ok(server) => server,
        Err(_) => {
            let _ = client.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n");
            return;
        }
    };
    if client.write_all(ESTABLISHED).is_ok() {
        let _ = copy_both_ways(client, server.get_ref().tcp());
    }
}

fn copy_both_ways(client: TcpStream, server: &TcpStream) -> io::Result<()> {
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
    fn authority_keeps_the_port() {
        let parse = |a: &str| parse_authority(a).map(|t| (t.host, t.port));
        assert_eq!(parse("a.test:8443"), Some(("a.test".into(), "8443".into())));
        assert_eq!(parse("a.test"), Some(("a.test".into(), "443".into())));
        assert_eq!(parse("[::1]:9443"), Some(("[::1]".into(), "9443".into())));
        assert_eq!(parse("a.test:x"), None);
        assert_eq!(parse(":443"), None);
    }
}
