//! Looks for known problems in the captured traffic. It never sends
//! anything, so it needs nobody's leave and may look at every message.

pub mod checks;
pub mod excerpt;
pub mod report;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::extensions::Finding;
use crate::models::{HttpEntry, Scope, Target};
use crate::proxy::history;
use checks::{Check, Found, Side};

pub const SEVERITIES: [&str; 4] = ["high", "medium", "low", "info"];
const MOST: usize = 10_000;
const PAUSE: Duration = Duration::from_millis(500);

/// A problem of a host, however many messages show it.
#[derive(Clone)]
pub struct Issue {
    /// `None` if an extension found it.
    pub check: Option<&'static Check>,
    /// Names it among all others, also after a restart.
    pub key: String,
    pub severity: String,
    pub title: String,
    pub detail: String,
    /// The first request that showed it.
    pub url: String,
    pub entry_id: u32,
    pub side: Side,
    pub evidence: String,
    pub count: usize,
    /// The extension, if one found it.
    pub extension: String,
}

#[derive(Default)]
struct Store {
    issues: Vec<Issue>,
    /// Where each one is, by its key.
    places: HashMap<String, usize>,
    /// Goes up when other traffic takes the place of the current one.
    generation: u64,
    version: u64,
}

fn store() -> MutexGuard<'static, Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    let store = STORE.get_or_init(Mutex::default);
    store.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Store {
    fn add(&mut self, entry: &HttpEntry, found: Vec<Found>) {
        let Some(origin) = Target::from_url(&entry.url).map(|target| target.url()) else {
            return;
        };
        for found in found {
            let key = format!("{} {origin} {}", found.check.id, found.key);
            self.version += 1;
            if let Some(known) = self.places.get(&key) {
                self.issues[*known].count += 1;
                continue;
            }
            if self.issues.len() >= MOST {
                continue;
            }
            self.places.insert(key.clone(), self.issues.len());
            self.issues.push(Issue {
                check: Some(found.check),
                key,
                severity: found.check.severity.into(),
                title: found.check.title.into(),
                detail: found.detail,
                url: entry.url.clone(),
                entry_id: entry.id,
                side: found.side,
                evidence: found.evidence,
                count: 1,
                extension: String::new(),
            });
        }
    }
}

static WATCHER: OnceLock<SyncSender<()>> = OnceLock::new();

/// Looks at all traffic from now on, and at what is already there.
pub fn start() {
    WATCHER.get_or_init(|| {
        let (sender, news) = sync_channel(1);
        std::thread::spawn(move || watch(&news));
        sender
    });
    wake();
}

/// There is new traffic.
pub fn wake() {
    if let Some(watcher) = WATCHER.get() {
        // If one is waiting already, that one is enough.
        let _ = watcher.try_send(());
    }
}

/// Forgets everything, as other traffic is in place now.
pub fn restart() {
    {
        let mut store = store();
        *store = Store {
            generation: store.generation + 1,
            version: store.version + 1,
            ..Default::default()
        };
    }
    wake();
}

fn watch(news: &Receiver<()>) {
    let mut seen = 0;
    let mut generation = store().generation;
    for () in news {
        // Bursts of traffic are looked at together.
        std::thread::sleep(Duration::from_millis(50));
        let current = store().generation;
        if current != generation {
            generation = current;
            seen = 0;
        }
        for entry in history::entries_after(&mut seen) {
            // A strange message must not end the scanner.
            let found = std::panic::catch_unwind(|| checks::inspect(&entry)).unwrap_or_default();
            if found.is_empty() {
                continue;
            }
            let mut store = store();
            if store.generation != generation {
                break;
            }
            store.add(&entry, found);
            drop(store);
            crate::wake::wake_ui();
        }
    }
}

/// Which issues somebody wants to see.
#[derive(Clone, Default, PartialEq)]
pub struct Wanted {
    pub scope: Scope,
    /// Names of checks that are off.
    pub off: BTreeSet<String>,
    /// Keys of issues that somebody has hidden.
    pub hidden: BTreeSet<String>,
    pub shows_hidden: bool,
    /// Leaves out hosts of advertisers and the like.
    pub without_noise: bool,
}

/// The issues of the scanner and of extensions, the worst first.
#[derive(Default)]
pub struct Issues {
    pub list: Arc<Vec<Issue>>,
    /// How many are left out as their host is out of scope.
    pub out_of_scope: usize,
    /// How many are left out as somebody has hidden them.
    pub hidden: usize,
    pub version: u64,
    made_from: Option<(u64, usize, usize, Wanted)>,
    made_at: Option<Instant>,
}

impl Issues {
    /// Brings the list up to date. Costs nothing if there is no news.
    pub fn update(&mut self, wanted: &Wanted) {
        let (count, times) = {
            let output = crate::extensions::output();
            let times = output.findings.iter().map(|finding| finding.count).sum();
            (output.findings.len(), times)
        };
        let version = store().version;
        if let Some((old_version, old_count, old_times, old)) = &self.made_from {
            if (*old_version, *old_count, *old_times) == (version, count, times) && old == wanted {
                return;
            }
            // Building a long list takes a moment, so not for every request.
            let is_soon = self.made_at.is_some_and(|at| at.elapsed() < PAUSE);
            if old == wanted && is_soon && self.list.len() > 500 {
                crate::wake::wake_ui();
                return;
            }
        }
        let mut all = store().issues.clone();
        let findings = crate::extensions::output().findings.clone();
        add_findings(&mut all, findings);
        self.choose(all, wanted);
        self.made_from = Some((version, count, times, wanted.clone()));
        self.made_at = Some(Instant::now());
        self.version += 1;
    }

    fn choose(&mut self, mut all: Vec<Issue>, wanted: &Wanted) {
        use crate::proxy::filters::{noise_kind, NoiseFilterFlags};
        let noise = NoiseFilterFlags {
            filter_noisy_domains: wanted.without_noise,
            filter_scripts_styles_fonts: false,
            filter_images_media: false,
        };
        (self.out_of_scope, self.hidden) = (0, 0);
        all.retain(|issue| {
            if issue
                .check
                .is_some_and(|check| wanted.off.contains(check.id))
            {
                return false;
            }
            let target = Target::from_url(&issue.url);
            let is_noise = |t: &Target| noise_kind(&noise, &t.host, "", "").is_some();
            if target.as_ref().is_some_and(is_noise) {
                return false;
            }
            if target.is_some_and(|target| !wanted.scope.allows(&target)) {
                self.out_of_scope += 1;
                return false;
            }
            let is_hidden = wanted.hidden.contains(&issue.key);
            self.hidden += usize::from(is_hidden);
            !is_hidden || wanted.shows_hidden
        });
        // Those that are equal stay in the order in which they were found.
        all.sort_by_key(|issue| rank(&issue.severity));
        self.list = Arc::new(all);
    }
}

pub fn rank(severity: &str) -> usize {
    let place = SEVERITIES.iter().position(|known| *known == severity);
    place.unwrap_or(SEVERITIES.len())
}

/// Adds what extensions found, unless the scanner knows it already.
fn add_findings(issues: &mut Vec<Issue>, findings: Vec<Finding>) {
    let origin = |url: &str| Target::from_url(url).map(|target| target.url());
    let known: HashSet<_> = issues
        .iter()
        .map(|issue| (issue.title.clone(), origin(&issue.url)))
        .collect();
    let new = findings
        .into_iter()
        .filter(|finding| !known.contains(&(finding.title.clone(), origin(&finding.url))));
    issues.extend(new.map(|finding| Issue {
        check: None,
        key: format!(
            "{}: {} {} {}",
            finding.extension, finding.title, finding.host, finding.detail
        ),
        severity: finding.severity,
        title: finding.title,
        evidence: finding.detail.clone(),
        detail: finding.detail,
        url: finding.url,
        entry_id: finding.entry_id,
        side: Side::Response,
        count: finding.count,
        extension: finding.extension,
    }));
}

/// Puts issues in place for pictures, found in `entries`.
#[cfg(test)]
pub fn show(entries: &[HttpEntry]) {
    restart();
    let mut store = store();
    for entry in entries {
        store.add(entry, checks::inspect(entry));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u32, url: &str, cookie: &str) -> HttpEntry {
        HttpEntry {
            id,
            url: url.into(),
            status_code: 204,
            response_headers: format!("HTTP/1.1 204 No Content\r\nSet-Cookie: {cookie}"),
            ..Default::default()
        }
    }

    fn found(entries: &[HttpEntry]) -> Vec<Issue> {
        let mut store = Store::default();
        for entry in entries {
            store.add(entry, checks::inspect(entry));
        }
        store.issues
    }

    #[test]
    fn the_same_problem_is_listed_once_per_host() {
        let safe = "HttpOnly; Secure";
        let issues = found(&[
            entry(1, "https://a.test/1", &format!("sid=1; {safe}")),
            entry(2, "https://a.test/2", &format!("sid=2; {safe}")),
            entry(3, "https://a.test:8443/", &format!("sid=3; {safe}")),
            entry(4, "https://a.test/3", &format!("other=3; {safe}")),
        ]);
        let short: Vec<_> = issues
            .iter()
            .map(|i| (i.entry_id, i.detail.as_str(), i.count))
            .collect();
        assert_eq!(short, [(1, "sid", 2), (3, "sid", 1), (4, "other", 1)]);
    }

    #[test]
    fn only_wanted_issues_are_listed() {
        let all = found(&[
            entry(1, "https://a.test/", "sid=1"),
            entry(2, "https://b.test/", "sid=1; Secure; HttpOnly"),
            entry(3, "https://www.google.com/", "sid=1"),
        ]);
        let titles = |wanted: &Wanted| {
            let mut issues = Issues::default();
            issues.choose(all.clone(), wanted);
            let list = issues
                .list
                .iter()
                .map(|i| i.key.clone())
                .collect::<Vec<_>>();
            (list, issues.out_of_scope, issues.hidden)
        };
        let mut wanted = Wanted {
            without_noise: true,
            ..Default::default()
        };
        let (list, ..) = titles(&wanted);
        assert_eq!(
            list,
            [
                "cookie-httponly https://a.test sid",
                "cookie-secure https://a.test sid",
                "cookie-samesite https://a.test sid",
                "cookie-samesite https://b.test sid"
            ]
        );
        wanted.hidden = [list[1].clone()].into();
        wanted.off = ["cookie-httponly".into()].into();
        let target = Target::from_url("https://b.test").unwrap();
        wanted.scope.set(&target, false);
        let (some, out_of_scope, hidden) = titles(&wanted);
        assert_eq!(some, [list[2].clone()]);
        assert_eq!((out_of_scope, hidden), (1, 1));
        wanted.shows_hidden = true;
        assert_eq!(titles(&wanted).0, list[1..3]);
    }

    /// The included extensions look for some of the same.
    #[test]
    fn extensions_do_not_repeat_the_scanner() {
        let mut issues = found(&[entry(1, "https://a.test/", "sid=1")]);
        let finding = |title: &str, url: &str| Finding {
            extension: "Mine".into(),
            severity: "low".into(),
            title: title.into(),
            detail: "sid".into(),
            host: "a.test".into(),
            url: url.into(),
            entry_id: 1,
            count: 1,
        };
        let before = issues.len();
        add_findings(
            &mut issues,
            vec![
                finding("Cookie without Secure", "https://a.test/x"),
                finding("Cookie without Secure", "https://b.test/x"),
                finding("My own", "https://a.test/x"),
            ],
        );
        assert_eq!(issues.len(), before + 2);
        assert_eq!(issues.last().unwrap().extension, "Mine");
    }

    #[test]
    fn included_extensions_use_the_names_of_the_scanner() {
        for source in [
            include_str!("../extensions/built_in/secrets.rhai"),
            include_str!("../extensions/built_in/security-headers.rhai"),
        ] {
            let named = |check: &&Check| source.contains(&format!("\"{}\"", check.title));
            assert!(checks::CHECKS.iter().filter(named).count() >= 6);
        }
    }
}
