//! A session at work: it logs in, puts its values into requests, and logs in
//! again when the server has forgotten it.

use std::collections::HashSet;
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::cookies::Cookies;
use super::plan::{Origin, Session, Step};
use super::values::{fill_request, names_in, Values};
use crate::extract::find_all;
use crate::models::Target;
use crate::net::message::{split_text, status_of, Request};
use crate::net::{Client, Response};

const TIMEOUT: Duration = Duration::from_secs(30);
/// After this many logins in a row that did not help, nobody tries again
/// without being asked. Many wrong ones could lock the account.
const MOST_FAILURES: u32 = 3;
/// Where a login was of no use, requests may just need more rights. For this
/// long after a login, that is taken to be the reason.
const TRUSTED: Duration = match cfg!(test) {
    true => Duration::from_millis(400),
    false => Duration::from_secs(30),
};

pub struct Live {
    pub id: u32,
    session: Mutex<Arc<Session>>,
    state: Mutex<State>,
    changed: Condvar,
    /// Held from getting a fresh value until it was used, as servers may
    /// only know the last one.
    turn: Mutex<()>,
    client: Client,
}

#[derive(Default)]
struct State {
    values: Values,
    cookies: Cookies,
    /// How many logins there were, good or bad.
    attempt: u64,
    is_logging_in: bool,
    /// Whether the last login worked.
    outcome: Option<Result<(), String>>,
    failures: u32,
    logged_in_at: Option<Instant>,
    /// Whether the last login helped nobody.
    was_useless: bool,
    /// Requests that are refused with every login, as they need more rights.
    refused: HashSet<String>,
    /// The last run of each step.
    runs: Vec<Option<Arc<Run>>>,
    fresh_runs: Vec<Option<Arc<Run>>>,
}

impl State {
    fn gave_up(&self) -> bool {
        self.failures >= MOST_FAILURES
    }

    fn trust_again(&mut self) {
        (self.failures, self.was_useless) = (0, false);
        self.refused.clear();
    }
}

/// What came out of a step.
pub struct Run {
    pub result: Result<Response, String>,
    /// By rule.
    pub values: Vec<(String, Option<String>)>,
    pub duration: Duration,
}

/// For the page.
#[derive(Clone, Default)]
pub struct Shown {
    pub values: Values,
    pub cookies: Vec<String>,
    pub is_logging_in: bool,
    pub outcome: Option<Result<(), String>>,
    pub gave_up: bool,
    pub runs: Vec<Option<Arc<Run>>>,
    pub fresh_runs: Vec<Option<Arc<Run>>>,
}

/// What the session did for a request.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Note {
    /// The session had ended, so there was a new login and a second try.
    pub was_repeated: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lets the others go on, whatever happens during a login.
struct Login<'a> {
    live: &'a Live,
    outcome: Result<(), String>,
}

impl Drop for Login<'_> {
    fn drop(&mut self) {
        let mut state = lock(&self.live.state);
        state.is_logging_in = false;
        state.attempt += 1;
        state.outcome = Some(self.outcome.clone());
        drop(state);
        self.live.changed.notify_all();
        crate::wake::wake_ui();
    }
}

impl Live {
    pub fn new(session: Session) -> Self {
        Self {
            id: session.id,
            session: Mutex::new(Arc::new(session)),
            state: Mutex::default(),
            changed: Condvar::new(),
            turn: Mutex::new(()),
            client: Client::new(TIMEOUT),
        }
    }

    pub fn session(&self) -> Arc<Session> {
        lock(&self.session).clone()
    }

    pub fn change(&self, session: &Session) {
        let mut own = lock(&self.session);
        if **own == *session {
            return;
        }
        let is_other_login = own.steps != session.steps;
        *own = Arc::new(session.clone());
        drop(own);
        if is_other_login {
            // Somebody is about to repair it.
            lock(&self.state).trust_again();
        }
    }

    pub fn shown(&self) -> Shown {
        let state = lock(&self.state);
        let mut cookies: Vec<String> = state.cookies.names().map(String::from).collect();
        cookies.dedup();
        Shown {
            values: state.values.clone(),
            cookies,
            is_logging_in: state.is_logging_in,
            outcome: state.outcome.clone(),
            gave_up: state.gave_up(),
            runs: state.runs.clone(),
            fresh_runs: state.fresh_runs.clone(),
        }
    }

    /// Shows answers without sending anything, for the pictures.
    #[cfg(test)]
    pub fn pretend(&self, answers: Vec<(Response, u64)>) {
        let session = self.session();
        let mut state = lock(&self.state);
        for (step, (response, duration)) in session.steps.iter().zip(answers) {
            let finders: Vec<_> = step.rules.iter().map(|rule| rule.finder().ok()).collect();
            let found = find_all(&finders, &response);
            let names = step.rules.iter().map(|rule| rule.name.clone());
            let values = names.zip(found.iter().map(|v| v.as_deref().map(String::from)));
            state.cookies.learn(&step.target, "/", &response.head);
            let run = Run {
                values: values.collect(),
                result: Ok(response),
                duration: Duration::from_millis(duration),
            };
            state.runs.push(Some(Arc::new(run)));
        }
        state.outcome = Some(Ok(()));
    }

    /// Logs in because somebody asked for it.
    pub fn log_in_now(&self) -> Result<(), String> {
        let attempt = {
            let mut state = lock(&self.state);
            state.trust_again();
            state.attempt
        };
        self.log_in(attempt)
    }

    /// Logs in unless that has happened since `seen`. There is only one login
    /// at a time, and everybody else waits for it.
    fn log_in(&self, seen: u64) -> Result<(), String> {
        let mut state = lock(&self.state);
        while state.is_logging_in {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if state.attempt != seen {
            return state.outcome.clone().unwrap_or(Ok(()));
        }
        if state.gave_up() {
            return state.outcome.clone().unwrap_or(Ok(()));
        }
        state.is_logging_in = true;
        drop(state);
        crate::wake::wake_ui();

        let mut login = Login {
            live: self,
            outcome: Err("the login stopped unexpectedly".into()),
        };
        let session = self.session();
        let mut values = Values::new();
        let mut cookies = Cookies::default();
        lock(&self.state).runs = vec![None; session.steps.len()];
        let result = self.run(
            &session,
            &session.steps,
            &mut values,
            &mut cookies,
            |i, run| {
                if let Some(place) = lock(&self.state).runs.get_mut(i) {
                    *place = Some(run);
                }
                crate::wake::wake_ui();
            },
        );
        let mut state = lock(&self.state);
        login.outcome = match result {
            Ok(()) => {
                (state.values, state.cookies) = (values, cookies);
                state.failures = 0;
                state.logged_in_at = Some(Instant::now());
                Ok(())
            }
            Err(Failure { reason, is_refused }) => {
                state.failures = match is_refused {
                    true => MOST_FAILURES,
                    false => state.failures + 1,
                };
                drop(state);
                // Never the message itself, as it may hold secrets.
                let text = format!("The login of “{}” failed", session.name);
                crate::problems::tell(text, &reason);
                Err(reason)
            }
        };
        login.outcome.clone()
    }

    /// Sends steps one after the other, each with the values of those before.
    fn run(
        &self,
        session: &Session,
        steps: &[Step],
        values: &mut Values,
        cookies: &mut Cookies,
        mut tell: impl FnMut(usize, Arc<Run>),
    ) -> Result<(), Failure> {
        for (i, step) in steps.iter().enumerate() {
            let mut request = step.draft.to_request();
            fill_request(&mut request, values);
            request.fix_content_length();
            let path = request.target().to_string();
            if session.keeps_cookies {
                cookies.put_into(&step.target, &path, &mut request.head);
            }
            let finders: Vec<_> = step.rules.iter().map(|rule| rule.finder().ok()).collect();
            let started = Instant::now();
            let result = self.client.send(&step.target, &request);
            let duration = started.elapsed();
            let mut found = vec![];
            if let Ok(response) = &result {
                if session.keeps_cookies {
                    cookies.learn(&step.target, &path, &response.head);
                }
                let all = find_all(&finders, response);
                for (rule, value) in step.rules.iter().zip(all.iter()) {
                    found.push((
                        rule.name.trim().to_string(),
                        value.as_deref().map(String::from),
                    ));
                }
            }
            let status = result.as_ref().map(|r| status_of(&r.head)).ok();
            let missing = found.iter().find(|(_, value)| value.is_none());
            let missing = missing.map(|(name, _)| name.clone());
            let result = result.map_err(|error| error.to_string());
            let error = result.as_ref().err().cloned();
            for (name, value) in &found {
                if let Some(value) = value {
                    values.insert(name.clone(), value.clone());
                }
            }
            tell(
                i,
                Arc::new(Run {
                    result,
                    values: found,
                    duration,
                }),
            );
            let number = i + 1;
            let reason = match (error, status, missing) {
                (Some(error), ..) => {
                    return Err(Failure {
                        reason: format!("step {number}: {error}"),
                        is_refused: false,
                    })
                }
                (_, Some(status @ 400..), _) => format!("step {number} was answered with {status}"),
                (.., Some(name)) => format!("the answer to step {number} has no “{name}”"),
                _ => continue,
            };
            return Err(Failure {
                reason,
                is_refused: true,
            });
        }
        Ok(())
    }

    /// Puts everything into a request that it gets from this session.
    fn put_into(
        &self,
        session: &Session,
        origin: Origin,
        target: &Target,
        request: &mut Request,
        values: &Values,
        cookies: &Cookies,
    ) {
        // Pages may contain such text themselves.
        if origin.writes_values() {
            fill_request(request, values);
        }
        if session.keeps_cookies {
            let path = path_of(request);
            cookies.put_into(target, &path, &mut request.head);
        }
        for put in &session.puts {
            put.apply(request, values);
        }
    }

    /// Whether a request has a place for one of the values that are new for
    /// every request.
    fn needs_fresh(&self, session: &Session, origin: Origin, request: &Request) -> bool {
        let rules = session.fresh.iter().flat_map(|step| &step.rules);
        let names: Vec<&str> = rules.map(|rule| rule.name.trim()).collect();
        let is_fresh = |text: &str| names_in(text).iter().any(|name| names.contains(name));
        if names.is_empty() {
            return false;
        }
        let body = String::from_utf8_lossy(&request.body);
        if origin.writes_values() && (is_fresh(&request.head) || is_fresh(&body)) {
            return true;
        }
        let known: Values = names
            .iter()
            .map(|name| (name.to_string(), "fresh".to_string()))
            .collect();
        session
            .puts
            .iter()
            .filter(|put| is_fresh(&put.value))
            .any(|put| {
                let mut changed = request.clone();
                // The other values do not matter here.
                let mut known = known.clone();
                for name in names_in(&put.value) {
                    known.entry(name.to_string()).or_default();
                }
                put.apply(&mut changed, &known);
                changed != *request
            })
    }

    /// Sends a request with everything that it gets from this session. If
    /// the answer says that the session is over, logs in and tries once more.
    ///
    /// `has_ended` looks at the answer, whose body may still be coming.
    pub fn send<T>(
        &self,
        origin: Origin,
        target: &Target,
        request: &Request,
        mut send: impl FnMut(&Request) -> io::Result<T>,
        mut has_ended: impl FnMut(&Session, &mut T) -> bool,
    ) -> (io::Result<T>, Request, Note) {
        let session = self.session();
        let mut note = Note::default();
        let path = path_of(request);
        let path = path.split('?').next().unwrap_or_default();
        let name = format!("{} {}{path}", request.method(), target.url());
        loop {
            let (attempt, is_ready) = {
                let state = lock(&self.state);
                let is_ready = session.steps.is_empty() || matches!(state.outcome, Some(Ok(())));
                (state.attempt, is_ready && !state.is_logging_in)
            };
            if !is_ready {
                if let Err(reason) = self.log_in(attempt) {
                    if origin == Origin::Proxy {
                        // The browser gets on without the session.
                        return (send(request), request.clone(), note);
                    }
                    let text = format!("The login of “{}” failed: {reason}", session.name);
                    return (Err(io::Error::other(text)), request.clone(), note);
                }
            }
            let (attempt, mut values, mut cookies) = {
                let state = lock(&self.state);
                (state.attempt, state.values.clone(), state.cookies.clone())
            };
            let mut turn = None;
            if self.needs_fresh(&session, origin, request) {
                turn = Some(lock(&self.turn));
                lock(&self.state).fresh_runs = vec![None; session.fresh.len()];
                let result = self.run(
                    &session,
                    &session.fresh,
                    &mut values,
                    &mut cookies,
                    |i, run| {
                        if let Some(place) = lock(&self.state).fresh_runs.get_mut(i) {
                            *place = Some(run);
                        }
                    },
                );
                if session.keeps_cookies {
                    // The value may belong to a cookie that came with it.
                    let mut state = lock(&self.state);
                    if state.attempt == attempt {
                        state.cookies = cookies.clone();
                    }
                }
                if let Err(failure) = result {
                    drop(turn);
                    if !note.was_repeated && self.can_try_again(&session, attempt, &name) {
                        note.was_repeated = true;
                        continue;
                    }
                    if origin == Origin::Proxy {
                        return (send(request), request.clone(), note);
                    }
                    let text = format!("No fresh value for the request: {}", failure.reason);
                    return (Err(io::Error::other(text)), request.clone(), note);
                }
            }
            let mut sent = request.clone();
            self.put_into(&session, origin, target, &mut sent, &values, &cookies);
            let mut result = send(&sent);
            drop(turn);
            let is_over = match &mut result {
                Ok(answer) => has_ended(&session, answer),
                Err(_) => return (result, sent, note),
            };
            if !is_over {
                if note.was_repeated {
                    lock(&self.state).was_useless = false;
                }
                return (result, sent, note);
            }
            if note.was_repeated {
                // Logging in again was of no use for this request.
                let mut state = lock(&self.state);
                state.was_useless = true;
                // A few are enough to remember.
                if state.refused.len() < 10_000 {
                    state.refused.insert(name);
                }
                return (result, sent, note);
            }
            if !self.can_try_again(&session, attempt, &name) {
                return (result, sent, note);
            }
            note.was_repeated = true;
        }
    }

    /// The request with everything that it gets from this session, for those
    /// who send it themselves. Logs in before if that is needed.
    pub fn fill(&self, origin: Origin, target: &Target, request: &Request) -> io::Result<Request> {
        let (result, filled, _) = self.send(origin, target, request, |_| Ok(()), |_, ()| false);
        result.map(|()| filled)
    }

    fn can_try_again(&self, session: &Session, attempt: u64, name: &str) -> bool {
        let state = lock(&self.state);
        let is_new = state.logged_in_at.is_some_and(|at| at.elapsed() < TRUSTED);
        let is_refused = state.refused.contains(name) || is_new && state.was_useless;
        drop(state);
        !session.steps.is_empty() && !is_refused && self.log_in(attempt).is_ok()
    }
}

struct Failure {
    /// Without anything secret.
    reason: String,
    /// The server answered, but not as it should.
    is_refused: bool,
}

fn path_of(request: &Request) -> String {
    let line = crate::models::origin_form(&request.head);
    let path = line.split_whitespace().nth(1).unwrap_or("/");
    path.to_string()
}

/// Whether a complete response says that the session is over.
pub fn has_ended(session: &Session, response: &mut Response) -> bool {
    if session.ended.fits_head(&response.head) {
        return true;
    }
    session.ended.needs_body() && {
        let text = crate::net::message::message_text(&response.head, &response.body);
        session.ended.fits_body(split_text(&text).1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Place, Rule};
    use crate::net::Draft;
    use crate::session::{Put, Spot};
    use crate::testing::members::Members;
    use crate::testing::Site;

    fn rule(name: &str, place: Place, what: &str) -> Rule {
        Rule {
            name: name.into(),
            place,
            what: what.into(),
        }
    }

    fn step(site: &Site, head: &str, body: &str, rules: Vec<Rule>) -> Step {
        let draft = Draft::new(&head.replace('\n', "\r\n"), body.as_bytes());
        let mut step = Step::new(Target::from_url(&site.url("")).unwrap(), draft, None);
        step.rules = rules;
        step
    }

    fn session(site: &Site) -> Session {
        let form = "POST /members/login HTTP/1.1\nHost: x\nContent-Type: application/x-www-form-urlencoded\nContent-Length: 3";
        Session {
            hosts: site.host(),
            steps: vec![
                step(
                    site,
                    "GET /members/login HTTP/1.1\nHost: x",
                    "",
                    vec![rule("csrf", Place::Pattern, "value=\"([^\"]+)")],
                ),
                step(
                    site,
                    form,
                    "user=ada&pw=secret&csrf={{csrf}}",
                    vec![rule("token", Place::Json, "data.token")],
                ),
            ],
            puts: vec![Put {
                spot: Spot::Header,
                name: "Authorization".into(),
                value: "Bearer {{token}}".into(),
            }],
            ..Default::default()
        }
    }

    fn ask(live: &Live, site: &Site, line: &str) -> (io::Result<Response>, Note) {
        let request = Request {
            head: format!("{line} HTTP/1.1\r\nHost: x"),
            body: vec![],
        };
        ask_with(live, site, &request)
    }

    fn ask_with(live: &Live, site: &Site, request: &Request) -> (io::Result<Response>, Note) {
        let target = Target::from_url(&site.url("")).unwrap();
        let client = Client::new(TIMEOUT);
        let send = |request: &Request| client.send(&target, request);
        let (result, _, note) = live.send(Origin::Intruder, &target, request, send, has_ended);
        (result, note)
    }

    fn text(answer: (io::Result<Response>, Note)) -> String {
        String::from_utf8(answer.0.unwrap().body).unwrap()
    }

    fn logins(site: &Site) -> usize {
        let requests = site.received_at("/members/login");
        requests.iter().filter(|r| r.method() == "POST").count()
    }

    #[test]
    fn the_first_request_logs_in_and_the_others_use_it() {
        let site = Site::http();
        let live = Live::new(session(&site));
        assert_eq!(
            text(ask(&live, &site, "GET /members/a")),
            "hello ada, this is a"
        );
        assert_eq!(
            text(ask(&live, &site, "GET /members/api/b")),
            "hello ada, this is api/b"
        );
        assert_eq!(logins(&site), 1);
        let shown = live.shown();
        assert_eq!(shown.cookies, ["visit", "sid"]);
        assert_eq!(shown.outcome, Some(Ok(())));
        assert!(shown.runs.iter().all(Option::is_some));
        assert!(shown.values["token"].starts_with("T-"));
    }

    #[test]
    fn an_ended_session_is_noticed_in_every_way() {
        let site = Site::http();
        let mut session = session(&site);
        session.ended.location = "/members/login".into();
        session.ended.text = "Please sign in".into();
        let live = Live::new(session);
        ask(&live, &site, "GET /members/a").0.unwrap();
        for (i, path) in ["a", "page", "soft"].into_iter().enumerate() {
            Members::forget(&site.members);
            let (result, note) = ask(&live, &site, &format!("GET /members/{path}"));
            assert_eq!(result.unwrap().status(), 200, "{path}");
            assert!(note.was_repeated, "{path}");
            assert_eq!(logins(&site), 2 + i);
        }
    }

    #[test]
    fn many_requests_wait_for_a_single_login() {
        let site = Site::http();
        let live = Live::new(session(&site));
        ask(&live, &site, "GET /members/a").0.unwrap();
        for round in 0..5 {
            Members::forget(&site.members);
            std::thread::scope(|scope| {
                for _ in 0..16 {
                    scope.spawn(|| {
                        let (result, _) = ask(&live, &site, "GET /members/a");
                        assert_eq!(result.unwrap().status(), 200);
                    });
                }
            });
            assert_eq!(logins(&site), 2 + round);
        }
    }

    #[test]
    fn a_refused_login_is_not_tried_again() {
        let site = Site::http();
        let live = Live::new(session(&site));
        ask(&live, &site, "GET /members/a").0.unwrap();
        Members::close(&site.members);
        for _ in 0..5 {
            let (result, _) = ask(&live, &site, "GET /members/a");
            // The first answer is that of the server.
            assert!(result.map_or(true, |answer| answer.status() == 401));
        }
        assert_eq!(logins(&site), 2, "a wrong password is sent once");
        let shown = live.shown();
        assert!(shown.gave_up);
        assert_eq!(
            shown.outcome,
            Some(Err("step 2 was answered with 401".to_string()))
        );
        // Somebody who asks for it gets another try.
        live.log_in_now().unwrap_err();
        assert_eq!(logins(&site), 3);
    }

    #[test]
    fn pages_that_are_always_refused_do_not_log_in_forever() {
        let site = Site::http();
        let live = Live::new(session(&site));
        for _ in 0..20 {
            assert_eq!(
                ask(&live, &site, "GET /members/boss?x").0.unwrap().status(),
                401
            );
        }
        assert_eq!(logins(&site), 2);
        for i in 0..20 {
            let (answer, _) = ask(&live, &site, &format!("GET /members/boss/{i}"));
            assert_eq!(answer.unwrap().status(), 401);
        }
        assert_eq!(logins(&site), 2);
        // Others still can, but not at once.
        std::thread::sleep(TRUSTED);
        Members::forget(&site.members);
        assert_eq!(
            text(ask(&live, &site, "GET /members/a")),
            "hello ada, this is a"
        );
        assert_eq!(logins(&site), 3);
    }

    #[test]
    fn a_missing_value_stops_the_login() {
        let site = Site::http();
        let mut session = session(&site);
        session.steps[0].rules[0].what = "nothing=(.*)".into();
        let live = Live::new(session);
        let error = ask(&live, &site, "GET /members/a").0.err().unwrap();
        assert!(
            error
                .to_string()
                .contains("the answer to step 1 has no “csrf”"),
            "{error}"
        );
        assert_eq!(logins(&site), 0);
        assert!(
            site.received_at("/members/a").is_empty(),
            "sent without a login"
        );
    }

    #[test]
    fn every_change_gets_a_fresh_value() {
        let site = Site::http();
        let mut session = session(&site);
        session.fresh = vec![step(
            &site,
            "GET /members/once HTTP/1.1\nHost: x",
            "",
            vec![rule("once", Place::Json, "csrf")],
        )];
        session.puts.push(Put {
            spot: Spot::Parameter,
            name: "csrf".into(),
            value: "{{once}}".into(),
        });
        let live = Live::new(session);
        let mut change = Request {
            head: "POST /members/change HTTP/1.1\r\nHost: x\r\nContent-Type: application/x-www-form-urlencoded".into(),
            body: b"csrf=old&name=x".to_vec(),
        };
        change.fix_content_length();
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    assert_eq!(text(ask_with(&live, &site, &change)), "changed by ada");
                });
            }
        });
        assert_eq!(site.received_at("/members/once").len(), 8);
        // Others do not need one.
        ask(&live, &site, "GET /members/a").0.unwrap();
        assert_eq!(site.received_at("/members/once").len(), 8);
        // Also when the session has ended before the value was asked for.
        Members::forget(&site.members);
        let (result, note) = ask_with(&live, &site, &change);
        assert_eq!(result.unwrap().status(), 200);
        assert!(note.was_repeated);
        assert_eq!(logins(&site), 2);
    }
}
