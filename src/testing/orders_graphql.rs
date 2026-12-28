//! The part of the test site that answers in GraphQL. Like many real ones it
//! says 200 to everything, also to those who may not do something. And it
//! forgets to ask whose order it shows.

use serde_json::{json, Value};

use std::io::{self, BufReader, Write};

use super::site::{frame, upgrade};
use crate::graphql::socket::{NEW, OLD};
use crate::net::connection::Stream;
use crate::net::message::{header, Request};
use crate::proxy::websocket::protocol::read_ws_frame;

/// `user` is who is logged in.
pub fn answer(user: Option<&str>, request: &Request) -> String {
    let body: Value = match request.method() {
        "GET" => {
            let query = request
                .target()
                .split_once('?')
                .map_or("", |(_, query)| query);
            let pairs = url::form_urlencoded::parse(query.as_bytes());
            let pairs = pairs.map(|(name, value)| (name.into_owned(), Value::from(value)));
            Value::Object(pairs.collect())
        }
        _ => serde_json::from_slice(&request.body).unwrap_or_default(),
    };
    match &body {
        Value::Array(all) => Value::Array(all.iter().map(|one| of_one(user, one)).collect()),
        one => of_one(user, one),
    }
    .to_string()
}

/// The same over a WebSocket, in the new way or the old one. As real servers
/// do, it hangs up on those who ask before they have said who they are.
pub fn talk(client: &mut BufReader<Stream>, request: &Request) -> io::Result<()> {
    let offer = header(&request.head, "sec-websocket-protocol").unwrap_or_default();
    let is_new = offer.split(',').any(|name| name.trim() == NEW);
    let name = if is_new { NEW } else { OLD };
    upgrade(
        client,
        request,
        &format!("Sec-WebSocket-Protocol: {name}\r\n"),
    )?;
    let say = |client: &mut BufReader<Stream>, message: Value| {
        let frame = frame(1, message.to_string());
        client.get_mut().write_all(&frame.to_bytes())?;
        client.get_mut().flush()
    };
    let hang_up = |client: &mut BufReader<Stream>, code: u16, reason: &str| {
        let payload = [&code.to_be_bytes()[..], reason.as_bytes()].concat();
        client.get_mut().write_all(&frame(8, payload).to_bytes())
    };
    let mut user = None;
    let mut pings = 0;
    loop {
        let received = read_ws_frame(client)?;
        if received.opcode_u8 != 1 {
            return Ok(());
        }
        let message: Value = serde_json::from_slice(&received.payload).unwrap_or_default();
        let id = &message["id"];
        match message["type"].as_str().unwrap_or_default() {
            "connection_init" => {
                let token = message["payload"]["token"].as_str().unwrap_or_default();
                if user.is_some() {
                    return hang_up(client, 4429, "Too many initialisation requests");
                }
                if !matches!(token, "ada" | "bob") {
                    return hang_up(client, 4403, "Forbidden");
                }
                user = Some(token.to_string());
                // Long enough for a client that does not wait.
                std::thread::sleep(std::time::Duration::from_millis(80));
                let tcp = client.get_ref().tcp();
                tcp.set_nonblocking(true)?;
                let is_early = tcp.peek(&mut [0]).is_ok_and(|len| len > 0);
                tcp.set_nonblocking(false)?;
                if is_early || !client.buffer().is_empty() {
                    return hang_up(client, 4401, "Unauthorized");
                }
                say(client, json!({ "type": "connection_ack" }))?;
                match is_new {
                    true => say(client, json!({ "type": "ping" }))?,
                    false => say(client, json!({ "type": "ka" }))?,
                }
            }
            "pong" => pings += 1,
            "complete" | "stop" => {}
            kind if (kind == "subscribe") == is_new && matches!(kind, "subscribe" | "start") => {
                if user.is_none() {
                    return hang_up(client, 4401, "Unauthorized");
                }
                let answer = of_one(user.as_deref(), &message["payload"]);
                let failed = answer["errors"].is_array();
                let mut answer = match failed {
                    true if is_new => {
                        json!({ "id": id, "type": "error", "payload": answer["errors"] })
                    }
                    _ => {
                        let kind = if is_new { "next" } else { "data" };
                        json!({ "id": id, "type": kind, "payload": answer })
                    }
                };
                answer["pongs"] = pings.into();
                say(client, answer)?;
                if !(failed && is_new) {
                    say(client, json!({ "id": id, "type": "complete" }))?;
                }
            }
            _ => return hang_up(client, 4400, "Invalid message"),
        }
    }
}

/// The same through Action Cable, as Rails does it: a client opens a channel
/// for each question, and is told when that is ready.
pub fn cable(client: &mut BufReader<Stream>, request: &Request) -> io::Result<()> {
    upgrade(
        client,
        request,
        "Sec-WebSocket-Protocol: actioncable-v1-json\r\n",
    )?;
    let say = |client: &mut BufReader<Stream>, message: Value| {
        client
            .get_mut()
            .write_all(&frame(1, message.to_string()).to_bytes())?;
        client.get_mut().flush()
    };
    let user = header(&request.head, "cookie").unwrap_or_default();
    let user = user.strip_prefix("user=").map(str::to_string);
    if user.is_none() {
        return say(
            client,
            json!({ "type": "disconnect", "reason": "unauthorized", "reconnect": false }),
        );
    }
    say(client, json!({ "type": "welcome" }))?;
    let mut open = std::collections::HashSet::new();
    loop {
        let received = read_ws_frame(client)?;
        if received.opcode_u8 != 1 {
            return Ok(());
        }
        let message: Value = serde_json::from_slice(&received.payload).unwrap_or_default();
        let channel = message["identifier"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        match message["command"].as_str() {
            Some("subscribe") => {
                std::thread::sleep(std::time::Duration::from_millis(50));
                say(
                    client,
                    json!({ "identifier": channel, "type": "confirm_subscription" }),
                )?;
                say(client, json!({ "type": "ping", "message": 1_700_000_000 }))?;
                open.insert(channel);
            }
            // Rails only writes this into its log.
            Some("message") if !open.contains(&channel) => {}
            Some("message") => {
                let data = message["data"].as_str().unwrap_or_default();
                let data: Value = serde_json::from_str(data).unwrap_or_default();
                assert_eq!(data["action"], "execute");
                let result = of_one(user.as_deref(), &data);
                say(
                    client,
                    json!({ "identifier": channel, "message": { "result": result, "more": false } }),
                )?;
            }
            Some("unsubscribe") => drop(open.remove(&channel)),
            _ => panic!("no command of Action Cable: {message}"),
        }
    }
}

fn refusal(field: &str) -> Value {
    json!({
        "data": { field: null },
        "errors": [{ "message": "Not authorized", "path": [field], "extensions": { "code": "FORBIDDEN" } }]
    })
}

fn of_one(user: Option<&str>, request: &Value) -> Value {
    let query = request["query"].as_str().unwrap_or_default();
    let id = &request["variables"]["id"];
    let order = json!({ "id": id, "total": 129.95, "address": "Main Street 5" });
    match user {
        _ if query.contains("__schema") => schema(),
        _ if query.contains("ordr") => json!({
            "errors": [{ "message": "Cannot query field \"ordr\" on type \"Query\". Did you mean \"order\"?" }]
        }),
        _ if query.contains("news") => json!({ "data": { "news": ["for everybody"] } }),
        None if query.contains("refund") => refusal("refund"),
        None => refusal("order"),
        // Only the owner may give money back.
        Some(user) if query.contains("refund") && user != "ada" => refusal("refund"),
        Some(_) if query.contains("refund") => json!({ "data": { "refund": order } }),
        Some(user) if query.contains("invoice") && user != "ada" => refusal("invoice"),
        Some(_) if query.contains("invoice") => json!({ "data": { "invoice": order } }),
        Some(_) => json!({ "data": { "order": order } }),
    }
}

fn schema() -> Value {
    let named = |name: &str| json!({ "kind": "SCALAR", "name": name });
    let needed = |name: &str| json!({ "kind": "NON_NULL", "ofType": named(name) });
    let field = |name: &str, about: &str, args: Value, kind: Value| json!({ "name": name, "description": about, "args": args, "type": kind });
    let order = json!({ "kind": "OBJECT", "name": "Order" });
    let id = json!({ "name": "id", "type": needed("ID"), "defaultValue": null });
    let amount = json!({ "name": "amount", "type": named("Float"), "defaultValue": null });
    json!({ "data": { "__schema": {
        "queryType": { "name": "Query" },
        "mutationType": { "name": "Change" },
        "subscriptionType": { "name": "Live" },
        "types": [
            { "kind": "OBJECT", "name": "Query", "fields": [
                field("order", "One order", json!([id]), order.clone()),
                field("invoice", "The bill of an order", json!([id]), order.clone()),
                field("news", "", json!([]), json!({ "kind": "LIST", "ofType": named("String") })),
            ] },
            { "kind": "OBJECT", "name": "Change", "fields": [
                field("refund", "Give the money back", json!([id, amount]), order.clone()),
            ] },
            { "kind": "OBJECT", "name": "Live", "fields": [
                field("orderChanged", "Every new status of an order", json!([id]), order.clone()),
            ] },
            { "kind": "OBJECT", "name": "Order", "fields": [
                field("id", "", json!([]), needed("ID")),
                field("total", "", json!([]), named("Float")),
                field("address", "", json!([]), named("String")),
            ] },
        ]
    } } })
}
