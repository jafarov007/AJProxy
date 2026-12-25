//! Pages the proxy serves itself: help for setting up a device, and the CA
//! certificate.

use std::io::{self, Write};
use std::net::{IpAddr, SocketAddr};

use super::cert;
use crate::models::Target;
use crate::net::message::Request;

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
    let host = target.host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified() || ip == local.ip())
}

pub fn respond(client: &mut impl Write, path: &str) -> io::Result<()> {
    let path = path.split('?').next().unwrap_or("/");
    match path {
        "/" => send(
            client,
            "200 OK",
            "text/html; charset=utf-8",
            "",
            PAGE.as_bytes(),
        ),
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

const PAGE: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width">
<title>AJProxy</title>
<style>
body { margin: 0; padding: 48px 20px; background: #0d1117; color: #c9d1d9; font: 16px/1.6 system-ui, sans-serif; }
main { max-width: 600px; margin: 0 auto; }
h1 { color: #f0f6fc; font-size: 26px; margin: 0 0 8px; }
h2 { color: #f0f6fc; font-size: 17px; margin: 32px 0 4px; }
a { color: #58a6ff; }
a.button { display: inline-block; margin: 16px 0; padding: 10px 18px; border-radius: 8px; background: #1f6feb; color: #fff; text-decoration: none; font-weight: 600; }
</style>
</head>
<body>
<main>
<h1>AJProxy is running</h1>
<p>To show the HTTPS traffic of this device, it has to trust the certificate of AJProxy. Remove the certificate again when you are done testing.</p>
<a class="button" href="/cert">Download certificate</a>
<h2>Android</h2>
<p>Settings, Security, Encryption and credentials, Install a certificate, CA certificate. Apps only accept it if they allow user certificates.</p>
<h2>iPhone and iPad</h2>
<p>Install the downloaded profile in Settings, then turn it on under General, About, Certificate Trust Settings.</p>
<h2>Firefox</h2>
<p>Settings, Privacy and Security, View Certificates, Authorities, Import.</p>
<h2>Windows, macOS and Linux</h2>
<p>On the computer that runs AJProxy, use Trust on this computer in its settings.</p>
</main>
</body>
</html>
"#;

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
        let get = |path: &str| {
            let mut out = Vec::new();
            respond(&mut out, path).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert!(get("/?a").starts_with("HTTP/1.1 200 OK"));
        assert!(get("/favicon.ico").starts_with("HTTP/1.1 404"));
    }
}
