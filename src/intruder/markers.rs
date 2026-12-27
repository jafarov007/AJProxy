//! Payload positions, written as `§value§` in the request template.

use std::ops::Range;

use crate::graphql;

const MARK: char = '§';

/// What each position is called: the parameter, JSON key or header before it.
pub fn position_names(template: &str) -> Vec<String> {
    let mut names: Vec<String> = vec![];
    fill(template, |index, _, before| {
        let line = before.rsplit('\n').next().unwrap_or(before);
        let name = name_before(line).unwrap_or_else(|| format!("Position {}", index + 1));
        let same = names.iter().filter(|other| **other == name).count();
        names.push(match same {
            0 => name,
            n => format!("{name} {}", n + 1),
        });
        String::new()
    });
    names
}

fn name_before(line: &str) -> Option<String> {
    let line = line.replace(MARK, "");
    // Quotes in the query of a GraphQL request have a backslash.
    let before = line.trim_end_matches(['"', ' ', '\\']);
    let name = if let Some(rest) = before.strip_suffix('=') {
        rest.rsplit(['&', '?', ' ', ';', '"']).next()?
    } else if let Some(rest) = before.strip_suffix(':') {
        // A JSON key or a header.
        rest.trim_end_matches(['"', ' '])
            .rsplit(['"', ' ', ',', '{', '('])
            .next()?
    } else {
        // Somewhere inside of a header.
        let (name, _) = line.split_once(": ")?;
        name
    };
    let is_name = !name.is_empty() && name.len() <= 40 && !name.contains(['{', '}', '/']);
    is_name.then(|| name.to_string())
}

pub fn clear_markers(template: &mut String) {
    template.retain(|c| c != MARK);
}

/// Marks a byte range. Without a selection an empty position is inserted.
pub fn add_marker(template: &mut String, start: usize, end: usize) {
    template.insert(end, MARK);
    template.insert(start, MARK);
}

/// Replaces every position with the result of `value`, which receives the
/// position's index, its current text and the template before it.
pub fn fill(template: &str, mut value: impl FnMut(usize, &str, &str) -> String) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    let mut index = 0;
    while let Some(open) = rest.find(MARK) {
        let inside = &rest[open + MARK.len_utf8()..];
        let Some(close) = inside.find(MARK) else {
            break;
        };
        let before = &template[..template.len() - rest.len() + open];
        out.push_str(&rest[..open]);
        out.push_str(&value(index, &inside[..close], before));
        rest = &inside[close + MARK.len_utf8()..];
        index += 1;
    }
    out.push_str(rest);
    out
}

/// Marks the value of every query, form and JSON parameter.
pub fn auto_mark(template: &mut String) {
    clear_markers(template);
    let (head, body) = crate::net::message::split_text(template);
    let separator = &template[head.len()..template.len() - body.len()];

    let line_end = head.find(['\r', '\n']).unwrap_or(head.len());
    let (line, headers) = head.split_at(line_end);
    let line = match (line.find('?'), line.rfind(" HTTP/")) {
        (Some(query), Some(version)) if query < version => {
            let marked = mark_pairs(&line[query + 1..version]);
            format!("{}?{marked}{}", &line[..query], &line[version..])
        }
        _ => line.to_string(),
    };

    let places = graphql::json_places(head, body);
    let body = if !places.is_empty() {
        mark_graphql(body, &places)
    } else if serde_json::from_str::<serde_json::Value>(body).is_ok() {
        mark_json(body)
    } else if body.contains('=') && !body.trim_start().starts_with(['<', '-']) {
        mark_pairs(body)
    } else {
        body.to_string()
    };
    *template = format!("{line}{headers}{separator}{body}");
}

/// Marks the variables, and the values that are written in the query. All
/// else is what the server needs to understand the request.
fn mark_graphql(body: &str, places: &[Range<usize>]) -> String {
    let mut out = String::with_capacity(body.len() + 32);
    let mut end = 0;
    for place in places {
        out.push_str(&body[end..place.start]);
        let raw = &body[place.clone()];
        match serde_json::from_str::<String>(raw) {
            Err(_) => out.push_str(&mark_json(raw)),
            Ok(query) => {
                let mut done = 0;
                for literal in graphql::document::literals(&query) {
                    let [from, to] = [literal.at.start, literal.at.end].map(|at| raw_at(raw, at));
                    out.push_str(&raw[done..from]);
                    out.push_str(&format!("{MARK}{}{MARK}", &raw[from..to]));
                    done = to;
                }
                out.push_str(&raw[done..]);
            }
        }
        end = place.end;
    }
    out + &body[end..]
}

/// Where a place of a text is in the same text as it is written in JSON,
/// with its quotes.
fn raw_at(raw: &str, wanted: usize) -> usize {
    let (mut at, mut decoded) = (1, 0);
    while decoded < wanted {
        let rest = &raw[at..];
        let code = |from: usize| {
            let digits = rest.get(from..from + 4)?;
            u32::from_str_radix(digits, 16).ok()
        };
        let (written, meant) = match rest.chars().next() {
            None => return at,
            Some('\\') if rest[1..].starts_with('u') => match code(2) {
                // Two of them are one character.
                Some(0xd800..=0xdbff) => (12, 4),
                Some(code) => (6, char::from_u32(code).map_or(3, char::len_utf8)),
                None => return at,
            },
            Some('\\') => (2, 1),
            Some(c) => (c.len_utf8(), c.len_utf8()),
        };
        at += written;
        decoded += meant;
    }
    at
}

fn mark_pairs(text: &str) -> String {
    let marked = text.split('&').map(|pair| match pair.split_once('=') {
        Some((name, value)) => {
            let end = value.trim_end_matches(['\r', '\n']).len();
            format!("{name}={MARK}{}{MARK}{}", &value[..end], &value[end..])
        }
        None => pair.to_string(),
    });
    marked.collect::<Vec<_>>().join("&")
}

/// Expects valid JSON. Keys and structure are left alone.
fn mark_json(json: &str) -> String {
    let mut out = String::with_capacity(json.len() + 32);
    let mut rest = json;
    while let Some(first) = rest.chars().next() {
        if first == '"' {
            let end = string_end(rest);
            let is_key = rest[end..].trim_start().starts_with(':');
            if is_key {
                out.push_str(&rest[..end]);
            } else {
                out.push_str(&format!("\"{MARK}{}{MARK}\"", &rest[1..end - 1]));
            }
            rest = &rest[end..];
        } else if first.is_ascii_alphanumeric() || first == '-' {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || "+-.".contains(c)))
                .unwrap_or(rest.len());
            out.push_str(&format!("{MARK}{}{MARK}", &rest[..end]));
            rest = &rest[end..];
        } else {
            out.push(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    out
}

/// Byte just after the closing quote of the string that starts `text`.
fn string_end(text: &str) -> usize {
    let mut escaped = false;
    for (at, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphql_keeps_its_structure() {
        let head = "POST /graphql HTTP/1.1\r\nContent-Type: application/json\r\n\r\n";
        let mut text = format!(
            "{head}{}",
            r#"{"operationName":"A","query":"query A($x: Int) {\n  \u00e4b: a(id: \"7\", n: 5, x: $x) { b }\n}","variables":{"x":1,"y":{"z":"q"}}}"#
        );
        // This is no name in GraphQL.
        text = text.replace("\\u00e4b: ", "");
        auto_mark(&mut text);
        let expected = r#"{"operationName":"A","query":"query A($x: Int) {\n  a(id: \"§7§\", n: §5§, x: $x) { b }\n}","variables":{"x":§1§,"y":{"z":"§q§"}}}"#;
        assert_eq!(text, format!("{head}{expected}"));
        assert_eq!(position_names(&text), ["id", "n", "x", "z"]);
        let raw = r#""a\u00e4\ud83d\ude00ä\n\"b""#;
        let decoded: String = serde_json::from_str(raw).unwrap();
        for (at, c) in decoded.char_indices() {
            let written = &raw[raw_at(raw, at)..raw_at(raw, at + c.len_utf8())];
            let again: String = serde_json::from_str(&format!("\"{written}\"")).unwrap();
            assert_eq!(again, c.to_string());
        }
    }

    #[test]
    fn positions_are_filled_in_order() {
        let filled = fill("a=§1§&b=§§ x§", |i, old, _| format!("[{i}{old}]"));
        assert_eq!(filled, "a=[01]&b=[1] x§");
    }

    #[test]
    fn positions_are_named_after_their_parameter() {
        let template = "POST /§x§/b?user=§1§&page=§2§ HTTP/1.1\nCookie: a=b; session=§3§\nAuthorization: Bearer §4§\n\n{\"name\": \"§5§\", \"n\":§6§, \"name\": \"§7§\"}";
        assert_eq!(
            position_names(template),
            [
                "Position 1",
                "user",
                "page",
                "session",
                "Authorization",
                "name",
                "n",
                "name 2"
            ]
        );
        assert_eq!(position_names("no § here"), [""; 0]);
        // What cannot be a name is not one.
        assert_eq!(
            position_names(&format!("{}=§1§", "a".repeat(41))),
            ["Position 1"]
        );
        assert_eq!(position_names("=§1§"), ["Position 1"]);
        assert_eq!(position_names("a/b=§1§"), ["Position 1"]);
    }

    #[test]
    fn auto_mark_finds_query_form_and_json_values() {
        let mark = |text: &str| {
            let mut text = text.to_string();
            auto_mark(&mut text);
            text
        };
        assert_eq!(
            mark("POST /a?x=1&y HTTP/1.1\r\nCookie: a=b\r\n\r\nu=me&p=\r\n"),
            "POST /a?x=§1§&y HTTP/1.1\r\nCookie: a=b\r\n\r\nu=§me§&p=§§\r\n"
        );
        assert_eq!(
            mark("POST / HTTP/1.1\n\n{\"a\":\"x\\\"y\", \"n\": [1.5, true], \"o\": {\"k\": \"§v§\"}}"),
            "POST / HTTP/1.1\n\n{\"a\":\"§x\\\"y§\", \"n\": [§1.5§, §true§], \"o\": {\"k\": \"§v§\"}}"
        );
        assert_eq!(mark("GET / HTTP/1.1\r\nA: b=c"), "GET / HTTP/1.1\r\nA: b=c");
    }

    #[test]
    fn markers_surround_the_selection() {
        let mut text = String::from("a=value");
        add_marker(&mut text, 2, 7);
        assert_eq!(text, "a=§value§");
        clear_markers(&mut text);
        assert_eq!(text, "a=value");
    }
}
