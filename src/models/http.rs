use crate::grpc::message_text;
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
    /// Read when somebody asks for the first time.
    #[serde(skip)]
    pub operations: std::sync::OnceLock<Vec<crate::graphql::Operation>>,
}

impl HttpEntry {
    /// The protocol of requests that the crawler has sent.
    pub const CRAWLER: &'static str = "HTTP, sent by the crawler";

    pub fn is_crawled(&self) -> bool {
        self.protocol == Self::CRAWLER
    }

    /// The status code, or a word when no response arrived.
    pub fn status_label(&self) -> String {
        match self.status_code {
            0 => "Failed".into(),
            code => code.to_string(),
        }
    }

    pub fn raw_request(&self) -> String {
        message_text(&self.path, true, &self.request_headers, &self.request_body)
    }

    pub fn request_head(&self) -> String {
        self.request_headers.clone()
    }

    pub fn raw_response(&self) -> String {
        message_text(
            &self.path,
            false,
            &self.response_headers,
            &self.response_body,
        )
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

/// Undoes `body_as_text` for exports, the history file has plain bytes.
fn body_as_bytes<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    use base64::Engine;
    if deserializer.is_human_readable() {
        let text = String::deserialize(deserializer)?;
        let binary = text
            .strip_prefix("base64:")
            .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok());
        return Ok(binary.unwrap_or_else(|| text.into_bytes()));
    }
    Vec::deserialize(deserializer)
}

impl OutgoingRequest {
    pub fn body(&self) -> &str {
        crate::net::message::split_text(&self.draft.text).1
    }

    /// With the path, but without its query.
    pub fn url(&self) -> String {
        let path = self.draft.text.split(' ').nth(1).unwrap_or_default();
        let path = path.split('?').next().unwrap_or_default();
        format!("{}{path}", self.target.url())
    }
}

/// How a message is shown to edit it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Hash)]
pub enum MessageView {
    #[default]
    Text,
    GraphQl,
    Grpc,
    Hex,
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
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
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

    /// Both in any case, to compare them with hosts in the settings.
    pub fn host_and_port(&self) -> String {
        match self.host_name() {
            ip if ip.contains(':') => format!("[{ip}]:{}", self.port.trim()),
            host => format!("{host}:{}", self.port.trim()),
        }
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
    /// The captured request that this is.
    pub entry: Option<u32>,
    /// What the server answered.
    pub answer: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Repeater,
    Intruder,
    /// Becomes a step of a login.
    Session,
    /// Is sent as different users.
    Access,
    /// Is sent with other values, to find problems.
    Scanner,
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
    pub selected_paused_id: Option<u32>,
    pub view: MessageView,
    /// Edited messages that are still held, by id.
    pub edits: std::collections::HashMap<u32, crate::net::Draft>,
}

const TIME: &str = "%Y-%m-%d %H:%M:%S%.3f";

/// Local time as stored with captured traffic.
pub fn now() -> String {
    jiff::ZonedDateTime::now().strftime(TIME).to_string()
}

/// A stored time with the offset from UTC, as other programs expect it.
pub fn time_to_iso(time: &str) -> String {
    let zone = jiff::tz::TimeZone::system();
    jiff::civil::DateTime::strptime(TIME, time)
        .and_then(|time| time.to_zoned_datetime(zone))
        .map(|time| time.strftime("%Y-%m-%dT%H:%M:%S%.3f%:z").to_string())
        .unwrap_or_default()
}

pub fn time_from_iso(time: &str) -> Option<String> {
    let time: jiff::Timestamp = time.trim().parse().ok()?;
    let time = time.to_zoned_datetime(jiff::tz::TimeZone::system());
    Some(time.strftime(TIME).to_string())
}

/// The time for traffic of today, and the date for older traffic.
pub fn short_time(time: &str) -> &str {
    let day = |millis: i64| millis.div_euclid(24 * 60 * 60 * 1000);
    let is_today = millis(time).map(day) == Some(day(now_millis()));
    match time.split_once(' ') {
        Some((_, clock)) if is_today => clock.get(..8).unwrap_or(clock),
        Some((date, _)) => date,
        None => time,
    }
}

/// Milliseconds of a stored time, only to compare and subtract them.
pub fn millis(time: &str) -> Option<i64> {
    let bytes = time.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    let number = |range: std::ops::Range<usize>| {
        bytes.get(range)?.iter().try_fold(0_i64, |sum, digit| {
            digit
                .is_ascii_digit()
                .then(|| sum * 10 + i64::from(digit - b'0'))
        })
    };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    // Days since 1970, counting years from March so that the leap day is last.
    let shifted = if month <= 2 { year - 1 } else { year };
    let from_march = (month + 9) % 12;
    let days = 365 * shifted + shifted / 4 - shifted / 100
        + shifted / 400
        + (from_march * 306 + 5) / 10
        + day
        - 719_469;
    let seconds = number(11..13)? * 3600 + number(14..16)? * 60 + number(17..19)?;
    Some((days * 86_400 + seconds) * 1000 + number(20..23).unwrap_or(0))
}

/// The time of day of `millis`, with seconds or with minutes only.
pub fn clock(millis: i64, with_seconds: bool) -> String {
    let seconds = millis.div_euclid(1000).rem_euclid(86_400);
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    if with_seconds {
        format!("{hours:02}:{minutes:02}:{:02}", seconds % 60)
    } else {
        format!("{hours:02}:{minutes:02}")
    }
}

/// The present as `millis` counts it.
pub fn now_millis() -> i64 {
    #[cfg(test)]
    if let Some(now) = *PRETENDED_NOW.lock().unwrap() {
        return now;
    }
    millis(&now()).unwrap_or(0)
}

/// How long ago something happened. The clock stands still for pictures.
pub fn time_since(moment: std::time::Instant) -> std::time::Duration {
    #[cfg(test)]
    if PRETENDED_NOW.lock().unwrap().is_some() {
        return still().duration_since(moment);
    }
    moment.elapsed()
}

/// The moment in which the clock of the pictures stands still.
#[cfg(test)]
pub fn still() -> std::time::Instant {
    static STILL: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    *STILL.get_or_init(std::time::Instant::now)
}

#[cfg(test)]
pub static PRETENDED_NOW: std::sync::Mutex<Option<i64>> = std::sync::Mutex::new(None);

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
    fn times_can_be_subtracted() {
        let at = |time: &str| millis(time).unwrap();
        assert_eq!(at("1970-01-01 00:00:00.000"), 0);
        assert_eq!(at("2026-12-27 14:32:07.250"), 1_798_381_927_250);
        assert_eq!(
            at("2024-03-01 00:00:00") - at("2024-02-29 23:59:59.900"),
            100
        );
        assert_eq!(clock(at("2026-12-27 14:32:07.250"), true), "14:32:07");
        assert_eq!(short_time("2001-02-03 04:05:06.700"), "2001-02-03");
        assert!(short_time(&now()).len() == 8, "or it is midnight right now");
        assert_eq!(clock(at("2026-12-27 14:32:07.250"), false), "14:32");
        assert_eq!(millis("yesterday"), None);
        assert_eq!(millis("2026-xx-27 14:32:07"), None);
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
