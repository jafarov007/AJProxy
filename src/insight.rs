//! What the captured traffic says: numbers over time and per host, and the
//! requests that deserve attention.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crate::extensions::Finding;
use crate::models::{millis, HttpEntry};
use crate::theme::status_class;

pub type Counts = [u32; 5];

/// The time that the dashboard shows.
pub const SPAN: i64 = 5 * 60 * 1000;
pub const BINS: usize = 100;
const HOST_BINS: usize = 36;

#[derive(Default)]
pub struct Stats {
    pub requests: usize,
    pub bytes: usize,
    pub average_ms: u64,
    pub totals: Counts,
    /// When the first bar starts. The last one ends `SPAN` later.
    pub start: i64,
    pub bins: Vec<Counts>,
    /// The busiest first.
    pub hosts: Vec<Host>,
    pub look: Vec<Look>,
}

pub struct Host {
    pub name: String,
    pub counts: Counts,
    pub bins: Vec<Counts>,
    pub median_ms: u64,
    pub slowest_ms: u64,
    pub bytes: usize,
}

/// Something worth a look.
#[derive(Clone)]
pub struct Look {
    /// Position in the chart colours.
    pub class: usize,
    pub title: String,
    pub detail: String,
    pub entries: Arc<HashSet<u32>>,
}

fn total(counts: &Counts) -> u32 {
    counts.iter().sum()
}

impl Stats {
    pub fn new(entries: &[Arc<HttpEntry>], findings: &[Finding]) -> Self {
        struct Raw {
            counts: Counts,
            bins: Vec<Counts>,
            times: Vec<u64>,
            bytes: usize,
        }
        let step = SPAN / BINS as i64;
        let times: Vec<Option<i64>> = entries.iter().map(|e| millis(&e.timestamp)).collect();
        let latest = times.iter().flatten().max().copied().unwrap_or(0);
        let start = (latest.div_euclid(step) + 1) * step - SPAN;

        let mut stats = Stats {
            requests: entries.len(),
            start,
            bins: vec![[0; 5]; BINS],
            ..Default::default()
        };
        let mut hosts: HashMap<&str, Raw> = HashMap::new();
        let mut time_sum = 0;
        for (entry, at) in entries.iter().zip(&times) {
            let class = status_class(entry.status_code);
            let host = hosts.entry(&entry.host).or_insert_with(|| Raw {
                counts: [0; 5],
                bins: vec![[0; 5]; HOST_BINS],
                times: Vec::new(),
                bytes: 0,
            });
            host.counts[class] += 1;
            host.bytes += entry.length;
            host.times.push(entry.duration_ms);
            stats.totals[class] += 1;
            stats.bytes += entry.length;
            time_sum += entry.duration_ms;
            if let Some(offset) = at.map(|at| at - start).filter(|o| *o >= 0) {
                stats.bins[((offset / step) as usize).min(BINS - 1)][class] += 1;
                let bin = offset * HOST_BINS as i64 / SPAN;
                host.bins[(bin as usize).min(HOST_BINS - 1)][class] += 1;
            }
        }
        stats.average_ms = time_sum / entries.len().max(1) as u64;
        stats.hosts = hosts
            .into_iter()
            .map(|(name, mut raw)| {
                raw.times.sort_unstable();
                let last = raw.times.len() - 1;
                Host {
                    name: name.to_string(),
                    counts: raw.counts,
                    bins: raw.bins,
                    median_ms: raw.times[last / 2],
                    slowest_ms: raw.times[(last as f64 * 0.95).round() as usize],
                    bytes: raw.bytes,
                }
            })
            .collect();
        stats.hosts.sort_by(|a, b| {
            total(&b.counts)
                .cmp(&total(&a.counts))
                .then_with(|| a.name.cmp(&b.name))
        });
        stats.look = look(entries, findings);
        stats
    }
}

fn look(entries: &[Arc<HttpEntry>], findings: &[Finding]) -> Vec<Look> {
    let mut found = Vec::new();
    // Grouped in the order of the names, so that the list does not jump.
    let mut broken: BTreeMap<&str, Vec<&HttpEntry>> = BTreeMap::new();
    let mut silent: BTreeMap<&str, Vec<&HttpEntry>> = BTreeMap::new();
    let mut refused: BTreeMap<(&str, String), Vec<&HttpEntry>> = BTreeMap::new();
    let mut answered: HashSet<(&str, String)> = HashSet::new();
    for entry in entries {
        let entry = entry.as_ref();
        let path = template(&entry.path);
        match entry.status_code {
            0 => silent.entry(&entry.host).or_default().push(entry),
            403 => refused.entry((&entry.host, path)).or_default().push(entry),
            500.. => broken.entry(&entry.host).or_default().push(entry),
            _ => {
                answered.insert((&entry.host, path));
            }
        }
    }
    let ids = |entries: &[&HttpEntry]| Arc::new(entries.iter().map(|e| e.id).collect());
    let count = |n: usize, one: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    };

    let mut broken: Vec<_> = broken.into_iter().collect();
    broken.sort_by_key(|(_, entries)| std::cmp::Reverse(entries.len()));
    for (host, entries) in broken {
        let paths = names(entries.iter().map(|e| template(&e.path)));
        let every_time = entries
            .iter()
            .all(|e| !answered.contains(&(host, template(&e.path))));
        let verb = if paths.contains(" and ") {
            "fail"
        } else {
            "fails"
        };
        found.push(Look {
            class: 3,
            title: format!("{} on {host}", count(entries.len(), "server error")),
            detail: match every_time {
                true => format!("{paths} {verb} every time"),
                false => format!("{paths} {verb} sometimes"),
            },
            entries: ids(&entries),
        });
    }
    for finding in findings.iter().filter(|f| f.severity == "high") {
        let place = finding.url.split("://").nth(1).unwrap_or(&finding.url);
        found.push(Look {
            class: 3,
            title: finding.title.clone(),
            detail: place.split('?').next().unwrap_or(place).to_string(),
            entries: Arc::new(HashSet::from([finding.entry_id])),
        });
    }
    let mut silent: Vec<_> = silent.into_iter().collect();
    silent.sort_by_key(|(_, entries)| std::cmp::Reverse(entries.len()));
    for (host, entries) in silent {
        let paths = names(entries.iter().map(|e| template(&e.path)));
        let reason = entries.last().map_or("", |e| e.error.as_str());
        let reason = reason.lines().next().unwrap_or_default();
        found.push(Look {
            class: 4,
            title: format!("{} got no answer", count(entries.len(), "request")),
            detail: match reason {
                "" => format!("{host}{paths}"),
                reason => format!("{host}{paths}, {reason}"),
            },
            entries: ids(&entries),
        });
    }
    let mut refused: Vec<_> = refused.into_iter().collect();
    refused.sort_by_key(|(_, entries)| std::cmp::Reverse(entries.len()));
    for ((host, path), entries) in refused {
        let methods = names(entries.iter().map(|e| e.method.clone()));
        found.push(Look {
            class: 2,
            title: "Refused with 403".into(),
            detail: format!("{methods} on {host}{path}"),
            entries: ids(&entries),
        });
    }
    found.truncate(30);
    found
}

/// `a`, `a and b` or `a and 4 more`, the most frequent first.
fn names(all: impl Iterator<Item = String>) -> String {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for name in all {
        *counts.entry(name).or_default() += 1;
    }
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    match counts.as_slice() {
        [] => String::new(),
        [(one, _)] => one.clone(),
        [(a, _), (b, _)] => format!("{a} and {b}"),
        [(a, _), rest @ ..] => format!("{a} and {} more", rest.len()),
    }
}

/// The path without its query and with `{id}` in place of the parts that
/// name a single thing, so that requests for different ones belong together.
pub fn template(path: &str) -> String {
    let path = path.split(['?', '#']).next().unwrap_or(path);
    path.split('/')
        .map(|part| if is_id(part) { "{id}" } else { part })
        .collect::<Vec<_>>()
        .join("/")
}

pub fn is_id(part: &str) -> bool {
    let digits = part.bytes().filter(u8::is_ascii_digit).count();
    if part.is_empty() || digits == 0 {
        return false;
    }
    if digits == part.len() {
        return true;
    }
    let plain: String = part.chars().filter(|c| *c != '-').collect();
    let is_hex = plain.bytes().all(|b| b.is_ascii_hexdigit());
    // Version names such as `v2` and files such as `app.8f2c.js` stay.
    (is_hex && plain.len() >= 12)
        || (plain.len() >= 20
            && digits >= 3
            && plain
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'))
}

/// Requests in each of the last seconds before `now`.
pub fn per_second(entries: &[Arc<HttpEntry>], now: i64, seconds: usize) -> Vec<u32> {
    let mut counts = vec![0; seconds];
    let start = now.div_euclid(1000) - seconds as i64 + 1;
    for entry in entries.iter().rev() {
        let Some(at) = millis(&entry.timestamp) else {
            continue;
        };
        let second = at.div_euclid(1000) - start;
        // Entries are listed when they end, so older ones may still follow.
        if second < -30 {
            break;
        }
        if let Some(count) = usize::try_from(second).ok().and_then(|s| counts.get_mut(s)) {
            *count += 1;
        }
    }
    counts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u32, path: &str, status_code: u16, second: u32) -> Arc<HttpEntry> {
        Arc::new(HttpEntry {
            id,
            timestamp: format!("2026-12-27 10:00:{second:02}.000"),
            method: "GET".into(),
            host: "a.test".into(),
            path: path.into(),
            status_code,
            duration_ms: u64::from(id) * 10,
            length: 100,
            ..Default::default()
        })
    }

    #[test]
    fn ids_in_paths_are_found() {
        assert_eq!(
            template("/api/orders/1042/refund?x=1"),
            "/api/orders/{id}/refund"
        );
        assert_eq!(
            template("/u/3f2b8c1e-9a77-4d0e-b1a2-0c9d8e7f6a5b"),
            "/u/{id}"
        );
        assert_eq!(template("/v2/app.8f2c.js"), "/v2/app.8f2c.js");
        assert_eq!(template("/decade/facade"), "/decade/facade");
        assert_eq!(template("/"), "/");
    }

    #[test]
    fn every_request_is_counted_once() {
        let entries = [
            entry(1, "/a", 200, 0),
            entry(2, "/a", 404, 1),
            entry(3, "/b/1", 500, 2),
            entry(4, "/b/2", 0, 59),
        ];
        let stats = Stats::new(&entries, &[]);
        assert_eq!(stats.totals, [1, 0, 1, 1, 1]);
        assert_eq!(stats.bins.iter().map(total).sum::<u32>(), 4);
        assert_eq!(total(stats.bins.last().unwrap()), 1);
        assert_eq!((stats.bytes, stats.average_ms), (400, 25));
        assert_eq!(stats.hosts[0].median_ms, 20);
        assert_eq!(stats.look[0].title, "1 server error on a.test");
        assert_eq!(stats.look[0].detail, "/b/{id} fails every time");
        assert_eq!(stats.look[1].title, "1 request got no answer");
        assert_eq!(Stats::new(&[], &[]).requests, 0);
    }

    #[test]
    fn seconds_without_requests_are_empty() {
        let entries = [
            entry(1, "/", 200, 1),
            entry(2, "/", 200, 3),
            entry(3, "/", 200, 3),
        ];
        let now = millis("2026-12-27 10:00:04.500").unwrap();
        assert_eq!(per_second(&entries, now, 4), [1, 0, 2, 0]);
    }
}
