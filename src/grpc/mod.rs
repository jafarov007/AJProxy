//! Messages of gRPC and others that are written with Protobuf: what is in
//! them, and how to change it without touching anything else.

pub mod proto;
pub mod reflection;
pub mod schema;
pub mod text;
pub mod wire;

use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::DecodePaddingMode;
use base64::Engine;
use std::cell::Cell;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use crate::graphql::answer::Outcome;
use crate::net::body::decode_content;
use crate::net::message::{header, Request};
pub use schema::Schema;
use text::Types;

/// Larger bodies are files rather than something to read.
const LARGEST: usize = 4 << 20;
/// More messages at once are not listed one by one.
const MOST: usize = 1000;

const PACKED: u8 = 1;
/// The status of a call at the end of a body, as browsers get it.
const IS_STATUS: u8 = 0x80;
/// The same in the protocol of Connect.
const IS_END: u8 = 2;

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// Schemas that somebody has opened, the newest last.
static KNOWN: RwLock<Vec<Arc<Schema>>> = RwLock::new(Vec::new());

/// Changes with the schemas.
static VERSION: AtomicU64 = AtomicU64::new(0);

pub fn version() -> u64 {
    VERSION.load(Ordering::Relaxed)
}

pub fn set_schemas(schemas: Vec<Arc<Schema>>) {
    VERSION.fetch_add(1, Ordering::Relaxed);
    *KNOWN.write().unwrap_or_else(|e| e.into_inner()) = schemas;
}

/// The one that knows a method, and the type of its messages.
fn schema_for(path: &str, is_request: bool) -> Option<(Arc<Schema>, String)> {
    let known = KNOWN.read().unwrap_or_else(|e| e.into_inner());
    known.iter().rev().find_map(|schema| {
        let name = schema.type_of(path, is_request)?;
        Some((schema.clone(), name.to_string()))
    })
}

/// How messages are put into a body.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Carrier {
    /// Each with a byte about it and its length in front.
    Frames,
    /// The same as Base64, for browsers.
    Text,
    /// Only one, and nothing around it.
    Plain,
}

/// The carrier, and whether the messages are JSON.
fn carrier(head: &str) -> Option<(Carrier, bool)> {
    let kind = header(head, "content-type")?.to_ascii_lowercase();
    let kind = kind.split(';').next()?.trim();
    let carrier = match kind {
        _ if kind.starts_with("application/grpc-web-text") => Carrier::Text,
        _ if kind.starts_with("application/grpc") => Carrier::Frames,
        _ if kind.starts_with("application/connect+") => Carrier::Frames,
        "application/proto"
        | "application/protobuf"
        | "application/x-protobuf"
        | "application/vnd.google.protobuf" => Carrier::Plain,
        _ => return None,
    };
    Some((carrier, kind.ends_with("+json")))
}

/// Whether a request or an answer has messages like these.
pub fn is_one(head: &str) -> bool {
    carrier(head).is_some()
}

/// Whether the messages are written with Protobuf, and not as JSON.
pub fn is_protobuf(head: &str) -> bool {
    carrier(head).is_some_and(|(_, is_json)| !is_json)
}

/// A part of a body as it was sent.
#[derive(Clone, Debug, PartialEq)]
struct Frame {
    about: u8,
    data: Vec<u8>,
}

struct Frames {
    carrier: Carrier,
    is_json: bool,
    /// How messages are compressed that say they are.
    packing: String,
    list: Vec<Frame>,
    /// The start of a message that did not arrive as a whole.
    rest: Vec<u8>,
    /// How many bytes may still come out of compressed messages.
    room: Cell<usize>,
}

impl Frames {
    fn read(head: &str, body: &[u8]) -> Option<Self> {
        let (carrier, is_json) = carrier(head)?;
        let packing = ["grpc-encoding", "connect-content-encoding"]
            .iter()
            .find_map(|name| header(head, name));
        let mut frames = Self {
            carrier,
            is_json,
            packing: packing.unwrap_or("identity").to_ascii_lowercase(),
            list: vec![],
            rest: vec![],
            room: Cell::new(4 * LARGEST),
        };
        if body.len() > LARGEST {
            return None;
        }
        let decoded;
        let mut rest = match carrier {
            Carrier::Plain => {
                let data = body.to_vec();
                frames.list.push(Frame { about: 0, data });
                return Some(frames);
            }
            Carrier::Frames => body,
            Carrier::Text => {
                decoded = from_base64(body)?;
                &decoded
            }
        };
        while let Some((start, more)) = rest.split_first_chunk::<5>() {
            let length = u32::from_be_bytes([start[1], start[2], start[3], start[4]]);
            let Some((data, more)) = more.split_at_checked(length as usize) else {
                break;
            };
            frames.list.push(Frame {
                about: start[0],
                data: data.to_vec(),
            });
            rest = more;
        }
        frames.rest = rest.to_vec();
        Some(frames)
    }

    fn write(&self) -> Vec<u8> {
        let mut out = vec![];
        for frame in &self.list {
            if self.carrier != Carrier::Plain {
                out.push(frame.about);
                out.extend((frame.data.len() as u32).to_be_bytes());
            }
            out.extend_from_slice(&frame.data);
        }
        out.extend_from_slice(&self.rest);
        match self.carrier {
            Carrier::Text => BASE64.encode(out).into_bytes(),
            _ => out,
        }
    }

    /// What is in a frame, without its compression.
    fn open(&self, frame: &Frame) -> Result<Vec<u8>, String> {
        if frame.about & PACKED == 0 {
            return Ok(frame.data.clone());
        }
        // Small bodies can become very large ones.
        let room = self.room.get();
        let limit = room as u64 + 1;
        let mut out = vec![];
        let unpacked = match self.packing.as_str() {
            "gzip" => flate2::read::GzDecoder::new(&frame.data[..])
                .take(limit)
                .read_to_end(&mut out)
                .is_ok(),
            "deflate" => flate2::read::ZlibDecoder::new(&frame.data[..])
                .take(limit)
                .read_to_end(&mut out)
                .is_ok(),
            "identity" => false,
            other => {
                let head = format!("HTTP/2 200\r\ncontent-encoding: {other}");
                let decoded = decode_content(&head, &frame.data);
                out = decoded.unwrap_or_default();
                !out.is_empty()
            }
        };
        self.room.set(room.saturating_sub(out.len()));
        match unpacked && out.len() <= room {
            true => Ok(out),
            false => Err(format!("it is compressed with {}", self.packing)),
        }
    }

    fn close(&self, about: u8, data: Vec<u8>) -> Result<Vec<u8>, String> {
        if about & PACKED == 0 {
            return Ok(data);
        }
        let level = flate2::Compression::default();
        let packed = match self.packing.as_str() {
            "gzip" => {
                let mut encoder = flate2::write::GzEncoder::new(vec![], level);
                encoder.write_all(&data).and_then(|()| encoder.finish())
            }
            "deflate" => {
                let mut encoder = flate2::write::ZlibEncoder::new(vec![], level);
                encoder.write_all(&data).and_then(|()| encoder.finish())
            }
            other => return Err(format!("Messages with {other} can only be read")),
        };
        packed.map_err(|error| error.to_string())
    }

    /// One message as text. `None` if it is no Protobuf after all.
    fn show(&self, frame: &Frame, types: Option<Types<'_>>) -> Result<String, String> {
        let data = self.open(frame)?;
        let is_text = self.is_json
            || self.carrier != Carrier::Plain && frame.about & (IS_STATUS | IS_END) != 0;
        if is_text {
            let text = String::from_utf8_lossy(&data).into_owned();
            return Ok(crate::codec::json::indent(&text).unwrap_or(text));
        }
        text::show(&data, types).ok_or_else(|| "it is no message of Protobuf".into())
    }
}

/// Browsers get the parts of a stream as Base64, each with its own end.
fn from_base64(body: &[u8]) -> Option<Vec<u8>> {
    let text: Vec<u8> = body
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut out = vec![];
    let mut start = 0;
    for (at, _) in text.iter().enumerate().skip(1) {
        // A letter after a padding starts a new part.
        if text[at - 1] == b'=' && text[at] != b'=' {
            out.extend(BASE64.decode(&text[start..at]).ok()?);
            start = at;
        }
    }
    let rest = &text[start..];
    match BASE64.decode(rest) {
        Ok(data) => out.extend(data),
        // The transfer stopped in the middle.
        Err(_) => out.extend(BASE64.decode(&rest[..rest.len() / 4 * 4]).ok()?),
    }
    Some(out)
}

/// The messages of a body as text. `None` if there are none to read.
pub fn readable(path: &str, is_request: bool, head: &str, body: &[u8]) -> Option<String> {
    let frames = Frames::read(head, body)?;
    if body.is_empty() || frames.list.is_empty() && frames.rest.is_empty() {
        return None;
    }
    let known = schema_for(path, is_request);
    let types = known
        .as_ref()
        .and_then(|(schema, name)| Types::of(schema, name));
    if frames.carrier == Carrier::Plain {
        return frames.show(&frames.list[0], types).ok();
    }
    let is_message = |frame: &Frame| frame.about & (IS_STATUS | IS_END) == 0;
    let count = frames.list.iter().filter(|frame| is_message(frame)).count();
    let mut parts = vec![];
    let mut number = 0;
    for frame in frames.list.iter().take(MOST) {
        let mut part = String::new();
        if !is_message(frame) {
            part += "# The end\n";
        } else {
            number += 1;
            if count > 1 {
                part += &format!("# Message {number} of {count}\n");
            }
        }
        part += &match frames.show(frame, types) {
            Ok(text) if text.is_empty() => "# Empty, so everything has its default value\n".into(),
            Ok(text) => text,
            Err(error) => format!("# {} bytes, but {error}\n", frame.data.len()),
        };
        parts.push(part.trim_end().to_string());
    }
    if frames.list.len() > MOST {
        parts.push(format!("# {} more", frames.list.len() - MOST));
    }
    if !frames.rest.is_empty() {
        parts.push(format!(
            "# {} bytes of a message that is not complete",
            frames.rest.len()
        ));
    }
    Some(parts.join("\n\n"))
}

/// A message to show it, with the body as text if it is of Protobuf.
pub fn message_text(path: &str, is_request: bool, head: &str, body: &[u8]) -> String {
    match readable(path, is_request, head, body) {
        Some(text) => format!("{head}\r\n\r\n{text}"),
        None => crate::net::message::message_text(head, body),
    }
}

/// The messages of a request or an answer, to edit them one by one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Editable {
    /// Each as text, or why it cannot be shown.
    pub messages: Vec<Result<String, String>>,
    /// The type, if it is known.
    pub name: Option<String>,
}

pub fn editable(path: &str, is_request: bool, head: &str, body: &[u8]) -> Option<Editable> {
    let frames = Frames::read(head, body)?;
    if !frames.rest.is_empty() && frames.list.is_empty() {
        return None;
    }
    let known = schema_for(path, is_request);
    let types = known
        .as_ref()
        .and_then(|(schema, name)| Types::of(schema, name));
    let messages = frames.list.iter().take(MOST);
    Some(Editable {
        messages: messages.map(|frame| frames.show(frame, types)).collect(),
        name: known.map(|(_, name)| name),
    })
}

/// Puts a message that was edited into a body.
pub fn change(
    path: &str,
    is_request: bool,
    message: &Request,
    at: usize,
    new: &str,
) -> Result<Vec<u8>, String> {
    let mut frames = Frames::read(&message.head, &message.body).ok_or("this is no gRPC")?;
    let known = schema_for(path, is_request);
    let types = known
        .as_ref()
        .and_then(|(schema, name)| Types::of(schema, name));
    let frame = frames.list.get(at).ok_or("the message is gone")?;
    if frames.show(frame, types).as_deref() == Ok(new) {
        return Ok(message.body.clone());
    }
    let is_text = frames.is_json || frame.about & (IS_STATUS | IS_END) != 0;
    let data = match is_text {
        true => new.as_bytes().to_vec(),
        false => text::parse(new, types, &frames.open(frame)?)?,
    };
    let data = frames.close(frame.about, data)?;
    frames.list[at].data = data;
    Ok(frames.write())
}

/// A body with one message, written as text.
pub fn body_of(schema: &Schema, name: &str, text: &str) -> Result<Vec<u8>, String> {
    let data = text::parse(text, Types::of(schema, name), &[])?;
    Ok(frame(&data))
}

/// A message with its length in front.
pub fn frame(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0];
    out.extend((data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

// ── Status ────────────────────────────────────────────────────────

/// How a call ended, which has nothing to do with the status of HTTP.
#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub code: u32,
    pub message: String,
}

impl Status {
    pub fn name(&self) -> String {
        const NAMES: [&str; 17] = [
            "OK",
            "CANCELLED",
            "UNKNOWN",
            "INVALID_ARGUMENT",
            "DEADLINE_EXCEEDED",
            "NOT_FOUND",
            "ALREADY_EXISTS",
            "PERMISSION_DENIED",
            "RESOURCE_EXHAUSTED",
            "FAILED_PRECONDITION",
            "ABORTED",
            "OUT_OF_RANGE",
            "UNIMPLEMENTED",
            "INTERNAL",
            "UNAVAILABLE",
            "DATA_LOSS",
            "UNAUTHENTICATED",
        ];
        match NAMES.get(self.code as usize) {
            Some(name) => name.to_string(),
            None => format!("status {}", self.code),
        }
    }

    pub fn is_ok(&self) -> bool {
        self.code == 0
    }

    /// The status that a web page would have, which decides about the colour.
    pub fn like_http(&self) -> u16 {
        match self.code {
            0 => 200,
            2 | 4 | 12 | 13 | 14 | 15 => 500,
            _ => 400,
        }
    }

    pub fn outcome(&self) -> Outcome {
        match self.code {
            0 => Outcome::Fine,
            7 | 16 => Outcome::Refused,
            _ => Outcome::Failed,
        }
    }
}

/// The same for an answer that is a text already.
pub fn tells_of_error(answer: &str) -> bool {
    let mut lines = answer.lines();
    lines.any(|line| match line.split_once(':') {
        Some((name, code)) => name.eq_ignore_ascii_case("grpc-status") && code.trim() != "0",
        None => false,
    })
}

/// `None` if this is no answer of gRPC, or if it does not say.
pub fn status(head: &str, body: &[u8]) -> Option<Status> {
    let kind = header(head, "content-type")?;
    if !kind.to_ascii_lowercase().starts_with("application/grpc") {
        return None;
    }
    let read = |lines: &str| {
        let code = header(lines, "grpc-status")?.trim().parse().ok()?;
        let message = header(lines, "grpc-message").unwrap_or_default();
        let message = percent_encoding::percent_decode_str(message);
        let message = message.decode_utf8_lossy().into_owned();
        Some(Status { code, message })
    };
    read(head).or_else(|| {
        // Browsers cannot read trailers, so they are in the body.
        let frames = Frames::read(head, body)?;
        let last = frames.list.last()?;
        let text = (last.about & IS_STATUS != 0).then(|| frames.open(last))?;
        let text = String::from_utf8_lossy(&text.ok()?).into_owned();
        read(&format!("HTTP/2 200\r\n{text}"))
    })
}

#[cfg(test)]
mod tests;
