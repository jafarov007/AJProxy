//! Indents JSON without touching its values. Parsing and writing it again
//! would sort the keys and round large numbers.

/// A message with its JSON body spread over several lines, if that is on one.
pub fn indent_message(text: &str) -> Option<String> {
    let (head, body) = crate::net::message::split_text(text);
    if body.trim().contains('\n') || body.len() < 40 {
        return None;
    }
    Some(format!("{head}\r\n\r\n{}", indent(body)?))
}

/// Without the space between values. `None` if this is not JSON.
pub fn compact(text: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let (mut in_string, mut is_escaped) = (false, false);
    let is_kept = |c: &char| {
        if !in_string {
            in_string = *c == '"';
            return !c.is_ascii_whitespace();
        }
        match c {
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => in_string = false,
            _ => {}
        }
        true
    };
    Some(text.chars().filter(is_kept).collect())
}

/// `None` if this is not JSON.
pub fn indent(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if !trimmed.starts_with(['{', '[']) {
        return None;
    }
    serde_json::from_str::<serde::de::IgnoredAny>(trimmed).ok()?;

    let mut out = String::with_capacity(trimmed.len() * 2);
    let mut depth = 0;
    let mut in_string = false;
    let mut is_escaped = false;
    let mut chars = trimmed.chars().filter(|c| *c != '\r').peekable();
    let new_line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n("  ", depth));
    };
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                _ if is_escaped => is_escaped = false,
                '\\' => is_escaped = true,
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
            }
            '{' | '[' => {
                out.push(c);
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
                match chars.peek() {
                    Some(end @ ('}' | ']')) => {
                        out.push(*end);
                        chars.next();
                    }
                    _ => {
                        depth += 1;
                        new_line(&mut out, depth);
                    }
                }
            }
            '}' | ']' => {
                depth -= 1;
                new_line(&mut out, depth);
                out.push(c);
            }
            ',' => {
                out.push(c);
                new_line(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_keeps_strings() {
        let text = "{\n  \"b\": \"a \\\" b\",\n  \"a\": [1, 2.50]\n}";
        let short = compact(text).unwrap();
        assert_eq!(short, "{\"b\":\"a \\\" b\",\"a\":[1,2.50]}");
        assert_eq!(
            indent(&short)
                .unwrap()
                .replace("[\n    1,\n    2.50\n  ]", "[1, 2.50]"),
            text
        );
        assert_eq!(compact("{"), None);
    }

    #[test]
    fn only_the_space_between_values_changes() {
        let text = r#"{"z":1.10,"a":[ {} ,[], "x, {\"y\"}: z"],"n":12345678901234567890}"#;
        let expected = "{\n  \"z\": 1.10,\n  \"a\": [\n    {},\n    [],\n    \"x, {\\\"y\\\"}: z\"\n  ],\n  \"n\": 12345678901234567890\n}";
        assert_eq!(indent(text).as_deref(), Some(expected));
        assert_eq!(indent(expected).as_deref(), Some(expected));
        // The end of an empty string is not taken for its content.
        assert_eq!(
            indent(r#"{"":[""],"b":1}"#).unwrap(),
            "{\n  \"\": [\n    \"\"\n  ],\n  \"b\": 1\n}"
        );
        assert_eq!(indent("{\"a\":"), None);
        assert_eq!(indent("plain"), None);
        assert_eq!(indent("12"), None);
    }
}
