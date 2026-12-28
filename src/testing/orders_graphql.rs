//! The part of the test site that answers in GraphQL. Like many real ones it
//! says 200 to everything, also to those who may not do something. And it
//! forgets to ask whose order it shows.

use serde_json::{json, Value};

use crate::net::message::Request;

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
        "subscriptionType": null,
        "types": [
            { "kind": "OBJECT", "name": "Query", "fields": [
                field("order", "One order", json!([id]), order.clone()),
                field("invoice", "The bill of an order", json!([id]), order.clone()),
                field("news", "", json!([]), json!({ "kind": "LIST", "ofType": named("String") })),
            ] },
            { "kind": "OBJECT", "name": "Change", "fields": [
                field("refund", "Give the money back", json!([id, amount]), order),
            ] },
            { "kind": "OBJECT", "name": "Order", "fields": [
                field("id", "", json!([]), needed("ID")),
                field("total", "", json!([]), named("Float")),
                field("address", "", json!([]), named("String")),
            ] },
        ]
    } } })
}
