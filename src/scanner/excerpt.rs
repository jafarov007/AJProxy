//! The part of a message that shows a problem.

/// Lines before and after the one that shows it.
const AROUND: usize = 6;
/// Longer lines are cut, as scripts often have only one.
const WIDTH: usize = 160;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Excerpt {
    pub text: String,
    /// The line that shows the problem, counted from one.
    pub line: Option<usize>,
}

/// Without `evidence`, or if it is not there, this is the head.
pub fn of(head: &str, body: &[u8], evidence: &str) -> Excerpt {
    let head = head.trim_end().replace("\r\n", "\n");
    let line_at = |text: &str, at: usize| text[..at].matches('\n').count() + 1;
    if evidence.is_empty() {
        return Excerpt {
            text: head,
            line: None,
        };
    }
    if let Some(at) = head.find(evidence) {
        return Excerpt {
            line: Some(line_at(&head, at)),
            text: head,
        };
    }
    let body = String::from_utf8_lossy(body);
    let Some(at) = body.find(evidence) else {
        return Excerpt {
            text: head,
            line: None,
        };
    };
    let end = at + evidence.len();
    let before: Vec<_> = body[..at].rsplitn(AROUND + 2, '\n').collect();
    let after: Vec<_> = body[end..].splitn(AROUND + 2, '\n').collect();

    let mut text = head.lines().next().unwrap_or_default().to_string();
    text.push_str("\n\n");
    let mut lines: Vec<String> = Vec::new();
    if before.len() > AROUND + 1 {
        lines.push("…".into());
    }
    let whole = before.iter().skip(1).take(AROUND).rev();
    lines.extend(whole.map(|line| start_of(line, WIDTH)));
    let line = 2 + lines.len() + 1;
    let own = before.first().copied().unwrap_or_default();
    let rest = after.first().copied().unwrap_or_default();
    let shown = format!("{}{evidence}{}", end_of(own, WIDTH), start_of(rest, WIDTH));
    lines.push(shown);
    let whole = after.iter().skip(1).take(AROUND);
    lines.extend(whole.map(|line| start_of(line, WIDTH)));
    if after.len() > AROUND + 1 {
        lines.push("…".into());
    }
    text.push_str(&lines.join("\n"));
    Excerpt {
        text,
        line: Some(line),
    }
}

fn start_of(line: &str, most: usize) -> String {
    let line = line.trim_end_matches('\r');
    match line.char_indices().nth(most) {
        Some((at, _)) => format!("{} …", &line[..at]),
        None => line.to_string(),
    }
}

fn end_of(line: &str, most: usize) -> String {
    match line.char_indices().rev().nth(most) {
        Some((at, _)) => {
            let rest = &line[at..];
            format!("… {rest}")
        }
        None => line.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "HTTP/1.1 200 OK\r\nA: 1\r\nSet-Cookie: sid=1\r\n";

    #[test]
    fn heads_are_shown_whole() {
        let found = of(HEAD, b"body", "sid=1");
        assert_eq!(found.text, "HTTP/1.1 200 OK\nA: 1\nSet-Cookie: sid=1");
        assert_eq!(found.line, Some(3));
        assert_eq!(of(HEAD, b"body", "").line, None);
        assert_eq!(of(HEAD, b"body", "gone").line, None);
    }

    #[test]
    fn bodies_are_cut_around_it() {
        let line_of = |found: &Excerpt| {
            let line = found.text.lines().nth(found.line.unwrap() - 1);
            line.unwrap().to_string()
        };
        let short = of(HEAD, b"one\r\nkey=1;\r\nthree", "key");
        assert_eq!(short.text, "HTTP/1.1 200 OK\n\none\nkey=1;\nthree");
        assert_eq!(line_of(&short), "key=1;");

        let lines: String = (0..50).map(|n| format!("line {n}\n")).collect();
        let found = of(HEAD, lines.as_bytes(), "line 25");
        assert_eq!(line_of(&found), "line 25");
        assert!(found.text.contains("…\nline 19\n") && found.text.ends_with("line 31\n…"));

        // One endless line, with letters of more than one byte.
        let long = format!("{}key{}", "ü".repeat(5000), "ş".repeat(5000));
        let found = of(HEAD, long.as_bytes(), "key");
        assert!(line_of(&found).starts_with("… ü") && line_of(&found).ends_with("ş …"));
        assert!(found.text.chars().count() < 400);
    }
}
