//! Everything that a GraphQL server can do, as requests that can be sent.

use serde_json::{Map, Value};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};

use super::document::{meaning, Kind, Token, TokenKind};
use crate::openapi::{Api, Body, Call, Operation};

/// Schemas can come from anybody, so everything has a limit.
const MOST: usize = 5_000;
/// More fields in one query are of no use to anybody.
const MOST_FIELDS: usize = 120;
const DEEPEST: usize = 8;
/// How many fields to look at for one query, whether it asks for them or not.
const MOST_LOOKS: usize = 2_000;

/// What is left of the limits of one query.
struct Left {
    fields: Cell<usize>,
    looks: Cell<usize>,
}

/// The question that every server understands that tells its schema.
pub const QUESTION: &str = "query IntrospectionQuery {
  __schema {
    queryType { name }
    mutationType { name }
    subscriptionType { name }
    types { ...FullType }
  }
}
fragment FullType on __Type {
  kind
  name
  description
  fields(includeDeprecated: true) {
    name
    description
    args { ...InputValue }
    type { ...TypeRef }
  }
  inputFields { ...InputValue }
  enumValues(includeDeprecated: true) { name }
  possibleTypes { name }
}
fragment InputValue on __InputValue {
  name
  type { ...TypeRef }
  defaultValue
}
fragment TypeRef on __Type {
  kind
  name
  ofType { kind name ofType { kind name ofType { kind name ofType { kind name ofType { kind name } } } } }
}";

#[derive(Debug, Default)]
struct Schema {
    /// The types that queries, mutations and subscriptions start from.
    roots: [Option<String>; 3],
    types: BTreeMap<String, Type>,
}

#[derive(Debug, Default)]
struct Type {
    shape: Shape,
    fields: Vec<Field>,
    values: Vec<String>,
    /// What a union can be.
    members: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Shape {
    /// Also what nobody describes.
    #[default]
    Scalar,
    Object,
    Interface,
    Union,
    Enum,
    Input,
}

#[derive(Debug, Default)]
struct Field {
    name: String,
    about: String,
    arguments: Vec<Field>,
    /// As it is written, such as `[Order!]!`.
    kind: String,
    has_default: bool,
}

impl Field {
    fn type_name(&self) -> &str {
        self.kind.trim_matches(['[', ']', '!'])
    }

    fn is_required(&self) -> bool {
        self.kind.ends_with('!') && !self.has_default
    }
}

/// Whether a text is a schema in the language of GraphQL.
pub fn looks_like_one(text: &str) -> bool {
    let start = &text[..text.floor_char_boundary(4096)];
    let tokens = meaning(start);
    let first = tokens.iter().find(|token| token.kind != TokenKind::Text);
    let next = |at: usize| tokens.iter().filter(|t| t.kind != TokenKind::Text).nth(at);
    match first.map(|token| token.text) {
        Some("schema" | "directive") => {
            next(1).is_some_and(|token| matches!(token.text, "{" | "@"))
        }
        Some("extend") => next(1).is_some_and(|token| token.kind == TokenKind::Name),
        Some("type" | "interface" | "input" | "enum" | "union" | "scalar") => {
            next(1).is_some_and(|token| token.kind == TokenKind::Name)
                && next(2).is_none_or(|token| token.text != ":")
        }
        _ => false,
    }
}

/// Reads a schema in the language of GraphQL.
pub fn from_text(text: &str, from: Option<&str>) -> Result<Api, String> {
    Reader {
        tokens: meaning(text),
        at: 0,
    }
    .schema()?
    .api(from)
}

/// Reads the answer to `QUESTION`, or what others make of it.
pub fn from_answer(root: &Value, from: Option<&str>) -> Result<Api, String> {
    let own = match &root["data"]["__schema"] {
        Value::Null => &root["__schema"],
        own => own,
    };
    let roots = ["queryType", "mutationType", "subscriptionType"];
    let mut schema = Schema {
        roots: roots.map(|name| own[name]["name"].as_str().map(str::to_string)),
        ..Default::default()
    };
    for kind in list(&own["types"]) {
        let shape = match text(&kind["kind"]).as_str() {
            "OBJECT" => Shape::Object,
            "INTERFACE" => Shape::Interface,
            "UNION" => Shape::Union,
            "ENUM" => Shape::Enum,
            "INPUT_OBJECT" => Shape::Input,
            _ => Shape::Scalar,
        };
        let names = |value: &Value| list(value).map(|own| text(&own["name"])).collect();
        let fields = list(&kind["fields"]).chain(list(&kind["inputFields"]));
        let found = Type {
            shape,
            fields: fields.map(field).collect(),
            values: names(&kind["enumValues"]),
            members: names(&kind["possibleTypes"]),
        };
        schema.types.insert(text(&kind["name"]), found);
    }
    schema.api(from)
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn field(value: &Value) -> Field {
    Field {
        name: text(&value["name"]),
        about: text(&value["description"]),
        arguments: list(&value["args"]).map(field).collect(),
        kind: written(&value["type"], 0),
        has_default: !value["defaultValue"].is_null(),
    }
}

fn written(kind: &Value, depth: usize) -> String {
    let inner = || written(&kind["ofType"], depth + 1);
    match kind["kind"].as_str() {
        _ if depth > 20 => String::new(),
        Some("NON_NULL") => format!("{}!", inner()),
        Some("LIST") => format!("[{}]", inner()),
        _ => text(&kind["name"]),
    }
}

struct Reader<'a> {
    tokens: Vec<Token<'a>>,
    at: usize,
}

impl Reader<'_> {
    fn peek(&self) -> &str {
        self.tokens.get(self.at).map_or("", |token| token.text)
    }

    fn take(&mut self, wanted: &str) -> bool {
        let fits = self.peek() == wanted;
        self.at += usize::from(fits);
        fits
    }

    fn problem(&self) -> String {
        match self.peek() {
            "" => "the schema ends too early".into(),
            other => {
                let other: String = other.chars().take(30).collect();
                format!("the schema has a strange “{other}”")
            }
        }
    }

    fn expect(&mut self, wanted: &str) -> Result<(), String> {
        match self.take(wanted) {
            true => Ok(()),
            false => Err(self.problem()),
        }
    }

    fn name(&mut self) -> Result<String, String> {
        match self.tokens.get(self.at) {
            Some(token) if token.kind == TokenKind::Name => {
                self.at += 1;
                Ok(token.text.to_string())
            }
            _ => Err(self.problem()),
        }
    }

    fn about(&mut self) -> String {
        match self.tokens.get(self.at) {
            Some(token) if token.kind == TokenKind::Text => {
                self.at += 1;
                token.text.trim_matches('"').trim().to_string()
            }
            _ => String::new(),
        }
    }

    /// Passes over a value, or over everything in parentheses.
    fn skip(&mut self) -> Result<(), String> {
        let mut depth = 0;
        loop {
            match self.peek() {
                "" => return Err(self.problem()),
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                _ => {}
            }
            self.at += 1;
            if depth <= 0 {
                return Ok(());
            }
        }
    }

    fn directives(&mut self) -> Result<(), String> {
        while self.take("@") {
            self.name()?;
            if self.peek() == "(" {
                self.skip()?;
            }
        }
        Ok(())
    }

    fn kind(&mut self) -> Result<String, String> {
        let mut open = 0;
        let mut out = String::new();
        while self.take("[") {
            out.push('[');
            open += 1;
        }
        out += &self.name()?;
        loop {
            if self.take("!") {
                out.push('!');
            } else if open > 0 && self.take("]") {
                out.push(']');
                open -= 1;
            } else if open > 0 {
                return Err(self.problem());
            } else {
                return Ok(out);
            }
        }
    }

    /// Up to `end`. Arguments and the fields of inputs have defaults.
    fn fields(&mut self, end: &str) -> Result<Vec<Field>, String> {
        let mut fields = vec![];
        while !self.take(end) {
            let mut field = Field {
                about: self.about(),
                name: self.name()?,
                ..Default::default()
            };
            if end == "}" && self.take("(") {
                field.arguments = self.fields(")")?;
            }
            self.expect(":")?;
            field.kind = self.kind()?;
            if self.take("=") {
                field.has_default = true;
                self.skip()?;
            }
            self.directives()?;
            fields.push(field);
        }
        Ok(fields)
    }

    fn schema(mut self) -> Result<Schema, String> {
        let mut schema = Schema::default();
        let mut named = false;
        while self.at < self.tokens.len() {
            self.about();
            self.take("extend");
            let word = self.name()?;
            if word == "schema" {
                self.directives()?;
                self.expect("{")?;
                for field in self.fields("}")? {
                    let kinds = ["query", "mutation", "subscription"];
                    if let Some(at) = kinds.iter().position(|kind| *kind == field.name) {
                        schema.roots[at] = Some(field.kind);
                        named = true;
                    }
                }
                continue;
            }
            if word == "directive" {
                self.expect("@")?;
                self.name()?;
                if self.peek() == "(" {
                    self.skip()?;
                }
                self.take("repeatable");
                self.expect("on")?;
                self.take("|");
                self.name()?;
                while self.take("|") {
                    self.name()?;
                }
                continue;
            }
            let shape = match word.as_str() {
                "type" => Shape::Object,
                "interface" => Shape::Interface,
                "input" => Shape::Input,
                "union" => Shape::Union,
                "enum" => Shape::Enum,
                "scalar" => Shape::Scalar,
                _ => return Err(format!("the schema has a strange “{word}”")),
            };
            let name = self.name()?;
            if self.take("implements") {
                self.take("&");
                self.name()?;
                while self.take("&") {
                    self.name()?;
                }
            }
            self.directives()?;
            // More can be said about a type in another place.
            let own = schema.types.entry(name).or_default();
            own.shape = shape;
            match shape {
                Shape::Union if self.take("=") => {
                    self.take("|");
                    own.members.push(self.name()?);
                    while self.take("|") {
                        own.members.push(self.name()?);
                    }
                }
                Shape::Enum if self.take("{") => {
                    while !self.take("}") {
                        self.about();
                        own.values.push(self.name()?);
                        self.directives()?;
                    }
                }
                Shape::Object | Shape::Interface | Shape::Input if self.take("{") => {
                    own.fields.extend(self.fields("}")?);
                }
                _ => {}
            }
        }
        if !named {
            for (at, usual) in ["Query", "Mutation", "Subscription"]
                .into_iter()
                .enumerate()
            {
                schema.roots[at] = schema.types.contains_key(usual).then(|| usual.to_string());
            }
        }
        Ok(schema)
    }
}

impl Schema {
    fn api(&self, from: Option<&str>) -> Result<Api, String> {
        let kinds = [Kind::Query, Kind::Mutation, Kind::Subscription];
        let mut operations = vec![];
        let mut left_out = 0;
        for (kind, root) in kinds.into_iter().zip(&self.roots) {
            let root = root.as_ref().and_then(|name| self.types.get(name));
            for field in root.iter().flat_map(|root| &root.fields) {
                match operations.len() < MOST {
                    true => operations.push(self.operation(kind, field)),
                    false => left_out += 1,
                }
            }
        }
        if operations.is_empty() {
            return Err("the schema does not say what can be asked for".into());
        }
        let server = from
            .and_then(|from| url::Url::parse(from).ok())
            .map(|mut url| {
                url.set_query(None);
                url
            });
        let host = server.as_ref().and_then(|url| url.host_str());
        Ok(Api {
            title: host.map_or("GraphQL".into(), |host| format!("GraphQL of {host}")),
            servers: server.iter().map(|url| url.to_string()).collect(),
            server: server.map(|url| url.to_string()).unwrap_or_default(),
            operations,
            left_out,
            grpc: None,
        })
    }

    fn operation(&self, kind: Kind, field: &Field) -> Operation {
        let body = |with_optional: bool| {
            let chosen = field.arguments.iter();
            let chosen = chosen.filter(|own| with_optional || own.is_required());
            let mut variables = Map::new();
            let (mut declared, mut given) = (vec![], vec![]);
            for own in chosen {
                declared.push(format!("${}: {}", own.name, own.kind));
                given.push(format!("{0}: ${0}", own.name));
                let left = Cell::new(300);
                variables.insert(own.name.clone(), self.value(own, with_optional, &left, 0));
            }
            let in_parentheses = |list: Vec<String>| match list.len() {
                0 => String::new(),
                _ => format!("({})", list.join(", ")),
            };
            let query = format!(
                "{} {}{} {{\n  {}{}{}\n}}",
                kind.word(),
                field.name,
                in_parentheses(declared),
                field.name,
                in_parentheses(given),
                self.selection(field),
            );
            let body = serde_json::json!({
                "operationName": field.name,
                "query": query,
                "variables": variables,
            });
            body.to_string()
        };
        Operation {
            method: "POST".into(),
            summary: field.about.lines().next().unwrap_or_default().to_string(),
            body: Some(Body {
                kind: "application/json".into(),
                text: body(true),
                short: body(false),
            }),
            call: Some(Call {
                kind,
                field: field.name.clone(),
            }),
            ..Default::default()
        }
    }

    /// A value that fits an argument or a field of an input.
    fn value(&self, field: &Field, with_optional: bool, left: &Cell<usize>, depth: usize) -> Value {
        if left.get() == 0 {
            return Value::Null;
        }
        left.set(left.get() - 1);
        let name = field.type_name();
        let known = self.types.get(name);
        let one = match known.map(|own| own.shape) {
            Some(Shape::Enum) => {
                let first = known.and_then(|own| own.values.first());
                first.map_or(Value::Null, |value| value.as_str().into())
            }
            Some(Shape::Input) => {
                let mut fields = Map::new();
                for own in known.iter().flat_map(|own| &own.fields) {
                    // Inputs may have themselves as optional fields.
                    let is_wanted = with_optional && depth < 3 && left.get() > 0;
                    if (own.is_required() || is_wanted) && depth < DEEPEST {
                        let value = self.value(own, with_optional, left, depth + 1);
                        fields.insert(own.name.clone(), value);
                    }
                }
                Value::Object(fields)
            }
            _ => scalar(name, &field.name),
        };
        let lists = field.kind.matches('[').count();
        (0..lists.min(4)).fold(one, |value, _| Value::Array(vec![value]))
    }

    /// What to ask of the answer, in braces, or nothing for simple values.
    fn selection(&self, field: &Field) -> String {
        let left = Left {
            fields: Cell::new(MOST_FIELDS),
            looks: Cell::new(MOST_LOOKS),
        };
        match self.select(field.type_name(), 0, 1, &left) {
            None => String::new(),
            Some(lines) => format!(" {lines}"),
        }
    }

    /// `None` if it has no fields. `depth` is how deep it is in objects,
    /// apart from those that only wrap others.
    fn select(&self, name: &str, depth: usize, level: usize, left: &Left) -> Option<String> {
        const WRAPPERS: [&str; 8] = [
            "edges", "node", "nodes", "items", "data", "results", "pageInfo", "errors",
        ];

        let own = self.types.get(name)?;
        if matches!(own.shape, Shape::Scalar | Shape::Enum | Shape::Input) {
            return None;
        }
        let space = "  ".repeat(level + 1);
        let mut lines = vec![];
        if own.shape != Shape::Object {
            lines.push("__typename".to_string());
        }
        // What needs a value cannot be asked for without one.
        let is_simple = |field: &&Field| !field.arguments.iter().any(Field::is_required);
        let is_object = |field: &&Field| {
            let kind = self.types.get(field.type_name());
            kind.is_some_and(|own| {
                matches!(own.shape, Shape::Object | Shape::Interface | Shape::Union)
            })
        };
        let looks = own.fields.len().min(left.looks.get());
        left.looks.set(left.looks.get() - looks);
        let fields = own.fields[..looks].iter().filter(is_simple);
        let (objects, values): (Vec<_>, Vec<_>) = fields.partition(is_object);
        for field in values {
            if left.fields.get() == 0 {
                break;
            }
            left.fields.set(left.fields.get() - 1);
            lines.push(field.name.clone());
        }
        for field in objects {
            let is_wrapper = WRAPPERS.contains(&field.name.as_str());
            let deeper = depth + usize::from(!is_wrapper);
            if deeper > 1 || level >= DEEPEST || left.fields.get() == 0 {
                continue;
            }
            left.fields.set(left.fields.get() - 1);
            if let Some(inner) = self.select(field.type_name(), deeper, level + 1, left) {
                lines.push(format!("{} {inner}", field.name));
            }
        }
        // The same name must not stand for different things.
        let mut used: HashMap<&str, &str> = HashMap::new();
        for member in own.members.iter().take(8) {
            let Some(kind) = self.types.get(member) else {
                continue;
            };
            let fields = kind.fields.iter().filter(is_simple);
            let fields = fields.filter(|field| !is_object(field)).filter(|field| {
                let known = used.entry(&field.name).or_insert(&field.kind);
                *known == field.kind
            });
            let names: Vec<_> = fields
                .take(left.fields.get())
                .map(|own| own.name.as_str())
                .collect();
            left.fields.set(left.fields.get() - names.len());
            if !names.is_empty() {
                lines.push(format!("... on {member} {{ {} }}", names.join(" ")));
            }
        }
        if lines.is_empty() {
            // It only has objects. This is always there.
            lines.push("__typename".into());
        }
        let lines: Vec<_> = lines.iter().map(|line| format!("{space}{line}")).collect();
        Some(format!(
            "{{\n{}\n{}}}",
            lines.join("\n"),
            "  ".repeat(level)
        ))
    }
}

/// An example of a simple value.
fn scalar(kind: &str, name: &str) -> Value {
    match kind {
        "Int" | "Long" | "BigInt" => match name {
            "first" | "last" | "limit" | "pageSize" | "perPage" | "take" => 10.into(),
            _ => 1.into(),
        },
        "Float" | "Decimal" => serde_json::json!(1.5),
        "Boolean" => true.into(),
        "ID" => "1".into(),
        _ => crate::openapi::example_of(kind, name).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOP: &str = r#"
"""
What "everybody" may ask
"""
schema @link(url: "https://specs.test") { query: Root mutation: Change }
directive @auth(role: Role = ADMIN) repeatable on | OBJECT | FIELD_DEFINITION
scalar DateTime @specifiedBy(url: "x")
type Root implements Node & Other @auth {
  "One order"
  order(id: ID!): Order @deprecated(reason: "old")
  orders(first: Int = 10, filter: Filter, after: String): OrderConnection!
  health: String!
  find(text: String!): [Thing!]
}
extend type Root { me: User }
type OrderConnection { edges: [OrderEdge], pageInfo: PageInfo!, totalCount: Int }
type OrderEdge { cursor: String, node: Order }
type PageInfo { hasNextPage: Boolean! }
type Order implements Node { id: ID!, total(in: Currency!): Float, state: State, at: DateTime, user: User, lines: [Line] }
type Line { sku: String }
type User { name: String, orders: [Order], boss: User }
interface Node { id: ID! }
interface Other
union Thing = | Order | User | Line
enum State { OPEN @deprecated "x" DONE }
enum Role { ADMIN }
enum Currency { EUR }
input Filter { state: State!, since: DateTime, tags: [String!]! = ["a", {b: 1}], and: [Filter!] }
type Change { refund(id: ID!, note: String): Order! only(o: Only): Only2 }
input Only { a: Int }
type Only2 { user: User }
"#;

    fn query(operation: &Operation, is_long: bool) -> (String, Value) {
        let body = operation.body.as_ref().unwrap();
        let text = if is_long { &body.text } else { &body.short };
        let mut body: Value = serde_json::from_str(text).unwrap();
        let query = body["query"].as_str().unwrap().to_string();
        assert!(super::super::document::read(&query).is_some(), "{query}");
        (query, body["variables"].take())
    }

    #[test]
    fn schemas_become_requests() {
        let api = from_text(SHOP, Some("https://a.test/api/graphql?x=1")).unwrap();
        assert_eq!(api.server, "https://a.test/api/graphql");
        assert_eq!(api.title, "GraphQL of a.test");
        let names: Vec<_> = api.operations.iter().map(Operation::name).collect();
        assert_eq!(
            names,
            ["order", "orders", "health", "find", "me", "refund", "only"]
        );
        assert_eq!(api.operations[0].summary, "One order");
        let (orders, variables) = query(&api.operations[1], true);
        assert_eq!(
            orders,
            "query orders($first: Int, $filter: Filter, $after: String) {
  orders(first: $first, filter: $filter, after: $after) {
    totalCount
    edges {
      cursor
      node {
        id
        state
        at
        user {
          name
        }
        lines {
          sku
        }
      }
    }
    pageInfo {
      hasNextPage
    }
  }
}"
        );
        assert_eq!(variables["first"], 10);
        assert_eq!(variables["filter"]["state"], "OPEN");
        assert_eq!(variables["filter"]["since"], "2026-01-31T12:00:00Z");
        assert_eq!(variables["filter"]["and"][0]["state"], "OPEN");
        let (orders, variables) = query(&api.operations[1], false);
        assert!(
            orders.starts_with("query orders {\n  orders {\n"),
            "{orders}"
        );
        assert_eq!(variables, serde_json::json!({}));
        assert_eq!(
            query(&api.operations[2], true).0,
            "query health {\n  health\n}"
        );
        let found = query(&api.operations[3], true).0;
        assert!(
            found
                .contains("__typename\n    ... on Order { id state at }\n    ... on User { name }"),
            "{found}"
        );
        let (refund, variables) = query(&api.operations[5], false);
        assert!(
            refund.starts_with("mutation refund($id: ID!) {\n  refund(id: $id) {"),
            "{refund}"
        );
        assert_eq!(variables, serde_json::json!({"id": "1"}));
    }

    #[test]
    fn visited_ones_are_counted_by_what_they_ask_for() {
        let entry = |id: u32, query: &str| {
            std::sync::Arc::new(crate::models::HttpEntry {
                id,
                method: "POST".into(),
                path: "/api/graphql".into(),
                url: "https://a.test/api/graphql".into(),
                request_headers: "POST /api/graphql HTTP/1.1".into(),
                request_body: serde_json::json!({ "query": query }).to_string().into(),
                ..Default::default()
            })
        };
        let targets = crate::targets::Targets::new(&[
            entry(1, "{ me { name } health }"),
            entry(2, "query Health { health }"),
            entry(3, "mutation { refund(id: 5) { id } }"),
            entry(4, "subscription { me }"),
        ]);
        let paths: Vec<_> = targets.hosts[0]
            .endpoints
            .iter()
            .map(|own| own.title())
            .collect();
        assert_eq!(
            paths,
            [
                "mutation { refund }",
                "query Health",
                "query { me, health }",
                "subscription { me }"
            ]
        );
        assert_eq!(targets.hosts[0].endpoints[0].inputs[0].samples, ["5"]);
        let api = from_text(SHOP, Some("https://a.test/api/graphql")).unwrap();
        assert_eq!(api.seen(&targets), [0, 0, 2, 0, 1, 1, 0]);
    }

    #[test]
    fn strange_schemas_do_no_harm() {
        let error = |text: &str| from_text(text, None).unwrap_err();
        assert_eq!(
            error("type A { b: C }"),
            "the schema does not say what can be asked for"
        );
        assert_eq!(error("type Query { a"), "the schema ends too early");
        assert_eq!(
            error("type Query { a: [B }"),
            "the schema has a strange “}”"
        );
        assert_eq!(
            error("type Query { a: B = ( }"),
            "the schema ends too early"
        );
        let started = std::time::Instant::now();
        let wide: String = (0..400)
            .map(|i| format!("f{i}: T{i} g{i}: T{} ", (i * 7) % 400))
            .collect();
        let types: String = (0..400)
            .map(|i| format!("type T{i} {{ {wide} }} "))
            .collect();
        let api = from_text(&format!("{types} type Query {{ {wide} }}"), None).unwrap();
        assert_eq!(api.operations.len(), 800);
        let inputs: String = (0..200)
            .map(|i| format!("a{i}: In! b{i}: [In!] "))
            .collect();
        let api = from_text(
            &format!("input In {{ {inputs} }} type Query {{ a(i: In!): Int }}"),
            None,
        );
        assert!(api.unwrap().operations[0].body.as_ref().unwrap().text.len() < 5_000_000);
        let deep = format!("type Query {{ a: {}B }}", "[".repeat(200_000));
        assert!(from_text(&deep, None).is_err());
        println!("strange ones: {:?}", started.elapsed());
        assert!(started.elapsed().as_secs() < 30);
    }

    #[test]
    fn schemas_are_told_from_other_texts() {
        assert!(looks_like_one(SHOP));
        for text in [
            "# x\ntype A",
            "scalar Date",
            "extend type A { b: C }",
            "schema { query: Q }",
            "directive @a on FIELD",
        ] {
            assert!(looks_like_one(text), "{text}");
        }
        for text in [
            "",
            "type: object",
            "type A: b",
            "schema: 1",
            "input",
            "{ a }",
            "query A { b }",
            "ä",
            "openapi: 3.0.0",
        ] {
            assert!(!looks_like_one(text), "{text}");
        }
    }

    /// `SCHEMAS=folder` with files of others. Writes the requests next to
    /// them, for a check with other programs.
    #[test]
    #[ignore = "needs files of others"]
    fn other_schemas() {
        for file in std::fs::read_dir(std::env::var("SCHEMAS").unwrap()).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|kind| kind == "requests") {
                continue;
            }
            let text = std::fs::read(&path).unwrap();
            let started = std::time::Instant::now();
            let api = crate::openapi::read(&text, None).unwrap();
            let took = started.elapsed();
            let bodies = api.operations.iter().filter_map(|own| own.body.as_ref());
            let lines: Vec<_> = bodies
                .flat_map(|body| [body.text.as_str(), &body.short])
                .collect();
            let longest = lines.iter().map(|line| line.len()).max();
            println!(
                "{}: {} requests, {took:?}, longest {longest:?}",
                path.display(),
                api.operations.len()
            );
            std::fs::write(path.with_extension("requests"), lines.join("\n")).unwrap();
        }
    }
}
