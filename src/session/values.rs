//! Puts values into requests.

use std::borrow::Cow;
use std::collections::BTreeMap;

use super::cookies::set_cookies_in;
use crate::net::message::{header, set_header, Request};

pub type Values = BTreeMap<String, String>;

/// Where a request gets a value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Spot {
    #[default]
    Header,
    Cookie,
    /// Of the URL, a form or JSON. Only where the request has one already.
    Parameter,
}

impl Spot {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Header, "Header"),
        (Self::Cookie, "Cookie"),
        (Self::Parameter, "Parameter"),
    ];
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Put {
    pub spot: Spot,
    pub name: String,
    /// A text with values, as in `Bearer {{token}}`.
    pub value: String,
}

/// Replaces `{{name}}`. Names that nobody knows stay, as they may be a part
/// of the message.
pub fn fill<'a>(text: &'a str, values: &Values, write: impl Fn(&str) -> String) -> Cow<'a, str> {
    if !text.contains("{{") {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let inside = &rest[start + 2..];
        let known = inside
            .split_once("}}")
            .and_then(|(name, after)| Some((values.get(name.trim())?, after)));
        match known {
            Some((value, after)) => {
                out.push_str(&write(value));
                rest = after;
            }
            None => {
                out.push_str("{{");
                rest = inside;
            }
        }
    }
    out.push_str(rest);
    out.into()
}

/// The names in `{{name}}`.
pub fn names_in(text: &str) -> Vec<&str> {
    let parts = text.split("{{").skip(1);
    let names = parts.filter_map(|part| Some(part.split_once("}}")?.0.trim()));
    names.filter(|name| !name.is_empty()).collect()
}

fn percent(value: &str) -> String {
    urlencoding::encode(value).into_owned()
}

/// Without the quotes around it.
fn json_text(value: &str) -> String {
    let quoted = serde_json::Value::from(value).to_string();
    quoted[1..quoted.len() - 1].to_string()
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Form,
    Json,
    Multipart,
    Other,
}

fn kind_of(request: &Request) -> Kind {
    let kind = header(&request.head, "content-type").unwrap_or("");
    let kind = kind.to_ascii_lowercase();
    match () {
        () if kind.contains("x-www-form-urlencoded") => Kind::Form,
        () if kind.contains("json") => Kind::Json,
        () if kind.contains("multipart/form-data") => Kind::Multipart,
        () => Kind::Other,
    }
}

/// Fills every `{{name}}` in a request, encoded as its place needs it.
pub fn fill_request(request: &mut Request, values: &Values) {
    let (line, rest) = match request.head.split_once("\r\n") {
        Some((line, rest)) => (line, Some(rest)),
        None => (request.head.as_str(), None),
    };
    let mut head = fill(line, values, percent).into_owned();
    if let Some(rest) = rest {
        head += "\r\n";
        // A line break would start another header.
        head += &fill(rest, values, |value| value.replace(['\r', '\n'], ""));
    }
    request.head = head;
    let kind = kind_of(request);
    let Ok(body) = std::str::from_utf8(&request.body) else {
        return;
    };
    let filled = fill(body, values, |value| match kind {
        Kind::Form => percent(value),
        Kind::Json => json_text(value),
        _ => value.to_string(),
    });
    if let Cow::Owned(filled) = filled {
        change_body(request, filled.into_bytes());
    }
}

/// The length follows the body, as long as it was right.
fn change_body(request: &mut Request, body: Vec<u8>) {
    let length = header(&request.head, "content-length").and_then(|text| text.parse().ok());
    let was_right = length == Some(request.body.len());
    request.body = body;
    if was_right {
        request.fix_content_length();
    }
}

impl Put {
    pub fn apply(&self, request: &mut Request, values: &Values) {
        // Without its value it would only do harm.
        let is_missing = |name: &str| !values.contains_key(name);
        if self.name.trim().is_empty() || names_in(&self.value).into_iter().any(is_missing) {
            return;
        }
        let name = self.name.trim();
        let value = fill(&self.value, values, str::to_string);
        let line = || value.replace(['\r', '\n'], "");
        match self.spot {
            Spot::Header => set_header(&mut request.head, name, &line()),
            Spot::Cookie => set_cookies_in(&mut request.head, &[(name.to_string(), line())]),
            Spot::Parameter => set_parameter(request, name, &value),
        }
    }
}

fn set_parameter(request: &mut Request, name: &str, value: &str) {
    let end = request.head.find('\r').unwrap_or(request.head.len());
    let line = &request.head[..end];
    if let (Some(start), Some(stop)) = (line.find('?'), line.rfind(" HTTP/")) {
        if start < stop {
            if let Some(query) = set_pair(&line[start + 1..stop], name, value) {
                request.head.replace_range(start + 1..stop, &query);
            }
        }
    }
    let kind = kind_of(request);
    let changed = match (kind, std::str::from_utf8(&request.body)) {
        (Kind::Form, Ok(body)) => set_pair(body, name, value).map(String::into_bytes),
        (Kind::Json, Ok(body)) => set_in_json(body, name, value).map(String::into_bytes),
        (Kind::Multipart, _) => set_part(&request.body, name, value),
        _ => None,
    };
    if let Some(body) = changed {
        change_body(request, body);
    }
}

fn set_pair(pairs: &str, name: &str, value: &str) -> Option<String> {
    let mut found = false;
    let changed = pairs.split('&').map(|pair| {
        let key = pair.split('=').next().unwrap_or(pair);
        let is_it = urlencoding::decode(key).is_ok_and(|key| key == name);
        found |= is_it;
        match is_it {
            true => format!("{key}={}", percent(value)),
            false => pair.to_string(),
        }
    });
    let changed = changed.collect::<Vec<_>>().join("&");
    found.then_some(changed)
}

/// Replaces the values of all keys with this name. Everything else stays as
/// it was written.
fn set_in_json(body: &str, name: &str, value: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(body.trim()).ok()?;
    let mut out = String::with_capacity(body.len());
    let mut found = false;
    let mut at = 0;
    while at < body.len() {
        if !body[at..].starts_with('"') {
            let next = body[at..].find('"').map_or(body.len(), |n| at + n);
            out.push_str(&body[at..next]);
            at = next;
            continue;
        }
        let end = at + crate::extract::value_end(&body[at..]);
        out.push_str(&body[at..end]);
        let after = &body[end..];
        let space = after.len() - after.trim_start().len();
        let is_key = after.trim_start().starts_with(':');
        let is_it =
            is_key && serde_json::from_str::<String>(&body[at..end]).is_ok_and(|key| key == name);
        at = end;
        if !is_it {
            continue;
        }
        let start = end + space + 1;
        let start = start + (body[start..].len() - body[start..].trim_start().len());
        if body[start..].starts_with(['{', '[']) {
            continue;
        }
        let stop = start + crate::extract::value_end(&body[start..]);
        out.push_str(&body[end..start]);
        out.push_str(&serde_json::Value::from(value).to_string());
        at = stop;
        found = true;
    }
    found.then_some(out)
}

fn set_part(body: &[u8], name: &str, value: &str) -> Option<Vec<u8>> {
    let wanted = format!("name=\"{name}\"");
    let mut from = 0;
    loop {
        let at = from + memchr::memmem::find(&body[from..], wanted.as_bytes())?;
        from = at + wanted.len();
        // Not the end of `filename="..."`.
        let is_whole = at > 0 && matches!(body[at - 1], b' ' | b';');
        let start = from + memchr::memmem::find(&body[from..], b"\r\n\r\n")? + 4;
        let stop = start + memchr::memmem::find(&body[start..], b"\r\n--")?;
        if is_whole {
            return Some([&body[..start], value.as_bytes(), &body[stop..]].concat());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values() -> Values {
        let pairs = [("token", "a+b/c=="), ("quote", "say \"hi\"\r\nX: y")];
        pairs
            .map(|(name, value)| (name.into(), value.into()))
            .into()
    }

    fn request(head: &str, body: &str) -> Request {
        let mut request = Request {
            head: head.replace('\n', "\r\n"),
            body: body.into(),
        };
        if !body.is_empty() {
            request.fix_content_length();
        }
        request
    }

    #[test]
    fn placeholders_are_encoded_for_their_place() {
        let mut form = request(
            "POST /x?t={{token}} HTTP/1.1\nX-Token: {{ token }}\nX-Other: {{unknown}}{{quote}}\nContent-Type: application/x-www-form-urlencoded",
            "csrf={{token}}&a={{b}}",
        );
        fill_request(&mut form, &values());
        assert_eq!(
            form.head,
            "POST /x?t=a%2Bb%2Fc%3D%3D HTTP/1.1\r\nX-Token: a+b/c==\r\nX-Other: {{unknown}}say \"hi\"X: y\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: 28"
        );
        assert_eq!(form.body, b"csrf=a%2Bb%2Fc%3D%3D&a={{b}}"[..].to_vec());
        let mut json = request(
            "POST / HTTP/1.1\nContent-Type: application/json",
            r#"{"a":"{{quote}}"}"#,
        );
        fill_request(&mut json, &values());
        assert_eq!(json.body, br#"{"a":"say \"hi\"\r\nX: y"}"#);
        // Bytes that are no text are left alone.
        let mut binary = request("POST / HTTP/1.1", "");
        binary.body = b"\xff{{token}}".to_vec();
        fill_request(&mut binary, &values());
        assert_eq!(binary.body, b"\xff{{token}}");
    }

    fn put(spot: Spot, name: &str, value: &str, mut to: Request) -> Request {
        let put = Put {
            spot,
            name: name.into(),
            value: value.into(),
        };
        put.apply(&mut to, &values());
        to
    }

    #[test]
    fn values_get_into_headers_and_cookies() {
        let plain = || request("GET / HTTP/1.1\nCookie: a=1", "");
        let head = |r: Request| r.head;
        assert_eq!(
            head(put(
                Spot::Header,
                "Authorization",
                "Bearer {{token}}",
                plain()
            )),
            "GET / HTTP/1.1\r\nCookie: a=1\r\nAuthorization: Bearer a+b/c=="
        );
        assert_eq!(
            head(put(Spot::Cookie, "t", "{{token}}", plain())),
            "GET / HTTP/1.1\r\nCookie: a=1; t=a+b/c=="
        );
        // Nothing half finished is sent.
        assert_eq!(put(Spot::Header, "A", "{{missing}}", plain()), plain());
        assert_eq!(put(Spot::Header, " ", "x", plain()), plain());
    }

    #[test]
    fn parameters_are_replaced_where_they_are() {
        let set = |head: &str, body: &str| {
            let request = put(Spot::Parameter, "csrf", "{{token}}", request(head, body));
            let length = header(&request.head, "content-length").map(str::to_string);
            if !body.is_empty() {
                assert_eq!(length.unwrap(), request.body.len().to_string());
            }
            (request.head, String::from_utf8(request.body).unwrap())
        };
        let (head, _) = set("GET /?a=1&csrf=old&csrfx=2 HTTP/1.1", "");
        assert_eq!(head, "GET /?a=1&csrf=a%2Bb%2Fc%3D%3D&csrfx=2 HTTP/1.1");
        let form =
            "POST / HTTP/1.1\nContent-Type: application/x-www-form-urlencoded; charset=utf-8";
        assert_eq!(set(form, "csrf=&b=2").1, "csrf=a%2Bb%2Fc%3D%3D&b=2");
        assert_eq!(set(form, "b=2").1, "b=2", "nothing is added");
        let json = "POST / HTTP/1.1\nContent-Type: application/json";
        assert_eq!(
            set(
                json,
                r#"{ "x": ["csrf"], "csrf" : "o\"ld", "n": {"csrf":12}, "z": 1 }"#
            )
            .1,
            r#"{ "x": ["csrf"], "csrf" : "a+b/c==", "n": {"csrf":"a+b/c=="}, "z": 1 }"#
        );
        let parts = "POST / HTTP/1.1\nContent-Type: multipart/form-data; boundary=B";
        let body = "--B\r\nContent-Disposition: form-data; name=\"f\"; filename=\"csrf\"\r\n\r\nfile\r\n--B\r\nContent-Disposition: form-data; name=\"csrf\"\r\n\r\nold\r\n--B--\r\n";
        assert_eq!(set(parts, body).1, body.replace("old", "a+b/c=="));
        assert_eq!(set("POST / HTTP/1.1", "csrf=1").1, "csrf=1");
    }

    #[test]
    fn names_are_found() {
        assert_eq!(names_in("Bearer {{ token }} {{b}} {{"), ["token", "b"]);
    }
}
