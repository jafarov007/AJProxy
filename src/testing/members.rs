//! The part of the test site for members. It is as strict as real ones: the
//! login form has a value that belongs to the visitor, sessions can end, and
//! changes need a value that works once.

use std::collections::HashMap;
use std::sync::Mutex;

use crate::net::message::{header, Request};

#[derive(Default)]
pub struct Members {
    count: u32,
    /// The value of the login form for each visitor.
    visitors: HashMap<String, String>,
    /// The user of each session.
    sessions: HashMap<String, String>,
    /// The only value that a change may have now.
    once: Option<String>,
    is_closed: bool,
}

pub struct Reply {
    pub status: &'static str,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}

fn reply(status: &'static str, body: impl Into<String>) -> Reply {
    Reply {
        status,
        headers: vec![],
        body: body.into(),
    }
}

fn cookie(request: &Request, name: &str) -> String {
    let line = header(&request.head, "cookie").unwrap_or_default();
    let mut cookies = line.split("; ").filter_map(|cookie| cookie.split_once('='));
    let found = cookies.find(|(other, _)| *other == name);
    found.map_or(String::new(), |(_, value)| value.to_string())
}

fn form(request: &Request, name: &str) -> String {
    let pairs = url::form_urlencoded::parse(&request.body);
    let mut pairs = pairs.filter(|(other, _)| other == name);
    pairs
        .next()
        .map_or(String::new(), |(_, value)| value.into())
}

impl Members {
    /// Ends all sessions, as a restart of the server would.
    pub fn forget(members: &Mutex<Self>) {
        members.lock().unwrap().sessions.clear();
    }

    /// From now on, no login works.
    pub fn close(members: &Mutex<Self>) {
        let mut members = members.lock().unwrap();
        members.sessions.clear();
        members.is_closed = true;
    }

    pub fn respond(&mut self, request: &Request, parts: &[&str]) -> Reply {
        self.count += 1;
        let count = self.count;
        let is_post = request.method() == "POST";
        if let ["login"] = parts {
            if !is_post {
                // Characters that have to be encoded in a form.
                let value = format!("form+{count}/==");
                self.visitors.insert(count.to_string(), value.clone());
                let mut page = reply(
                    "200 OK",
                    format!("<form>\n<input name=\"csrf\" value=\"{value}\">\n</form>"),
                );
                page.headers.push(("Content-Type", "text/html".into()));
                let cookie = format!("visit={count}; Path=/members");
                page.headers.push(("Set-Cookie", cookie));
                return page;
            }
            let known = self.visitors.remove(&cookie(request, "visit"));
            if known.is_none_or(|value| value != form(request, "csrf")) {
                return reply("400 Bad Request", "this form is too old");
            }
            if form(request, "pw") != "secret" || self.is_closed {
                return reply("401 Unauthorized", "wrong password");
            }
            let user = form(request, "user");
            self.sessions.insert(count.to_string(), user);
            let mut page = reply(
                "200 OK",
                format!(r#"{{"data":{{"token":"T-member-{count}"}}}}"#),
            );
            page.headers
                .push(("Content-Type", "application/json".into()));
            let cookie = format!("sid={count}; Path=/; HttpOnly");
            page.headers.push(("Set-Cookie", cookie));
            return page;
        }
        if let ["graphql"] = parts {
            let user = self.sessions.get(&cookie(request, "sid"));
            let text = super::orders_graphql::answer(user.map(String::as_str), request);
            let mut page = reply("200 OK", text);
            page.headers
                .push(("Content-Type", "application/json".into()));
            return page;
        }
        // Differs every time, as in real answers.
        let trace = format!(
            r#""time":{},"trace":"{:x}""#,
            1_700_000_000 + count,
            count * 7919
        );
        if let ["news"] = parts {
            return reply("200 OK", format!(r#"{{"news":["for everybody"],{trace}}}"#));
        }
        let bearer = header(&request.head, "authorization").unwrap_or_default();
        let bearer = bearer.strip_prefix("Bearer T-member-").unwrap_or_default();
        let id = match parts {
            ["api", ..] => bearer.to_string(),
            _ => cookie(request, "sid"),
        };
        let Some(user) = self.sessions.get(&id).cloned() else {
            return match parts {
                ["page", ..] => {
                    let mut page = reply("302 Found", "");
                    page.headers
                        .push(("Location", "/members/login?back=1".into()));
                    page
                }
                ["soft", ..] => reply("200 OK", "<p>Please sign in first</p>"),
                _ => reply("401 Unauthorized", "who are you?"),
            };
        };
        match parts {
            ["boss", ..] => reply("401 Unauthorized", "only for the boss"),
            ["once"] => {
                let value = format!("once-{count}");
                self.once = Some(value.clone());
                reply("200 OK", format!(r#"{{"csrf":"{value}"}}"#))
            }
            // Forgets to look whose order it is.
            ["orders", id] => reply(
                "200 OK",
                format!(
                    r#"{{"id":"{id}","owner":"ada","street":"Main Street 5","total":"129.95",{trace}}}"#
                ),
            ),
            ["invoices", _] if user != "ada" => reply("403 Forbidden", "not yours"),
            ["invoices", id] => reply("200 OK", format!(r#"{{"invoice":"{id}",{trace}}}"#)),
            ["profile"] => reply(
                "200 OK",
                format!(r#"{{"name":"{user}","mail":"{user}@acme.test","plan":"free",{trace}}}"#),
            ),
            ["change"] => {
                let sent = match header(&request.head, "x-csrf") {
                    Some(value) => value.to_string(),
                    None => form(request, "csrf"),
                };
                match self.once.take().is_some_and(|value| value == sent) {
                    true => reply("200 OK", format!("changed by {user}")),
                    false => reply("403 Forbidden", "this value was used before"),
                }
            }
            _ => reply(
                "200 OK",
                format!("hello {user}, this is {}", parts.join("/")),
            ),
        }
    }
}
