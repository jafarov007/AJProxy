//! Issues as text for reports.

use super::checks::Side;
use super::Issue;

/// Text in a code span, whatever it contains.
fn code(text: &str) -> String {
    let text = text.replace(['\r', '\n'], " ");
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    match longest {
        0 => format!("{fence}{text}{fence}"),
        _ => format!("{fence} {text} {fence}"),
    }
}

/// One issue in Markdown.
pub fn one(issue: &Issue) -> String {
    let mut text = format!("## {}\n\n- Severity: {}\n", issue.title, issue.severity);
    text += &format!("- Address: {}\n", code(&issue.url));
    if issue.count > 1 {
        text += &format!("- Seen in {} messages\n", issue.count);
    }
    if let Some(check) = issue.check {
        let cwe = check.cwe;
        text +=
            &format!("- Kind: [CWE-{cwe}](https://cwe.mitre.org/data/definitions/{cwe}.html)\n");
    }
    if !issue.evidence.is_empty() {
        let place = match issue.side {
            Side::Request => "request",
            Side::Response => "response",
        };
        text += &format!("- In the {place}: {}\n", code(&issue.evidence));
    }
    match issue.check {
        Some(check) => text += &format!("\n{}\n\n**Fix:** {}\n", check.why, check.fix),
        None => text += &format!("\nFound by the extension {}.\n", issue.extension),
    }
    text
}

/// All of them, in their order.
pub fn all(issues: &[Issue]) -> String {
    let mut text = "# Findings\n\nFound by reading captured traffic. Nothing was sent to test them, so check each one before you rely on it.\n".to_string();
    for issue in issues {
        text += "\n";
        text += &one(issue);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::checks::by_id;

    #[test]
    fn reports_are_markdown() {
        assert_eq!(code("a"), "`a`");
        assert_eq!(code("a`b``c\n"), "``` a`b``c  ```");
        let check = by_id("cookie-secure");
        let issue = Issue {
            check: Some(check),
            key: String::new(),
            severity: check.severity.into(),
            title: check.title.into(),
            detail: "sid".into(),
            url: "https://a.test/".into(),
            entry_id: 1,
            side: Side::Response,
            evidence: "sid=1".into(),
            count: 3,
            extension: String::new(),
        };
        let text = all(&[issue]);
        for part in [
            "## Cookie without Secure\n",
            "- Severity: low\n",
            "- Address: `https://a.test/`\n",
            "- Seen in 3 messages\n",
            "[CWE-614](https://cwe.mitre.org/data/definitions/614.html)",
            "- In the response: `sid=1`\n",
            "**Fix:** Add Secure to the cookie.\n",
        ] {
            assert!(text.contains(part), "{part} is not in {text}");
        }
    }
}
