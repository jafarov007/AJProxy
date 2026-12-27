//! GraphQL over WebSockets. There are two ways to do that, which clients name
//! when they connect. They differ in little more than the names of messages.

use serde_json::value::RawValue;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use super::{answer, string, Change, Fields, Operation, Part, LARGEST};
use crate::codec::json;
use crate::models::WsFrameEntry;

/// What servers mostly speak today.
pub const NEW: &str = "graphql-transport-ws";
/// The way of the first library, which has the name of the new one.
pub const OLD: &str = "graphql-ws";
/// The first message of a client, often with its token.
pub const INIT: &str = "connection_init";
pub const ACCEPTED: &str = "connection_ack";

const KINDS: [&str; 16] = [
    INIT,
    ACCEPTED,
    "connection_error",
    "connection_keep_alive",
    "connection_terminate",
    "subscribe",
    "start",
    "start_ack",
    "next",
    "data",
    "error",
    "complete",
    "stop",
    "ka",
    "ping",
    "pong",
];

/// Questions are read like the body of a request to this place.
const HEAD: &str = "POST /graphql HTTP/1.1\r\n\r\n";

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    /// The word that says what it is for.
    pub kind: &'static str,
    /// What questions and their answers have in common.
    pub id: String,
    /// What a question asks for.
    pub operation: Option<Arc<Operation>>,
    /// The start of the variables or of the answer.
    pub detail: String,
    /// Whether it tells of errors.
    pub failed: bool,
}

impl Message {
    pub fn asks(&self) -> bool {
        matches!(self.kind, "subscribe" | "start")
    }

    /// Whether it belongs to a question.
    pub fn follows(&self) -> bool {
        let kinds = ["next", "data", "error", "complete", "stop", "start_ack"];
        kinds.contains(&self.kind)
    }

    /// Others use the remaining words, too.
    fn is_certain(&self) -> bool {
        self.asks() || self.kind.starts_with("connection_")
    }
}

/// `None` for what cannot be such a message. Whether it is one can depend on
/// the others of its connection, see `Links`.
pub fn read(text: &str) -> Option<Message> {
    if !text.trim_start().starts_with('{') || !text.contains("\"type\"") {
        return None;
    }
    let fields: Fields = serde_json::from_str(text).ok()?;
    let kind = string(fields.get("type"))?;
    let kind = KINDS.into_iter().find(|known| *known == kind)?;
    let id = fields.get("id").map(|id| id.get().trim_matches('"'));
    let payload = fields.get("payload").map_or("", |payload| payload.get());
    let mut message = Message {
        kind,
        id: id.unwrap_or_default().to_string(),
        operation: None,
        detail: String::new(),
        failed: match kind {
            "error" | "connection_error" => true,
            "next" | "data" => answer::outcome(payload) != answer::Outcome::Fine,
            _ => false,
        },
    };
    let mut detail = payload.to_string();
    if message.asks() {
        let part = parts(text, true).pop()?;
        detail = part.variables.unwrap_or_default();
        message.operation = Some(Arc::new(part.operation));
    }
    let start: String = detail.chars().take(2000).collect();
    message.detail = match detail.len() == start.len() {
        true => json::compact(&start).unwrap_or(start),
        false => start,
    };
    message.detail = message.detail.chars().take(300).collect();
    Some(message)
}

/// The query of a message that is being written, or nothing.
pub fn read_draft(text: &str) -> Vec<Part> {
    parts(text, false)
}

struct Question {
    /// Where it is in the message.
    at: Range<usize>,
    body: String,
    /// AppSync wants it as JSON inside of a text.
    is_quoted: bool,
}

fn question(text: &str) -> Option<Question> {
    if text.len() > LARGEST {
        return None;
    }
    let place = |value: &RawValue| {
        let from = value.get().as_ptr() as usize - text.as_ptr() as usize;
        from..from + value.get().len()
    };
    let fields: Fields = serde_json::from_str(text).ok()?;
    let kind = string(fields.get("type"))?;
    if !matches!(kind.as_str(), "subscribe" | "start") {
        return None;
    }
    let payload = *fields.get("payload")?;
    let inside: Fields = serde_json::from_str(payload.get()).ok()?;
    if let (None, Some(data)) = (inside.get("query"), inside.get("data")) {
        if let Some(body) = string(Some(data)).filter(|body| body.trim_start().starts_with('{')) {
            return Some(Question {
                at: place(data),
                body,
                is_quoted: true,
            });
        }
    }
    Some(Question {
        at: place(payload),
        body: payload.get().to_string(),
        is_quoted: false,
    })
}

fn parts(text: &str, is_strict: bool) -> Vec<Part> {
    match question(text) {
        Some(question) => super::parts(HEAD, question.body.as_bytes(), is_strict),
        None => vec![],
    }
}

/// The message with another query or other variables. Everything else in it
/// stays as it is.
pub fn change(text: &str, change: &Change) -> Option<String> {
    let question = question(text)?;
    let changed = super::change(&format!("{HEAD}{}", question.body), 0, change)?;
    let mut body = changed[HEAD.len()..].to_string();
    if question.is_quoted {
        body = serde_json::to_string(&body).ok()?;
    }
    let mut out = text.to_string();
    out.replace_range(question.at, &body);
    Some(out)
}

/// A question as people write it.
pub fn readable(text: &str) -> Option<String> {
    let text = super::readable(&format!("{HEAD}{}", question(text)?.body))?;
    Some(text[HEAD.len()..].to_string())
}

/// The message that asks what the body of a request asks.
pub fn ask(body: &str, is_old: bool) -> String {
    let kind = if is_old { "start" } else { "subscribe" };
    format!(r#"{{"id":"1","type":"{kind}","payload":{body}}}"#)
}

/// Whether a client connects to speak GraphQL, by the head of its request.
pub fn is_offered(head: &str) -> bool {
    let offer = crate::net::message::header(head, "sec-websocket-protocol");
    let mut names = offer.unwrap_or_default().split(',').map(str::trim);
    names.any(|name| name == NEW || name == OLD)
}

/// What a message has to do with the others of its connection.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub message: Arc<Message>,
    /// What it asks for, or what was asked for if it is an answer.
    pub operation: Option<Arc<Operation>>,
    /// The number of the message that it answers.
    pub question: Option<u64>,
}

/// Finds out which messages belong together. They have to come in order.
#[derive(Default)]
pub struct Links(HashMap<u32, Known>);

#[derive(Default)]
struct Known {
    is_graphql: bool,
    /// The last question with each name, as names may be used again.
    questions: HashMap<String, (u64, Arc<Operation>)>,
}

impl Links {
    /// `None` if this is no GraphQL.
    pub fn next(&mut self, frame: &WsFrameEntry) -> Option<Link> {
        let message = frame.graphql()?.clone();
        let known = self.0.entry(frame.connection_id).or_default();
        known.is_graphql |= message.is_certain();
        if !known.is_graphql {
            return None;
        }
        let mut link = Link {
            operation: message.operation.clone(),
            question: None,
            message,
        };
        let id = &link.message.id;
        if let Some(operation) = &link.operation {
            let question = (frame.id, operation.clone());
            known.questions.insert(id.clone(), question);
        } else if link.message.follows() {
            if let Some((question, operation)) = known.questions.get(id) {
                link.question = Some(*question);
                link.operation = Some(operation.clone());
            }
        }
        Some(link)
    }
}

impl WsFrameEntry {
    /// The message in GraphQL that this could be.
    pub fn graphql(&self) -> Option<&Arc<Message>> {
        let read = || match self.opcode {
            crate::models::WsOpcode::Text => read(&self.payload).map(Arc::new),
            _ => None,
        };
        self.graphql.get_or_init(read).as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{WsDirection, WsOpcode};
    use crate::proxy::websocket::protocol::WsRawFrame;

    const ASK: &str = r#"{"id":"a","type":"subscribe","payload":{"query":"subscription News($id: ID!) { news(id: $id) }","variables": {"id":12345678901234567890},"extensions":{"x":1.10}}}"#;

    fn frame(connection: u32, id: u64, text: &str) -> WsFrameEntry {
        let raw = WsRawFrame {
            fin: true,
            reserved: 0,
            opcode_u8: WsOpcode::Text.code(),
            mask_key: None,
            payload: text.into(),
        };
        let mut entry = WsFrameEntry::new(connection, WsDirection::ClientToServer, &raw);
        entry.id = id;
        entry
    }

    #[test]
    fn questions_are_read_and_changed_in_place() {
        let message = read(ASK).unwrap();
        assert!(message.asks() && !message.failed);
        assert_eq!(message.id, "a");
        assert_eq!(message.operation.unwrap().label(), "subscription News");
        assert_eq!(message.detail, r#"{"id":12345678901234567890}"#);
        let changed = |query, variables| change(ASK, &Change { query, variables }).unwrap();
        assert_eq!(changed(None, None), ASK);
        assert_eq!(
            changed(None, Some("{\"id\":7}")),
            ASK.replace("12345678901234567890", "7")
        );
        let new = changed(Some("{ a(b: \"c\") }"), None);
        assert!(
            new.contains(r#""query":"{ a(b: \"c\") }","variables": {"id""#),
            "{new}"
        );
        assert!(new.ends_with(r#""extensions":{"x":1.10}}}"#), "{new}");
        let text = readable(ASK).unwrap();
        assert!(text.starts_with("subscription News"), "{text}");
        assert!(text.contains("# Variables\n{\n  \"id\": 123"), "{text}");
        // While it is being written.
        let draft = ASK.replace("news(id: $id) }", "news(");
        assert!(read(&draft).is_none());
        assert_eq!(read_draft(&draft).len(), 1);
    }

    #[test]
    fn questions_inside_of_a_text() {
        let text = r#"{"id":"1","type":"start","payload":{"data":"{\"query\":\"subscription { news }\",\"variables\":{}}","extensions":{"authorization":{"host":"a"}}}}"#;
        let message = read(text).unwrap();
        assert_eq!(message.operation.unwrap().label(), "subscription { news }");
        let new = Change {
            query: None,
            variables: Some("{\"a\":\"b\"}"),
        };
        let changed = change(text, &new).unwrap();
        assert_eq!(changed, text.replace("{}}\"", r#"{\"a\":\"b\"}}""#));
    }

    #[test]
    fn answers_belong_to_the_last_question_with_their_name() {
        let next = r#"{"id":"a","type":"next","payload":{"data":{"news":1}}}"#;
        let refused = r#"{"id":"a","type":"next","payload":{"errors":[{"message":"no"}]}}"#;
        let other = ASK.replace("News", "Old");
        let mut links = Links::default();
        assert!(links.next(&frame(1, 1, next)).is_none(), "no GraphQL yet");
        let init = links.next(&frame(
            1,
            2,
            r#"{"type":"connection_init","payload":{"t":"x"}}"#,
        ));
        assert_eq!(init.unwrap().message.detail, "{\"t\":\"x\"}");
        links.next(&frame(1, 3, &other)).unwrap();
        assert_eq!(links.next(&frame(1, 4, next)).unwrap().question, Some(3));
        links.next(&frame(2, 5, ASK)).unwrap();
        assert_eq!(links.next(&frame(1, 6, next)).unwrap().question, Some(3));
        links.next(&frame(1, 7, ASK)).unwrap();
        let link = links.next(&frame(1, 8, refused)).unwrap();
        assert_eq!(link.question, Some(7));
        assert_eq!(link.operation.unwrap().name, "News");
        assert!(link.message.failed);
        let unknown = next.replace("\"a\"", "\"z\"");
        let link = links.next(&frame(1, 9, &unknown)).unwrap();
        assert_eq!((link.question, link.operation), (None, None));
    }

    #[test]
    fn other_messages_are_left_alone() {
        for text in [
            r#"{"type":"subscribe","channel":"orders"}"#,
            r#"{"type":"subscribe","payload":{"channel":"orders"}}"#,
            r#"{"type":"subscribe","payload":{"query":"red shoes"}}"#,
            r#"{"type":"subscribe","payload":"orders"}"#,
            r#"{"type":["next"]}"#,
            r#"{"type":"order","id":1}"#,
            r#"{"type":"next""#,
            "\"type\"",
            "",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
        let mut links = Links::default();
        for text in [
            r#"{"type":"error","code":403}"#,
            r#"{"type":"data","id":"1"}"#,
            r#"{"type":"ping"}"#,
        ] {
            assert_eq!(links.next(&frame(1, 1, text)), None, "{text}");
        }
        assert!(is_offered(
            "GET / HTTP/1.1\r\nSec-WebSocket-Protocol: chat, graphql-ws"
        ));
        assert!(!is_offered(
            "GET / HTTP/1.1\r\nSec-WebSocket-Protocol: chat"
        ));
    }
}
