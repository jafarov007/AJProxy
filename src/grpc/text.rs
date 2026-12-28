//! Protobuf messages as text that people can read and change. It looks like
//! the text format of Protobuf, but fields without a known name have their
//! number, and a word about how they are written if that is not clear.

use std::fmt::Write;

use super::schema::{Field as Known, Kind, Message, Schema};
use super::wire::{self, Field, Value};

/// Longer texts are cut off when they are only shown.
const LONGEST: usize = 2 << 20;
const DEEPEST: usize = 60;

/// How the value of a field without a name is meant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum As {
    Int,
    Sint,
    Bool,
    Fixed,
    Float,
    Text,
    Message,
    Packed,
}

impl As {
    /// What the bytes of a field could be, besides the first choice.
    pub fn title(self) -> &'static str {
        match self {
            Self::Int => "Whole number",
            Self::Sint => "Whole number, zigzag",
            Self::Bool => "Yes or no",
            Self::Fixed => "Whole number, fixed size",
            Self::Float => "Decimal number",
            Self::Text => "Text or bytes",
            Self::Message => "Message",
            Self::Packed => "List of whole numbers",
        }
    }
}

/// The types of a message, if somebody knows them.
#[derive(Clone, Copy)]
pub struct Types<'a> {
    schema: &'a Schema,
    message: &'a Message,
}

impl<'a> Types<'a> {
    pub fn of(schema: &'a Schema, name: &str) -> Option<Self> {
        let message = schema.message(name)?;
        Some(Self { schema, message })
    }

    fn inside(self, kind: &Kind) -> Option<Self> {
        match kind {
            Kind::Message(name) | Kind::Group(name) => Self::of(self.schema, name),
            _ => None,
        }
    }
}

// ── Writing ───────────────────────────────────────────────────────

/// `None` if these bytes are no message.
pub fn show(bytes: &[u8], types: Option<Types<'_>>) -> Option<String> {
    let fields = wire::read(bytes)?;
    let mut out = String::new();
    show_all(&fields, types, 0, &mut out);
    Some(out)
}

fn show_all(fields: &[Field<'_>], types: Option<Types<'_>>, depth: usize, out: &mut String) {
    for field in fields {
        if out.len() > LONGEST {
            return;
        }
        let known = types.and_then(|types| {
            let known = types.message.fields.get(&field.number)?;
            show_known(field, known, types, depth, out)
        });
        if known.is_none() {
            show_unknown(field, guess(field), depth, out);
        }
    }
}

fn indent(depth: usize) -> String {
    "  ".repeat(depth)
}

fn block(
    name: &str,
    fields: &[Field<'_>],
    types: Option<Types<'_>>,
    note: &str,
    depth: usize,
    out: &mut String,
) {
    let space = indent(depth);
    if fields.is_empty() {
        let _ = writeln!(out, "{space}{name} {{}}");
        return;
    }
    let _ = writeln!(out, "{space}{name} {{{note}");
    show_all(fields, types, depth + 1, out);
    let _ = writeln!(out, "{space}}}");
}

/// Returns `None` without writing anything if the value does not fit.
fn show_known(
    field: &Field<'_>,
    known: &Known,
    types: Types<'_>,
    depth: usize,
    out: &mut String,
) -> Option<()> {
    let name = &known.name;
    match (&known.kind, field.value) {
        (Kind::Message(own), Value::Bytes(bytes)) | (Kind::Group(own), Value::Group(bytes)) => {
            if depth >= DEEPEST {
                return None;
            }
            let fields = wire::read(bytes)?;
            let note = match own.as_str() {
                "google.protobuf.Timestamp" => time_of(&fields),
                _ => None,
            };
            let note = note.unwrap_or_default();
            block(name, &fields, types.inside(&known.kind), &note, depth, out);
            return Some(());
        }
        (Kind::String | Kind::Bytes, Value::Bytes(bytes)) => {
            let _ = writeln!(out, "{}{name}: {}", indent(depth), quoted(bytes));
            return Some(());
        }
        // Many numbers in one field.
        (kind, Value::Bytes(mut rest)) if known.is_repeated && !rest.is_empty() => {
            let mut values = vec![];
            while !rest.is_empty() {
                let value = match size_of(kind)? {
                    0 => Value::Varint(wire::varint(&mut rest)?),
                    4 => {
                        let bytes = wire::take(&mut rest, 4)?;
                        Value::Fixed32(u32::from_le_bytes(bytes.try_into().ok()?))
                    }
                    _ => {
                        let bytes = wire::take(&mut rest, 8)?;
                        Value::Fixed64(u64::from_le_bytes(bytes.try_into().ok()?))
                    }
                };
                values.push(scalar(kind, value, types.schema)?);
            }
            let _ = writeln!(out, "{}{name}: [{}]", indent(depth), values.join(", "));
            return Some(());
        }
        _ => {}
    }
    let value = scalar(&known.kind, field.value, types.schema)?;
    let _ = writeln!(out, "{}{name}: {value}", indent(depth));
    Some(())
}

/// Bytes of one value in a list, zero if that depends on the value.
fn size_of(kind: &Kind) -> Option<usize> {
    Some(match kind {
        Kind::Double | Kind::Fixed64 | Kind::SFixed64 => 8,
        Kind::Float | Kind::Fixed32 | Kind::SFixed32 => 4,
        Kind::String | Kind::Bytes | Kind::Message(_) | Kind::Group(_) => return None,
        _ => 0,
    })
}

/// A number the way its type means it. `None` if writing it back would give
/// something else.
fn scalar(kind: &Kind, value: Value<'_>, schema: &Schema) -> Option<String> {
    Some(match (kind, value) {
        (Kind::Int64, Value::Varint(value)) => (value as i64).to_string(),
        (Kind::UInt64, Value::Varint(value)) => value.to_string(),
        (Kind::Int32, Value::Varint(value)) => i32::try_from(value as i64).ok()?.to_string(),
        (Kind::UInt32, Value::Varint(value)) => u32::try_from(value).ok()?.to_string(),
        (Kind::SInt64, Value::Varint(value)) => wire::from_zigzag(value).to_string(),
        (Kind::SInt32, Value::Varint(value)) => {
            wire::from_zigzag(u32::try_from(value).ok()?.into()).to_string()
        }
        (Kind::Bool, Value::Varint(value @ 0..=1)) => (value == 1).to_string(),
        (Kind::Enum(name), Value::Varint(value)) => {
            let value = i32::try_from(value as i64).ok()?;
            let mut names = schema.enums.get(name).into_iter().flatten();
            let known = names.find(|(_, number)| *number == value);
            known.map_or_else(|| value.to_string(), |(name, _)| name.clone())
        }
        (Kind::Fixed64, Value::Fixed64(value)) => value.to_string(),
        (Kind::SFixed64, Value::Fixed64(value)) => (value as i64).to_string(),
        (Kind::Double, Value::Fixed64(value)) => double(value)?,
        (Kind::Fixed32, Value::Fixed32(value)) => value.to_string(),
        (Kind::SFixed32, Value::Fixed32(value)) => (value as i32).to_string(),
        (Kind::Float, Value::Fixed32(value)) => float(value)?,
        _ => return None,
    })
}

fn double(bits: u64) -> Option<String> {
    let text = decimal(format!("{:?}", f64::from_bits(bits)));
    (parse_float(&text)?.to_bits() == bits).then_some(text)
}

fn float(bits: u32) -> Option<String> {
    let text = decimal(format!("{:?}", f32::from_bits(bits)));
    (parse_f32(&text)?.to_bits() == bits).then_some(text)
}

fn decimal(text: String) -> String {
    match text.as_str() {
        "NaN" => "nan".into(),
        _ => text,
    }
}

fn parse_float(text: &str) -> Option<f64> {
    text.parse().ok()
}

fn parse_f32(text: &str) -> Option<f32> {
    text.parse().ok()
}

/// What most likely is meant.
fn guess(field: &Field<'_>) -> As {
    match field.value {
        Value::Varint(_) => As::Int,
        Value::Fixed64(bits) => match f64::from_bits(bits) {
            0.0 => As::Float,
            value if (1e-9..1e18).contains(&value.abs()) => As::Float,
            _ => As::Fixed,
        },
        Value::Fixed32(bits) => match f32::from_bits(bits) {
            0.0 => As::Float,
            value if (1e-6..1e12).contains(&value.abs()) => As::Float,
            _ => As::Fixed,
        },
        Value::Group(_) => As::Message,
        Value::Bytes(bytes) => {
            let is_space = |c: char| matches!(c, '\n' | '\r' | '\t');
            let is_text = std::str::from_utf8(bytes).is_ok_and(|text| {
                // Few texts start with a line break, but many messages do.
                !text.starts_with(is_space)
                    && !text.contains(|c: char| c.is_control() && !is_space(c))
            });
            match is_text || wire::read(bytes).is_none() {
                true => As::Text,
                false => As::Message,
            }
        }
    }
}

/// Every way to read a field.
pub fn readings(field: &Field<'_>) -> Vec<As> {
    let mut all = match field.value {
        Value::Varint(0..=1) => vec![As::Int, As::Sint, As::Bool],
        Value::Varint(_) => vec![As::Int, As::Sint],
        Value::Fixed32(_) | Value::Fixed64(_) => vec![As::Float, As::Fixed],
        Value::Group(_) => vec![As::Message],
        Value::Bytes(bytes) => {
            let mut all = vec![As::Text];
            if wire::read(bytes).is_some() {
                all.push(As::Message);
            }
            if numbers(bytes).is_some() {
                all.push(As::Packed);
            }
            all
        }
    };
    all.retain(|own| {
        let is_float = *own == As::Float;
        !is_float
            || match field.value {
                Value::Fixed32(bits) => float(bits).is_some(),
                Value::Fixed64(bits) => double(bits).is_some(),
                _ => true,
            }
    });
    all
}

fn numbers(mut bytes: &[u8]) -> Option<Vec<u64>> {
    let mut all = vec![];
    while !bytes.is_empty() {
        all.push(wire::varint(&mut bytes)?);
    }
    (!all.is_empty()).then_some(all)
}

pub fn show_unknown(field: &Field<'_>, reading: As, depth: usize, out: &mut String) {
    let number = field.number;
    let space = indent(depth);
    let _ = match (field.value, reading) {
        (Value::Varint(value), As::Sint) => {
            writeln!(out, "{space}{number} sint: {}", wire::from_zigzag(value))
        }
        (Value::Varint(value @ 0..=1), As::Bool) => {
            writeln!(out, "{space}{number} bool: {}", value == 1)
        }
        // Negative numbers are written like very large ones.
        (Value::Varint(value), _) => writeln!(out, "{space}{number}: {}", value as i64),
        (Value::Fixed64(bits), reading) => match double(bits).filter(|_| reading == As::Float) {
            Some(text) => writeln!(out, "{space}{number} double: {text}"),
            None => writeln!(out, "{space}{number} fixed64: {bits}"),
        },
        (Value::Fixed32(bits), reading) => match float(bits).filter(|_| reading == As::Float) {
            Some(text) => writeln!(out, "{space}{number} float: {text}"),
            None => writeln!(out, "{space}{number} fixed32: {bits}"),
        },
        (Value::Group(bytes), _) => {
            let fields = wire::read(bytes).unwrap_or_default();
            block(&format!("{number} group"), &fields, None, "", depth, out);
            Ok(())
        }
        (Value::Bytes(bytes), As::Message) if depth < DEEPEST => {
            let fields = wire::read(bytes).unwrap_or_default();
            block(&number.to_string(), &fields, None, "", depth, out);
            Ok(())
        }
        (Value::Bytes(bytes), As::Packed) => {
            let all = numbers(bytes).unwrap_or_default();
            let all: Vec<String> = all.iter().map(|n| (*n as i64).to_string()).collect();
            writeln!(out, "{space}{number} packed: [{}]", all.join(", "))
        }
        (Value::Bytes(bytes), _) => writeln!(out, "{space}{number}: {}", quoted(bytes)),
    };
}

fn quoted(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() + 2);
    out.push('"');
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                '"' | '\\' => out.extend(['\\', c]),
                '\n' => out += "\\n",
                '\r' => out += "\\r",
                '\t' => out += "\\t",
                c if c.is_control() || is_hidden(c) => {
                    let mut buf = [0; 4];
                    for byte in c.encode_utf8(&mut buf).bytes() {
                        let _ = write!(out, "\\x{byte:02x}");
                    }
                }
                c => out.push(c),
            }
        }
        for byte in chunk.invalid() {
            let _ = write!(out, "\\x{byte:02x}");
        }
    }
    out.push('"');
    out
}

/// Letters that change how others are shown, or cannot be seen.
fn is_hidden(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

fn time_of(fields: &[Field<'_>]) -> Option<String> {
    let get = |number| {
        let own = fields.iter().rev().find(|field| field.number == number);
        match own.map(|field| field.value) {
            None => Some(0),
            Some(Value::Varint(value)) => Some(value as i64),
            Some(_) => None,
        }
    };
    let time = jiff::Timestamp::new(get(1)?, i32::try_from(get(2)?).ok()?).ok()?;
    Some(format!("  # {time}"))
}

// ── Reading ───────────────────────────────────────────────────────

/// A field as it was typed.
#[derive(Debug)]
struct Node<'t> {
    key: &'t str,
    /// Such as `fixed32`, only after a number.
    word: &'t str,
    value: Typed<'t>,
    line: usize,
    /// The first and the last line, both counted from 1.
    end_line: usize,
}

#[derive(Debug)]
enum Typed<'t> {
    Word(&'t str),
    Text(Vec<u8>),
    List(Vec<Typed<'t>>),
    Message(Vec<Node<'t>>),
}

struct Reader<'t> {
    text: &'t str,
    at: usize,
    line: usize,
}

impl<'t> Reader<'t> {
    /// Leaves out spaces and comments.
    fn space(&mut self) {
        loop {
            let rest = &self.text[self.at..];
            let space = rest.len() - rest.trim_start().len();
            self.line += rest[..space].matches('\n').count();
            self.at += space;
            if !rest[space..].starts_with('#') {
                return;
            }
            let rest = &rest[space..];
            self.at += rest.find('\n').unwrap_or(rest.len());
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.space();
        self.text[self.at..].chars().next()
    }

    fn takes(&mut self, sign: char) -> bool {
        let is_there = self.peek() == Some(sign);
        if is_there {
            self.at += sign.len_utf8();
        }
        is_there
    }

    fn word(&mut self) -> &'t str {
        self.space();
        let rest = &self.text[self.at..];
        let is_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '+');
        let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
        self.at += end;
        &rest[..end]
    }

    fn error(&self, text: impl std::fmt::Display) -> String {
        format!("Line {}: {text}", self.line)
    }

    fn unexpected(&mut self, wanted: &str) -> String {
        match self.peek() {
            Some(c) => self.error(format!("expected {wanted}, but there is “{c}”")),
            None => self.error(format!("expected {wanted}, but the text ends")),
        }
    }

    fn nodes(&mut self, depth: usize) -> Result<Vec<Node<'t>>, String> {
        let mut nodes = vec![];
        if depth > DEEPEST {
            return Err(self.error("this is nested too deeply"));
        }
        loop {
            match self.peek() {
                // Whoever wants a bracket here says so.
                None => return Ok(nodes),
                Some('}') if depth > 0 => return Ok(nodes),
                _ => {}
            }
            let line = self.line;
            let key = match self.peek() {
                Some('[') => {
                    let rest = &self.text[self.at..];
                    let end = rest.find(']').ok_or_else(|| self.error("“]” is missing"))?;
                    self.at += end + 1;
                    &rest[..=end]
                }
                _ => self.word(),
            };
            if key.is_empty() {
                return Err(self.unexpected("a field"));
            }
            let mut word = "";
            if !matches!(self.peek(), Some(':' | '{')) {
                word = self.word();
            }
            let has_colon = self.takes(':');
            let value = match self.peek() {
                Some('{') => self.value(depth)?,
                _ if has_colon => self.value(depth)?,
                _ => return Err(self.unexpected("“:” or “{” after the name")),
            };
            let end_line = self.line;
            // People who know JSON write these.
            let _ = self.takes(',') || self.takes(';');
            nodes.push(Node {
                key,
                word,
                value,
                line,
                end_line,
            });
        }
    }

    fn value(&mut self, depth: usize) -> Result<Typed<'t>, String> {
        match self.peek() {
            Some('{') => {
                self.at += 1;
                let nodes = self.nodes(depth + 1)?;
                match self.takes('}') {
                    true => Ok(Typed::Message(nodes)),
                    false => Err(self.error("“}” is missing")),
                }
            }
            Some('[') => {
                self.at += 1;
                let mut values = vec![];
                while !self.takes(']') {
                    if matches!(self.peek(), Some('[' | '{')) {
                        return Err(self.error("a list can only have numbers and words"));
                    }
                    values.push(self.value(depth)?);
                    if !self.takes(',') && self.peek() != Some(']') {
                        return Err(self.unexpected("“,” or “]” in the list"));
                    }
                }
                Ok(Typed::List(values))
            }
            Some('"' | '\'') => {
                let mut text = self.quoted()?;
                // Long ones may be written in several parts.
                while matches!(self.peek(), Some('"' | '\'')) {
                    text.extend(self.quoted()?);
                }
                Ok(Typed::Text(text))
            }
            _ => match self.word() {
                "" => Err(self.unexpected("a value")),
                word => Ok(Typed::Word(word)),
            },
        }
    }

    /// At most this many digits, which may be none.
    fn digits(&mut self, most: usize, base: u32) -> Option<u32> {
        let rest = &self.text.as_bytes()[self.at..];
        let digits = rest.iter().take(most);
        let count = digits.take_while(|b| (**b as char).is_digit(base)).count();
        let digits = std::str::from_utf8(&rest[..count]).ok()?;
        self.at += count;
        u32::from_str_radix(digits, base).ok()
    }

    fn quoted(&mut self) -> Result<Vec<u8>, String> {
        let bytes = self.text.as_bytes();
        let quote = bytes[self.at];
        let mut out = vec![];
        self.at += 1;
        loop {
            let Some(byte) = bytes.get(self.at).copied().filter(|b| *b != b'\n') else {
                return Err(self.error("the end of a text in quotes is missing"));
            };
            self.at += 1;
            if byte == quote {
                return Ok(out);
            }
            if byte != b'\\' {
                out.push(byte);
                continue;
            }
            let Some(escaped) = bytes.get(self.at).copied() else {
                continue;
            };
            self.at += 1;
            let wrong = "this is no letter after “\\”";
            match escaped {
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'a' => out.push(7),
                b'b' => out.push(8),
                b'f' => out.push(12),
                b'v' => out.push(11),
                b'x' | b'X' => {
                    let value = self.digits(2, 16);
                    out.push(value.ok_or_else(|| self.error(wrong))? as u8);
                }
                b'0'..=b'7' => {
                    self.at -= 1;
                    let value = self.digits(3, 8);
                    out.push(value.unwrap_or(0) as u8);
                }
                b'u' | b'U' => {
                    let digits = if escaped == b'u' { 4 } else { 8 };
                    let value = self.digits(digits, 16).and_then(char::from_u32);
                    let c = value.ok_or_else(|| self.error(wrong))?;
                    out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                }
                b'\\' | b'"' | b'\'' | b'?' => out.push(escaped),
                _ => return Err(self.error(wrong)),
            }
        }
    }
}

/// A field that is ready to be written.
struct Piece {
    number: u32,
    value: Ready,
}

enum Ready {
    Varint(u64),
    Fixed64(u64),
    Fixed32(u32),
    Bytes(Vec<u8>),
    /// Many numbers that are not all as short as they could be, perhaps.
    Packed(Vec<u64>),
    /// A list of numbers that older messages have as fields of their own.
    Loose(Vec<Piece>),
    Message(Vec<Piece>),
    Group(Vec<Piece>),
}

/// The bytes of a message that somebody wrote as text. What is the same as in
/// `old` keeps its bytes, even if there are shorter ways to write it.
pub fn parse(text: &str, types: Option<Types<'_>>, old: &[u8]) -> Result<Vec<u8>, String> {
    let nodes = nodes(text)?;
    let pieces = ready_all(&nodes, types)?;
    let old = wire::read(old).unwrap_or_default();
    let mut out = vec![];
    write_all(&pieces, &old, &mut out);
    Ok(out)
}

fn nodes(text: &str) -> Result<Vec<Node<'_>>, String> {
    let mut reader = Reader {
        text,
        at: 0,
        line: 1,
    };
    reader.nodes(0)
}

fn ready_all(nodes: &[Node<'_>], types: Option<Types<'_>>) -> Result<Vec<Piece>, String> {
    let ready = |node| {
        ready(node, types).map_err(|error| match error.starts_with("Line ") {
            true => error,
            false => format!("Line {}: {error}", node.line),
        })
    };
    let pieces: Result<Vec<Vec<Piece>>, String> = nodes.iter().map(ready).collect();
    Ok(pieces?.into_iter().flatten().collect())
}

fn ready(node: &Node<'_>, types: Option<Types<'_>>) -> Result<Vec<Piece>, String> {
    let one = |number, value| Ok(vec![Piece { number, value }]);
    if node.key.starts_with(|c: char| c.is_ascii_digit()) {
        let number = node.key.parse().ok().filter(|n| (1..1 << 29).contains(n));
        let number = number.ok_or_else(|| format!("“{}” is no number of a field", node.key))?;
        return one(number, unnamed(node)?);
    }
    let Some(types) = types else {
        let text = "is a name, but without a schema only numbers are known";
        return Err(format!("“{}” {text}", node.key));
    };
    let Some((number, known)) = types.message.by_name(node.key) else {
        return Err(format!("this message has no field “{}”", node.key));
    };
    if !node.word.is_empty() {
        return Err(format!("“:” is missing after “{}”", node.key));
    }
    match (&known.kind, &node.value) {
        (Kind::Message(_), Typed::Message(nodes)) => {
            let inside = types.inside(&known.kind);
            one(number, Ready::Message(ready_all(nodes, inside)?))
        }
        (Kind::Group(_), Typed::Message(nodes)) => {
            let inside = types.inside(&known.kind);
            one(number, Ready::Group(ready_all(nodes, inside)?))
        }
        (Kind::Message(_) | Kind::Group(_), _) => {
            Err(format!("“{}” is a message, so it needs “{{ }}”", node.key))
        }
        (_, Typed::Message(_)) => Err(format!("“{}” is no message", node.key)),
        (Kind::String | Kind::Bytes, Typed::Text(text)) => one(number, Ready::Bytes(text.clone())),
        (Kind::String | Kind::Bytes, Typed::List(list)) if known.is_repeated => {
            let texts = list.iter().map(|value| match value {
                Typed::Text(text) => Ok(Piece {
                    number,
                    value: Ready::Bytes(text.clone()),
                }),
                _ => Err(format!("“{}” is a text, so it needs quotes", node.key)),
            });
            texts.collect()
        }
        (Kind::String | Kind::Bytes, _) => {
            Err(format!("“{}” is a text, so it needs quotes", node.key))
        }
        (_, Typed::Text(_)) => Err(format!("“{}” is no text", node.key)),
        (kind, Typed::Word(word)) => one(number, number_of(kind, word, types.schema)?),
        (_, Typed::List(_)) if !known.is_repeated => {
            Err(format!("“{}” has only one value", node.key))
        }
        (kind, Typed::List(list)) => {
            let mut packed = vec![];
            let mut bytes = vec![];
            let mut loose = vec![];
            for value in list {
                let Typed::Word(word) = value else {
                    return Err(format!("“{}” is a list of numbers", node.key));
                };
                let value = number_of(kind, word, types.schema)?;
                if !known.is_packed {
                    loose.push(Piece { number, value });
                    continue;
                }
                match value {
                    Ready::Varint(value) => packed.push(value),
                    Ready::Fixed32(value) => bytes.extend(value.to_le_bytes()),
                    Ready::Fixed64(value) => bytes.extend(value.to_le_bytes()),
                    _ => {}
                }
            }
            match (list.is_empty(), bytes.is_empty()) {
                (true, _) => Ok(vec![]),
                _ if !loose.is_empty() => one(number, Ready::Loose(loose)),
                (_, true) => one(number, Ready::Packed(packed)),
                (_, false) => one(number, Ready::Bytes(bytes)),
            }
        }
    }
}

fn unnamed(node: &Node<'_>) -> Result<Ready, String> {
    // These have the same names as the types.
    let kind = match (node.word, &node.value) {
        ("group", Typed::Message(nodes)) => return Ok(Ready::Group(ready_all(nodes, None)?)),
        ("" | "message", Typed::Message(nodes)) => {
            return Ok(Ready::Message(ready_all(nodes, None)?))
        }
        ("" | "string" | "bytes", Typed::Text(text)) => return Ok(Ready::Bytes(text.clone())),
        ("" | "packed", Typed::List(list)) => {
            let numbers = list.iter().map(|value| match value {
                Typed::Word(word) => whole(word),
                _ => Err("a list can only have numbers here".to_string()),
            });
            return Ok(Ready::Packed(numbers.collect::<Result<_, _>>()?));
        }
        ("" | "int", Typed::Word("true" | "false")) => Kind::Bool,
        ("" | "int", Typed::Word(word)) => return Ok(Ready::Varint(whole(word)?)),
        ("sint", Typed::Word(_)) => Kind::SInt64,
        ("bool", Typed::Word(_)) => Kind::Bool,
        ("double", Typed::Word(_)) => Kind::Double,
        ("float", Typed::Word(_)) => Kind::Float,
        ("fixed64", Typed::Word(word)) if word.starts_with('-') => Kind::SFixed64,
        ("fixed32", Typed::Word(word)) if word.starts_with('-') => Kind::SFixed32,
        ("fixed64", Typed::Word(_)) => Kind::Fixed64,
        ("fixed32", Typed::Word(_)) => Kind::Fixed32,
        (word, _) => return Err(format!("“{word}” does not fit to this value")),
    };
    let Typed::Word(word) = node.value else {
        return Err("this value is not possible here".into());
    };
    number_of(&kind, word, &Schema::default())
}

/// A whole number of 64 bits, with or without a sign.
fn whole(word: &str) -> Result<u64, String> {
    let signed = || word.parse::<i64>().map(|value| value as u64);
    let hex = word.strip_prefix("0x");
    let value = match hex {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => word.parse().or_else(|_| signed()).ok(),
    };
    value.ok_or_else(|| match word.parse::<f64>() {
        Ok(_) if word.contains('.') => {
            format!("“{word}” is a decimal number, which needs “double” or “float” after the number of the field")
        }
        Ok(_) => format!("“{word}” is too large"),
        Err(_) => format!("“{word}” is no number. Texts need quotes"),
    })
}

fn number_of(kind: &Kind, word: &str, schema: &Schema) -> Result<Ready, String> {
    fn fits<T: TryFrom<i128>>(word: &str) -> Result<T, String> {
        let value = match word.strip_prefix("0x") {
            Some(hex) => i128::from_str_radix(hex, 16),
            None => word.parse(),
        };
        let value = value.map_err(|_| format!("“{word}” is no whole number"))?;
        T::try_from(value).map_err(|_| format!("“{word}” is too large or too small for its type"))
    }
    let no_decimal = || format!("“{word}” is no number");
    Ok(match kind {
        Kind::Int64 => Ready::Varint(fits::<i64>(word)? as u64),
        Kind::UInt64 => Ready::Varint(fits(word)?),
        Kind::Int32 => Ready::Varint(i64::from(fits::<i32>(word)?) as u64),
        Kind::UInt32 => Ready::Varint(fits::<u32>(word)?.into()),
        Kind::SInt64 => Ready::Varint(wire::to_zigzag(fits(word)?)),
        Kind::SInt32 => Ready::Varint(wire::to_zigzag(fits::<i32>(word)?.into())),
        Kind::Bool => match word {
            "true" | "1" => Ready::Varint(1),
            "false" | "0" => Ready::Varint(0),
            _ => return Err(format!("“{word}” is neither “true” nor “false”")),
        },
        Kind::Enum(name) => {
            let values = schema.enums.get(name).map_or(&[][..], Vec::as_slice);
            match values.iter().find(|(own, _)| own == word) {
                Some((_, value)) => Ready::Varint(i64::from(*value) as u64),
                None => {
                    let some: Vec<_> = values.iter().take(6).map(|v| v.0.as_str()).collect();
                    let value = fits::<i32>(word)
                        .map_err(|_| format!("“{word}” is not one of {}", some.join(", ")))?;
                    Ready::Varint(i64::from(value) as u64)
                }
            }
        }
        Kind::Fixed64 => Ready::Fixed64(fits(word)?),
        Kind::SFixed64 => Ready::Fixed64(fits::<i64>(word)? as u64),
        Kind::Fixed32 => Ready::Fixed32(fits(word)?),
        Kind::SFixed32 => Ready::Fixed32(fits::<i32>(word)? as u32),
        Kind::Double => Ready::Fixed64(parse_float(word).ok_or_else(no_decimal)?.to_bits()),
        Kind::Float => Ready::Fixed32(parse_f32(word).ok_or_else(no_decimal)?.to_bits()),
        _ => return Err("this value is not possible here".into()),
    })
}

fn write_all(pieces: &[Piece], old: &[Field<'_>], out: &mut Vec<u8>) {
    // Where to go on looking for a field with the same number.
    let mut unused: std::collections::HashMap<u32, std::collections::VecDeque<&Field<'_>>> =
        Default::default();
    for field in old {
        unused.entry(field.number).or_default().push_back(field);
    }
    for piece in pieces {
        let own = unused.entry(piece.number).or_default();
        if let Ready::Loose(pieces) = &piece.value {
            // Whoever wrote the message may have packed them all the same.
            let is_packed = own
                .front()
                .is_some_and(|field| matches!(field.value, Value::Bytes(_)));
            let old: Vec<_> = own.drain(..usize::from(is_packed)).copied().collect();
            let old = old.first();
            match old {
                Some(old) => {
                    let mut bytes = vec![];
                    pieces.iter().for_each(|piece| match piece.value {
                        Ready::Varint(value) => wire::put_varint(&mut bytes, value),
                        Ready::Fixed32(value) => bytes.extend(value.to_le_bytes()),
                        Ready::Fixed64(value) => bytes.extend(value.to_le_bytes()),
                        _ => {}
                    });
                    match is_same_list(pieces, &bytes, old.value) {
                        true => out.extend_from_slice(old.raw),
                        false => wire::put_bytes(out, piece.number, &bytes),
                    }
                }
                None => pieces.iter().for_each(|piece| write(piece, None, out)),
            }
            continue;
        }
        // One that was not changed, even if others before it are gone.
        let same = own
            .iter()
            .position(|field| is_same(&piece.value, field.value));
        let field = match same {
            Some(at) => own.drain(..=at).next_back(),
            None => own.pop_front(),
        };
        match (field, same) {
            (Some(field), Some(_)) => out.extend_from_slice(field.raw),
            (field, _) => write(piece, field, out),
        }
    }
}

/// Whether a field has the same numbers, even if they are written longer.
fn is_same_list(new: &[Piece], bytes: &[u8], old: Value<'_>) -> bool {
    let Value::Bytes(old) = old else {
        return false;
    };
    let varints = new.iter().map(|piece| match piece.value {
        Ready::Varint(value) => Some(value),
        _ => None,
    });
    let varints: Option<Vec<u64>> = varints.collect();
    old == bytes || varints.is_some_and(|new| numbers(old).is_some_and(|old| old == new))
}

fn is_same(new: &Ready, old: Value<'_>) -> bool {
    let are_same = |pieces: &[Piece], bytes: &[u8]| {
        wire::read(bytes).is_some_and(|fields| {
            let mut both = pieces.iter().zip(&fields);
            pieces.len() == fields.len()
                && both.all(|(new, old)| new.number == old.number && is_same(&new.value, old.value))
        })
    };
    match (new, old) {
        (Ready::Varint(new), Value::Varint(old)) => *new == old,
        (Ready::Fixed64(new), Value::Fixed64(old)) => *new == old,
        (Ready::Fixed32(new), Value::Fixed32(old)) => *new == old,
        (Ready::Bytes(new), Value::Bytes(old)) => new == old,
        (Ready::Packed(new), Value::Bytes(old)) => numbers(old).is_some_and(|old| old == *new),
        (Ready::Message(new), Value::Bytes(old)) => are_same(new, old),
        (Ready::Group(new), Value::Group(old)) => are_same(new, old),
        _ => false,
    }
}

fn write(piece: &Piece, old: Option<&Field<'_>>, out: &mut Vec<u8>) {
    let inside = |pieces: &[Piece]| {
        let old = match old.map(|field| field.value) {
            Some(Value::Bytes(bytes) | Value::Group(bytes)) => wire::read(bytes),
            _ => None,
        };
        let mut out = vec![];
        write_all(pieces, &old.unwrap_or_default(), &mut out);
        out
    };
    let number = piece.number;
    match &piece.value {
        Ready::Varint(value) => {
            wire::put_key(out, number, 0);
            wire::put_varint(out, *value);
        }
        Ready::Fixed64(value) => {
            wire::put_key(out, number, 1);
            out.extend(value.to_le_bytes());
        }
        Ready::Fixed32(value) => {
            wire::put_key(out, number, 5);
            out.extend(value.to_le_bytes());
        }
        Ready::Bytes(bytes) => wire::put_bytes(out, number, bytes),
        Ready::Packed(values) => {
            let mut bytes = vec![];
            values
                .iter()
                .for_each(|value| wire::put_varint(&mut bytes, *value));
            wire::put_bytes(out, number, &bytes);
        }
        Ready::Loose(pieces) => pieces.iter().for_each(|piece| write(piece, None, out)),
        Ready::Message(pieces) => wire::put_bytes(out, number, &inside(pieces)),
        Ready::Group(pieces) => {
            wire::put_key(out, number, 3);
            out.extend(inside(pieces));
            wire::put_key(out, number, 4);
        }
    }
}

// ── Other readings ────────────────────────────────────────────────

/// A field without a name, and the text for each way to read it.
pub struct Readable {
    pub number: String,
    /// The current one first, each with the whole new text.
    pub ways: Vec<(As, String)>,
}

/// What the field in a line could mean. `None` if its name is known, or if
/// there is only one way.
pub fn other_ways(text: &str, line: usize) -> Option<Readable> {
    fn find<'a, 't>(
        nodes: &'a [Node<'t>],
        line: usize,
        depth: usize,
    ) -> Option<(&'a Node<'t>, usize)> {
        let mut here = nodes
            .iter()
            .filter(|n| (n.line..=n.end_line).contains(&line));
        let own = here.next()?;
        if here.next().is_some() {
            return None;
        }
        let inside = match &own.value {
            Typed::Message(nodes) if line != own.line => find(nodes, line, depth + 1),
            _ => None,
        };
        Some(inside.unwrap_or((own, depth)))
    }
    let nodes = nodes(text).ok()?;
    let (node, depth) = find(&nodes, line, 0)?;
    if !node.key.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let mut bytes = vec![];
    write_all(&ready(node, None).ok()?, &[], &mut bytes);
    let field = *wire::read(&bytes)?.first()?;
    let ways = readings(&field);
    if ways.len() < 2 {
        return None;
    }
    let ways = ways.into_iter().map(|way| {
        let mut own = String::new();
        show_unknown(&field, way, depth, &mut own);
        let lines = text.lines().enumerate();
        let mut new = String::new();
        for (i, other) in lines {
            if i + 1 == node.line {
                new += &own;
            }
            if !(node.line..=node.end_line).contains(&(i + 1)) {
                new += other;
                new.push('\n');
            }
        }
        (way, new)
    });
    Some(Readable {
        number: node.key.to_string(),
        ways: ways.collect(),
    })
}
