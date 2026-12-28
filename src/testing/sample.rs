//! The traffic that the images of the design show.

use crate::extensions::{self, Finding, Usage};
use crate::insight::Counts;
use crate::intruder::{Attack, AttackResult, AttackType, Payloads, Plan};
use crate::models::*;
use crate::net::message::Request;
use crate::net::Draft;
use crate::proxy::history;
use crate::proxy::holding::{self, HeldFrame, HeldMessage};
use crate::proxy::websocket::protocol::WsRawFrame;
use std::sync::Arc;
use std::time::Duration;

/// The generator of the design, so that the same bars come out.
pub struct Random(u32);

impl Random {
    pub fn new(seed: u32) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6d2b_79f5);
        let s = self.0;
        let mut t = (s ^ (s >> 15)).wrapping_mul(1 | s);
        t = t.wrapping_add((t ^ (t >> 7)).wrapping_mul(61 | t)) ^ t;
        f64::from(t ^ (t >> 14)) / 4_294_967_296.0
    }
}

/// Requests, median, slowest and bytes of a host.
type HostRow = (&'static str, Counts, u64, u64, usize);

pub const HOSTS: [HostRow; 6] = [
    ("api.acme.test", [498, 12, 78, 8, 16], 44, 611, 10_066_330),
    ("shop.acme.test", [271, 45, 2, 0, 0], 118, 402, 6_396_313),
    ("cdn.acme.test", [198, 4, 2, 0, 0], 31, 164, 2_621_440),
    ("auth.acme.test", [20, 62, 4, 0, 0], 26, 91, 90_112),
    ("live.acme.test", [37, 0, 2, 0, 2], 12, 40, 98_304),
    ("admin.acme.test", [0, 0, 2, 21, 0], 874, 1240, 12_288),
];

fn waves(x: f64) -> f64 {
    let bump = |at: f64, width: f64| (-((x - at) / width).powi(2)).exp();
    0.12 + bump(0.16, 0.05)
        + 0.8 * bump(0.42, 0.07)
        + 0.55 * bump(0.7, 0.04)
        + 1.1 * bump(0.97, 0.03)
}

const REFUND: &str = r#"{"amount":129.95,"currency":"EUR","reason":"damaged","notify":true}"#;
const ACCEPTED: &str = r#"{"refund_id":"rf_58213","order":1042,"amount":129.95,"status":"accepted","approved_by":"auto","balance_after":0}"#;

fn pretty(json: &str) -> String {
    crate::codec::json::indent(json).unwrap()
}

fn time(ms: i64) -> String {
    let day = 24 * 60 * 60 * 1000;
    format!(
        "2026-12-27 {}.{:03}",
        clock(ms % day, true),
        ms.rem_euclid(1000)
    )
}

/// The page load at the top of the history: number, method, host, path,
/// status, type, size, duration and start.
#[allow(clippy::type_complexity)]
const LATEST: [(u32, &str, &str, &str, u16, &str, usize, u64, i64); 12] = [
    (
        1284,
        "POST",
        "api.acme.test",
        "/api/orders/1042/refund",
        200,
        "application/json",
        112,
        42,
        1010,
    ),
    (
        1283,
        "GET",
        "auth.acme.test",
        "/oauth/authorize?client_id=shop",
        302,
        "text/plain",
        0,
        24,
        720,
    ),
    (
        1282,
        "GET",
        "api.acme.test",
        "/api/invoices/77?expand=lines",
        404,
        "application/json",
        61,
        19,
        500,
    ),
    (
        1281,
        "GET",
        "admin.acme.test",
        "/reports/daily",
        500,
        "text/html",
        512,
        918,
        490,
    ),
    (
        1280,
        "GET",
        "api.acme.test",
        "/api/products?page=2",
        200,
        "application/json",
        22_528,
        271,
        431,
    ),
    (
        1279,
        "GET",
        "api.acme.test",
        "/api/orders/1042",
        200,
        "application/json",
        1843,
        38,
        430,
    ),
    (
        1278,
        "GET",
        "api.acme.test",
        "/api/profile",
        200,
        "application/json",
        304,
        51,
        428,
    ),
    (
        1277,
        "GET",
        "live.acme.test",
        "/socket?v=4",
        101,
        "",
        0,
        12,
        425,
    ),
    (
        1276,
        "POST",
        "auth.acme.test",
        "/oauth/token",
        200,
        "application/json",
        1126,
        87,
        330,
    ),
    (
        1275,
        "GET",
        "cdn.acme.test",
        "/app/main.css",
        200,
        "text/css",
        38_912,
        51,
        142,
    ),
    (
        1274,
        "GET",
        "cdn.acme.test",
        "/app/bundle.8f2c.js",
        200,
        "text/javascript",
        421_888,
        164,
        140,
    ),
    (
        1273,
        "GET",
        "shop.acme.test",
        "/checkout",
        200,
        "text/html",
        49_152,
        126,
        0,
    ),
];

pub fn traffic() -> Vec<HttpEntry> {
    let start = (14 * 60 + 27) * 60_000 + 9_000;
    let mut random = Random::new(11);
    let mut entries = Vec::new();
    for (host, mut counts, median, slowest, bytes) in HOSTS {
        for latest in LATEST.iter().filter(|e| e.2 == host) {
            counts[crate::theme::status_class(latest.4)] -= 1;
        }
        let total: u32 = counts.iter().sum();
        let endpoints = endpoints(host);
        let mut index = 0;
        for (class, count) in counts.into_iter().enumerate() {
            let choices: Vec<_> = endpoints
                .iter()
                .filter(|e| crate::theme::status_class(e.2) == class)
                .collect();
            let weight: u32 = choices.iter().map(|e| e.3).sum();
            for i in 0..count {
                let mut at = (i * 7919) % weight.max(1);
                let (method, path, status, _) = choices
                    .iter()
                    .find(|e| {
                        let hit = at < e.3;
                        at = at.wrapping_sub(e.3);
                        hit
                    })
                    .copied()
                    .copied()
                    .unwrap_or(("GET", "/", [200, 302, 404, 500, 0][class], 1));
                let x = loop {
                    let x = random.next();
                    if random.next() * 1.4
                        < if host == "admin.acme.test" {
                            1.0
                        } else {
                            waves(x)
                        }
                    {
                        break x;
                    }
                };
                index += 1;
                let duration_ms = match index % 20 {
                    0 | 1 => slowest,
                    n if n < 11 => median - median / 5,
                    n => median + (n as u64 - 10),
                };
                let id = (1042 + i % 41).to_string();
                let query = match (path, i % 3) {
                    ("/api/orders/{id}", 0) => "?expand=lines",
                    ("/api/orders/{id}", 1) => "?expand=customer",
                    _ => "",
                };
                entries.push(HttpEntry {
                    timestamp: time(start + (x * 291_000.0) as i64),
                    method: method.into(),
                    host: host.into(),
                    path: path.replace("{id}", &id) + query,
                    status_code: status,
                    content_type: if status == 0 { "" } else { "application/json" }.into(),
                    length: if status == 0 {
                        0
                    } else {
                        bytes / total.max(1) as usize
                    },
                    duration_ms: if status == 0 { 30_000 } else { duration_ms },
                    error: if status == 0 {
                        "timed out after 30 s"
                    } else {
                        ""
                    }
                    .into(),
                    ..Default::default()
                });
            }
        }
    }
    for i in 0..38 {
        entries.push(HttpEntry {
            id: 2000 + i,
            timestamp: time(start + i64::from(i) * 7000),
            method: "GET".into(),
            host: "cdn.acme.test".into(),
            path: format!("/img/{i}.png"),
            status_code: 200,
            content_type: "image/png".into(),
            length: 9000,
            duration_ms: 12,
            ..Default::default()
        });
    }
    entries.sort_by(|a, b| a.timestamp.cmp(&b.timestamp));
    let numbered = entries.iter_mut().filter(|e| e.id == 0);
    for (i, entry) in numbered.enumerate() {
        entry.id = i as u32 + 1;
    }
    let first = (14 * 3600 + 32 * 60) * 1000 + 6_900;
    for (id, method, host, path, status_code, kind, length, duration_ms, at) in
        LATEST.into_iter().rev()
    {
        entries.push(HttpEntry {
            id,
            timestamp: time(first + at),
            method: method.into(),
            host: host.into(),
            path: path.into(),
            status_code,
            content_type: kind.into(),
            length,
            duration_ms,
            ..Default::default()
        });
    }
    for entry in &mut entries {
        entry.url = format!("https://{}{}", entry.host, entry.path);
        entry.protocol = "HTTP/2".into();
        fill(entry);
        if entry.id == 1276 {
            let token = token().replace("Bearer%20", "");
            entry.response_body = format!("{{\"access_token\":\"{token}\"}}").into_bytes();
        }
    }
    entries
}

/// Method, path, status and weight of what a host answers.
fn endpoints(host: &str) -> &'static [(&'static str, &'static str, u16, u32)] {
    match host {
        "api.acme.test" => &[
            ("GET", "/api/orders/{id}", 200, 188),
            ("GET", "/api/orders", 200, 80),
            ("POST", "/api/orders", 201, 16),
            ("GET", "/api/products", 200, 78),
            ("POST", "/api/orders/{id}/refund", 200, 40),
            ("GET", "/api/profile", 200, 40),
            ("PUT", "/api/profile", 200, 7),
            ("GET", "/api/invoices/{id}", 200, 50),
            ("PUT", "/api/cart/items/{id}", 200, 30),
            ("DELETE", "/api/cart/items/{id}", 204, 9),
            ("GET", "/api/export", 302, 1),
            ("PUT", "/api/orders/{id}", 403, 9),
            ("DELETE", "/api/orders/{id}", 403, 3),
            ("GET", "/api/orders/{id}", 404, 14),
            ("GET", "/api/invoices/{id}", 404, 14),
            ("POST", "/api/orders/{id}/refund", 422, 18),
            ("GET", "/api/search", 500, 8),
            ("GET", "/api/export", 0, 16),
        ],
        "auth.acme.test" => &[
            ("GET", "/oauth/authorize", 302, 62),
            ("POST", "/oauth/token", 200, 20),
            ("POST", "/oauth/token", 400, 4),
        ],
        "admin.acme.test" => &[
            ("GET", "/login", 401, 2),
            ("GET", "/reports/daily", 500, 9),
            ("POST", "/reports/export", 500, 12),
        ],
        "live.acme.test" => &[
            ("GET", "/presence", 200, 37),
            ("GET", "/socket", 0, 2),
            ("GET", "/socket", 404, 2),
        ],
        "cdn.acme.test" => &[
            ("GET", "/app/config.json", 200, 198),
            ("GET", "/app/latest", 302, 4),
            ("GET", "/app/old", 404, 2),
        ],
        _ => &[
            ("GET", "/checkout", 200, 100),
            ("GET", "/cart", 200, 171),
            ("GET", "/login", 302, 45),
            ("GET", "/old", 404, 2),
        ],
    }
}

fn fill(entry: &mut HttpEntry) {
    let is_refund = entry.id == 1284;
    entry.request_headers = format!(
        "{} {} HTTP/2\r\nHost: {}\r\nUser-Agent: Mozilla/5.0 (X11; Linux x86_64) Chrome/158.0\r\nAccept: application/json",
        entry.method, entry.path, entry.host
    );
    if is_refund {
        entry.request_headers += &format!(
            "\r\nContent-Type: application/json\r\nCookie: session=9f1c2e7ab04d; region=eu\r\nX-Request-Id: 7c1e-40aa-b1d2\r\nContent-Length: {}",
            REFUND.len()
        );
        entry.request_body = pretty(REFUND).into_bytes();
    } else if entry.host == "api.acme.test" {
        entry.request_headers += "\r\nCookie: session=9f1c2e7ab04d; region=eu";
        let n = entry.id;
        let body = match (entry.method.as_str(), entry.path.contains("orders")) {
            ("PUT", true) => format!(
                r#"{{"status":"{}","note":"please call me before {n} pm"}}"#,
                ["paid", "cancelled"][n as usize % 2]
            ),
            ("POST" | "PUT", _) => format!(r#"{{"quantity":{},"sku":"AC-{}"}}"#, n % 4, n % 9),
            _ => String::new(),
        };
        if !body.is_empty() {
            entry.request_headers += "\r\nContent-Type: application/json";
            entry.request_body = body.into_bytes();
        }
    }
    if entry.status_code == 0 {
        return;
    }
    if is_refund {
        entry.response_headers = format!(
            "HTTP/2 200 OK\r\ncontent-type: application/json; charset=utf-8\r\ncache-control: no-store\r\nserver: envoy\r\nx-request-id: 7c1e-40aa-b1d2\r\ncontent-length: {}",
            ACCEPTED.len()
        );
        entry.response_body = pretty(ACCEPTED).into_bytes();
        return;
    }
    entry.response_headers = format!(
        "HTTP/2 {} \r\ncontent-type: {}\r\ncontent-length: {}",
        entry.status_code, entry.content_type, entry.length
    );
}

pub fn findings() {
    let finding = |severity: &str, title: &str, url: &str, entry_id: u32, count: usize| Finding {
        extension: "Secrets in responses".into(),
        severity: severity.into(),
        title: title.into(),
        detail: String::new(),
        host: url.split('/').next().unwrap().into(),
        url: format!("https://{url}"),
        entry_id,
        count,
    };
    extensions::output().findings = vec![
        finding(
            "high",
            "AWS access key",
            "cdn.acme.test/app/bundle.8f2c.js",
            1274,
            1,
        ),
        finding(
            "high",
            "Private key",
            "admin.acme.test/reports/daily",
            1281,
            9,
        ),
        finding(
            "medium",
            "Cookie without Secure",
            "shop.acme.test/checkout",
            1273,
            41,
        ),
        finding(
            "medium",
            "No content security policy",
            "shop.acme.test/checkout",
            1273,
            212,
        ),
        finding(
            "low",
            "No referrer policy",
            "auth.acme.test/oauth/authorize",
            1283,
            62,
        ),
        finding(
            "low",
            "Cookie without SameSite",
            "api.acme.test/api/profile",
            1278,
            47,
        ),
        finding(
            "low",
            "Server names its version",
            "admin.acme.test/login",
            311,
            2,
        ),
    ];
    let mut output = extensions::output();
    for finding in &mut output.findings[2..] {
        finding.extension = "Security headers".into();
    }
    for (id, messages, microseconds) in [
        ("no-cache", 1284, 20),
        ("secrets", 1266, 1900),
        ("security-headers", 1266, 80),
    ] {
        let time = Duration::from_micros(microseconds) * messages;
        let messages = messages as usize;
        output.usage.insert(id.into(), Usage { messages, time });
    }
}

/// Answers of a shop that was made in a hurry.
pub fn careless() -> Vec<HttpEntry> {
    let page = "Content-Type: text/html; charset=utf-8\r\nServer: nginx/1.18.0";
    let error = "<h1>Something went wrong</h1>\n<pre>\nSQLSTATE[42000]: You have an error in your SQL syntax near &#039;shoes&#039;&#039;\n  in Catalog-&gt;search()\n</pre>\n<p>Please try again later.</p>";
    let script = "const region=\"eu-west-1\";const key=\"AKIAIOSFODNN7EXAMPLE\";upload(region,key);\n//# sourceMappingURL=bundle.8f2c.js.map";
    let cookie = "Set-Cookie: session=4f1c9a; Path=/; HttpOnly\r\nSet-Cookie: basket=77; Path=/";
    let secure = "Strict-Transport-Security: max-age=31536000\r\nX-Content-Type-Options: nosniff";
    let list = [
        ("GET", "cdn.acme.test/app/bundle.8f2c.js", 200, "Content-Type: application/javascript".to_string(), script),
        ("GET", "shop.acme.test/search?q=shoes%27", 500, page.to_string(), error),
        ("GET", "shop.acme.test/checkout", 200, format!("{page}\r\n{cookie}"), "<h1>Checkout</h1>"),
        ("GET", "shop.acme.test/basket", 200, format!("{page}\r\n{cookie}"), "<h1>Basket</h1>"),
        ("GET", "auth.acme.test/reset?token=9b1c44e07aa2", 200, format!("{page}\r\n{secure}\r\nX-Frame-Options: DENY\r\nContent-Security-Policy: script-src * 'unsafe-inline'"), "<h1>New password</h1>"),
        ("GET", "auth.acme.test/continue?next=https%3A%2F%2Fpartner.test%2Fhi", 302, "Location: https://partner.test/hi".to_string(), ""),
        ("GET", "admin.acme.test/status", 200, "Content-Type: application/json".to_string(), "{\"database\":\"10.20.0.14\",\"healthy\":true}"),
    ];
    let entries = list.into_iter().enumerate();
    let entries = entries.map(|(i, (method, place, status_code, head, body))| {
        let (host, path) = place.split_once('/').unwrap();
        let head = format!("HTTP/2 {status_code}\r\n{head}");
        let kind = crate::net::message::header(&head, "content-type").unwrap_or_default();
        HttpEntry {
            id: 3001 + i as u32,
            timestamp: time((14 * 3600 + 33 * 60 + i as i64) * 1000),
            method: method.into(),
            host: host.into(),
            path: format!("/{path}"),
            url: format!("https://{place}"),
            status_code,
            content_type: kind.into(),
            length: body.len(),
            duration_ms: 40,
            protocol: "HTTP/2".into(),
            request_headers: format!(
                "{method} /{path} HTTP/2\r\nHost: {host}\r\nUser-Agent: Mozilla/5.0"
            ),
            response_headers: head.clone(),
            response_body: body.into(),
            ..Default::default()
        }
    });
    entries.collect()
}

/// A shop that does everything in GraphQL.
pub fn graphql() -> Vec<HttpEntry> {
    let order = "query Order($id: ID!) {\n  order(id: $id) {\n    id\n    total\n    customer {\n      name\n      address\n    }\n    lines(first: 20) {\n      sku\n      count\n    }\n  }\n}";
    let refund = "mutation RefundOrder($order: ID!, $amount: Float!, $reason: String) {\n  refundOrder(order: $order, amount: $amount, reason: $reason) {\n    id\n    status\n  }\n}";
    let me = "query { me { id name role } cart { total } }";
    let search = "query Search($text: String!, $first: Int = 20) { search(text: $text, first: $first) { id title } }";
    let refused = r#"{"data":{"refundOrder":null},"errors":[{"message":"Not authorized","path":["refundOrder"],"extensions":{"code":"FORBIDDEN"}}]}"#;
    let shown = r#"{"data":{"order":{"id":"1042","total":129.95,"customer":{"name":"Ada Moss","address":"Main Street 5"},"lines":[{"sku":"A-1","count":2}]}}}"#;
    let list = [
        (me, "{}", "{\"data\":{\"me\":{\"id\":\"7\",\"name\":\"Ada Moss\",\"role\":\"customer\"},\"cart\":{\"total\":0}}}"),
        (search, "{\"text\":\"lamp\"}", "{\"data\":{\"search\":[]}}"),
        (order, "{\"id\":\"1041\"}", shown),
        (order, "{\"id\":\"1042\"}", shown),
        (refund, "{\"order\":\"1042\",\"amount\":129.95,\"reason\":\"damaged\"}", refused),
    ];
    let entries = list.into_iter().enumerate();
    let entries = entries.map(|(i, (query, variables, answer))| {
        let variables: serde_json::Value = serde_json::from_str(variables).unwrap();
        let body = serde_json::json!({ "query": query, "variables": variables }).to_string();
        HttpEntry {
            id: 4001 + i as u32,
            timestamp: time((14 * 3600 + 31 * 60 + i as i64) * 1000),
            method: "POST".into(),
            host: "graph.acme.test".into(),
            path: "/graphql".into(),
            url: "https://graph.acme.test/graphql".into(),
            status_code: 200,
            content_type: "application/json".into(),
            length: answer.len(),
            duration_ms: 38 + 7 * i as u64,
            protocol: "HTTP/2".into(),
            request_headers: format!(
                "POST /graphql HTTP/2\r\nHost: graph.acme.test\r\nContent-Type: application/json\r\nAuthorization: Bearer 4f1c9a\r\nContent-Length: {}",
                body.len()
            ),
            request_body: body.into(),
            response_headers: "HTTP/2 200\r\nContent-Type: application/json".into(),
            response_body: answer.into(),
            ..Default::default()
        }
    });
    entries.collect()
}

/// A shop with gRPC, whose messages are bytes.
pub fn grpc() -> Vec<HttpEntry> {
    let schema = crate::grpc::Schema::from_descriptors(super::orders_grpc::SCHEMA).unwrap();
    let refund = "order_id: 1042 amount { currency: 'EUR' amount: 129.95 } reason: 'damaged'";
    let list = [
        ("GetOrder", "id: 1041", "ada"),
        ("GetInvoice", "id: 1041", "bob"),
        ("Watch", "id: 1042", "ada"),
        ("Refund", refund, "bob"),
        ("Refund", refund, "ada"),
    ];
    let entries = list.into_iter().enumerate();
    let entries = entries.map(|(i, (method, message, user))| {
        let path = format!("/shop.v1.Orders/{method}");
        let input = schema.type_of(&path, true).unwrap();
        let request = Request {
            head: format!(
                "POST {path} HTTP/2\r\nHost: api.acme.test\r\nContent-Type: application/grpc\r\nTE: trailers\r\nAuthorization: Bearer {user}"
            ),
            body: crate::grpc::body_of(&schema, input, message).unwrap(),
        };
        let (answer, status, why) = super::orders_grpc::respond(&request);
        HttpEntry {
            id: 4101 + i as u32,
            timestamp: time((14 * 3600 + 32 * 60 + i as i64) * 1000),
            method: "POST".into(),
            host: "api.acme.test".into(),
            url: format!("https://api.acme.test{path}"),
            path,
            status_code: 200,
            content_type: "application/grpc".into(),
            length: answer.len(),
            duration_ms: 21 + 6 * i as u64,
            protocol: "HTTP/2".into(),
            request_headers: request.head,
            request_body: request.body,
            response_headers: format!(
                "HTTP/2 200\r\nContent-Type: application/grpc\r\ngrpc-status: {status}\r\ngrpc-message: {why}"
            ),
            response_body: answer,
            ..Default::default()
        }
    });
    entries.collect()
}

/// A page that listens to news in GraphQL. Returns its connection and one of
/// the answers.
pub fn news() -> (u32, u64) {
    let status = "subscription OrderStatus($id: ID!) { orderChanged(id: $id) { id status customer { name } } }";
    let stock = "subscription Stock($sku: String!) { stock(sku: $sku) { left } }";
    let ask = |id: &str, query: &str, variables: serde_json::Value| {
        serde_json::json!({ "id": id, "type": "subscribe", "payload": { "query": query, "variables": variables } })
            .to_string()
    };
    let next = |id: &str, data: &str| {
        format!(r#"{{"id":"{id}","type":"next","payload":{{"data":{data}}}}}"#)
    };
    let changed = |status: &str| {
        format!(
            r#"{{"orderChanged":{{"id":"1042","status":"{status}","customer":{{"name":"Ada Moss"}}}}}}"#
        )
    };
    let id = history::next_ws_conn_id();
    history::push_ws_connection(WsConnection {
        id,
        url: "https://graph.acme.test/graphql".into(),
        host: "graph.acme.test".into(),
        path: "/graphql".into(),
        client_addr: "127.0.0.1:50340".into(),
        connected_at: "2026-12-27 14:30:00.000".into(),
        status: "Active".into(),
        request: "GET /graphql HTTP/1.1\r\nHost: graph.acme.test\r\nOrigin: https://shop.acme.test\r\nSec-WebSocket-Protocol: graphql-transport-ws\r\nCookie: theme=dark".into(),
        ..Default::default()
    });
    let mut time = 0;
    let mut answer = 0;
    let lines = [
        (true, r#"{"type":"connection_init","payload":{"authorization":"Bearer 4f1c9a"}}"#.to_string(), 0),
        (false, r#"{"type":"connection_ack"}"#.into(), 21),
        (true, ask("1", status, serde_json::json!({ "id": "1042" })), 4),
        (true, ask("2", stock, serde_json::json!({ "sku": "AC-118" })), 2),
        (false, next("1", &changed("paid")), 38),
        (false, next("2", r#"{"stock":{"left":4}}"#), 410),
        (false, r#"{"type":"ping"}"#.into(), 1200),
        (true, r#"{"type":"pong"}"#.into(), 1),
        (false, next("1", &changed("packed")), 2300),
        (true, ask("3", status, serde_json::json!({ "id": "1043" })), 5200),
        (false, r#"{"id":"3","type":"error","payload":[{"message":"Not your order","path":["orderChanged"],"extensions":{"code":"FORBIDDEN"}}]}"#.into(), 9),
        (true, r#"{"id":"2","type":"complete"}"#.into(), 3100),
        (false, next("1", &changed("sent")), 2700),
    ];
    for (i, (is_up, text, gap)) in lines.iter().enumerate() {
        let entry = frame(id, (*is_up, text, *gap), &mut time);
        if i == 8 {
            answer = entry.id;
        }
        history::push_ws_frame(entry);
    }
    (id, answer)
}

/// The same from a site in Ruby, which sends it through Action Cable. Returns
/// the question.
pub fn cable() -> u64 {
    let channel =
        |id: &str| serde_json::json!({ "channel": "GraphqlChannel", "channelId": id }).to_string();
    let (orders, refund) = (channel("18f"), channel("18g"));
    let tell = |command: &str, channel: &str, data: Option<serde_json::Value>| {
        let mut message = serde_json::json!({ "command": command, "identifier": channel });
        if let Some(mut data) = data {
            data["action"] = "execute".into();
            message["data"] = data.to_string().into();
        }
        message.to_string()
    };
    let hear = |channel: &str, message: serde_json::Value| {
        serde_json::json!({ "identifier": channel, "message": message }).to_string()
    };
    let ready = |channel: &str| {
        serde_json::json!({ "identifier": channel, "type": "confirm_subscription" }).to_string()
    };
    let status = "subscription OrderStatus($id: ID!) { orderChanged(id: $id) { id status } }";
    let pay_back = "mutation RefundOrder($order: ID!) { refund(order: $order) { total } }";
    let id = history::next_ws_conn_id();
    history::push_ws_connection(WsConnection {
        id,
        url: "https://tickets.acme.test/cable".into(),
        host: "tickets.acme.test".into(),
        path: "/cable".into(),
        client_addr: "127.0.0.1:50352".into(),
        connected_at: "2026-12-28 14:30:00.000".into(),
        status: "Active".into(),
        request: "GET /cable HTTP/1.1\r\nHost: tickets.acme.test\r\nOrigin: https://tickets.acme.test\r\nSec-WebSocket-Protocol: actioncable-v1-json, actioncable-unsupported\r\nCookie: _session=9b1c".into(),
        ..Default::default()
    });
    let lines = [
        (false, r#"{"type":"welcome"}"#.to_string(), 0),
        (true, tell("subscribe", &orders, None), 12),
        (false, ready(&orders), 31),
        (
            true,
            tell(
                "message",
                &orders,
                Some(serde_json::json!({ "query": status, "variables": { "id": "1042" } })),
            ),
            2,
        ),
        (
            false,
            hear(
                &orders,
                serde_json::json!({ "result": { "data": { "orderChanged": { "id": "1042", "status": "paid" } } }, "more": true }),
            ),
            44,
        ),
        (
            false,
            r#"{"type":"ping","message":1798414981}"#.into(),
            2900,
        ),
        (true, tell("subscribe", &refund, None), 1400),
        (false, ready(&refund), 28),
        (
            true,
            tell(
                "message",
                &refund,
                Some(serde_json::json!({ "query": pay_back, "variables": { "order": "1042" } })),
            ),
            1,
        ),
        (
            false,
            hear(
                &refund,
                serde_json::json!({ "result": { "errors": [{ "message": "Already refunded" }] }, "more": false }),
            ),
            63,
        ),
        (true, tell("unsubscribe", &refund, None), 1),
    ];
    let (mut time, mut question) = (0, 0);
    for (i, (is_up, text, gap)) in lines.iter().enumerate() {
        let entry = frame(id, (*is_up, text, *gap), &mut time);
        if i == 3 {
            question = entry.id;
        }
        history::push_ws_frame(entry);
    }
    question
}

/// A crawl in the middle of its work, which sends nothing.
pub fn crawl() -> crate::crawler::Crawl {
    use crate::crawler::{Crawl, Kind, Link, Plan, Visited};
    let start = url::Url::parse("https://shop.acme.test/").unwrap();
    let scope = crate::models::Scope {
        only_allowed: true,
        allowed_hosts: "shop.acme.test".into(),
        ..Default::default()
    };
    let plan = Plan {
        start: start.clone(),
        session: None,
        most_pages: 500,
        per_second: 2.0,
        deepest: 10,
        longest: std::time::Duration::from_secs(3600),
    };
    let crawl = Crawl::prepare(plan, &scope);
    let mut state = crawl.state();
    while state.frontier.next().is_some() {}
    for (i, (path, status, found)) in [
        ("/", 200, 24),
        ("/robots.txt", 200, 3),
        ("/sitemap.xml", 200, 118),
        ("/products?category=rings", 200, 41),
        ("/products/1042", 200, 6),
        ("/products/1043", 200, 2),
        ("/account", 302, 1),
        ("/login?back=/account", 200, 1),
        ("/blog", 200, 12),
        ("/blog/how-to-measure-your-ring-size", 200, 0),
        ("/assets/app.js", 200, 17),
        ("/old-shop/", 404, 0),
        ("/partners", 500, 0),
        ("/help/delivery", 200, 2),
    ]
    .into_iter()
    .enumerate()
    {
        state.visited.push(Visited {
            entry: i as u32,
            url: start.join(path).unwrap(),
            status,
            found,
            error: String::new(),
        });
    }
    let link = |to: &str, text: &str| Link {
        url: start.join(to).unwrap(),
        kind: Kind::Link,
        text: text.into(),
        looks: String::new(),
        is_action: false,
    };
    let form = |to: &str, text: &str, method: &str| Link {
        kind: Kind::Form(crate::crawler::Form {
            method: method.into(),
            fields: vec![],
        }),
        ..link(to, text)
    };
    let mention = |to: &str| Link {
        kind: Kind::Mention,
        ..link(to, "")
    };
    for (i, link) in [
        link("/help/returns", "Returns"),
        form("/search", "Search", "GET"),
        link("/help/contact", "Write to us"),
        link("https://www.instagram.example/acme", "Instagram"),
        link("/logout", "Log out"),
        link("/cart?item=1042&do=7", "Add to cart"),
        link("/account/addresses?x=3", "Sil"),
        form("/newsletter", "Subscribe", "POST"),
        link("/prices-2026.pdf", "All prices"),
        mention("/api/cart"),
        mention("/api/products?limit=20"),
        mention("/api/orders/delete"),
        link("/help/warranty", "Warranty"),
        link("/products/1", ""),
        link("/products/2", ""),
        link("/products/3", "Ring “Ada”"),
        link("/products/4", "Ring “Moss”"),
        Link {
            is_action: true,
            ..link("/account/plan?to=free", "Change plan")
        },
    ]
    .into_iter()
    .enumerate()
    {
        state.frontier.add(link, 1 + i / 9, 10, &scope);
    }
    drop(state);
    crawl
}

pub const SCHEMA: &str = r#"
type Query {
  "Who is logged in"
  me: User
  "What is in the cart"
  cart: Cart
  "One order with its lines"
  order(id: ID!): Order
  "Orders of all customers"
  orders(status: Status, first: Int = 20, after: String): OrderConnection
  "Products by words in their title"
  search(text: String!, first: Int): [Product!]!
}
type Mutation {
  "Give the money back"
  refundOrder(order: ID!, amount: Float!, reason: String): Refund
  "Change what somebody may do"
  setRole(user: ID!, role: Role!, notify: Boolean): User
  "Close an account for good"
  deleteUser(id: ID!): Boolean
}
type Subscription { "Every new status of an order" orderChanged(id: ID!): Order }
type User { id: ID! name: String role: Role email: String }
type Cart { total: Float }
type Order { id: ID! total: Float status: Status customer: User lines(first: Int): [Line] }
type OrderConnection { edges: [OrderEdge] totalCount: Int }
type OrderEdge { node: Order }
type Line { sku: String count: Int }
type Product { id: ID! title: String }
type Refund { id: ID! status: String }
enum Status { OPEN PAID }
enum Role { ADMIN SUPPORT CUSTOMER }
"#;

/// The included extensions and one that the user wrote.
pub fn installed() -> Vec<Arc<extensions::Extension>> {
    let mut list = extensions::load();
    list.retain(|extension| extension.is_built_in);
    let source =
        "// name: My extension\n// version: 0.3\n// author: jafarov\nfn on_request(request) {}";
    list.push(Arc::new(extensions::Extension::new("mine", source, false)));
    list
}

/// Settings with a few rules.
pub fn rules(settings: &mut AppSettings) {
    let rule = |enabled, kind: &str, pattern: &str, action: &str| InterceptRule {
        enabled,
        match_type: kind.into(),
        pattern: pattern.into(),
        action: action.into(),
    };
    settings.match_rules = vec![
        rule(true, "Header", "X-Env: prod", "X-Env: staging"),
        rule(false, "URL / Path", "/v1/", "/v2/"),
    ];
    settings.header_injection_rules = vec![HeaderInjectionRule {
        enabled: true,
        scope: "acme.test".into(),
        header_name: "X-Pentest".into(),
        header_value: "team-red".into(),
    }];
    let header = &settings.header_injection_rules[0];
    crate::proxy::filters::pretend_uses(&settings.match_rules[0], header, [612, 1284]);
    settings.listeners.push(ProxyListenerConfig {
        enabled: false,
        bind_address: "0.0.0.0".into(),
        bind_port: 8089,
        ..Default::default()
    });
}

pub fn held(edits: &mut std::collections::HashMap<u32, Draft>) {
    let traffic = traffic();
    let entry = |id: u32| traffic.iter().find(|e| e.id == id).unwrap().clone();
    for (i, (id, seconds, method, path)) in [
        (1284, 12, "POST", "/api/orders/1042/refund"),
        (1279, 11, "GET", "/api/orders/1042"),
        (1283, 7, "GET", "/oauth/authorize"),
        (1278, 3, "PUT", "/api/profile"),
    ]
    .into_iter()
    .enumerate()
    {
        let entry = entry(id);
        let is_response = id == 1283;
        let draft = match is_response {
            true => Draft::new(&entry.response_headers, &entry.response_body),
            false => Draft::new(&entry.request_headers, &entry.request_body),
        };
        if i == 0 {
            let mut edited = draft.clone();
            edited.text = edited
                .text
                .replace("129.95", "1.5")
                .replace("damaged", "goodwill")
                .replace("Length: 67", "Length: 65");
            edits.insert(1, edited);
        }
        holding::REQUESTS.pretend(HeldMessage {
            id: i as u32 + 1,
            method: method.into(),
            host: entry.host,
            path: path.into(),
            url: entry.url,
            response_status: is_response.then_some(302),
            draft,
            since: still() - Duration::from_secs(seconds),
        });
    }
}

/// The sends of the refund that the design shows.
pub fn sends(tab: &mut RepeaterTab) {
    let original = traffic().into_iter().find(|e| e.id == 1284).unwrap();
    let draft = Draft::new(&original.request_headers, &original.request_body);
    let answer = |status: &str, json: &str, size: Option<usize>, duration_ms: u64| {
        let head = format!(
            "HTTP/2 {status}\r\ncontent-type: application/json; charset=utf-8\r\ncache-control: no-store\r\nserver: envoy\r\nx-request-id: 7c1e-40aa-b1d2\r\ncontent-length: {}",
            json.len()
        );
        RepeaterAnswer {
            call: None,
            numbered: None,
            text: format!("{head}\r\n\r\n{json}"),
            indented: Some(format!("{head}\r\n\r\n{}", pretty(json))),
            status: status[..3].parse().unwrap(),
            size: size.unwrap_or(json.len()),
            duration_ms,
            is_error: false,
            session: None,
            spread: None,
        }
    };
    let bad = r#"{"error":"amount must be positive"}"#;
    let denied = r#"{"error":"unauthorized"}"#;
    let partly = ACCEPTED
        .replace("129.95", "1.5")
        .replace("after\":0", "after\":128.45");
    let other = ACCEPTED
        .replace("58213", "58216")
        .replace("1042", "1043")
        .replace("after\":0", "after\":12.4");
    let sends = [
        (("", ""), answer("200 OK", ACCEPTED, None, 42)),
        (("129.95", "1.5"), answer("200 OK", &partly, None, 47)),
        (("129.95", "-5"), answer("422 Unprocessable", bad, None, 16)),
        (
            ("Cookie: session=9f1c2e7ab04d; region=eu\r\n", ""),
            answer("401 Unauthorized", denied, None, 9),
        ),
        (("1042", "1043"), answer("200 OK", &other, None, 51)),
        (("EUR", "USD"), answer("500 Internal", "{}", Some(512), 611)),
    ];
    for (i, ((old, new), answer)) in sends.into_iter().enumerate() {
        let mut draft = draft.clone();
        if !old.is_empty() {
            draft.text = draft.text.replace(old, new);
        }
        tab.sends.push(RepeaterSend {
            number: i + 1,
            draft,
            target: "https://api.acme.test".into(),
            answer: Some(answer),
        });
    }
    tab.name = "Refund 1042".into();
    tab.target_host = original.host;
    tab.origin = Some((1284, draft.text));
    tab.draft = tab.sends[4].draft.clone();
    tab.shown = Some(5);
}

const USERS: &str = "admin root test guest support billing deploy staging ops qa backup dev";
const PASSWORDS: &str = "password 123456 welcome1 acme2026 letmein qwerty guest admin123 changeme hunter2 secret Summer2026! iloveyou abc123 dragon monkey test1234 shop2026 master login football deploy passw0rd trustno1 winter2026 refund1 orders1 '_or_1=1-- zaq12wsx P@ssw0rd";

pub fn attack(state: &mut IntruderState) {
    state.target_url = "https://auth.acme.test".into();
    state.template.text = "POST /oauth/token HTTP/2\r\nHost: auth.acme.test\r\nAccept: application/json\r\nContent-Type: application/json\r\nX-Forwarded-For: 10.0.0.4\r\nContent-Length: 78\r\n\r\n{\n  \"grant_type\": \"password\",\n  \"username\": \"§demo§\",\n  \"password\": \"§demo§\",\n  \"scope\": \"orders\"\n}".into();
    let set = |name: &str, words: &str| PayloadSet {
        name: name.into(),
        payloads_text: words.replace(' ', "\n").replace('_', " "),
        ..Default::default()
    };
    state.payload_sets = vec![set("Users", USERS), set("Passwords", PASSWORDS)];
    state.position_set_indices = vec![0, 1];
    state.attack_type = AttackType::ClusterBomb;
    state.parallel = 12;
    let plan = Plan {
        kind: state.attack_type,
        target: Target::from_url(&state.target_url).unwrap(),
        template: state.template.clone(),
        payloads: state
            .payload_sets
            .iter()
            .map(|set| Payloads::from_text(&set.payloads_text))
            .collect(),
        url_encode: true,
        finders: vec![],
    };
    state.total = plan.len();
    for index in 0..295 {
        let (i, j) = (index % 30, index / 30);
        let (status, length, duration_ms) = match (i, j) {
            (27, _) => (500, 512, 880 + (j as u64 * 13) % 50),
            (6, 3) => (302, 640, 58),
            (11, 4) => (200, 1126, 94),
            (21, 6) => (200, 1126, 91),
            _ => (401, 198, 31 + (index as u64 * 7) % 14),
        };
        let response = crate::net::Response {
            head: format!("HTTP/2 {status} \r\ncontent-type: application/json"),
            body: br#"{"error":"invalid_grant","description":"wrong name or password"}"#.to_vec(),
        };
        let result = AttackResult::pretended(index + 1, status, length, duration_ms, response);
        state.results.push(result);
    }
    state.results.groups.order();
    state.columns = vec!["username".into(), "password".into()];
    state.set_names = vec!["Users".into(), "Passwords".into()];
    state.plan = Some(Arc::new(plan));
    state.selected = Some(132);
    state.started = Some(still() - Duration::from_millis(26_500));
    state.attack = Some(Attack::idle(360));
}

/// An encoded header with a token that ends in an hour.
pub fn token() -> String {
    use crate::codec::base64::encode_url;
    let time = jiff::civil::date(2026, 12, 27).at(14, 32, 7, 0);
    let issued = time
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .unwrap()
        .timestamp()
        .as_second();
    let claims = format!(
        r#"{{"sub":"42","role":"support","iat":{issued},"exp":{},"scope":"orders:read refunds:write"}}"#,
        issued + 3600
    );
    let head = encode_url(br#"{"alg":"HS256","typ":"JWT"}"#);
    let signature = "Zk9xR0pWb2h4T3BqU2JtN3dOZTFhY1Eq8vLr0sXcTmA";
    format!(
        "Bearer%20{head}.{}.{signature}",
        encode_url(claims.as_bytes())
    )
}

/// Two answers for the same order.
pub fn answers() -> [String; 2] {
    let start = "{\n  \"order\": 1042,\n  \"amount\": 129.95,\n";
    let left = format!("{start}  \"status\": \"pending\",\n  \"approved_by\": null,\n  \"currency\": \"EUR\",\n  \"customer\": 42,\n  \"lines\": 3\n}}");
    let right = format!("{start}  \"status\": \"accepted\",\n  \"approved_by\": \"auto\",\n  \"refund_id\": \"rf_58213\",\n  \"currency\": \"EUR\",\n  \"customer\": 42,\n  \"balance_after\": 0,\n  \"lines\": 3\n}}");
    let head = "HTTP/2 200 OK\ncontent-type: application/json\ncache-control: no-store\n";
    [
        format!(
            "{head}x-role: support\ncontent-length: {}\n\n{left}",
            left.len()
        ),
        format!("{head}content-length: {}\n\n{right}", right.len()),
    ]
}

pub fn settings() -> AppSettings {
    AppSettings {
        filter_scripts_styles_fonts: false,
        filter_images_media: true,
        filter_noisy_domains: false,
        intercept_responses: true,
        passthrough_hosts: "*.bank.example".into(),
        ..Default::default()
    }
}

pub fn workspace() -> Workspace {
    Workspace::default()
}

fn frame(connection: u32, line: (bool, &str, i64), time: &mut i64) -> WsFrameEntry {
    let (is_up, text, gap) = line;
    let (opcode, payload) = match text {
        "Ping" => (WsOpcode::Ping, vec![]),
        "Pong" => (WsOpcode::Pong, vec![]),
        "Binary" => {
            let mut bytes = hex::decode("089601120774657374696e671a040a02").unwrap();
            bytes.resize(1229, 7);
            (WsOpcode::Binary, bytes)
        }
        text => (WsOpcode::Text, text.as_bytes().to_vec()),
    };
    let raw = WsRawFrame {
        fin: true,
        reserved: 0,
        opcode_u8: opcode.code(),
        mask_key: None,
        payload,
    };
    let direction = match is_up {
        true => WsDirection::ClientToServer,
        false => WsDirection::ServerToClient,
    };
    let mut entry = WsFrameEntry::new(connection, direction, &raw);
    *time += gap;
    let (seconds, millis) = (*time / 1000, *time % 1000);
    entry.timestamp = format!(
        "2026-12-27 14:{:02}:{:02}.{millis:03}",
        30 + seconds / 60,
        seconds % 60
    );
    entry
}

/// Connections with their messages. Returns the first one and an answer.
pub fn sockets() -> (u32, u64) {
    let mut first = 0;
    for (host, path, count, is_open) in [
        ("admin.acme.test", "/tail", 402, false),
        ("shop.acme.test", "/hot-update", 9, true),
        ("live.acme.test", "/presence", 36, true),
        ("live.acme.test", "/socket?v=4", 0, true),
    ] {
        first = history::next_ws_conn_id();
        history::push_ws_connection(WsConnection {
            id: first,
            url: format!("https://{host}{path}"),
            host: host.into(),
            path: path.into(),
            client_addr: "127.0.0.1:50312".into(),
            connected_at: "2026-12-27 14:30:00.000".into(),
            status: if is_open { "Active" } else { "Closed: 1000" }.into(),
            message_count: count,
            ..Default::default()
        });
    }
    let mut time = 0;
    let mut answer = 0;
    for (i, line) in [
        (true, r#"{"type":"subscribe","channel":"orders"}"#, 0),
        (
            false,
            r#"{"type":"subscribed","channel":"orders","seq":1}"#,
            18,
        ),
        (
            false,
            r#"{"type":"order","id":1042,"status":"paid","total":129.95}"#,
            640,
        ),
        (true, r#"{"type":"ack","seq":2}"#, 3),
        (false, "Binary", 2100),
        (false, "Ping", 5000),
        (true, "Pong", 1),
        (
            true,
            r#"{"type":"refund","order":1042,"amount":129.95}"#,
            1300,
        ),
        (
            false,
            r#"{"type":"refund","id":"rf_58213","status":"accepted"}"#,
            44,
        ),
        (false, r#"{"type":"balance","customer":42,"value":0}"#, 2),
        (true, r#"{"type":"ack","seq":5}"#, 3),
        (
            false,
            r#"{"type":"order","id":1043,"status":"new","total":18.5}"#,
            910,
        ),
        (true, r#"{"type":"subscribe","channel":"stock"}"#, 2600),
        (false, r#"{"type":"stock","sku":"AC-118","left":4}"#, 21),
        (false, r#"{"type":"stock","sku":"AC-118","left":3}"#, 780),
        (false, r#"{"type":"stock","sku":"BX-20","left":61}"#, 655),
        (true, r#"{"type":"unsubscribe","channel":"stock"}"#, 1900),
        (false, r#"{"type":"unsubscribed","channel":"stock"}"#, 16),
        (false, "Ping", 5000),
        (true, "Pong", 1),
        (
            true,
            r#"{"type":"refund","order":1043,"amount":18.5}"#,
            2200,
        ),
        (
            false,
            r#"{"type":"error","code":403,"message":"not your order"}"#,
            9,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let entry = frame(first, line, &mut time);
        if i == 8 {
            answer = entry.id;
        }
        history::push_ws_frame(entry);
    }
    (first, answer)
}

pub fn held_frames(connection_id: u32, state: &mut WsInterceptState) {
    for (is_up, opcode_u8, payload, seconds) in [
        (
            true,
            1,
            &br#"{"type":"refund","order":1042,"amount":129.95}"#[..],
            9,
        ),
        (false, 1, br#"{"type":"order","id":1044,"status":"new"}"#, 8),
        (true, 1, br#"{"type":"ack","seq":9}"#, 8),
        (false, 2, b"\x08\x96\x01\x12\x07test", 2),
    ] {
        let frame = WsRawFrame {
            fin: true,
            reserved: 0,
            opcode_u8,
            mask_key: None,
            payload: payload.to_vec(),
        };
        let id = history::next_ws_frame_id();
        if seconds == 9 {
            let mut draft = WsDraft::of(&frame);
            draft.set_text(draft.text.replace("129.95", "1.5"));
            state.edits.insert(id, draft);
        }
        holding::FRAMES.pretend(HeldFrame {
            id,
            connection_id,
            direction: if is_up {
                WsDirection::ClientToServer
            } else {
                WsDirection::ServerToClient
            },
            frame,
            since: still() - Duration::from_secs(seconds),
        });
    }
}

pub fn conversation() -> Vec<WsRepeaterTab> {
    let url = "wss://live.acme.test/socket?v=4";
    let message = r#"{"type":"refund","order":1043,"amount":1.5}"#;
    let mut tab = WsRepeaterTab::new(url.into(), WsOpcode::Text, message.into());
    tab.name = "Refund amount".into();
    tab.state = WsState::Open;
    let mut time = 0;
    for line in [
        (true, r#"{"type":"subscribe","channel":"orders"}"#, 0),
        (
            false,
            r#"{"type":"subscribed","channel":"orders","seq":1}"#,
            17,
        ),
        (true, r#"{"type":"refund","order":1042,"amount":1.5}"#, 900),
        (
            false,
            r#"{"type":"refund","id":"rf_58214","status":"accepted"}"#,
            46,
        ),
        (true, r#"{"type":"refund","order":1042,"amount":-5}"#, 900),
        (
            false,
            r#"{"type":"error","code":422,"message":"amount must be positive"}"#,
            8,
        ),
        (true, message, 900),
        (
            false,
            r#"{"type":"refund","id":"rf_58215","status":"accepted"}"#,
            52,
        ),
    ] {
        tab.log.push(WsLogLine::Message(frame(0, line, &mut time)));
    }
    let other = WsRepeaterTab {
        name: "Presence".into(),
        ..Default::default()
    };
    vec![tab, other]
}

/// Sessions of two users, of which the first one is logged in.
pub fn sessions() -> Vec<crate::session::Session> {
    use crate::extract::{Place, Rule};
    use crate::session::{Put, Session, Spot, Step};

    let target = Target::from_url("https://auth.acme.test").unwrap();
    let step = |head: &str, body: &str, answer: &str, rules: Vec<Rule>| {
        let draft = Draft::new(&head.replace('\n', "\r\n"), body.as_bytes());
        Step {
            rules,
            ..Step::new(target.clone(), draft, Some(answer.replace('\n', "\r\n")))
        }
    };
    let rule = |name: &str, place, what: &str| Rule {
        name: name.into(),
        place,
        what: what.into(),
    };
    let form = "HTTP/2 200 OK\ncontent-type: text/html; charset=utf-8\nset-cookie: visit=5f1e; Path=/; Secure\n\n<!DOCTYPE html>\n<title>Sign in</title>\n<form method=\"post\" action=\"/oauth/token\">\n  <input type=\"hidden\" name=\"csrf\" value=\"b1946ac92492d234\">\n  <input name=\"user\">\n  <input name=\"password\" type=\"password\">\n</form>";
    let token = "HTTP/2 200 OK\ncontent-type: application/json\nset-cookie: session=9f1c2e7ab04d; Path=/; Secure; HttpOnly\n\n{\n  \"access_token\": \"eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiJhZGEifQ.4Yx0\",\n  \"token_type\": \"Bearer\",\n  \"expires_in\": 3600\n}";
    let ada = Session {
        name: "Ada, support".into(),
        hosts: "acme.test".into(),
        in_proxy: false,
        steps: vec![
            step(
                "GET /login HTTP/2\nHost: auth.acme.test\nAccept: text/html",
                "",
                form,
                vec![rule("csrf", Place::Pattern, "name=\"csrf\" value=\"([^\"]+)")],
            ),
            step(
                "POST /oauth/token HTTP/2\nHost: auth.acme.test\nContent-Type: application/x-www-form-urlencoded\nContent-Length: 53",
                "user=ada%40acme.test&password=Summer2026!&csrf={{csrf}}",
                token,
                vec![rule("access_token", Place::Json, "access_token")],
            ),
        ],
        puts: vec![Put {
            spot: Spot::Header,
            name: "Authorization".into(),
            value: "Bearer {{access_token}}".into(),
        }],
        ..Default::default()
    };
    let bob = Session {
        id: 2,
        name: "Bob, admin".into(),
        ..ada.clone()
    };
    vec![ada, bob]
}

/// Requests of Ada as Bob and as nobody, with one that forgets to look.
pub fn access(state: &mut AccessState) {
    use crate::access::{Answer, Row, Verdict};
    use std::time::Duration;

    let response = |status: &str, json: &str| crate::net::Response {
        head: format!(
            "HTTP/2 {status}\r\ncontent-type: application/json\r\ncontent-length: {}",
            json.len()
        ),
        body: json.into(),
    };
    let denied = || response("403 Forbidden", r#"{"error":"forbidden"}"#);
    let nobody = || response("401 Unauthorized", r#"{"error":"unauthorized"}"#);
    let order = |trace: &str| {
        response(
            "200 OK",
            &format!(
                r#"{{"id":1042,"customer":"ada@acme.test","street":"Main Street 5","total":"129.95","status":"paid","trace":"{trace}"}}"#
            ),
        )
    };
    let profile = |name: &str| {
        let json = format!(r#"{{"name":"{name}","mail":"{name}@acme.test","plan":"free"}}"#);
        response("200 OK", &json)
    };
    let news = || response("200 OK", r#"{"items":[]}"#);
    let cases = [
        ("GET /api/products?page=2", Some([news(), news(), news()])),
        (
            "GET /api/orders/1042",
            Some([order("7c1e"), order("b1d2"), nobody()]),
        ),
        (
            "GET /api/invoices/77?expand=lines",
            Some([news(), denied(), nobody()]),
        ),
        (
            "GET /api/profile",
            Some([profile("ada"), profile("bob"), nobody()]),
        ),
        ("POST /api/orders/1042/refund", None),
        ("DELETE /api/orders/1042", None),
    ];
    let verdicts = [
        [Verdict::Same, Verdict::Same],
        [Verdict::Same, Verdict::Refused],
        [Verdict::Refused, Verdict::Refused],
        [Verdict::Different(50), Verdict::Refused],
    ];
    for (i, (line, answers)) in cases.into_iter().enumerate() {
        let head = format!("{line} HTTP/2\r\nHost: api.acme.test\r\nAccept: application/json");
        let target = Target::from_url("https://api.acme.test").unwrap();
        state.add(target, Draft::new(&head, b""), None);
        let Some(answers) = answers else {
            continue;
        };
        let given = std::iter::once(None).chain(verdicts[i].clone().map(Some));
        let answers = answers.into_iter().zip(given).enumerate();
        let answers = answers.map(|(person, (response, verdict))| Answer {
            result: Ok(response),
            verdict,
            duration: Duration::from_millis([42, 38, 9][person]),
        });
        let case = i as u32 + 1;
        let row = Row {
            case,
            answers: answers.collect(),
            skipped: None,
        };
        state.rows.insert(case, row);
    }
    state.owner = 1;
    state.people = vec![Some(1), Some(2), None];
    state.names = ["Ada, support", "Bob, admin", "No session"]
        .map(String::from)
        .into();
    state.chosen = Some((2, 1));
}

/// Describes some of what the sample traffic visits, and more.
pub const API: &str = r##"
openapi: 3.0.3
info: { title: Acme shop }
servers: [ { url: https://api.acme.test }, { url: https://staging.acme.test } ]
security: [ { token: [] } ]
paths:
  /api/orders:
    get: { summary: Orders of the customer, parameters: [ { name: page, in: query, schema: { type: integer } } ] }
    post: { summary: Place an order }
  /api/orders/{id}:
    parameters: [ { name: id, in: path, required: true, example: 1042 } ]
    get: { summary: One order }
    put: { summary: Change an order }
    delete: { summary: Cancel an order }
  /api/orders/{id}/refund:
    parameters: [ { name: id, in: path, required: true, example: 1042 } ]
    post:
      summary: Give the money back
      requestBody:
        content:
          application/json:
            schema:
              type: object
              required: [reason]
              properties:
                reason: { type: string, enum: [broken, late, other] }
                amount: { type: number, example: 129.95 }
                approved_by: { type: string, format: email }
  /api/profile:
    get: { summary: The own profile }
    put: { summary: Change the own profile }
  /api/users:
    get: { summary: All users, security: [ { key: [] } ], parameters: [ { name: role, in: query, schema: { enum: [customer, admin] } } ] }
  /api/users/{id}/role:
    put: { summary: Make somebody an administrator, security: [ { key: [] } ], parameters: [ { name: id, in: path, required: true, example: 77 } ] }
  /api/export:
    get: { summary: All orders as a file }
  /api/health:
    get: { summary: Whether everything works, security: [] }
components:
  securitySchemes:
    token: { type: http, scheme: bearer }
    key: { type: apiKey, name: X-Admin-Key, in: header }
"##;

/// A request to scan, before anything was sent.
pub fn scan_plan(method: &str) -> crate::probe::Plan {
    let text = " /search?q=silver+rings&sort=price&page=2&back=%2Frings HTTP/2\r\nHost: shop.acme.test\r\nCookie: session=4f1c9a; theme=dark\r\nUser-Agent: Mozilla/5.0 (X11; Linux x86_64) Firefox/146.0\r\nAccept: text/html\r\n\r\n";
    let target = Target::from_url("https://shop.acme.test/").unwrap();
    let draft = Draft {
        text: format!("{method}{text}"),
        binary_body: None,
    };
    crate::probe::Plan::new(target, draft)
}

/// What such a scan finds.
pub fn scan_findings() -> Vec<crate::probe::Finding> {
    use crate::probe::{Check, Finding};
    let plan = scan_plan("GET");
    let finding = |check, name: &str, sent: &str, note: &str, answer: &str, line, status| {
        let place = plan.places.iter().find(|own| own.name == name).unwrap();
        Finding {
            check,
            is_sure: true,
            method: "GET".into(),
            url: "https://shop.acme.test/search?q=silver+rings&sort=price&page=2&back=%2Frings"
                .into(),
            place: name.into(),
            kind: place.kind,
            sent: sent.into(),
            sent_line: 1,
            note: note.into(),
            answer: answer.into(),
            line: Some(line),
            status,
            target: plan.target.clone(),
            draft: Draft {
                text: place.put(&plan.draft.text, sent),
                binary_body: None,
            },
        }
    };
    let mut list = vec![
        finding(
            Check::Reflection,
            "q",
            "zq8d02e1f7a4a'\"</zq8d02e1f7a4z>",
            "It comes back between the tags of the page, where these signs have a meaning.",
            "HTTP/2 200\n\n…\n<main>\n  <h1>Search</h1>\n  <p class=\"count\">\n    0 results for zq8d02e1f7a4a'\"</zq8d02e1f7a4z>\n  </p>\n  <a href=\"/rings\">Back</a>\n</main>\n…",
            7,
            200,
        ),
        finding(
            Check::Database,
            "sort",
            "price'",
            "The error comes with one quote, and is gone with two.",
            "HTTP/2 500\n\n<h1>Something went wrong</h1>\n<pre>\nSQLSTATE[42000]: You have an error in your SQL syntax near '' LIMIT 24'\n  in Catalog-&gt;search()\n</pre>\n<p>Please try again later.</p>",
            5,
            500,
        ),
        finding(
            Check::Redirect,
            "back",
            "https://zq51c07b9e2d.invalid/",
            "The page sends the browser there.",
            "HTTP/2 200\n\n<meta http-equiv=\"refresh\" content=\"0; url=https://zq51c07b9e2d.invalid/\">",
            3,
            200,
        ),
    ];
    list[2].is_sure = false;
    list
}
