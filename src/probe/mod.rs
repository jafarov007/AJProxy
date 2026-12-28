//! Changes the values of one request that somebody has chosen, and looks for
//! signs of known problems in the answers.
//!
//! It only sends what cannot do harm by itself, never more than was announced,
//! and asks right before every single request whether the host is allowed.

pub mod checks;
pub mod places;

use std::collections::BTreeSet;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use url::Url;

pub use checks::Check;
pub use places::{Kind, Place};

use crate::access::Case;
use crate::crawler::is_allowed;
use crate::models::{Scope, Target};
use crate::net::message::{header, Request};
use crate::net::{Client, Draft, Response};
use crate::scanner::excerpt::{self, Excerpt};
use crate::session::{self, Live, Origin};
use checks::Hit;

const TIMEOUT: Duration = Duration::from_secs(30);
/// Servers that ask to wait longer do not want to be tested now.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// So many times in a row before it gives up.
const MOST_FAILURES: usize = 3;
/// The request is sent so often without any change, to see what is there
/// anyway.
const UNCHANGED: usize = 2;
/// So many requests are sent again after their session has ended.
const REPEATS: usize = 3;
const PAUSE: Duration = match cfg!(test) {
    true => Duration::from_millis(100),
    false => Duration::from_secs(5),
};

/// What is tested, and how.
#[derive(Clone)]
pub struct Plan {
    pub target: Target,
    pub draft: Draft,
    pub places: Vec<Place>,
    pub checks: Vec<Check>,
    pub per_second: f64,
    /// Somebody has agreed that the request may change something each time.
    pub allows_change: bool,
}

impl Plan {
    pub fn new(target: Target, draft: Draft) -> Self {
        let places = places::find(&draft.text);
        Self {
            target,
            places,
            draft,
            checks: Check::ALL.to_vec(),
            per_second: 2.0,
            allows_change: false,
        }
    }

    /// Why nothing may be sent, or nothing useful.
    pub fn refusal(&self, scope: &Scope) -> Option<&'static str> {
        let request = self.draft.to_request();
        Some(match () {
            _ if header(&request.head, "upgrade").is_some() => {
                "This request opens a WebSocket, which cannot be scanned"
            }
            _ if self.places.is_empty() => "The request has no value that could be changed",
            _ if self.most() == 0 => "Choose a value and a check first",
            _ if !is_allowed(scope, &self.target) => "Allow the site first",
            _ if self.may_change() && !self.allows_change => {
                "Agree first that the request may change something"
            }
            _ => return None,
        })
    }

    /// So many requests at most. What a session sends to log in comes on top.
    pub fn most(&self) -> usize {
        let places = self.places.iter().filter(|place| place.is_on).count();
        let each: usize = self.checks.iter().map(|check| check.most()).sum();
        match places * each {
            0 => 0,
            changed if self.session().is_some() => changed + UNCHANGED + REPEATS,
            changed => changed + UNCHANGED,
        }
    }

    /// Whether sending it could change something at the server.
    pub fn may_change(&self) -> bool {
        Case::new(0, self.target.clone(), self.draft.clone(), None).may_change()
    }

    pub fn session(&self) -> Option<Arc<Live>> {
        session::for_request(Origin::Intruder, &self.target)
    }

    fn address(&self) -> Option<Url> {
        let request = self.draft.to_request();
        Url::parse(&self.target.url())
            .ok()?
            .join(request.target())
            .ok()
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Finding {
    pub check: Check,
    pub is_sure: bool,
    pub method: String,
    pub url: String,
    /// The name of the value, and where it is.
    pub place: String,
    pub kind: Kind,
    /// What was sent there.
    pub sent: String,
    /// The line of the request where that is.
    pub sent_line: usize,
    pub note: String,
    /// The part of the answer that shows it, and its line.
    pub answer: String,
    pub line: Option<usize>,
    pub status: u16,
    pub target: Target,
    pub draft: Draft,
}

impl Finding {
    /// The same finding of another scan has the same.
    pub fn key(&self) -> String {
        let path = self.url.split('?').next().unwrap_or_default();
        format!(
            "{:?} {} {path} {:?} {}",
            self.check, self.method, self.kind, self.place
        )
    }

    pub fn as_markdown(&self) -> String {
        let sure = if self.is_sure {
            ""
        } else {
            ", to be checked by hand"
        };
        format!(
            "## {}\n\n- Severity: {}{sure}\n- Request: `{} {}`\n- Value: {} ({})\n- Sent: `{}`\n\n{}\n\n{}\n\n**What helps:** {}\n\n```http\n{}\n```\n",
            self.check.title(),
            self.check.severity(),
            self.method,
            self.url,
            self.place,
            self.kind.title(),
            self.sent.replace('`', "'"),
            self.check.why(),
            self.note,
            self.check.fix(),
            self.answer.trim_end(),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Finished,
    Stopped,
    NotAllowed,
    /// The server does not want to be tested now, or cannot be reached.
    Refused(String),
    Session(String),
}

impl End {
    pub fn text(&self) -> String {
        match self {
            Self::Finished => "Finished".into(),
            Self::Stopped => "Stopped".into(),
            Self::NotAllowed => "Stopped, as the site is out of scope".into(),
            Self::Refused(why) | Self::Session(why) => why.clone(),
        }
    }

    pub fn is_problem(&self) -> bool {
        !matches!(self, Self::Finished | Self::Stopped)
    }
}

#[derive(Default)]
pub struct State {
    pub sent: usize,
    /// Values that all checks are through with.
    pub done: usize,
    pub now: String,
    /// The status that the request has without any change.
    pub status: u16,
    /// Answers that could not be used, as they did not come or were a refusal
    /// to answer so fast.
    pub without_answer: usize,
    pub findings: Vec<Finding>,
    pub end: Option<End>,
}

struct Shared {
    state: Mutex<State>,
    scope: Mutex<Scope>,
    stop: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A scan at work. Dropping it stops it.
pub struct Scan {
    pub plan: Plan,
    shared: Arc<Shared>,
}

impl Scan {
    pub fn start(plan: Plan, scope: &Scope) -> Self {
        let scan = Self::prepare(plan, scope);
        let (own, state) = (scan.plan.clone(), scan.shared.clone());
        std::thread::spawn(move || {
            let end = Worker::new(&own, &state).work();
            lock(&state.state).end.get_or_insert(end);
            crate::wake::wake_ui();
        });
        scan
    }

    /// Without anybody who works on it.
    pub fn prepare(plan: Plan, scope: &Scope) -> Self {
        let shared = Shared {
            state: Mutex::default(),
            scope: Mutex::new(scope.clone()),
            stop: AtomicBool::new(false),
        };
        Self {
            plan,
            shared: Arc::new(shared),
        }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.shared.state)
    }

    pub fn is_running(&self) -> bool {
        self.state().end.is_none()
    }

    /// Nothing is sent after this returns, but for what is on its way.
    pub fn stop(&self) {
        // Whoever sends has the lock, so nothing can slip through.
        let mut state = self.state();
        self.shared.stop.store(true, Ordering::SeqCst);
        state.end.get_or_insert(End::Stopped);
    }

    /// Takes over a change of what may be tested.
    pub fn follow(&self, scope: &Scope) {
        let mut own = lock(&self.shared.scope);
        if *own != *scope {
            own.clone_from(scope);
        }
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }
}

/// A word that is in no page by chance.
fn word() -> String {
    let mut bytes = [0; 5];
    if openssl::rand::rand_bytes(&mut bytes).is_err() {
        bytes = (std::process::id() as u64 * 6_700_417).to_le_bytes()[..5]
            .try_into()
            .unwrap_or_default();
    }
    format!("zq{}", hex::encode(bytes))
}

fn random() -> usize {
    let mut bytes = [0; 4];
    // Without luck it is only easier to foresee.
    let _ = openssl::rand::rand_bytes(&mut bytes);
    u32::from_le_bytes(bytes) as usize
}

fn number() -> u32 {
    1000 + (random() % 8000) as u32
}

/// Twice true and twice false. A page that changes from request to request
/// does not do so in the same order.
fn any_order() -> [bool; 4] {
    let mut order = [true, true, false, false];
    for i in (1..order.len()).rev() {
        order.swap(i, random() % (i + 1));
    }
    order
}

/// A request that was sent, and its answer.
struct Asked {
    /// What was written into the place.
    value: String,
    draft: Draft,
    answer: Response,
}

struct Worker<'a> {
    plan: &'a Plan,
    shared: &'a Shared,
    session: Option<Arc<Live>>,
    most: usize,
    interval: Duration,
    next: Instant,
    failures: usize,
    /// How often the session has ended.
    ends: usize,
}

type Step<T> = Result<T, End>;

impl<'a> Worker<'a> {
    fn new(plan: &'a Plan, shared: &'a Shared) -> Self {
        Self {
            plan,
            shared,
            session: plan.session(),
            most: plan.most(),
            interval: Duration::from_secs_f64(1.0 / plan.per_second.clamp(0.05, 50.0)),
            next: Instant::now(),
            failures: 0,
            ends: 0,
        }
    }

    fn work(&mut self) -> End {
        self.scan().err().unwrap_or(End::Finished)
    }

    fn scan(&mut self) -> Step<()> {
        if let Some(reason) = self.plan.refusal(&lock(&self.shared.scope)) {
            return Err(End::Refused(reason.into()));
        }
        let mut errors = BTreeSet::new();
        let mut usual = vec![];
        self.now("The request without a change");
        for _ in 0..UNCHANGED {
            let Some(answer) = self.send(&self.plan.draft)? else {
                continue;
            };
            lock(&self.shared.state).status = answer.status();
            errors.extend(checks::database_errors(&answer));
            usual.push(answer);
        }
        if lock(&self.shared.state).status == 0 {
            // Without it nobody knows what a change is.
            let text = "Stopped, as the request without a change got no answer";
            return Err(End::Refused(text.into()));
        }
        let plan = self.plan;
        for place in plan.places.iter().filter(|place| place.is_on) {
            let mut is_known = false;
            for check in &plan.checks {
                self.now(&format!("{}: {}", place.name, check.title()));
                let found = match check {
                    Check::Reflection => self.reflection(place)?,
                    Check::Redirect => self.redirect(place)?,
                    Check::Database => self.database(place, &errors)?,
                    // The error has told the same already.
                    Check::Condition if is_known => None,
                    Check::Condition => self.condition(place, &usual)?,
                    Check::File => self.file(place, &usual)?,
                    Check::Template => self.template(place)?,
                };
                if let Some((asked, hit)) = found {
                    is_known |= *check == Check::Database;
                    let finding = self.finding(*check, place, asked, hit);
                    lock(&self.shared.state).findings.push(finding);
                }
            }
            lock(&self.shared.state).done += 1;
        }
        Ok(())
    }

    fn now(&self, text: &str) {
        lock(&self.shared.state).now = text.to_string();
        crate::wake::wake_ui();
    }

    fn reflection(&mut self, place: &Place) -> Step<Option<(Asked, Hit)>> {
        let mut last = None;
        // The second word shows that it was no accident.
        for _ in 0..2 {
            let word = word();
            let Some(asked) = self.ask(place, checks::tag(&word))? else {
                return Ok(None);
            };
            let Some(hit) = checks::reflection(&asked.answer, &word) else {
                return Ok(None);
            };
            last = Some((asked, hit));
        }
        Ok(last)
    }

    fn redirect(&mut self, place: &Place) -> Step<Option<(Asked, Hit)>> {
        let Some(address) = self.plan.address() else {
            return Ok(None);
        };
        for scheme in ["https://", "//"] {
            let host = checks::nowhere(&word());
            let Some(asked) = self.ask(place, format!("{scheme}{host}/"))? else {
                return Ok(None);
            };
            if checks::redirect(&asked.answer, &address, &host).is_none() {
                continue;
            }
            let host = checks::nowhere(&word());
            let Some(asked) = self.ask(place, format!("{scheme}{host}/"))? else {
                return Ok(None);
            };
            let hit = checks::redirect(&asked.answer, &address, &host);
            return Ok(hit.map(|hit| (asked, hit)));
        }
        Ok(None)
    }

    fn database(&mut self, place: &Place, usual: &BTreeSet<String>) -> Step<Option<(Asked, Hit)>> {
        let value = place.value(&self.plan.draft.text);
        let one = format!("{value}'");
        let new = |asked: &Asked| {
            let errors = checks::database_errors(&asked.answer);
            errors.into_iter().find(|error| !usual.contains(error))
        };
        let Some(first) = self.ask(place, one.clone())? else {
            return Ok(None);
        };
        if new(&first).is_none() {
            return Ok(None);
        }
        // Two quotes are one that belongs to the text.
        let Some(second) = self.ask(place, format!("{value}''"))? else {
            return Ok(None);
        };
        let is_sure = new(&second).is_none();
        let Some(third) = self.ask(place, one)? else {
            return Ok(None);
        };
        Ok(new(&third).map(|evidence| {
            let note = match is_sure {
                true => "The error comes with one quote, and is gone with two.",
                false => "The error comes with one quote and also with two, so the value may be used as a number, or any mistake leads to it.",
            };
            let hit = Hit {
                evidence,
                note: note.into(),
                is_sure,
            };
            (third, hit)
        }))
    }

    fn condition(&mut self, place: &Place, usual: &[Response]) -> Step<Option<(Asked, Hit)>> {
        let value = place.value(&self.plan.draft.text);
        // Without two answers nobody knows what changes by itself.
        let [first, second] = usual else {
            return Ok(None);
        };
        let own = |answer| checks::pieces(answer, &value, &value);
        let usual: BTreeSet<_> = &own(first) & &own(second);
        let is_number = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
        for is_text in [false, true] {
            if !is_text && !is_number {
                continue;
            }
            // What is missing each time the condition is false.
            let mut missing: Option<BTreeSet<String>> = None;
            let mut last = None;
            let mut order = vec![true, false];
            order.extend(any_order());
            for (i, is_true) in order.into_iter().enumerate() {
                let sent = checks::condition(&value, is_text, is_true, number());
                let Some(asked) = self.ask(place, sent)? else {
                    return Ok(None);
                };
                let now = checks::pieces(&asked.answer, &asked.value, &value);
                let lost = &usual - &now;
                if is_true && lost.is_empty() {
                    continue;
                }
                let lost = match &missing {
                    Some(before) => before & &lost,
                    None => lost,
                };
                if is_true || lost.is_empty() {
                    match i {
                        // It is no part of a query in this way.
                        0 | 1 => break,
                        // The page changes by itself.
                        _ => return Ok(None),
                    }
                }
                missing = Some(lost);
                last = Some(asked);
            }
            let (Some(asked), Some(missing)) = (last, missing) else {
                continue;
            };
            // The longest says the most to people.
            let lost = missing.iter().max_by_key(|piece| piece.len());
            let lost: String = lost
                .into_iter()
                .flat_map(|own| own.chars().take(80))
                .collect();
            let now = checks::pieces(&asked.answer, &asked.value, &value);
            let new = now
                .difference(&usual)
                .find(|own| !own.starts_with("Status"));
            let hit = Hit {
                evidence: new.cloned().unwrap_or_default(),
                note: format!("With a true condition the answer stays the same. With a false one, as here, “{lost}” is missing."),
                is_sure: true,
            };
            return Ok(Some((asked, hit)));
        }
        Ok(None)
    }

    fn file(&mut self, place: &Place, usual: &[Response]) -> Step<Option<(Asked, Hit)>> {
        // Such as a page about these files.
        if usual.iter().any(|answer| checks::file(answer).is_some()) {
            return Ok(None);
        }
        for way in checks::FILES {
            let Some(asked) = self.ask(place, way.into())? else {
                return Ok(None);
            };
            if checks::file(&asked.answer).is_none() {
                continue;
            }
            let Some(other) = self.ask(place, format!("{way}-{}", word()))? else {
                return Ok(None);
            };
            if checks::file(&other.answer).is_some() {
                return Ok(None);
            }
            let Some(asked) = self.ask(place, way.into())? else {
                return Ok(None);
            };
            return Ok(checks::file(&asked.answer).map(|hit| (asked, hit)));
        }
        Ok(None)
    }

    fn template(&mut self, place: &Place) -> Step<Option<(Asked, Hit)>> {
        let mut last = None;
        for _ in 0..2 {
            let (word, a, b) = (word(), number(), number());
            let Some(asked) = self.ask(place, checks::sum(&word, a, b))? else {
                return Ok(None);
            };
            let Some(hit) = checks::template(&asked.answer, &word, a, b) else {
                return Ok(None);
            };
            last = Some((asked, hit));
        }
        Ok(last)
    }

    fn finding(&self, check: Check, place: &Place, asked: Asked, hit: Hit) -> Finding {
        let request = asked.draft.to_request();
        let text = checks::text_of(&asked.answer);
        let part: Excerpt = excerpt::of(&asked.answer.head, text.as_bytes(), &hit.evidence);
        Finding {
            check,
            is_sure: hit.is_sure,
            method: request.method().to_string(),
            url: format!(
                "{}{}",
                self.plan.target.url(),
                self.plan.draft.to_request().target()
            ),
            place: place.name.clone(),
            kind: place.kind,
            sent_line: 1 + asked.draft.text[..place.start()].matches('\n').count(),
            sent: asked.value,
            note: hit.note,
            answer: part.text,
            line: part.line,
            status: asked.answer.status(),
            target: self.plan.target.clone(),
            draft: asked.draft,
        }
    }

    /// `None` if there was no answer that says anything.
    fn ask(&mut self, place: &Place, value: String) -> Step<Option<Asked>> {
        let mut draft = self.plan.draft.clone();
        draft.text = place.put(&draft.text, &value);
        let answer = self.send(&draft)?;
        Ok(answer.map(|answer| Asked {
            value,
            draft,
            answer,
        }))
    }

    /// Everything that is sent goes through here.
    fn send(&mut self, draft: &Draft) -> Step<Option<Response>> {
        while Instant::now() < self.next {
            if self.shared.stop.load(Ordering::SeqCst) {
                return Err(End::Stopped);
            }
            let left = self.next.saturating_duration_since(Instant::now());
            std::thread::sleep(left.min(Duration::from_millis(20)));
        }
        let mut request = draft.to_request();
        request.fix_content_length();
        self.may_send()?;
        self.next = Instant::now() + self.interval;
        let target = &self.plan.target;
        // A session may take its time to log in, and may send it twice.
        let send = |request: &Request| match self.count() {
            // On a connection that was used before, a request is sent again if
            // the server has closed it, which nobody would count.
            Ok(()) => Client::new(TIMEOUT).send(target, request),
            Err(end) => Err(io::Error::other(end.text())),
        };
        let mut was_repeated = false;
        let result = match &self.session {
            None => send(&request),
            Some(session) => {
                let origin = Origin::Intruder;
                let own = session.send(origin, target, &request, send, session::has_ended);
                was_repeated = own.2.was_repeated;
                own.0
            }
        };
        self.may_send()?;
        self.check_session(was_repeated)?;
        let host = &target.host;
        let answer = match result {
            Ok(answer) if !matches!(answer.status(), 429 | 503) => {
                self.failures = 0;
                return Ok(Some(answer));
            }
            other => other,
        };
        self.failures += 1;
        lock(&self.shared.state).without_answer += 1;
        let why = match &answer {
            Ok(answer) => format!("answered {} several times", answer.status()),
            Err(error) => format!("cannot be reached: {error}"),
        };
        if self.failures >= MOST_FAILURES {
            return Err(End::Refused(format!("Stopped, as {host} {why}")));
        }
        if let Ok(answer) = answer {
            // It was too fast, so it stays slower from now on.
            self.interval = (self.interval * 2).min(Duration::from_secs(10));
            let wait = header(&answer.head, "retry-after").and_then(|own| own.trim().parse().ok());
            let wait = wait.map_or(PAUSE * self.failures as u32, Duration::from_secs);
            if wait > LONGEST_WAIT {
                let seconds = wait.as_secs();
                let text = format!("Stopped, as {host} asks to wait {seconds} seconds");
                return Err(End::Refused(text));
            }
            self.next = Instant::now() + wait.max(self.interval);
        }
        Ok(None)
    }

    /// Asks for leave to send one more request.
    fn count(&self) -> Step<()> {
        let mut state = lock(&self.shared.state);
        self.may_send()?;
        if state.sent >= self.most {
            let text = "Stopped, as all announced requests were sent";
            return Err(End::Refused(text.into()));
        }
        state.sent += 1;
        Ok(())
    }

    fn may_send(&self) -> Step<()> {
        if self.shared.stop.load(Ordering::SeqCst) {
            return Err(End::Stopped);
        }
        match is_allowed(&lock(&self.shared.scope), &self.plan.target) {
            true => Ok(()),
            false => Err(End::NotAllowed),
        }
    }

    fn check_session(&mut self, was_repeated: bool) -> Step<()> {
        let Some(session) = &self.session else {
            return Ok(());
        };
        let name = &session.session().name;
        if let Some(Err(why)) = session.shown().outcome {
            let text = format!("Stopped, as the login of “{name}” failed: {why}");
            return Err(End::Session(text));
        }
        self.ends += usize::from(was_repeated);
        match self.ends < REPEATS {
            true => Ok(()),
            false => Err(End::Session(format!(
                "Stopped, as the session “{name}” ended again and again"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Site;

    #[test]
    fn no_more_than_announced_even_if_that_was_too_few() {
        let site = Site::http();
        let target = Target::from_url(&site.url("/")).unwrap();
        let text = format!(
            "GET /json?a=1&b=2 HTTP/1.1\r\nHost: {}\r\n\r\n",
            site.host()
        );
        let draft = Draft {
            text,
            binary_body: None,
        };
        let mut plan = Plan::new(target.clone(), draft);
        plan.per_second = 50.0;
        let mut scope = Scope {
            only_allowed: true,
            ..Default::default()
        };
        scope.set(&target, true);
        let scan = Scan::prepare(plan, &scope);
        let mut worker = Worker::new(&scan.plan, &scan.shared);
        worker.most = 5;
        let end = worker.work();
        assert!(end.text().contains("all announced"), "{end:?}");
        assert_eq!(site.received().len(), 5);
    }
}
