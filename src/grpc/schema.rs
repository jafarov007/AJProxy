//! The names and types that messages have, from `.proto` files or from the
//! descriptors that compilers and servers make of them.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

use super::wire::{self, Value};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Schema {
    /// By their full names, such as `shop.Order.Line`.
    pub messages: BTreeMap<String, Message>,
    pub enums: BTreeMap<String, Vec<(String, i32)>>,
    /// By their paths, such as `/shop.Orders/Refund`.
    pub methods: BTreeMap<String, Method>,
    pub files: BTreeSet<String>,
    /// Files that were named but not found.
    pub missing: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub fields: BTreeMap<u32, Field>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    /// In brackets if it belongs to an extension.
    pub name: String,
    pub kind: Kind,
    pub is_repeated: bool,
    /// Whether many numbers are written as one field.
    pub is_packed: bool,
    /// Only one field with the same choice can be there.
    pub choice: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    Double,
    Float,
    Int64,
    UInt64,
    Int32,
    Fixed64,
    Fixed32,
    Bool,
    String,
    Bytes,
    UInt32,
    SFixed32,
    SFixed64,
    SInt32,
    SInt64,
    Group(String),
    Message(String),
    Enum(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Method {
    pub input: String,
    pub output: String,
    pub sends_many: bool,
    pub gets_many: bool,
    pub comment: String,
}

impl Kind {
    pub fn is_number(&self) -> bool {
        let is_other = |own: &Self| {
            matches!(
                own,
                Self::String | Self::Bytes | Self::Group(_) | Self::Message(_)
            )
        };
        !is_other(self)
    }

    pub fn of_word(word: &str) -> Option<Self> {
        Some(match word {
            "double" => Self::Double,
            "float" => Self::Float,
            "int64" => Self::Int64,
            "uint64" => Self::UInt64,
            "int32" => Self::Int32,
            "fixed64" => Self::Fixed64,
            "fixed32" => Self::Fixed32,
            "bool" => Self::Bool,
            "string" => Self::String,
            "bytes" => Self::Bytes,
            "uint32" => Self::UInt32,
            "sfixed32" => Self::SFixed32,
            "sfixed64" => Self::SFixed64,
            "sint32" => Self::SInt32,
            "sint64" => Self::SInt64,
            _ => return None,
        })
    }

    /// By the numbers in descriptors.
    fn of_number(number: u64, name: &str) -> Option<Self> {
        let name = || name.trim_start_matches('.').to_string();
        Some(match number {
            1 => Self::Double,
            2 => Self::Float,
            3 => Self::Int64,
            4 => Self::UInt64,
            5 => Self::Int32,
            6 => Self::Fixed64,
            7 => Self::Fixed32,
            8 => Self::Bool,
            9 => Self::String,
            10 => Self::Group(name()),
            11 => Self::Message(name()),
            12 => Self::Bytes,
            13 => Self::UInt32,
            14 => Self::Enum(name()),
            15 => Self::SFixed32,
            16 => Self::SFixed64,
            17 => Self::SInt32,
            18 => Self::SInt64,
            _ => return None,
        })
    }
}

impl Message {
    pub fn by_name(&self, name: &str) -> Option<(u32, &Field)> {
        // The official form calls groups by their types.
        let is_own = |field: &Field| {
            field.name == name
                || matches!(&field.kind, Kind::Group(own) if own.rsplit('.').next() == Some(name))
        };
        let mut fields = self.fields.iter();
        let found = fields.find(|(_, field)| is_own(field))?;
        Some((*found.0, found.1))
    }
}

impl Schema {
    pub fn message(&self, name: &str) -> Option<&Message> {
        self.messages.get(name)
    }

    /// The type of the messages in one direction of a call.
    pub fn type_of(&self, path: &str, is_request: bool) -> Option<&str> {
        let method = self.methods.get(method_of(path)?)?;
        Some(match is_request {
            true => &method.input,
            false => &method.output,
        })
    }

    /// From a `FileDescriptorSet`, as `protoc --descriptor_set_out` writes it.
    pub fn from_descriptors(set: &[u8]) -> Option<Self> {
        let files = wire::read(set)?;
        let mut schema = Self::default();
        let mut needed = BTreeSet::new();
        let mut extensions = vec![];
        for file in &files {
            let (1, Value::Bytes(file)) = (file.number, file.value) else {
                return None;
            };
            schema.add_file(file, &mut needed, &mut extensions)?;
        }
        for (extendee, number, field) in extensions {
            if let Some(message) = schema.messages.get_mut(&extendee) {
                message.fields.insert(number, field);
            }
        }
        needed.retain(|name| !schema.files.contains(name));
        schema.missing = needed;
        (!schema.files.is_empty()).then_some(schema)
    }

    fn add_file(
        &mut self,
        file: &[u8],
        needed: &mut BTreeSet<String>,
        extensions: &mut Vec<(String, u32, Field)>,
    ) -> Option<()> {
        let file = Descriptor::read(file)?;
        let package = file.text(2);
        let is_old = !matches!(file.text(12).as_str(), "proto3" | "editions");
        let packs = file
            .parts(8)
            .filter_map(|options| packs(options, 50))
            .last();
        let packs = packs.unwrap_or(!is_old);
        self.files.insert(file.text(1));
        needed.extend(file.texts(3));
        for message in file.parts(4) {
            self.add_message(message, &package, packs, extensions, 0)?;
        }
        for own in file.parts(5) {
            self.add_enum(own, &package)?;
        }
        for service in file.parts(6) {
            let service = Descriptor::read(service)?;
            let name = join(&package, &service.text(1));
            for method in service.parts(2) {
                let method = Descriptor::read(method)?;
                let own = Method {
                    input: method.text(2).trim_start_matches('.').into(),
                    output: method.text(3).trim_start_matches('.').into(),
                    sends_many: method.number(5) == 1,
                    gets_many: method.number(6) == 1,
                    comment: String::new(),
                };
                let path = format!("/{name}/{}", method.text(1));
                self.methods.insert(path, own);
            }
        }
        for extension in file.parts(7) {
            extensions.extend(extension_of(extension, &package, packs));
        }
        Some(())
    }

    fn add_message(
        &mut self,
        message: &[u8],
        scope: &str,
        packs: bool,
        extensions: &mut Vec<(String, u32, Field)>,
        depth: usize,
    ) -> Option<()> {
        if depth > 30 {
            return None;
        }
        let own = Descriptor::read(message)?;
        let name = join(scope, &own.text(1));
        let choices = own.parts(8);
        let choices: Vec<String> = choices
            .filter_map(|choice| Some(Descriptor::read(choice)?.text(1)))
            .collect();
        let mut message = Message::default();
        for field in own.parts(2) {
            let own = Descriptor::read(field)?;
            // Every optional field of proto3 has a choice of its own.
            let choice = own.get(9).filter(|_| own.number(17) == 0);
            let choice = choice.and_then(|at| choices.get(usize::try_from(at).ok()?));
            if let Some((number, field)) = field_of(&own, own.text(1), packs, choice.cloned()) {
                message.fields.insert(number, field);
            }
        }
        self.messages.insert(name.clone(), message);
        for inner in own.parts(3) {
            self.add_message(inner, &name, packs, extensions, depth + 1)?;
        }
        for inner in own.parts(4) {
            self.add_enum(inner, &name)?;
        }
        for extension in own.parts(6) {
            extensions.extend(extension_of(extension, &name, packs));
        }
        Some(())
    }

    fn add_enum(&mut self, own: &[u8], scope: &str) -> Option<()> {
        let own = Descriptor::read(own)?;
        let values = own.parts(2).filter_map(|value| {
            let value = Descriptor::read(value)?;
            Some((value.text(1), value.number(2) as i32))
        });
        self.enums
            .insert(join(scope, &own.text(1)), values.collect());
        Some(())
    }
}

pub fn join(scope: &str, name: &str) -> String {
    match scope {
        "" => name.to_string(),
        scope => format!("{scope}.{name}"),
    }
}

/// The last two parts of a path, without its query. Some servers have more
/// in front.
fn method_of(path: &str) -> Option<&str> {
    let path = path.split(['?', '#', ' ']).next()?;
    let method = path.rfind('/')?;
    Some(&path[path[..method].rfind('/')?..])
}

/// What options say about writing many numbers as one field. `features` is
/// the number that has the newer way to say it.
fn packs(options: &[u8], features: u32) -> Option<bool> {
    let own = Descriptor::read(options)?;
    let old = own
        .get(2)
        .filter(|_| features == 21)
        .map(|value| value == 1);
    old.or_else(|| {
        let features = Descriptor::read(own.parts(features).last()?)?;
        features.get(3).map(|value| value == 1)
    })
}

fn field_of(
    own: &Descriptor<'_>,
    name: String,
    is_packed: bool,
    choice: Option<String>,
) -> Option<(u32, Field)> {
    let kind = Kind::of_number(own.number(5), &own.text(6))?;
    let is_repeated = own.number(4) == 3;
    let options = own.parts(8).last();
    let is_packed = options
        .and_then(|options| packs(options, 21))
        .unwrap_or(is_packed);
    let field = Field {
        name,
        is_packed: is_packed && is_repeated && kind.is_number(),
        is_repeated,
        kind,
        choice,
    };
    Some((u32::try_from(own.number(3)).ok()?, field))
}

fn extension_of(own: &[u8], scope: &str, packs: bool) -> Option<(String, u32, Field)> {
    let own = Descriptor::read(own)?;
    let name = format!("[{}]", join(scope, &own.text(1)));
    let (number, field) = field_of(&own, name, packs, None)?;
    let extendee = own.text(2).trim_start_matches('.').to_string();
    Some((extendee, number, field))
}

/// A part of a descriptor, which is a message itself.
struct Descriptor<'a>(Vec<wire::Field<'a>>);

impl<'a> Descriptor<'a> {
    fn read(bytes: &'a [u8]) -> Option<Self> {
        wire::read(bytes).map(Self)
    }

    fn parts(&self, number: u32) -> impl Iterator<Item = &'a [u8]> + '_ {
        let own = self.0.iter().filter(move |field| field.number == number);
        own.filter_map(|field| match field.value {
            Value::Bytes(bytes) => Some(bytes),
            _ => None,
        })
    }

    fn texts(&self, number: u32) -> impl Iterator<Item = String> + '_ {
        self.parts(number)
            .map(|text| String::from_utf8_lossy(text).into_owned())
    }

    fn text(&self, number: u32) -> String {
        self.texts(number).last().unwrap_or_default()
    }

    fn get(&self, number: u32) -> Option<u64> {
        let mut own = self.0.iter().rev();
        own.find_map(|field| match field.value {
            Value::Varint(value) if field.number == number => Some(value),
            _ => None,
        })
    }

    fn number(&self, number: u32) -> u64 {
        self.get(number).unwrap_or(0)
    }
}

// ── Examples ──────────────────────────────────────────────────────

impl Schema {
    /// A message with something in every field, as text.
    pub fn example(&self, name: &str) -> String {
        let mut out = String::new();
        self.write_example(name, 0, &mut vec![], &mut out);
        out
    }

    fn write_example(&self, name: &str, depth: usize, above: &mut Vec<String>, out: &mut String) {
        let Some(message) = self.message(name) else {
            return;
        };
        above.push(name.to_string());
        let mut choices = BTreeSet::new();
        for field in message.fields.values() {
            // Messages that contain themselves would never end.
            let is_open = match &field.kind {
                Kind::Message(inner) | Kind::Group(inner) => {
                    above.len() < 5 && !above.contains(inner)
                }
                _ => true,
            };
            let is_first = field.choice.as_ref().is_none_or(|own| choices.insert(own));
            if !is_open || !is_first || out.len() > 100_000 {
                continue;
            }
            *out += &format!("{}{}", "  ".repeat(depth), field.name);
            let value = match &field.kind {
                Kind::Message(inner) | Kind::Group(inner) => {
                    *out += " {\n";
                    self.write_example(inner, depth + 1, above, out);
                    *out += &format!("{}}}\n", "  ".repeat(depth));
                    continue;
                }
                Kind::String => "\"text\"".to_string(),
                Kind::Bytes => "\"\\x00\\x01\"".to_string(),
                Kind::Bool => "true".to_string(),
                Kind::Double | Kind::Float => "1.5".to_string(),
                Kind::Enum(name) => {
                    let values = self.enums.get(name).map_or(&[][..], Vec::as_slice);
                    let value = values.iter().find(|(_, number)| *number != 0);
                    let value = value.or(values.first());
                    value.map_or("0".to_string(), |(name, _)| name.clone())
                }
                _ => "1".to_string(),
            };
            let is_list = field.is_repeated && field.kind.is_number();
            *out += &match is_list {
                true => format!(": [{value}]\n"),
                false => format!(": {value}\n"),
            };
        }
        above.pop();
    }
}
