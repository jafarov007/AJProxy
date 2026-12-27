//! What differs between two versions of a message, named by header, query
//! parameter or JSON key instead of by position.

use crate::codec::json;
use crate::net::message::split_text;
use similar::{capture_diff_slices, Algorithm, DiffOp};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    /// The line in the new text, from one. A removed line has the number of
    /// the line that follows it.
    pub line: usize,
    pub name: String,
    pub old: String,
    pub new: String,
}

impl Change {
    fn new(line: usize, name: impl Into<String>, old: &str, new: &str) -> Self {
        Self {
            line,
            name: name.into(),
            old: old.into(),
            new: new.into(),
        }
    }
}

/// Changes of a request or response.
pub fn of_message(old: &str, new: &str) -> Vec<Change> {
    let (old_head, old_body) = split_text(old);
    let (new_head, new_body) = split_text(new);
    let mut changes = lines(old_head, new_head, 1, true);
    let first = new_head.lines().count() + 2;
    changes.extend(of_body(old_body, new_body, first));
    changes
}

/// The same for a request that is edited. Its length is left out, as that
/// follows from the other changes.
pub fn of_request(old: &str, new: &str) -> Vec<Change> {
    let mut changes = of_message(old, new);
    if changes.len() > 1 {
        changes.retain(|c| !c.name.eq_ignore_ascii_case("content-length header"));
    }
    changes
}

/// Changes of a text without headers, whose first line has this number.
pub fn of_body(old: &str, new: &str, first: usize) -> Vec<Change> {
    if old == new {
        return vec![];
    }
    let is_line = |text: &str| !text.trim().contains('\n');
    if is_line(new) {
        // Several values share this line.
        let changes = match (json::indent(old), json::indent(new)) {
            (Some(old), Some(new)) => lines(&old, &new, 1, false),
            _ if is_form(old) && is_form(new) => pairs(old.trim(), new.trim(), "", first),
            _ => lines(old, new, first, false),
        };
        let on_line = |mut change: Change| {
            change.line = first;
            change
        };
        return changes.into_iter().map(on_line).collect();
    }
    if is_line(old) {
        if let Some(old) = json::indent(old) {
            return lines(&old, new, first, false);
        }
    }
    lines(old, new, first, false)
}

fn is_form(text: &str) -> bool {
    text.contains('=') && !text.trim().contains(char::is_whitespace)
}

fn lines(old: &str, new: &str, first: usize, is_head: bool) -> Vec<Change> {
    // More than this would make typing slow.
    const LIMIT: usize = 4000;
    let old: Vec<_> = old.lines().map(str::trim_end).collect();
    let new: Vec<_> = new.lines().map(str::trim_end).collect();
    if old.len() + new.len() > LIMIT {
        return vec![];
    }
    let mut changes = vec![];
    for op in capture_diff_slices(Algorithm::Myers, &old, &new) {
        let DiffOp::Equal { .. } = op else {
            block(
                &old[op.old_range()],
                &new[op.new_range()],
                op.new_range().start + first,
                is_head,
                &mut changes,
            );
            continue;
        };
    }
    changes
}

/// Lines with the same name belong together, others are new or gone.
fn block(old: &[&str], new: &[&str], first: usize, is_head: bool, changes: &mut Vec<Change>) {
    let mut left: Vec<Option<&str>> = old.iter().copied().map(Some).collect();
    let mut found = vec![None; new.len()];
    for (i, line) in new.iter().enumerate() {
        let name = split(line, is_head, first + i).0;
        let same = |other: &Option<&str>| {
            other
                .is_some_and(|other| !name.is_empty() && split(other, is_head, first + i).0 == name)
        };
        found[i] = left.iter().position(same).and_then(|at| left[at].take());
    }
    for (i, line) in new.iter().enumerate() {
        let at = first + i;
        if found[i].is_none() {
            // Renamed keys and lines without a name.
            found[i] = left.get_mut(i).and_then(Option::take);
        }
        let (name, value) = split(line, is_head, at);
        match found[i] {
            Some(old) if at == 1 && is_head => first_line(old, line, changes),
            Some(old) => {
                let (old_name, old_value) = split(old, is_head, at);
                if old_name != name {
                    changes.push(Change::new(at, name, old.trim(), line.trim()));
                } else if old_value != value {
                    changes.push(Change::new(at, name, old_value, value));
                }
            }
            None => changes.push(Change::new(at, name, "", value)),
        }
    }
    for old in left.into_iter().flatten() {
        let (name, value) = split(old, is_head, 0);
        changes.push(Change::new(first + new.len(), name, value, ""));
    }
}

/// The name of a line and its value.
fn split(line: &str, is_head: bool, number: usize) -> (String, &str) {
    let line = line.trim();
    if is_head {
        return match line.split_once(':') {
            Some((name, value)) if number != 1 => (format!("{name} header"), value.trim()),
            _ => (String::new(), line),
        };
    }
    let is_key = |name: &str| name.len() > 2 && name.starts_with('"') && name.ends_with('"');
    match line.split_once(": ") {
        Some((name, value)) if is_key(name) => (
            name.trim_matches('"').to_string(),
            value.strip_suffix(',').unwrap_or(value),
        ),
        _ => (String::new(), line.strip_suffix(',').unwrap_or(line)),
    }
}

/// `GET /a/1?b=2 HTTP/1.1`, or the same line of a response.
fn first_line(old: &str, new: &str, changes: &mut Vec<Change>) {
    if new.starts_with("HTTP/") {
        changes.push(Change::new(1, "status line", old, new));
        return;
    }
    let parts = |line: &str| {
        let mut parts = line.splitn(3, ' ').map(str::to_string);
        std::array::from_fn(|_| parts.next().unwrap_or_default())
    };
    let [old, new]: [[String; 3]; 2] = [parts(old), parts(new)];
    if old[0] != new[0] {
        changes.push(Change::new(1, "method", &old[0], &new[0]));
    }
    let cut = |target: &str| match target.split_once('?') {
        Some((path, query)) => (path.to_string(), query.to_string()),
        None => (target.to_string(), String::new()),
    };
    let ((old_path, old_query), (new_path, new_query)) = (cut(&old[1]), cut(&new[1]));
    if old_path != new_path {
        let (a, b): (Vec<_>, Vec<_>) =
            (old_path.split('/').collect(), new_path.split('/').collect());
        let differing: Vec<_> = (0..a.len().min(b.len()))
            .filter(|i| a[*i] != b[*i])
            .collect();
        match (a.len() == b.len(), differing.as_slice()) {
            (true, [at]) => {
                // `orders/1042` is known as the order in the path.
                let name = match at.checked_sub(1).map(|i| b[i]) {
                    Some(parent) if parent.len() > 2 => {
                        format!("{} in the path", parent.strip_suffix('s').unwrap_or(parent))
                    }
                    _ => "path".to_string(),
                };
                changes.push(Change::new(1, name, a[*at], b[*at]));
            }
            _ => changes.push(Change::new(1, "path", &old_path, &new_path)),
        }
    }
    changes.extend(pairs(&old_query, &new_query, " in the URL", 1));
    if old[2] != new[2] {
        changes.push(Change::new(1, "protocol", &old[2], &new[2]));
    }
}

/// `a=1&b=2`
fn pairs(old: &str, new: &str, place: &str, line: usize) -> Vec<Change> {
    let read = |text: &str| -> Vec<(String, String)> {
        text.split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| pair.split_once('=').unwrap_or((pair, "")))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    };
    let mut before = read(old);
    let mut changes = vec![];
    for (name, value) in read(new) {
        let at = before.iter().position(|(other, _)| *other == name);
        let old = at.map(|at| before.remove(at).1);
        if old.as_ref() != Some(&value) {
            let old = old.unwrap_or_default();
            changes.push(Change::new(line, format!("{name}{place}"), &old, &value));
        }
    }
    for (name, value) in before {
        changes.push(Change::new(line, format!("{name}{place}"), &value, ""));
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(old: &str, new: &str) -> Vec<(usize, String, String, String)> {
        of_request(old, new)
            .into_iter()
            .map(|c| (c.line, c.name, c.old, c.new))
            .collect()
    }

    fn change(line: usize, name: &str, old: &str, new: &str) -> (usize, String, String, String) {
        (line, name.into(), old.into(), new.into())
    }

    const REQUEST: &str = "POST /api/orders/1042/refund?a=1&b=2 HTTP/2\r\nHost: a.test\r\nCookie: x=1\r\nContent-Length: 20\r\n\r\n{\n  \"amount\": 129.95,\n  \"reason\": \"damaged\"\n}";

    #[test]
    fn values_are_named() {
        assert_eq!(found(REQUEST, REQUEST), []);
        let edited = REQUEST
            .replace("129.95", "1.5")
            .replace("\"damaged\"", "\"good, will\"")
            .replace("Length: 20", "Length: 22");
        assert_eq!(
            found(REQUEST, &edited),
            [
                change(7, "amount", "129.95", "1.5"),
                change(8, "reason", "\"damaged\"", "\"good, will\""),
            ]
        );
    }

    #[test]
    fn request_lines_are_taken_apart() {
        let edited = REQUEST.replace("1042", "1043").replace("b=2", "c=3");
        assert_eq!(
            found(REQUEST, &edited),
            [
                change(1, "order in the path", "1042", "1043"),
                change(1, "c in the URL", "", "3"),
                change(1, "b in the URL", "2", ""),
            ]
        );
        assert_eq!(
            found("GET / HTTP/2\r\n\r\n", "PUT / HTTP/2\r\n\r\n"),
            [change(1, "method", "GET", "PUT")]
        );
    }

    #[test]
    fn headers_can_come_and_go() {
        let edited = REQUEST.replace("Cookie: x=1\r\n", "");
        assert_eq!(
            found(REQUEST, &edited),
            [change(3, "Cookie header", "x=1", "")]
        );
        assert_eq!(
            found(&edited, REQUEST),
            [change(3, "Cookie header", "", "x=1")]
        );
    }

    #[test]
    fn values_that_share_a_line_are_told_apart() {
        let head = "POST / HTTP/2\r\nHost: a\r\n\r\n";
        let text = |body: &str| format!("{head}{body}");
        assert_eq!(
            found(
                &text("{\"a\":1,\"b\":[1,2]}"),
                &text("{\"a\":2,\"b\":[1,2]}")
            ),
            [change(4, "a", "1", "2")]
        );
        assert_eq!(
            found(&text("a=1&b=2"), &text("a=1&b=3&c=4")),
            [change(4, "b", "2", "3"), change(4, "c", "", "4")]
        );
        assert_eq!(
            found(&text("some text"), &text("other text")),
            [change(4, "", "some text", "other text")]
        );
    }
}
