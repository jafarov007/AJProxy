//! Reads `.proto` files.

use std::path::{Path, PathBuf};

use super::schema::{join, Field, Kind, Message, Method, Schema};

const MOST_FILES: usize = 2000;
const DEEPEST: usize = 30;

/// What Google delivers with its compiler, as far as people use it.
const KNOWN: [(&str, &str); 8] = [
    (
        "google/protobuf/timestamp.proto",
        "message Timestamp { int64 seconds = 1; int32 nanos = 2; }",
    ),
    (
        "google/protobuf/duration.proto",
        "message Duration { int64 seconds = 1; int32 nanos = 2; }",
    ),
    (
        "google/protobuf/any.proto",
        "message Any { string type_url = 1; bytes value = 2; }",
    ),
    ("google/protobuf/empty.proto", "message Empty {}"),
    (
        "google/protobuf/field_mask.proto",
        "message FieldMask { repeated string paths = 1; }",
    ),
    (
        "google/protobuf/struct.proto",
        "message Struct { map<string, Value> fields = 1; }
         message Value { oneof kind { NullValue null_value = 1; double number_value = 2;
           string string_value = 3; bool bool_value = 4; Struct struct_value = 5;
           ListValue list_value = 6; } }
         enum NullValue { NULL_VALUE = 0; }
         message ListValue { repeated Value values = 1; }",
    ),
    (
        "google/protobuf/wrappers.proto",
        "message DoubleValue { double value = 1; } message FloatValue { float value = 1; }
         message Int64Value { int64 value = 1; } message UInt64Value { uint64 value = 1; }
         message Int32Value { int32 value = 1; } message UInt32Value { uint32 value = 1; }
         message BoolValue { bool value = 1; } message StringValue { string value = 1; }
         message BytesValue { bytes value = 1; }",
    ),
    // Only says how to use other files.
    ("google/protobuf/descriptor.proto", ""),
];

/// Whether a text is likely to be such a file, from its start.
pub fn looks_like_one(text: &str) -> bool {
    text.lines().take(200).any(|line| {
        let line = line.trim_start();
        let starts = ["syntax", "edition"];
        starts.iter().any(|word| {
            let rest = line.strip_prefix(word).map(str::trim_start);
            rest.is_some_and(|rest| rest.starts_with('='))
        })
    })
}

/// Reads one file. `import` says what is in the files that it needs.
pub fn read(
    name: &str,
    text: &str,
    import: &mut dyn FnMut(&str) -> Option<String>,
) -> Result<Schema, String> {
    let mut all = Files::default();
    let mut waiting = vec![(name.to_string(), text.to_string())];
    while let Some((name, text)) = waiting.pop() {
        if !all.schema.files.insert(name.clone()) {
            continue;
        }
        if all.schema.files.len() > MOST_FILES {
            return Err("it needs too many other files".into());
        }
        let mut parser = Parser::new(&text);
        parser
            .file(&mut all)
            .map_err(|error| format!("{name}, line {}: {error}", parser.line()))?;
        for needed in std::mem::take(&mut all.imports) {
            if all.schema.files.contains(&needed) {
                continue;
            }
            let known = KNOWN.iter().find(|(name, _)| *name == needed);
            let known = known.map(|(_, text)| format!("package google.protobuf; {text}"));
            match import(&needed).or(known) {
                Some(text) => waiting.push((needed, text)),
                None => drop(all.schema.missing.insert(needed)),
            }
        }
    }
    Ok(all.finish())
}

/// Reads a file from the disk, and those that it imports from the folders
/// around it.
pub fn open(path: &Path, text: &str) -> Result<Schema, String> {
    let folders: Vec<PathBuf> = path.ancestors().skip(1).take(12).map(Into::into).collect();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    read(&name, text, &mut |needed| {
        let is_strange = needed.split(['/', '\\']).any(|part| part == "..");
        if is_strange || Path::new(needed).is_absolute() {
            return None;
        }
        let mut found = folders.iter().map(|folder| folder.join(needed));
        let found = found.find(|file| file.is_file())?;
        let size = std::fs::metadata(&found).ok()?.len();
        (size < 20 << 20)
            .then(|| std::fs::read_to_string(found).ok())
            .flatten()
    })
}

/// Everything that was read, with names as they were written.
#[derive(Default)]
struct Files {
    schema: Schema,
    imports: Vec<String>,
    /// Fields with where they are, to find the types that they name.
    fields: Vec<(Owner, u32, Written)>,
    calls: Vec<(String, String, Method)>,
}

enum Owner {
    Message(String),
    /// The scope and the name of what is extended.
    Extension(String, String),
}

struct Written {
    scope: String,
    name: String,
    kind: String,
    is_group: bool,
    is_repeated: bool,
    /// Whether many numbers are written as one field, if they are numbers.
    is_packed: bool,
    choice: Option<String>,
}

impl Files {
    /// Finds the types from the inside to the outside, as the compiler does.
    fn find(&self, scope: &str, name: &str) -> Option<Kind> {
        let get = |name: String| {
            if self.schema.messages.contains_key(&name) {
                Some(Kind::Message(name))
            } else if self.schema.enums.contains_key(&name) {
                Some(Kind::Enum(name))
            } else {
                None
            }
        };
        if let Some(name) = name.strip_prefix('.') {
            return get(name.to_string());
        }
        let mut scope = Some(scope);
        while let Some(own) = scope {
            if let Some(kind) = get(join(own, name)) {
                return Some(kind);
            }
            scope = match own.rfind('.') {
                Some(at) => Some(&own[..at]),
                None if own.is_empty() => None,
                None => Some(""),
            };
        }
        None
    }

    fn name_of(&self, scope: &str, name: &str) -> String {
        match self.find(scope, name) {
            Some(Kind::Message(name)) => name,
            _ => name.trim_start_matches('.').to_string(),
        }
    }

    fn finish(mut self) -> Schema {
        for (owner, number, field) in std::mem::take(&mut self.fields) {
            let kind = Kind::of_word(&field.kind);
            // Fields of unknown types are shown by their numbers.
            let Some(kind) = kind.or_else(|| self.find(&field.scope, &field.kind)) else {
                continue;
            };
            let kind = match kind {
                Kind::Message(name) if field.is_group => Kind::Group(name),
                kind => kind,
            };
            let (message, name) = match owner {
                Owner::Message(name) => (name, field.name),
                Owner::Extension(scope, extended) => {
                    let name = format!("[{}]", join(&scope, &field.name));
                    (self.name_of(&scope, &extended), name)
                }
            };
            let field = Field {
                is_packed: field.is_packed && field.is_repeated && kind.is_number(),
                name,
                kind,
                is_repeated: field.is_repeated,
                choice: field.choice,
            };
            if let Some(message) = self.schema.messages.get_mut(&message) {
                message.fields.insert(number, field);
            }
        }
        for (scope, path, mut method) in std::mem::take(&mut self.calls) {
            method.input = self.name_of(&scope, &method.input);
            method.output = self.name_of(&scope, &method.output);
            self.schema.methods.insert(path, method);
        }
        self.schema
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    /// A name with its dots, or a number.
    Word(String),
    Text(String),
    Sign(char),
    End,
}

struct Parser<'a> {
    text: &'a str,
    /// Where the next token starts looking.
    at: usize,
    token: Token,
    /// The comment right before the token.
    comment: String,
    /// Whether many numbers are written as one field if nobody says anything.
    packs: bool,
}

type Result_<T = ()> = Result<T, String>;

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        let mut parser = Self {
            text: text.trim_start_matches('\u{feff}'),
            at: 0,
            token: Token::End,
            comment: String::new(),
            packs: false,
        };
        parser.next();
        parser
    }

    fn line(&self) -> usize {
        1 + self.text[..self.at].matches('\n').count()
    }

    /// Goes on to the next token and returns the one before.
    fn next(&mut self) -> Token {
        let mut comment = String::new();
        loop {
            let rest = &self.text[self.at..];
            let space = rest.len() - rest.trim_start().len();
            // An empty line ends a comment that belongs to something else.
            if rest[..space].matches('\n').count() > 1 {
                comment.clear();
            }
            self.at += space;
            let rest = &rest[space..];
            if rest.starts_with("//") {
                let line = rest.lines().next().unwrap_or_default();
                self.at += line.len();
                comment += line.trim_start_matches('/').trim();
                comment.push(' ');
            } else if rest.starts_with("/*") {
                let end = rest.find("*/").map_or(rest.len(), |end| end + 2);
                self.at += end;
                let lines = rest[..end].trim_matches(['/', '*']).lines();
                for line in lines {
                    comment += line.trim().trim_start_matches('*').trim();
                    comment.push(' ');
                }
            } else {
                break;
            }
        }
        self.comment = comment.trim().to_string();
        let rest = &self.text[self.at..];
        let is_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
        let token = match rest.chars().next() {
            None => Token::End,
            Some(quote @ ('"' | '\'')) => {
                let mut is_escaped = false;
                let end = rest[1..].find(|c| {
                    let is_end = c == quote && !is_escaped;
                    is_escaped = c == '\\' && !is_escaped;
                    is_end
                });
                let end = end.map_or(rest.len(), |end| end + 1);
                self.at += (end + 1).min(rest.len());
                Token::Text(rest[1..end.max(1)].to_string())
            }
            Some(c) if is_word(c) => {
                let end = rest.find(|c| !is_word(c)).unwrap_or(rest.len());
                self.at += end;
                Token::Word(rest[..end].to_string())
            }
            Some(c) => {
                self.at += c.len_utf8();
                Token::Sign(c)
            }
        };
        std::mem::replace(&mut self.token, token)
    }

    fn is(&self, sign: char) -> bool {
        self.token == Token::Sign(sign)
    }

    fn is_word(&self, word: &str) -> bool {
        matches!(&self.token, Token::Word(own) if own == word)
    }

    /// Whether a message or an enum comes after the current word.
    fn is_before_type(&self) -> bool {
        let mut words = self.text[self.at..].split_whitespace();
        matches!(words.next(), Some("message" | "enum")) && words.next() != Some("=")
    }

    fn takes(&mut self, sign: char) -> bool {
        let is_there = self.is(sign);
        if is_there {
            self.next();
        }
        is_there
    }

    fn wants(&mut self, sign: char) -> Result_ {
        match self.takes(sign) {
            true => Ok(()),
            false => Err(format!("expected “{sign}”, but there is {}", self.found())),
        }
    }

    fn found(&self) -> String {
        match &self.token {
            Token::Word(word) => format!("“{word}”"),
            Token::Text(text) => format!("the text “{text}”"),
            Token::Sign(sign) => format!("“{sign}”"),
            Token::End => "the end".into(),
        }
    }

    fn word(&mut self) -> Result_<String> {
        match self.next() {
            Token::Word(word) => Ok(word),
            other => {
                self.token = other;
                Err(format!("expected a name, but there is {}", self.found()))
            }
        }
    }

    fn number(&mut self) -> Result_<i64> {
        let is_negative = self.takes('-');
        let word = self.word()?;
        let lower = word.to_ascii_lowercase();
        let number = match lower.strip_prefix("0x") {
            Some(hex) => i64::from_str_radix(hex, 16),
            None if lower.len() > 1 && lower.starts_with('0') => i64::from_str_radix(&lower, 8),
            None => lower.parse(),
        };
        let number = number.map_err(|_| format!("“{word}” is no number"))?;
        Ok(if is_negative { -number } else { number })
    }

    /// Leaves out everything up to the end of a statement or a block.
    fn skip(&mut self) -> Result_ {
        let mut open = 0;
        loop {
            match self.next() {
                Token::Sign('{' | '[' | '(') => open += 1,
                Token::Sign('}') if open == 1 => {
                    // An option with a block has a semicolon after it.
                    self.takes(';');
                    return Ok(());
                }
                Token::Sign('}' | ']' | ')') => open -= 1,
                Token::Sign(';') if open == 0 => return Ok(()),
                Token::End => return Err("something is not closed".into()),
                _ => {}
            }
        }
    }

    /// Returns whether many numbers are written as one field.
    fn options(&mut self) -> Result_<bool> {
        let start = self.at;
        let mut open = 0;
        while self.is('[') || open > 0 {
            match self.next() {
                Token::Sign('[' | '{') => open += 1,
                Token::Sign(']' | '}') => open -= 1,
                Token::End => return Err("something is not closed".into()),
                _ => {}
            }
        }
        Ok(packs(&self.text[start..self.at]).unwrap_or(self.packs))
    }

    fn file(&mut self, all: &mut Files) -> Result_ {
        let mut package = String::new();
        while self.token != Token::End {
            if self.takes(';') {
                continue;
            }
            let word = self.word()?;
            match word.as_str() {
                // Who may use the next type.
                "export" | "local" => {}
                "package" => {
                    package = self.word()?;
                    self.wants(';')?;
                }
                "import" => {
                    if matches!(self.token, Token::Word(_)) {
                        self.next();
                    }
                    if let Token::Text(name) = self.next() {
                        all.imports.push(name);
                    }
                    self.wants(';')?;
                }
                "message" => self.message(all, &package, 0)?,
                "enum" => self.enumeration(all, &package)?,
                "service" => self.service(all, &package)?,
                "extend" => self.extend(all, &package, 0)?,
                "syntax" | "edition" | "option" => {
                    let start = self.at;
                    // The next token was read already.
                    let first = format!("{:?}", self.token);
                    self.skip()?;
                    let own = &self.text[start..self.at];
                    match word.as_str() {
                        "option" if first.contains("features") => {
                            self.packs = packs(own).unwrap_or(self.packs);
                        }
                        "option" => {}
                        "syntax" => self.packs = own.contains("proto3"),
                        _ => self.packs = true,
                    }
                }
                word => return Err(format!("“{word}” is not known here")),
            }
        }
        Ok(())
    }

    fn message(&mut self, all: &mut Files, scope: &str, depth: usize) -> Result_ {
        let name = join(scope, &self.word()?);
        self.block(all, name, depth)
    }

    fn block(&mut self, all: &mut Files, name: String, depth: usize) -> Result_ {
        if depth > DEEPEST {
            return Err("the messages are nested too deeply".into());
        }
        self.wants('{')?;
        all.schema.messages.insert(name.clone(), Message::default());
        while !self.takes('}') {
            if self.takes(';') {
                continue;
            }
            // Fields can have types that are called like these words.
            let word = match &self.token {
                Token::Word(word) => word.clone(),
                _ => return Err(format!("expected a field, but there is {}", self.found())),
            };
            match word.as_str() {
                "message" | "enum" | "extend" | "oneof" | "option" | "reserved" | "extensions" => {
                    self.next();
                }
                "export" | "local" if self.is_before_type() => {
                    self.next();
                    continue;
                }
                _ => {
                    let owner = Owner::Message(name.clone());
                    self.field(all, owner, &name, None, depth)?;
                    continue;
                }
            }
            match word.as_str() {
                "message" => self.message(all, &name, depth + 1)?,
                "enum" => self.enumeration(all, &name)?,
                "extend" => self.extend(all, &name, depth + 1)?,
                "oneof" => {
                    let choice = self.word()?;
                    self.wants('{')?;
                    while !self.takes('}') {
                        if self.is_word("option") {
                            self.skip()?;
                            continue;
                        }
                        let owner = Owner::Message(name.clone());
                        self.field(all, owner, &name, Some(&choice), depth)?;
                    }
                }
                _ => self.skip()?,
            }
        }
        Ok(())
    }

    fn field(
        &mut self,
        all: &mut Files,
        owner: Owner,
        scope: &str,
        choice: Option<&str>,
        depth: usize,
    ) -> Result_ {
        let mut kind = self.word()?;
        let mut is_repeated = kind == "repeated";
        if matches!(kind.as_str(), "optional" | "required" | "repeated") {
            kind = self.word()?;
        }
        if kind == "map" && self.takes('<') {
            let key = self.word()?;
            self.wants(',')?;
            let value = self.word()?;
            self.wants('>')?;
            let name = self.word()?;
            // The compiler makes a message for the pairs as well.
            let entry: String = name.split('_').map(capitalized).collect();
            let entry = join(scope, &format!("{entry}Entry"));
            all.schema
                .messages
                .insert(entry.clone(), Message::default());
            for (number, name, kind) in [(1, "key", key), (2, "value", value)] {
                let field = Written {
                    scope: scope.to_string(),
                    name: name.into(),
                    kind,
                    is_group: false,
                    is_repeated: false,
                    is_packed: false,
                    choice: None,
                };
                all.fields
                    .push((Owner::Message(entry.clone()), number, field));
            }
            is_repeated = true;
            return self.rest(
                all,
                owner,
                scope,
                name,
                format!(".{entry}"),
                is_repeated,
                None,
            );
        }
        let name = self.word()?;
        if kind == "group" {
            self.wants('=')?;
            let number = self.field_number()?;
            self.options()?;
            let own = join(scope, &name);
            self.block(all, own.clone(), depth + 1)?;
            let field = Written {
                scope: scope.to_string(),
                name: name.to_lowercase(),
                kind: format!(".{own}"),
                is_group: true,
                is_repeated,
                is_packed: false,
                choice: choice.map(Into::into),
            };
            all.fields.push((owner, number, field));
            return Ok(());
        }
        self.rest(all, owner, scope, name, kind, is_repeated, choice)
    }

    #[allow(clippy::too_many_arguments)]
    fn rest(
        &mut self,
        all: &mut Files,
        owner: Owner,
        scope: &str,
        name: String,
        kind: String,
        is_repeated: bool,
        choice: Option<&str>,
    ) -> Result_ {
        self.wants('=')?;
        let number = self.field_number()?;
        let is_packed = self.options()?;
        self.wants(';')?;
        let field = Written {
            scope: scope.to_string(),
            name,
            kind,
            is_group: false,
            is_repeated,
            is_packed,
            choice: choice.map(Into::into),
        };
        all.fields.push((owner, number, field));
        Ok(())
    }

    fn field_number(&mut self) -> Result_<u32> {
        let number = self.number()?;
        let number = u32::try_from(number)
            .ok()
            .filter(|n| (1..1 << 29).contains(n));
        number.ok_or_else(|| "a field has an impossible number".into())
    }

    fn extend(&mut self, all: &mut Files, scope: &str, depth: usize) -> Result_ {
        let extended = self.word()?;
        self.wants('{')?;
        while !self.takes('}') {
            let owner = Owner::Extension(scope.to_string(), extended.clone());
            self.field(all, owner, scope, None, depth)?;
        }
        Ok(())
    }

    fn enumeration(&mut self, all: &mut Files, scope: &str) -> Result_ {
        let name = join(scope, &self.word()?);
        self.wants('{')?;
        let mut values = vec![];
        while !self.takes('}') {
            if self.takes(';') {
                continue;
            }
            let word = self.word()?;
            if self.takes('=') {
                values.push((word, self.number()? as i32));
                self.options()?;
                self.wants(';')?;
            } else {
                self.skip()?;
            }
        }
        all.schema.enums.insert(name, values);
        Ok(())
    }

    fn service(&mut self, all: &mut Files, scope: &str) -> Result_ {
        let name = join(scope, &self.word()?);
        self.wants('{')?;
        while !self.takes('}') {
            if self.takes(';') {
                continue;
            }
            let comment = self.comment.clone();
            if !self.is_word("rpc") {
                self.skip()?;
                continue;
            }
            self.next();
            let path = format!("/{name}/{}", self.word()?);
            let (sends_many, input) = self.side()?;
            if self.word()? != "returns" {
                return Err("“returns” is missing".into());
            }
            let (gets_many, output) = self.side()?;
            if self.is('{') {
                self.skip()?;
            } else {
                self.wants(';')?;
            }
            let method = Method {
                input,
                output,
                sends_many,
                gets_many,
                comment,
            };
            all.calls.push((name.clone(), path, method));
        }
        Ok(())
    }

    fn side(&mut self) -> Result_<(bool, String)> {
        self.wants('(')?;
        let mut name = self.word()?;
        let is_stream = name == "stream" && !self.is(')');
        if is_stream {
            name = self.word()?;
        }
        self.wants(')')?;
        Ok((is_stream, name))
    }
}

/// What options say about writing many numbers as one field.
fn packs(options: &str) -> Option<bool> {
    let text: String = options.split_whitespace().collect();
    let says = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if says(&[
        "packed=true",
        "repeated_field_encoding=PACKED",
        "repeated_field_encoding:PACKED",
    ]) {
        return Some(true);
    }
    says(&[
        "packed=false",
        "repeated_field_encoding=EXPANDED",
        "repeated_field_encoding:EXPANDED",
    ])
    .then_some(false)
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    first.into_iter().chain(chars).collect()
}

#[cfg(test)]
pub fn numbers(schema: &Schema, message: &str) -> std::collections::BTreeMap<u32, String> {
    let fields = schema.messages[message].fields.iter();
    fields.map(|(n, field)| (*n, field.name.clone())).collect()
}
