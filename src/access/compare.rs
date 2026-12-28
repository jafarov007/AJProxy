//! Whether two people get the same answer.

use std::collections::{BTreeMap, HashMap};

use crate::graphql::answer::{outcome, Outcome};
use crate::grpc;
use crate::net::body::decode_content;
use crate::net::message::{header, status_of};
use crate::net::Response;
use crate::session::Session;

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Everything that does not change by itself is the same.
    Same,
    /// How much of it is the same, in percent.
    Different(u8),
    Refused,
}

/// What the owner gets. Whatever differs between several answers to the same
/// request, such as times and tokens, says nothing.
pub struct Standard {
    status: u16,
    location: String,
    body: Body,
    /// There is only one answer, so nobody knows what changes by itself.
    is_single: bool,
    /// Its answers can tell of errors with any status.
    is_graphql: bool,
    /// Whether the owner gets everything.
    is_whole: bool,
}

/// Parts of a body that stay the same.
enum Body {
    /// Values by their path.
    Json(BTreeMap<String, String>),
    /// How often each word is there, and how many more there may be.
    Words(HashMap<String, usize>, usize),
}

impl Standard {
    /// `None` if the owner was refused, too.
    pub fn new(session: Option<&Session>, answers: &[&Response], is_graphql: bool) -> Option<Self> {
        let first = *answers.first()?;
        let is_bad =
            |answer: &&Response| status_of(&answer.head) >= 400 || is_over(session, answer);
        if answers.iter().any(is_bad) {
            return None;
        }
        let texts: Vec<String> = answers.iter().map(|answer| text_of(answer)).collect();
        let outcomes = answers.iter().zip(&texts);
        let outcomes = outcomes.map(|(answer, text)| outcome_of(answer, text, is_graphql));
        let worst = outcomes.max().unwrap_or(Outcome::Fine);
        if worst > Outcome::Partly {
            return None;
        }
        Some(Self {
            status: status_of(&first.head),
            location: location(first),
            body: Body::new(&texts),
            is_single: answers.len() == 1,
            is_graphql,
            is_whole: worst == Outcome::Fine,
        })
    }

    /// `session` is the one that got this answer.
    pub fn judge(&self, session: Option<&Session>, answer: &Response) -> Verdict {
        let status = status_of(&answer.head);
        let is_redirect = |status| (300..400).contains(&status);
        if (400..500).contains(&status) || is_over(session, answer) {
            return Verdict::Refused;
        }
        if is_redirect(status) {
            return match location(answer) == self.location {
                true => Verdict::Same,
                // Most pages send those away who may not see them.
                false => Verdict::Refused,
            };
        }
        let text = text_of(answer);
        let outcome = outcome_of(answer, &text, self.is_graphql);
        if outcome == Outcome::Refused {
            return Verdict::Refused;
        }
        let alike = self.body.alike(&text, self.is_single);
        // Other errors say nothing about rights.
        let is_like = status / 100 == self.status / 100
            && outcome != Outcome::Failed
            && !(self.is_whole && outcome == Outcome::Partly);
        let enough = if self.is_single { 90 } else { 100 };
        match is_like && alike >= enough {
            true => Verdict::Same,
            false => Verdict::Different(alike.min(99)),
        }
    }
}

fn is_over(session: Option<&Session>, answer: &Response) -> bool {
    session.is_some_and(|session| {
        session.ended.fits_head(&answer.head)
            || session.ended.needs_body() && session.ended.fits_body(&text_of(answer))
    })
}

/// Without the query, which often has the page to come back to.
fn location(answer: &Response) -> String {
    let address = header(&answer.head, "location").unwrap_or("");
    address.split('?').next().unwrap_or("").to_string()
}

/// What the answer itself says. GraphQL and gRPC have errors with any status.
fn outcome_of(answer: &Response, text: &str, is_graphql: bool) -> Outcome {
    match grpc::status(&answer.head, &answer.body) {
        Some(status) => status.outcome(),
        None if is_graphql => outcome(text),
        None => Outcome::Fine,
    }
}

fn text_of(answer: &Response) -> String {
    if let Some(text) = grpc::readable("", false, &answer.head, &answer.body) {
        return text;
    }
    let body = decode_content(&answer.head, &answer.body);
    String::from_utf8_lossy(body.as_deref().unwrap_or(&answer.body)).into_owned()
}

fn json_values(text: &str) -> Option<BTreeMap<String, String>> {
    fn walk(value: &serde_json::Value, path: &str, out: &mut BTreeMap<String, String>) {
        match value {
            serde_json::Value::Object(map) => {
                out.insert(format!("{path}{{}}"), map.len().to_string());
                for (key, value) in map {
                    walk(value, &format!("{path}.{key}"), out);
                }
            }
            serde_json::Value::Array(list) => {
                out.insert(format!("{path}[]"), list.len().to_string());
                for (i, value) in list.iter().enumerate() {
                    walk(value, &format!("{path}[{i}]"), out);
                }
            }
            value => drop(out.insert(path.to_string(), value.to_string())),
        }
    }

    let value: serde_json::Value = serde_json::from_str(text.trim()).ok()?;
    if !value.is_object() && !value.is_array() {
        return None;
    }
    let mut out = BTreeMap::new();
    walk(&value, "", &mut out);
    Some(out)
}

fn words(text: &str) -> HashMap<String, usize> {
    let mut words = HashMap::new();
    let parts = text.split(|c: char| c.is_whitespace() || "<>\"'=&;,".contains(c));
    for word in parts.filter(|word| !word.is_empty()) {
        *words.entry(word.to_string()).or_default() += 1;
    }
    words
}

fn common(a: &HashMap<String, usize>, b: &HashMap<String, usize>) -> usize {
    let counts = a
        .iter()
        .filter_map(|(word, count)| Some(count.min(b.get(word)?)));
    counts.sum()
}

fn percent(part: usize, whole: usize) -> u8 {
    match whole {
        0 => 100,
        whole => (part * 100 / whole) as u8,
    }
}

impl Body {
    fn new(texts: &[String]) -> Self {
        let json: Option<Vec<_>> = texts.iter().map(|text| json_values(text)).collect();
        if let Some(mut answers) = json {
            let mut stable = answers.remove(0);
            for other in answers {
                stable.retain(|path, value| other.get(path) == Some(value));
            }
            return Self::Json(stable);
        }
        let mut stable = words(&texts[0]);
        let size: usize = stable.values().sum();
        for other in &texts[1..] {
            let other = words(other);
            stable.retain(|word, count| {
                *count = (*count).min(other.get(word).copied().unwrap_or(0));
                *count > 0
            });
        }
        let changing = size - stable.values().sum::<usize>();
        Self::Words(stable, changing)
    }

    /// How much is there, in percent. All of it only if there is nothing
    /// else either.
    fn alike(&self, text: &str, is_single: bool) -> u8 {
        match self {
            Self::Json(stable) => {
                let Some(other) = json_values(text) else {
                    return 0;
                };
                let is_there = |(path, value): &(&String, &String)| match other.get(*path) {
                    Some(_) if is_single => true,
                    Some(found) => found == *value,
                    None => false,
                };
                percent(stable.iter().filter(is_there).count(), stable.len())
            }
            Self::Words(stable, changing) => {
                let other = words(text);
                let (own, found): (usize, usize) = (stable.values().sum(), other.values().sum());
                let both = common(stable, &other);
                // What changes may also have one word more or less.
                let usual = own + changing + changing.div_ceil(4);
                let extra = found.saturating_sub(usual);
                match (own, found) {
                    (0, 0) => 100,
                    // Nothing to compare with.
                    (0, _) if *changing > 0 && !is_single => 100 - percent(extra, found),
                    _ => percent(both, own + extra),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(status: &str, body: &str) -> Response {
        Response {
            head: format!("HTTP/1.1 {status}"),
            body: body.into(),
        }
    }

    fn judge(owner: &[&str], other: Response) -> Verdict {
        let answers: Vec<_> = owner.iter().map(|body| answer("200 OK", body)).collect();
        let answers: Vec<_> = answers.iter().collect();
        let session = Session::default();
        let standard = Standard::new(Some(&session), &answers, false).unwrap();
        standard.judge(Some(&session), &other)
    }

    #[test]
    fn changing_parts_are_no_alarm_and_no_excuse() {
        let owner = [
            r#"{"id":1042,"total":"129.95","time":1700000001,"trace":"a1"}"#,
            r#"{"id":1042,"total":"129.95","time":1700000009,"trace":"b7"}"#,
        ];
        let same = r#"{"trace":"zz", "time":1700000055,"id":1042,"total":"129.95"}"#;
        assert_eq!(judge(&owner, answer("200 OK", same)), Verdict::Same);
        let other = r#"{"id":7,"total":"5.00","time":1700000055,"trace":"zz"}"#;
        assert_eq!(
            judge(&owner, answer("200 OK", other)),
            Verdict::Different(33)
        );
        assert_eq!(
            judge(&owner, answer("200 OK", r#"{"error":"no"}"#)),
            Verdict::Different(0)
        );
        assert_eq!(
            judge(&owner, answer("200 OK", "nothing")),
            Verdict::Different(0)
        );

        let page = |time: &str, name: &str| {
            format!("<html><p>Order 1042 for {name}</p><p>Total 129.95 to Main Street 5</p><input value=\"{time}\"></html>")
        };
        let owner = [page("x1", "ada"), page("x2", "ada")];
        let owner = [owner[0].as_str(), owner[1].as_str()];
        assert_eq!(
            judge(&owner, answer("200 OK", &page("x3", "ada"))),
            Verdict::Same
        );
        let Verdict::Different(alike) = judge(&owner, answer("200 OK", &page("x3", "bob"))) else {
            panic!();
        };
        assert!(alike > 90, "{alike}");
        // The same page with something more is not the same.
        let more = page("x3", "ada") + "<b>and much more for admins only</b>";
        assert!(matches!(
            judge(&owner, answer("200 OK", &more)),
            Verdict::Different(_)
        ));
    }

    #[test]
    fn refusals_are_seen_in_every_form() {
        let owner = ["hello", "hello"];
        for status in ["401 X", "403 X", "404 X"] {
            assert_eq!(judge(&owner, answer(status, "hello")), Verdict::Refused);
        }
        let away = answer("302 Found\r\nLocation: /login?next=/a", "");
        assert_eq!(judge(&owner, away), Verdict::Refused);
        assert_eq!(
            judge(&owner, answer("500 X", "hello")),
            Verdict::Different(99)
        );
        let mut session = Session::default();
        session.ended.text = "sign in".into();
        let first = answer("200 OK", "hello");
        let standard = Standard::new(None, &[&first, &first], false).unwrap();
        let page = answer("200 OK", "Please sign in");
        assert_eq!(standard.judge(Some(&session), &page), Verdict::Refused);
        // Without a good answer there is nothing to compare with.
        let bad = answer("403 X", "");
        assert!(Standard::new(None, &[&first, &bad], false).is_none());
        assert!(Standard::new(Some(&session), &[&page], false).is_none());
    }

    #[test]
    fn redirects_and_empty_answers_can_be_the_same() {
        let to = |place: &str| answer(&format!("302 Found\r\nLocation: {place}"), "");
        let first = to("/orders/7?a=1");
        let standard = Standard::new(None, &[&first, &first], false).unwrap();
        assert_eq!(standard.judge(None, &to("/orders/7?a=2")), Verdict::Same);
        assert_eq!(standard.judge(None, &to("/login")), Verdict::Refused);
        let empty = answer("204 No Content", "");
        let standard = Standard::new(None, &[&empty, &empty], false).unwrap();
        assert_eq!(standard.judge(None, &empty), Verdict::Same);
    }

    #[test]
    fn a_single_answer_only_says_how_it_looks() {
        let owner = [r#"{"id":58213,"status":"accepted"}"#];
        let other = r#"{"id":58214,"status":"accepted"}"#;
        assert_eq!(judge(&owner, answer("200 OK", other)), Verdict::Same);
        let wrong = r#"{"error":"not yours"}"#;
        assert!(matches!(
            judge(&owner, answer("200 OK", wrong)),
            Verdict::Different(_)
        ));
    }

    #[test]
    fn graphql_refuses_with_200() {
        let answer = |body: &str| Response {
            head: "HTTP/1.1 200 OK\r\nContent-Type: application/json".into(),
            body: body.as_bytes().to_vec(),
        };
        let own = answer(r#"{"data":{"order":{"id":1,"total":5},"me":{"id":7}}}"#);
        let refusal = answer(r#"{"data":{"order":null},"errors":[{"message":"Not yours"}]}"#);
        let partly = answer(
            r#"{"data":{"order":{"id":1,"total":5},"me":null},"errors":[{"message":"No"}]}"#,
        );
        let broken = answer(
            r#"{"errors":[{"message":"boom","extensions":{"code":"INTERNAL_SERVER_ERROR"}}]}"#,
        );
        let standard = Standard::new(None, &[&own, &own], true).unwrap();
        assert_eq!(standard.judge(None, &own), Verdict::Same);
        assert_eq!(standard.judge(None, &refusal), Verdict::Refused);
        assert!(matches!(
            standard.judge(None, &partly),
            Verdict::Different(_)
        ));
        assert!(matches!(
            standard.judge(None, &broken),
            Verdict::Different(_)
        ));
        // Nobody can be compared with an owner who gets nothing.
        assert!(Standard::new(None, &[&refusal, &refusal], true).is_none());
        // An owner may always miss something.
        let standard = Standard::new(None, &[&partly, &partly], true).unwrap();
        assert_eq!(standard.judge(None, &partly), Verdict::Same);
        // Elsewhere such an answer is one like all others.
        assert!(Standard::new(None, &[&refusal], false).is_some());
    }
}
