//! Requests that ask in GraphQL: what they ask for, and how to change it
//! without touching anything else in them.

pub mod answer;
pub mod document;
pub mod schema;
pub mod socket;

use percent_encoding::percent_decode_str;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

use crate::codec::json;
use crate::insight::template;
use crate::models::HttpEntry;
use crate::net::message::{header, split_text};
pub use document::Kind;

/// Larger bodies are uploads.
const LARGEST: usize = 4 << 20;
/// More at once are an attack rather than something to list.
const MOST: usize = 200;

/// What a request asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Operation {
    /// Nobody knows it if only the hash of the text was sent.
    pub kind: Option<Kind>,
    pub name: String,
    /// What it asks for first, by the names of the schema.
    pub fields: Vec<String>,
}

impl Operation {
    /// Such as `mutation Refund`, or `query { me, orders }` without a name.
    pub fn label(&self) -> String {
        let kind = self.kind.map(Kind::word);
        if !self.name.is_empty() {
            let name: String = self.name.chars().take(80).collect();
            return match kind {
                Some(kind) => format!("{kind} {name}"),
                None => name,
            };
        }
        let Some(kind) = kind else {
            return "unknown query".into();
        };
        let mut fields = self.fields[..self.fields.len().min(3)].join(", ");
        if self.fields.len() > 3 {
            fields += ", …";
        }
        format!("{kind} {{ {fields} }}")
    }

    /// Whether it could change something.
    pub fn may_change(&self) -> bool {
        self.kind != Some(Kind::Query)
    }
}

/// One operation of a request, with everything that can be edited.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub operation: Operation,
    /// `None` if only its hash was sent.
    pub query: Option<String>,
    /// JSON as it was written. `None` if there is none.
    pub variables: Option<String>,
    /// Whether there is a place for them.
    pub takes_variables: bool,
}

/// All operations of a request in a few words.
pub fn summary(operations: &[Operation]) -> Option<String> {
    let (first, rest) = operations.split_first()?;
    Some(match rest.len() {
        0 => first.label(),
        more => format!("{} and {more} more", first.label()),
    })
}

/// The path without what changes from one request to the next, once for each
/// different operation.
pub fn places(path: &str, operations: &[Operation]) -> Vec<String> {
    let path = template(path);
    if operations.is_empty() {
        return vec![path];
    }
    let labels: BTreeSet<String> = operations.iter().map(Operation::label).collect();
    let places = labels.into_iter().map(|label| format!("{path} {label}"));
    places.collect()
}

/// A request as people write it, with the query and its variables below its
/// headers. `None` if it does not ask in GraphQL.
pub fn readable(raw: &str) -> Option<String> {
    let (head, body) = split_text(raw);
    let parts = read(head, body.as_bytes());
    if parts.is_empty() {
        return None;
    }
    let mut out = format!("{head}\r\n\r\n");
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            out += "\n\n";
        }
        if parts.len() > 1 {
            out += &format!("# {} of {}\n", i + 1, parts.len());
        }
        match &part.query {
            Some(query) => out += document::indent(query).as_ref().unwrap_or(query).trim_end(),
            None => out += &format!("# Only the hash of {} was sent", part.operation.label()),
        }
        let variables = part.variables.as_deref().unwrap_or("{}");
        if json::compact(variables).is_none_or(|text| text != "{}") {
            let variables = json::indent(variables).unwrap_or_else(|| variables.to_string());
            out += &format!("\n\n# Variables\n{variables}");
        }
    }
    Some(out)
}

/// What to put in place of something.
#[derive(Default)]
pub struct Change<'a> {
    pub query: Option<&'a str>,
    /// Has to be JSON.
    pub variables: Option<&'a str>,
}

/// Where the operations of a request are.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    /// JSON at this place in the body, which is all of it unless there are
    /// files, too.
    Json {
        from: usize,
        to: usize,
    },
    /// Pairs in the address or in the body.
    Address,
    Form,
    /// The body is the text.
    Plain,
}

/// The operations of a request, if that is what it is for.
pub fn read(head: &str, body: &[u8]) -> Vec<Part> {
    parts(head, body, true)
}

/// The same for a request that somebody is just writing, so that the text
/// can be wrong.
pub fn read_draft(text: &str) -> Vec<Part> {
    let (head, body) = split_text(text);
    parts(head, body.as_bytes(), false)
}

fn parts(head: &str, body: &[u8], is_strict: bool) -> Vec<Part> {
    let Some(place) = place_of(head, body) else {
        return vec![];
    };
    let found = match place {
        Place::Json { from, to } => std::str::from_utf8(&body[from..to])
            .ok()
            .and_then(objects)
            .map(|objects| objects.iter().map(|own| from_json(head, own)).collect()),
        Place::Address => Some(vec![from_pairs(head, address_query(head))]),
        Place::Form => std::str::from_utf8(body)
            .ok()
            .map(|body| vec![from_pairs(head, body)]),
        Place::Plain => std::str::from_utf8(body).ok().map(|body| {
            vec![Some(Raw {
                query: Some(body.to_string()),
                ..Default::default()
            })]
        }),
    };
    let found: Option<Vec<Part>> = found
        .unwrap_or_default()
        .into_iter()
        .map(|raw| part(raw?, is_strict, place != Place::Plain))
        .collect();
    found.unwrap_or_default()
}

/// What a request says about one operation.
#[derive(Default)]
struct Raw {
    query: Option<String>,
    variables: Option<String>,
    name: String,
}

fn part(raw: Raw, is_strict: bool, takes_variables: bool) -> Option<Part> {
    let definitions = raw.query.as_deref().and_then(document::read);
    if raw.query.is_some() && definitions.is_none() && is_strict {
        return None;
    }
    let operation = definitions.and_then(|definitions| {
        let named = definitions.iter().find(|own| own.name == raw.name);
        let own = named.or(definitions.first())?;
        Some(Operation {
            kind: Some(own.kind),
            name: own.name.clone(),
            fields: own.fields.clone(),
        })
    });
    Some(Part {
        operation: operation.unwrap_or(Operation {
            name: raw.name,
            ..Default::default()
        }),
        query: raw.query,
        variables: raw.variables,
        takes_variables,
    })
}

/// The query of the address in the first line, without the question mark.
fn address_query(head: &str) -> &str {
    &head[address_range(head)]
}

fn address_range(head: &str) -> Range<usize> {
    let line = head.lines().next().unwrap_or_default();
    let start = line.find(' ').map_or(line.len(), |at| at + 1);
    let end = line[start..].find(' ').map_or(line.len(), |at| start + at);
    match line[start..end].find('?') {
        Some(at) => start + at + 1..end,
        None => end..end,
    }
}

fn place_of(head: &str, body: &[u8]) -> Option<Place> {
    let kind = header(head, "content-type").unwrap_or_default();
    let kind = kind.to_ascii_lowercase();
    if body.len() > LARGEST && !kind.starts_with("multipart/") {
        return None;
    }
    let start = body.iter().position(|b| !b.is_ascii_whitespace());
    let Some(start) = start else {
        let query = address_query(head);
        return pair_ranges(query)
            .any(|(name, _)| QUERY.contains(&name))
            .then_some(Place::Address);
    };
    if kind.starts_with("application/graphql") && !kind.contains("json") && body[start] != b'"' {
        return Some(Place::Plain);
    }
    if kind.starts_with("multipart/form-data") {
        let (from, to) = operations_part(&kind, header(head, "content-type")?, body)?;
        return Some(Place::Json { from, to });
    }
    match body[start] {
        b'{' | b'[' => Some(Place::Json {
            from: 0,
            to: body.len(),
        }),
        _ if kind.contains("x-www-form-urlencoded") => Some(Place::Form),
        _ => None,
    }
}

/// Uploads have the JSON in a part of its own, before the files.
fn operations_part(kind: &str, original: &str, body: &[u8]) -> Option<(usize, usize)> {
    let at = kind.find("boundary=")? + "boundary=".len();
    let boundary = original
        .get(at..)?
        .split(';')
        .next()?
        .trim()
        .trim_matches('"');
    if boundary.is_empty() {
        return None;
    }
    let start = body[..body.len().min(64 << 10)].windows(17);
    let name = start
        .clone()
        .position(|w| w.eq_ignore_ascii_case(b"name=\"operations\""))?;
    let after = |from: usize, needle: &[u8]| {
        memchr::memmem::find(&body[from..], needle).map(|at| from + at)
    };
    let (gap, len) = match (after(name, b"\r\n\r\n"), after(name, b"\n\n")) {
        (Some(a), Some(b)) if b < a => (b, 2),
        (Some(a), _) => (a, 4),
        (None, Some(b)) => (b, 2),
        _ => return None,
    };
    let from = gap + len;
    let mut to = after(from, format!("\n--{boundary}").as_bytes())?;
    if body[..to].ends_with(b"\r") {
        to -= 1;
    }
    (from <= to && to - from <= LARGEST).then_some((from, to))
}

type Fields<'a> = HashMap<String, &'a RawValue>;

/// The objects of a body, which has several if they are asked for at once.
fn objects(text: &str) -> Option<Vec<Fields<'_>>> {
    if text.trim_start().starts_with('[') {
        let list: Vec<Fields> = serde_json::from_str(text).ok()?;
        return (1..=MOST).contains(&list.len()).then_some(list);
    }
    Some(vec![serde_json::from_str(text).ok()?])
}

fn string(value: Option<&&RawValue>) -> Option<String> {
    serde_json::from_str(value?.get()).ok()
}

/// What requests have that send no text.
const STORED: [&str; 5] = ["documentId", "doc_id", "queryId", "operationId", "id"];
const QUERY: [&str; 3] = ["query", "extensions", "doc_id"];

fn from_json(head: &str, fields: &Fields) -> Option<Raw> {
    let raw = Raw {
        query: string(fields.get("query")),
        variables: fields
            .get("variables")
            .map(|value| value.get().to_string())
            .filter(|text| text != "null"),
        name: string(fields.get("operationName")).unwrap_or_default(),
    };
    let is_hashed = || {
        let extensions = fields.get("extensions");
        extensions.is_some_and(|value| value.get().contains("\"persistedQuery\""))
    };
    let is_stored = || {
        let has_id = STORED.iter().any(|name| fields.contains_key(*name));
        has_id && fields.contains_key("variables") && is_graphql_path(head)
    };
    (raw.query.is_some() || is_hashed() || is_stored()).then_some(raw)
}

fn is_graphql_path(head: &str) -> bool {
    let line = head.lines().next().unwrap_or_default().to_ascii_lowercase();
    let path = line.split(['?']).next().unwrap_or_default();
    path.contains("graphql") || path.contains("/gql")
}

/// The pairs of a form or an address, with the places of the values.
fn pair_ranges(text: &str) -> impl Iterator<Item = (&str, Range<usize>)> {
    let mut at = 0;
    text.split('&').map(move |pair| {
        let start = at;
        at += pair.len() + 1;
        let name = pair.split('=').next().unwrap_or_default();
        let from = (name.len() + 1).min(pair.len());
        (name, start + from..start + pair.len())
    })
}

fn from_pairs(head: &str, text: &str) -> Option<Raw> {
    let text = text.trim_end();
    let pairs: BTreeMap<&str, String> = pair_ranges(text)
        .map(|(name, at)| {
            let value = text[at].replace('+', " ");
            let value = percent_decode_str(&value).decode_utf8_lossy();
            (name, value.into_owned())
        })
        .collect();
    let get = |name: &str| pairs.get(name).cloned();
    let raw = Raw {
        query: get("query"),
        variables: get("variables").filter(|text| !matches!(text.trim(), "" | "null")),
        name: get("operationName").unwrap_or_default(),
    };
    let is_hashed = || get("extensions").is_some_and(|text| text.contains("\"persistedQuery\""));
    let is_stored = || STORED.iter().any(|name| pairs.contains_key(name));
    let is_one = raw.query.is_some()
        || is_hashed()
        || (is_stored() && pairs.contains_key("variables") && is_graphql_path(head));
    is_one.then_some(raw)
}

/// The text of a request with one of its operations changed.
pub fn change(text: &str, at: usize, change: &Change) -> Option<String> {
    let (head, body) = split_text(text);
    let start = text.len() - body.len();
    let mut out = text.to_string();
    match place_of(head, body.as_bytes())? {
        Place::Json { from, to } => {
            let json = &body[from..to];
            let list = objects(json)?;
            let fields = list.get(at)?;
            let place = |value: &RawValue| {
                let from = value.get().as_ptr() as usize - text.as_ptr() as usize;
                from..from + value.get().len()
            };
            let query = fields.get("query").map(|value| place(value));
            let variables = fields.get("variables").map(|value| place(value));
            let mut edits = vec![];
            if let (Some(place), Some(new)) = (&query, change.query) {
                edits.push((place.clone(), serde_json::to_string(new).ok()?));
            }
            if let Some(new) = change.variables {
                match (variables, &query) {
                    (Some(place), _) => edits.push((place, new.to_string())),
                    (None, Some(query)) => {
                        edits.push((query.end..query.end, format!(",\"variables\":{new}")))
                    }
                    (None, None) => return None,
                }
            }
            replace(&mut out, edits);
        }
        Place::Address => change_pairs(&mut out, address_range(head), change),
        Place::Form => change_pairs(&mut out, start..start + body.trim_end().len(), change),
        Place::Plain => {
            if let Some(new) = change.query {
                out.replace_range(start.., new);
            }
        }
    }
    Some(out)
}

/// Where the texts and the variables of all operations are in a body, as it
/// was written. Only for JSON, where both are part of something else.
pub fn json_places(head: &str, body: &str) -> Vec<Range<usize>> {
    let Some(Place::Json { from, to }) = place_of(head, body.as_bytes()) else {
        return vec![];
    };
    if read(head, body.as_bytes()).is_empty() {
        return vec![];
    }
    let list = objects(&body[from..to]).unwrap_or_default();
    let places = list.iter().flat_map(|fields| {
        let found = ["query", "variables"]
            .into_iter()
            .filter_map(|name| fields.get(name));
        found.map(|value| {
            let from = value.get().as_ptr() as usize - body.as_ptr() as usize;
            from..from + value.get().len()
        })
    });
    let mut places: Vec<_> = places.collect();
    places.sort_by_key(|place| place.start);
    places
}

/// The same request with the question for everything that the server can do.
pub fn ask_schema(text: &str) -> Option<String> {
    let (head, body) = split_text(text);
    let start = text.len() - body.len();
    let encoded = || {
        let new = url::form_urlencoded::byte_serialize(schema::QUESTION.as_bytes());
        format!("query={}", new.collect::<String>())
    };
    let mut out = text.to_string();
    match place_of(head, body.as_bytes())? {
        // The other parts are files that belong to the old one.
        Place::Json { to, .. } if to != body.len() => return None,
        Place::Json { .. } => {
            let new = serde_json::json!({
                "operationName": "IntrospectionQuery",
                "variables": {},
                "query": schema::QUESTION,
            });
            out.replace_range(start.., &new.to_string());
        }
        Place::Address => out.replace_range(address_range(head), &encoded()),
        Place::Form => out.replace_range(start.., &encoded()),
        Place::Plain => out.replace_range(start.., schema::QUESTION),
    }
    Some(out)
}

/// From the last one to the first, so that the places stay right. Two at the
/// same place come out in the order of the list.
fn replace(text: &mut String, mut edits: Vec<(Range<usize>, String)>) {
    edits.sort_by_key(|(place, _)| place.start);
    for (place, new) in edits.into_iter().rev() {
        text.replace_range(place, &new);
    }
}

fn change_pairs(text: &mut String, range: Range<usize>, change: &Change) {
    let mut edits = vec![];
    for (wanted, new) in [("query", change.query), ("variables", change.variables)] {
        let Some(new) = new else {
            continue;
        };
        let new: String = url::form_urlencoded::byte_serialize(new.as_bytes()).collect();
        let known = pair_ranges(&text[range.clone()]).find(|(name, _)| *name == wanted);
        edits.push(match known {
            Some((_, at)) => (range.start + at.start..range.start + at.end, new),
            None => (range.end..range.end, format!("&{wanted}={new}")),
        });
    }
    replace(text, edits);
}

impl HttpEntry {
    /// What it asks for in GraphQL. Empty for all other requests.
    pub fn operations(&self) -> &[Operation] {
        self.operations.get_or_init(|| {
            let parts = read(&self.request_headers, &self.request_body);
            parts.into_iter().map(|part| part.operation).collect()
        })
    }

    /// Whether it asked in GraphQL and something went wrong, whatever the
    /// status says.
    pub fn has_graphql_errors(&self) -> bool {
        !self.operations().is_empty()
            && std::str::from_utf8(&self.response_body)
                .is_ok_and(|body| answer::outcome(body) != answer::Outcome::Fine)
    }

    /// The path without what changes from one request to the next, and with
    /// what was asked for if all go to the same path.
    pub fn place(&self) -> String {
        let path = template(&self.path);
        match summary(self.operations()) {
            None => path,
            Some(summary) => format!("{path} {summary}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = "POST /graphql HTTP/1.1\r\nContent-Type: application/json\r\n\r\n";

    fn all(text: &str) -> Vec<Part> {
        let (head, body) = split_text(text);
        read(head, body.as_bytes())
    }

    fn labels(text: &str) -> Vec<String> {
        all(text)
            .iter()
            .map(|part| part.operation.label())
            .collect()
    }

    fn changed(text: &str, at: usize, query: Option<&str>, variables: Option<&str>) -> String {
        super::change(text, at, &Change { query, variables }).unwrap()
    }

    #[test]
    fn only_the_changed_part_of_json_is_another() {
        let text = format!(
            "{JSON}{}",
            r#"{"z":1.10,"query":"mutation Pay($id: ID!) {\n  pay(id: $id) { ok }\n}", "variables" : {"id":12345678901234567890},"a":"\u00e4"}"#
        );
        let part = &all(&text)[0];
        assert_eq!(part.operation.label(), "mutation Pay");
        assert!(part.operation.may_change());
        assert_eq!(part.operation.fields, ["pay"]);
        assert_eq!(
            part.variables.as_deref(),
            Some("{\"id\":12345678901234567890}")
        );
        let query = part.query.as_deref().unwrap();
        assert_eq!(changed(&text, 0, Some(query), None), text);
        assert_eq!(
            changed(&text, 0, Some("{ a(b: \"c\") }"), Some("{}")),
            format!(
                "{JSON}{}",
                r#"{"z":1.10,"query":"{ a(b: \"c\") }", "variables" : {},"a":"\u00e4"}"#
            )
        );
        let without = format!("{JSON}{}", r#"{"query":"{ a }"}"#);
        assert_eq!(
            changed(&without, 0, Some("{ b }"), Some("{\"c\":1}")),
            format!("{JSON}{}", r#"{"query":"{ b }","variables":{"c":1}}"#)
        );
        assert_eq!(labels(&without), ["query { a }"]);
    }

    #[test]
    fn several_can_be_asked_at_once() {
        let text = format!(
            "{JSON}{}",
            r#"[{"query":"{ a b c d }"},{"operationName":"B","query":"query A { a } query B { b }","variables":null}]"#
        );
        assert_eq!(labels(&text), ["query { a, b, c, … }", "query B"]);
        assert!(all(&text)[1].variables.is_none());
        let new = changed(&text, 1, None, Some("{\"x\":2}"));
        assert!(new.ends_with(r#""variables":{"x":2}}]"#), "{new}");
        assert!(super::change(&text, 2, &Change::default()).is_none());
    }

    #[test]
    fn addresses_and_forms_are_read_and_changed() {
        let get = "GET /graphql?a=1&query=query+A%7Bb%28c%3A%22%26%22%29%7D&variables=%7B%7D HTTP/1.1\r\nHost: a\r\n\r\n";
        assert_eq!(labels(get), ["query A"]);
        let new = changed(get, 0, Some("{ä}"), Some("{\"b\": 1}"));
        assert!(
            new.starts_with(
                "GET /graphql?a=1&query=%7B%C3%A4%7D&variables=%7B%22b%22%3A+1%7D HTTP/1.1\r\nHost"
            ),
            "{new}"
        );
        assert_eq!(all(&new).len(), 0, "ä is no name");
        assert_eq!(read_draft(&new)[0].variables.as_deref(), Some("{\"b\": 1}"));

        let head = "POST /x HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded\r\n\r\n";
        let form = format!("{head}query=mutation{{a}}&b=2");
        assert_eq!(labels(&form), ["mutation { a }"]);
        assert_eq!(
            changed(&form, 0, None, Some("{}")),
            format!("{head}query=mutation{{a}}&b=2&variables=%7B%7D")
        );
        let plain = "POST /x HTTP/1.1\r\nContent-Type: application/graphql\r\n\r\n{ a }";
        assert_eq!(labels(plain), ["query { a }"]);
        assert!(changed(plain, 0, Some("{ b }"), None).ends_with("\r\n\r\n{ b }"));
    }

    #[test]
    fn uploads_have_it_next_to_the_files() {
        let head = "POST /x HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=\"Ab\"\r\n\r\n";
        let text = format!("{head}--Ab\r\nContent-Disposition: form-data; name=\"operations\"\r\n\r\n{{\"query\":\"mutation Up($f: Upload!) {{ up(f: $f) }}\",\"variables\":{{\"f\":null}}}}\r\n--Ab\r\nContent-Disposition: form-data; name=\"0\"\r\n\r\nfile\r\n--Ab--\r\n");
        assert_eq!(labels(&text), ["mutation Up"]);
        let new = changed(&text, 0, None, Some("{\"f\":1}"));
        assert_eq!(new, text.replace("{\"f\":null}", "{\"f\":1}"));
        let mut body = split_text(&text).1.as_bytes().to_vec();
        body.extend(b"\xff\x00");
        assert_eq!(
            read(split_text(&text).0, &body).len(),
            1,
            "also with binary files"
        );
    }

    #[test]
    fn hashes_have_a_name_at_most() {
        let hash = r#"{"operationName":"Cart","variables":{},"extensions":{"persistedQuery":{"version":1,"sha256Hash":"ab"}}}"#;
        let part = &all(&format!("{JSON}{hash}"))[0];
        assert_eq!(
            (part.operation.label().as_str(), &part.query),
            ("Cart", &None)
        );
        assert!(part.operation.may_change());
        let stored = r#"{"doc_id":"77","variables":{"a":1}}"#;
        assert_eq!(labels(&format!("{JSON}{stored}")), ["unknown query"]);
        assert!(labels(&format!("{}{stored}", JSON.replace("graphql", "api"))).is_empty());
        let get = "GET /graphql?operationName=Cart&variables=%7B%7D&extensions=%7B%22persistedQuery%22%3A%7B%7D%7D HTTP/1.1\r\n\r\n";
        assert_eq!(labels(get), ["Cart"]);
    }

    #[test]
    fn other_requests_are_left_alone() {
        for body in [
            r#"{"query":"red shoes"}"#,
            r#"{"query":{"match":{"a":1}}}"#,
            r#"{"id":5,"variables":2"#,
            r#"[]"#,
            r#"[{"query":"{ a }"},{"b":1}]"#,
            r#"[1,2]"#,
            "",
            "{",
            "query=1",
        ] {
            assert!(labels(&format!("{JSON}{body}")).is_empty(), "{body}");
            let _ = super::change(
                &format!("{JSON}{body}"),
                0,
                &Change {
                    query: Some("a"),
                    variables: Some("{}"),
                },
            );
        }
        for text in [
            "",
            "GET",
            "GET /?query=shoes HTTP/1.1\n\n",
            "GET /?query HTTP/1.1",
            "\n\n{",
            "ä ö?ü",
        ] {
            assert!(labels(text).is_empty(), "{text}");
            let _ = super::change(
                text,
                0,
                &Change {
                    query: Some("a"),
                    variables: Some("{}"),
                },
            );
        }
        // Somebody is still writing this one.
        assert_eq!(
            read_draft(&format!("{JSON}{}", r#"{"query":"{ a "}"#)).len(),
            1
        );
    }

    #[test]
    fn every_request_can_become_the_question_for_the_schema() {
        let form = "POST /g HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded\r\n\r\nquery={a}&b=1";
        let plain = "POST /g HTTP/1.1\r\nContent-Type: application/graphql\r\n\r\n{a}";
        let get = "GET /g?query={a}&operationName=x HTTP/1.1\r\nHost: a\r\n\r\n";
        let json = format!("{JSON}{}", r#"[{"query":"{ a }"},{"query":"{ b }"}]"#);
        for text in [form, plain, get, &json] {
            let new = ask_schema(text).unwrap();
            assert_eq!(labels(&new), ["query IntrospectionQuery"], "{new}");
        }
        assert_eq!(ask_schema("GET / HTTP/1.1\r\n\r\n"), None);
    }

    #[test]
    fn long_requests_are_read_quickly() {
        let fields = "field(id: 1) { a b } ".repeat(20_000);
        let text = format!("{JSON}{{\"query\":\"{{ {fields} }}\"}}");
        let files = format!("{JSON}{}", "[".repeat(1 << 20))
            .replace("application/json", "multipart/form-data; boundary=x");
        let started = std::time::Instant::now();
        assert_eq!(labels(&text), ["query { field }"]);
        assert!(labels(&files).is_empty());
        println!("{} KB: {:?}", text.len() / 1024, started.elapsed());
        assert!(started.elapsed().as_secs() < 5);
    }
}
