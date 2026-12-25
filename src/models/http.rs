#![allow(dead_code)]
use crate::net::message::message_text;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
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
    #[serde(serialize_with = "body_as_text", deserialize_with = "body_as_bytes")]
    pub request_body: Vec<u8>,
    pub response_headers: String,
    /// Content encodings are already undone.
    #[serde(serialize_with = "body_as_text", deserialize_with = "body_as_bytes")]
    pub response_body: Vec<u8>,
    /// Why there is no complete response. Empty when all went well.
    pub error: String,
}

impl HttpEntry {
    /// The status code, or a word when no response arrived.
    pub fn status_label(&self) -> String {
        match self.status_code {
            0 => "Failed".into(),
            code => code.to_string(),
        }
    }

    pub fn raw_request(&self) -> String {
        message_text(&self.request_headers, &self.request_body)
    }

    pub fn request_head(&self) -> String {
        self.request_headers.clone()
    }

    pub fn raw_response(&self) -> String {
        message_text(&self.response_headers, &self.response_body)
    }
}

/// Binary bodies are exported as Base64, since JSON holds only text.
fn body_as_text<S: serde::Serializer>(body: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    use base64::Engine;
    if !serializer.is_human_readable() {
        return body.serialize(serializer);
    }
    match std::str::from_utf8(body) {
        Ok(text) => serializer.serialize_str(text),
        Err(_) => serializer.serialize_str(&format!(
            "base64:{}",
            base64::engine::general_purpose::STANDARD.encode(body)
        )),
    }
}

/// Only used for the history file, exports are not read back.
fn body_as_bytes<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    Vec::deserialize(deserializer)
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
    let Some((_, rest)) = target.split_once("://") else {
        return raw.to_string();
    };
    let path = match rest.find(['/', '?']) {
        Some(at) if rest[at..].starts_with('?') => format!("/{}", &rest[at..]),
        Some(at) => rest[at..].to_string(),
        None => "/".to_string(),
    };
    format!("{method} {path} {version}{}", &raw[line_end..])
}

/// Host, port and scheme to connect to for a captured URL.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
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
        let scheme = if self.is_tls { "https" } else { "http" };
        format!("{scheme}://{}", self.authority())
    }

    /// The host without the brackets of an IPv6 address.
    pub fn host_name(&self) -> &str {
        self.host.trim().trim_matches(['[', ']'])
    }

    /// The host, and the port unless it is the usual one.
    pub fn authority(&self) -> String {
        let default_port = if self.is_tls { "443" } else { "80" };
        if self.port == default_port {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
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

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InterceptRule {
    pub enabled: bool,
    pub match_type: String,
    pub pattern: String,
    pub action: String,
}

#[derive(Default)]
pub struct InterceptState {
    pub enabled: bool,
    pub show_rules_modal: bool,
    pub selected_paused_id: Option<u32>,
    /// Edited messages that are still held, by id.
    pub edits: std::collections::HashMap<u32, crate::net::Draft>,
}

const TIME: &str = "%Y-%m-%d %H:%M:%S%.3f";

/// Local time as stored with captured traffic.
pub fn now() -> String {
    chrono::Local::now().format(TIME).to_string()
}

/// The time for traffic of today, and the date for older traffic.
pub fn short_time(time: &str) -> &str {
    let today = now();
    match time.split_once(' ') {
        Some((date, clock)) if today.starts_with(date) => clock.get(..8).unwrap_or(clock),
        Some((date, _)) => date,
        None => time,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_form_only_rewrites_full_urls() {
        let rewrite = |line: &str| origin_form(&format!("{line}\r\nReferer: http://a/b\r\n"));
        let expect = |line: &str| format!("{line}\r\nReferer: http://a/b\r\n");
        assert_eq!(
            rewrite("GET http://a:90/x?y=1 HTTP/1.1"),
            expect("GET /x?y=1 HTTP/1.1")
        );
        assert_eq!(rewrite("GET http://a HTTP/1.1"), expect("GET / HTTP/1.1"));
        assert_eq!(
            rewrite("GET http://a?q=/ HTTP/1.1"),
            expect("GET /?q=/ HTTP/1.1")
        );
        assert_eq!(
            rewrite("GET /r?u=http://b/ HTTP/1.1"),
            expect("GET /r?u=http://b/ HTTP/1.1")
        );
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
