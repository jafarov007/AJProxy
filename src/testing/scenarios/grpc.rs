//! Sites that speak gRPC.

use crate::access::Verdict;
use crate::grpc::{self, Schema};
use crate::session::{Put, Session, Spot};
use crate::testing::*;
use crate::ui::dialog::pretended;

const SHOP: &str = "/shop.v1.Orders/";

fn ask(window: &Window, site: &Site, user: &str, method: &str, message: &str) -> Answer {
    let way: &[&str] = match site.url("").starts_with("https") {
        true => &["--http2"],
        // Programs that use gRPC ask proxies for a tunnel here, too.
        false => &["--http2-prior-knowledge", "--proxytunnel"],
    };
    let schema = Schema::from_descriptors(orders_grpc::SCHEMA).unwrap();
    let path = format!("{SHOP}{method}");
    let input = schema.type_of(&path, true).unwrap();
    let body = grpc::body_of(&schema, input, message).unwrap();
    let file = home::home_dir().unwrap().join("message");
    std::fs::write(&file, body).unwrap();
    let own = [
        "-H",
        "Content-Type: application/grpc",
        "-H",
        "TE: trailers",
        "-H",
        &format!("Authorization: Bearer {user}"),
        "--data-binary",
        &format!("@{}", file.display()),
        &site.url(&path),
    ];
    window.curl(&[way, &own].concat())
}

#[test]
#[ignore = "a scenario"]
fn calls_without_tls_are_read_and_sent_as_well() {
    let site = Site::open_http2();
    let mut window = Window::open();
    let answer = ask(&window, &site, "ada", "Refund", REFUND);
    assert_eq!((answer.status, answer.error.as_str()), (200, ""));
    window.wait("the history", |w| w.app.history.entries.len() == 1);
    window.go("History");
    let row = window.topmost("/shop.v1.Orders/Refund");
    window.click_at(row);
    window.must_see(&["1: 1042\n2 {\n  1: \"EUR\"\n  2 double: 12.5\n}\n3: \"damaged\""]);

    window.right_click_at(row);
    window.click("Send to Repeater");
    window.edit("2 double: 12.5", "2 double: 13.5");
    window.click("Send");
    window.wait("the request", |_| site.received_at(SHOP).len() == 2);
    // The server tells its schema this way, too.
    window.click("Get schema");
    window.wait_for("currency: \"EUR\"");

    // Held and changed on its way.
    window.go("Intercept");
    window.click("Intercept off");
    std::thread::scope(|scope| {
        let (own, site) = (window.port(), &site);
        let client = scope.spawn(move || {
            let proxy = format!("http://127.0.0.1:{own}");
            curl(&[
                "-x",
                &proxy,
                "--http2-prior-knowledge",
                "--proxytunnel",
                &site.url("/held"),
            ])
        });
        window.wait_for("GET to 127.0.0.1");
        window.click("Forward");
        assert_eq!(client.join().unwrap().status, 200);
    });
}

const REFUND: &str = "order_id: 1042 amount { currency: 'EUR' amount: 12.5 } reason: 'damaged'";

#[test]
#[ignore = "a scenario"]
fn messages_are_read_and_changed() {
    let site = Site::http2();
    let mut window = Window::open();
    ask(&window, &site, "ada", "Refund", REFUND);
    ask(&window, &site, "bob", "Refund", REFUND);
    window.wait("the history", |w| w.app.history.entries.len() == 2);
    window.go("History");
    // An error, even though the status of HTTP is 200.
    window.must_see(&["PERMISSION_DENIED"]);
    let row = window.topmost("PERMISSION_DENIED");
    window.click_at(row);
    window.must_see(&["1: 1042\n2 {\n  1: \"EUR\"\n  2 double: 12.5\n}\n3: \"damaged\""]);

    // Nobody knows the names yet, but the values can be changed.
    window.right_click_at(row);
    window.click("Send to Repeater");
    window.must_see(&["No schema for this", "Get schema"]);
    window.edit("2 double: 12.5", "2 double: 13.5");
    window.click("Send");
    window.wait("the request", |_| site.received_at(SHOP).len() == 3);
    let [.., before, after] = &site.received_at(SHOP)[..] else {
        unreachable!();
    };
    let changed = before.body.iter().zip(&after.body);
    assert_eq!(changed.filter(|(a, b)| a != b).count(), 1);
    window.wait_for("PERMISSION_DENIED");

    // The server tells the names, with the login of this request.
    window.click("Get schema");
    window.wait_for("4 requests opened");
    window.must_see(&["shop.v1.RefundRequest", "order_id: 1042"]);
    window.must_see(&["    currency: \"EUR\"".trim_start()]);
    window.edit("reason: \"damaged\"", "reason: \"late\"\nnothing: 1");
    window.must_see(&["Not taken over. Line 7: this message has no field “nothing”"]);
    window.edit("\nnothing: 1", "");
    window.must_not_see(&["Not taken over"]);
    window.click("Text");
    window.must_see(&["Switch to gRPC to change it."]);
    window.edit("Bearer bob", "Bearer ada");
    window.click("gRPC");
    window.click("Send");
    window.wait_for("status: STATUS_REFUNDED");
    window.must_see(&["created {  # 2026-12-27T"]);
    let sent = site.received_at(SHOP).pop().unwrap();
    let text = grpc::readable(sent.target(), true, &sent.head, &sent.body).unwrap();
    assert!(text.ends_with("\nreason: \"late\""), "{text}");

    // Everything that it can do is a request now, also after a restart.
    window.app.close();
    let mut window = Window::open();
    window.go("Target map");
    window.click("API files");
    window.must_see(&[
        "4 requests",
        "/shop.v1.Orders/Watch",
        "Stream from the server",
    ]);
    window.click("/shop.v1.Orders/Refund");
    window.must_see(&["order_id: 1\namount {\n  currency: \"text\""]);
    window.click("Repeater");
    window.must_see(&["shop.v1.RefundRequest"]);
}

#[test]
#[ignore = "a scenario"]
fn fields_can_be_read_in_other_ways() {
    let site = Site::http2();
    let mut window = Window::open();
    ask(&window, &site, "ada", "GetOrder", "id: 5");
    window.go("History");
    window.wait_for(&format!("{SHOP}GetOrder"));
    window.right_click(&format!("{SHOP}GetOrder"));
    window.click("Send to Repeater");
    let sent = window.app.repeater_tabs.last().unwrap().draft.clone();
    window.click("Field 1");
    window.click("Whole number, zigzag");
    window.must_see(&["1 sint: -3"]);
    let own = |w: &Window| w.app.repeater_tabs.last().unwrap().draft.clone();
    assert_eq!(own(&window), sent, "only the text is another one");
    window.edit("1 sint: -3", "1 sint: 3");
    assert_eq!(own(&window).binary_body.unwrap(), [0, 0, 0, 0, 2, 8, 6]);
}

#[test]
#[ignore = "a scenario"]
fn held_messages_are_changed() {
    let site = Site::http2();
    let mut window = Window::open();
    let folder = home::home_dir().unwrap().join("protos");
    std::fs::create_dir(&folder).unwrap();
    let file = folder.join("orders.proto");
    std::fs::write(&file, include_str!("../orders/orders.proto")).unwrap();
    window.go("Target map");
    window.click("API files");
    // One of the files is not there at first.
    pretended::answer_next(Some(vec![file.clone()]));
    window.click("Open a file");
    window.wait_for("4 requests opened, but common/money.proto was not found");
    std::fs::create_dir(folder.join("common")).unwrap();
    let money = include_str!("../orders/common/money.proto");
    std::fs::write(folder.join("common/money.proto"), money).unwrap();
    pretended::answer_next(Some(vec![file]));
    window.click("Open a file");
    window.wait("the whole schema", |w| {
        let schema = w.app.apis.list[0].grpc.as_ref();
        schema.is_some_and(|schema| schema.missing.is_empty())
    });
    assert_eq!(window.app.apis.list.len(), 1, "the same one again");

    window.go("Intercept");
    window.click("Intercept off");
    let url = site.url(&format!("{SHOP}Refund"));
    let schema = Schema::from_descriptors(orders_grpc::SCHEMA).unwrap();
    let body = grpc::body_of(&schema, "shop.v1.RefundRequest", REFUND).unwrap();
    let message = home::home_dir().unwrap().join("message");
    std::fs::write(&message, body).unwrap();
    let answer = window.curl_later(&[
        "--http2",
        "-H",
        "Content-Type: application/grpc",
        "-H",
        "Authorization: Bearer ada",
        "--data-binary",
        &format!("@{}", message.display()),
        &url,
    ]);
    window.wait_for("Forward");
    window.click("gRPC");
    window.edit("order_id: 1042", "order_id: 1041");
    window.click("Forward");
    answer.join().unwrap();
    let sent = site.received_at(SHOP).pop().unwrap();
    let text = grpc::readable(sent.target(), true, &sent.head, &sent.body).unwrap();
    assert!(text.starts_with("order_id: 1041\namount {"), "{text}");
}

#[test]
#[ignore = "a scenario"]
fn refusals_are_seen_whatever_the_status_of_http() {
    let site = Site::http2();
    let mut window = Window::open();
    let session = |id: u32, user: &str| Session {
        id,
        name: user.into(),
        hosts: site.host(),
        puts: vec![Put {
            spot: Spot::Header,
            name: "Authorization".into(),
            value: format!("Bearer {user}"),
        }],
        ..Default::default()
    };
    window.app.sessions.list = vec![session(1, "ada"), session(2, "bob")];
    for method in ["GetOrder", "GetInvoice"] {
        ask(&window, &site, "ada", method, "id: 1042");
    }
    window.wait("the history", |w| w.app.history.entries.len() == 2);
    window.go("Sessions");
    window.click("Access test");
    window.click("Add");
    window.click("One for every path in History");
    // Nobody can tell from outside whether a call changes something.
    window.wait_for("2 requests may change something and wait for you");
    let ids: Vec<_> = window.app.access.cases.iter().map(|case| case.id).collect();
    for case in &mut window.app.access.cases {
        case.is_on = true;
    }
    window.settle();
    window.click("Start test");
    window.wait("the end of the test", |w| {
        w.app.access.run.is_none() && w.app.access.rows.len() == ids.len()
    });
    let verdicts = |at: usize| {
        let answers = window.app.access.rows[&ids[at]].answers[1..].iter();
        let own = answers.map(|own| own.verdict.clone().unwrap());
        own.collect::<Vec<_>>()
    };
    let is_order = |at: &usize| window.app.access.cases[*at].path().ends_with("GetOrder");
    let order = (0..2).find(is_order).unwrap();
    assert_eq!(verdicts(order), [Verdict::Same, Verdict::Refused]);
    assert_eq!(verdicts(1 - order), [Verdict::Refused, Verdict::Refused]);
}
