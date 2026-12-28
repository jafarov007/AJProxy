//! GraphQL over WebSockets. There are two common ways to do that, which
//! clients name when they connect, and which differ in little more than the
//! names of messages. Sites in Ruby send it through a channel of Action Cable.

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
/// Action Cable, which GraphQL is only a guest of.
pub const CABLE: &str = "actioncable-v1-json";
/// The first message of a client, often with its token.
pub const INIT: &str = "connection_init";
pub const ACCEPTED: &str = "connection_ack";

const KINDS: [&str; 20] = [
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
    "welcome",
    "confirm_subscription",
    "reject_subscription",
    "disconnect",
];

/// What clients of Action Cable tell the server to do.
const COMMANDS: [&str; 3] = ["subscribe", "message", "unsubscribe"];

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
    /// Whether a client has to send it before it may ask.
    pub greets: bool,
    /// Others use the remaining words, too.
    pub is_certain: bool,
}

impl Message {
    pub fn asks(&self) -> bool {
        self.operation.is_some()
    }

    /// Whether it brings what was asked for, or the reason why not.
    pub fn answers(&self) -> bool {
        matches!(self.kind, "next" | "data" | "error" | "result")
    }

    /// Whether it belongs to a question.
    pub fn follows(&self) -> bool {
        self.answers() || matches!(self.kind, "complete" | "stop" | "start_ack" | "unsubscribe")
    }

    /// Whether the server has heard the greeting.
    pub fn accepts(&self) -> bool {
        let kinds = [ACCEPTED, "confirm_subscription", "reject_subscription"];
        kinds.contains(&self.kind)
    }
}

/// `None` for what cannot be such a message. Whether it is one can depend on
/// the others of its connection, see `Links`.
pub fn read(text: &str) -> Option<Message> {
    let has_word = ["\"type\"", "\"identifier\""]
        .iter()
        .any(|word| text.contains(word));
    if !text.trim_start().starts_with('{') || !has_word {
        return None;
    }
    let fields: Fields = serde_json::from_str(text).ok()?;
    if fields.contains_key("identifier") {
        return read_cable(text, &fields);
    }
    let kind = string(fields.get("type"))?;
    let kind = KINDS.into_iter().find(|known| *known == kind)?;
    let id = fields.get("id").map(|id| id.get().trim_matches('"'));
    let payload = fields.get("payload").map_or("", |payload| payload.get());
    let mut message = Message {
        kind,
        id: id.unwrap_or_default().to_string(),
        operation: None,
        detail: String::new(),
        greets: kind == INIT,
        is_certain: kind.starts_with("connection_"),
        failed: match kind {
            "error" | "connection_error" => true,
            "next" | "data" => answer::outcome(payload) != answer::Outcome::Fine,
            _ => false,
        },
    };
    message.detail = preview(payload);
    if matches!(kind, "subscribe" | "start") {
        message.asks_in(text)?;
    }
    Some(message)
}

impl Message {
    /// Takes over what the message asks for, or `None` if that is nothing.
    fn asks_in(&mut self, text: &str) -> Option<()> {
        let part = parts(text, true).pop()?;
        self.detail = preview(&part.variables.unwrap_or_default());
        self.operation = Some(Arc::new(part.operation));
        self.is_certain = true;
        Some(())
    }
}

/// The start of some JSON on one line.
fn preview(text: &str) -> String {
    let start: String = text.chars().take(2000).collect();
    let line = match text.len() == start.len() {
        true => json::compact(&start).unwrap_or(start),
        false => start,
    };
    line.chars().take(300).collect()
}

/// A message of Action Cable. The channel is what a question and its answers
/// have in common, as clients open one for each question.
fn read_cable(text: &str, fields: &Fields) -> Option<Message> {
    let id = string(fields.get("identifier"))?;
    let word = |name: &str| string(fields.get(name)).unwrap_or_default();
    let named = |kinds: &[&'static str], word: String| kinds.iter().copied().find(|k| *k == word);
    let answer: Option<Fields> = fields
        .get("message")
        .and_then(|message| serde_json::from_str(message.get()).ok());
    let is_end = |answer: &Fields| answer.get("more").is_some_and(|more| more.get() == "false");
    let is_over = answer.as_ref().is_some_and(is_end);
    let answer = answer.and_then(|answer| answer.get("result").map(|result| result.get()));
    let kind = named(&COMMANDS, word("command"))
        .or_else(|| named(&KINDS, word("type")))
        .or(answer.map(|_| "result"))
        .or(is_over.then_some("complete"))?;
    let mut message = Message {
        kind,
        operation: None,
        detail: preview(answer.unwrap_or(&id)),
        failed: kind == "reject_subscription"
            || answer.is_some_and(|text| answer::outcome(text) != answer::Outcome::Fine),
        greets: kind == "subscribe",
        // Most name the channel after what it is for.
        is_certain: id.to_ascii_lowercase().contains("graphql"),
        id,
    };
    if kind == "message" {
        message.asks_in(text)?;
    }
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
    if string(fields.get("command")).is_some_and(|command| command == "message") {
        let data = fields.get("data")?;
        return Some(Question {
            at: place(data),
            body: string(Some(data))?,
            is_quoted: true,
        });
    }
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

/// The same for Action Cable, over a channel that is open.
pub fn ask_cable(body: &str, channel: &str) -> Option<String> {
    let start = body.trim_end().strip_suffix('}')?;
    let data = json::compact(&format!("{start},\"action\":\"execute\"}}"))?;
    let message = [
        ("command", "message"),
        ("identifier", channel),
        ("data", &data),
    ];
    let pairs = message.map(|(name, value)| format!("\"{name}\":{}", serde_json::json!(value)));
    Some(format!("{{{}}}", pairs.join(",")))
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
        known.is_graphql |= message.is_certain;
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

    /// As `graphql-ruby-client` and Rails write them.
    #[test]
    fn questions_through_action_cable() {
        let channel = r#""identifier":"{\"channel\":\"GraphqlChannel\",\"channelId\":\"18f\"}""#;
        let ask = format!(
            r#"{{"command":"message",{channel},"data":"{{\"query\":\"subscription News($id: ID!) {{ news(id: $id) }}\",\"variables\":{{\"id\":\"7\"}},\"operationName\":\"News\",\"action\":\"execute\"}}"}}"#
        );
        let mut links = Links::default();
        let mut next = |id: u64, text: &str| links.next(&frame(1, id, text));
        assert!(next(1, r#"{"type":"welcome"}"#).is_none(), "any channel");
        let open = next(2, &format!(r#"{{"command":"subscribe",{channel}}}"#)).unwrap();
        assert!(open.message.greets && !open.message.asks());
        let ready = next(
            3,
            &format!(r#"{{{channel},"type":"confirm_subscription"}}"#),
        );
        assert!(ready.unwrap().message.accepts());
        let asked = next(4, &ask).unwrap();
        assert_eq!(asked.operation.unwrap().label(), "subscription News");
        assert_eq!(asked.message.detail, r#"{"id":"7"}"#);
        let link = next(
            5,
            &format!(r#"{{{channel},"message":{{"result":{{"data":{{"news":1}}}},"more":true}}}}"#),
        );
        let link = link.unwrap();
        assert_eq!((link.question, link.message.kind), (Some(4), "result"));
        assert!(link.message.answers() && !link.message.failed);
        assert_eq!(link.message.detail, r#"{"data":{"news":1}}"#);
        let link = next(
            6,
            &format!(r#"{{{channel},"message":{{"result":{{"errors":[{{"message":"no"}}]}}}}}}"#),
        );
        assert!(link.unwrap().message.failed);
        let link = next(7, &format!(r#"{{{channel},"message":{{"more":false}}}}"#)).unwrap();
        assert_eq!((link.question, link.message.kind), (Some(4), "complete"));
        let link = next(8, &format!(r#"{{"command":"unsubscribe",{channel}}}"#));
        assert_eq!(link.unwrap().question, Some(4));

        let new = Change {
            query: None,
            variables: Some(r#"{"id":"8"}"#),
        };
        assert_eq!(
            change(&ask, &new).unwrap(),
            ask.replace(r#"\"7\""#, r#"\"8\""#)
        );
        assert!(readable(&ask).unwrap().contains("  news(id: $id)"));
        let body = r#"{"query": "{ a }", "variables": {}}"#;
        let made = ask_cable(body, r#"{"channel":"GraphqlChannel"}"#).unwrap();
        assert_eq!(
            made,
            r#"{"command":"message","identifier":"{\"channel\":\"GraphqlChannel\"}","data":"{\"query\":\"{ a }\",\"variables\":{},\"action\":\"execute\"}"}"#
        );
        assert!(read(&made).unwrap().asks());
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
            r#"{"command":"message","identifier":"{\"channel\":\"Chat\"}","data":"{\"text\":\"hi\"}"}"#,
            r#"{"command":"message","identifier":"{}","data":"{\"query\":\"red shoes\"}"}"#,
            r#"{"command":"message","identifier":7}"#,
            r#"{"identifier":"{}","message":{"text":"hi"}}"#,
            r#"{"identifier":"{}","message":"result"}"#,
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
