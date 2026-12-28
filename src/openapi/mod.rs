//! Descriptions of APIs, OpenAPI 3, Swagger 2 and GraphQL, as requests that
//! can be sent. Nothing is loaded from elsewhere, and nothing is sent here.

mod example;

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

use crate::graphql::{schema, Kind};
use crate::grpc::{self, Schema};
use crate::models::{HttpEntry, OutgoingRequest, Target};
use crate::net::Draft;
use crate::targets::Targets;
pub use example::of_type as example_of;
use example::Schemas;

/// Descriptions can come from anybody, so everything has a limit.
const MOST: usize = 5_000;
const MAX_FILE: usize = 40 << 20;

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Api {
    pub title: String,
    /// Where it is, with the path that all operations start with.
    pub server: String,
    /// The servers that the description names.
    pub servers: Vec<String>,
    pub operations: Vec<Operation>,
    /// What could not be read.
    pub left_out: usize,
    /// The types of the messages, if this is an API of gRPC.
    pub grpc: Option<Schema>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Operation {
    pub method: String,
    /// Such as `/orders/{id}`.
    pub path: String,
    pub summary: String,
    pub inputs: Vec<Input>,
    pub body: Option<Body>,
    /// What it needs to know who asks.
    pub login: String,
    /// What it asks for in GraphQL, where the path is always the same.
    pub call: Option<Call>,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Call {
    pub kind: Kind,
    pub field: String,
}

impl Operation {
    /// What tells it from the others.
    pub fn name(&self) -> &str {
        match &self.call {
            Some(call) => &call.field,
            None => &self.path,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Place {
    Path,
    #[default]
    Query,
    Header,
    Cookie,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Input {
    pub name: String,
    pub value: String,
    pub place: Place,
    pub is_required: bool,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Body {
    pub kind: String,
    pub text: String,
    /// The same without what may be left out.
    pub short: String,
}

/// Whether a text is likely to be a description, from its start.
pub fn looks_like_one(body: &[u8]) -> bool {
    let start = String::from_utf8_lossy(&body[..body.len().min(2048)]);
    if start.contains("\"__schema\"") || schema::looks_like_one(&start) {
        return true;
    }
    ["\"openapi\"", "\"swagger\"", "\nopenapi:", "\nswagger:"]
        .iter()
        .any(|word| start.contains(word))
        || grpc::proto::looks_like_one(&start)
        || start.starts_with("openapi:")
        || start.starts_with("swagger:")
}

/// Reads a file. Some need others that are in folders around it.
pub fn read_file(path: &Path, text: &[u8]) -> Result<Api, String> {
    if text.len() > MAX_FILE {
        return Err("it is too large".into());
    }
    if path.extension().is_some_and(|end| end == "proto") {
        let text = std::str::from_utf8(text).map_err(|_| "it is not a text")?;
        return from_grpc(grpc::proto::open(path, text)?, None);
    }
    read(text, None)
}

/// The requests that a server of gRPC takes.
pub fn from_grpc(schema: Schema, from: Option<&str>) -> Result<Api, String> {
    let mut services: Vec<&str> = vec![];
    let mut operations = vec![];
    for (path, method) in schema.methods.iter().take(MOST) {
        let service = path.trim_start_matches('/').split('/').next().unwrap_or("");
        if !services.contains(&service) {
            services.push(service);
        }
        let many = match (method.sends_many, method.gets_many) {
            (true, true) => "Stream in both directions",
            (true, false) => "Stream to the server",
            (false, true) => "Stream from the server",
            (false, false) => "",
        };
        let comment: String = method.comment.chars().take(200).collect();
        let parts = [comment.trim_end_matches('.'), many];
        let parts: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        operations.push(Operation {
            method: "POST".into(),
            path: path.clone(),
            summary: parts.join(". "),
            body: Some(Body {
                kind: "application/grpc".into(),
                text: schema.example(&method.input),
                short: String::new(),
            }),
            ..Default::default()
        });
    }
    if operations.is_empty() && schema.messages.is_empty() {
        return Err("it describes no requests and no messages".into());
    }
    let server = from.and_then(Target::from_url).map(|target| target.url());
    // The part that all have in common, which is often the package.
    let title = match services[..] {
        [] => {
            let name = schema
                .files
                .iter()
                .find(|name| !name.starts_with("google/"));
            name.cloned().unwrap_or_else(|| "gRPC".into())
        }
        [one] => one.to_string(),
        [first, ..] => {
            let package = first.rsplit_once('.').map_or(first, |(package, _)| package);
            format!("{package} and more")
        }
    };
    Ok(Api {
        title,
        servers: server.iter().cloned().collect(),
        server: server.unwrap_or_default(),
        left_out: schema.methods.len() - operations.len(),
        operations,
        grpc: Some(schema),
    })
}

/// Reads a description in JSON or YAML. `from` is the address where it was
/// found, as servers are often named relative to it.
pub fn read(text: &[u8], from: Option<&str>) -> Result<Api, String> {
    if text.len() > MAX_FILE {
        return Err("it is too large".into());
    }
    // Compilers and servers write the schema of gRPC as bytes.
    if text.first() == Some(&0x0a) {
        if let Some(schema) = Schema::from_descriptors(text) {
            return from_grpc(schema, from);
        }
    }
    let text = std::str::from_utf8(text).map_err(|_| "it is not a text")?;
    let text = text.trim_start_matches('\u{feff}');
    if grpc::proto::looks_like_one(text) {
        return from_grpc(grpc::proto::read("the file", text, &mut |_| None)?, from);
    }
    if schema::looks_like_one(text) {
        return schema::from_text(text, from);
    }
    let root: Value = match text.trim_start().starts_with('{') {
        true => serde_json::from_str(text).map_err(|error| error.to_string())?,
        false => from_yaml(text)?,
    };
    if root["__schema"].is_object() || root["data"]["__schema"].is_object() {
        return schema::from_answer(&root, from);
    }
    let version = ["openapi", "swagger"].map(|name| match &root[name] {
        Value::String(text) => text.clone(),
        // YAML reads `2.0` as a number.
        Value::Number(number) => number.to_string(),
        _ => String::new(),
    });
    let is_old = match (version[0].as_str(), version[1].as_str()) {
        (new, _) if new.starts_with('3') => false,
        (_, old) if old.starts_with('2') => true,
        _ => return Err("it is no OpenAPI, Swagger, GraphQL or gRPC description".into()),
    };
    Reader {
        root: &root,
        is_old,
        left_out: 0,
    }
    .api(from)
}

fn from_yaml(text: &str) -> Result<Value, String> {
    let options = serde_saphyr::options! {
        // As in JSON.
        duplicate_keys: serde_saphyr::options::DuplicateKeyPolicy::LastWins,
        // A few repeated parts can stand for more than fits into memory.
        alias_limits: serde_saphyr::alias_limits! { max_total_replayed_events: 50_000 },
    };
    serde_saphyr::from_str_with_options(text, options).map_err(|error| {
        // Only the first line, as the others show the text around it.
        let error = error.to_string();
        error.lines().next().unwrap_or_default().to_string()
    })
}

struct Reader<'a> {
    root: &'a Value,
    is_old: bool,
    left_out: usize,
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn items(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn fields(value: &Value) -> impl Iterator<Item = (&String, &Value)> {
    value.as_object().into_iter().flatten()
}

impl<'a> Reader<'a> {
    fn api(mut self, from: Option<&str>) -> Result<Api, String> {
        const METHODS: [&str; 8] = [
            "get", "post", "put", "patch", "delete", "options", "head", "trace",
        ];
        let schemas = Schemas::new(self.root);
        let mut operations = vec![];
        for (path, entry) in fields(&self.root["paths"]) {
            let entry = schemas.resolve(entry);
            for method in METHODS {
                let operation = &entry[method];
                if !operation.is_object() {
                    continue;
                }
                if operations.len() >= MOST || !is_clean(path) {
                    self.left_out += 1;
                    continue;
                }
                operations.push(self.operation(&schemas, path, method, entry, operation));
            }
        }
        if operations.is_empty() {
            return Err("it describes no requests".into());
        }
        let servers = self.servers(from);
        let title = text(&self.root["info"]["title"]).trim();
        Ok(Api {
            title: match title {
                "" => "Unnamed API".into(),
                title => title.chars().take(80).collect(),
            },
            server: servers.first().cloned().unwrap_or_default(),
            servers,
            operations,
            left_out: self.left_out,
            grpc: None,
        })
    }

    fn servers(&self, from: Option<&str>) -> Vec<String> {
        let mut named = vec![];
        if self.is_old {
            let host = text(&self.root["host"]);
            let base = text(&self.root["basePath"]);
            let schemes: Vec<_> = items(&self.root["schemes"]).map(text).collect();
            let from_scheme = from.and_then(|from| from.split("://").next());
            let scheme = match schemes.contains(&"https") || schemes.is_empty() {
                true => from_scheme.unwrap_or("https"),
                false => "http",
            };
            named.push(match host {
                "" => base.to_string(),
                host => format!("{scheme}://{host}{base}"),
            });
        }
        for server in items(&self.root["servers"]).take(50) {
            let mut url = text(&server["url"]).to_string();
            for (name, variable) in fields(&server["variables"]) {
                url = url.replace(&format!("{{{name}}}"), text(&variable["default"]));
            }
            named.push(url);
        }
        if named.is_empty() {
            named.push("/".into());
        }
        let from = from.and_then(|from| url::Url::parse(from).ok());
        let mut servers: Vec<String> = vec![];
        for name in named {
            let absolute = match &from {
                Some(from) => from.join(&name).ok(),
                None => url::Url::parse(&name).ok(),
            };
            let Some(url) = absolute.filter(|url| matches!(url.scheme(), "http" | "https")) else {
                continue;
            };
            let url = url.as_str().split(['?', '#']).next().unwrap_or_default();
            let url = url.trim_end_matches('/').to_string();
            if !servers.contains(&url) {
                servers.push(url);
            }
        }
        servers
    }

    fn operation(
        &self,
        schemas: &Schemas,
        path: &str,
        method: &str,
        entry: &Value,
        operation: &Value,
    ) -> Operation {
        // Those of the operation replace those of the path.
        let mut inputs: BTreeMap<(u8, String), Input> = BTreeMap::new();
        let mut body = None;
        let mut form = serde_json::Map::new();
        let mut needed = vec![];
        let own = items(&operation["parameters"]);
        for (at, parameter) in items(&entry["parameters"]).chain(own).enumerate().take(500) {
            let parameter = schemas.resolve(parameter);
            let name = text(&parameter["name"]);
            let is_required = parameter["required"] == true;
            let place = match text(&parameter["in"]) {
                "path" => Place::Path,
                "query" => Place::Query,
                "header" => Place::Header,
                "cookie" => Place::Cookie,
                "body" => {
                    let kind = self.old_kind(operation, "application/json");
                    body = Some(example::body(schemas, &kind, parameter));
                    continue;
                }
                "formData" => {
                    form.insert(name.to_string(), parameter.clone());
                    if is_required {
                        needed.push(Value::from(name));
                    }
                    continue;
                }
                _ => continue,
            };
            // These are not up to the description.
            let is_reserved = ["accept", "content-type", "authorization"]
                .iter()
                .any(|known| name.eq_ignore_ascii_case(known));
            let goes_in_head = matches!(place, Place::Header | Place::Cookie);
            let is_wrong = !is_clean(name) || name.contains([':', '=', ';']);
            if name.is_empty() || (goes_in_head && (is_wrong || is_reserved)) {
                continue;
            }
            let input = Input {
                name: name.to_string(),
                value: schemas.of_parameter(parameter, name),
                place,
                is_required: is_required || place == Place::Path,
            };
            inputs.retain(|_, old| old.name != name || old.place != place);
            inputs.insert((place as u8, format!("{at:04}")), input);
        }
        // Some descriptions forget the parts of the path.
        for part in path.split('{').skip(1) {
            let name = part.split('}').next().unwrap_or_default();
            let is_known = |own: &Input| own.name == name && own.place == Place::Path;
            if part.contains('}') && !inputs.values().any(is_known) {
                let input = Input {
                    name: name.to_string(),
                    value: name.to_string(),
                    place: Place::Path,
                    is_required: true,
                };
                inputs.insert((Place::Path as u8, format!("~{name}")), input);
            }
        }
        if !form.is_empty() {
            let form = serde_json::json!({"schema": {
                "type": "object", "properties": form, "required": needed,
            }});
            let kind = self.old_kind(operation, "application/x-www-form-urlencoded");
            body = Some(example::body(schemas, &kind, &form));
        }
        let content = &schemas.resolve(&operation["requestBody"])["content"];
        if let Some((kind, content)) = best_kind(content) {
            body = Some(example::body(schemas, kind, content));
        }
        let summary = match text(&operation["summary"]) {
            "" => text(&operation["description"]),
            summary => summary,
        };
        let summary = summary.lines().next().unwrap_or_default();
        Operation {
            method: method.to_uppercase(),
            path: path.to_string(),
            summary: summary.chars().take(200).collect(),
            inputs: inputs.into_values().collect(),
            body: body.filter(|_| !matches!(method, "get" | "head")),
            login: self.login(operation),
            call: None,
        }
    }

    /// Swagger 2 names the kind of a body apart from it.
    fn old_kind(&self, operation: &Value, usual: &str) -> String {
        let mut own = items(&operation["consumes"]).peekable();
        let kinds: Vec<_> = match own.peek() {
            Some(_) => own.map(text).collect(),
            None => items(&self.root["consumes"]).map(text).collect(),
        };
        let is_usual = kinds.is_empty() || kinds.contains(&usual);
        let is_form = usual.contains("form");
        let fits = |kind: &&&str| is_clean(kind) && (!is_form || kind.contains("form"));
        match kinds.iter().find(fits) {
            Some(kind) if !is_usual => kind.to_string(),
            _ => usual.to_string(),
        }
    }

    fn login(&self, operation: &Value) -> String {
        let own = Some(&operation["security"]).filter(|own| own.is_array());
        let ways: Vec<_> = items(own.unwrap_or(&self.root["security"])).collect();
        let is_free = |way: &&Value| way.as_object().is_none_or(serde_json::Map::is_empty);
        if ways.iter().any(is_free) {
            return String::new();
        }
        let schemes = match self.is_old {
            true => &self.root["securityDefinitions"],
            false => &self.root["components"]["securitySchemes"],
        };
        let names = ways.first().into_iter().flat_map(|way| fields(way));
        let needs = names.map(|(name, _)| {
            let scheme = &schemes[name];
            let kind = text(&scheme["type"]).to_lowercase();
            let way = text(&scheme["scheme"]).to_lowercase();
            match (kind.as_str(), way.as_str()) {
                ("apikey", _) => {
                    format!("{} in the {}", text(&scheme["name"]), text(&scheme["in"]))
                }
                ("basic", _) | (_, "basic") => "name and password".into(),
                (_, "bearer") => "Bearer token".into(),
                ("oauth2" | "openidconnect", _) => "OAuth token".into(),
                _ => name.clone(),
            }
        });
        needs.take(4).collect::<Vec<_>>().join(" and ")
    }
}

/// JSON if there is a choice, as it is the easiest to edit.
fn best_kind(content: &Value) -> Option<(&str, &Value)> {
    let rank = |kind: &str| match kind {
        "application/json" => 0,
        kind if kind.contains("json") => 1,
        "application/x-www-form-urlencoded" => 2,
        "multipart/form-data" => 3,
        _ => 4,
    };
    let kinds = fields(content).filter(|(kind, _)| is_clean(kind));
    let (kind, content) = kinds.min_by_key(|(kind, _)| rank(kind))?;
    let kind = if kind.contains('*') {
        "application/json"
    } else {
        kind
    };
    Some((kind, content))
}

/// Nothing that could add lines or words to the head of a request.
fn is_clean(text: &str) -> bool {
    !text.contains(|c: char| c.is_control() || c.is_whitespace())
}

impl Operation {
    /// Its address below the server, with values in place of the names.
    fn address(&self, with_optional: bool) -> String {
        use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
        const PATH: &AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'_')
            .remove(b'.')
            .remove(b'~')
            .remove(b'@')
            .remove(b',');
        let mut path = self.path.clone();
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        for input in self.chosen(with_optional) {
            match input.place {
                Place::Path => {
                    let value = utf8_percent_encode(&input.value, PATH).to_string();
                    path = path.replace(&format!("{{{}}}", input.name), &value);
                }
                Place::Query => {
                    query.append_pair(&input.name, &input.value);
                }
                _ => {}
            }
        }
        let query = query.finish();
        if query.is_empty() {
            return path;
        }
        let joint = if path.contains('?') { '&' } else { '?' };
        format!("{path}{joint}{query}")
    }

    fn chosen(&self, with_optional: bool) -> impl Iterator<Item = &Input> {
        let inputs = self.inputs.iter();
        inputs.filter(move |input| with_optional || input.is_required)
    }
}

impl Api {
    /// The request, unless the address of the server is wrong.
    pub fn request(&self, operation: &Operation, with_optional: bool) -> Option<OutgoingRequest> {
        let server = url::Url::parse(self.server.trim()).ok()?;
        if !matches!(server.scheme(), "http" | "https") {
            return None;
        }
        let target = Target::from_url(server.as_str())?;
        let base = server.path().trim_end_matches('/');
        let address = match operation.address(with_optional) {
            // Where most servers have it.
            address if operation.call.is_some() && base.is_empty() => format!("/graphql{address}"),
            address if base.is_empty() && address.is_empty() => "/".into(),
            address => address,
        };
        if let Some(schema) = &self.grpc {
            let own = operation.body.as_ref()?;
            let text = if with_optional { &own.text } else { &own.short };
            let input = schema.type_of(&operation.path, true)?;
            let body = grpc::body_of(schema, input, text).unwrap_or_else(|_| grpc::frame(&[]));
            let head = format!(
                "POST {base}{address} HTTP/2\r\nHost: {}\r\nContent-Type: {}\r\nTE: trailers",
                target.authority(),
                own.kind,
            );
            return Some(OutgoingRequest {
                target,
                draft: Draft::new(&head, &body),
                entry: None,
                answer: None,
            });
        }
        let mut head = format!(
            "{} {base}{address} HTTP/1.1\r\nHost: {}\r\nAccept: */*",
            operation.method,
            target.authority()
        );
        let mut cookies = vec![];
        for input in operation.chosen(with_optional) {
            let value = input.value.replace(|c: char| c.is_control(), " ");
            match input.place {
                Place::Header => head += &format!("\r\n{}: {value}", input.name),
                Place::Cookie => cookies.push(format!("{}={value}", input.name)),
                _ => {}
            }
        }
        if !cookies.is_empty() {
            head += &format!("\r\nCookie: {}", cookies.join("; "));
        }
        let mut body = "";
        if let Some(own) = &operation.body {
            head += &format!("\r\nContent-Type: {}", own.kind);
            body = if with_optional { &own.text } else { &own.short };
        }
        let mut draft = Draft::new(&head, body.as_bytes());
        if operation.body.is_some() {
            let mut request = draft.to_request();
            request.fix_content_length();
            draft = Draft::new(&request.head, &request.body);
        }
        Some(OutgoingRequest {
            target,
            draft,
            entry: None,
            answer: None,
        })
    }

    /// How many captured requests belong to each operation.
    pub fn seen(&self, targets: &Targets) -> Vec<usize> {
        let mut seen = vec![0; self.operations.len()];
        let Ok(server) = url::Url::parse(self.server.trim()) else {
            return seen;
        };
        let origin = Target::from_url(server.as_str()).map(|target| target.url());
        let Some(host) = targets
            .hosts
            .iter()
            .find(|h| Some(&h.origin) == origin.as_ref())
        else {
            return seen;
        };
        let base = server.path().trim_end_matches('/');
        let paths: Vec<String> = self
            .operations
            .iter()
            .map(|operation| format!("{base}{}", operation.path))
            .collect();
        let paths: Vec<Vec<&str>> = paths.iter().map(|path| parts(path)).collect();
        for endpoint in &host.endpoints {
            if let Some(asked) = &endpoint.operation {
                for (at, own) in self.operations.iter().enumerate() {
                    let is_asked = own.call.as_ref().is_some_and(|call| {
                        asked.kind == Some(call.kind) && asked.fields.contains(&call.field)
                    });
                    seen[at] += if is_asked { endpoint.requests } else { 0 };
                }
                continue;
            }
            let path = endpoint.path.split(' ').next().unwrap_or_default();
            let visited = parts(path);
            for (method, answers) in &endpoint.answers {
                let own = self.operations.iter().zip(&paths).enumerate();
                let fits = own.filter(|(_, (operation, path))| {
                    operation.call.is_none()
                        && operation.method == *method
                        && is_same(path, &visited)
                });
                // `/users/me` is not meant when there is that and `/users/{id}`.
                let open = |path: &[&str]| path.iter().filter(|part| part.contains('{')).count();
                if let Some((at, _)) = fits.min_by_key(|(_, (_, path))| open(path)) {
                    seen[at] += answers.values().sum::<usize>();
                }
            }
        }
        seen
    }
}

fn parts(path: &str) -> Vec<&str> {
    path.trim_end_matches('/').split('/').collect()
}

fn is_same(described: &[&str], visited: &[&str]) -> bool {
    described.len() == visited.len()
        && described
            .iter()
            .zip(visited)
            .all(|(own, other)| own == other || (own.contains('{') && !other.is_empty()))
}

/// Whether the answer of a captured request is a description.
pub fn is_in(entry: &HttpEntry) -> bool {
    entry.status_code == 200 && looks_like_one(&entry.response_body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    pub const SHOP: &str = r##"
openapi: 3.0.3
info: { title: Shop }
servers:
  - url: https://{region}.shop.test/api/v1/
    variables: { region: { default: eu } }
  - url: /api/v2
security: [ { token: [] } ]
paths:
  /orders/{orderId}:
    parameters:
      - { name: orderId, in: path, required: true, schema: { type: integer, example: 1042 } }
    get:
      summary: One order
      parameters:
        - { name: expand, in: query, schema: { type: array, items: { enum: [lines, customer] } } }
        - { name: X-Trace, in: header, required: true, schema: { type: string, format: uuid } }
        - { name: Authorization, in: header, schema: { type: string } }
      responses:
        200: { description: ok }
    delete:
      security: []
  /orders/latest: { get: {} }
  /orders:
    post:
      requestBody:
        content:
          application/xml: { schema: { type: string } }
          application/json: { schema: { $ref: "#/components/schemas/Order" } }
  /files:
    post:
      requestBody:
        content:
          multipart/form-data:
            schema: { type: object, properties: { name: { type: string }, note: { type: string, minLength: 6 } }, required: [name] }
components:
  securitySchemes: { token: { type: http, scheme: bearer } }
  schemas:
    Order:
      type: object
      required: [customer]
      properties:
        id: { type: integer, readOnly: true }
        customer: { $ref: "#/components/schemas/Customer" }
        lines: { type: array, items: { type: object, properties: { sku: { type: string }, count: { type: integer, minimum: 2 } } } }
        parent: { $ref: "#/components/schemas/Order" }
    Customer: { type: object, properties: { email: { type: string, format: email } }, required: [email] }
"##;

    fn find<'a>(api: &'a Api, method: &str, path: &str) -> &'a Operation {
        let mut all = api.operations.iter();
        let found = all.find(|o| o.method == method && o.path == path);
        found.unwrap_or_else(|| panic!("{method} {path} is not there"))
    }

    fn text_of(api: &Api, method: &str, path: &str, with_optional: bool) -> String {
        let operation = find(api, method, path);
        api.request(operation, with_optional).unwrap().draft.text
    }

    #[test]
    fn requests_from_openapi_3() {
        let api = read(SHOP.as_bytes(), None).unwrap();
        assert_eq!((api.title.as_str(), api.operations.len()), ("Shop", 5));
        // The other one says nothing without the address of the file.
        assert_eq!(api.servers, ["https://eu.shop.test/api/v1"]);
        let order = find(&api, "GET", "/orders/{orderId}");
        assert_eq!(
            (order.summary.as_str(), order.login.as_str()),
            ("One order", "Bearer token")
        );
        assert_eq!(find(&api, "DELETE", "/orders/{orderId}").login, "");
        assert_eq!(
            text_of(&api, "GET", "/orders/{orderId}", true),
            "GET /api/v1/orders/1042?expand=lines HTTP/1.1\r\nHost: eu.shop.test\r\nAccept: */*\r\nX-Trace: 3fa85f64-5717-4562-b3fc-2c963f66afa6\r\n\r\n"
        );
        assert!(text_of(&api, "GET", "/orders/{orderId}", false)
            .starts_with("GET /api/v1/orders/1042 "));

        let body = |with_optional| {
            let text = text_of(&api, "POST", "/orders", with_optional);
            let (head, body) = text.split_once("\r\n\r\n").unwrap();
            assert!(
                head.contains("Content-Type: application/json\r\n"),
                "{head}"
            );
            assert!(
                head.contains(&format!("Content-Length: {}", body.len())),
                "{head}"
            );
            serde_json::from_str::<Value>(body).unwrap()
        };
        let full = body(true);
        assert_eq!(full["customer"]["email"], "user@example.com");
        assert_eq!(
            full["lines"],
            serde_json::json!([{"count": 2, "sku": "sku"}])
        );
        // It contains itself, but not without end.
        assert!(full.get("id").is_none() && full["parent"]["parent"].is_object());
        assert_eq!(
            body(false),
            serde_json::json!({"customer": {"email": "user@example.com"}})
        );

        let form = text_of(&api, "POST", "/files", true);
        assert!(form.contains("name=\"note\"\r\n\r\nnoteaa\r\n"), "{form}");
        assert!(
            form.contains("boundary=----AJProxyForm") && form.ends_with("------AJProxyForm--\r\n")
        );
        assert!(!text_of(&api, "POST", "/files", false).contains("note"));
    }

    #[test]
    fn requests_from_swagger_2() {
        let text = r##"{"swagger": "2.0", "host": "pets.test", "basePath": "/v2", "schemes": ["http"],
            "consumes": ["application/xml", "application/json"],
            "securityDefinitions": {"key": {"type": "apiKey", "name": "api_key", "in": "header"}},
            "paths": {
              "/pet": {"put": {"security": [{"key": []}], "parameters": [
                {"in": "body", "name": "body", "schema": {"$ref": "#/definitions/Pet"}}]}},
              "/pet/{name}": {"post": {"consumes": ["application/x-www-form-urlencoded"], "parameters": [
                {"in": "path", "name": "name", "type": "string", "default": "a b/c"},
                {"in": "formData", "name": "status", "type": "string", "enum": ["sold", "new"], "required": true}]}}},
            "definitions": {"Pet": {"type": "object", "properties": {"tag": {"example": "cat"}}}}}"##;
        let api = read(text.as_bytes(), None).unwrap();
        assert_eq!(api.server, "http://pets.test/v2");
        assert_eq!(api.title, "Unnamed API");
        assert_eq!(find(&api, "PUT", "/pet").login, "api_key in the header");
        assert!(text_of(&api, "PUT", "/pet", true).ends_with("{\n  \"tag\": \"cat\"\n}"));
        let form = text_of(&api, "POST", "/pet/{name}", true);
        assert!(
            form.starts_with("POST /v2/pet/a%20b%2Fc HTTP/1.1\r\nHost: pets.test\r\n"),
            "{form}"
        );
        assert!(form.ends_with("\r\n\r\nstatus=sold"), "{form}");
    }

    #[test]
    fn servers_relative_to_the_file() {
        let of = |text: &str, from| read(text.as_bytes(), from).unwrap().servers;
        let start = r#""paths": {"/a": {"get": {}}}}"#;
        let from = Some("https://a.test:8443/docs/openapi.json?x");
        let api = |rest: &str| format!(r#"{{"openapi": "3.1.0", {rest} {start}"#);
        assert_eq!(of(&api(""), from), ["https://a.test:8443"]);
        assert!(of(&api(""), None).is_empty());
        let servers =
            r#""servers": [{"url": "../v1/"}, {"url": "file:///etc"}, {"url": "//b.test"}],"#;
        assert_eq!(
            of(&api(servers), from),
            ["https://a.test:8443/v1", "https://b.test"]
        );
        let old = format!(r#"{{"swagger": "2.0", "basePath": "/v2", {start}"#);
        assert_eq!(of(&old, from), ["https://a.test:8443/v2"]);
        let mut api = read(old.as_bytes(), None).unwrap();
        assert!(api.request(&api.operations[0], true).is_none());
        api.server = " http://localhost:3000/x/ ".into();
        let request = api.request(&api.operations[0], true).unwrap();
        assert_eq!(request.target.url(), "http://localhost:3000");
        assert!(request
            .draft
            .text
            .starts_with("GET /x/a HTTP/1.1\r\nHost: localhost:3000\r\n"));
    }

    #[test]
    fn what_is_wrong_is_said() {
        let error = |text: &str| read(text.as_bytes(), None).unwrap_err();
        assert_eq!(
            error("{\"a\": 1}"),
            "it is no OpenAPI, Swagger, GraphQL or gRPC description"
        );
        assert_eq!(
            error("openapi: 3.0.0\npaths: {}"),
            "it describes no requests"
        );
        // The last one of the same name counts, as in JSON.
        let twice = "openapi: 3.0.0\npaths: { /a: { get: {} } }\npaths: {}";
        assert_eq!(error(twice), "it describes no requests");
        assert!(!error("openapi: [").is_empty() && !error("openapi: [").contains('\n'));
        assert!(!error("{").is_empty() && !error("").is_empty());
        assert!(read(b"\xff\xfe", None).is_err());
    }

    #[test]
    fn strange_descriptions_do_no_harm() {
        // Names cannot add lines to the head, and references may go in circles.
        let text = r##"{"openapi": "3.0.0", "servers": [{"url": "https://a.test"}], "paths": {
            "/a b": {"get": {}}, "/c\r\nX: 1": {"get": {}}, "/loop": {"$ref": "#/paths/~1loop"},
            "/v1/{name}:stop": {"post": {"parameters": [
                {"name": "name", "in": "path", "example": "x\r\ny"},
                {"name": "X-A\r\nX-B", "in": "header", "required": true, "example": "1"},
                {"name": "X-C", "in": "header", "required": true, "example": "1\r\nX-D: 2"}],
              "requestBody": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/A"}}}}}}},
            "components": {"schemas": {
              "A": {"allOf": [{"$ref": "#/components/schemas/A"}, {"$ref": "#/components/schemas/B"}, {"$ref": "#/components/schemas/A"}]},
              "B": {"type": "object", "properties": {"a": {"$ref": "#/components/schemas/B"}, "b": {"$ref": "#/components/schemas/B"}, "c": {"$ref": "#/components/schemas/B"}, "d": {"$ref": "#/components/schemas/B"}, "e": {"$ref": "#/components/schemas/B"}}}}}}"##;
        let started = std::time::Instant::now();
        let api = read(text.as_bytes(), None).unwrap();
        assert_eq!((api.operations.len(), api.left_out), (1, 2));
        let text = text_of(&api, "POST", "/v1/{name}:stop", true);
        assert!(
            text.starts_with("POST /v1/x%0D%0Ay:stop HTTP/1.1\r\n"),
            "{text}"
        );
        assert!(!text.contains("X-B") && !text.contains("\r\nX-D"), "{text}");
        assert!(text.len() < 100_000);
        // Nobody said what this part of the path is.
        let text = r#"{"openapi": "3.0.0", "servers": [{"url": "https://a.test"}], "paths": {"/a/{x}/{y": {"get": {}}}}"#;
        let api = read(text.as_bytes(), None).unwrap();
        assert!(text_of(&api, "GET", "/a/{x}/{y", false).starts_with("GET /a/x/{y HTTP"));
        // One thing that stands for a billion.
        let mut bomb = "openapi: 3.0.0\na0: &a0 [x, x]\n".to_string();
        for at in 1..40 {
            let before = at - 1;
            bomb += &format!("a{at}: &a{at} [*a{before}, *a{before}, *a{before}]\n");
        }
        bomb += "paths: { /a: { get: {} } }\n";
        assert!(read(bomb.as_bytes(), None).is_err());
        println!("strange ones: {:?}", started.elapsed());
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
    }

    #[test]
    fn long_descriptions_are_read_quickly() {
        let mut text = SHOP[..SHOP.find("components:").unwrap()].to_string();
        for at in 0..3000 {
            text += &format!("  /items{at}/{{id}}:\n    get:\n      summary: Item {at}\n      parameters:\n        - {{ name: id, in: path, required: true, schema: {{ type: integer }} }}\n");
        }
        let started = std::time::Instant::now();
        let api = read(text.as_bytes(), None).unwrap();
        println!("{} KB of YAML: {:?}", text.len() >> 10, started.elapsed());
        assert_eq!(api.operations.len(), 3005);
        assert!(started.elapsed().as_secs() < 10);
    }

    /// For descriptions of others: `SPECS=folder cargo test other_specs`.
    #[test]
    #[ignore = "needs files"]
    fn other_specs() {
        let folder = std::env::var("SPECS").expect("SPECS names no folder");
        for file in std::fs::read_dir(folder).unwrap() {
            let path = file.unwrap().path();
            let text = std::fs::read(&path).unwrap();
            let started = std::time::Instant::now();
            let api = read(&text, None);
            let time = started.elapsed();
            let name = path.file_name().unwrap().to_string_lossy();
            match api {
                Ok(api) => {
                    let sizes = api.operations.iter().map(|o| {
                        let body = o.body.as_ref().map_or(0, |body| body.text.len());
                        (body, format!("{} {}", o.method, o.path))
                    });
                    let empty = api
                        .operations
                        .iter()
                        .filter(|o| o.body.as_ref().is_some_and(|body| body.text.is_empty()));
                    println!(
                        "{name}: {} KB, {time:?}, {:?} at {:?}, {} requests, {} left out, {} empty bodies, longest {:?}",
                        text.len() >> 10, api.title, api.server, api.operations.len(),
                        api.left_out, empty.count(), sizes.max()
                    );
                }
                Err(error) => println!("{name}: {error}"),
            }
        }
    }

    #[test]
    fn visited_ones_are_known() {
        let entry = |method: &str, path: &str| {
            Arc::new(HttpEntry {
                method: method.into(),
                path: path.into(),
                url: format!("https://eu.shop.test{path}"),
                status_code: 200,
                ..Default::default()
            })
        };
        let targets = Targets::new(&[
            entry("GET", "/api/v1/orders/7?expand=lines"),
            entry("GET", "/api/v1/orders/abc"),
            entry("GET", "/api/v1/orders/latest/"),
            entry("DELETE", "/orders/7"),
            entry("GET", "/api/v1/orders"),
        ]);
        let api = read(SHOP.as_bytes(), None).unwrap();
        let seen = api.seen(&targets);
        let of = |method: &str, path: &str| {
            let found = find(&api, method, path);
            let mut all = api.operations.iter();
            seen[all.position(|own| own == found).unwrap()]
        };
        assert_eq!(of("GET", "/orders/{orderId}"), 2);
        assert_eq!(of("GET", "/orders/latest"), 1);
        assert_eq!(
            (of("DELETE", "/orders/{orderId}"), of("POST", "/orders")),
            (0, 0)
        );
    }

    #[test]
    fn descriptions_are_recognised() {
        for text in [
            "{\n \"openapi\" : \"3.0.0\"",
            "swagger: '2.0'",
            "# x\nopenapi: 3.0.0",
        ] {
            assert!(looks_like_one(text.as_bytes()), "{text}");
        }
        assert!(!looks_like_one(b"<title>openapi: what is it</title>"));
    }
}
