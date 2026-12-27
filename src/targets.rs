//! Hosts and paths of the captured traffic, with what was sent to them.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, Mutex};

use crate::graphql::socket::Links;
use crate::graphql::{self, document};
use crate::insight::is_id;
use crate::models::{HttpEntry, Target, WsConnection, WsFrameEntry, WS_REPEATER};
use crate::net::message::{header, headers};

#[derive(Default)]
pub struct Targets {
    pub hosts: Vec<Host>,
}

pub struct Host {
    /// Scheme, host and port.
    pub origin: String,
    /// The same without what is usual.
    pub name: String,
    pub requests: usize,
    pub endpoints: Vec<Endpoint>,
}

/// Requests whose paths only differ in ids, and that ask for the same if they
/// ask in GraphQL.
pub struct Endpoint {
    /// With the operation after a space, if there is one.
    pub path: String,
    /// What it asks for in GraphQL.
    pub operation: Option<graphql::Operation>,
    /// Answers that tell of errors, although their status does not.
    pub failed: usize,
    pub requests: usize,
    /// Status codes and how often they came, by method.
    pub answers: BTreeMap<String, BTreeMap<u16, usize>>,
    pub inputs: Vec<Input>,
    pub last_seen: String,
    pub median_ms: u64,
    pub entries: Arc<HashSet<u32>>,
    /// The newest request of each method.
    pub latest: BTreeMap<String, u32>,
    /// How many of the requests were messages of a WebSocket.
    pub messages: usize,
    /// How many messages came back to them.
    pub message_answers: usize,
    pub newest_message: Option<u64>,
}

/// Something that was asked for over a WebSocket.
#[derive(Clone)]
struct Question<'a> {
    frame: &'a WsFrameEntry,
    answers: usize,
    has_failed: bool,
}

/// What was sent to one endpoint.
#[derive(Default)]
struct Seen<'a> {
    entries: Vec<&'a HttpEntry>,
    questions: Vec<Question<'a>>,
}

type Hosts<'a> = BTreeMap<String, BTreeMap<String, Seen<'a>>>;

/// Adds what pages asked for in GraphQL over their WebSockets.
fn add_questions<'a>(
    hosts: &mut Hosts<'a>,
    connections: &[WsConnection],
    frames: &'a [Arc<WsFrameEntry>],
) {
    let mut links = Links::default();
    let mut questions: BTreeMap<u64, Question> = BTreeMap::new();
    for frame in frames {
        let Some(link) = links.next(frame) else {
            continue;
        };
        if link.message.asks() {
            let question = Question {
                frame,
                answers: 0,
                has_failed: false,
            };
            questions.insert(frame.id, question);
        } else if let Some(question) = link.question.and_then(|id| questions.get_mut(&id)) {
            question.answers += usize::from(matches!(link.message.kind, "next" | "data" | "error"));
            question.has_failed |= link.message.failed;
        }
    }
    let own = connections.iter().filter(|c| c.client_addr != WS_REPEATER);
    let places: BTreeMap<u32, (String, &str)> = own
        .filter_map(|c| Some((c.id, (Target::from_url(&c.url)?.url(), c.path.as_str()))))
        .collect();
    for question in questions.into_values() {
        let asked = question
            .frame
            .graphql()
            .and_then(|own| own.operation.as_ref());
        let place = places.get(&question.frame.connection_id);
        let (Some(asked), Some((origin, path))) = (asked, place) else {
            continue;
        };
        let paths = hosts.entry(origin.clone()).or_default();
        for place in graphql::places(path, std::slice::from_ref(&**asked)) {
            let seen = paths.entry(place).or_default();
            seen.questions.push(question.clone());
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Input {
    pub name: String,
    pub place: &'static str,
    /// The first ones that were seen.
    pub samples: Vec<String>,
    pub count: usize,
}

impl Endpoint {
    /// Many operations share a path, so they go by their own names.
    pub fn title(&self) -> &str {
        match self.path.split_once(' ') {
            Some((_, label)) => label,
            None => &self.path,
        }
    }

    pub fn has_errors(&self) -> bool {
        let mut codes = self.answers.values().flat_map(BTreeMap::keys);
        self.failed > 0 || codes.any(|code| *code == 0 || *code >= 400)
    }

    pub fn newest(&self) -> Option<u32> {
        self.latest.values().max().copied()
    }
}

type Values = BTreeMap<(usize, String, &'static str), BTreeSet<String>>;

impl Targets {
    #[cfg(test)]
    pub fn new(entries: &[Arc<HttpEntry>]) -> Self {
        Self::with_sockets(entries, &[], &[])
    }

    pub fn with_sockets(
        entries: &[Arc<HttpEntry>],
        connections: &[WsConnection],
        frames: &[Arc<WsFrameEntry>],
    ) -> Self {
        let mut hosts = Hosts::new();
        for entry in entries.iter().filter(|e| e.method != "CONNECT") {
            let origin = Target::from_url(&entry.url)
                .map(|t| t.url())
                .unwrap_or_else(|| entry.host.clone());
            let paths = hosts.entry(origin).or_default();
            for place in graphql::places(&entry.path, entry.operations()) {
                paths.entry(place).or_default().entries.push(entry);
            }
        }
        add_questions(&mut hosts, connections, frames);
        let hosts = hosts.into_iter().map(|(origin, paths)| Host {
            name: origin
                .strip_prefix("https://")
                .unwrap_or(&origin)
                .to_string(),
            requests: {
                // One request can ask for several things.
                let all = paths.values().flat_map(|seen| &seen.entries);
                let messages: usize = paths.values().map(|seen| seen.questions.len()).sum();
                all.map(|entry| entry.id).collect::<HashSet<_>>().len() + messages
            },
            endpoints: paths.into_iter().map(endpoint).collect(),
            origin,
        });
        Self {
            hosts: hosts.collect(),
        }
    }

    pub fn find(&self, origin: &str, path: &str) -> Option<(&Host, &Endpoint)> {
        let host = self.hosts.iter().find(|h| h.origin == origin)?;
        Some((host, host.endpoints.iter().find(|e| e.path == path)?))
    }
}

fn endpoint((path, seen): (String, Seen)) -> Endpoint {
    let Seen { entries, questions } = seen;
    let mut answers: BTreeMap<String, BTreeMap<u16, usize>> = BTreeMap::new();
    let mut latest = BTreeMap::new();
    let mut values = Values::new();
    let mut last_seen = "";
    let wanted = path.split_once(' ').map(|(_, label)| label.to_string());
    for entry in &entries {
        let codes = answers.entry(entry.method.clone()).or_default();
        *codes.entry(entry.status_code).or_default() += 1;
        let newest = latest.entry(entry.method.clone()).or_insert(entry.id);
        *newest = entry.id.max(*newest);
        last_seen = last_seen.max(&entry.timestamp);
        collect(entry, wanted.as_deref(), &mut values);
    }
    for Question { frame, .. } in &questions {
        last_seen = last_seen.max(&frame.timestamp);
        for part in graphql::socket::read_draft(&frame.payload) {
            collect_part(&part, &mut values);
        }
    }
    let mut times: Vec<_> = entries.iter().map(|e| e.duration_ms).collect();
    times.sort_unstable();
    let inputs = values.into_iter().map(|((_, name, place), values)| Input {
        name,
        place,
        count: values.len(),
        samples: values.into_iter().take(4).collect(),
    });
    let operation = wanted.and_then(|label| {
        let messages = questions
            .iter()
            .filter_map(|question| question.frame.graphql());
        let messages = messages.filter_map(|message| message.operation.as_deref());
        let requests = entries.iter().flat_map(|entry| entry.operations());
        let mut all = requests.chain(messages);
        all.find(|own| own.label() == label).cloned()
    });
    Endpoint {
        path,
        operation,
        failed: entries.iter().filter(|e| e.has_graphql_errors()).count()
            + questions.iter().filter(|own| own.has_failed).count(),
        requests: entries.len() + questions.len(),
        answers,
        inputs: inputs.collect(),
        last_seen: last_seen.to_string(),
        median_ms: times.get(times.len() / 2).copied().unwrap_or(0),
        entries: Arc::new(entries.iter().map(|e| e.id).collect()),
        latest,
        messages: questions.len(),
        message_answers: questions.iter().map(|own| own.answers).sum(),
        newest_message: questions.iter().map(|own| own.frame.id).max(),
    }
}

/// Notes a value that a client can choose. Long lists of values only need
/// their number up to a point.
fn note(values: &mut Values, order: usize, name: &str, place: &'static str, value: &str) {
    let seen = values.entry((order, name.to_string(), place)).or_default();
    if seen.len() < 1000 && !name.is_empty() {
        seen.insert(value.chars().take(200).collect());
    }
}

/// The variables and arguments of something that is asked for in GraphQL.
fn collect_part(part: &graphql::Part, values: &mut Values) {
    if let Some(Ok(value)) = part.variables.as_deref().map(serde_json::from_str) {
        json(&value, String::new(), &mut |name, value| {
            note(values, 100, name, "variable", value)
        });
    }
    let query = part.query.as_deref().unwrap_or_default();
    for literal in document::literals(query) {
        note(values, 101, literal.name, "argument", &query[literal.at]);
    }
}

/// Everything in a request that a client can choose, only for the operation
/// `wanted` if it asks in GraphQL.
fn collect(entry: &HttpEntry, wanted: Option<&str>, values: &mut Values) {
    /// Larger bodies are uploads rather than parameters.
    const MAX_BODY: usize = 64 * 1024;

    if wanted.is_some() {
        let parts = graphql::read(&entry.request_headers, &entry.request_body);
        let parts = parts
            .iter()
            .filter(|part| Some(part.operation.label().as_str()) == wanted);
        parts.for_each(|part| collect_part(part, values));
    }
    let mut add = |order: usize, name: &str, place: &'static str, value: &str| {
        note(values, order, name, place, value)
    };
    let (path, query) = entry.path.split_once('?').unwrap_or((&entry.path, ""));
    let parts: Vec<_> = path.split('/').collect();
    let ids = parts.iter().filter(|part| is_id(part)).count();
    for (i, part) in parts.iter().enumerate().filter(|(_, part)| is_id(part)) {
        let owner = parts.get(i.wrapping_sub(1)).copied().unwrap_or("");
        let name = if ids > 1 && !owner.is_empty() {
            format!("{owner} id")
        } else {
            "id".to_string()
        };
        add(i, &name, "path", part);
    }
    let head = &entry.request_headers;
    if wanted.is_none() {
        for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
            add(100, &name, "query", &value);
        }
    }
    if wanted.is_some() {
        // The body is what was read just now.
    } else if let Ok(body) = std::str::from_utf8(&entry.request_body) {
        let kind = header(head, "content-type")
            .unwrap_or_default()
            .to_lowercase();
        if body.len() > MAX_BODY {
            // Nothing to list.
        } else if kind.contains("x-www-form-urlencoded") {
            for (name, value) in url::form_urlencoded::parse(body.trim().as_bytes()) {
                add(101, &name, "form", &value);
            }
        } else if body.trim_start().starts_with(['{', '[']) {
            if let Ok(value) = serde_json::from_str(body) {
                json(&value, String::new(), &mut |name, value| {
                    add(102, name, "JSON body", value)
                });
            }
        }
    }
    for (_, cookies) in headers(head).filter(|(name, _)| name.eq_ignore_ascii_case("cookie")) {
        for (name, value) in cookies.split(';').filter_map(|c| c.trim().split_once('=')) {
            add(103, name, "cookie", value);
        }
    }
}

/// Calls `add` with the way to every value, such as `lines[].sku`.
fn json(value: &serde_json::Value, name: String, add: &mut impl FnMut(&str, &str)) {
    match value {
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                let dot = if name.is_empty() { "" } else { "." };
                json(value, format!("{name}{dot}{key}"), add);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                json(item, format!("{name}[]"), add);
            }
        }
        serde_json::Value::String(text) => add(&name, text),
        other => add(&name, &other.to_string()),
    }
}

/// How many requests Repeater and Intruder sent to each endpoint.
static TESTS: Mutex<BTreeMap<String, usize>> = Mutex::new(BTreeMap::new());

/// `operations` is what the request asks for in GraphQL.
pub fn note_test(target: &Target, path: &str, operations: &[graphql::Operation]) {
    /// Attacks can try millions of paths that do not exist.
    const MOST: usize = 20_000;

    if let Ok(mut tests) = TESTS.lock() {
        for place in graphql::places(path, operations) {
            let key = format!("{}{place}", target.url());
            if tests.len() < MOST || tests.contains_key(&key) {
                *tests.entry(key).or_default() += 1;
            }
        }
    }
}

pub fn tests() -> BTreeMap<String, usize> {
    TESTS.lock().map(|tests| tests.clone()).unwrap_or_default()
}

pub fn restore_tests(saved: BTreeMap<String, usize>) {
    if let Ok(mut tests) = TESTS.lock() {
        *tests = saved;
    }
}

pub fn tests_of(tests: &BTreeMap<String, usize>, host: &Host, endpoint: &Endpoint) -> usize {
    let key = format!("{}{}", host.origin, endpoint.path);
    tests.get(&key).copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u32, method: &str, path: &str, status_code: u16, body: &str) -> Arc<HttpEntry> {
        Arc::new(HttpEntry {
            id,
            method: method.into(),
            path: path.into(),
            url: format!("https://a.test{path}"),
            status_code,
            timestamp: format!("2026-12-27 10:00:{id:02}.000"),
            request_headers: "X / HTTP/1.1\r\nCookie: s=1; t=2".into(),
            request_body: body.into(),
            ..Default::default()
        })
    }

    #[test]
    fn requests_are_grouped_by_what_they_address() {
        let entries = [
            entry(1, "GET", "/orders/7?expand=lines", 200, ""),
            entry(2, "GET", "/orders/8", 404, ""),
            entry(
                3,
                "PUT",
                "/orders/8",
                200,
                r#"{"a":{"b":[{"c":1},{"c":2}]}}"#,
            ),
            entry(4, "GET", "/orders", 200, ""),
        ];
        let targets = Targets::new(&entries);
        assert_eq!(targets.hosts.len(), 1);
        assert_eq!(targets.hosts[0].name, "a.test");
        let (_, order) = targets.find("https://a.test", "/orders/{id}").unwrap();
        assert_eq!(order.requests, 3);
        assert_eq!(order.answers["GET"], BTreeMap::from([(200, 1), (404, 1)]));
        assert_eq!((order.newest(), order.latest["GET"]), (Some(3), 2));
        assert!(order.has_errors());
        let inputs: Vec<_> = order
            .inputs
            .iter()
            .map(|i| (i.name.as_str(), i.place, i.count))
            .collect();
        assert_eq!(
            inputs,
            [
                ("id", "path", 2),
                ("expand", "query", 1),
                ("a.b[].c", "JSON body", 2),
                ("s", "cookie", 1),
                ("t", "cookie", 1)
            ]
        );
    }

    /// The page does this again for every new request.
    #[test]
    fn many_queries_are_sorted_quickly() {
        let query =
            "query Order($id: ID!) { order(id: $id) { id total customer { name address } } }";
        let entries: Vec<_> = (0..20_000)
            .map(|id| {
                let body = serde_json::json!({ "query": query, "variables": { "id": id } });
                Arc::new(HttpEntry {
                    response_body: br#"{"data":{"order":null},"errors":[{"message":"no"}]}"#
                        .to_vec(),
                    ..HttpEntry::clone(&entry(id, "POST", "/graphql", 200, &body.to_string()))
                })
            })
            .collect();
        for round in ["first", "second"] {
            let started = std::time::Instant::now();
            let targets = Targets::new(&entries);
            println!("{round} time: {:?}", started.elapsed());
            assert_eq!(targets.hosts[0].endpoints[0].failed, 20_000);
            assert!(started.elapsed().as_secs() < 30);
        }
    }

    #[test]
    fn questions_over_websockets_count() {
        use crate::models::{WsDirection, WsOpcode};
        let connection = |id: u32, client: &str| WsConnection {
            id,
            url: "https://a.test/graphql?v=1".into(),
            path: "/graphql?v=1".into(),
            client_addr: client.into(),
            ..Default::default()
        };
        let connections = [connection(1, "127.0.0.1:5"), connection(2, WS_REPEATER)];
        let mut frames = vec![];
        for i in 0..50_000_u64 {
            let id = i / 5;
            let text = match i % 5 {
                0 => format!(
                    r#"{{"id":"{id}","type":"subscribe","payload":{{"query":"subscription News($id: ID!) {{ news(id: $id) }}","variables":{{"id":{id}}}}}}}"#
                ),
                4 => format!(r#"{{"id":"{id}","type":"error","payload":[{{"message":"no"}}]}}"#),
                _ => format!(r#"{{"id":"{id}","type":"next","payload":{{"data":{{"news":1}}}}}}"#),
            };
            frames.push(Arc::new(WsFrameEntry {
                id: i,
                connection_id: 1 + u32::from(id >= 9_000),
                timestamp: "2026-12-27 10:00:00.000".into(),
                direction: WsDirection::ClientToServer,
                opcode: WsOpcode::Text,
                length: text.len(),
                payload: text,
                payload_bytes: vec![],
                is_final: true,
                graphql: Default::default(),
            }));
        }
        let entries = [entry(1, "GET", "/graphql?v=1", 101, "")];
        for round in ["first", "second"] {
            let started = std::time::Instant::now();
            let targets = Targets::with_sockets(&entries, &connections, &frames);
            println!("{round} time: {:?}", started.elapsed());
            let (host, news) = targets
                .find("https://a.test", "/graphql subscription News")
                .unwrap();
            // Without those that the Repeater sent.
            assert_eq!(
                (news.requests, news.messages, news.failed),
                (9_000, 9_000, 9_000)
            );
            assert_eq!((news.message_answers, host.requests), (36_000, 9_001));
            assert_eq!(news.newest_message, Some(8_999 * 5));
            assert_eq!(
                (news.inputs[0].place, news.inputs[0].count),
                ("variable", 1_000)
            );
            assert!(news.entries.is_empty() && news.newest().is_none());
            assert!(started.elapsed().as_secs() < 30);
        }
    }
}
