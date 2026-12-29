//! Pages the proxy serves itself: what to do first, help for setting up a
//! device, and the CA certificate. They ask nobody on the internet.

use std::io::{self, BufReader, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU8, Ordering};

use super::cert;
use super::cert_installer::how_to_install_the_tool;
use crate::models::Target;
use crate::net::connection::{Stream, Wire};
use crate::net::message::{header, read_head, Request};
use crate::theme;

const PAGE: &str = include_str!("landing/page.html");
const LOGO: &[u8] = include_bytes!("../../assets/logo/app.svg");

/// What the page suggests to try, in this order.
#[derive(Clone, Copy)]
pub enum Step {
    OpenSite,
    SeeHistory,
    Intercept,
    Repeater,
}

/// What was tried since the program has started.
static TRIED: AtomicU8 = AtomicU8::new(0);

pub fn note(step: Step) {
    TRIED.fetch_or(1 << step as u8, Ordering::Relaxed);
}

/// Clients that use the proxy reach the pages at http://ajproxy/.
const OWN_NAME: &str = "ajproxy";

/// Whether a request is meant for the proxy itself. `local` is the address
/// the client connected to. Other sites on this computer are left alone.
pub fn is_own_address(request: &Request, target: Option<&Target>, local: SocketAddr) -> bool {
    let Some(target) = target else {
        return request.target().starts_with('/');
    };
    if target.host.eq_ignore_ascii_case(OWN_NAME) {
        return true;
    }
    if target.port != local.port().to_string() {
        return false;
    }
    // Somebody opened the address of the proxy like a website.
    if request.target().starts_with('/') {
        return true;
    }
    is_here(&target.host, local)
}

/// Whether a tunnel leads to the proxy itself. `local` is the address that the
/// client connected to.
pub fn is_own_tunnel(target: &Target, local: SocketAddr) -> bool {
    target.host.eq_ignore_ascii_case(OWN_NAME)
        || target.port == local.port().to_string() && is_here(&target.host, local)
}

fn is_here(host: &str, local: SocketAddr) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified() || ip == local.ip())
}

/// Serves a client that wants one of the pages over TLS, which shows whether it
/// trusts the certificate. Those that do not are no problem, as they only ask.
pub fn serve_tls(client: TcpStream, host: &str) {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let acceptor = cert::authority().and_then(|authority| authority.acceptor(host, false));
    let Ok(acceptor) = acceptor else { return };
    if let Ok(stream) = acceptor.accept(Wire::new(client)) {
        serve(Stream::Tls(Box::new(stream)));
    }
}

/// Answers one request.
pub fn serve(client: Stream) {
    let Ok(local) = client.tcp().local_addr() else {
        return;
    };
    let mut client = BufReader::new(client);
    if let Ok(Some(head)) = read_head(&mut client) {
        let _ = respond(client.get_mut(), &head, local);
    }
}

/// A page of the proxy may read answers of its other addresses, for example over
/// TLS. Everybody else may not, or any site could tell who uses AJProxy.
fn allowed_origin(head: &str, local: SocketAddr) -> Option<&str> {
    let origin = header(head, "origin")?;
    let target = Target::from_url(origin)?;
    is_own_tunnel(&target, local).then_some(origin)
}

pub fn respond(client: &mut impl Write, head: &str, local: SocketAddr) -> io::Result<()> {
    let target = head.split_whitespace().nth(1).unwrap_or("/");
    let path = match target.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/", |at| &rest[at..]),
        None => target,
    };
    let origin = allowed_origin(head, local);
    let more = origin.map_or(String::new(), |origin| {
        format!("Access-Control-Allow-Origin: {origin}\r\n")
    });
    let path = path.split('?').next().unwrap_or("/");
    match path {
        "/" => send(
            client,
            "200 OK",
            "text/html; charset=utf-8",
            // Nobody else can put it into a page of theirs.
            "X-Frame-Options: DENY\r\n",
            crate::lang::page(PAGE).as_bytes(),
        ),
        "/ok" => send(client, "200 OK", "text/plain", &more, b"ok"),
        "/state" => {
            let tried = TRIED.load(Ordering::Relaxed);
            let steps: Vec<bool> = (0..4).map(|step| tried & 1 << step != 0).collect();
            // Nobody else has to know what this computer lacks.
            let needs = local.ip().is_loopback().then(how_to_install_the_tool);
            let state = serde_json::json!({
                "address": local.to_string(),
                "steps": steps,
                "needs": needs.flatten(),
            });
            let state = state.to_string();
            send(client, "200 OK", "application/json", "", state.as_bytes())
        }
        "/logo.svg" => send(client, "200 OK", "image/svg+xml", "", LOGO),
        "/fonts/regular.ttf" => send(client, "200 OK", FONT, "", theme::REGULAR),
        "/fonts/semi.ttf" => send(client, "200 OK", FONT, "", theme::SEMI),
        "/fonts/wide.ttf" => send(client, "200 OK", FONT, "", theme::WIDE),
        "/fonts/mono.ttf" => send(client, "200 OK", FONT, "", theme::MONO),
        "/cert" => match cert::authority().and_then(|a| Ok(a.cert.to_pem()?)) {
            Ok(pem) => send(
                client,
                "200 OK",
                "application/x-x509-ca-cert",
                "Content-Disposition: attachment; filename=\"ajproxy_ca.crt\"\r\n",
                &pem,
            ),
            Err(error) => {
                let text = format!("The CA certificate is not usable: {error}");
                send(
                    client,
                    "500 Internal Server Error",
                    "text/plain",
                    "",
                    text.as_bytes(),
                )
            }
        },
        _ => send(
            client,
            "404 Not Found",
            "text/plain",
            "",
            b"AJProxy has no such page.",
        ),
    }
}

fn send(
    client: &mut impl Write,
    status: &str,
    content_type: &str,
    headers: &str,
    body: &[u8],
) -> io::Result<()> {
    write!(
        client,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\n{headers}Content-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    client.write_all(body)?;
    client.flush()
}

const FONT: &str = "font/ttf";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_requests_for_the_proxy_get_its_pages() {
        let local: SocketAddr = "192.168.1.5:8080".parse().unwrap();
        let is_own = |url: &str, line_target: &str| {
            let head = format!("GET {line_target} HTTP/1.1");
            let request = Request {
                head,
                body: Vec::new(),
            };
            is_own_address(&request, Target::from_url(url).as_ref(), local)
        };
        assert!(is_own("http://192.168.1.5:8080", "/"));
        assert!(is_own("http://my-laptop.local:8080", "/cert"));
        assert!(is_own("http://localhost:8080/", "http://localhost:8080/"));
        assert!(is_own("http://ajproxy/", "http://ajproxy/"));
        for other in [
            "http://localhost/",
            "http://localhost:3000/cert",
            "http://192.168.1.9:8080/",
            "http://example.com:8080/",
            "http://example.com/ajproxy",
        ] {
            assert!(!is_own(other, other), "{other}");
        }
    }

    #[test]
    fn pages() {
        let local: SocketAddr = "192.168.1.5:8080".parse().unwrap();
        let get = |path: &str, origin: &str| {
            let mut out = Vec::new();
            let head = format!("GET {path} HTTP/1.1\r\nHost: a\r\nOrigin: {origin}");
            respond(&mut out, &head, local).unwrap();
            String::from_utf8_lossy(&out).into_owned()
        };
        for path in [
            "/?a",
            "http://ajproxy/",
            "http://ajproxy",
            "/state",
            "/logo.svg",
        ] {
            assert!(get(path, "null").starts_with("HTTP/1.1 200 OK"), "{path}");
        }
        assert!(get("/favicon.ico", "null").starts_with("HTTP/1.1 404"));
        for font in ["regular", "semi", "wide", "mono"] {
            assert!(get(&format!("/fonts/{font}.ttf"), "null").len() > 10_000);
            assert!(PAGE.contains(&format!("/fonts/{font}.ttf")));
        }

        // Only its own pages may read whether the certificate is trusted.
        for own in [
            "http://ajproxy",
            "http://192.168.1.5:8080",
            "https://ajproxy",
        ] {
            let line = format!("Access-Control-Allow-Origin: {own}\r\n");
            assert!(get("/ok", own).contains(&line), "{own}");
        }
        for other in [
            "https://evil.test",
            "http://192.168.1.5",
            "http://ajproxy.evil.test",
        ] {
            assert!(!get("/ok", other).contains("Access-Control"), "{other}");
            assert!(!get("/state", other).contains("Access-Control"), "{other}");
        }
    }
}
