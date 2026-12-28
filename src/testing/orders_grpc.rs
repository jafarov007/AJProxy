//! A shop that speaks gRPC, and tells its schema to those with a login.
//! `orders/orders.binpb` was made of the files beside it with
//! `protoc --include_imports --descriptor_set_out=orders.binpb orders.proto`.

use crate::grpc::wire::{self, Value};
use crate::grpc::{self, Schema};
use crate::net::message::{header, Request};

pub const SCHEMA: &[u8] = include_bytes!("orders/orders.binpb");

const REFLECTION: &str = "/grpc.reflection.v1alpha.ServerReflection/ServerReflectionInfo";

/// The body, the status and its message.
type Reply = (Vec<u8>, u32, &'static str);

fn parts(message: &[u8], number: u32) -> Vec<&[u8]> {
    let fields = wire::read(message).unwrap().into_iter();
    let own = fields.filter(|field| field.number == number);
    own.filter_map(|field| match field.value {
        Value::Bytes(bytes) => Some(bytes),
        _ => None,
    })
    .collect()
}

fn with(number: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    wire::put_bytes(&mut out, number, bytes);
    out
}

fn messages(mut body: &[u8]) -> Vec<&[u8]> {
    let mut all = vec![];
    while let Some((start, rest)) = body.split_first_chunk::<5>() {
        let length = u32::from_be_bytes(start[1..].try_into().unwrap());
        let (message, rest) = rest.split_at(length as usize);
        all.push(message);
        body = rest;
    }
    all
}

/// Answers like most servers: only the file that has what was asked for.
fn tell(body: &[u8]) -> Vec<u8> {
    let mut out = vec![];
    for question in messages(body) {
        let answer = match wire::read(question).unwrap()[0].number {
            7 => {
                let names = ["shop.v1.Orders", "grpc.reflection.v1alpha.ServerReflection"];
                let services = names.map(|name| with(1, &with(1, name.as_bytes())));
                with(6, &services.concat())
            }
            number => {
                let name = match number {
                    3 => parts(question, 3)[0],
                    _ => b"orders.proto",
                };
                let files = parts(SCHEMA, 1).into_iter();
                let mut own = files.filter(|file| parts(file, 1)[0] == name);
                with(4, &with(1, own.next().unwrap()))
            }
        };
        out.extend(grpc::frame(&answer));
    }
    out
}

pub fn respond(request: &Request) -> Reply {
    let who = header(&request.head, "authorization").unwrap_or_default();
    let who = who.trim_start_matches("Bearer ");
    let path = request.target();
    if !matches!(who, "ada" | "bob") {
        return (vec![], 16, "log%20in%20first");
    }
    if path == REFLECTION {
        return (tell(&request.body), 0, "");
    }
    let schema = Schema::from_descriptors(SCHEMA).unwrap();
    if !schema.methods.contains_key(path) {
        return (vec![], 12, "unknown%20method");
    }
    let asked = messages(&request.body)[0];
    let id = wire::read(asked).unwrap().into_iter().find_map(|field| {
        let is_id = field.number == 1;
        match field.value {
            Value::Varint(id) if is_id => Some(id),
            _ => None,
        }
    });
    let id = id.unwrap_or(0);
    if who != "ada" && !path.ends_with("GetOrder") {
        return (vec![], 7, "not%20your%20order");
    }
    let order = |status: &str| {
        let text = format!(
            "id: {id} customer: \"Ada\" status: {status} lines {{ product: \"Desk lamp\" count: 2 }}
             total {{ currency: \"EUR\" amount: 129.95 }} created {{ seconds: 1798381927 }}"
        );
        grpc::body_of(&schema, "shop.v1.Order", &text).unwrap()
    };
    let body = match path.rsplit('/').next().unwrap() {
        "Refund" => order("STATUS_REFUNDED"),
        "Watch" => [order("STATUS_PAID"), order("STATUS_REFUNDED")].concat(),
        _ => order("STATUS_PAID"),
    };
    (body, 0, "")
}
