//! Sites that do everything in one place, with GraphQL.

use serde_json::{json, Value};

use crate::access::Verdict;
use crate::models::Target;
use crate::net::Draft;
use crate::session::{Put, Session, Spot};
use crate::testing::*;
use crate::ui::dialog::pretended;

const PATH: &str = "/members/graphql";
const REFUND: &str =
    "mutation Refund($id: ID!, $amount: Float) { refund(id: $id, amount: $amount) { id total } }";
const ORDER: &str = "query Order($id: ID!) { order(id: $id) { id total address } }";
const INVOICE: &str = "query Invoice($id: ID!) { invoice(id: $id) { id } }";

/// A login of the site, as the cookie that it gives.
fn log_in(site: &Site, user: &str) -> String {
    let value_of = |answer: &Answer| {
        let cookie = answer.header("Set-Cookie").unwrap();
        cookie.split(';').next().unwrap().to_string()
    };
    let form = curl(&[&site.url("/members/login")]);
    let csrf = form.text();
    let csrf = csrf.split("value=\"").nth(1).unwrap();
    let csrf = csrf.split('"').next().unwrap();
    let answer = curl(&[
        "-b",
        &value_of(&form),
        "--data-urlencode",
        &format!("csrf={csrf}"),
        "-d",
        &format!("user={user}&pw=secret"),
        &site.url("/members/login"),
    ]);
    value_of(&answer)
}

fn ask(window: &Window, site: &Site, cookie: &str, body: &Value) -> Value {
    let answer = window.curl(&[
        "-H",
        "Content-Type: application/json",
        "-b",
        cookie,
        "-d",
        &body.to_string(),
        &site.url(PATH),
    ]);
    serde_json::from_slice(&answer.body).unwrap()
}

fn one(query: &str, id: &str) -> Value {
    json!({ "query": query, "variables": { "id": id } })
}

#[test]
#[ignore = "a scenario"]
fn queries_are_found_read_and_changed() {
    let site = Site::http();
    let mut window = Window::open();
    let cookie = log_in(&site, "ada");
    ask(&window, &site, &cookie, &one(ORDER, "1042"));
    ask(&window, &site, &cookie, &one(ORDER, "1043"));
    ask(&window, &site, &cookie, &one(REFUND, "1042"));
    ask(&window, &site, "a=b", &one(REFUND, "1042"));
    ask(
        &window,
        &site,
        &cookie,
        &json!([one(ORDER, "7"), one(INVOICE, "8")]),
    );
    window.wait("the history", |w| w.app.history.entries.len() == 5);

    // Each one goes by its own name.
    window.go("History");
    window.must_see(&["query Order", "mutation Refund", "query Order and 1 more"]);
    window.click("query Order and 1 more");
    // As people write it, not as one long line.
    window.must_see(&["# 2 of 2", "  invoice(id: $id) {", "# Variables"]);

    window.go("Target map");
    window.must_see(&["Order", "Invoice", "Refund", "mutation"]);
    window.click("Refund");
    window.must_see(&["mutation Refund"]);
    // The variable, and that one of the answers was no.
    window.must_see(&["variable", "1 answer tells of errors, whatever its status"]);
    window.click("Has errors");
    window.must_not_see(&["Invoice"]);

    // The query and the variables are two fields.
    window.go("History");
    let row = window.topmost("mutation Refund");
    window.right_click_at(row);
    window.click("Send to Repeater");
    window.must_see(&["Variables", "GraphQL", "Refund"]);
    window.click("Indent");
    window.must_see(&["  refund(id: $id, amount: $amount) {\n"]);
    window.edit(
        "\"id\": \"1042\"",
        "\"id\": \"9 \\\"§\\\"\", \"big\": 12345678901234567890",
    );
    window.edit("id\n    total", "id\n    address");
    let before = site.received_at(PATH).len();
    window.click("Send");
    window.wait("the request", |_| site.received_at(PATH).len() > before);
    let sent = site.received_at(PATH).pop().unwrap();
    let text = String::from_utf8(sent.body).unwrap();
    assert!(
        text.contains(r#""variables":{"id":"9 \"§\"","big":12345678901234567890}"#),
        "{text}"
    );
    let body: Value = serde_json::from_str(&text).unwrap();
    assert!(
        body["query"]
            .as_str()
            .unwrap()
            .contains("    id\n    address\n"),
        "{text}"
    );
    assert!(
        sent.head
            .contains(&format!("Content-Length: {}", text.len())),
        "{}",
        sent.head
    );

    // What is no JSON yet is not taken over, and says so.
    window.edit("\"big\": 12345678901234567890", "\"big\": ");
    window.must_see(&["Not JSON, so not taken over"]);
    window.edit("\"big\": ", "\"big\": 1");
    window.must_not_see(&["Not JSON, so not taken over"]);
    window.click("Text");
    window.must_see(&["\"big\":1}"]);
    window.click("GraphQL");
    window.edit("mutation Refund(", "mutation Refund((");
    window.must_see(&["Not complete"]);

    // Intruder leaves the structure alone.
    window.go("History");
    let row = window.topmost("mutation Refund");
    window.right_click_at(row);
    window.click("Send to Intruder");
    window.click("Auto §");
    let template = &window.app.intruder.template.text;
    assert!(template.contains("\"id\":\"§1042§\""), "{template}");
    assert!(!template.contains("§mutation"), "{template}");
}

#[test]
#[ignore = "a scenario"]
fn held_queries_are_changed_in_their_fields() {
    let site = Site::http();
    let mut window = Window::open();
    let cookie = log_in(&site, "ada");
    window.go("Intercept");
    window.click("Intercept off");
    let body = one(ORDER, "1042").to_string();
    let answer = window.curl_later(&[
        "-H",
        "Content-Type: application/json",
        "-b",
        &cookie,
        "-d",
        &body,
        &site.url(PATH),
    ]);
    window.wait_for("Forward");
    window.click("GraphQL");
    window.edit("\"id\": \"1042\"", "\"id\": \"1041\"");
    window.click("Forward");
    let answer = answer.join().unwrap().text();
    assert!(answer.contains("1041"), "{answer}");
    let sent = site.received_at(PATH).pop().unwrap();
    assert_eq!(sent.body, body.replace("1042", "1041").as_bytes());
}

#[test]
#[ignore = "a scenario"]
fn a_server_tells_everything_that_it_can_do() {
    let site = Site::http();
    let mut window = Window::open();
    let cookie = log_in(&site, "ada");
    ask(&window, &site, &cookie, &one(ORDER, "1042"));
    window.go("History");
    window.wait_for("query Order");
    window.right_click("query Order");
    window.click("Send to Repeater");
    let before = site.received_at(PATH).len();
    let tabs = window.app.repeater_tabs.len();
    window.click("Get schema");
    window.must_see(&["IntrospectionQuery"]);
    assert_eq!(window.app.repeater_tabs.len(), tabs + 1);
    assert_eq!(site.received_at(PATH).len(), before, "nobody sent it yet");
    window.click("Send");
    window.wait_for("Open as API");
    assert_eq!(site.received_at(PATH).len(), before + 1);
    let asked = site.received_at(PATH).pop().unwrap();
    assert!(asked.head.contains(&cookie), "as the same user");
    window.click("Open as API");
    window.wait_for("4 requests, 1 seen");
    window.must_see(&[
        "GraphQL of 127.0.0.1",
        "mutation",
        "refund",
        "The bill of an order",
    ]);
    window.click("Give the money back");
    window.must_see(&["mutation refund($id: ID!, $amount: Float) {"]);
    window.click("Optional values");
    window.must_see(&["mutation refund($id: ID!) {"]);
    window.click("Repeater");
    window.must_see(&["Get schema", "\"id\": \"1\""]);
    window.click("Send");
    window.wait_for("Not authorized");

    // The same from a file, after a restart.
    window.app.close();
    let mut window = Window::open();
    window.go("Target map");
    window.click("API files");
    window.must_see(&["The bill of an order"]);
    let file = home::home_dir().unwrap().join("shop.graphql");
    std::fs::write(
        &file,
        "type Query { health: String }\ntype Subscription { news: String }",
    )
    .unwrap();
    pretended::answer_next(Some(vec![file]));
    window.click("Open a file");
    window.wait_for("2 requests opened");
    window.must_see(&["health", "news", "WebSocket"]);
    window.click("health");
    window.must_see(&["No server"]);
    window.fill("https://api.example.com/v1", &site.url(""));
    window.must_see(&["POST /graphql HTTP/1.1"]);
}

#[test]
#[ignore = "a scenario"]
fn refusals_with_200_are_refusals() {
    let site = Site::http();
    let mut window = Window::open();
    let session = |id: u32, user: &str| Session {
        id,
        name: user.into(),
        hosts: site.host(),
        puts: vec![Put {
            spot: Spot::Header,
            name: "Cookie".into(),
            value: log_in(&site, user),
        }],
        ..Default::default()
    };
    let own = session(1, "ada");
    let cookie = own.puts[0].value.clone();
    window.app.sessions.list = vec![own, session(2, "bob")];
    for query in [ORDER, INVOICE, "{ news }", REFUND, ORDER] {
        ask(&window, &site, &cookie, &one(query, "1042"));
    }
    window.wait("the history", |w| w.app.history.entries.len() == 5);
    window.go("Sessions");
    window.click("Access test");
    window.click("Add");
    window.click("One for every path in History");
    // All have the same path, and only the change waits.
    window.wait_for("4 requests added");
    window.must_see(&["1 request may change something and wait for you"]);
    window.click("Start test");
    window.wait("the end of the test", |w| {
        w.app.access.run.is_none() && !w.app.access.rows.is_empty()
    });
    let state = &window.app.access;
    let verdicts = |name: &str| {
        let is_it = |case: &&crate::access::Case| case.operations()[0].label() == name;
        let case = state.cases.iter().find(is_it).unwrap();
        let answers = state.rows[&case.id].answers[1..].iter();
        answers
            .map(|own| own.verdict.clone().unwrap())
            .collect::<Vec<_>>()
    };
    // This one is the hole: Bob sees the order of Ada.
    assert_eq!(verdicts("query Order"), [Verdict::Same, Verdict::Refused]);
    assert_eq!(
        verdicts("query Invoice"),
        [Verdict::Refused, Verdict::Refused]
    );
    assert_eq!(verdicts("query { news }"), [Verdict::Same, Verdict::Same]);
    let refunds = site.received_at(PATH).into_iter();
    let refunds = refunds.filter(|sent| String::from_utf8_lossy(&sent.body).contains("mutation"));
    assert_eq!(refunds.count(), 1, "the change was only sent by Ada");
    window.must_see(&["1 request gives others the same answer", "query Invoice"]);

    // The test of a request that is written by hand knows its name, too.
    let draft = Draft::new(
        "POST /graphql HTTP/1.1\r\nContent-Type: application/json",
        one(REFUND, "1").to_string().as_bytes(),
    );
    let target = Target::from_url(&site.url("")).unwrap();
    assert!(crate::access::Case::new(9, target, draft, None).may_change());
}
