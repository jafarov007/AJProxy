//! HAR 1.2, the format in which browsers and other tools exchange traffic.

use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::models::{time_from_iso, time_to_iso, HttpEntry, Mark, MarkColor, Target};
use crate::net::message::{header, headers, status_of};

pub fn write<'a>(entries: impl Iterator<Item = (&'a HttpEntry, Mark)>) -> String {
    let entries: Vec<Value> = entries.map(|(entry, mark)| to_har(entry, mark)).collect();
    let file = json!({"log": {
        "version": "1.2",
        "creator": {"name": "AJProxy", "version": env!("CARGO_PKG_VERSION")},
        "entries": entries,
    }});
    serde_json::to_string_pretty(&file).unwrap_or_default()
}

/// The body as `text`, with an `encoding` if it is not text.
fn body_to(mut place: Value, body: &[u8]) -> Value {
    match std::str::from_utf8(body) {
        Ok(text) => place["text"] = text.into(),
        Err(_) => {
            let text = base64::engine::general_purpose::STANDARD.encode(body);
            place["text"] = text.into();
            place["encoding"] = "base64".into();
        }
    }
    place
}

fn pairs<'a>(pairs: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<Value> {
    pairs
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect()
}

/// The cookies in a `Cookie` header.
fn cookies(head: &str) -> Vec<Value> {
    let all = headers(head).filter(|(name, _)| name.eq_ignore_ascii_case("cookie"));
    pairs(all.flat_map(|(_, value)| value.split(';').filter_map(|c| c.trim().split_once('='))))
}

fn set_cookies(head: &str) -> Vec<Value> {
    let all = headers(head).filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"));
    pairs(all.filter_map(|(_, value)| value.split(';').next()?.trim().split_once('=')))
}

fn size(length: usize) -> i64 {
    i64::try_from(length).unwrap_or(-1)
}

fn to_har(entry: &HttpEntry, mark: Mark) -> Value {
    let (sent, received) = (&entry.request_headers, &entry.response_headers);
    let version = |head: &str, word: usize| {
        let line = head.lines().next().unwrap_or("");
        let word = line.split_whitespace().nth(word).unwrap_or("HTTP/1.1");
        word.to_string()
    };
    let query: Vec<Value> = url::Url::parse(&entry.url)
        .map(|url| {
            url.query_pairs()
                .map(|(name, value)| json!({"name": name, "value": value}))
                .collect()
        })
        .unwrap_or_default();
    let mut request = json!({
        "method": entry.method,
        "url": entry.url,
        "httpVersion": version(sent, 2),
        "cookies": cookies(sent),
        "headers": pairs(headers(sent)),
        "queryString": query,
        "headersSize": size(sent.len() + 4),
        "bodySize": size(entry.request_body.len()),
    });
    if !entry.request_body.is_empty() {
        let kind = header(sent, "content-type").unwrap_or("");
        request["postData"] = body_to(json!({"mimeType": kind}), &entry.request_body);
    }
    let reason = received.lines().next().unwrap_or("").splitn(3, ' ').nth(2);
    let content = json!({
        "size": size(entry.response_body.len()),
        "mimeType": header(received, "content-type").unwrap_or(&entry.content_type),
    });
    let response = json!({
        "status": entry.status_code,
        "statusText": reason.unwrap_or(""),
        "httpVersion": version(received, 0),
        "cookies": set_cookies(received),
        "headers": pairs(headers(received)),
        "content": body_to(content, &entry.response_body),
        "redirectURL": header(received, "location").unwrap_or(""),
        "headersSize": size(received.len() + 4),
        "bodySize": size(entry.length),
    });
    let mut har = json!({
        "startedDateTime": time_to_iso(&entry.timestamp),
        "time": entry.duration_ms,
        "request": request,
        "response": response,
        "cache": {},
        "timings": {"send": 0, "wait": entry.duration_ms, "receive": 0},
    });
    // Fields of others start with an underscore. Chrome uses the first one.
    if !entry.error.is_empty() {
        har["_error"] = entry.error.as_str().into();
    }
    if let Some(color) = mark.color {
        har["_color"] = json!(color);
    }
    if !mark.note.is_empty() {
        har["comment"] = mark.note.into();
    }
    har
}

// Files of others often leave fields out, or say `null`.

#[derive(Deserialize)]
struct File {
    log: Log,
}

#[derive(Deserialize)]
struct Log {
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    started_date_time: Option<String>,
    time: Option<f64>,
    request: Request,
    response: Option<Response>,
    comment: Option<String>,
    #[serde(rename = "_error")]
    error: Option<Value>,
    #[serde(rename = "_color")]
    color: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Request {
    method: String,
    url: String,
    http_version: Option<String>,
    headers: Option<Vec<Pair>>,
    post_data: Option<Content>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Response {
    status: Option<f64>,
    status_text: Option<String>,
    http_version: Option<String>,
    headers: Option<Vec<Pair>>,
    content: Option<Content>,
}

#[derive(Deserialize)]
struct Pair {
    name: String,
    value: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Content {
    size: Option<f64>,
    mime_type: Option<String>,
    text: Option<String>,
    encoding: Option<String>,
    params: Option<Vec<Pair>>,
}

/// Leaves out what is not HTTP, such as `data:` addresses.
pub fn read(text: &[u8]) -> Result<Vec<(HttpEntry, Mark)>, String> {
    // Some tools on Windows write a mark at the start.
    let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text);
    let file: File = serde_json::from_slice(text)
        .map_err(|error| format!("this is not a HAR file ({error})"))?;
    Ok(file.log.entries.into_iter().filter_map(from_har).collect())
}

fn version_of(name: Option<String>) -> &'static str {
    match name.unwrap_or_default().to_ascii_lowercase().as_str() {
        "h2" | "http/2" | "http/2.0" => "HTTP/2",
        "h3" | "http/3" | "http/3.0" | "h3-29" | "http/2+quic/46" => "HTTP/3",
        "http/1.0" => "HTTP/1.0",
        _ => "HTTP/1.1",
    }
}

fn header_lines(pairs: Option<Vec<Pair>>) -> String {
    let mut lines = String::new();
    for pair in pairs.unwrap_or_default() {
        // Browsers list `:path` and others of HTTP/2 as well.
        let name = pair.name.trim();
        if name.is_empty() || name.contains([':', '\r', '\n']) {
            continue;
        }
        // Chrome joins repeated headers with line breaks.
        for value in pair.value.unwrap_or_default().lines() {
            lines += &format!("\r\n{name}: {}", value.replace('\r', ""));
        }
    }
    lines
}

fn body_of(content: Content) -> Vec<u8> {
    let encoded = |text: &str| base64::engine::general_purpose::STANDARD.decode(text).ok();
    match (content.text, content.encoding, content.params) {
        (Some(text), Some(encoding), _) if encoding == "base64" => {
            encoded(&text).unwrap_or_else(|| text.into_bytes())
        }
        (Some(text), ..) => text.into_bytes(),
        (None, _, Some(params)) => {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            for param in params {
                form.append_pair(&param.name, &param.value.unwrap_or_default());
            }
            form.finish().into_bytes()
        }
        _ => Vec::new(),
    }
}

fn from_har(har: Entry) -> Option<(HttpEntry, Mark)> {
    let url = url::Url::parse(&har.request.url).ok()?;
    if !matches!(url.scheme(), "http" | "https" | "ws" | "wss") {
        return None;
    }
    let target = Target::from_url(url.as_str())?;
    let path = url[url::Position::BeforePath..url::Position::AfterQuery].to_string();
    let method: String = har.request.method.split_whitespace().collect();
    let version = version_of(har.request.http_version);
    let lines = header_lines(har.request.headers);
    let mut request_headers = format!("{method} {path} {version}");
    if header(&format!("{request_headers}{lines}"), "host").is_none() {
        request_headers += &format!("\r\nHost: {}", target.authority());
    }
    request_headers += &lines;

    let response = har.response.unwrap_or_default();
    let status_code = response.status.map_or(0, |status| status as u16);
    let content = response.content.unwrap_or_default();
    let declared = content.size.map_or(0, |size| size.max(0.0) as usize);
    let content_type = content.mime_type.clone().unwrap_or_default();
    let (mut response_headers, mut response_body) = (String::new(), vec![]);
    if status_code != 0 {
        let version = version_of(response.http_version);
        let reason = response.status_text.unwrap_or_default();
        let reason = reason.replace(['\r', '\n'], " ");
        let line = format!("{version} {status_code} {reason}");
        response_headers = line.trim_end().to_string();
        response_headers += &header_lines(response.headers);
        response_body = body_of(content);
        debug_assert_eq!(status_of(&response_headers), status_code);
    }
    let error = match har.error {
        Some(Value::String(error)) => error,
        _ if status_code == 0 => "The file has no response".into(),
        _ => String::new(),
    };
    let entry = HttpEntry {
        id: 0,
        timestamp: har
            .started_date_time
            .and_then(|time| time_from_iso(&time))
            .unwrap_or_else(crate::models::now),
        method,
        host: target.host.clone(),
        url: format!("{}{path}", target.url()),
        path,
        status_code,
        content_type: header(&response_headers, "content-type")
            .map_or(content_type, str::to_string),
        length: declared.max(response_body.len()),
        duration_ms: har.time.map_or(0, |time| time.max(0.0) as u64),
        protocol: version.to_string(),
        request_headers,
        request_body: har.request.post_data.map(body_of).unwrap_or_default(),
        response_headers,
        response_body,
        error,
        ..Default::default()
    };
    let color = har
        .color
        .and_then(|color| serde_json::from_value::<MarkColor>(color).ok());
    let note = har.comment.unwrap_or_default();
    Some((entry, Mark { color, note }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_files_can_be_read_again() {
        let entry = HttpEntry {
            timestamp: "2026-12-27 14:32:07.250".into(),
            method: "POST".into(),
            host: "a.test".into(),
            path: "/x?q=a%20b".into(),
            url: "https://a.test:8443/x?q=a%20b".into(),
            status_code: 201,
            content_type: "image/png".into(),
            length: 3,
            duration_ms: 42,
            protocol: "HTTP/2".into(),
            request_headers: "POST /x?q=a%20b HTTP/2\r\nHost: a.test:8443\r\nCookie: a=1; b=2"
                .into(),
            request_body: b"\xff\x01".to_vec(),
            response_headers: "HTTP/2 201\r\nContent-Type: image/png\r\nSet-Cookie: c=3; Path=/"
                .into(),
            response_body: vec![0xff, 0, 1],
            ..Default::default()
        };
        let mark = Mark {
            color: Some(MarkColor::Violet),
            note: "look".into(),
        };
        let failed = HttpEntry {
            status_code: 0,
            error: "no answer".into(),
            response_headers: String::new(),
            response_body: vec![],
            content_type: String::new(),
            length: 0,
            ..entry.clone()
        };
        let list = [(&entry, mark.clone()), (&failed, Mark::default())];
        let text = write(list.into_iter());
        let read = read(text.as_bytes()).unwrap();
        assert_eq!(read[0].1, mark);
        assert_eq!(read[1].1, Mark::default());
        for ((read, _), entry) in read.iter().zip([&entry, &failed]) {
            assert_eq!(json!(read), json!(entry));
        }

        let har: Value = serde_json::from_str(&text).unwrap();
        let first = &har["log"]["entries"][0];
        let two = json!([{"name": "a", "value": "1"}, {"name": "b", "value": "2"}]);
        assert_eq!(first["request"]["cookies"], two);
        assert_eq!(first["request"]["queryString"][0]["value"], "a b");
        assert_eq!(first["response"]["cookies"][0]["name"], "c");
        assert_eq!(first["response"]["content"]["encoding"], "base64");
        let time = first["startedDateTime"].as_str().unwrap();
        assert!(time.starts_with("2026-12-27T14:32:07.250"), "{time}");
        assert!(time[23..].contains(':') || time.ends_with('Z'), "{time}");
    }

    #[test]
    fn files_of_browsers_are_understood() {
        let chrome = r#"{"log": {"version": "1.2", "pages": [], "entries": [
            {"startedDateTime": "2026-12-27T11:00:00.500Z", "time": 12.7, "_priority": "High",
             "request": {"method": "GET", "url": "https://a.test/p?x=1#part", "httpVersion": "h2",
                "headers": [{"name": ":authority", "value": "a.test"}, {"name": "accept", "value": "*/*"}],
                "cookies": [], "headersSize": -1, "bodySize": 0},
             "response": {"status": 200, "statusText": "", "httpVersion": "h2",
                "headers": [{"name": "content-type", "value": "text/plain"},
                            {"name": "set-cookie", "value": "a=1\nb=2"}],
                "content": {"size": 900, "mimeType": "text/plain"}, "_transferSize": 5}},
            {"request": {"method": "GET", "url": "data:text/plain,x", "headers": []}},
            {"time": null, "comment": "",
             "request": {"method": "POST", "url": "http://b.test", "httpVersion": "",
                "headers": null, "postData": {"mimeType": "x", "params": [{"name": "a", "value": "b c"}]}},
             "response": {"status": 0, "_error": null}, "_error": "net::ERR_FAILED"}
        ]}}"#;
        let read = read(format!("\u{feff}{chrome}").as_bytes()).unwrap();
        let [(first, _), (second, mark)] = &read[..] else {
            panic!("{} entries", read.len());
        };
        assert_eq!(
            first.request_headers,
            "GET /p?x=1 HTTP/2\r\nHost: a.test\r\naccept: */*"
        );
        assert_eq!(
            first.response_headers,
            "HTTP/2 200\r\ncontent-type: text/plain\r\nset-cookie: a=1\r\nset-cookie: b=2"
        );
        assert_eq!((first.length, first.duration_ms), (900, 12));
        assert_eq!(first.url, "https://a.test/p?x=1");
        assert_eq!(
            time_to_iso(&first.timestamp).parse().ok(),
            "2026-12-27T11:00:00.5Z".parse::<jiff::Timestamp>().ok()
        );
        assert_eq!(second.request_headers, "POST / HTTP/1.1\r\nHost: b.test");
        assert_eq!(second.request_body, b"a=b+c");
        assert_eq!(
            (second.status_code, second.error.as_str()),
            (0, "net::ERR_FAILED")
        );
        assert_eq!(*mark, Mark::default());
        assert!(super::read(b"{}").is_err());
    }
}
