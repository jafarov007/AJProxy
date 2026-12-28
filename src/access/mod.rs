//! Sends requests as different people, to find out who gets what does not
//! belong to them.

mod compare;

pub use compare::{Standard, Verdict};

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::graphql::{self, Operation};
use crate::grpc;
use crate::models::{Scope, Target};
use crate::net::message::{remove_header, set_header, split_text, Request};
use crate::net::{Client, Draft, Response};
use crate::session::{self, Live, Origin, Put, Session, Spot};

const TIMEOUT: Duration = Duration::from_secs(30);
const WORKERS: usize = 4;
/// Of a body, more is not kept for the screen.
const MOST_KEPT: usize = 512 * 1024;
/// Headers that only say who somebody is.
const WHO: [&str; 7] = [
    "Cookie",
    "Authorization",
    "X-Auth-Token",
    "X-Access-Token",
    "X-Session-Token",
    "X-CSRF-Token",
    "X-XSRF-Token",
];

/// A request to test.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Case {
    pub id: u32,
    pub target: Target,
    pub draft: Draft,
    /// What the owner got when it was recorded.
    pub answer: Option<String>,
    pub is_on: bool,
    #[serde(skip)]
    operations: OnceLock<Vec<Operation>>,
}

impl Case {
    /// Requests that may change something wait until somebody chooses them.
    pub fn new(id: u32, target: Target, draft: Draft, answer: Option<String>) -> Self {
        let answer = answer.filter(|text| text.len() <= MOST_KEPT);
        let mut case = Self {
            id,
            target,
            draft,
            answer,
            is_on: false,
            operations: OnceLock::new(),
        };
        case.is_on = !case.may_change();
        case
    }

    fn line(&self) -> (&str, &str) {
        let mut words = self.draft.text.split_whitespace();
        (words.next().unwrap_or(""), words.next().unwrap_or("/"))
    }

    pub fn method(&self) -> &str {
        self.line().0
    }

    pub fn path(&self) -> &str {
        self.line().1
    }

    pub fn may_change(&self) -> bool {
        let asks = self.operations();
        match asks.is_empty() || asks.iter().any(|own| own.kind.is_none()) {
            true => may_change(self.method(), self.path()),
            // All of them go to the same path with POST.
            false => asks.iter().any(Operation::may_change),
        }
    }

    /// What it asks for in GraphQL.
    pub fn operations(&self) -> &[Operation] {
        self.operations.get_or_init(|| {
            let request = self.draft.to_request();
            let parts = graphql::read(&request.head, &request.body);
            parts.into_iter().map(|part| part.operation).collect()
        })
    }
}

/// Whether a request could change data, or end the session of its sender.
pub fn may_change(method: &str, path: &str) -> bool {
    !matches!(method, "GET" | "HEAD" | "OPTIONS") || word_of_change(path).is_some()
}

/// A word in an address or on a link that stands for a change.
pub fn word_of_change(text: &str) -> Option<String> {
    const STARTS: [&str; 16] = [
        "logout",
        "logoff",
        "signout",
        "delete",
        "remove",
        "destroy",
        "cancel",
        "revoke",
        "reset",
        "disable",
        "unsubscribe",
        "terminate",
        "cikis",
        "iptal",
        "kaldir",
        "sifirla",
    ];
    // Too short to be only the start of a word.
    const WORDS: [&str; 4] = ["sil", "silme", "trash", "oturumukapat"];

    let text = plain(text).replace(['-', '_'], "");
    let mut words = text.split(|c: char| !c.is_ascii_alphanumeric());
    let is_change =
        |word: &&str| WORDS.contains(word) || STARTS.iter().any(|start| word.starts_with(start));
    words.find(is_change).map(String::from)
}

/// Small letters without the marks of Turkish, and without `%20` and the like.
pub fn plain(text: &str) -> String {
    let text = percent_encoding::percent_decode_str(text).decode_utf8_lossy();
    let letters = text.to_lowercase();
    let letters = letters.chars().filter(|c| *c != '\u{307}');
    letters
        .map(|c| match c {
            'ç' => 'c',
            'ğ' => 'g',
            'ı' => 'i',
            'ö' => 'o',
            'ş' => 's',
            'ü' => 'u',
            other => other,
        })
        .collect()
}

/// Somebody who sends requests.
#[derive(Clone)]
pub enum Person {
    Session(Arc<Live>),
    Nobody,
}

impl Person {
    fn session(&self) -> Option<Arc<Session>> {
        match self {
            Self::Session(live) => Some(live.session()),
            Self::Nobody => None,
        }
    }
}

pub struct Plan {
    pub cases: Vec<Case>,
    /// The first one is the owner.
    pub people: Vec<Person>,
    /// Origins that get nothing.
    pub scope: Scope,
}

/// What somebody got.
pub struct Answer {
    pub result: Result<Response, String>,
    /// `None` for the owner, and if there was nothing to compare with.
    pub verdict: Option<Verdict>,
    pub duration: Duration,
}

impl Answer {
    pub fn status(&self) -> u16 {
        self.result.as_ref().map_or(0, Response::status)
    }
}

pub struct Row {
    pub case: u32,
    /// By person.
    pub answers: Vec<Answer>,
    /// Why nothing was sent.
    pub skipped: Option<String>,
}

impl Row {
    fn is_same(&self, person: usize) -> bool {
        let verdict = self.answers.get(person).and_then(|a| a.verdict.as_ref());
        verdict == Some(&Verdict::Same)
    }

    /// Whether even those without a session get the same.
    pub fn is_public(&self, people: &[Option<u32>]) -> bool {
        let nobody = people.iter().position(Option::is_none);
        nobody.is_some_and(|nobody| self.is_same(nobody))
    }

    /// Whether somebody gets what is only for the owner.
    pub fn is_open(&self, people: &[Option<u32>]) -> bool {
        !self.is_public(people) && (1..self.answers.len()).any(|person| self.is_same(person))
    }
}

/// Takes away what says who the sender of the recorded request was.
fn anonymous(mut request: Request, people: &[Person]) -> Request {
    for name in WHO.iter().chain(&["If-None-Match", "If-Modified-Since"]) {
        remove_header(&mut request.head, name);
    }
    for session in people.iter().filter_map(Person::session) {
        for put in &session.puts {
            match put.spot {
                Spot::Header => remove_header(&mut request.head, put.name.trim()),
                Spot::Cookie => {}
                Spot::Parameter => {
                    let empty = Put {
                        value: String::new(),
                        ..put.clone()
                    };
                    empty.apply(&mut request, &Default::default());
                }
            }
        }
    }
    request
}

fn send(client: &Client, person: &Person, target: &Target, request: &Request) -> Answer {
    let started = Instant::now();
    let session = match person {
        Person::Session(live) => Some(&**live),
        Person::Nobody => None,
    };
    let (result, _) = session::send(session, Origin::Access, client, target, request);
    Answer {
        result: result.map_err(|error| error.to_string()),
        verdict: None,
        duration: started.elapsed(),
    }
}

/// Sends one request as everybody.
fn test(client: &Client, plan: &Plan, case: &Case) -> Row {
    let mut row = Row {
        case: case.id,
        answers: vec![],
        skipped: None,
    };
    if !plan.scope.allows(&case.target) {
        row.skipped = Some("out of scope".into());
        return row;
    }
    // Values must not get to servers that they are not for.
    let stranger = plan.people.iter().filter_map(Person::session);
    let mut stranger = stranger.filter(|session| !session.fits_host(&case.target));
    if let Some(session) = stranger.next() {
        row.skipped = Some(format!("“{}” is not for this host", session.name));
        return row;
    }
    let mut request = case.draft.to_request();
    request.fix_content_length();
    let request = anonymous(request, &plan.people);
    let Some((owner, others)) = plan.people.split_first() else {
        return row;
    };
    let owner_session = owner.session();
    // Calls that went wrong are nothing to compare with.
    let recorded = case
        .answer
        .as_deref()
        .filter(|text| !grpc::tells_of_error(text));
    let recorded = recorded.map(|text| {
        let (head, body) = split_text(text);
        // As shown, so without the encodings of its transfer.
        let mut head = head.to_string();
        remove_header(&mut head, "Content-Encoding");
        if grpc::is_one(&head) {
            set_header(&mut head, "Content-Type", "text/plain");
        }
        Response {
            head,
            body: body.as_bytes().to_vec(),
        }
    });
    let mut own = vec![];
    if !case.may_change() {
        // Twice, to see what changes by itself.
        own = vec![
            send(client, owner, &case.target, &request),
            send(client, owner, &case.target, &request),
        ];
    } else if let Some(recorded) = recorded {
        // Once more would be once too often.
        own.push(Answer {
            result: Ok(recorded),
            verdict: None,
            duration: Duration::ZERO,
        });
    }
    let known: Option<Vec<&Response>> = own.iter().map(|a| a.result.as_ref().ok()).collect();
    let asks_graphql = !case.operations().is_empty();
    let standard =
        known.and_then(|known| Standard::new(owner_session.as_deref(), &known, asks_graphql));
    let judged = others.iter().map(|person| {
        let mut answer = send(client, person, &case.target, &request);
        let session = person.session();
        answer.verdict = match (&standard, &answer.result) {
            (Some(standard), Ok(response)) => Some(standard.judge(session.as_deref(), response)),
            _ => None,
        };
        answer
    });
    let judged: Vec<Answer> = judged.collect();
    let missing = || Answer {
        result: Err("There is no recorded answer".into()),
        verdict: None,
        duration: Duration::ZERO,
    };
    row.answers
        .push(own.into_iter().next().unwrap_or_else(missing));
    row.answers.extend(judged);
    for answer in &mut row.answers {
        if let Ok(response) = &mut answer.result {
            response.body.truncate(MOST_KEPT);
        }
    }
    row
}

/// A running test. Dropping it stops the workers.
pub struct Run {
    pub total: usize,
    rows: Receiver<Row>,
    stop: Arc<AtomicBool>,
}

impl Run {
    pub fn start(plan: Plan, wake: impl Fn() + Clone + Send + 'static) -> Self {
        let total = plan.cases.len();
        let (plan, next) = (Arc::new(plan), Arc::new(AtomicUsize::new(0)));
        let stop = Arc::new(AtomicBool::new(false));
        let (sender, rows) = channel();
        for _ in 0..WORKERS.min(total) {
            let (plan, next, stop) = (plan.clone(), next.clone(), stop.clone());
            let (sender, wake) = (sender.clone(), wake.clone());
            std::thread::spawn(move || {
                work(&plan, &next, &stop, &sender, &wake);
                drop(sender);
                wake();
            });
        }
        Self { total, rows, stop }
    }

    /// Finished rows since the last call, and whether more will follow.
    pub fn poll(&self) -> (Vec<Row>, bool) {
        let mut rows = vec![];
        loop {
            match self.rows.try_recv() {
                Ok(row) => rows.push(row),
                Err(TryRecvError::Empty) => return (rows, true),
                Err(TryRecvError::Disconnected) => return (rows, false),
            }
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn work(plan: &Plan, next: &AtomicUsize, stop: &AtomicBool, sender: &Sender<Row>, wake: &dyn Fn()) {
    let client = Client::new(TIMEOUT);
    while !stop.load(Ordering::Relaxed) {
        let Some(case) = plan.cases.get(next.fetch_add(1, Ordering::Relaxed)) else {
            return;
        };
        if sender.send(test(&client, plan, case)).is_err() {
            return;
        }
        wake();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_that_change_something_wait() {
        for (method, path) in [
            ("POST", "/a"),
            ("DELETE", "/a"),
            ("GET", "/account/logout"),
            ("GET", "/users/7/delete?x=1"),
            ("GET", "/index.php?action=remove_user"),
            ("GET", "/log-out"),
            ("GET", "/uye/%C3%A7%C4%B1k%C4%B1%C5%9F"),
            ("GET", "/sepet?islem=sil"),
            ("PATCH", "/"),
        ] {
            assert!(may_change(method, path), "{method} {path}");
        }
        for path in [
            "/",
            "/orders/7",
            "/undeleted-items",
            "/silver",
            "/api/presets?x=preset",
        ] {
            assert!(!may_change("GET", path), "{path}");
        }
    }

    #[test]
    fn nothing_of_the_recorded_sender_stays() {
        let session = Session {
            puts: vec![
                Put {
                    spot: Spot::Header,
                    name: "X-Key".into(),
                    value: "k".into(),
                },
                Put {
                    spot: Spot::Parameter,
                    name: "csrf".into(),
                    value: "c".into(),
                },
            ],
            ..Default::default()
        };
        let people = [
            Person::Session(Arc::new(Live::new(session))),
            Person::Nobody,
        ];
        let request = Request {
            head: "GET /?a=1&csrf=ada HTTP/1.1\r\nHost: x\r\ncookie: s=1\r\nauthorization: Bearer ada\r\nx-key: ada\r\nAccept: b".into(),
            body: vec![],
        };
        assert_eq!(
            anonymous(request, &people).head,
            "GET /?a=1&csrf= HTTP/1.1\r\nHost: x\r\nAccept: b"
        );
    }
}
