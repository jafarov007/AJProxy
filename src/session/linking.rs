//! Finds out where recorded traffic used a value, so that nobody has to
//! write `{{token}}` by hand.

use super::plan::Session;
use super::values::{Put, Spot};
use crate::extract::Rule;
use crate::models::HttpEntry;
use crate::models::Target;
use crate::net::message::{headers, split_text};

/// Shorter ones are found everywhere.
const SHORTEST: usize = 6;

/// Which of the two lists of a session, and the place in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StepId {
    pub is_fresh: bool,
    pub index: usize,
}

/// What happened with a new value.
#[derive(Debug, PartialEq)]
pub enum Linked {
    Nowhere,
    /// So many later steps use it now.
    Steps(usize),
    /// Other requests get it here.
    Put(Put),
}

impl Session {
    /// Adds a rule to a step. Everything that had `old`, the value in the
    /// recorded traffic, gets the new one from now on.
    pub fn take<'a>(
        &mut self,
        at: StepId,
        mut rule: Rule,
        old: &str,
        entries: impl Iterator<Item = &'a HttpEntry>,
    ) -> (String, Linked) {
        rule.name = self.free_name(&rule.name);
        let name = rule.name.clone();
        let (list, others) = match at.is_fresh {
            true => (&mut self.fresh, [].iter_mut()),
            false => (&mut self.steps, self.fresh.iter_mut()),
        };
        let Some(step) = list.get_mut(at.index) else {
            return (name, Linked::Nowhere);
        };
        step.rules.push(rule);
        if old.len() < SHORTEST {
            return (name, Linked::Nowhere);
        }
        let placeholder = format!("{{{{{name}}}}}");
        let later = list[at.index + 1..].iter_mut();
        let mut count = 0;
        for step in later.chain(others) {
            let changed = replace(&step.draft.text, old, &placeholder);
            if changed != step.draft.text {
                step.draft.text = changed;
                count += 1;
            }
        }
        if count > 0 {
            return (name, Linked::Steps(count));
        }
        let fitting = entries.filter(|entry| {
            Target::from_url(&entry.url).is_some_and(|target| self.fits_host(&target))
        });
        let mut puts = fitting.filter_map(|entry| place_in(entry, old, &placeholder));
        match puts.next() {
            Some(put) => {
                let is_known = |other: &Put| (other.spot, &other.name) == (put.spot, &put.name);
                self.puts.retain(|other| !is_known(other));
                self.puts.push(put.clone());
                (name, Linked::Put(put))
            }
            None => (name, Linked::Nowhere),
        }
    }

    /// Two values with the same name would replace each other.
    fn free_name(&self, wanted: &str) -> String {
        let steps = self.steps.iter().chain(&self.fresh);
        let used: Vec<&str> = steps
            .flat_map(|step| &step.rules)
            .map(|rule| rule.name.as_str())
            .collect();
        let wanted = match wanted.replace(['{', '}'], "").trim() {
            "" => "value".to_string(),
            name => name.to_string(),
        };
        if !used.contains(&wanted.as_str()) {
            return wanted;
        }
        let mut names = (2..).map(|number| format!("{wanted}{number}"));
        names.find(|name| !used.contains(&name.as_str())).unwrap()
    }
}

/// Values in URLs and forms are encoded.
fn replace(text: &str, old: &str, new: &str) -> String {
    let encoded = urlencoding::encode(old);
    text.replace(old, new).replace(&*encoded, new)
}

fn place_in(entry: &HttpEntry, old: &str, placeholder: &str) -> Option<Put> {
    let head = entry.request_head();
    let put = |spot, name: &str, value: String| {
        Some(Put {
            spot,
            name: name.trim().to_string(),
            value,
        })
    };
    for (name, value) in headers(&head) {
        if !value.contains(old) {
            continue;
        }
        if !name.eq_ignore_ascii_case("cookie") {
            return put(Spot::Header, name, value.replace(old, placeholder));
        }
        let mut cookies = value.split(';').filter_map(|cookie| cookie.split_once('='));
        if let Some((name, value)) = cookies.find(|(_, value)| value.contains(old)) {
            return put(Spot::Cookie, name, value.replace(old, placeholder));
        }
    }
    let query = entry.path.split_once('?').map_or("", |(_, query)| query);
    let body = String::from_utf8_lossy(&entry.request_body);
    for pairs in [query, &body] {
        let mut pairs = url::form_urlencoded::parse(pairs.as_bytes());
        if let Some((name, _)) = pairs.find(|(_, value)| value == old) {
            return put(Spot::Parameter, &name, placeholder.to_string());
        }
    }
    let at = body.find(&format!("\"{old}\""))?;
    let rule = Rule::for_selection(&format!("X\r\n\r\n{body}"), at + 6..at + 6 + old.len())?;
    let is_json = rule.place == crate::extract::Place::Json;
    is_json.then(|| put(Spot::Parameter, &rule.name, placeholder.to_string()))?
}

/// The value that a rule finds in a message as it is shown.
pub fn value_in(rule: &Rule, message: &str) -> Option<String> {
    let (head, body) = split_text(message);
    rule.finder().ok()?.find(head, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Place;
    use crate::net::Draft;
    use crate::session::Step;

    fn rule(name: &str) -> Rule {
        Rule {
            name: name.into(),
            place: Place::Json,
            what: "x".into(),
        }
    }

    fn step(text: &str) -> Step {
        Step {
            draft: Draft {
                text: text.into(),
                binary_body: None,
            },
            ..Default::default()
        }
    }

    fn entry(head: &str, body: &str) -> HttpEntry {
        let path = head.split(' ').nth(1).unwrap().to_string();
        HttpEntry {
            url: format!("https://a.test{path}"),
            path,
            request_headers: head.replace('\n', "\r\n"),
            request_body: body.into(),
            ..Default::default()
        }
    }

    const LOGIN: StepId = StepId {
        is_fresh: false,
        index: 0,
    };

    #[test]
    fn later_steps_get_the_value_wherever_it_was() {
        let mut session = Session {
            steps: vec![
                step("GET /"),
                step("POST /\r\n\r\ncsrf=ab%2Fc%3D123&x=ab/c=123"),
            ],
            fresh: vec![step("GET /new?a=1")],
            ..Default::default()
        };
        let none = || std::iter::empty::<&HttpEntry>();
        assert_eq!(
            session.take(LOGIN, rule("csrf"), "ab/c=123", none()),
            ("csrf".into(), Linked::Steps(1))
        );
        assert_eq!(
            session.steps[1].draft.text,
            "POST /\r\n\r\ncsrf={{csrf}}&x={{csrf}}"
        );
        // Short ones would be found everywhere.
        assert_eq!(
            session.take(LOGIN, rule("csrf"), "1", none()),
            ("csrf2".into(), Linked::Nowhere)
        );
        assert_eq!(session.steps[0].rules.len(), 2);
    }

    #[test]
    fn the_history_says_where_a_value_belongs() {
        let place = |head: &str, body: &str| {
            let mut session = Session {
                hosts: "a.test".into(),
                steps: vec![step("GET /")],
                ..Default::default()
            };
            let mut other = entry("GET / HTTP/1.1\nX-Wrong: abcdef123", "");
            other.url = "https://other.test/".into();
            let entries = [
                other,
                entry("GET /a HTTP/1.1\nHost: x", ""),
                entry(head, body),
            ];
            match session
                .take(LOGIN, rule("t"), "abcdef123", entries.iter())
                .1
            {
                Linked::Put(put) => {
                    assert_eq!(session.puts, std::slice::from_ref(&put));
                    Some((put.spot, put.name, put.value))
                }
                _ => None,
            }
        };
        let found = |spot, name: &str, value: &str| Some((spot, name.into(), value.into()));
        assert_eq!(
            place("GET / HTTP/1.1\nAuthorization: Bearer abcdef123", ""),
            found(Spot::Header, "Authorization", "Bearer {{t}}")
        );
        assert_eq!(
            place("GET / HTTP/1.1\nCookie: a=1; jwt=abcdef123", ""),
            found(Spot::Cookie, "jwt", "{{t}}")
        );
        assert_eq!(
            place("GET /?a=1&key=abcdef123 HTTP/1.1", ""),
            found(Spot::Parameter, "key", "{{t}}")
        );
        assert_eq!(
            place("POST / HTTP/1.1", "a=1&csrf=abcdef123"),
            found(Spot::Parameter, "csrf", "{{t}}")
        );
        assert_eq!(
            place("POST / HTTP/1.1", r#"{"a": {"csrf": "abcdef123"}}"#),
            found(Spot::Parameter, "csrf", "{{t}}")
        );
        assert_eq!(place("GET / HTTP/1.1", ""), None);
    }
}
