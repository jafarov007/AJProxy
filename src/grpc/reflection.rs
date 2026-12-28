//! Asks a server for its own schema, which many offer.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use super::schema::Schema;
use super::wire::{self, Value};
use super::{frame, status, Frames};
use crate::net::message::{headers, Request};
use crate::net::Response;

const VERSIONS: [&str; 2] = ["v1", "v1alpha"];
const MOST_FILES: usize = 5000;

// The parts of a question.
const FILE: u32 = 3;
const SYMBOL: u32 = 4;
const SERVICES: u32 = 7;

/// `head` is a request to the same server, whose headers may have a login.
/// Sends a few requests, one after the other.
pub fn ask(
    head: &str,
    mut send: impl FnMut(Request) -> io::Result<Response>,
) -> Result<Schema, String> {
    let mut problem = String::new();
    for version in VERSIONS {
        let mut ask = |questions: &[(u32, String)]| {
            let request = question(head, version, questions);
            let response = send(request).map_err(|error| error.to_string())?;
            answers(&response)
        };
        let first = match ask(&[(SERVICES, "*".into())]) {
            Ok(answer) => answer,
            Err(error) => {
                problem = error;
                continue;
            }
        };
        let services = first.services.iter();
        let mut wanted: Vec<_> = services
            .filter(|name| !name.starts_with("grpc.reflection."))
            .map(|name| (SYMBOL, name.clone()))
            .collect();
        if wanted.is_empty() {
            return Err("the server names no services".into());
        }
        let mut files = BTreeMap::new();
        let mut asked = BTreeSet::new();
        // Some send only what was asked for, without what that needs.
        while !wanted.is_empty() && files.len() < MOST_FILES {
            for part in wanted.chunks(100) {
                files.extend(ask(part)?.files);
            }
            asked.extend(
                std::mem::take(&mut wanted)
                    .into_iter()
                    .map(|(_, name)| name),
            );
            let needed = files.values().flat_map(|file: &Vec<u8>| texts(file, 3));
            let needed: BTreeSet<String> = needed
                .filter(|name| !files.contains_key(name) && !asked.contains(name))
                .collect();
            wanted = needed.into_iter().map(|name| (FILE, name)).collect();
        }
        let mut set = vec![];
        for file in files.values() {
            wire::put_bytes(&mut set, 1, file);
        }
        return Schema::from_descriptors(&set)
            .ok_or_else(|| "the server sent no schema that can be read".into());
    }
    Err(problem)
}

fn question(head: &str, version: &str, questions: &[(u32, String)]) -> Request {
    const MADE_ANEW: [&str; 7] = [
        "content-type",
        "content-length",
        "grpc-encoding",
        "grpc-timeout",
        "te",
        "connection",
        "transfer-encoding",
    ];
    let path = format!("/grpc.reflection.{version}.ServerReflection/ServerReflectionInfo");
    let mut own = format!("POST {path} HTTP/2");
    for (name, value) in headers(head) {
        if !MADE_ANEW.contains(&name.to_ascii_lowercase().as_str()) {
            own += &format!("\r\n{name}: {value}");
        }
    }
    own += "\r\nContent-Type: application/grpc\r\nTE: trailers";
    let mut body = vec![];
    for (number, text) in questions {
        let mut message = vec![];
        wire::put_bytes(&mut message, *number, text.as_bytes());
        body.extend(frame(&message));
    }
    Request { head: own, body }
}

#[derive(Default)]
struct Answers {
    services: Vec<String>,
    /// By their names.
    files: BTreeMap<String, Vec<u8>>,
}

fn answers(response: &Response) -> Result<Answers, String> {
    match status(&response.head, &response.body) {
        Some(status) if status.is_ok() => {}
        Some(status) if status.name() == "UNIMPLEMENTED" => {
            return Err("the server does not tell its schema".into());
        }
        Some(status) => return Err(format!("{} {}", status.name(), status.message)),
        None => return Err(format!("the server answered with {}", response.status())),
    }
    let strange = || "the answer cannot be read".to_string();
    let frames = Frames::read(&response.head, &response.body).ok_or_else(strange)?;
    let mut all = Answers::default();
    for frame in &frames.list {
        let data = frames.open(frame)?;
        for list in parts(&data, 6) {
            let services = parts(list, 1).into_iter();
            all.services
                .extend(services.flat_map(|service| texts(service, 1)));
        }
        for list in parts(&data, 4) {
            for file in parts(list, 1) {
                let name = texts(file, 1).pop().unwrap_or_default();
                all.files.insert(name, file.to_vec());
            }
        }
    }
    Ok(all)
}

fn parts(message: &[u8], number: u32) -> Vec<&[u8]> {
    let fields = wire::read(message).unwrap_or_default().into_iter();
    let own = fields.filter(|field| field.number == number);
    own.filter_map(|field| match field.value {
        Value::Bytes(bytes) => Some(bytes),
        _ => None,
    })
    .collect()
}

fn texts(message: &[u8], number: u32) -> Vec<String> {
    let own = parts(message, number).into_iter();
    own.map(|text| String::from_utf8_lossy(text).into_owned())
        .collect()
}
