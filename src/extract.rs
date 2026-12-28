//! Takes single values out of responses, such as a token or an id.

use std::ops::Range;

use crate::net::body::decode_content;
use crate::net::message::{headers, split_text};
use crate::net::Response;

/// Where a value is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Place {
    /// The first group of a regular expression, or all of it.
    #[default]
    Pattern,
    /// A path such as `data.items[0].id`.
    Json,
    Header,
    /// Set by the server.
    Cookie,
}

impl Place {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Pattern, "Pattern"),
        (Self::Json, "JSON"),
        (Self::Header, "Header"),
        (Self::Cookie, "Cookie"),
    ];

    pub fn example(self) -> &'static str {
        match self {
            Self::Pattern => "id=(\\d+)",
            Self::Json => "data.token",
            Self::Header => "Location",
            Self::Cookie => "session",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Rule {
    pub name: String,
    pub place: Place,
    /// The pattern, path or name.
    pub what: String,
}

/// A rule that is ready for many responses.
pub enum Finder {
    Pattern(regex::Regex),
    Json(Vec<Step>),
    Header(String),
    Cookie(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Key(String),
    Index(usize),
}

impl Rule {
    pub fn finder(&self) -> Result<Finder, String> {
        let what = self.what.trim();
        if what.is_empty() {
            return Err("Say what to look for".into());
        }
        Ok(match self.place {
            Place::Pattern => Finder::Pattern(
                regex::RegexBuilder::new(&self.what)
                    .multi_line(true)
                    .build()
                    .map_err(|e| match e {
                        regex::Error::Syntax(_) => "This is not a regular expression".to_string(),
                        e => e.to_string(),
                    })?,
            ),
            Place::Json => {
                Finder::Json(parse_path(what).ok_or("Write a path such as data.items[0].id")?)
            }
            Place::Header => Finder::Header(what.to_string()),
            Place::Cookie => Finder::Cookie(what.to_string()),
        })
    }

    /// The rule that finds what somebody marked in a message.
    pub fn for_selection(message: &str, selection: Range<usize>) -> Option<Self> {
        let value = message.get(selection.clone())?;
        if value.trim().is_empty() {
            return None;
        }
        let (head, body) = split_text(message);
        let body_start = message.len() - body.len();
        if selection.end <= head.len() {
            return Some(
                in_head(head, selection.clone()).unwrap_or_else(|| around(head, selection)),
            );
        }
        if selection.start < body_start {
            return None;
        }
        let selection = selection.start - body_start..selection.end - body_start;
        Some(in_json(body, &selection).unwrap_or_else(|| around(body, selection)))
    }
}

/// Everything that the rules find in a response, in their order.
pub fn find_all(finders: &[Option<Finder>], response: &Response) -> Box<[Option<Box<str>>]> {
    if finders.is_empty() {
        return Box::default();
    }
    let decoded = decode_content(&response.head, &response.body);
    let body = String::from_utf8_lossy(decoded.as_deref().unwrap_or(&response.body));
    let found = finders.iter().map(|finder| {
        let value = finder.as_ref()?.find(&response.head, &body)?;
        Some(value.into_boxed_str())
    });
    found.collect()
}

impl Finder {
    /// `body` without the encodings of its transfer.
    pub fn find(&self, head: &str, body: &str) -> Option<String> {
        match self {
            // Most values are in the body, and heads have dates and ids.
            Self::Pattern(pattern) => in_text(pattern, body).or_else(|| in_text(pattern, head)),
            Self::Json(path) => {
                let json: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
                let found = path.iter().try_fold(&json, |value, step| match step {
                    Step::Key(key) => value.get(key),
                    Step::Index(index) => value.get(index),
                })?;
                Some(match found {
                    serde_json::Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
            }
            Self::Header(name) => crate::net::message::header(head, name).map(String::from),
            Self::Cookie(name) => set_cookies(head)
                .find(|(other, _)| other == name)
                .map(|(_, value)| value.to_string()),
        }
    }
}

fn in_text(pattern: &regex::Regex, text: &str) -> Option<String> {
    let found = pattern.captures(text)?;
    let found = found.get(1).or(found.get(0))?;
    Some(found.as_str().to_string())
}

/// Names and values of the cookies that a response sets.
pub fn set_cookies(head: &str) -> impl Iterator<Item = (&str, &str)> {
    headers(head)
        .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, value)| value.split(';').next()?.split_once('='))
        .map(|(name, value)| (name.trim(), value.trim()))
}

/// Reads `a.b[0]["odd key"]`.
fn parse_path(text: &str) -> Option<Vec<Step>> {
    let mut steps = vec![];
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(inside) = rest.strip_prefix('[') {
            if inside.starts_with('"') {
                let mut keys = serde_json::Deserializer::from_str(inside).into_iter::<String>();
                let key = keys.next()?.ok()?;
                rest = inside[keys.byte_offset()..].strip_prefix(']')?;
                steps.push(Step::Key(key));
            } else {
                let (index, after) = inside.split_once(']')?;
                steps.push(Step::Index(index.trim().parse().ok()?));
                rest = after;
            }
            continue;
        }
        if !steps.is_empty() {
            rest = rest.strip_prefix('.')?;
        }
        let end = rest.find(['.', '[']).unwrap_or(rest.len());
        if end == 0 {
            return None;
        }
        steps.push(Step::Key(rest[..end].to_string()));
        rest = &rest[end..];
    }
    Some(steps)
}

fn write_path(steps: &[Step]) -> String {
    let mut out = String::new();
    for step in steps {
        match step {
            Step::Index(index) => out.push_str(&format!("[{index}]")),
            Step::Key(key) if key.is_empty() || key.contains(['.', '[', '"', ' ']) => {
                out.push_str(&format!("[{}]", serde_json::Value::from(key.as_str())));
            }
            Step::Key(key) => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str(key);
            }
        }
    }
    out
}

/// A header or cookie whose whole value is marked.
fn in_head(head: &str, selection: Range<usize>) -> Option<Rule> {
    let start = head[..selection.start].rfind('\n').map_or(0, |at| at + 1);
    let end = head[selection.end..].find(['\r', '\n']);
    let line = &head[start..end.map_or(head.len(), |at| selection.end + at)];
    let value = head[selection].trim();
    let (name, whole) = line.split_once(':')?;
    if name.trim().eq_ignore_ascii_case("set-cookie") {
        let (cookie, content) = whole.split(';').next()?.split_once('=')?;
        return (content.trim() == value).then(|| Rule {
            name: cookie.trim().into(),
            place: Place::Cookie,
            what: cookie.trim().into(),
        });
    }
    (whole.trim() == value).then(|| Rule {
        name: name.trim().into(),
        place: Place::Header,
        what: name.trim().into(),
    })
}

/// A value of JSON that is marked as a whole, with or without its quotes.
fn in_json(body: &str, selection: &Range<usize>) -> Option<Rule> {
    serde_json::from_str::<serde::de::IgnoredAny>(body.trim()).ok()?;
    let mut steps: Vec<Step> = vec![];
    let mut at = 0;
    while at < body.len() {
        let rest = &body[at..];
        match rest.as_bytes()[0] {
            b'{' => steps.push(Step::Key(String::new())),
            b'[' => steps.push(Step::Index(0)),
            b'}' | b']' => drop(steps.pop()),
            b',' => {
                if let Some(Step::Index(index)) = steps.last_mut() {
                    *index += 1;
                }
            }
            b'"' | b'-' | b'0'..=b'9' | b'a'..=b'z' => {
                let end = at + value_end(rest);
                let is_key = body[end..].trim_start().starts_with(':');
                if is_key {
                    let key: String = serde_json::from_str(&body[at..end]).ok()?;
                    *steps.last_mut()? = Step::Key(key);
                } else if selection.start < end {
                    let is_text = rest.starts_with('"');
                    let inside = at + usize::from(is_text)..end - usize::from(is_text);
                    let is_whole = *selection == inside || *selection == (at..end);
                    let name = steps.iter().rev().find_map(|step| match step {
                        Step::Key(key) => Some(key.clone()),
                        Step::Index(_) => None,
                    });
                    return (is_whole && !steps.is_empty()).then(|| Rule {
                        name: name.unwrap_or_else(|| "value".into()),
                        place: Place::Json,
                        what: write_path(&steps),
                    });
                }
                at = end;
                continue;
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// Where the string, number or word at the start of the text ends.
pub fn value_end(text: &str) -> usize {
    if !text.starts_with('"') {
        return text
            .find(|c: char| !(c.is_ascii_alphanumeric() || "+-.".contains(c)))
            .unwrap_or(text.len());
    }
    let mut is_escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    text.len()
}

/// A pattern with what is before and after the marked part.
fn around(text: &str, selection: Range<usize>) -> Rule {
    const CONTEXT: usize = 30;

    let line_start = text[..selection.start].rfind('\n').map_or(0, |at| at + 1);
    let line = &text[line_start..selection.start];
    // Alone in its line, only the line before says what it is.
    let line = match line.trim() {
        "" => &text[..selection.start],
        _ => line.trim_start(),
    };
    // In JSON the key says enough.
    let key = line.rfind("\":").and_then(|end| line[..end].rfind('"'));
    let key_name = key.and_then(|start| line[start + 1..].split('"').next());
    let key_name = key_name.map(String::from);
    let line = &line[key.unwrap_or(0)..];
    let skipped = line.chars().count().saturating_sub(CONTEXT);
    let before: String = line.chars().skip(skipped).collect();
    let after = text[selection.end..].chars().next();
    let value = &text[selection];
    let inside = match after {
        // Up to the character that ends the value, as in `value="..."`.
        Some(end) if !value.contains(end) && end != '\r' && end != '\n' => {
            format!("([^{}]+)", regex::escape(&end.to_string()))
        }
        None | Some('\r' | '\n') => r"([^\r\n]+)".into(),
        Some(end) => format!("(.+?){}", regex::escape(&end.to_string())),
    };
    Rule {
        name: key_name
            .or_else(|| name_in(&before))
            .unwrap_or_else(|| "value".into()),
        place: Place::Pattern,
        // JSON may be shown with other spaces than it was sent with.
        what: format!("{}{inside}", regex::escape(&before)).replace("\": ", "\"\\s*:\\s*"),
    }
}

/// The name in `name="csrf" value="` or `token=`.
fn name_in(before: &str) -> Option<String> {
    let is_part = |c: char| c.is_alphanumeric() || "_-".contains(c);
    let mut words = before
        .rsplit(|c| !is_part(c))
        .filter(|word| word.starts_with(|c: char| c.is_alphabetic() || c == '_'))
        .filter(|word| !["value", "content", "name", "type", "hidden", "input"].contains(word));
    words.next().map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "HTTP/1.1 302 Found\r\nLocation: /home?id=42\r\nSet-Cookie: lang=en\r\nSet-Cookie: session=a=b; Path=/";

    fn rule(place: Place, what: &str) -> Rule {
        Rule {
            name: String::new(),
            place,
            what: what.into(),
        }
    }

    fn found(place: Place, what: &str, body: &str) -> Option<String> {
        rule(place, what).finder().unwrap().find(HEAD, body)
    }

    #[test]
    fn values_are_found_in_every_place() {
        let json = r#" {"data": {"items": [{"id": 7}, {"a.b": "x\"y"}], "none": null}} "#;
        let get = |path| found(Place::Json, path, json);
        assert_eq!(get("data.items[0].id").unwrap(), "7");
        assert_eq!(get(r#"data.items[1]["a.b"]"#).unwrap(), "x\"y");
        assert_eq!(get("data.none").unwrap(), "null");
        assert_eq!(get("data.items[2]"), None);
        assert_eq!(found(Place::Json, "a", "no json"), None);

        assert_eq!(found(Place::Header, "location", "").unwrap(), "/home?id=42");
        assert_eq!(found(Place::Cookie, "session", "").unwrap(), "a=b");
        assert_eq!(found(Place::Cookie, "Path", ""), None);

        assert_eq!(found(Place::Pattern, r"id=(\d+)", "id=1").unwrap(), "1");
        assert_eq!(found(Place::Pattern, r"id=\d+", "").unwrap(), "id=42");
        assert_eq!(found(Place::Pattern, "nothing", ""), None);
    }

    #[test]
    fn mistakes_in_rules_are_explained() {
        for (place, what) in [
            (Place::Pattern, "("),
            (Place::Pattern, ""),
            (Place::Json, "a..b"),
            (Place::Json, "a[x]"),
            (Place::Json, "a[0"),
            (Place::Header, " "),
        ] {
            assert!(rule(place, what).finder().is_err(), "{what}");
        }
    }

    /// The rule for `value`, which has to find it again.
    fn marked(message: &str, value: &str) -> Rule {
        let start = message.rfind(value).unwrap();
        let rule = Rule::for_selection(message, start..start + value.len()).unwrap();
        let (head, body) = split_text(message);
        let found = rule.finder().unwrap().find(head, body);
        assert_eq!(found.as_deref(), Some(value.trim_matches('"')), "{rule:?}");
        rule
    }

    #[test]
    fn a_marked_value_becomes_a_rule() {
        let json = format!("{HEAD}\r\n\r\n{{\n  \"a b\": [\n    {{ \"token\": \"xyz\" }},\n    {{ \"id\": -1.5 }}, true\n  ]\n}}");
        let first = marked(&json, "xyz");
        assert_eq!(
            (first.name.as_str(), first.what.as_str()),
            ("token", r#"["a b"][0].token"#)
        );
        assert_eq!(marked(&json, "\"xyz\""), first);
        assert_eq!(marked(&json, "-1.5").what, r#"["a b"][1].id"#);
        assert_eq!(marked(&json, "true").what, r#"["a b"][2]"#);
        // Only a part of a value.
        assert_eq!(marked(&json, "yz").place, Place::Pattern);
        assert_eq!(marked("HTTP/1.1 200 OK\r\n\r\nid=100", "00").name, "id");
        assert_eq!(marked(&json, "yz").name, "token");
        let part = marked(&json, "yz").finder().unwrap();
        assert_eq!(part.find("", r#"{"token":"xab"}"#).as_deref(), Some("ab"));

        assert_eq!(marked(&json, "/home?id=42").place, Place::Header);
        assert_eq!(marked(&json, "a=b").place, Place::Cookie);
        assert_eq!(marked(&json, "42").place, Place::Pattern);

        let page = format!(
            "{HEAD}\r\n\r\n<form>\n<input type=\"hidden\" name=\"csrf\" value=\"a+b/c==\">\nlast"
        );
        let rule = marked(&page, "a+b/c==");
        assert_eq!(rule.name, "csrf");
        // Another value of the same form is found, too.
        let other = rule
            .finder()
            .unwrap()
            .find("", "<input type=\"hidden\" name=\"csrf\" value=\"new\">");
        assert_eq!(other.as_deref(), Some("new"));
        marked(&page, "last");
        marked(&page, "<form>");

        assert_eq!(Rule::for_selection(&page, 0..0), None);
        let end = split_text(&page).0.len();
        assert_eq!(Rule::for_selection(&page, end - 1..end + 6), None);
    }

    #[test]
    fn paths_can_be_written_and_read() {
        for text in [
            "a.b[0].c",
            r#"["a.b"].c"#,
            r#"[1][2]["x \"y\""]"#,
            r#"a[""]"#,
        ] {
            assert_eq!(write_path(&parse_path(text).unwrap()), text);
        }
    }
}
