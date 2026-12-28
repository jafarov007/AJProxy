use std::borrow::Cow;
use std::io::{self, BufRead};

/// Largest head accepted from a peer.
const MAX_HEAD: usize = 256 * 1024;

/// Header helpers for a raw head: a start line and header lines separated by
/// CRLF, without the blank line that ends it.
pub fn headers(head: &str) -> impl Iterator<Item = (&str, &str)> {
    head.lines().skip(1).filter_map(|line| {
        let (name, value) = line.split_once(':')?;
        Some((name.trim(), value.trim()))
    })
}

pub fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    headers(head)
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, value)| value)
}

/// True when a comma separated header such as `Connection` contains `token`.
pub fn header_has_token(head: &str, name: &str, token: &str) -> bool {
    headers(head)
        .filter(|(n, _)| n.eq_ignore_ascii_case(name))
        .flat_map(|(_, value)| value.split(','))
        .any(|t| t.trim().eq_ignore_ascii_case(token))
}

/// Whether a request wants to open a WebSocket.
pub fn asks_for_websocket(head: &str) -> bool {
    header_has_token(head, "connection", "upgrade")
        && header_has_token(head, "upgrade", "websocket")
}

pub fn remove_header(head: &mut String, name: &str) {
    let kept: Vec<&str> = head
        .lines()
        .enumerate()
        .filter(|(i, line)| {
            *i == 0
                || !line
                    .split_once(':')
                    .is_some_and(|(n, _)| n.trim().eq_ignore_ascii_case(name))
        })
        .map(|(_, line)| line)
        .collect();
    *head = kept.join("\r\n");
}

/// Replaces the value of the first header called `name`, or adds it.
pub fn set_header(head: &mut String, name: &str, value: &str) {
    let mut found = false;
    let mut lines: Vec<Cow<str>> = Vec::new();
    for (i, line) in head.lines().enumerate() {
        let current = line.split_once(':').map(|(n, _)| n.trim());
        if i > 0 && current.is_some_and(|n| n.eq_ignore_ascii_case(name)) {
            if !found {
                lines.push(format!("{}: {value}", current.unwrap_or(name)).into());
            }
            found = true;
        } else {
            lines.push(line.into());
        }
    }
    if !found {
        lines.push(format!("{name}: {value}").into());
    }
    let joined = lines.join("\r\n");
    *head = joined;
}

/// Reads a head up to its blank line. Returns `None` when the peer closed the
/// connection before sending anything.
pub fn read_head(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut raw = Vec::new();
    loop {
        let start = raw.len();
        let limit = (MAX_HEAD - raw.len()) as u64 + 1;
        let read = io::Read::take(&mut *reader, limit).read_until(b'\n', &mut raw)?;
        if read == 0 {
            return if raw.is_empty() {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "connection closed inside headers",
                ))
            };
        }
        if raw.len() > MAX_HEAD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "headers are too large",
            ));
        }
        let line = &raw[start..];
        if line == b"\r\n" || line == b"\n" {
            if start == 0 {
                // Tolerate blank lines before the start line.
                raw.clear();
                continue;
            }
            raw.truncate(start);
            let text = String::from_utf8_lossy(&raw);
            return Ok(Some(text.trim_end_matches(['\r', '\n']).to_string()));
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub head: String,
    pub body: Vec<u8>,
}

impl Request {
    pub fn method(&self) -> &str {
        self.head.split_whitespace().next().unwrap_or("GET")
    }

    /// The last word of the request line, `HTTP/1.1` for example.
    pub fn version(&self) -> &str {
        let line = self.head.lines().next().unwrap_or("");
        line.split_whitespace().last().unwrap_or("")
    }

    pub fn set_version(&mut self, version: &str) {
        let end = self.head.find('\r').unwrap_or(self.head.len());
        if let Some(start) = self.head[..end].rfind(' ') {
            self.head.replace_range(start + 1..end, version);
        }
    }

    /// The request target, usually a path.
    pub fn target(&self) -> &str {
        self.head
            .lines()
            .next()
            .unwrap_or("")
            .split_whitespace()
            .nth(1)
            .unwrap_or("/")
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.head.len() + self.body.len() + 4);
        bytes.extend_from_slice(self.head.as_bytes());
        bytes.extend_from_slice(b"\r\n\r\n");
        bytes.extend_from_slice(&self.body);
        bytes
    }

    /// Makes Content-Length match the body. A chunked request keeps its framing.
    pub fn fix_content_length(&mut self) {
        let takes_body = matches!(self.method(), "POST" | "PUT" | "PATCH");
        if header_has_token(&self.head, "transfer-encoding", "chunked") {
            return;
        }
        if !self.body.is_empty() || takes_body || header(&self.head, "content-length").is_some() {
            set_header(
                &mut self.head,
                "Content-Length",
                &self.body.len().to_string(),
            );
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Response {
    pub head: String,
    pub body: Vec<u8>,
}

impl Response {
    pub fn status(&self) -> u16 {
        status_of(&self.head)
    }
}

pub fn status_of(head: &str) -> u16 {
    head.split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// A request as it is edited on screen. Text editors cannot hold arbitrary
/// bytes, so a binary body stays aside and is sent unchanged.
#[derive(Clone, Debug, Default, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub struct Draft {
    pub text: String,
    pub binary_body: Option<Vec<u8>>,
}

impl Draft {
    pub fn new(head: &str, body: &[u8]) -> Self {
        let head = head.trim_end_matches(['\r', '\n']);
        // Short messages of gRPC can look like a text, with invisible letters.
        let is_control = |b: &u8| b.is_ascii_control() && !matches!(b, b'\t' | b'\n' | b'\r');
        let is_binary = body.iter().any(is_control) && crate::grpc::is_one(head);
        match std::str::from_utf8(body) {
            Ok(body) if !is_binary => Self {
                text: format!("{head}\r\n\r\n{body}"),
                binary_body: None,
            },
            _ => Self {
                text: format!("{head}\r\n\r\n"),
                binary_body: Some(body.to_vec()),
            },
        }
    }

    /// Editors insert plain line feeds, so the head is normalized to CRLF.
    /// The body is left as typed.
    pub fn to_request(&self) -> Request {
        let (head, body) = split_text(&self.text);
        let head = head.lines().collect::<Vec<_>>().join("\r\n");
        let body = self
            .binary_body
            .clone()
            .unwrap_or_else(|| body.as_bytes().to_vec());
        Request { head, body }
    }
}

/// Splits edited text at its first blank line.
pub fn split_text(text: &str) -> (&str, &str) {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if at > 0 && matches!(line, "\n" | "\r\n") {
            return (
                text[..at].trim_end_matches(['\r', '\n']),
                &text[at + line.len()..],
            );
        }
        at += line.len();
    }
    (text.trim_end_matches(['\r', '\n']), "")
}

/// A message ready to be shown: content encodings undone, binary as hex.
/// Messages of gRPC only have names where the path is known, too.
pub fn message_text(head: &str, body: &[u8]) -> String {
    if let Some(text) = crate::grpc::readable("", false, head, body) {
        return format!("{head}\r\n\r\n{text}");
    }
    let decoded = super::body::decode_content(head, body);
    let body = decoded.as_deref().unwrap_or(body);
    match std::str::from_utf8(body) {
        Ok(text) => format!("{head}\r\n\r\n{text}"),
        Err(_) => format!(
            "{head}\r\n\r\n{}",
            hex_dump(&body[..body.len().min(64 * 1024)])
        ),
    }
}

pub fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (row, chunk) in bytes.chunks(16).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02X}")).collect();
        let text: String = chunk
            .iter()
            .map(|&b| {
                if b.is_ascii_graphic() || b == b' ' {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        out += &format!("{:04X}  {:<47}  {}\n", row * 16, hex.join(" "), text);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_keep_order_case_and_duplicates() {
        let head = "GET / HTTP/1.1\r\nhOsT: a\r\nCookie: x=1\r\nX: 1\r\nx: 2";
        let all: Vec<_> = headers(head).collect();
        assert_eq!(
            all,
            [("hOsT", "a"), ("Cookie", "x=1"), ("X", "1"), ("x", "2")]
        );
        assert_eq!(header(head, "HOST"), Some("a"));
    }

    #[test]
    fn set_and_remove_header() {
        let mut head = String::from("POST / HTTP/1.1\r\nhost: a\r\nX: 1\r\nX: 2");
        set_header(&mut head, "Host", "b");
        remove_header(&mut head, "x");
        set_header(&mut head, "New", "n");
        assert_eq!(head, "POST / HTTP/1.1\r\nhost: b\r\nNew: n");
    }

    #[test]
    fn head_is_read_up_to_the_blank_line() {
        let mut input = io::Cursor::new(b"\r\nGET / HTTP/1.1\r\nA: b\r\n\r\nbody".to_vec());
        assert_eq!(
            read_head(&mut input).unwrap().unwrap(),
            "GET / HTTP/1.1\r\nA: b"
        );
        assert_eq!(&input.get_ref()[input.position() as usize..], b"body");
        assert!(read_head(&mut io::Cursor::new(b"")).unwrap().is_none());
        assert!(read_head(&mut io::Cursor::new(b"GET / HT")).is_err());
        assert!(read_head(&mut io::Cursor::new(vec![b'a'; MAX_HEAD + 10])).is_err());
    }

    #[test]
    fn draft_round_trip_keeps_binary_bodies() {
        let body = [0u8, 159, 146, 150];
        let draft = Draft::new("POST / HTTP/1.1\r\nA: b\r\n", &body);
        assert_eq!(draft.to_request().body, body);
        let text = Draft {
            text: "POST / HTTP/1.1\nA: b\n\nx\ny".into(),
            binary_body: None,
        };
        let request = text.to_request();
        assert_eq!(request.head, "POST / HTTP/1.1\r\nA: b");
        assert_eq!(request.body, b"x\ny");
    }

    #[test]
    fn content_length_follows_the_body() {
        let mut request = Request {
            head: "POST / HTTP/1.1\r\nContent-Length: 99".into(),
            body: b"abc".to_vec(),
        };
        request.fix_content_length();
        assert_eq!(header(&request.head, "content-length"), Some("3"));
        let mut get = Request {
            head: "GET / HTTP/1.1".into(),
            body: vec![],
        };
        get.fix_content_length();
        assert_eq!(get.head, "GET / HTTP/1.1");
    }

    #[test]
    fn hex_dump_aligns_short_rows() {
        let dump = hex_dump(b"0123456789abcdef\x00Z");
        let rows: Vec<&str> = dump.lines().collect();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].ends_with("0123456789abcdef"));
        assert!(rows[1].starts_with("0010  00 5A"));
        assert_eq!(rows[1].find(".Z"), rows[0].find("0123456789abcdef"));
    }
}
