//! Values that fit a schema.

use serde_json::{Map, Value};
use std::cell::Cell;

use super::{fields, items, text, Body};

/// Schemas may contain themselves.
const DEEPEST: usize = 8;
/// A few short ones can stand for millions of values.
const MOST: usize = 3_000;
const LONGEST: usize = 64 << 10;
const BOUNDARY: &str = "----AJProxyForm";

pub struct Schemas<'a> {
    root: &'a Value,
    left: Cell<usize>,
}

/// Whether to leave out what is not required.
#[derive(Clone, Copy, PartialEq)]
enum Take {
    All,
    Required,
}

impl<'a> Schemas<'a> {
    pub fn new(root: &'a Value) -> Self {
        Self {
            root,
            left: Cell::new(MOST),
        }
    }

    /// Follows references to other parts of the same description.
    pub fn resolve<'b>(&self, value: &'b Value) -> &'b Value
    where
        'a: 'b,
    {
        let mut value = value;
        for _ in 0..16 {
            let Some(path) = value["$ref"]
                .as_str()
                .and_then(|path| path.strip_prefix('#'))
            else {
                return value;
            };
            let path = percent_encoding::percent_decode_str(path).decode_utf8_lossy();
            match self.root.pointer(&path) {
                Some(found) => value = found,
                None => return &Value::Null,
            }
        }
        &Value::Null
    }

    /// What a parameter could be, as text.
    pub fn of_parameter(&self, parameter: &Value, name: &str) -> String {
        self.left.set(MOST);
        let schema = match () {
            () if parameter["schema"].is_object() => &parameter["schema"],
            () => match fields(&parameter["content"]).next() {
                Some((_, content)) => &content["schema"],
                // Swagger 2 has no schema for them.
                None => parameter,
            },
        };
        let value = given(self, parameter);
        as_text(&value.unwrap_or_else(|| self.value(schema, name, Take::All, 0)))
    }

    fn value(&self, schema: &Value, name: &str, take: Take, depth: usize) -> Value {
        let schema = self.resolve(schema);
        let left = self.left.get();
        if left == 0 || depth > DEEPEST {
            return Value::Null;
        }
        self.left.set(left - 1);
        if let Some(value) = given(self, schema) {
            return value;
        }
        if let Some(value) = items(&schema["enum"]).find(|value| !value.is_null()) {
            return value.clone();
        }
        let deeper = |schema: &Value| self.value(schema, name, take, depth + 1);
        if schema["allOf"].is_array() {
            let mut all = Map::new();
            for part in items(&schema["allOf"]) {
                match deeper(part) {
                    Value::Object(part) => all.extend(part),
                    Value::Null => {}
                    // Only one part says what it is, the others limit it.
                    other => return other,
                }
            }
            if let Value::Object(own) = self.object(schema, take, depth) {
                all.extend(own);
            }
            return Value::Object(all);
        }
        for choice in ["oneOf", "anyOf"] {
            let is_null = |schema: &&Value| self.resolve(schema)["type"] == "null";
            if let Some(first) = items(&schema[choice]).find(|schema| !is_null(schema)) {
                return deeper(first);
            }
        }
        let kinds = &schema["type"];
        let kind = match kinds.as_array() {
            Some(kinds) => kinds.iter().map(text).find(|kind| *kind != "null"),
            None => kinds.as_str(),
        };
        let number = schema["minimum"].as_f64().unwrap_or(1.0).max(1.0);
        match kind {
            Some("integer") => Value::from(number.ceil() as i64),
            Some("number") => serde_json::json!(number),
            Some("boolean") => Value::Bool(true),
            Some("array") => {
                let item = deeper(&schema["items"]);
                Value::Array(vec![item].into_iter().filter(|v| !v.is_null()).collect())
            }
            Some("object") => self.object(schema, take, depth),
            None if schema["properties"].is_object() => self.object(schema, take, depth),
            Some("string") => sample(schema, name).into(),
            Some(_) => name.into(),
            None if schema["items"].is_object() => Value::Array(vec![deeper(&schema["items"])]),
            None => sample(schema, name).into(),
        }
    }

    fn object(&self, schema: &Value, take: Take, depth: usize) -> Value {
        let is_required = |name: &str| items(&schema["required"]).any(|own| own == name);
        let mut object = Map::new();
        for (name, property) in fields(&schema["properties"]) {
            if take == Take::Required && !is_required(name) {
                continue;
            }
            // Those are only in answers.
            if self.resolve(property)["readOnly"] == true {
                continue;
            }
            let value = self.value(property, name, take, depth + 1);
            // Too deep, or nothing is known about it.
            if !value.is_null() {
                object.insert(name.clone(), value);
            }
        }
        Value::Object(object)
    }
}

/// Whether a value is short enough. Takes no longer for long ones.
fn is_short(value: &Value, left: &mut usize) -> bool {
    let length = match value {
        Value::String(text) => text.len(),
        Value::Object(fields) => fields.keys().map(String::len).sum(),
        _ => 0,
    };
    *left = left.saturating_sub(length + 1);
    *left > 0
        && match value {
            Value::Array(items) => items.iter().all(|value| is_short(value, left)),
            Value::Object(fields) => fields.values().all(|value| is_short(value, left)),
            _ => true,
        }
}

fn first_of<'a>(schemas: &Schemas<'a>, examples: &'a Value) -> Option<&'a Value> {
    match examples {
        Value::Array(list) => list.first(),
        // Named ones, which can stand elsewhere.
        Value::Object(named) => schemas.resolve(named.values().next()?).get("value"),
        _ => None,
    }
}

/// A value that the description itself names.
fn given(schemas: &Schemas, schema: &Value) -> Option<Value> {
    let first = |examples| first_of(schemas, examples);
    let named = ["example", "x-example"].iter().find_map(|n| schema.get(n));
    let named = named.or_else(|| first(&schema["examples"]));
    let named = named.or_else(|| schema.get("const"));
    named
        .or_else(|| schema.get("default"))
        .filter(|value| !value.is_null() && is_short(value, &mut LONGEST.clone()))
        .cloned()
}

fn sample(schema: &Value, name: &str) -> String {
    let fixed = match text(&schema["format"]) {
        "date" => "2026-01-31",
        "date-time" => "2026-01-31T12:00:00Z",
        "time" => "12:00:00Z",
        "uuid" => "3fa85f64-5717-4562-b3fc-2c963f66afa6",
        "email" => "user@example.com",
        "uri" | "url" => "https://example.com/",
        "hostname" => "example.com",
        "ipv4" => "192.0.2.1",
        "ipv6" => "2001:db8::1",
        "byte" => "dGVzdA==",
        "password" => "password",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.into();
    }
    let mut text = match name {
        "" => "text".to_string(),
        name => name.to_string(),
    };
    let shortest = schema["minLength"].as_u64().unwrap_or(0).min(200) as usize;
    let longest = schema["maxLength"].as_u64().unwrap_or(200).max(1) as usize;
    while text.chars().count() < shortest {
        text.push('a');
    }
    text.chars().take(longest).collect()
}

/// The same for a simple type of GraphQL, whose names are only a habit.
pub fn of_type(kind: &str, name: &str) -> String {
    let format = match kind.to_lowercase().as_str() {
        "date" => "date",
        "datetime" | "timestamp" | "iso8601datetime" | "datetimeiso" => "date-time",
        "time" => "time",
        "uuid" | "guid" => "uuid",
        "email" | "emailaddress" => "email",
        "url" | "uri" => "uri",
        "json" | "jsonobject" => return "{}".into(),
        _ if name.eq_ignore_ascii_case("email") => "email",
        _ => "",
    };
    sample(&serde_json::json!({ "format": format }), name)
}

fn as_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Array(items) if items.iter().all(|v| !v.is_object() && !v.is_array()) => {
            items.iter().map(as_text).collect::<Vec<_>>().join(",")
        }
        other => other.to_string(),
    }
}

/// A body of this kind. `content` has the schema, and may have examples.
pub fn body(schemas: &Schemas, kind: &str, content: &Value) -> Body {
    let make = |take: Take| {
        schemas.left.set(MOST);
        let value = given(schemas, content);
        let value = value.unwrap_or_else(|| schemas.value(&content["schema"], "", take, 0));
        let mut text = write(kind, &value);
        if text.len() > LONGEST {
            text = String::new();
        }
        text
    };
    let (text, short) = (make(Take::All), make(Take::Required));
    let kind = match kind.starts_with("multipart/") {
        true => format!("{kind}; boundary={BOUNDARY}"),
        false => kind.to_string(),
    };
    Body { kind, text, short }
}

fn write(kind: &str, value: &Value) -> String {
    if let (Value::String(text), false) = (value, kind == "application/json") {
        return text.clone();
    }
    if kind.contains("json") {
        return serde_json::to_string_pretty(value).unwrap_or_default();
    }
    if kind.contains("x-www-form-urlencoded") {
        let pairs = fields(value).map(|(name, value)| (name, as_text(value)));
        return url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
    }
    if kind.starts_with("multipart/") {
        let mut body = String::new();
        for (name, value) in fields(value) {
            let name = name.replace(['"', '\r', '\n'], "_");
            let value = as_text(value);
            body += &format!(
                "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            );
        }
        body += &format!("--{BOUNDARY}--\r\n");
        return body;
    }
    if kind.contains("xml") {
        return format!("<?xml version=\"1.0\"?>\n{}", xml("root", value));
    }
    as_text(value)
}

fn xml(name: &str, value: &Value) -> String {
    let inside = match value {
        Value::Object(object) => object
            .iter()
            .map(|(name, value)| xml(name, value))
            .collect(),
        Value::Array(items) => return items.iter().map(|item| xml(name, item)).collect(),
        other => html_escape::encode_text(&as_text(other)).into_owned(),
    };
    format!("<{name}>{inside}</{name}>")
}
