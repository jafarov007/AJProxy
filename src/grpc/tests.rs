use super::schema::{Kind, Schema};
use super::text::{other_ways, parse, show, Types};
use super::*;

const SHOP: &str = r#"
// Everything about orders.
syntax = "proto3";
package shop.v1;
import "google/protobuf/timestamp.proto";
import public "money.proto";
import "gone.proto";
option java_package = "test.shop"; /* not
needed */

message Order {
  int64 id = 1;
  string customer = 2;
  repeated Line lines = 3;
  Status status = 4 [deprecated = true, (my.option) = { a: 1 b: [2] }];
  google.protobuf.Timestamp created = 5;
  map<string, int32> stock_left = 6;
  oneof payment { string card = 7; .common.Money cash = 8; }
  repeated sint32 deltas = 9;
  bytes signature = 10;
  repeated string tags = 11;
  double weight = 12;
  repeated float sizes = 13;
  optional bool is_gift = 14;
  Gone gone = 15;
  fixed64 token = 16;
  Order replaced_by = 17;
  reserved 20 to 30, 40;
  reserved "old";
  message Line { string product = 1; uint32 count = 2; Status status = 3; }
  enum Status { option allow_alias = true; UNKNOWN = 0; PAID = 1; REFUNDED = 0x2; BROKEN = -1; }
}
message RefundRequest { int64 order_id = 1; common.Money amount = 2; string reason = 3; }
message RefundReply { string refund_id = 1; Order.Status status = 2; }

/** Payments and
 * their way back. */
service Orders {
  // Gives the money back.
  rpc Refund(RefundRequest) returns (RefundReply) { option (google.api.http) = { post: "/x" body: "*" }; }
  rpc Watch (RefundRequest) returns (stream Order);
  rpc Upload(stream .shop.v1.Order.Line) returns (google.protobuf.Timestamp);
}
"#;

const MONEY: &str = r#"syntax = "proto2"; package common;
message Money {
  required string currency = 1; optional double amount = 2 [default = 1.5];
  extensions 100 to max;
  optional group Extra = 3 { optional int32 depth = 1; }
}
extend Money { optional string note = 100; }"#;

fn shop() -> Schema {
    proto::read("shop.proto", SHOP, &mut |name| {
        (name == "money.proto").then(|| MONEY.to_string())
    })
    .unwrap()
}

fn as_text(schema: &Schema, name: &str, bytes: &[u8]) -> String {
    show(bytes, Types::of(schema, name)).unwrap()
}

fn as_bytes(schema: &Schema, name: &str, text: &str) -> Vec<u8> {
    parse(text, Types::of(schema, name), &[]).unwrap()
}

#[test]
fn proto_files_are_read() {
    let schema = shop();
    assert_eq!(schema.missing.iter().collect::<Vec<_>>(), ["gone.proto"]);
    let names = proto::numbers(&schema, "shop.v1.Order");
    assert_eq!(names.len(), 16, "all but the one of an unknown type");
    let order = &schema.messages["shop.v1.Order"].fields;
    assert_eq!(order[&3].kind, Kind::Message("shop.v1.Order.Line".into()));
    assert!(order[&3].is_repeated);
    assert_eq!(
        order[&6].kind,
        Kind::Message("shop.v1.Order.StockLeftEntry".into())
    );
    assert_eq!(order[&8].choice.as_deref(), Some("payment"));
    assert_eq!(
        proto::numbers(&schema, "common.Money")[&100],
        "[common.note]"
    );
    let refund = &schema.methods["/shop.v1.Orders/Refund"];
    assert_eq!(refund.input, "shop.v1.RefundRequest");
    assert_eq!(refund.comment, "Gives the money back.");
    let watch = &schema.methods["/shop.v1.Orders/Watch"];
    assert_eq!((watch.sends_many, watch.gets_many), (false, true));
    let upload = &schema.methods["/shop.v1.Orders/Upload"];
    assert_eq!(upload.input, "shop.v1.Order.Line");
    assert_eq!(upload.output, "google.protobuf.Timestamp");

    for (text, problem) in [
        ("message A {", "line 1: expected a field"),
        (
            "message A {\n int32 a = 0; }",
            "line 2: a field has an impossible number",
        ),
        ("message A {\n int32 a 1; }", "line 2: expected “=”"),
        ("\n\nhello", "line 3: “hello” is not known here"),
        ("option a = {", "something is not closed"),
    ] {
        let error = proto::read("a.proto", text, &mut |_| None).unwrap_err();
        assert!(error.contains(problem), "{error}");
    }
    assert!(proto::looks_like_one(SHOP));
    assert!(!proto::looks_like_one("syntax error = 1"));
}

const ORDER: &str = r#"id: 1042
customer: "Ada \"the first\" \\ Ünal\n"
lines {
  product: "ring"
  count: 2
}
lines {}
status: REFUNDED
created {  # 2026-12-27T14:32:07.25Z
  seconds: 1798381927
  nanos: 250000000
}
stock_left {
  key: "ring"
  value: -7
}
cash {
  currency: "EUR"
  amount: 129.95
  extra {
    depth: 3
  }
  [common.note]: "x"
}
deltas: [-1, 2, -300]
signature: "\x00\xff"
tags: "a"
tags: "b"
weight: -0.0
sizes: [1.5, inf]
is_gift: false
token: 18446744073709551615
"#;

#[test]
fn messages_become_text_and_bytes_again() {
    let schema = shop();
    let bytes = as_bytes(&schema, "shop.v1.Order", ORDER);
    assert_eq!(as_text(&schema, "shop.v1.Order", &bytes), ORDER);

    // Without a schema, the same bytes come out as well.
    let older = "deltas: -1\ndeltas: 2\n".to_string();
    let lone = proto::read(
        "a.proto",
        "message A { repeated sint32 deltas = 1; repeated int32 own = 2 [packed = true]; }",
        &mut |_| None,
    );
    let lone = lone.unwrap();
    let loose = as_bytes(&lone, "A", "deltas: [-1, 2]\nown: [3, 4]");
    assert_eq!(loose, [8, 1, 8, 4, 0x12, 2, 3, 4]);
    assert_eq!(as_text(&lone, "A", &loose), older + "own: [3, 4]\n");
    // It stays packed if it was so before.
    let old = [0x0a, 3, 1, 0x84, 0];
    let types = Types::of(&lone, "A");
    assert_eq!(parse("deltas: [-1, 2]", types, &old).unwrap(), old);
    assert_eq!(
        parse("deltas: [-1, 3]", types, &old).unwrap(),
        [0x0a, 2, 1, 6]
    );

    let plain = show(&bytes, None).unwrap();
    assert!(plain.starts_with("1: 1042\n2: \"Ada"), "{plain}");
    assert!(
        plain.contains("\n3 {\n  1: \"ring\"\n  2: 2\n}\n"),
        "{plain}"
    );
    assert!(plain.contains("2 double: 129.95\n"), "{plain}");
    assert!(plain.contains("3 group {\n    1: 3\n  }"), "{plain}");
    assert_eq!(parse(&plain, None, &[]).unwrap(), bytes);

    let example = schema.example("shop.v1.Order");
    let again = as_bytes(&schema, "shop.v1.Order", &example);
    let again = as_text(&schema, "shop.v1.Order", &again);
    assert_eq!(
        again.replace("  # 1970-01-01T00:00:01.000000001Z", ""),
        example
    );
    assert!(example.contains("status: PAID"), "{example}");
    assert!(!example.contains("cash"), "only one choice: {example}");
}

#[test]
fn what_was_not_touched_keeps_its_bytes() {
    let schema = shop();
    // Unusual ways to write numbers, an unknown field, a value of the wrong
    // type, and a field that comes twice.
    let mut bytes = vec![0x08, 0x92, 0x88, 0x80, 0x00, 0x12, 0x83, 0x00];
    bytes.extend(b"Ada\x1a\x09\x0a\x81\x80\x00x\x10\x82\x80\x00\x20\x05");
    bytes.extend([0xfa, 0x3e, 0x01, 7, 0x12, 1, b'B', 0x55, 1, 2, 3, 4]);
    let name = "shop.v1.Order";
    let text = as_text(&schema, name, &bytes);
    assert_eq!(
        text,
        "id: 1042\ncustomer: \"Ada\"\nlines {\n  product: \"x\"\n  count: 2\n}\nstatus: 5\n\
         1007: \"\\x07\"\ncustomer: \"B\"\n10 fixed32: 67305985\n"
    );
    let types = Types::of(&schema, name);
    assert_eq!(parse(&text, types, &bytes).unwrap(), bytes);
    let changed = |old: &str, new: &str| {
        assert_eq!(text.matches(old).count(), 1);
        parse(&text.replace(old, new), types, &bytes).unwrap()
    };
    let at = |part: &[u8]| {
        bytes
            .windows(part.len())
            .position(|own| own == part)
            .unwrap()
    };
    // Only the count within the line, and the length around it.
    let new = changed("count: 2", "count: 3");
    let start = at(&[0x1a, 0x09]);
    assert_eq!(new[..start], bytes[..start]);
    assert_eq!(new[start..start + 9], *b"\x1a\x07\x0a\x81\x80\x00x\x10\x03");
    assert_eq!(new[start + 9..], bytes[start + 11..]);
    let new = changed("customer: \"Ada\"\n", "");
    assert_eq!(new, [&bytes[..5], &bytes[11..]].concat());
    let new = changed("customer: \"B\"", "customer: \"C\"");
    assert_eq!(
        new,
        bytes
            .iter()
            .map(|b| if *b == b'B' { b'C' } else { *b })
            .collect::<Vec<_>>()
    );
}

#[test]
fn mistakes_are_explained() {
    let schema = shop();
    for (text, problem) in [
        (
            "id: 1\ncustomr: \"x\"",
            "Line 2: this message has no field “customr”",
        ),
        (
            "customer: Ada",
            "Line 1: “customer” is a text, so it needs quotes",
        ),
        (
            "customer: \"Ada",
            "Line 1: the end of a text in quotes is missing",
        ),
        (
            "id: 99999999999999999999",
            "Line 1: “99999999999999999999” is too large",
        ),
        (
            "lines {\n  count: -1\n}",
            "Line 2: “-1” is too large or too small",
        ),
        ("lines {\n  count: 1", "Line 2: “}” is missing"),
        ("lines: 5", "Line 1: “lines” is a message"),
        (
            "status: PAYED",
            "Line 1: “PAYED” is not one of UNKNOWN, PAID",
        ),
        ("id: [1, 2]", "Line 1: “id” has only one value"),
        ("id 5", "expected “:” or “{”"),
        ("0: 5", "Line 1: “0” is no number of a field"),
        (
            "7: 1.5",
            "Line 1: “1.5” is a decimal number, which needs “double”",
        ),
        ("}", "Line 1: expected a field"),
    ] {
        let error = parse(text, Types::of(&schema, "shop.v1.Order"), &[]).unwrap_err();
        assert!(error.contains(problem), "{text}: {error}");
    }
    let error = parse("id: 1", None, &[]).unwrap_err();
    assert!(error.contains("without a schema only numbers"), "{error}");
}

#[test]
fn fields_without_names_can_be_read_in_other_ways() {
    let text = "1: 5\n2 {\n  3: 1\n}\n4 double: 1.5\n5: \"ab\"\n";
    let ways = |line| {
        let own = other_ways(text, line).unwrap();
        own.ways
            .into_iter()
            .map(|(way, text)| (way.title(), text))
            .collect::<Vec<_>>()
    };
    assert_eq!(ways(1)[1].1, text.replace("1: 5", "1 sint: -3"));
    assert_eq!(ways(3)[2].1, text.replace("3: 1\n", "3 bool: true\n"));
    assert_eq!(
        ways(5)[1].1,
        text.replace("4 double: 1.5", "4 fixed64: 4609434218613702656")
    );
    let whole = ways(2);
    assert_eq!(
        whole[0],
        (
            "Text or bytes",
            text.replace("2 {\n  3: 1\n}", "2: \"\\x18\\x01\"")
        )
    );
    assert_eq!(
        ways(6)[1].1,
        text.replace("5: \"ab\"", "5 packed: [97, 98]")
    );
    let bytes = parse(text, None, &[]).unwrap();
    for (_, other) in (1..=6).filter(|line| *line != 4).flat_map(ways) {
        assert_eq!(parse(&other, None, &[]).unwrap(), bytes, "{other}");
    }
    assert!(other_ways("id: 5", 1).is_none());
}

fn head(kind: &str) -> String {
    format!("POST /shop.v1.Orders/Refund HTTP/2\r\nHost: a.test\r\ncontent-type: {kind}\r\ngrpc-encoding: gzip")
}

#[test]
fn every_way_to_send_messages_is_known() {
    let schema = shop();
    let name = "shop.v1.RefundRequest";
    let first = as_bytes(&schema, name, "order_id: 1");
    let second = as_bytes(&schema, name, "order_id: 2 reason: 'late'");
    let mut packed = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
    packed.write_all(&second).unwrap();
    let mut body = frame(&first);
    let mut other = frame(&packed.finish().unwrap());
    other[0] = PACKED;
    body.extend(other);
    let path = "/shop.v1.Orders/Refund";

    let plain = readable(path, true, &head("application/grpc+proto"), &body).unwrap();
    assert_eq!(
        plain,
        "# Message 1 of 2\n1: 1\n\n# Message 2 of 2\n1: 2\n3: \"late\""
    );
    set_schemas(vec![Arc::new(schema.clone())]);
    let read = |kind: &str, body: &[u8]| readable(path, true, &head(kind), body);
    let named = "# Message 1 of 2\norder_id: 1\n\n# Message 2 of 2\norder_id: 2\nreason: \"late\"";
    assert_eq!(read("application/grpc", &body).unwrap(), named);
    assert_eq!(read("application/connect+proto", &body).unwrap(), named);
    assert_eq!(
        read("application/x-protobuf; a=b", &first).unwrap(),
        "order_id: 1\n"
    );
    let mut cut = body.clone();
    cut.extend([0, 0, 0, 0, 9, 1]);
    let text = read("application/grpc", &cut).unwrap();
    assert!(
        text.ends_with("\n\n# 6 bytes of a message that is not complete"),
        "{text}"
    );

    // Parts of a stream for browsers, each as Base64 of its own.
    let mut end = frame(b"grpc-status: 7\r\ngrpc-message: not%20yours\r\n");
    end[0] = IS_STATUS;
    let web = [&body[..], &end].map(|part| BASE64.encode(part)).concat();
    let text = read("application/grpc-web-text", web.as_bytes()).unwrap();
    assert!(text.starts_with(named), "{text}");
    assert!(
        text.ends_with("# The end\ngrpc-status: 7\r\ngrpc-message: not%20yours"),
        "{text}"
    );
    let answer = "HTTP/2 200\r\ncontent-type: application/grpc-web-text+proto";
    let own = status(answer, web.as_bytes()).unwrap();
    assert_eq!(
        (own.name().as_str(), own.message.as_str()),
        ("PERMISSION_DENIED", "not yours")
    );
    assert_eq!(own.outcome(), Outcome::Refused);
    let trailers = "HTTP/2 200\r\ncontent-type: application/grpc\r\ngrpc-status: 0";
    assert!(status(trailers, &body).unwrap().is_ok());
    assert_eq!(status("HTTP/2 200\r\ngrpc-status: 7", &[]), None);

    // One message is changed, the other one stays, compressed or not.
    for kind in ["application/grpc", "application/grpc-web-text"] {
        let message = Request {
            head: head(kind),
            body: match kind.ends_with("text") {
                true => BASE64.encode(&body).into_bytes(),
                false => body.clone(),
            },
        };
        let editable = editable(path, true, &message.head, &message.body).unwrap();
        assert_eq!(editable.name.as_deref(), Some(name));
        let text = editable.messages[1].clone().unwrap();
        assert_eq!(
            change(path, true, &message, 1, &text).unwrap(),
            message.body
        );
        let new = change(path, true, &message, 1, &text.replace('2', "3")).unwrap();
        let text = read(kind, &new).unwrap();
        assert_eq!(text, named.replace("order_id: 2", "order_id: 3"));
        assert!(change(path, true, &message, 1, "order: 2").is_err());
    }
    assert!(read("application/grpc", &[]).is_none());
    assert!(read("text/plain", &body).is_none());
}

#[test]
fn strange_bytes_do_no_harm() {
    let mut seed = 7_u64;
    let mut random = || {
        // The generator of Knuth.
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        seed >> 33
    };
    let schema = shop();
    let started = std::time::Instant::now();
    let good = as_bytes(&schema, "shop.v1.Order", ORDER);
    for round in 0..8_000 {
        let mut bytes = good.clone();
        for _ in 0..1 + round % 5 {
            let at = random() as usize % bytes.len();
            bytes[at] = random() as u8;
        }
        if round % 3 == 0 {
            bytes.truncate(random() as usize % bytes.len());
        }
        for types in [None, Types::of(&schema, "shop.v1.Order")] {
            if let Some(text) = show(&bytes, types) {
                let again = parse(&text, types, &bytes);
                assert_eq!(again.as_ref(), Ok(&bytes), "{text}");
                // Also without the old bytes it means the same.
                let new = parse(&text, types, &[]).unwrap();
                assert_eq!(show(&new, types).unwrap(), text);
            }
        }
        let _ = Schema::from_descriptors(&bytes);
    }
    // Deep, wide and very compressed ones.
    let mut deep = vec![];
    while deep.len() < 100_000 {
        let mut out = vec![];
        wire::put_bytes(&mut out, 1, &deep);
        deep = out;
        if deep.len() < 1000 {
            continue;
        }
        break;
    }
    let groups = [0x0b].repeat(1 << 20);
    let wide = [0x08, 1].repeat(1 << 20);
    let mut bomb = flate2::write::GzEncoder::new(vec![], flate2::Compression::best());
    bomb.write_all(&vec![0; 64 << 20]).unwrap();
    let mut bomb = frame(&bomb.finish().unwrap());
    bomb[0] = PACKED;
    let bombs = bomb.repeat(50);
    for body in [frame(&deep), frame(&groups), frame(&wide), bombs] {
        readable("/a/b", true, &head("application/grpc"), &body).unwrap();
    }
    println!("{:?}", started.elapsed());
    assert!(started.elapsed().as_secs() < 25);
}

/// Reads files with the official compiler and with this one. `PROTOS` is a
/// folder of them, and `protoc` has to be installed.
#[test]
#[ignore]
fn official_compiler_agrees() {
    use std::process::{Command, Stdio};
    let folder = std::env::var("PROTOS").expect("PROTOS is a folder with files");
    let folder = std::path::Path::new(&folder);
    let mut files = vec![];
    let mut folders = vec![folder.to_path_buf()];
    while let Some(own) = folders.pop() {
        for entry in std::fs::read_dir(own).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|end| end == "proto") {
                files.push(path);
            }
        }
    }
    assert!(!files.is_empty());
    let run = |arguments: &[&str], input: &[u8]| {
        let mut child = Command::new("protoc")
            .arg("-I")
            .arg(folder)
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let output = child.wait_with_output().unwrap();
        let error = String::from_utf8_lossy(&output.stderr).into_owned();
        output
            .status
            .success()
            .then_some(output.stdout)
            .ok_or(error)
    };
    let mut count = 0;
    for file in &files {
        let name = file.to_str().unwrap();
        let set = match run(&["--include_imports", "-o/dev/stdout", name], &[]) {
            Ok(set) => set,
            Err(error) => {
                println!("not compiled: {}", error.lines().next().unwrap_or_default());
                continue;
            }
        };
        let theirs = Schema::from_descriptors(&set).unwrap();
        let ours = proto::open(file, &std::fs::read_to_string(file).unwrap()).unwrap();
        for (name, message) in &ours.messages {
            // Built-in types are always there, even if nobody needs them.
            if let Some(other) = theirs.messages.get(name) {
                assert_eq!(message, other, "{name} in {file:?}");
            }
        }
        let has_all = theirs
            .messages
            .keys()
            .all(|name| ours.messages.contains_key(name));
        assert!(has_all, "{file:?}");
        for (name, values) in &theirs.enums {
            assert_eq!(ours.enums.get(name), Some(values), "{name} in {file:?}");
        }
        let calls = |schema: &Schema| {
            let calls = schema.methods.iter().map(|(path, own)| {
                let types = (own.input.clone(), own.output.clone());
                (path.clone(), types, own.sends_many, own.gets_many)
            });
            calls.collect::<Vec<_>>()
        };
        assert_eq!(calls(&ours), calls(&theirs), "{file:?}");

        // The official text form is read here, and our bytes there.
        for message in theirs.messages.keys().take(40) {
            let example = ours.example(message);
            let bytes = as_bytes(&ours, message, &example);
            let word = format!("--encode={message}");
            match run(&[&word, name], example.as_bytes()) {
                Ok(official) => assert_eq!(bytes, official, "{message}\n{example}"),
                // Entries of maps are no types that it takes.
                Err(error) => println!("{message}: {}", error.lines().next().unwrap_or("")),
            }
            let word = format!("--decode={message}");
            if let Ok(text) = run(&[&word, name], &bytes) {
                let text = String::from_utf8(text).unwrap();
                // It has the fields in the order of the file.
                let again = run(&[&word, name], &as_bytes(&ours, message, &text)).unwrap();
                assert_eq!(String::from_utf8(again).unwrap(), text, "{message}");
                count += 1;
            }
        }
    }
    println!("{count} messages in {} files", files.len());
    assert!(count > 0);
}

/// Talks to a real server with the shop of the tests, which `SITE` names.
#[test]
#[ignore]
fn real_server_understands() {
    use crate::models::Target;
    use crate::net::Client;
    let site = std::env::var("SITE").expect("SITE is the address of a server");
    let target = Target::from_url(&site).unwrap();
    let client = Client::new(std::time::Duration::from_secs(10));
    let head = |method: &str| {
        format!(
            "POST /shop.v1.Orders/{method} HTTP/2\r\nHost: {}\r\nContent-Type: application/grpc\r\n\
             TE: trailers\r\ngrpc-accept-encoding: gzip",
            target.authority()
        )
    };
    let send = |request: Request| client.send(&target, &request);
    let schema = reflection::ask(&head("Refund"), send).unwrap();
    assert!(schema.missing.is_empty(), "{:?}", schema.missing);
    set_schemas(vec![Arc::new(schema.clone())]);
    let ask = |method: &str, message: &str| {
        let path = format!("/shop.v1.Orders/{method}");
        let body = body_of(&schema, schema.type_of(&path, true).unwrap(), message).unwrap();
        let answer = send(Request {
            head: head(method),
            body,
        })
        .unwrap();
        let text = readable(&path, false, &answer.head, &answer.body).unwrap_or_default();
        println!("── {method}\n{}\n\n{text}", answer.head);
        (status(&answer.head, &answer.body).unwrap(), text)
    };
    // The server writes what it understood into the customer.
    let refund = "order_id: -7 amount { currency: \"€\" amount: 1e-3 } reason: \"a\\n\\\"b\\\"\"";
    let (own, text) = ask("Refund", refund);
    assert!(own.is_ok(), "{own:?}");
    assert!(
        text.contains(r#"customer: "-7|€|0.001|a\n\"b\"""#),
        "{text}"
    );
    assert!(text.contains("status: STATUS_REFUNDED"), "{text}");
    let (own, text) = ask("Watch", "id: 3");
    assert!(own.is_ok() && text.contains("# Message 3 of 3"), "{text}");
    let (own, _) = ask("GetInvoice", "id: 3");
    assert_eq!((own.code, own.message.as_str()), (7, "not yours: ö"));
}
