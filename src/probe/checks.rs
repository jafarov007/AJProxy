//! What the answers to changed requests tell. Nothing is sent here.

use regex::Regex;
use std::collections::BTreeSet;
use std::sync::OnceLock;
use url::Url;

use crate::net::body::decode_content;
use crate::net::message::{header, headers};
use crate::net::Response;
use crate::scanner::checks::by_id;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Check {
    Reflection,
    Redirect,
    Database,
    Condition,
    File,
    Template,
}

impl Check {
    pub const ALL: [Self; 6] = [
        Self::Reflection,
        Self::Redirect,
        Self::Database,
        Self::Condition,
        Self::File,
        Self::Template,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Reflection => "Input becomes part of the page",
            Self::Redirect => "Redirect to any other site",
            Self::Database => "Input reaches the database query",
            Self::Condition => "Input is understood as a condition",
            Self::File => "Input chooses any file",
            Self::Template => "Input runs as a template",
        }
    }

    pub fn severity(self) -> &'static str {
        match self {
            Self::Reflection => "medium",
            Self::Redirect => "low",
            _ => "high",
        }
    }

    /// What it sends, for people who decide whether they want that.
    pub fn sends(self) -> &'static str {
        match self {
            Self::Reflection => "A random word with quotes and an unknown tag. It does nothing, even if a browser shows it",
            Self::Redirect => "An address that cannot exist. AJProxy does not follow it",
            Self::Database => "The value with one quote, and with two. It reads and changes nothing",
            Self::Condition => "The value with a condition that is true, and with one that is false. Finds what shows no error",
            Self::File => "The way to a file that every system has and that holds no secret: its name and version, or win.ini",
            Self::Template => "Two random numbers to multiply, as four kinds of templates write it. It runs nothing else",
        }
    }

    pub fn why(self) -> &'static str {
        match self {
            Self::Reflection => "The page contains what was sent without changing the characters that have a meaning there. Somebody could make a link that runs a script in the browser of whoever opens it (XSS).",
            Self::Redirect => "A link to this site can lead people to any other one, for example to a copy of the login page.",
            Self::Database => "A single quote leads to an error of the database, so the value is probably put into the query as it is. That is how SQL injection starts.",
            Self::Condition => "The answer depends on whether a condition is true that was written behind the value, so the server probably runs it as a part of its query (SQL injection). No error is shown, but the difference is enough to ask for anything.",
            Self::File => "The answer has a file in it that lies outside of the folder of the site. In the same way, somebody could read passwords and keys of the server.",
            Self::Template => "The server has calculated what was sent, so the value is a part of the template and not only shown in it. With many templates that leads to running any program on the server.",
        }
    }

    pub fn fix(self) -> &'static str {
        match self {
            Self::Reflection => "Encode values for the place where they are shown, best with a template engine that does so by itself.",
            Self::Redirect => "Redirect only to own pages, or to addresses from a fixed list.",
            Self::Database => "Pass values to the database as parameters, and answer errors with a general text.",
            Self::Condition => "Pass values to the database as parameters, and accept only what is a number where one is expected.",
            Self::File => "Choose files from a fixed list, or refuse every way that leads out of the folder after it was resolved.",
            Self::Template => "Give values to the template as variables, and never build the template itself out of them.",
        }
    }

    /// So many requests at most, for each value.
    pub fn most(self) -> usize {
        match self {
            Self::Reflection => 2,
            Self::Redirect | Self::Database => 3,
            // Two for the way of a number, and six for the one of a text.
            Self::Condition => 8,
            // Three ways, once more, and one to a file that does not exist.
            Self::File => 5,
            Self::Template => 2,
        }
    }
}

/// The text of an answer, without the encodings of its transfer.
pub fn text_of(answer: &Response) -> String {
    let body = decode_content(&answer.head, &answer.body);
    String::from_utf8_lossy(body.as_deref().unwrap_or(&answer.body)).into_owned()
}

// ── Reflection ────────────────────────────────────────────────────

/// `word` has to be new each time, and only letters and digits.
pub fn tag(word: &str) -> String {
    // The words differ, as a page may leave out everything between them.
    format!("{word}a'\"</{word}z>")
}

/// How a sign came back.
#[derive(Clone, Copy, PartialEq)]
enum Sign {
    Raw,
    /// With a backslash, which means something in scripts only.
    Escaped,
    Harmless,
}

/// The four signs of a `tag`, from the text after its first word.
fn signs(mut rest: &str) -> [Sign; 4] {
    ['\'', '"', '<', '>'].map(|sign| {
        if sign == '>' {
            // The slash and the word again.
            let after = rest.trim_start_matches('\\');
            let after = after.strip_prefix('/').unwrap_or(after);
            let end = after.find(|c: char| !c.is_ascii_alphanumeric());
            rest = &after[end.unwrap_or(after.len())..];
        }
        if let Some(after) = rest.strip_prefix(sign) {
            rest = after;
            return Sign::Raw;
        }
        let escaped = rest.trim_start_matches('\\');
        if let (Some(after), true) = (escaped.strip_prefix(sign), escaped.len() < rest.len()) {
            // Two of them are a backslash, and the sign is free again.
            let is_even = (rest.len() - escaped.len()).is_multiple_of(2);
            rest = after;
            return if is_even { Sign::Raw } else { Sign::Escaped };
        }
        let end = match () {
            _ if rest.starts_with('&') => rest.find(';').filter(|at| *at < 8).map(|at| at + 1),
            _ if rest.starts_with("\\u") => Some(6),
            _ if rest.starts_with("\\x") => Some(4),
            _ if rest.starts_with('%') => Some(3),
            _ => None,
        };
        rest = end.and_then(|end| rest.get(end..)).unwrap_or(rest);
        Sign::Harmless
    })
}

/// Where in a page a place is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Text,
    Comment,
    /// In a value with these quotes.
    Value(char),
    /// Somewhere else in a tag.
    Tag,
    /// Such as in a title, where only the end tag means something.
    Raw,
    Script,
    ScriptText(char),
}

/// Walks through a page up to a place, as a browser reads it.
fn spot(page: &str, at: usize) -> Spot {
    let page = &page[..at];
    let mut rest = page;
    loop {
        let Some(open) = rest.find('<') else {
            return Spot::Text;
        };
        rest = &rest[open..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            match comment.find("-->") {
                Some(end) => rest = &comment[end + 3..],
                None => return Spot::Comment,
            }
            continue;
        }
        let is_tag = rest[1..].starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c));
        if !is_tag {
            rest = &rest[1..];
            continue;
        }
        let name = rest[1..].find(|c: char| !c.is_ascii_alphanumeric());
        let name = rest[1..=name.unwrap_or(rest.len() - 1)].to_ascii_lowercase();
        // The end of the tag is not one that is part of a value.
        let mut quote = None;
        let mut last = ' ';
        let mut end = None;
        for (i, c) in rest.char_indices() {
            match quote {
                Some(own) if c == own => quote = None,
                Some(_) => {}
                None if matches!(c, '"' | '\'') && last == '=' => quote = Some(c),
                None if c == '>' => {
                    end = Some(i + 1);
                    break;
                }
                None => {}
            }
            if !c.is_whitespace() {
                last = c;
            }
        }
        let Some(end) = end else {
            return quote.map_or(Spot::Tag, Spot::Value);
        };
        rest = &rest[end..];
        let is_raw = ["script", "style", "title", "textarea"].contains(&name.as_str());
        if !is_raw {
            continue;
        }
        let mut ends = rest.match_indices("</").map(|(at, _)| at);
        let is_own = |at: &usize| {
            let own = rest.as_bytes().get(at + 2..at + 2 + name.len());
            own.is_some_and(|own| own.eq_ignore_ascii_case(name.as_bytes()))
        };
        match ends.find(is_own) {
            Some(end) => rest = &rest[end..],
            None if name == "script" => return in_script(rest),
            None => return Spot::Raw,
        }
    }
}

fn in_script(code: &str) -> Spot {
    let mut quote = None;
    let mut rest = code;
    while let Some(c) = rest.chars().next() {
        let mut length = c.len_utf8();
        match quote {
            Some(_) if c == '\\' => {
                length += rest[1..].chars().next().map_or(0, char::len_utf8);
            }
            Some(own) if c == own => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'' | '`') => quote = Some(c),
            None if rest.starts_with("//") => {
                length = rest.find('\n').unwrap_or(rest.len());
            }
            None if rest.starts_with("/*") => {
                length = rest.find("*/").map_or(rest.len(), |end| end + 2);
            }
            None => {}
        }
        rest = &rest[length..];
    }
    quote.map_or(Spot::Script, Spot::ScriptText)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// What shows it, as it is in the answer.
    pub evidence: String,
    /// In plain words.
    pub note: String,
    pub is_sure: bool,
}

/// Whether browsers show this as a page.
fn is_page(answer: &Response, text: &str) -> bool {
    let is_file = header(&answer.head, "content-disposition")
        .is_some_and(|value| value.trim_start().to_lowercase().starts_with("attachment"));
    let start = text.trim_start().get(..15).unwrap_or_default();
    match header(&answer.head, "content-type") {
        _ if is_file => false,
        Some(kind) => {
            let kind = kind.to_lowercase();
            kind.contains("text/html") || kind.contains("application/xhtml")
        }
        None => start.to_lowercase().starts_with("<!doctype html") || start.starts_with("<html"),
    }
}

/// Whether the rules of a page stop scripts that are written into it.
fn stops_scripts(head: &str) -> bool {
    let policies = headers(head)
        .filter(|(name, _)| name.eq_ignore_ascii_case("content-security-policy"))
        .map(|(_, value)| value.to_lowercase());
    policies.into_iter().any(|policy| {
        let own = |name: &str| {
            let mut parts = policy.split(';').map(str::trim);
            parts.find(|part| part.split(' ').next() == Some(name))
        };
        let scripts = own("script-src").or_else(|| own("default-src"));
        scripts.is_some_and(|rule| !rule.contains("'unsafe-inline'"))
    })
}

/// Whether a `tag` with this word came back with its meaning.
pub fn reflection(answer: &Response, word: &str) -> Option<Hit> {
    let text = text_of(answer);
    if !is_page(answer, &text) {
        return None;
    }
    let is_stopped = stops_scripts(&answer.head);
    let start = format!("{word}a");
    for (at, _) in text.match_indices(&start).take(200) {
        let after = at + start.len();
        let [single, double, open, close] = signs(&text[after..]);
        let ends = |quote: char| match quote {
            '"' => double,
            _ => single,
        };
        let (is_free, place) = match spot(&text, at) {
            Spot::Text => (open == Sign::Raw, "between the tags of the page"),
            Spot::Comment => (close == Sign::Raw, "in a comment of the page"),
            Spot::Value(quote) => (ends(quote) != Sign::Harmless, "in an attribute of a tag"),
            Spot::Tag => (close == Sign::Raw, "inside of a tag"),
            Spot::Raw => (open == Sign::Raw, "in a title or a text field"),
            Spot::Script => (single == Sign::Raw || open == Sign::Raw, "in a script"),
            Spot::ScriptText('`') => (open == Sign::Raw, "in a script"),
            Spot::ScriptText(quote) => (
                ends(quote) == Sign::Raw || open == Sign::Raw,
                "in a text of a script",
            ),
        };
        if !is_free {
            continue;
        }
        // As much of it as came back in one piece.
        let whole = tag(word);
        let same = |(own, other): &(char, char)| own == other;
        let length = whole.chars().zip(text[at..].chars()).take_while(same);
        let evidence = whole[..length.map(|(c, _)| c.len_utf8()).sum()].to_string();
        let mut note = format!("It comes back {place}, where these signs have a meaning.");
        if is_stopped {
            note += " The page has a Content-Security-Policy that may stop scripts.";
        }
        return Some(Hit {
            evidence,
            note,
            is_sure: !is_stopped && !place.contains("comment"),
        });
    }
    None
}

// ── Redirect ──────────────────────────────────────────────────────

/// A host that cannot exist (RFC 6761).
pub fn nowhere(word: &str) -> String {
    format!("{word}.invalid")
}

/// Whether an answer leads to this host.
pub fn redirect(answer: &Response, address: &Url, host: &str) -> Option<Hit> {
    static META: OnceLock<Regex> = OnceLock::new();
    let leads = |to: &str| {
        let to = address.join(to.trim()).ok()?;
        (to.host_str() == Some(host)).then_some(())
    };
    let hit = |evidence: String, note: &str| Hit {
        evidence,
        note: note.into(),
        is_sure: true,
    };
    if (300..400).contains(&answer.status()) {
        let to = header(&answer.head, "location")?;
        return leads(to).map(|()| hit(to.into(), "The answer sends the browser there."));
    }
    // Everything after the seconds is the address.
    let target = |value: &str| {
        let (_, to) = value.split_once([';', ','])?;
        let to = to.trim_start();
        let has_name = to
            .get(..4)
            .is_some_and(|own| own.eq_ignore_ascii_case("url="));
        let to = if has_name { &to[4..] } else { to };
        Some(to.trim_matches(['"', '\'', ' ']).to_string())
    };
    if let Some(value) = header(&answer.head, "refresh") {
        if leads(&target(value)?).is_some() {
            return Some(hit(value.into(), "A header sends the browser there."));
        }
    }
    let text = text_of(answer);
    if !is_page(answer, &text) {
        return None;
    }
    let meta = META.get_or_init(|| {
        let pattern = r#"(?i)<meta\s[^>]*http-equiv\s*=\s*["']?refresh["']?[^>]*?content\s*=\s*("[^"]*"|'[^']*')"#;
        Regex::new(pattern).expect("a pattern")
    });
    let found = meta.captures_iter(&text).take(20).find(|found| {
        let is_real = found
            .get(0)
            .is_some_and(|own| spot(&text, own.start()) == Spot::Text);
        let value = found[1].trim_matches(['"', '\'']);
        is_real && target(value).is_some_and(|to| leads(&to).is_some())
    })?;
    Some(hit(found[1].into(), "The page sends the browser there."))
}

// ── Database ──────────────────────────────────────────────────────

/// The errors of databases that an answer shows.
pub fn database_errors(answer: &Response) -> BTreeSet<String> {
    static ERRORS: OnceLock<Regex> = OnceLock::new();
    let errors = ERRORS.get_or_init(|| Regex::new(by_id("sql-error").pattern).expect("a pattern"));
    let text = text_of(answer);
    let found = errors.find_iter(&text).take(100);
    found.map(|own| own.as_str().to_string()).collect()
}

// ── Condition ─────────────────────────────────────────────────────

/// The value with a condition behind it. It can only make a query find less,
/// never more, so nothing is touched that was not meant.
pub fn condition(value: &str, is_text: bool, is_true: bool, number: u32) -> String {
    let other = if is_true { number } else { number + 1 };
    match is_text {
        // The quote that follows in the query ends it, also after a "%".
        true => format!("{value}' AND '{number}' LIKE '{other}"),
        false => format!("{value} AND {number}={other}"),
    }
}

/// What an answer consists of, without what was sent, as many pages repeat it.
pub fn pieces(answer: &Response, sent: &str, value: &str) -> BTreeSet<String> {
    let mut text = text_of(answer);
    let html = sent.replace('&', "&amp;").replace('<', "&lt;");
    let json = serde_json::Value::from(sent).to_string();
    let percent = |set| percent_encoding::utf8_percent_encode(sent, set).to_string();
    let all = percent(percent_encoding::NON_ALPHANUMERIC);
    let ways = [
        sent.to_string(),
        html.replace('\'', "&#39;"),
        html.replace('\'', "&#039;"),
        html.replace('\'', "&#x27;"),
        html.replace('\'', "&apos;"),
        sent.replace('\'', "\\'"),
        json[1..json.len() - 1].replace('\'', "\\u0027"),
        all.replace("%20", "+"),
        all,
    ];
    for way in ways.iter().map(String::as_str).chain([value]) {
        if !way.is_empty() {
            text = text.replace(way, "");
        }
    }
    let parts = text.split(['<', '>', '\n', ',', '{', '}', '"']);
    let mut pieces: BTreeSet<String> = parts
        .map(str::trim)
        .filter(|part| part.chars().any(char::is_alphanumeric))
        .map(str::to_string)
        .collect();
    pieces.insert(format!("Status {}", answer.status()));
    pieces
}

// ── File ──────────────────────────────────────────────────────────

/// Ways to files that every system has, and that hold no secret.
pub const FILES: [&str; 3] = [
    "../../../../../../../../etc/os-release",
    "/etc/os-release",
    "../../../../../../../../windows/win.ini",
];

/// Whether an answer has one of these files in it.
pub fn file(answer: &Response) -> Option<Hit> {
    let text = text_of(answer);
    let has = |all: [&'static str; 2]| all.iter().all(|own| text.contains(own)).then_some(all[0]);
    let start = has(["PRETTY_NAME=", "ID="]).or_else(|| has(["[fonts]", "[extensions]"]))?;
    Some(Hit {
        evidence: start.into(),
        note: "The file is in the answer, and it is not there if its name is another one.".into(),
        is_sure: true,
    })
}

// ── Template ──────────────────────────────────────────────────────

/// A sum for the usual kinds of templates. The word before it shows that the
/// result is the one of this sum.
pub fn sum(word: &str, a: u32, b: u32) -> String {
    format!("{word}{{{{{a}*{b}}}}}{word}${{{a}*{b}}}{word}<%= {a}*{b} %>{word}#{{{a}*{b}}}")
}

pub fn template(answer: &Response, word: &str, a: u32, b: u32) -> Option<Hit> {
    let evidence = format!("{word}{}", a * b);
    text_of(answer).contains(&evidence).then(|| Hit {
        evidence,
        note: format!("{a} times {b} was sent, and {} came back.", a * b),
        is_sure: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(head: &str, body: &str) -> Response {
        Response {
            head: format!("HTTP/1.1 {head}"),
            body: body.into(),
        }
    }

    const WORD: &str = "zq4f1c9a";

    /// Puts the tag into a page, after changing it as the site does.
    fn comes_back(page: &str, change: impl Fn(&str) -> String) -> Option<bool> {
        let page = page.replace("{}", &change(&tag(WORD)));
        let page = answer("200 OK\r\nContent-Type: text/html", &page);
        reflection(&page, WORD).map(|hit| hit.is_sure)
    }

    #[test]
    fn signs_only_matter_where_they_mean_something() {
        let raw = |text: &str| text.to_string();
        let tags = |text: &str| text.replace('<', "&lt;").replace('>', "&gt;");
        let all = |text: &str| tags(text).replace('"', "&quot;").replace('\'', "&#39;");
        let double = |text: &str| tags(text).replace('"', "&#x22;");
        let slashes = |text: &str| text.replace('"', "\\\"").replace('\'', "\\'");
        let json = |text: &str| serde_json::Value::from(text).to_string();
        let safe_json = |text: &str| json(text).replace('<', "\\u003c").replace('>', "\\u003e");
        let bare = |text: &str| text.replace(['<', '>', '"', '\''], "");
        let words = |text: &str| text.replace(|c: char| !c.is_alphanumeric(), "");
        type Change<'a> = &'a dyn Fn(&str) -> String;
        let cases: [(&str, Change, Option<bool>); 28] = [
            ("<p>{}</p>", &raw, Some(true)),
            ("<p>{}</p>", &all, None),
            ("<p>{}</p>", &tags, None),
            ("<p>{}</p>", &bare, None),
            ("<p>{}</p>", &words, None),
            ("<p>{}</p>", &slashes, Some(true)),
            ("<input value=\"{}\">", &raw, Some(true)),
            ("<input value=\"{}\">", &tags, Some(true)),
            ("<input value=\"{}\">", &double, None),
            ("<input value='{}'>", &double, Some(true)),
            ("<input value='{}'>", &all, None),
            // A backslash means nothing in HTML.
            ("<input value='{}'>", &slashes, Some(true)),
            ("<input value={}>", &all, None),
            ("<input value={}>", &raw, Some(true)),
            ("<title>{}</title>", &tags, None),
            ("<title>{}</title>", &raw, Some(true)),
            ("<!-- {} -->", &raw, Some(false)),
            ("<!-- {} -->", &all, None),
            ("<script>var a = \"{}\";</script>", &tags, Some(true)),
            (
                "<script>var a = \"{}\";</script>",
                &|t| slashes(&tags(t)),
                None,
            ),
            // The end tag ends the script even inside of a text.
            ("<script>var a = \"{}\";</script>", &slashes, Some(true)),
            ("<script>var a = {};</script>", &json, Some(true)),
            ("<script>var a = {};</script>", &safe_json, None),
            (
                "<script>// don't\nvar a = '{}';</script>",
                &safe_json,
                Some(true),
            ),
            ("<a title='<b>'>x</a><p>{}</p>", &all, None),
            ("<script>if (a<b) '</script><p>{}</p>", &tags, None),
            ("<p>1 < 2 {}</p>", &tags, None),
            ("<textarea>{}</textarea>", &all, None),
        ];
        for (i, (page, change, expected)) in cases.into_iter().enumerate() {
            assert_eq!(comes_back(page, change), expected, "case {i}: {page}");
        }
    }

    #[test]
    fn only_pages_can_run_what_comes_back() {
        let page = format!("<p>{}</p>", tag(WORD));
        let is_hit = |head: &str| reflection(&answer(head, &page), WORD).map(|hit| hit.is_sure);
        assert_eq!(is_hit("200 OK\r\nContent-Type: application/json"), None);
        assert_eq!(is_hit("200 OK\r\nContent-Type: text/plain"), None);
        let file =
            "200 OK\r\nContent-Type: text/html\r\nContent-Disposition: attachment; filename=a";
        assert_eq!(is_hit(file), None);
        let policy = |rule: &str| {
            format!("200 OK\r\nContent-Type: text/html\r\nContent-Security-Policy: {rule}")
        };
        assert_eq!(is_hit(&policy("script-src 'self'")), Some(false));
        assert_eq!(is_hit(&policy("default-src * 'unsafe-inline'")), Some(true));
        assert_eq!(is_hit(&policy("img-src 'self'")), Some(true));
        assert_eq!(
            is_hit("404 Not Found\r\nContent-Type: text/html; charset=utf-8"),
            Some(true)
        );
    }

    #[test]
    fn only_other_hosts_are_other_sites() {
        let address = Url::parse("https://shop.test/go?to=1").unwrap();
        let host = nowhere(WORD);
        let leads =
            |head: &str, body: &str| redirect(&answer(head, body), &address, &host).is_some();
        let to = |to: &str| {
            leads(
                &format!("302 Found\r\nLocation: {}", to.replace("{}", &host)),
                "",
            )
        };
        assert!(to("https://{}/"));
        assert!(to("//{}/a"));
        assert!(!to("https:{}"), "without slashes it is a path here");
        assert!(to("http:{}"), "but not with another scheme");
        assert!(to("/\\{}/"), "browsers read this like two slashes");
        assert!(!to("/login?next=https://{}/"));
        assert!(!to("https://shop.test/https://{}/"));
        assert!(!to("https://{}.shop.test/"));
        assert!(!to("https://shop.test/#//{}/"));
        assert!(!to("https:/"));
        assert!(!leads(&format!("200 OK\r\nLocation: https://{host}/"), ""));
        assert!(leads(
            &format!("200 OK\r\nRefresh: 0;url=https://{host}/"),
            ""
        ));
        let page = |content: &str| {
            let body = content.replace("{}", &host);
            leads("200 OK\r\nContent-Type: text/html", &body)
        };
        assert!(page(
            "<meta http-equiv=\"refresh\" content=\"0; URL='https://{}/'\">"
        ));
        assert!(!page(
            "<meta http-equiv=\"refresh\" content=\"0; URL=/a?b=https://{}/\">"
        ));
        assert!(!page(
            "<!-- <meta http-equiv=\"refresh\" content=\"0; URL=https://{}/\"> -->"
        ));
        assert!(!page("<a href=\"https://{}/\">Go on</a>"));
    }

    #[test]
    fn a_sum_is_written_as_templates_do() {
        let sent = sum(WORD, 1200, 3400);
        for way in [
            "{{1200*3400}}",
            "${1200*3400}",
            "<%= 1200*3400 %>",
            "#{1200*3400}",
        ] {
            assert!(sent.contains(&format!("{WORD}{way}")), "{sent}");
            let page = answer("200 OK", &sent.replace(way, "4080000"));
            assert!(template(&page, WORD, 1200, 3400).is_some(), "{way}");
        }
        for same in [sent.as_str(), "4080000", "1200*3400"] {
            let page = answer("200 OK", same);
            assert_eq!(template(&page, WORD, 1200, 3400), None, "{same}");
        }
    }

    #[test]
    fn conditions_fit_into_queries() {
        let ways = |is_true| [true, false].map(|is_text| condition("7", is_text, is_true, 4000));
        assert_eq!(ways(true), ["7' AND '4000' LIKE '4000", "7 AND 4000=4000"]);
        assert_eq!(ways(false), ["7' AND '4000' LIKE '4001", "7 AND 4000=4001"]);
    }

    #[test]
    fn a_page_that_repeats_the_value_is_the_same_page() {
        let sent = condition("shoes", true, true, 4000);
        let page = |shown: &str| {
            let body = format!("<p>Results for {shown}</p><b>Red</b>");
            answer("200 OK\r\nContent-Type: text/html", &body)
        };
        let usual = pieces(&page("shoes"), "shoes", "shoes");
        assert!(usual.contains("Red") && usual.contains("Status 200"));
        for shown in [
            sent.clone(),
            sent.replace('\'', "&#39;"),
            sent.replace('\'', "&#x27;"),
            sent.replace('\'', "\\u0027"),
            "shoes%27%20AND%20%274000%27%20LIKE%20%274000".into(),
            "shoes%27+AND+%274000%27+LIKE+%274000".into(),
        ] {
            assert_eq!(pieces(&page(&shown), &sent, "shoes"), usual, "{shown}");
        }
        assert_ne!(pieces(&page("other"), &sent, "shoes"), usual);
    }

    #[test]
    fn strange_pages_take_no_time() {
        let started = std::time::Instant::now();
        let long = [
            "<".repeat(1 << 20),
            "<a b='".repeat(1 << 17),
            "<!--".repeat(1 << 18),
            "<script>'".repeat(1 << 17),
            format!("<title>{}", "ü<".repeat(1 << 18)),
        ];
        for start in long {
            let page = format!("{start}{}", tag(WORD).repeat(300));
            let page = answer("200 OK\r\nContent-Type: text/html", &page);
            let _ = reflection(&page, WORD);
        }
        for end in ["", "\\", "\\u00", "&", "%2", "\\\\'", "ü"] {
            let page = answer("200 OK\r\nContent-Type: text/html", &format!("{WORD}{end}"));
            assert_eq!(reflection(&page, WORD), None);
        }
        println!("{:?}", started.elapsed());
        assert!(started.elapsed().as_secs() < 20);
    }
}
