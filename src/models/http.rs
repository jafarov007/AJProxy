#![allow(dead_code)]
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HttpEntry {
    pub id: u32,
    pub timestamp: String,
    pub method: String,
    pub host: String,
    pub path: String,
    pub url: String,
    pub status_code: u16,
    pub content_type: String,
    pub length: usize,
    pub duration_ms: u64,
    pub protocol: String,
    pub request_headers: String,
    pub request_body: String,
    pub response_headers: String,
    pub response_body: String,
}

impl HttpEntry {
    pub fn raw_request(&self) -> String {
        raw_request(&self.method, &self.path, &self.request_headers, &self.request_body)
    }

    pub fn request_head(&self) -> String {
        raw_request(&self.method, &self.path, &self.request_headers, "")
    }

    pub fn raw_response(&self) -> String {
        join_message(&self.response_headers, &self.response_body)
    }
}

/// Rebuilds the request as it appears on the wire. Captured headers usually
/// already start with the request line, so it is only added when missing.
pub fn raw_request(method: &str, path: &str, headers: &str, body: &str) -> String {
    if headers.starts_with(method) {
        join_message(headers, body)
    } else {
        join_message(&format!("{method} {path} HTTP/1.1\r\n{headers}"), body)
    }
}

/// Clients send proxies the full URL in the request line. Servers expect only
/// the path, which is what the other tools work with.
pub fn origin_form(raw: &str) -> String {
    let line_end = raw.find(['\r', '\n']).unwrap_or(raw.len());
    let mut parts = raw[..line_end].splitn(3, ' ');
    let (Some(method), Some(target), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return raw.to_string();
    };
    if target.starts_with('/') {
        return raw.to_string();
    }
    let Some((_, rest)) = target.split_once("://") else { return raw.to_string() };
    let path = match rest.find(['/', '?']) {
        Some(at) if rest[at..].starts_with('?') => format!("/{}", &rest[at..]),
        Some(at) => rest[at..].to_string(),
        None => "/".to_string(),
    };
    format!("{method} {path} {version}{}", &raw[line_end..])
}

fn join_message(head: &str, body: &str) -> String {
    format!("{}\r\n\r\n{}", head.trim_end_matches(['\r', '\n']), body)
}

/// Host, port and scheme to connect to for a captured URL.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub host: String,
    pub port: String,
    pub is_tls: bool,
}

impl Target {
    pub fn from_url(url: &str) -> Option<Self> {
        let parsed = url::Url::parse(url).ok()?;
        Some(Self {
            host: parsed.host_str()?.to_string(),
            port: parsed.port_or_known_default()?.to_string(),
            is_tls: matches!(parsed.scheme(), "https" | "wss"),
        })
    }

    pub fn url(&self) -> String {
        let (scheme, default_port) = if self.is_tls { ("https", "443") } else { ("http", "80") };
        if self.port == default_port {
            format!("{scheme}://{}", self.host)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }
}

/// A request handed from one tool to another.
#[derive(Clone, Debug)]
pub struct OutgoingRequest {
    pub target: Target,
    pub draft: crate::net::Draft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Repeater,
    Intruder,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct HeaderInjectionRule {
    pub enabled: bool,
    pub scope: String,
    pub header_name: String,
    pub header_value: String,
}

#[derive(Clone, Debug)]
pub struct InterceptRule {
    pub enabled: bool,
    pub match_type: String,
    pub pattern: String,
    pub action: String,
}

#[derive(Clone, Debug)]
pub struct InterceptState {
    pub enabled: bool,
    pub current_entry: Option<HttpEntry>,
    pub current_request: String,
    pub queue_count: usize,
    pub match_rules: Vec<InterceptRule>,
    pub show_rules_modal: bool,
    pub selected_paused_id: Option<u32>,
}

impl Default for InterceptState {
    fn default() -> Self {
        Self {
            enabled: false,
            current_entry: None,
            current_request: String::new(),
            queue_count: 0,
            match_rules: vec![],
            show_rules_modal: false,
            selected_paused_id: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_line_is_not_duplicated() {
        let with_line = raw_request("GET", "/a", "GET /a HTTP/1.1\r\nHost: x\r\n", "");
        let without_line = raw_request("GET", "/a", "Host: x", "");
        assert_eq!(with_line, "GET /a HTTP/1.1\r\nHost: x\r\n\r\n");
        assert_eq!(with_line, without_line);
    }

    #[test]
    fn origin_form_only_rewrites_full_urls() {
        let rewrite = |line: &str| origin_form(&format!("{line}\r\nReferer: http://a/b\r\n"));
        let expect = |line: &str| format!("{line}\r\nReferer: http://a/b\r\n");
        assert_eq!(rewrite("GET http://a:90/x?y=1 HTTP/1.1"), expect("GET /x?y=1 HTTP/1.1"));
        assert_eq!(rewrite("GET http://a HTTP/1.1"), expect("GET / HTTP/1.1"));
        assert_eq!(rewrite("GET http://a?q=/ HTTP/1.1"), expect("GET /?q=/ HTTP/1.1"));
        assert_eq!(rewrite("GET /r?u=http://b/ HTTP/1.1"), expect("GET /r?u=http://b/ HTTP/1.1"));
    }

    #[test]
    fn target_keeps_custom_ports() {
        let target = Target::from_url("https://example.com:8443/login").unwrap();
        assert_eq!(target.port, "8443");
        assert_eq!(target.url(), "https://example.com:8443");
        let default = Target::from_url("http://example.com/").unwrap();
        assert_eq!(default.port, "80");
        assert_eq!(default.url(), "http://example.com");
        assert_eq!(Target::from_url("not a url"), None);
    }
}
