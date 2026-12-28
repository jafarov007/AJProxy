//! The part of the test site for scans: pages with a problem, and next to
//! each one pages that look nearly the same and have none.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::site::{answer, Answer};
use crate::net::message::{header, Request};

/// Every page with a problem, and the only value that leads to it.
pub const OPEN: [(&str, &str); 19] = [
    ("GET /holes/search?q=shoes&page=2", "Reflection q"),
    ("GET /holes/field?q=shoes", "Reflection q"),
    ("GET /holes/script?q=shoes", "Reflection q"),
    ("GET /holes/go?to=/account&lang=en", "Redirect to"),
    ("GET /holes/go-slashes?to=/account", "Redirect to"),
    ("GET /holes/go-page?to=/account", "Redirect to"),
    ("GET /holes/order?id=1042&page=2", "Database id"),
    ("GET /holes/orders/1042", "Database after orders"),
    (
        "POST /holes/note {\"note\":{\"text\":\"hi\",\"stars\":5}}",
        "Database text",
    ),
    ("POST /holes/note text=hi&stars=5", "Database text"),
    ("GET /holes/number?id=7", "Database id"),
    ("GET /holes/stock?id=7&page=2", "Condition id"),
    ("GET /holes/brand?name=acme", "Condition name"),
    (
        "POST /holes/brand {\"name\":\"acme\",\"page\":2}",
        "Condition name",
    ),
    ("GET /holes/manual?name=boots.txt&page=2", "File name"),
    ("GET /holes/manual-start?name=boots.txt", "File name"),
    ("GET /holes/manual-windows?name=boots.txt", "File name"),
    ("GET /holes/greet?who=Ann&page=2", "Template who"),
    ("GET /holes/greet-dollar?who=Ann", "Template who"),
];

/// Pages without a problem.
pub const SAFE: [&str; 26] = [
    "GET /holes/search-safe?q=shoes&page=2",
    "GET /holes/field-safe?q=shoes",
    "GET /holes/script-safe?q=shoes",
    "GET /holes/data?q=shoes",
    "GET /holes/clean?q=shoes",
    "GET /holes/go-safe?to=/account&lang=en",
    "GET /holes/go-login?to=/account",
    "GET /holes/go-link?to=/account",
    "GET /holes/order-safe?id=1042",
    "GET /holes/order-error?id=1042",
    "GET /holes/order-help?id=1042",
    "GET /holes/order-flaky?id=1042",
    "GET /holes/orders-safe/1042",
    "GET /holes/manual-safe?name=boots.txt",
    "GET /holes/manual-strict?name=boots.txt",
    "GET /holes/manual-help?name=boots.txt",
    "GET /holes/manual-always?name=boots.txt",
    "GET /holes/greet-safe?who=Ann",
    "GET /holes/greet-clean?who=Ann",
    "GET /holes/stock-safe?id=7&page=2",
    "GET /holes/stock-strict?id=7",
    "GET /holes/brand-safe?name=acme",
    "GET /holes/brand-guard?name=acme",
    "GET /holes/brand-ads?name=acme",
    "GET /holes/brand-turns?name=acme",
    "POST /holes/note-safe {\"note\":{\"text\":\"hi\",\"stars\":5}}",
];

/// A request of the lists above.
pub fn request(line: &str, host: &str) -> String {
    let (line, body) = line.split_at(
        line.find(" {")
            .or(line.find(" text="))
            .unwrap_or(line.len()),
    );
    let body = body.trim();
    let kind = match body.starts_with('{') {
        true => "application/json",
        false => "application/x-www-form-urlencoded",
    };
    let more = match body {
        "" => String::new(),
        body => format!("Content-Type: {kind}\r\nContent-Length: {}\r\n", body.len()),
    };
    format!("{line} HTTP/1.1\r\nHost: {host}\r\n{more}\r\n{body}")
}

fn add(values: &mut BTreeMap<String, String>, name: &str, value: &serde_json::Value) {
    match value {
        serde_json::Value::Object(own) => own.iter().for_each(|(k, v)| add(values, k, v)),
        serde_json::Value::String(text) => drop(values.insert(name.into(), text.clone())),
        other => drop(values.insert(name.into(), other.to_string())),
    }
}

fn values(request: &Request) -> BTreeMap<String, String> {
    let query = request
        .target()
        .split_once('?')
        .map_or("", |(_, query)| query);
    let form = url::form_urlencoded::parse(query.as_bytes());
    let mut values: BTreeMap<String, String> = form.into_owned().collect();
    let kind = header(&request.head, "content-type").unwrap_or_default();
    if kind.contains("json") {
        if let Ok(body) = serde_json::from_slice(&request.body) {
            add(&mut values, "", &body);
        }
    } else {
        values.extend(url::form_urlencoded::parse(&request.body).into_owned());
    }
    values
}

fn json(text: &str) -> Answer {
    answer("application/json", text)
}

fn escaped(text: &str) -> String {
    let text = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    text.replace('"', "&quot;").replace('\'', "&#39;")
}

fn page(text: String) -> Answer {
    answer(
        "text/html; charset=utf-8",
        format!("<!DOCTYPE html><title>Shop</title>\n<p>Don't panic, 1 < 2</p>\n{text}\n"),
    )
}

/// What a database says if the value is put between two quotes.
fn ask_database(value: &str) -> Answer {
    match value.matches('\'').count() % 2 {
        0 => json("{\"found\":1}"),
        _ => page(format!(
            "<pre>You have an error in your SQL syntax near '{}'</pre>",
            escaped(value)
        ))
        .status("500 Internal Server Error"),
    }
}

/// Whether a query still finds something, if the value is put into it as it is.
/// Mistakes are not shown.
fn finds(value: &str, is_text: bool) -> bool {
    use regex::Regex;
    use std::sync::OnceLock;
    static WAYS: OnceLock<[Regex; 2]> = OnceLock::new();
    let [text, number] = WAYS.get_or_init(|| {
        [r"^\w+' AND '(\d+)' LIKE '(\d+)$", r"^\d+ AND (\d+)=(\d+)$"]
            .map(|way| Regex::new(way).expect("a pattern"))
    });
    match if is_text { text } else { number }.captures(value) {
        Some(own) => own[1] == own[2],
        None if is_text => !value.contains('\''),
        None => value.bytes().all(|b| b.is_ascii_digit()),
    }
}

const SYSTEM: &str =
    "PRETTY_NAME=\"Debian GNU/Linux 12\"\nID=debian\nHOME_URL=\"https://a.test\"\n";
const FONTS: &str = "; for 16-bit app support\n[fonts]\n[extensions]\n";

/// What is at the end of a way that starts in the folder with the manuals.
fn manual(way: &str) -> Answer {
    let mut folders = vec!["srv", "shop", "manuals"];
    for part in way.split(['/', '\\']) {
        match part {
            ".." => drop(folders.pop()),
            "." | "" => {}
            part => folders.push(part),
        }
    }
    match folders.join("/").as_str() {
        "etc/os-release" => answer("text/plain", SYSTEM),
        "windows/win.ini" => answer("text/plain", FONTS),
        "srv/shop/manuals/boots.txt" => answer("text/plain", "Keep them dry."),
        _ => page(format!("<p>There is no file {}</p>", escaped(way))).status("404 Not Found"),
    }
}

/// Calculates like a template, for sums that start and end like this.
fn calculated(text: &str, start: &str, end: &str) -> String {
    let mut parts = text.split(start);
    let mut all = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let sum = part.split_once(end).and_then(|(sum, rest)| {
            let (a, b) = sum.split_once('*')?;
            let product = a.trim().parse::<u32>().ok()? * b.trim().parse::<u32>().ok()?;
            Some(format!("{product}{rest}"))
        });
        all += &sum.unwrap_or_else(|| format!("{start}{part}"));
    }
    all
}

fn products(value: &str, is_found: bool, more: &str) -> Answer {
    let list = match is_found {
        true => "<li>Red boots</li>\n<li>Blue boots</li>",
        false => "<li>Nothing found</li>",
    };
    page(format!(
        "<p>You asked for {}</p>\n{list}\n{more}",
        escaped(value)
    ))
}

/// Counts the requests for each page.
fn turn(count: &AtomicUsize) -> usize {
    count.fetch_add(1, Ordering::SeqCst)
}

fn go(to: &str) -> Answer {
    answer("text/plain", "")
        .status("302 Found")
        .header("Location", to.replace(['\r', '\n'], ""))
}

pub fn respond(request: &Request, parts: &[&str]) -> Answer {
    let values = values(request);
    let value = |name: &str| values.get(name).cloned().unwrap_or_default();
    let (q, to, id) = (value("q"), value("to"), value("id"));
    match parts {
        ["search"] => page(format!("<p>Results for {q}</p>")),
        ["search-safe"] => page(format!("<p>Results for {}</p>", escaped(&q))),
        ["field"] => page(format!(
            "<input name=q value=\"{}\">",
            q.replace('<', "&lt;")
        )),
        ["field-safe"] => page(format!("<input name=q value=\"{}\">", escaped(&q))),
        ["script"] => page(format!(
            "<script>\nvar q = '{}';\n</script>",
            q.replace('<', "\\x3c")
        )),
        ["script-safe"] => {
            let q = serde_json::Value::from(q)
                .to_string()
                .replace('<', "\\u003c");
            page(format!("<script>\nvar q = {q};\n</script>"))
        }
        // Browsers show this as text.
        ["data"] => json(&serde_json::json!({ "q": q }).to_string()),
        ["clean"] => {
            let q: String = q.chars().filter(|c| c.is_alphanumeric()).collect();
            page(format!("<p>Results for {q}</p>"))
        }
        ["go"] => go(&to),
        // It knows that addresses start with a scheme, and nothing else.
        ["go-slashes"] if to.starts_with('/') => go(&to),
        ["go-page"] => page(format!(
            "<meta http-equiv=\"refresh\" content=\"0; url={}\">",
            escaped(&to)
        )),
        ["go-safe"] if to.starts_with('/') && !to.starts_with("//") => go(&to),
        ["go-slashes" | "go-safe"] => go("/"),
        ["go-login"] => {
            let to: String = url::form_urlencoded::byte_serialize(to.as_bytes()).collect();
            go(&format!("/login?next={to}"))
        }
        // Somebody has to click it.
        ["go-link"] => page(format!("<a href=\"{}\">Go on</a>", escaped(&to))),
        ["order"] => ask_database(&id),
        ["orders", id] => {
            let id = percent_encoding::percent_decode_str(id).decode_utf8_lossy();
            ask_database(&id)
        }
        ["note"] => ask_database(&value("text")),
        // Any quote is wrong in a number.
        ["number"] if id.contains('\'') => ask_database("'"),
        ["order-error"] if id.parse::<u32>().is_err() => {
            page("<p>That is no order</p>".into()).status("400 Bad Request")
        }
        ["order-help"] => page(
            "<p>What does “ORA-00933” mean? And “You have an error in your SQL syntax”?</p>".into(),
        ),
        // An error that comes and goes, whatever was sent.
        ["order-flaky"] => {
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            match turn(&COUNT) {
                // This is the first request with a quote.
                5 => page("<pre>SQLSTATE[HY000]: too many connections</pre>".into()),
                _ => json("{\"found\":1}"),
            }
        }
        ["stock"] => products(&id, finds(&id, false), ""),
        ["brand"] => {
            let name = value("name");
            products(&name, finds(&name, true), "")
        }
        // It only reads the number at the start.
        ["stock-safe"] => products(&id, id.starts_with('7'), ""),
        ["stock-strict"] => products(&id, id == "7", ""),
        // Nothing has such a name.
        ["brand-safe"] => {
            let name = value("name");
            products(&name, name == "acme", "")
        }
        ["brand-guard"] if value("name").contains('\'') => {
            page("<p>That looks like an attack</p>".into()).status("403 Forbidden")
        }
        ["brand-guard"] => products("", true, ""),
        // These say something else each time, whatever was sent.
        ["brand-ads"] => {
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            let more = format!("<i>Visitor {}</i>", turn(&COUNT));
            products("", true, &more)
        }
        ["brand-turns"] => {
            static COUNT: AtomicUsize = AtomicUsize::new(0);
            products("", !matches!(turn(&COUNT) % 4, 2 | 3), "")
        }
        ["manual"] => match value("name") {
            name if name.contains("windows") => manual("none"),
            name => manual(&name),
        },
        // It only knows ways from the start.
        ["manual-start"] => match value("name") {
            name if name.contains("..") => manual("none"),
            name if name.starts_with('/') => manual(&format!("../../..{name}")),
            name => manual(&name),
        },
        ["manual-windows"] => match value("name") {
            name if name.contains("etc") => manual("none"),
            name => manual(&name),
        },
        ["manual-safe"] => manual(&value("name").replace("..", "").replace('/', "")),
        ["manual-strict"] if value("name") != "boots.txt" => {
            page("<p>Not allowed</p>".into()).status("400 Bad Request")
        }
        ["manual-strict"] => manual("boots.txt"),
        ["manual-help"] => page(format!("<pre>{SYSTEM}</pre>")),
        // Every way but the right one leads to it.
        ["manual-always"] if value("name") != "boots.txt" => page(format!("<pre>{SYSTEM}</pre>")),
        ["greet"] => page(format!(
            "<p>Hello {}</p>",
            escaped(&calculated(&value("who"), "{{", "}}"))
        )),
        ["greet-dollar"] => page(format!(
            "<p>Hello {}</p>",
            escaped(&calculated(&value("who"), "${", "}"))
        )),
        ["greet-safe"] => page(format!("<p>Hello {}</p>", escaped(&value("who")))),
        ["greet-clean"] => {
            let who = value("who").replace(|c: char| "{}$#<>%=".contains(c), "");
            page(format!("<p>Hello {}</p>", escaped(&who)))
        }
        ["busy"] => answer("text/plain", "slow down").status("429 Too Many Requests"),
        ["nap"] => answer("text/plain", "")
            .status("503 Service Unavailable")
            .header("Retry-After", "900"),
        _ => json("{\"found\":1}"),
    }
}
