//! Translation between the text of a message and the `http` types that the
//! HTTP/2 library works with.
//!
//! Everywhere else a message is text, `GET /path HTTP/2` with a Host header.

use std::io;

use http::header::{HeaderMap, HeaderName, HeaderValue};

use h2::ext::Protocol;

use super::message::{header, headers, status_of, Request};
use crate::models::Target;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.into())
}

/// Headers about a single HTTP/1.1 connection. Newer versions forbid them.
fn is_connection_header(name: &str, value: &str) -> bool {
    match name.to_ascii_lowercase().as_str() {
        "connection" | "keep-alive" | "proxy-connection" | "transfer-encoding" | "upgrade"
        | "http2-settings" => true,
        "te" => !value.eq_ignore_ascii_case("trailers"),
        _ => false,
    }
}

pub fn to_request(target: &Target, request: &Request) -> io::Result<http::Request<()>> {
    let scheme = if target.is_tls { "https" } else { "http" };
    let authority = match header(&request.head, "host") {
        Some(host) if !host.is_empty() => host.to_string(),
        _ => target.authority(),
    };
    let path = request.target();
    let uri = http::Uri::builder()
        .scheme(scheme)
        .authority(authority)
        .path_and_query(path)
        .build()
        .map_err(|error| {
            invalid(format!(
                "the path or the Host header cannot be sent: {error}"
            ))
        })?;
    let mut message = http::Request::builder()
        .method(request.method())
        .uri(uri)
        .body(())
        .map_err(|error| invalid(error.to_string()))?;
    let mut is_first_host = true;
    for (name, value) in headers(&request.head) {
        let is_host = name.eq_ignore_ascii_case("host");
        if is_connection_header(name, value) || is_host && std::mem::take(&mut is_first_host) {
            continue;
        }
        let (name, value) = parse_header(name, value)?;
        message.headers_mut().append(name, value);
    }
    Ok(message)
}

/// The request that opens a WebSocket in HTTP/2 (RFC 8441). Everywhere else
/// it looks like the one of HTTP/1.1.
pub fn to_socket(target: &Target, request: &Request) -> io::Result<http::Request<()>> {
    let mut message = to_request(target, request)?;
    *message.method_mut() = http::Method::CONNECT;
    // HTTP/1.1 needs this one to be sure that nobody mixed things up.
    message.headers_mut().remove("sec-websocket-key");
    let protocol = Protocol::from_static("websocket");
    message.extensions_mut().insert(protocol);
    Ok(message)
}

/// The protocol that a CONNECT request of HTTP/2 wants to speak.
pub fn protocol(request: &http::request::Parts) -> Option<&str> {
    request.extensions.get::<Protocol>().map(Protocol::as_str)
}

fn parse_header(name: &str, value: &str) -> io::Result<(HeaderName, HeaderValue)> {
    let error = || {
        invalid(format!(
            "the header \"{name}\" is only possible in HTTP/1.1"
        ))
    };
    Ok((
        HeaderName::from_bytes(name.as_bytes()).map_err(|_| error())?,
        HeaderValue::from_bytes(value.as_bytes()).map_err(|_| error())?,
    ))
}

pub fn request_head(version: &str, request: &http::request::Parts) -> String {
    let path = request
        .uri
        .path_and_query()
        .map_or("/", |path| path.as_str());
    let protocol = protocol(request);
    let method = protocol.map_or(request.method.as_str(), |_| "GET");
    let mut head = format!("{method} {path} {version}");
    let authority = request.uri.authority().map(|authority| authority.as_str());
    if let Some(authority) = authority {
        head += &format!("\r\nHost: {authority}");
    }
    if let Some(protocol) = protocol {
        head += &format!("\r\nConnection: Upgrade\r\nUpgrade: {protocol}");
    }
    let mut cookies = Vec::new();
    for (name, value) in &request.headers {
        let value = String::from_utf8_lossy(value.as_bytes());
        match name.as_str() {
            // Often sent in several parts, which only HTTP/2 and later allow.
            "cookie" => cookies.push(value.into_owned()),
            "host" if authority == Some(&*value) => {}
            name => head += &format!("\r\n{name}: {value}"),
        }
    }
    if !cookies.is_empty() {
        head += &format!("\r\ncookie: {}", cookies.join("; "));
    }
    head
}

pub fn to_response(head: &str) -> io::Result<http::Response<()>> {
    let mut message = http::Response::builder()
        .status(status_of(head))
        .body(())
        .map_err(|error| invalid(error.to_string()))?;
    for (name, value) in headers(head) {
        // A server can send names that only work in HTTP/1.1. Go without.
        if let (false, Ok((name, value))) =
            (is_connection_header(name, value), parse_header(name, value))
        {
            message.headers_mut().append(name, value);
        }
    }
    Ok(message)
}

pub fn response_head(version: &str, response: &http::response::Parts) -> String {
    format!(
        "{version} {}{}",
        response.status.as_str(),
        header_lines(&response.headers)
    )
}

/// Header lines, each with a line break in front.
pub fn header_lines(headers: &HeaderMap) -> String {
    headers
        .iter()
        .map(|(name, value)| format!("\r\n{name}: {}", String::from_utf8_lossy(value.as_bytes())))
        .collect()
}

/// Rewrites the first line of a response for an HTTP/1.1 client.
pub fn as_http1_response(head: &str) -> String {
    if head.starts_with("HTTP/1.") {
        return head.to_string();
    }
    let status = status_of(head);
    let reason = http::StatusCode::from_u16(status)
        .ok()
        .and_then(|status| status.canonical_reason())
        .unwrap_or_default();
    let rest = head.find("\r\n").map_or("", |end| &head[end..]);
    format!("HTTP/1.1 {status} {reason}{rest}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> Target {
        Target {
            host: "a.test".into(),
            port: "8443".into(),
            is_tls: true,
        }
    }

    #[test]
    fn requests_survive_the_translation() {
        let head = "GET /a?b=<`&c HTTP/2\r\nHost: b.test\r\nx-a: 1\r\nx-a: 2\r\ncookie: a=1; b=2";
        let request = |head: &str| Request {
            head: head.replace('<', ""),
            body: vec![],
        };
        let message = to_request(&target(), &request(head)).unwrap();
        assert_eq!(message.uri(), "https://b.test/a?b=`&c");
        let (parts, _) = message.into_parts();
        assert_eq!(request_head("HTTP/2", &parts), request(head).head);

        let head = "GET / HTTP/2\r\nConnection: x\r\nTransfer-Encoding: chunked\r\nTE: trailers";
        let message = to_request(&target(), &request(head)).unwrap();
        assert_eq!(message.uri().authority().unwrap(), "a.test:8443");
        assert_eq!(message.headers().len(), 1);

        let error = to_request(&target(), &request("GET / HTTP/2\r\nbad name: x")).unwrap_err();
        assert!(error.to_string().contains("bad name"));
    }

    #[test]
    fn responses_for_older_clients() {
        let head = "HTTP/2 404\r\nx: 1";
        assert_eq!(as_http1_response(head), "HTTP/1.1 404 Not Found\r\nx: 1");
        let odd = "HTTP/1.0 299 Odd";
        assert_eq!(as_http1_response(odd), odd);
    }
}
