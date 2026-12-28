//! The values of a request that could be changed to see what happens.

use std::ops::Range;

use crate::graphql;
use crate::intruder::{auto_mark, position_names};
use crate::net::message::split_text;

const MOST: usize = 200;
/// Changing these only leads to an answer about them, or locks somebody out.
const LEFT_ALONE: [&str; 6] = ["csrf", "xsrf", "token", "password", "passwd", "captcha"];
const HEADERS: [&str; 4] = [
    "User-Agent",
    "Referer",
    "X-Forwarded-For",
    "Accept-Language",
];

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Path,
    Query,
    Form,
    /// A text in JSON, without its quotes.
    JsonText,
    /// A number or a word in JSON.
    JsonOther,
    /// A text in a query of GraphQL, which is a text in JSON itself.
    GraphQl,
    Cookie,
    Header,
}

impl Kind {
    pub fn title(self) -> &'static str {
        match self {
            Self::Path => "Path",
            Self::Query => "Address",
            Self::Form => "Form",
            Self::JsonText | Self::JsonOther => "JSON",
            Self::GraphQl => "GraphQL",
            Self::Cookie => "Cookie",
            Self::Header => "Header",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub name: String,
    pub kind: Kind,
    pub is_on: bool,
    /// Where it is in the text of the request.
    range: Range<usize>,
}

/// What a value would be without the way it is written there.
fn decoded(kind: Kind, raw: &str) -> String {
    let percent = |text: &str| {
        let bytes: Vec<u8> = percent_encoding::percent_decode_str(text).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let json = |text: &str| serde_json::from_str::<String>(&format!("\"{text}\"")).ok();
    match kind {
        Kind::Path | Kind::Cookie => percent(raw),
        Kind::Query | Kind::Form => percent(&raw.replace('+', " ")),
        Kind::JsonText => json(raw).unwrap_or_else(|| raw.to_string()),
        Kind::GraphQl => {
            let once = json(raw).unwrap_or_else(|| raw.to_string());
            json(&once).unwrap_or(once)
        }
        Kind::JsonOther | Kind::Header => raw.to_string(),
    }
}

fn encoded(kind: Kind, value: &str) -> String {
    let json = |text: &str| {
        let text = serde_json::Value::from(text).to_string();
        text[1..text.len() - 1].to_string()
    };
    match kind {
        Kind::Path | Kind::Query | Kind::Form | Kind::Cookie => {
            percent_encoding::utf8_percent_encode(value, percent_encoding::NON_ALPHANUMERIC)
                .to_string()
        }
        Kind::JsonText => json(value),
        Kind::JsonOther => format!("\"{}\"", json(value)),
        Kind::GraphQl => json(&json(value)),
        Kind::Header => value.replace(['\r', '\n'], " "),
    }
}

impl Place {
    fn new(text: &str, name: impl Into<String>, kind: Kind, range: Range<usize>) -> Self {
        let name = name.into();
        let lower = name.to_lowercase();
        let is_left_alone = LEFT_ALONE.iter().any(|word| lower.contains(word));
        let is_on = match kind {
            // Most parts of a path are names of pages.
            Kind::Path => text[range.clone()].contains(|c: char| c.is_ascii_digit()),
            Kind::Cookie | Kind::Header => false,
            _ => !is_left_alone,
        };
        Self {
            name,
            kind,
            is_on,
            range,
        }
    }

    pub fn start(&self) -> usize {
        self.range.start
    }

    pub fn value(&self, text: &str) -> String {
        decoded(self.kind, text.get(self.range.clone()).unwrap_or_default())
    }

    /// The request with another value here, written as it has to be.
    pub fn put(&self, text: &str, value: &str) -> String {
        let (before, after) = (&text[..self.range.start], &text[self.range.end..]);
        format!("{before}{}{after}", encoded(self.kind, value))
    }
}

/// All values of a request, in the order in which they are written.
pub fn find(text: &str) -> Vec<Place> {
    let (head, body) = split_text(text);
    let body_start = text.len() - body.len();
    let line_end = head.find(['\r', '\n']).unwrap_or(head.len());
    let mut places = path(text, &text[..line_end]);

    // Intruder knows where values are. Its marks may be in the text already,
    // so these make room for a letter of the same length.
    let mut marked = text.replace('§', "¤");
    auto_mark(&mut marked);
    let names = position_names(&marked);
    let marks: Vec<usize> = marked.match_indices('§').map(|(at, _)| at).collect();
    let json = graphql::json_places(head, body);
    let is_json = serde_json::from_str::<serde_json::Value>(body).is_ok();
    for (i, (pair, name)) in marks.as_chunks::<2>().0.iter().zip(names).enumerate() {
        let size = '§'.len_utf8();
        let range = pair[0] - 2 * i * size..pair[1] - (2 * i + 1) * size;
        let before = &text[..range.start];
        let in_query = json.iter().any(|place| {
            let place = place.start + body_start..place.end + body_start;
            place.contains(&range.start) && text[place].starts_with('"')
        });
        let kind = match () {
            _ if range.start < line_end => Kind::Query,
            _ if !is_json => Kind::Form,
            _ if in_query && before.ends_with("\\\"") => Kind::GraphQl,
            // Another type there would only be a mistake in the query.
            _ if in_query => continue,
            _ if before.ends_with('"') => Kind::JsonText,
            _ => Kind::JsonOther,
        };
        places.push(Place::new(text, name, kind, range));
    }
    places.extend(headers(text, &text[..body_start]));
    places.sort_by_key(|place| place.range.start);
    places.truncate(MOST);
    places
}

fn path(text: &str, line: &str) -> Vec<Place> {
    let Some(start) = line.find(" /").map(|at| at + 1) else {
        return vec![];
    };
    let rest = &line[start..];
    let end = rest.find(['?', ' ']).unwrap_or(rest.len());
    let mut at = start;
    let mut places = vec![];
    let mut name = "path".to_string();
    for part in rest[..end].split('/') {
        if !part.is_empty() {
            let range = at..at + part.len();
            places.push(Place::new(text, name, Kind::Path, range));
            name = format!("after {part}");
        }
        at += part.len() + 1;
    }
    places
}

fn headers(text: &str, head: &str) -> Vec<Place> {
    let mut places = vec![];
    let mut at = 0;
    for line in head.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let line = line.trim_end();
        let Some((name, value)) = line.split_once(':').filter(|_| start > 0) else {
            continue;
        };
        let own = start + line.len() - value.trim_start().len();
        if name.eq_ignore_ascii_case("cookie") {
            let mut at = own;
            for pair in text[own..start + line.len()].split(';') {
                if let Some((name, value)) = pair.split_once('=') {
                    let from = at + pair.len() - value.len();
                    let range = from..from + value.len();
                    places.push(Place::new(text, name.trim(), Kind::Cookie, range));
                }
                at += pair.len() + 1;
            }
        } else if HEADERS.iter().any(|own| own.eq_ignore_ascii_case(name)) {
            let range = own..start + line.len();
            places.push(Place::new(text, name, Kind::Header, range));
        }
    }
    places
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(text: &str) -> Vec<(String, Kind, String, bool)> {
        let own = find(text).into_iter();
        own.map(|p| (p.name.clone(), p.kind, p.value(text), p.is_on))
            .collect()
    }

    fn own(name: &str, kind: Kind, value: &str, is_on: bool) -> (String, Kind, String, bool) {
        (name.into(), kind, value.into(), is_on)
    }

    #[test]
    fn values_are_found_with_their_ways_of_writing() {
        let text = "POST /shop/orders/1042?q=a%20b+c&§=§1 HTTP/1.1\r\nHost: a.test\r\nCookie: sid=4f%21; theme=dark\r\nUser-Agent: x y\r\n\r\ncsrf=1&name=%C3%BC";
        let expected = [
            own("path", Kind::Path, "shop", false),
            own("after shop", Kind::Path, "orders", false),
            own("after orders", Kind::Path, "1042", true),
            own("q", Kind::Query, "a b c", true),
            own("¤", Kind::Query, "§1", true),
            own("sid", Kind::Cookie, "4f!", false),
            own("theme", Kind::Cookie, "dark", false),
            own("User-Agent", Kind::Header, "x y", false),
            own("csrf", Kind::Form, "1", false),
            own("name", Kind::Form, "ü", true),
        ];
        assert_eq!(shown(text), expected);
        let places = find(text);
        let new = places[3].put(text, "'\"</x>&");
        assert!(new.contains("?q=%27%22%3C%2Fx%3E%26&§=§1 "), "{new}");
        // Nothing but the value has changed.
        assert_eq!(new.replace("%27%22%3C%2Fx%3E%26", "a%20b+c"), text);

        let text = "PUT /a HTTP/1.1\r\nContent-Type: application/json\r\n\r\n{\"id\": 5, \"n\": {\"note\": \"a\\\"b\"}}";
        let expected = [
            own("path", Kind::Path, "a", false),
            own("id", Kind::JsonOther, "5", true),
            own("note", Kind::JsonText, "a\"b", true),
        ];
        assert_eq!(shown(text), expected);
        let places = find(text);
        assert!(places[1].put(text, "5'").contains("{\"id\": \"5'\", \"n\""));
        assert!(places[2]
            .put(text, "\"\\")
            .contains("{\"note\": \"\\\"\\\\\"}"));
    }

    #[test]
    fn values_of_graphql_keep_the_query_whole() {
        let body = r#"{"query":"{ order(id: \"7\", n: 5) { id } }","variables":{"x":"y"}}"#;
        let text =
            format!("POST /graphql HTTP/1.1\r\nContent-Type: application/json\r\n\r\n{body}");
        let expected = [
            own("path", Kind::Path, "graphql", false),
            own("id", Kind::GraphQl, "7", true),
            own("x", Kind::JsonText, "y", true),
        ];
        assert_eq!(shown(&text), expected);
        let new = find(&text)[1].put(&text, "7\"'");
        assert!(new.contains(r#"order(id: \"7\\\"'\", n: 5)"#), "{new}");
    }
}
