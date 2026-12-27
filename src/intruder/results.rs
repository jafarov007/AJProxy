//! The answers of an attack, which can be millions.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use super::{Outcome, Plan, Values};
use crate::extract::{find_all, Finder, Rule};
use crate::models::SortColumn;
use crate::net::Response;

/// Responses beyond this total only leave their status and size.
const MAX_STORED: usize = 256 * 1024 * 1024;

pub struct AttackResult {
    /// The place in the order of sending, from one.
    pub id: usize,
    /// Zero when no response arrived.
    pub status_code: u16,
    pub length: usize,
    pub duration_ms: u64,
    pub values: Values,
    /// The rules that the values belong to, see [`Results::take_values`].
    version: u32,
    /// Nothing if there was no space for it.
    pub response: Option<Box<Result<Response, String>>>,
}

#[cfg(test)]
impl AttackResult {
    /// With a size that has nothing to do with the response.
    pub fn pretended(
        id: usize,
        status_code: u16,
        length: usize,
        duration_ms: u64,
        response: Response,
    ) -> Self {
        Self {
            id,
            status_code,
            length,
            duration_ms,
            values: Values::default(),
            version: 0,
            response: Some(Box::new(Ok(response))),
        }
    }
}

#[derive(Default)]
pub struct Results {
    /// In the order in which they arrived.
    list: Vec<AttackResult>,
    /// The place in the list by the place in the attack, from one.
    places: Vec<u32>,
    pub groups: Groups,
    /// Bytes held by stored responses.
    stored: usize,
    rules: Vec<Rule>,
    finders: Vec<Option<Finder>>,
    /// Counts how often the rules changed.
    version: u32,
    /// How many results have the values of the present rules.
    extracted: usize,
}

/// `None` for rules that cannot be used.
pub fn finders(rules: &[Rule]) -> Vec<Option<Finder>> {
    rules.iter().map(|rule| rule.finder().ok()).collect()
}

impl Results {
    /// For an attack whose plan has these rules.
    pub fn new(rules: &[Rule]) -> Self {
        Self {
            rules: rules.to_vec(),
            finders: finders(rules),
            ..Default::default()
        }
    }

    /// Takes values out of the stored responses after the rules changed, a
    /// part at a time. Returns whether everything is done.
    pub fn take_values(&mut self, rules: &[Rule]) -> bool {
        const PATIENCE: Duration = Duration::from_millis(8);

        if self.rules != rules {
            let is_other = |(a, b): (&Rule, &Rule)| (a.place, &a.what) != (b.place, &b.what);
            if self.rules.len() != rules.len() || self.rules.iter().zip(rules).any(is_other) {
                self.finders = finders(rules);
                self.version += 1;
                self.extracted = 0;
            }
            self.rules = rules.to_vec();
        }
        let started = Instant::now();
        while let Some(result) = self.list.get_mut(self.extracted) {
            if result.version != self.version {
                result.values = match result.response.as_deref() {
                    Some(Ok(response)) => find_all(&self.finders, response),
                    _ => Values::default(),
                };
                result.version = self.version;
                if started.elapsed() > PATIENCE {
                    return false;
                }
            }
            self.extracted += 1;
        }
        true
    }

    pub fn add(&mut self, outcome: Outcome) {
        let (status_code, length, held) = match &outcome.result {
            Ok(response) => (
                response.status(),
                response.body.len(),
                response.body.len() + response.head.len(),
            ),
            Err(error) => (0, 0, error.len()),
        };
        let has_space = self.stored + held <= MAX_STORED;
        if has_space {
            self.stored += held;
        }
        self.push(AttackResult {
            id: outcome.index + 1,
            status_code,
            length,
            duration_ms: outcome.duration.as_millis() as u64,
            values: outcome.values,
            // The attack started with the first rules.
            version: 0,
            response: has_space.then(|| Box::new(outcome.result)),
        });
    }

    pub fn push(&mut self, result: AttackResult) {
        self.groups.count(&result);
        if self.places.len() < result.id {
            self.places.resize(result.id, 0);
        }
        self.places[result.id - 1] = self.list.len() as u32 + 1;
        self.list.push(result);
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The answer to the request with this id.
    pub fn find(&self, id: usize) -> Option<&AttackResult> {
        let place = *self.places.get(id.checked_sub(1)?)?;
        self.list.get((place as usize).checked_sub(1)?)
    }
}

impl std::ops::Index<u32> for Results {
    type Output = AttackResult;
    fn index(&self, place: u32) -> &AttackResult {
        &self.list[place as usize]
    }
}

/// Status and size. No size stands for several ones.
pub type Key = (u16, Option<usize>);

/// Results with the same status and size, the rare ones first.
#[derive(Default)]
pub struct Groups {
    /// How often each size came. Nothing for statuses whose sizes differ too
    /// much to tell them apart, for example pages that contain the payload.
    sizes: BTreeMap<u16, (usize, Option<BTreeMap<usize, usize>>)>,
    pub list: Vec<(Key, usize)>,
}

impl Groups {
    fn count(&mut self, result: &AttackResult) {
        const MAX_SIZES: usize = 6;
        let new = || (0, Some(BTreeMap::new()));
        let (total, sizes) = self.sizes.entry(result.status_code).or_insert_with(new);
        *total += 1;
        if let Some(counts) = sizes {
            *counts.entry(result.length).or_default() += 1;
            if counts.len() > MAX_SIZES {
                *sizes = None;
            }
        }
    }

    /// Brings the list up to date.
    pub fn order(&mut self) {
        self.list.clear();
        for (status, (total, sizes)) in &self.sizes {
            match sizes {
                Some(sizes) => self
                    .list
                    .extend(sizes.iter().map(|(size, n)| ((*status, Some(*size)), *n))),
                None => self.list.push(((*status, None), *total)),
            }
        }
        self.list.sort_by_key(|(key, count)| (*count, *key));
    }

    pub fn key(&self, result: &AttackResult) -> Key {
        let is_mixed = matches!(self.sizes.get(&result.status_code), Some((_, None)));
        (result.status_code, (!is_mixed).then_some(result.length))
    }

    fn rank(&self, key: Key) -> usize {
        self.list
            .iter()
            .position(|(other, _)| *other == key)
            .unwrap_or(0)
    }

    fn mixed(&self) -> Vec<u16> {
        let is_mixed =
            |(status, (_, sizes)): (&u16, &(_, Option<_>))| sizes.is_none().then_some(*status);
        self.sizes.iter().filter_map(is_mixed).collect()
    }
}

/// What the table shows.
#[derive(Clone, Default, PartialEq)]
pub struct Query {
    pub text: String,
    pub status: String,
    pub hidden_status: String,
    pub hidden: HashSet<Key>,
}

/// Numbers by size, then texts, then answers without the value.
fn order_of(value: Option<&str>) -> (u8, i128, String) {
    match value.map(|value| (value, value.parse())) {
        Some((_, Ok(number))) => (0, number, String::new()),
        Some((text, Err(_))) => (1, 0, text.to_lowercase()),
        None => (2, 0, String::new()),
    }
}

/// The results that match, in order. Only what is new is checked, and never
/// so much at once that the window would stop.
#[derive(Default)]
pub struct View {
    query: Query,
    mixed: Vec<u16>,
    /// The rules and how many results have their values.
    values: (u32, usize),
    sort: (SortColumn, bool),
    /// How many results were checked.
    checked: usize,
    pub shown: Vec<u32>,
    is_sorted: bool,
    sorted_at: Option<Instant>,
    /// How long sorting took the last time.
    effort: Duration,
}

impl View {
    /// Returns whether everything is checked and in order.
    pub fn update(
        &mut self,
        results: &Results,
        plan: Option<&Plan>,
        query: &Query,
        sort: (SortColumn, bool),
        is_running: bool,
    ) -> bool {
        /// Checked without looking at the clock.
        const STEP: usize = 2000;
        const PATIENCE: Duration = Duration::from_millis(8);

        let mixed = results.groups.mixed();
        // Values may be there now that were not when a result was checked.
        let values = (results.version, results.extracted);
        let has_values = self.values.0 != values.0 || self.values.1 < self.checked;
        let is_new = self.query != *query
            || self.mixed != mixed
            || self.checked > results.len()
            || has_values && self.values != values;
        self.values = values;
        if is_new {
            (self.query, self.mixed) = (query.clone(), mixed);
            self.checked = 0;
            self.shown.clear();
        }
        let is_asked = is_new || self.sort != sort;
        self.sort = sort;

        let started = Instant::now();
        let text = query.text.to_lowercase();
        while self.checked < results.len() {
            let end = (self.checked + STEP).min(results.len());
            for place in self.checked as u32..end as u32 {
                if matches(&results[place], results, plan, query, &text) {
                    self.shown.push(place);
                    self.is_sorted = false;
                }
            }
            self.checked = end;
            if started.elapsed() > PATIENCE {
                break;
            }
        }
        // The rank of a group changes with every answer.
        self.is_sorted &= sort.0 != SortColumn::Rarity || !is_running;
        let is_due = is_asked
            || !is_running
            || self
                .sorted_at
                .is_none_or(|at| at.elapsed() > self.effort * 20);
        if is_due && (is_asked || !self.is_sorted) {
            let started = Instant::now();
            self.sort(results);
            self.effort = started.elapsed();
            self.sorted_at = Some(Instant::now());
            self.is_sorted = true;
        }
        self.checked == results.len() && self.is_sorted
    }

    fn sort(&mut self, results: &Results) {
        let (column, ascending) = self.sort;
        if let SortColumn::Value(rule) = column {
            self.shown.sort_by_cached_key(|place| {
                let result = &results[*place];
                let value = result.values.get(rule).and_then(|value| value.as_deref());
                (order_of(value), result.id)
            });
        } else {
            self.sort_by_number(results);
        }
        if !ascending {
            self.shown.reverse();
        }
    }

    fn sort_by_number(&mut self, results: &Results) {
        let column = self.sort.0;
        self.shown.sort_by_cached_key(|place| {
            let result = &results[*place];
            let key = match column {
                SortColumn::Status => result.status_code as u64,
                SortColumn::Size => result.length as u64,
                SortColumn::Time => result.duration_ms,
                SortColumn::Rarity => results.groups.rank(results.groups.key(result)) as u64,
                _ => 0,
            };
            (key, result.id)
        });
    }
}

fn matches(
    result: &AttackResult,
    results: &Results,
    plan: Option<&Plan>,
    query: &Query,
    text: &str,
) -> bool {
    let has_text = || {
        let payloads = plan.map_or(vec![], |plan| plan.payloads_of(result.id - 1));
        let mut payloads = payloads.iter().flatten();
        payloads.any(|payload| payload.to_lowercase().contains(text))
            || result.length.to_string().contains(text)
            || result
                .values
                .iter()
                .flatten()
                .any(|value| value.to_lowercase().contains(text))
    };
    (query.status.trim().is_empty() || matches_status(&query.status, result.status_code))
        && !matches_status(&query.hidden_status, result.status_code)
        && (query.hidden.is_empty() || !query.hidden.contains(&results.groups.key(result)))
        && (text.is_empty() || has_text())
}

/// Matches lists such as `200,302` and classes such as `4xx`.
fn matches_status(list: &str, status: u16) -> bool {
    let status = status.to_string();
    list.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .any(|pattern| {
            pattern.len() == status.len()
                && pattern
                    .chars()
                    .zip(status.chars())
                    .all(|(p, s)| p == s || p.eq_ignore_ascii_case(&'x'))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn results(list: impl IntoIterator<Item = (usize, u16, usize)>) -> Results {
        let mut results = Results::default();
        for (id, status_code, length) in list {
            results.push(AttackResult {
                id,
                status_code,
                length,
                duration_ms: 1,
                values: Values::default(),
                version: 0,
                response: None,
            });
        }
        results.groups.order();
        results
    }

    fn ids(view: &View, results: &Results) -> Vec<usize> {
        view.shown.iter().map(|place| results[*place].id).collect()
    }

    #[test]
    fn rare_answers_come_first() {
        let mut list: Vec<_> = (1..=9).map(|id| (id, 401, 198)).collect();
        list.push((10, 302, 640));
        let results = results(list);
        assert_eq!(
            results.groups.list,
            [((302, Some(640)), 1), ((401, Some(198)), 9)]
        );
        let mut view = View::default();
        let sort = (SortColumn::Rarity, true);
        assert!(view.update(&results, None, &Query::default(), sort, false));
        assert_eq!(ids(&view, &results)[..3], [10, 1, 2]);
    }

    #[test]
    fn pages_that_contain_the_payload_are_one_group() {
        let results = results((1..=20).map(|id| (id, 200, id)));
        assert_eq!(results.groups.list, [((200, None), 20)]);
        let mut query = Query::default();
        query.hidden.insert((200, None));
        let mut view = View::default();
        view.update(&results, None, &query, (SortColumn::Id, true), false);
        assert_eq!(view.shown, [0; 0]);
    }

    #[test]
    fn answers_are_found_in_any_order_of_arrival() {
        let results = results([(3, 200, 1), (1, 404, 2)]);
        assert_eq!(results.find(3).unwrap().status_code, 200);
        assert_eq!(results.find(1).unwrap().status_code, 404);
        for id in [0, 2, 4] {
            assert!(results.find(id).is_none(), "{id}");
        }
    }

    #[test]
    fn the_view_follows_new_results_and_queries() {
        let mut all = results([(2, 200, 5), (1, 404, 7)]);
        let mut view = View::default();
        let by_id = (SortColumn::Id, true);
        let mut query = Query::default();
        assert!(view.update(&all, None, &query, by_id, false));
        assert_eq!(ids(&view, &all), [1, 2]);
        all.push(AttackResult {
            id: 3,
            status_code: 500,
            length: 0,
            duration_ms: 9,
            values: Values::default(),
            version: 0,
            response: None,
        });
        assert!(view.update(&all, None, &query, (SortColumn::Time, false), false));
        assert_eq!(ids(&view, &all), [3, 2, 1]);
        query.status = "4xx, 200".into();
        view.update(&all, None, &query, by_id, false);
        assert_eq!(ids(&view, &all), [1, 2]);
        query.hidden_status = "404".into();
        view.update(&all, None, &query, by_id, false);
        assert_eq!(ids(&view, &all), [2]);
        query = Query {
            text: "7".into(),
            ..Default::default()
        };
        view.update(&all, None, &query, by_id, false);
        assert_eq!(ids(&view, &all), [1]);
        // A new attack.
        view.update(&results([(1, 200, 77)]), None, &query, by_id, false);
        assert_eq!(view.shown, [0]);
    }

    #[test]
    fn large_answers_leave_their_size() {
        let mut results = Results::default();
        let body = vec![b'x'; 100];
        results.stored = MAX_STORED - 150;
        for index in 0..3 {
            results.add(Outcome {
                index,
                path: String::new(),
                values: Values::default(),
                result: Ok(Response {
                    head: "HTTP/1.1 200 OK".into(),
                    body: body.clone(),
                }),
                duration: Duration::ZERO,
            });
        }
        assert_eq!(results.find(3).unwrap().length, body.len());
        let kept = |id| results.find(id).unwrap().response.is_some();
        assert_eq!([kept(1), kept(2), kept(3)], [true, false, false]);
    }

    #[test]
    fn values_follow_the_rules() {
        let rule = |what: &str| Rule {
            what: what.into(),
            ..Default::default()
        };
        let outcome = |index: usize, values: Values| Outcome {
            index,
            path: String::new(),
            values,
            result: Ok(Response {
                head: "HTTP/1.1 200 OK".into(),
                body: format!("a{index} b{}", 10 - index).into_bytes(),
            }),
            duration: Duration::ZERO,
        };
        let first = [rule(r"a(\d+)")];
        let mut all = Results::new(&first);
        for index in [0, 1, 2] {
            all.add(outcome(index, [Some("found before".into())].into()));
        }
        assert!(all.take_values(&first));
        let values = |all: &Results| -> Vec<String> {
            let texts = (1..=3).map(|id| all.find(id).unwrap().values.iter().flatten());
            texts
                .map(|v| v.map(|v| &**v).collect::<Vec<_>>().join(" "))
                .collect()
        };
        assert_eq!(values(&all), ["found before"; 3], "nothing is done twice");
        let second = [rule(r"a(\d+)"), rule("("), rule(r"b(\d+)")];
        assert!(all.take_values(&second));
        assert_eq!(values(&all), ["0 10", "1 9", "2 8"]);
        // What arrives for the old rules gets the new values, too.
        all.add(outcome(3, [Some("old".into())].into()));
        assert!(all.take_values(&second));
        assert_eq!(all.find(4).unwrap().values.len(), 3);

        let mut view = View::default();
        let mut query = Query::default();
        view.update(&all, None, &query, (SortColumn::Value(2), true), false);
        assert_eq!(ids(&view, &all), [4, 3, 2, 1], "7, 8, 9, 10");
        query.text = "9".into();
        view.update(&all, None, &query, (SortColumn::Id, true), false);
        assert_eq!(ids(&view, &all), [2]);
        all.take_values(&first);
        view.update(&all, None, &query, (SortColumn::Id, true), false);
        assert_eq!(ids(&view, &all), [0; 0]);
    }

    #[test]
    fn status_patterns() {
        assert!(matches_status("200, 4xx", 404));
        assert!(matches_status("200", 200));
        assert!(!matches_status("200,4xx", 500));
        assert!(!matches_status("", 200));
    }
}
