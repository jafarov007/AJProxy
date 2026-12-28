//! Visits the pages of a site that somebody has allowed, one after the
//! other, to collect what there is.
//!
//! It only sends GET, fills in no forms and leaves out what looks like it
//! could change something. Whether a host is allowed is asked again right
//! before every single request.

mod links;
mod rules;

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

#[cfg(test)]
pub use links::Form;
pub use links::{Kind, Link};
pub use rules::{is_allowed, Skipped};

use rules::{reason, target_of, Frontier, Step};
use url::Url;

use crate::models::{HttpEntry, OutgoingRequest, Scope, Target};
use crate::net::body::decode_content;
use crate::net::message::{header, Request};
use crate::net::{Client, Draft, Response};
use crate::proxy::{filters, handler, history};
use crate::session::{self, Cookies, Live, Origin};

const TIMEOUT: Duration = Duration::from_secs(30);
/// Of a page, for the history and to find links.
const MOST_READ: usize = 4 << 20;
/// Servers that ask to wait longer do not want to be visited now.
const LONGEST_WAIT: Duration = Duration::from_secs(300);
/// So many times in a row before it gives up.
const MOST_FAILURES: usize = 4;
/// After an answer that asks for a pause without saying how long.
const PAUSE: Duration = match cfg!(test) {
    true => Duration::from_millis(200),
    false => Duration::from_secs(10),
};
const AGENT: &str = "Mozilla/5.0 (compatible; AJProxy crawler)";

#[derive(Clone)]
pub struct Plan {
    pub start: Url,
    /// Whose pages to visit, or nobody's.
    pub session: Option<u32>,
    pub most_pages: usize,
    pub per_second: f64,
    pub deepest: usize,
    pub longest: Duration,
}

pub struct Visited {
    pub entry: u32,
    pub url: Url,
    pub status: u16,
    /// Links that nobody had found before.
    pub found: usize,
    pub error: String,
}

/// Why it is over.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    Finished,
    Stopped,
    MostPages,
    LongestTime,
    /// The start is not allowed, or not any more.
    NotAllowed,
    /// The server does not want to be visited now.
    Refused(String),
    Unreachable(String),
    /// The session is over and cannot go on.
    Session(String),
}

impl End {
    pub fn text(&self) -> String {
        match self {
            Self::Finished => "Finished, nothing is left to visit".into(),
            Self::Stopped => "Stopped".into(),
            Self::MostPages => "Stopped at the limit of pages".into(),
            Self::LongestTime => "Stopped at the limit of time".into(),
            Self::NotAllowed => "Stopped, as the site is out of scope".into(),
            Self::Refused(why) | Self::Unreachable(why) | Self::Session(why) => why.clone(),
        }
    }

    pub fn is_problem(&self) -> bool {
        matches!(
            self,
            Self::NotAllowed | Self::Refused(_) | Self::Unreachable(_) | Self::Session(_)
        )
    }
}

#[derive(Default)]
pub struct State {
    pub visited: Vec<Visited>,
    pub frontier: Frontier,
    /// Until when it does nothing, as the server has asked for that.
    pub pause: Option<Instant>,
    /// Whether the first page has to be drawn by scripts.
    pub needs_scripts: bool,
    pub end: Option<End>,
}

/// A crawler at work. Dropping it stops it.
pub struct Crawl {
    pub plan: Plan,
    shared: Arc<Shared>,
}

struct Shared {
    state: Mutex<State>,
    scope: Mutex<Scope>,
    stop: AtomicBool,
    /// Nobody wants the last answer, as there is another project now. Locked
    /// while one is written down.
    is_gone: Mutex<bool>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn end(&self, end: End) {
        lock(&self.state).end.get_or_insert(end);
        self.stop.store(true, Ordering::SeqCst);
        crate::wake::wake_ui();
    }

    fn allows(&self, target: &Target) -> bool {
        is_allowed(&lock(&self.scope), target)
    }
}

impl Crawl {
    pub fn start(plan: Plan, scope: &Scope) -> Self {
        let crawl = Self::prepare(plan, scope);
        let (plan, shared) = (crawl.plan.clone(), crawl.shared.clone());
        std::thread::spawn(move || {
            let end = Worker::new(&plan, &shared).work();
            shared.end(end);
        });
        crawl
    }

    /// With the first addresses, but without sending anything.
    pub fn prepare(plan: Plan, scope: &Scope) -> Self {
        let mut state = State::default();
        for (to, depth) in [("", 0), ("/robots.txt", 1), ("/sitemap.xml", 1)] {
            if let Ok(url) = plan.start.join(to) {
                let link = Link {
                    url,
                    kind: Kind::Link,
                    text: String::new(),
                    looks: String::new(),
                    is_action: false,
                };
                state.frontier.add(link, depth, plan.deepest, scope);
            }
        }
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            scope: Mutex::new(scope.clone()),
            stop: AtomicBool::new(false),
            is_gone: Mutex::new(false),
        });
        Self { plan, shared }
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.shared.state)
    }

    pub fn is_running(&self) -> bool {
        self.state().end.is_none()
    }

    /// Nothing is sent after this returns, but for what is on its way.
    pub fn stop(&self) {
        self.shared.end(End::Stopped);
    }

    /// Stops, and writes down nothing after this returns. The answer that is
    /// on its way must not end up in the traffic of another project.
    pub fn leave(&self) {
        *lock(&self.shared.is_gone) = true;
        self.stop();
    }

    /// Takes over a change of what may be visited.
    pub fn follow(&self, scope: &Scope) {
        let mut own = lock(&self.shared.scope);
        if *own != *scope {
            own.clone_from(scope);
        }
    }
}

impl Drop for Crawl {
    fn drop(&mut self) {
        self.leave();
    }
}

fn request_for(url: &Url, target: &Target) -> Request {
    let path = &url[url::Position::BeforePath..];
    let head = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {AGENT}\r\nAccept: text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8\r\nAccept-Encoding: gzip, deflate, br",
        target.authority()
    );
    Request {
        head: filters::apply_header_injection_rules(&target.host, head),
        body: vec![],
    }
}

impl Skipped {
    /// What a person would send for it. A form has what it was shown with.
    pub fn request(&self) -> Option<OutgoingRequest> {
        let target = target_of(&self.link.url)?;
        let mut url = self.link.url.clone();
        let mut request = request_for(&url, &target);
        if let Kind::Form(form) = &self.link.kind {
            let fields = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(&form.fields)
                .finish();
            if form.method == "POST" {
                let head = request.head.strip_prefix("GET").unwrap_or_default();
                request.head = format!(
                    "POST{head}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}",
                    fields.len()
                );
                request.body = fields.into_bytes();
            } else {
                url.set_query((!fields.is_empty()).then_some(&fields));
                request = request_for(&url, &target);
            }
        }
        Some(OutgoingRequest {
            target,
            draft: Draft::new(&request.head, &request.body),
            entry: None,
            answer: None,
        })
    }
}

/// How long a server asks to wait.
fn wait_of(head: &str) -> Option<Duration> {
    let text = header(head, "retry-after")?.trim();
    if let Ok(seconds) = text.parse() {
        return Some(Duration::from_secs(seconds));
    }
    let until = jiff::fmt::rfc2822::parse(text).ok()?.timestamp();
    let left = until.as_second() - jiff::Timestamp::now().as_second();
    Some(Duration::from_secs(left.max(0) as u64))
}

struct Worker<'a> {
    plan: &'a Plan,
    shared: &'a Shared,
    client: Client,
    session: Option<Arc<Live>>,
    /// If there is no session.
    cookies: Cookies,
    interval: Duration,
    failures: usize,
    /// How often the session has ended.
    ends: usize,
    last: Option<Url>,
}

struct Fetched {
    sent: Request,
    result: io::Result<Response>,
    /// The session was over, and there was a new login.
    was_repeated: bool,
}

impl<'a> Worker<'a> {
    fn new(plan: &'a Plan, shared: &'a Shared) -> Self {
        Self {
            plan,
            shared,
            client: Client::new(TIMEOUT),
            session: plan.session.and_then(session::find),
            cookies: Cookies::default(),
            interval: Duration::from_secs_f64(1.0 / plan.per_second.clamp(0.05, 50.0)),
            failures: 0,
            ends: 0,
            last: None,
        }
    }

    fn work(&mut self) -> End {
        let started = Instant::now();
        if self.plan.session.is_some() && self.session.is_none() {
            return End::Session("The session is not there any more".into());
        }
        let is_allowed = target_of(&self.plan.start).is_some_and(|t| self.shared.allows(&t));
        if !is_allowed {
            return End::NotAllowed;
        }
        let mut next = Instant::now();
        loop {
            while Instant::now() < next {
                if self.shared.is_stopped() {
                    return End::Stopped;
                }
                let left = next.saturating_duration_since(Instant::now());
                std::thread::sleep(left.min(Duration::from_millis(20)));
            }
            let step = {
                let mut state = lock(&self.shared.state);
                state.pause = None;
                if state.visited.len() >= self.plan.most_pages {
                    return End::MostPages;
                }
                if started.elapsed() >= self.plan.longest {
                    return End::LongestTime;
                }
                match state.frontier.next() {
                    Some(step) => step,
                    None => return End::Finished,
                }
            };
            // Somebody may have changed it since the link was found.
            let reason = reason(&step.link, &lock(&self.shared.scope));
            if let Some(reason) = reason {
                lock(&self.shared.state).frontier.skip(step.link, reason);
                continue;
            }
            if self.shared.is_stopped() {
                return End::Stopped;
            }
            next = Instant::now() + self.interval;
            match self.visit(step) {
                Ok(None) => {}
                Ok(Some(pause)) => {
                    next = next.max(Instant::now() + pause);
                    lock(&self.shared.state).pause = Some(next);
                }
                Err(end) => return end,
            }
            crate::wake::wake_ui();
        }
    }

    /// Returns how long the server wants to be left alone.
    fn visit(&mut self, mut step: Step) -> Result<Option<Duration>, End> {
        let url = step.link.url.clone();
        let Some(target) = target_of(&url) else {
            return Ok(None);
        };
        let request = request_for(&url, &target);
        let mut entry = handler::new_entry(history::next_entry_id(), &target, &request);
        let started = Instant::now();
        let fetched = self.fetch(&target, request);
        if *lock(&self.shared.is_gone) {
            return Err(End::Stopped);
        }
        entry.duration_ms = started.elapsed().as_millis() as u64;
        entry.request_headers = fetched.sent.head;
        entry.protocol = HttpEntry::CRAWLER.into();
        let response = match fetched.result {
            Ok(response) => response,
            Err(error) => {
                entry.error = error.to_string();
                self.note(&entry, url, 0);
                return self.failed(&target, entry.error, step.depth == 0);
            }
        };
        entry.status_code = response.status();
        entry.content_type = header(&response.head, "content-type")
            .unwrap_or_default()
            .to_string();
        entry.length = response.body.len();
        entry.response_body =
            decode_content(&response.head, &response.body).unwrap_or(response.body);
        entry.response_headers = response.head;
        let head = entry.response_headers.as_str();

        if self.session.is_none() {
            self.cookies.learn(&target, url.path(), head);
        }
        let status = entry.status_code;
        let found = links::find(head, &entry.response_body, &url);
        let wait = wait_of(head).filter(|_| matches!(status, 429 | 503));
        let mut new = 0;
        {
            let scope = lock(&self.shared.scope).clone();
            let mut state = lock(&self.shared.state);
            if step.depth == 0 {
                state.needs_scripts = found.needs_scripts;
            }
            // A redirect only says where the same page is.
            let depth = step.depth + usize::from(!(300..400).contains(&status));
            for link in found.links {
                new += usize::from(state.frontier.add(link, depth, self.plan.deepest, &scope));
            }
        }
        self.note(&entry, url.clone(), new);
        self.check_session(fetched.was_repeated)?;
        self.last = Some(url);
        if !matches!(status, 429 | 500..) {
            self.failures = 0;
            return Ok(None);
        }
        self.failures += 1;
        let asks_for_pause = matches!(status, 429 | 503);
        let host = &target.host;
        if wait.is_some_and(|wait| wait > LONGEST_WAIT) {
            let minutes = wait.unwrap_or_default().as_secs().div_ceil(60);
            return Err(End::Refused(format!(
                "Stopped, as {host} asks to wait {minutes} minutes"
            )));
        }
        let most = match asks_for_pause {
            true => MOST_FAILURES,
            // A few broken pages do not mean that the server is ill.
            false => 3 * MOST_FAILURES,
        };
        if self.failures >= most {
            return Err(End::Refused(format!(
                "Stopped, as {host} answered {status} {} times in a row",
                self.failures
            )));
        }
        if !asks_for_pause {
            return Ok(None);
        }
        // It was too fast, so it stays slower from now on.
        self.interval = (self.interval * 2).min(Duration::from_secs(10));
        step.tries += 1;
        if step.tries < MOST_FAILURES {
            lock(&self.shared.state).frontier.put_back(step);
        }
        Ok(Some(wait.unwrap_or(PAUSE * self.failures as u32)))
    }

    fn note(&self, entry: &HttpEntry, url: Url, found: usize) {
        let visited = Visited {
            entry: entry.id,
            url,
            status: entry.status_code,
            found,
            error: entry.error.clone(),
        };
        lock(&self.shared.state).visited.push(visited);
        let is_gone = lock(&self.shared.is_gone);
        if !*is_gone {
            history::push_captured_entry(entry.clone());
        }
    }

    fn failed(
        &mut self,
        target: &Target,
        error: String,
        is_start: bool,
    ) -> Result<Option<Duration>, End> {
        self.check_session(false)?;
        self.failures += 1;
        if is_start || self.failures >= MOST_FAILURES {
            let host = &target.host;
            return Err(End::Unreachable(format!(
                "Stopped, as {host} cannot be reached: {error}"
            )));
        }
        Ok(None)
    }

    /// A session that ends again and again would only cause many logins.
    fn check_session(&mut self, was_repeated: bool) -> Result<(), End> {
        let Some(session) = &self.session else {
            return Ok(());
        };
        if let Some(Err(why)) = session.shown().outcome {
            let name = &session.session().name;
            let text = format!("Stopped, as the login of “{name}” failed: {why}");
            return Err(End::Session(text));
        }
        self.ends += usize::from(was_repeated);
        if self.ends < 2 {
            return Ok(());
        }
        let last = self.last.as_ref().map_or("", |url| url.path());
        Err(End::Session(format!(
            "Stopped, as the session ended twice. The last page before was {last}"
        )))
    }

    fn fetch(&mut self, target: &Target, mut request: Request) -> Fetched {
        let (client, shared) = (&self.client, self.shared);
        let session = self.session.as_ref();
        let Some(session) = session.filter(|own| own.session().fits_host(target)) else {
            if self.session.is_none() {
                let path = request.target().to_string();
                self.cookies.put_into(target, &path, &mut request.head);
            }
            let result = receive(client, shared, target, &request);
            return Fetched {
                sent: request,
                result,
                was_repeated: false,
            };
        };
        let mut is_over = false;
        let (result, sent, note) = session.send(
            Origin::Access,
            target,
            &request,
            |request| receive(client, shared, target, request),
            |own, response| {
                is_over = session::has_ended(own, response);
                is_over
            },
        );
        Fetched {
            sent,
            result,
            // If a login does not help, the page needs more rights.
            was_repeated: note.was_repeated && !is_over,
        }
    }
}

/// Sends a request, and reads no more of the answer than is of use.
fn receive(
    client: &Client,
    shared: &Shared,
    target: &Target,
    request: &Request,
) -> io::Result<Response> {
    // A session may have taken its time to log in.
    if shared.is_stopped() || !shared.allows(target) {
        return Err(io::Error::other("stopped before it was sent"));
    }
    let mut exchange = client.start(target, request)?;
    let kind = header(&exchange.head, "content-type")
        .unwrap_or("text/plain")
        .to_ascii_lowercase();
    let is_text = ["text/", "json", "xml", "javascript"];
    let is_text = is_text.iter().any(|part| kind.contains(part));
    let mut body = vec![];
    if is_text && !kind.contains("event-stream") {
        let started = Instant::now();
        let mut buf = [0; 16 * 1024];
        while body.len() < MOST_READ && started.elapsed() < TIMEOUT && !shared.is_stopped() {
            match exchange.read(&mut buf)? {
                0 => break,
                read => body.extend_from_slice(&buf[..read]),
            }
        }
    }
    Ok(Response {
        head: exchange.head.clone(),
        body,
    })
}

#[cfg(test)]
mod tests {
    use super::rules::Reason;
    use super::*;
    use crate::testing::Site;

    fn scope(site: &Site) -> Scope {
        let mut scope = Scope {
            only_allowed: true,
            ..Default::default()
        };
        scope.set(&Target::from_url(&site.url("")).unwrap(), true);
        scope
    }

    fn plan(site: &Site, path: &str) -> Plan {
        Plan {
            start: Url::parse(&site.url(path)).unwrap(),
            session: None,
            most_pages: 500,
            per_second: 50.0,
            deepest: 10,
            longest: Duration::from_secs(60),
        }
    }

    fn wait(crawl: &Crawl) -> End {
        for _ in 0..3000 {
            if let Some(end) = crawl.state().end.clone() {
                return end;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("it goes on and on");
    }

    fn paths(site: &Site) -> Vec<String> {
        let received = site.received();
        received.iter().map(|r| r.target().to_string()).collect()
    }

    #[test]
    fn a_maze_is_visited_without_harm() {
        let (site, stranger) = (Site::http(), Site::http());
        let start = format!("/maze?stranger={}", stranger.port);
        let crawl = Crawl::start(plan(&site, &start), &scope(&site));
        assert_eq!(wait(&crawl), End::Finished);
        let paths = paths(&site);
        for path in [
            "/robots.txt",
            "/sitemap.xml",
            "/maze/from-sitemap",
            "/maze/from-robots/",
            "/maze/a",
            "/maze/moved",
            "/maze/goal",
            "/maze/app.js",
            "/maze/api/hidden",
            "/maze/frame",
            "/maze/day/1",
        ] {
            let count = paths.iter().filter(|own| *own == path).count();
            assert_eq!(count, 1, "{path} in {paths:#?}");
        }
        assert!(paths.len() < 40, "{paths:#?}");
        // The site counts everything that must not happen.
        assert!(
            !paths.iter().any(|path| path.contains("harm")),
            "{paths:#?}"
        );
        assert!(site.received().iter().all(|r| r.method() == "GET"));
        assert_eq!(stranger.received().len(), 0);
        assert!(site.received().iter().all(|r| r.body.is_empty()));

        let state = crawl.state();
        assert_eq!(state.visited.len(), paths.len());
        let has = |reason: fn(&Reason) -> bool| {
            let mut listed =
                (0..state.frontier.listed()).filter_map(|i| state.frontier.listed_at(i));
            listed.any(|own| reason(&own.reason))
        };
        assert!(has(|r| *r == Reason::OutOfScope) && has(|r| *r == Reason::Form));
        assert!(has(|r| *r == Reason::ManyAlike) && has(|r| *r == Reason::IsAction));
        assert!(has(
            |r| matches!(r, Reason::MayChange(word) if word == "sil")
        ));
        assert!(has(|r| *r == Reason::File));
        let form = state.frontier.skipped.iter();
        let form = form.filter(|own| own.reason == Reason::Form);
        let texts: Vec<_> = form.map(|own| own.request().unwrap().draft.text).collect();
        assert!(texts[0].starts_with("POST /maze/harm-form HTTP/1.1"));
        assert!(texts[0].ends_with("\r\n\r\nname=Ada+Moss&token=t%2B1"));
        assert!(texts[1].starts_with("GET /maze/harm-search?q= HTTP/1.1"));
    }

    #[test]
    fn it_ends_where_it_should() {
        let site = Site::http();
        // At its limits.
        let few = Plan {
            most_pages: 3,
            ..plan(&site, "/maze")
        };
        assert_eq!(wait(&Crawl::start(few, &scope(&site))), End::MostPages);
        assert_eq!(site.received().len(), 3);
        let short = Plan {
            longest: Duration::from_millis(100),
            per_second: 20.0,
            ..plan(&site, "/maze/endless/a")
        };
        assert_eq!(wait(&Crawl::start(short, &scope(&site))), End::LongestTime);

        // At once when somebody stops it, or takes the site out of scope.
        for is_stopped in [true, false] {
            let slow = Plan {
                per_second: 10.0,
                ..plan(&site, "/maze")
            };
            let mut scope = scope(&site);
            let before = site.received().len();
            let crawl = Crawl::start(slow, &scope);
            while crawl.state().visited.len() < 2 {
                std::thread::sleep(Duration::from_millis(5));
            }
            match is_stopped {
                true => crawl.stop(),
                false => {
                    scope.set(&crawl_target(&crawl), false);
                    crawl.follow(&scope);
                }
            }
            let sent = site.received().len();
            assert!(sent - before <= 3);
            std::thread::sleep(Duration::from_millis(400));
            assert_eq!(site.received().len(), sent);
            let end = if is_stopped {
                End::Stopped
            } else {
                End::Finished
            };
            assert_eq!(wait(&crawl), end);
        }

        // Without a site that somebody has allowed, it does not even begin.
        let before = site.received().len();
        let crawl = Crawl::start(plan(&site, "/maze"), &Scope::default());
        assert_eq!(wait(&crawl), End::NotAllowed);
        assert_eq!(site.received().len(), before);
        let nobody = Plan {
            start: Url::parse("http://127.0.0.1:9/").unwrap(),
            ..plan(&site, "/")
        };
        let mut scope = scope(&site);
        scope.set(&Target::from_url("http://127.0.0.1:9").unwrap(), true);
        let end = wait(&Crawl::start(nobody, &scope));
        assert!(matches!(end, End::Unreachable(_)), "{end:?}");
    }

    fn crawl_target(crawl: &Crawl) -> Target {
        target_of(&crawl.plan.start).unwrap()
    }

    #[test]
    fn busy_servers_get_a_pause() {
        let site = Site::http();
        let started = Instant::now();
        // It is busy twice, and then asks for a second.
        let crawl = Crawl::start(plan(&site, "/maze/busy/2"), &scope(&site));
        assert_eq!(wait(&crawl), End::Finished);
        let count = site.received_at("/maze/busy/2").len();
        assert_eq!(count, 3);
        assert!(started.elapsed() > Duration::from_secs(1));

        let site = Site::http();
        let crawl = Crawl::start(plan(&site, "/maze/busy/99"), &scope(&site));
        let end = wait(&crawl);
        assert!(
            end.text().ends_with("answered 503 4 times in a row"),
            "{end:?}"
        );
        assert_eq!(site.received().len(), MOST_FAILURES);

        let site = Site::http();
        let crawl = Crawl::start(plan(&site, "/maze/closed"), &scope(&site));
        assert!(wait(&crawl).text().ends_with("asks to wait 60 minutes"));
        assert_eq!(site.received().len(), 1);
    }

    #[test]
    fn dates_and_seconds_to_wait() {
        let head = |value: &str| format!("HTTP/1.1 503 X\r\nRetry-After: {value}");
        assert_eq!(wait_of(&head("7")), Some(Duration::from_secs(7)));
        let old = wait_of(&head("Sun, 06 Nov 1994 08:49:37 GMT"));
        assert_eq!(old, Some(Duration::ZERO));
        assert!(wait_of(&head("Fri, 06 Nov 2093 08:49:37 GMT")) > Some(LONGEST_WAIT));
        assert_eq!(wait_of(&head("soon")), None);
    }

    /// Visits a site of others on this computer: `SITE=http://127.0.0.1:…/`.
    #[test]
    #[ignore = "needs a site of others"]
    fn other_sites() {
        let start = Url::parse(&std::env::var("SITE").unwrap()).unwrap();
        let mut scope = Scope {
            only_allowed: true,
            ..Default::default()
        };
        scope.set(&target_of(&start).unwrap(), true);
        let started = Instant::now();
        let plan = Plan {
            start,
            session: None,
            most_pages: 400,
            per_second: 50.0,
            deepest: 10,
            longest: Duration::from_secs(40),
        };
        let crawl = Crawl::start(plan, &scope);
        let end = wait(&crawl);
        let state = crawl.state();
        println!("{end:?} after {:?}", started.elapsed());
        let mut statuses = std::collections::BTreeMap::new();
        for page in &state.visited {
            *statuses.entry(page.status).or_insert(0) += 1;
        }
        let mut reasons = std::collections::BTreeMap::new();
        for own in (0..state.frontier.listed()).filter_map(|i| state.frontier.listed_at(i)) {
            let entry = reasons
                .entry(own.reason.text())
                .or_insert((0, String::new()));
            entry.0 += 1;
            entry.1 = format!("{} {}", own.link.url, own.link.text);
        }
        println!(
            "{statuses:?}, {} waiting\n{reasons:#?}",
            state.frontier.waiting()
        );
    }
}
