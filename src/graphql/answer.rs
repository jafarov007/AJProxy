//! What an answer means. Most servers answer with 200 whatever happens, and
//! say what went wrong in the body.

use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    Fine,
    /// Some of what was asked for is missing.
    Partly,
    /// Nothing came, because of who asked or what was asked.
    Refused,
    /// Nothing came, because the server has a problem.
    Failed,
}

/// Several answers in one count as the worst of them if none is fine.
pub fn outcome(body: &str) -> Outcome {
    if !body.contains("\"errors\"") {
        return Outcome::Fine;
    }
    let one_or_more = match serde_json::from_str(body.trim()) {
        Ok(Value::Array(list)) => list,
        Ok(one) => vec![one],
        Err(_) => return Outcome::Fine,
    };
    let outcomes: Vec<_> = one_or_more.iter().map(of_one).collect();
    let worst = outcomes.iter().max().copied().unwrap_or(Outcome::Fine);
    let has_some = outcomes.iter().any(|own| *own <= Outcome::Partly);
    match has_some {
        true => worst.min(Outcome::Partly),
        false => worst,
    }
}

fn of_one(answer: &Value) -> Outcome {
    let errors = answer["errors"].as_array().map_or(&[][..], Vec::as_slice);
    if errors.is_empty() {
        return Outcome::Fine;
    }
    let mut data = answer["data"].as_object().into_iter().flatten();
    if data.any(|(_, value)| !value.is_null()) {
        return Outcome::Partly;
    }
    match errors.iter().all(is_own_fault) {
        true => Outcome::Failed,
        false => Outcome::Refused,
    }
}

/// Whether the server says that it has a problem itself. Some give this code
/// to everything, so the text may say otherwise.
fn is_own_fault(error: &Value) -> bool {
    const REFUSALS: [&str; 10] = [
        "auth",
        "forbidden",
        "permission",
        "denied",
        "not allowed",
        "log in",
        "login",
        "sign in",
        "access",
        "credential",
    ];
    let code = error["extensions"]["code"].as_str().unwrap_or_default();
    let text = error["message"].as_str().unwrap_or_default();
    let text = text.to_lowercase();
    code == "INTERNAL_SERVER_ERROR" && !REFUSALS.iter().any(|word| text.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_say_how_it_went() {
        let cases = [
            (r#"{"data":{"a":1}}"#, Outcome::Fine),
            (r#"{"data":{"a":1},"errors":[]}"#, Outcome::Fine),
            (r#"{"errors": "text"}"#, Outcome::Fine),
            (r#"not JSON with "errors""#, Outcome::Fine),
            (
                r#"{"data":{"a":1,"b":null},"errors":[{"message":"no"}]}"#,
                Outcome::Partly,
            ),
            (
                r#"{"data":{"b":null},"errors":[{"message":"no"}]}"#,
                Outcome::Refused,
            ),
            (
                r#"{"errors":[{"message":"Cannot query field"}]}"#,
                Outcome::Refused,
            ),
            (
                r#"{"data":null,"errors":[{"message":"boom","extensions":{"code":"INTERNAL_SERVER_ERROR"}}]}"#,
                Outcome::Failed,
            ),
            (
                r#"{"data":null,"errors":[{"message":"Not authorized","extensions":{"code":"INTERNAL_SERVER_ERROR"}}]}"#,
                Outcome::Refused,
            ),
            (r#"[{"data":{"a":1}},{"errors":[{}]}]"#, Outcome::Partly),
            (r#"[{"errors":[{}]},{"errors":[{}]}]"#, Outcome::Refused),
        ];
        for (body, expected) in cases {
            assert_eq!(outcome(body), expected, "{body}");
        }
    }
}
