//! What the scanner knows. Everything here only reads a captured message.

use regex::{Regex, RegexSet};
use std::sync::OnceLock;

use crate::graphql::Kind;
use crate::insight::template;
use crate::models::HttpEntry;
use crate::net::message::{header, headers};

/// Longer bodies are read up to here.
const MOST: usize = 4 << 20;

pub struct Check {
    pub id: &'static str,
    /// `high`, `medium`, `low` or `info`.
    pub severity: &'static str,
    pub title: &'static str,
    pub why: &'static str,
    pub fix: &'static str,
    pub cwe: u16,
    /// What to look for in the bodies of answers, for simple checks.
    pub pattern: &'static str,
    once: Once,
}

/// What makes two finds on a host the same one.
#[derive(Clone, Copy, PartialEq)]
enum Once {
    Value,
    /// Not looked for in scripts, which contain such texts themselves.
    Path,
}

/// Where a problem is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Side {
    Request,
    #[default]
    Response,
}

pub struct Found {
    pub check: &'static Check,
    pub side: Side,
    /// What exactly was found, empty if something is missing.
    pub detail: String,
    /// The text in the message that shows it.
    pub evidence: String,
    /// Two finds with the same one are the same on a host.
    pub key: String,
}

const fn check(
    id: &'static str,
    severity: &'static str,
    cwe: u16,
    title: &'static str,
    why: &'static str,
    fix: &'static str,
) -> Check {
    Check {
        id,
        severity,
        title,
        why,
        fix,
        cwe,
        pattern: "",
        once: Once::Value,
    }
}

const LEAK: &str = "Everybody who gets this answer can use the key as its owner, until it is revoked. Check first whether it is a real one and what it may do.";
const REVOKE: &str =
    "Revoke the key, make a new one, and keep it on the server instead of sending it to browsers.";

const fn secret(id: &'static str, title: &'static str, pattern: &'static str) -> Check {
    Check {
        pattern,
        ..check(id, "high", 522, title, LEAK, REVOKE)
    }
}

const fn in_page(once: Check, pattern: &'static str) -> Check {
    Check {
        pattern,
        once: Once::Path,
        ..once
    }
}

pub static CHECKS: &[Check] = &[
    // ── Secrets in answers ────────────────────────────────────────
    secret("aws-key", "AWS access key", r"\b((?:AKIA|ASIA)[0-9A-Z]{16})\b"),
    secret("github-token", "GitHub token", r"\b(gh[pousr]_[0-9A-Za-z]{36,}|github_pat_[0-9A-Za-z_]{60,})\b"),
    secret("gitlab-token", "GitLab token", r"\b(glpat-[0-9A-Za-z_-]{20,})"),
    secret("slack-token", "Slack token", r"\b(xox[abprs]-[0-9A-Za-z-]{10,})\b"),
    secret("stripe-key", "Stripe secret key", r"\b([sr]k_live_[0-9A-Za-z]{20,})\b"),
    secret("sendgrid-key", "SendGrid key", r"\b(SG\.[0-9A-Za-z_-]{22}\.[0-9A-Za-z_-]{43})"),
    secret("npm-token", "npm token", r"\b(npm_[0-9A-Za-z]{36})\b"),
    secret("ai-key", "Key of an AI service", r"\b(sk-(?:ant|proj)-[0-9A-Za-z_-]{20,})"),
    secret("private-key", "Private key", r"(-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----)"),
    Check {
        pattern: r#"\b((?:postgres(?:ql)?|mysql|mongodb(?:\+srv)?|rediss?|amqps?)://[^\s:/@"'<>]*:[^\s/@"'<>]+@[^\s"'<>]+)"#,
        ..check(
            "database-url",
            "high",
            522,
            "Address of a database with its password",
            "Whoever can reach the database can read and change everything in it with this address.",
            "Change the password, and keep the address on the server.",
        )
    },
    Check {
        pattern: r"\b(AIza[0-9A-Za-z_-]{35})",
        ..check(
            "google-key",
            "medium",
            522,
            "Google API key",
            "Keys for maps are meant to be public, but the same key may also open paid or private services.",
            "Limit the key in the Google Cloud console to the sites and services that need it.",
        )
    },
    // ── Error messages ────────────────────────────────────────────
    in_page(
        check(
            "sql-error",
            "medium",
            209,
            "Database error in the answer",
            "The error shows which database is behind the site. If a value that you sent caused it, the value may be part of the query, which is how SQL injection starts.",
            "Pass values to the database as parameters, and answer errors with a general text.",
        ),
        r#"(You have an error in your SQL syntax|\bORA-\d{5}\b|SQLSTATE\[\w+\]|PG::\w*Error|pg_query\(\)|sqlite3\.OperationalError|SQLITE_ERROR|Unclosed quotation mark after the character string|unterminated quoted string at or near|com\.mysql\.jdbc|org\.postgresql\.util\.PSQLException)"#,
    ),
    in_page(
        check(
            "stack-trace",
            "low",
            209,
            "Error message with program code",
            "Paths, function names and versions tell how the server is built, and where it fails.",
            "Turn off debug output in production, and write such errors only to the log of the server.",
        ),
        r#"(Traceback \(most recent call last\)|\bat [A-Za-z0-9_.$<>]+\([A-Za-z0-9_]+\.(?:java|kt|scala):\d+\)|\bat [^\n<]{1,200} in [^\n<]{1,200}\.cs:line \d+|\bat [^\n()<]{0,100}\(?(?:/|[A-Z]:\\|file://)[^\n()<]{1,200}\.[cm]?js:\d+:\d+\)?|(?:Fatal error|Parse error|Warning|Notice)(?:</b>)?: [^\n]{1,300} in (?:<b>)?[^\n<]{1,200}\.php(?:</b>)? on line|\.rb:\d+:in [`']|goroutine \d+ \[running\]|Werkzeug Debugger)"#,
    ),
    in_page(
        check(
            "directory-listing",
            "low",
            548,
            "List of the files in a folder",
            "Everybody can see and open all files of the folder, such as backups that nobody was meant to find.",
            "Turn off directory listings in the settings of the web server.",
        ),
        r"(<title>(?:Index of|Directory listing for) /[^<]*|\[To Parent Directory\])",
    ),
    Check {
        pattern: r"(?:^|[^\d.])((?:10\.\d{1,3}|192\.168|172\.(?:1[6-9]|2\d|3[01]))\.\d{1,3}\.\d{1,3})(?:[^\d.]|$)",
        ..check(
            "private-address",
            "info",
            200,
            "Address inside a private network",
            "It tells how the network behind the site is built, which helps once somebody can send requests from inside.",
            "Leave out internal addresses of what is sent to browsers.",
        )
    },
    in_page(
        check(
            "mixed-content",
            "medium",
            319,
            "Script over an unencrypted connection",
            "Somebody on the way can replace the script, and with it the whole page. Modern browsers refuse to load it.",
            "Load the script with https.",
        ),
        r#"(?i)(<script[^>]+src=["']?http://[^"'\s>]+)"#,
    ),
    Check {
        pattern: r"(?m)[#@] ?sourceMappingURL=([^\s*'\x22]{1,200}\.map)\b",
        ..check(
            "source-map",
            "info",
            540,
            "Script names its source map",
            "If the file is there, it contains the original source code with its comments and names.",
            "Do not publish source maps, or only for people who are logged in.",
        )
    },
    in_page(
        check(
            "api-description",
            "info",
            200,
            "Description of the API",
            "It lists every request that the API knows, also those that no page uses. Right-click it in History to open it as requests.",
            "Nothing, if it is meant to be public. Otherwise show it only to people who are logged in.",
        ),
        r#"(?m)("(?:openapi|swagger)"\s*:\s*"[23]\.[\d.]+"|^(?:openapi|swagger): *['"]?[23]\.[\d.]+)"#,
    ),
    in_page(
        check(
            "graphql-schema",
            "info",
            200,
            "GraphQL server tells its schema",
            "Everybody can ask it for everything that it can do, also what no page uses. Right-click it in History to open it as requests.",
            "Turn off introspection in production, unless the API is meant to be public.",
        ),
        r#"("__schema"\s*:\s*\{)"#,
    ),
    in_page(
        check(
            "graphql-suggestions",
            "info",
            200,
            "GraphQL server helps to guess its schema",
            "Its errors suggest names that are close to a wrong one. That way the schema can be found out even if introspection is off.",
            "Turn off suggestions in production.",
        ),
        r#"(Cannot query field [^{}]{1,300}?Did you mean)"#,
    ),
    check(
        "graphql-csrf",
        "medium",
        352,
        "GraphQL change that other sites may trigger",
        "The server took a mutation in a form that every website can send without asking, together with the cookies of the visitor. Unless the cookies are SameSite, another site can do this in the name of its visitors.",
        "Take mutations only by POST with the type application/json, or ask for a header of your own.",
    ),
    // ── Cookies ───────────────────────────────────────────────────
    check(
        "cookie-httponly",
        "low",
        1004,
        "Cookie without HttpOnly",
        "Scripts can read the cookie. If it is the login, one injected script is enough to steal it.",
        "Add HttpOnly to cookies that no script needs.",
    ),
    check(
        "cookie-secure",
        "low",
        614,
        "Cookie without Secure",
        "The browser also sends the cookie over unencrypted connections, where others can read it.",
        "Add Secure to the cookie.",
    ),
    check(
        "cookie-samesite",
        "info",
        1275,
        "Cookie without SameSite",
        "Whether other sites can send requests with this cookie depends on the browser.",
        "Add SameSite=Lax, or SameSite=Strict if links from outside do not need the login.",
    ),
    // ── Headers ───────────────────────────────────────────────────
    check(
        "csp-missing",
        "low",
        693,
        "No Content-Security-Policy",
        "Nothing limits which scripts can run, so a script that somebody injects into the page has no second barrier.",
        "Send a Content-Security-Policy that names where scripts may come from.",
    ),
    check(
        "csp-weak",
        "low",
        693,
        "Weak Content-Security-Policy",
        "The policy allows scripts inside the page or from everywhere, so it does not stop injected scripts.",
        "Use nonces or hashes instead of 'unsafe-inline', and name the hosts that scripts come from.",
    ),
    check(
        "hsts-missing",
        "low",
        319,
        "No Strict-Transport-Security",
        "The first request of a visit may go over an unencrypted connection, where somebody on the way can answer it.",
        "Send Strict-Transport-Security: max-age=31536000 when all of the site works with https.",
    ),
    check(
        "framing",
        "low",
        1021,
        "Page can be framed",
        "Another site can show the page invisibly over its own and make people click on something they do not see.",
        "Send Content-Security-Policy: frame-ancestors 'self', or X-Frame-Options: DENY for old browsers.",
    ),
    check(
        "nosniff-missing",
        "info",
        693,
        "No X-Content-Type-Options",
        "Browsers may guess the type of a file, and treat an uploaded text as a script.",
        "Send X-Content-Type-Options: nosniff.",
    ),
    check(
        "server-version",
        "info",
        200,
        "Server names its version",
        "The version tells which known holes may be there. Look it up before you report it, the version alone is rarely a problem.",
        "Remove the version from the header, and keep the software up to date.",
    ),
    check(
        "cors-null",
        "medium",
        942,
        "Any page can read the answers",
        "The server trusts the origin null and accepts cookies with it. Every page can get this origin with a sandboxed frame, and read answers as the visitor.",
        "Do not allow the origin null. Allow only origins from a fixed list.",
    ),
    check(
        "cors-other",
        "info",
        942,
        "Another site may read the answers",
        "The server lets this other site read answers with the cookies of the visitor. That can be meant, or the server repeats every origin that it is sent. Try another Origin in Repeater.",
        "Allow only origins from a fixed list.",
    ),
    // ── Requests ──────────────────────────────────────────────────
    check(
        "secret-in-url",
        "medium",
        598,
        "Secret in the address",
        "Addresses end up in logs, in the history of the browser and in the Referer header, and the secret with them.",
        "Send it in a header or in the body.",
    ),
    check(
        "password-http",
        "high",
        319,
        "Password without encryption",
        "Everybody on the way between the browser and the server can read the password.",
        "Use https for the whole site.",
    ),
    check(
        "input-raw",
        "medium",
        79,
        "Input comes back without escaping",
        "The page contains a value of the request with its quotes or angle brackets unchanged. If a script gets through the same way, this is cross-site scripting.",
        "Escape values for the place where they are put into the page.",
    ),
    check(
        "input-back",
        "info",
        79,
        "Input comes back in the page",
        "The page contains a value of the request. It is a good place to test for cross-site scripting.",
        "Nothing, if the value is escaped for the place where it is put.",
    ),
    check(
        "open-redirect",
        "low",
        601,
        "Redirect goes where the request says",
        "If the server does not check the address, links to this site can lead people to any other one. Try another address in Repeater.",
        "Redirect only to own pages, or to addresses from a fixed list.",
    ),
];

pub fn by_id(id: &str) -> &'static Check {
    let found = CHECKS.iter().find(|check| check.id == id);
    found.unwrap_or_else(|| panic!("there is no check {id}"))
}

struct Patterns {
    /// All at once, as most messages contain none of them.
    set: RegexSet,
    each: Vec<(&'static Check, Regex)>,
}

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let checks: Vec<_> = CHECKS.iter().filter(|c| !c.pattern.is_empty()).collect();
        let compile = |check: &&'static Check| (*check, Regex::new(check.pattern).unwrap());
        Patterns {
            set: RegexSet::new(checks.iter().map(|c| c.pattern)).unwrap(),
            each: checks.iter().map(compile).collect(),
        }
    })
}

/// Cuts texts that are only there to be recognised.
fn short(text: &str) -> String {
    text.chars().take(300).collect()
}

struct Finder {
    found: Vec<Found>,
}

impl Finder {
    fn add(&mut self, id: &str, side: Side, key: &str, detail: String, evidence: &str) {
        self.found.push(Found {
            check: by_id(id),
            side,
            detail: short(&detail),
            evidence: short(evidence),
            key: short(key),
        });
    }

    fn answer(&mut self, id: &str, key: &str, detail: impl Into<String>, evidence: &str) {
        self.add(id, Side::Response, key, detail.into(), evidence);
    }
}

/// Everything that one message shows.
pub fn inspect(entry: &HttpEntry) -> Vec<Found> {
    let mut finder = Finder { found: vec![] };
    let head = &entry.response_headers;
    let kind = entry.content_type.to_lowercase();
    let is_html = kind.contains("html");
    let body = text_of(&entry.response_body, &kind);
    let sent = sent_values(entry);

    of_request(&mut finder, entry);
    of_graphql(&mut finder, entry);
    if entry.status_code == 0 {
        return finder.found;
    }
    of_cookies(&mut finder, entry);
    of_headers(&mut finder, head);
    of_cors(&mut finder, entry);
    of_redirect(&mut finder, entry, &sent);
    if is_html && entry.status_code == 200 {
        of_page(&mut finder, entry, &body);
    }
    if is_html {
        let path = template(&entry.path);
        for (name, value) in &sent {
            if value.len() < 5 || !value.contains(char::is_alphabetic) || !body.contains(value) {
                continue;
            }
            let is_raw = value.contains(['<', '>', '"']);
            let id = if is_raw { "input-raw" } else { "input-back" };
            finder.answer(id, &format!("{path} {name}"), name, value);
        }
    }
    let is_code = kind.contains("javascript") || kind.contains("css");
    of_body(&mut finder, entry, &body, is_code);
    finder.found
}

/// The start of a body, or nothing if it is not text.
fn text_of<'a>(body: &'a [u8], kind: &str) -> std::borrow::Cow<'a, str> {
    let is_media = ["image/", "video/", "audio/", "font/"]
        .iter()
        .any(|media| kind.starts_with(media) && !kind.contains("svg"));
    if is_media || body.iter().take(1024).any(|byte| *byte == 0) {
        return "".into();
    }
    String::from_utf8_lossy(&body[..body.len().min(MOST)])
}

/// Names and values of the address and of a form.
fn sent_values(entry: &HttpEntry) -> Vec<(String, String)> {
    let query = entry.path.split_once('?').map_or("", |(_, query)| query);
    let query = query.split('#').next().unwrap_or_default();
    let kind = header(&entry.request_headers, "content-type").unwrap_or_default();
    let is_form = kind.to_lowercase().contains("x-www-form-urlencoded");
    let form: &[u8] = if is_form { &entry.request_body } else { b"" };
    url::form_urlencoded::parse(query.as_bytes())
        .chain(url::form_urlencoded::parse(
            &form[..form.len().min(64 << 10)],
        ))
        .take(50)
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect()
}

fn of_request(finder: &mut Finder, entry: &HttpEntry) {
    const NAMES: [&str; 14] = [
        "password",
        "passwd",
        "pwd",
        "token",
        "access_token",
        "auth_token",
        "id_token",
        "api_key",
        "apikey",
        "secret",
        "client_secret",
        "session_id",
        "sessionid",
        "jwt",
    ];
    static PASSWORD: OnceLock<Regex> = OnceLock::new();

    let query = entry.path.split_once('?').map_or("", |(_, query)| query);
    for pair in query.split('#').next().unwrap_or_default().split('&') {
        let Some((name, value)) = pair.split_once('=') else {
            continue;
        };
        if value.len() >= 6 && NAMES.contains(&name.to_lowercase().as_str()) {
            let key = format!("{} {name}", template(&entry.path));
            finder.add("secret-in-url", Side::Request, &key, name.into(), pair);
        }
    }

    let host = entry.host.to_lowercase();
    let is_here = host.starts_with("localhost") || host.starts_with("127.") || host == "[::1]";
    if !entry.url.starts_with("http://") || is_here || entry.request_body.is_empty() {
        return;
    }
    let password = PASSWORD.get_or_init(|| {
        Regex::new(r#"(?i)(?:^|[&"'\s{,])((?:password|passwd|pwd)["']?\s*[=:])\s*["']?[^&"'\s]"#)
            .unwrap()
    });
    let body = text_of(&entry.request_body, "");
    if let Some(name) = password.captures(&body).and_then(|found| found.get(1)) {
        // The password itself is of no use in a report.
        let path = template(&entry.path);
        finder.add(
            "password-http",
            Side::Request,
            &path,
            path.clone(),
            name.as_str(),
        );
    }
}

/// Browsers ask the server before they send other types or own headers to
/// another site.
fn of_graphql(finder: &mut Finder, entry: &HttpEntry) {
    const SIMPLE: [&str; 3] = [
        "application/x-www-form-urlencoded",
        "multipart/form-data",
        "text/plain",
    ];

    let mut asked = entry.operations().iter();
    let Some(change) = asked.find(|own| own.kind == Some(Kind::Mutation)) else {
        return;
    };
    let head = &entry.request_headers;
    let kind = header(head, "content-type").unwrap_or_default();
    let kind = kind.split(';').next().unwrap_or_default().trim();
    let is_simple = entry.method == "GET"
        || entry.method == "POST"
            && (kind.is_empty()
                || SIMPLE
                    .iter()
                    .any(|simple| kind.eq_ignore_ascii_case(simple)));
    let has_own_header = headers(head).any(|(name, _)| {
        let name = name.to_lowercase();
        name.starts_with("x-") || name.starts_with("apollo-") || name == "authorization"
    });
    let has_token = contains_token(&entry.request_body);
    let went_well = entry.status_code == 200 && !entry.has_graphql_errors();
    if is_simple && !has_own_header && !has_token && went_well && header(head, "cookie").is_some() {
        let label = change.label();
        finder.add(
            "graphql-csrf",
            Side::Request,
            &label,
            label.clone(),
            &change.name,
        );
    }
}

/// Whether a body has a value that other sites cannot know.
fn contains_token(body: &[u8]) -> bool {
    let start = String::from_utf8_lossy(&body[..body.len().min(64 << 10)]).to_lowercase();
    ["csrf", "xsrf", "authenticity_token"]
        .iter()
        .any(|name| start.contains(name))
}

fn of_cookies(finder: &mut Finder, entry: &HttpEntry) {
    let is_https = entry.url.starts_with("https://");
    for (name, cookie) in headers(&entry.response_headers) {
        if !name.eq_ignore_ascii_case("set-cookie") {
            continue;
        }
        let mut parts = cookie.split(';').map(str::trim);
        let first = parts.next().unwrap_or_default();
        let (name, value) = first.split_once('=').unwrap_or((first, ""));
        let attributes: Vec<_> = parts.map(str::to_lowercase).collect();
        let has = |wanted: &str| {
            let name_of = |a: &String| a.split('=').next().unwrap_or_default().trim() == wanted;
            attributes.iter().any(name_of)
        };
        let is_removed = value.trim_matches('"').is_empty()
            || attributes.iter().any(|attribute| {
                attribute.starts_with("max-age=0")
                    || attribute.starts_with("max-age=-")
                    || (attribute.starts_with("expires=") && attribute.contains("1970"))
            });
        if is_removed {
            continue;
        }
        // Scripts have to read these to send them back.
        let lower = name.to_lowercase();
        let is_for_scripts = lower.contains("csrf") || lower.contains("xsrf");
        if !has("httponly") && !is_for_scripts {
            finder.answer("cookie-httponly", name, name, cookie);
        }
        if is_https && !has("secure") {
            finder.answer("cookie-secure", name, name, cookie);
        }
        if !has("samesite") {
            finder.answer("cookie-samesite", name, name, cookie);
        }
    }
}

fn of_headers(finder: &mut Finder, head: &str) {
    const NAMES: [&str; 5] = [
        "server",
        "x-powered-by",
        "x-aspnet-version",
        "x-aspnetmvc-version",
        "x-generator",
    ];
    for (name, value) in headers(head) {
        let bytes = value.as_bytes();
        // Such as `PHP/8` or `Drupal 10.1`.
        let has_version = bytes
            .windows(2)
            .any(|part| matches!(part[0], b'/' | b'.') && part[1].is_ascii_digit());
        if has_version && NAMES.contains(&name.to_lowercase().as_str()) {
            let detail = format!("{name}: {value}");
            finder.answer("server-version", &detail, detail.clone(), value);
        }
    }
}

fn of_cors(finder: &mut Finder, entry: &HttpEntry) {
    let head = &entry.response_headers;
    let Some(origin) = header(head, "access-control-allow-origin") else {
        return;
    };
    let with_cookies = header(head, "access-control-allow-credentials")
        .is_some_and(|value| value.eq_ignore_ascii_case("true"));
    if !with_cookies {
        return;
    }
    if origin == "null" {
        finder.answer("cors-null", "", "null", origin);
        return;
    }
    let host = url::Url::parse(origin).ok();
    let host = host.as_ref().and_then(url::Url::host_str);
    let own = entry.host.split(':').next().unwrap_or_default();
    if host.is_some_and(|host| site(host) != site(own)) {
        finder.answer("cors-other", origin, origin, origin);
    }
}

/// `shop.example.com` and `api.example.com` belong together. Without the
/// list of all public endings, `a.co.uk` and `b.co.uk` do so, too.
fn site(host: &str) -> String {
    let host = host.to_lowercase();
    let is_ip = host.split('.').all(|part| part.parse::<u8>().is_ok());
    let dots: Vec<_> = host.rmatch_indices('.').map(|(at, _)| at).collect();
    match dots.get(1) {
        Some(at) if !is_ip => host[at + 1..].to_string(),
        _ => host,
    }
}

fn of_redirect(finder: &mut Finder, entry: &HttpEntry, sent: &[(String, String)]) {
    if !(300..400).contains(&entry.status_code) {
        return;
    }
    let Some(location) = header(&entry.response_headers, "location") else {
        return;
    };
    let is_elsewhere = |value: &str| {
        ["http://", "https://", "//"]
            .iter()
            .any(|start| value.starts_with(start))
    };
    let follows = |value: &str| is_elsewhere(value) && location.starts_with(value);
    if let Some((name, _)) = sent.iter().find(|(_, value)| follows(value)) {
        let key = format!("{} {name}", template(&entry.path));
        finder.answer("open-redirect", &key, name, location);
    }
}

fn of_page(finder: &mut Finder, entry: &HttpEntry, body: &str) {
    let head = &entry.response_headers;
    let is_https = entry.url.starts_with("https://");
    let policies: Vec<_> = headers(head)
        .filter(|(name, _)| name.eq_ignore_ascii_case("content-security-policy"))
        .map(|(_, value)| value)
        .collect();
    // Pages can also have it inside, which says nothing about frames.
    let start = body.len().min(16 << 10);
    let start = (0..=start).rev().find(|at| body.is_char_boundary(*at));
    let start = body[..start.unwrap_or(0)].to_lowercase();
    let is_inside = start.contains("http-equiv=\"content-security-policy\"")
        || start.contains("http-equiv='content-security-policy'");
    if policies.is_empty() && !is_inside {
        finder.answer("csp-missing", "", "", "");
    }
    // All policies together count, so one good one is enough.
    if let Some(policy) = policies.first().filter(|_| policies.iter().all(is_weak)) {
        finder.answer("csp-weak", "", *policy, policy);
    }
    if is_https && header(head, "strict-transport-security").is_none() {
        finder.answer("hsts-missing", "", "", "");
    }
    let limits_frames = policies
        .iter()
        .any(|policy| policy.to_lowercase().contains("frame-ancestors"));
    if header(head, "x-frame-options").is_none() && !limits_frames {
        finder.answer("framing", "", "", "");
    }
    if header(head, "x-content-type-options").is_none() {
        finder.answer("nosniff-missing", "", "", "");
    }
}

/// Whether a policy lets injected scripts run.
fn is_weak(policy: &&str) -> bool {
    let policy = policy.to_lowercase();
    let rule = |name: &str| {
        let mut rules = policy.split(';').map(str::trim);
        rules.find_map(|rule| {
            let mut words = rule.split_whitespace();
            (words.next() == Some(name)).then(|| words.collect::<Vec<_>>())
        })
    };
    let Some(sources) = rule("script-src").or_else(|| rule("default-src")) else {
        return true;
    };
    let has_nonce = sources
        .iter()
        .any(|s| s.starts_with("'nonce-") || s.starts_with("'sha"));
    let is_strict = sources.contains(&"'strict-dynamic'");
    let is_open = ["*", "http:", "https:", "data:"]
        .iter()
        .any(|open| sources.contains(open));
    (sources.contains(&"'unsafe-inline'") && !has_nonce) || (is_open && !is_strict)
}

fn of_body(finder: &mut Finder, entry: &HttpEntry, body: &str, is_code: bool) {
    let patterns = patterns();
    for index in patterns.set.matches(body) {
        let (check, pattern) = &patterns.each[index];
        if check.once == Once::Path {
            if let (false, Some(found)) = (is_code, first(pattern, body)) {
                let path = template(&entry.path);
                finder.answer(check.id, &path, found, found);
            }
            continue;
        }
        let mut known = std::collections::BTreeSet::new();
        for found in pattern.captures_iter(body).take(200) {
            let found = found.get(1).map_or("", |found| found.as_str());
            if known.insert(found) {
                finder.answer(check.id, found, found, found);
            }
        }
    }
}

fn first<'a>(pattern: &Regex, body: &'a str) -> Option<&'a str> {
    let found = pattern.captures(body)?.get(1)?;
    Some(found.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(url: &str, sent: &str, head: &str, body: &str) -> HttpEntry {
        let parsed = url::Url::parse(url).unwrap();
        let status = head.split(' ').nth(1).unwrap().get(..3).unwrap();
        let path = &url[url.find("://").unwrap() + 3..];
        let path = path.find('/').map_or("/", |at| &path[at..]);
        HttpEntry {
            id: 1,
            url: url.into(),
            host: parsed.host_str().unwrap().into(),
            path: path.into(),
            status_code: status.parse().unwrap(),
            content_type: header(head, "content-type").unwrap_or_default().into(),
            request_headers: format!(
                "POST {path} HTTP/1.1\r\nContent-Type: application/x-www-form-urlencoded"
            ),
            request_body: sent.into(),
            response_headers: head.into(),
            response_body: body.into(),
            ..Default::default()
        }
    }

    fn ids(entry: &HttpEntry) -> Vec<&'static str> {
        inspect(entry).iter().map(|found| found.check.id).collect()
    }

    fn body(kind: &str, body: &str) -> Vec<(&'static str, String)> {
        let head = format!("HTTP/1.1 500 Oops\r\nContent-Type: {kind}");
        let found = inspect(&entry("https://a.test/x", "", &head, body));
        let found = found.into_iter();
        found.map(|found| (found.check.id, found.detail)).collect()
    }

    /// Large scripts are common, and every one is read.
    #[test]
    fn long_bodies_do_not_take_long() {
        let line = "function a(b,c){return b.at(c)||\"sk_live\"+10.5}at e.f (g) in h;Notice: i ";
        let script = line.repeat((3 << 20) / line.len());
        for kind in ["text/javascript", "text/html"] {
            let started = std::time::Instant::now();
            body(kind, &script);
            let time = started.elapsed();
            println!("3 MB of {kind}: {time:?}");
            assert!(time.as_secs() < 20, "{kind}: {time:?}");
        }
    }

    #[test]
    fn checks_are_complete() {
        for (at, check) in CHECKS.iter().enumerate() {
            assert!(!CHECKS[..at].iter().any(|other| other.id == check.id));
            assert!(["high", "medium", "low", "info"].contains(&check.severity));
            assert!(check.why.ends_with('.') && check.fix.ends_with('.'));
        }
        assert!(patterns().each.len() > 10);
    }

    #[test]
    fn changes_from_other_sites() {
        let json = "HTTP/1.1 200 OK\r\nContent-Type: application/json";
        let found = |method: &str, path: &str, more: &str, sent: &str, answer: &str| {
            let mut entry = entry(&format!("https://a.test{path}"), sent, json, answer);
            entry.method = method.into();
            entry.request_headers += more;
            ids(&entry).contains(&"graphql-csrf")
        };
        let get = "/graphql?query=mutation+A%7Ba%7D";
        let cookie = "\r\nCookie: a=b";
        assert!(found("GET", get, cookie, "", "{\"data\":{\"a\":1}}"));
        assert!(found("POST", "/graphql", cookie, "query=mutation{a}", "{}"));
        // Without cookies, with an own header or a token, or if it went wrong.
        assert!(!found("GET", get, "", "", "{}"));
        assert!(!found("GET", get, "\r\nCookie: a=b\r\nX-Own: 1", "", "{}"));
        assert!(!found(
            "POST",
            "/graphql",
            cookie,
            "query=mutation{a}&_csrf=1",
            "{}"
        ));
        assert!(!found("GET", get, cookie, "", "{\"errors\":[{}]}"));
        assert!(!found("GET", "/graphql?query=%7Ba%7D", cookie, "", "{}"));
    }

    #[test]
    fn pages_without_protection() {
        let page = "HTTP/1.1 200 OK\r\nContent-Type: text/html";
        let bare = ["csp-missing", "framing", "nosniff-missing"];
        assert_eq!(ids(&entry("http://a.test/", "", page, "<p>")), bare);
        let https = ids(&entry("https://a.test/", "", page, "<p>"));
        assert!(https.contains(&"hsts-missing"));
        let good = format!("{page}\r\nContent-Security-Policy: default-src 'self'; frame-ancestors 'none'\r\nStrict-Transport-Security: max-age=1\r\nx-content-type-options: nosniff");
        assert!(ids(&entry("https://a.test/", "", &good, "<p>")).is_empty());
        // Only pages need them, not data and not errors.
        let json = "HTTP/1.1 200 OK\r\nContent-Type: application/json";
        assert!(ids(&entry("https://a.test/", "", json, "{}")).is_empty());
        let gone = "HTTP/1.1 404 Not Found\r\nContent-Type: text/html";
        assert!(ids(&entry("https://a.test/", "", gone, "<p>")).is_empty());
        let inside = "<META HTTP-EQUIV=\"Content-Security-Policy\" content=\"x\">";
        let found = ids(&entry("http://a.test/", "", page, inside));
        assert!(!found.contains(&"csp-missing"), "{found:?}");
    }

    #[test]
    fn policies_that_do_not_help() {
        for weak in [
            "script-src 'self' 'unsafe-inline'",
            "default-src *",
            "script-src https:",
            "img-src 'self'",
        ] {
            assert!(is_weak(&weak), "{weak}");
        }
        for good in [
            "default-src 'self'",
            "script-src 'unsafe-inline' 'nonce-abc'",
            "script-src 'nonce-a' 'strict-dynamic' https:",
            "default-src *; script-src 'self'",
        ] {
            assert!(!is_weak(&good), "{good}");
        }
    }

    #[test]
    fn cookies_without_protection() {
        let of = |url: &str, cookie: &str| {
            let head = format!("HTTP/1.1 204 No Content\r\nSet-Cookie: {cookie}");
            ids(&entry(url, "", &head, ""))
        };
        assert_eq!(
            of("https://a.test/", "sid=1; Path=/secure"),
            ["cookie-httponly", "cookie-secure", "cookie-samesite"]
        );
        assert_eq!(
            of("http://a.test/", "sid=1"),
            ["cookie-httponly", "cookie-samesite"]
        );
        assert!(of("https://a.test/", "sid=1; HTTPOnly; secure; SameSite=Lax").is_empty());
        // These are being removed, and this one is for scripts.
        assert!(of("https://a.test/", "sid=; Path=/").is_empty());
        assert!(of("https://a.test/", "sid=x; Max-Age=0").is_empty());
        assert!(of("https://a.test/", "XSRF-TOKEN=1; Secure; SameSite=Lax").is_empty());
    }

    #[test]
    fn secrets_in_answers() {
        let key = "AKIAIOSFODNN7EXAMPLE";
        let twice = format!("var a='{key}', b='{key}'");
        assert_eq!(
            body("application/javascript", &twice),
            [("aws-key", key.into())]
        );
        let url = "postgres://shop:hunter2@db.internal:5432/shop";
        assert_eq!(
            body("text/plain", &format!("DB={url}\n")),
            [("database-url", url.into())]
        );
        assert!(body("text/plain", "postgres://db.internal/shop").is_empty());
        assert_eq!(
            body("text/plain", "-----BEGIN RSA PRIVATE KEY-----").len(),
            1
        );
        assert!(body("text/plain", "-----BEGIN PUBLIC KEY-----").is_empty());
        assert!(body("image/png", key).is_empty());
    }

    #[test]
    fn errors_with_internals() {
        for (id, text) in [
            ("sql-error", "You have an error in your SQL syntax; check"),
            ("sql-error", "SQLSTATE[42000]: Syntax error"),
            ("stack-trace", "Traceback (most recent call last):\n  File"),
            ("stack-trace", "at com.shop.Cart.add(Cart.java:42)"),
            ("stack-trace", "    at add (/srv/app/cart.js:4:2)"),
            (
                "stack-trace",
                "<b>Warning</b>: x in <b>/srv/a.php</b> on line <b>3</b>",
            ),
            (
                "stack-trace",
                "at Shop.Cart.Add() in C:\\src\\Cart.cs:line 42",
            ),
            ("directory-listing", "<title>Index of /backup</title>"),
            ("api-description", "{\"openapi\": \"3.0.1\"}"),
            ("api-description", "swagger: \"2.0\"\ninfo:"),
            ("graphql-schema", "{\"data\":{\"__schema\":{"),
            (
                "graphql-suggestions",
                r#"{"errors":[{"message":"Cannot query field \"a\" on type \"Q\". Did you mean \"b\"?"#,
            ),
            (
                "mixed-content",
                "<script async src=\"http://cdn.test/a.js\">",
            ),
        ] {
            let found = body("text/html", text);
            assert_eq!(found.len(), 1, "{text}: {found:?}");
            assert_eq!(found[0].0, id, "{text}");
            // Scripts talk about such texts themselves.
            assert!(body("text/javascript", text).is_empty(), "{text}");
        }
        assert!(body("text/html", "Warning: look at line 3").is_empty());
    }

    #[test]
    fn addresses_and_source_maps() {
        let found = body("text/plain", "10.0.0.7, 172.16.0.1 and 192.168.1.20:80");
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(body("text/plain", "8.8.8.8 172.32.0.1 1.10.0.0.7 110.0.0.7").is_empty());
        let script = "x()\n//# sourceMappingURL=app.js.map";
        assert_eq!(
            body("text/javascript", script),
            [("source-map", "app.js.map".into())]
        );
        let inside = "//# sourceMappingURL=data:application/json;base64,e30=";
        assert!(body("text/javascript", inside).is_empty());
    }

    #[test]
    fn versions_and_origins() {
        let of = |head: &str| {
            let head = format!("HTTP/1.1 204 No Content\r\n{head}");
            ids(&entry("https://api.a.test/", "", &head, ""))
        };
        assert_eq!(of("Server: nginx/1.18.0"), ["server-version"]);
        assert_eq!(of("X-Powered-By: PHP/8"), ["server-version"]);
        assert!(of("Server: cloudflare").is_empty());
        let with = |origin: &str| {
            of(&format!(
                "Access-Control-Allow-Credentials: true\r\nAccess-Control-Allow-Origin: {origin}"
            ))
        };
        assert_eq!(with("null"), ["cors-null"]);
        assert_eq!(with("https://evil.test"), ["cors-other"]);
        assert!(with("https://shop.a.test").is_empty());
        assert!(of("Access-Control-Allow-Origin: https://evil.test").is_empty());
    }

    #[test]
    fn values_of_the_request() {
        let ok = "HTTP/1.1 204 No Content";
        let found = inspect(&entry("https://a.test/me?token=abcdef123&x=1", "", ok, ""));
        assert_eq!(found.len(), 1);
        assert_eq!(
            (found[0].side, found[0].evidence.as_str()),
            (Side::Request, "token=abcdef123")
        );
        let found = inspect(&entry(
            "http://a.test/login",
            "user=a&password=hunter2",
            ok,
            "",
        ));
        assert_eq!(found[0].check.id, "password-http");
        assert!(!found[0].evidence.contains("hunter2") && !found[0].detail.contains("hunter2"));
        assert!(ids(&entry("https://a.test/login", "password=hunter2", ok, "")).is_empty());
        assert!(ids(&entry("http://127.0.0.1/login", "password=hunter2", ok, "")).is_empty());

        let page = "HTTP/1.1 404 Not Found\r\nContent-Type: text/html";
        let url = "https://a.test/s?q=blue+shoes&page=12345&s=ab";
        assert_eq!(
            ids(&entry(url, "", page, "No blue shoes, 12345 ab")),
            ["input-back"]
        );
        let url = "https://a.test/s?q=%3Cb%3Eshoes";
        assert_eq!(ids(&entry(url, "", page, "No <b>shoes")), ["input-raw"]);
        assert!(ids(&entry(url, "", page, "No &lt;b&gt;shoes")).is_empty());

        let moved = "HTTP/1.1 302 Found\r\nLocation: https://b.test/x?1";
        let url = "https://a.test/go?next=https%3A%2F%2Fb.test%2Fx";
        assert_eq!(ids(&entry(url, "", moved, "")), ["open-redirect"]);
        assert!(ids(&entry("https://a.test/go?next=/x", "", moved, "")).is_empty());
    }
}
