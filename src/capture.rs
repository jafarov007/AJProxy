//! Captured messages, shared between the proxy threads and the UI.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// Keeps entries until they use too much memory, then drops the oldest.
/// Reading it is cheap, since entries are shared and not copied.
pub struct Log<T> {
    entries: VecDeque<(Arc<T>, usize)>,
    bytes: usize,
    max_bytes: usize,
    max_entries: usize,
    /// Changes with every change, so that the UI can skip unchanged logs.
    version: u64,
    dropped: usize,
}

impl<T> Log<T> {
    pub fn new(max_bytes: usize, max_entries: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            bytes: 0,
            max_bytes,
            max_entries,
            version: 0,
            dropped: 0,
        }
    }

    pub fn push(&mut self, entry: Arc<T>, size: usize) {
        self.entries.push_back((entry, size));
        self.bytes += size;
        while self.entries.len() > 1
            && (self.bytes > self.max_bytes || self.entries.len() > self.max_entries)
        {
            if let Some((_, size)) = self.entries.pop_front() {
                self.bytes -= size;
                self.dropped += 1;
            }
        }
        self.version += 1;
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.dropped = 0;
        self.version += 1;
    }

    pub fn has_dropped(&self) -> bool {
        self.dropped > 0
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn entries(&self) -> Vec<Arc<T>> {
        self.entries
            .iter()
            .map(|(entry, _)| entry.clone())
            .collect()
    }

    /// What came after the first `seen` entries, which then counts as seen.
    /// Entries that had to go before that are left out.
    pub fn after(&self, seen: &mut usize) -> Vec<Arc<T>> {
        let start = seen.saturating_sub(self.dropped);
        *seen = self.dropped + self.entries.len();
        let new = self.entries.iter().skip(start);
        new.map(|(entry, _)| entry.clone()).collect()
    }

    /// Brings a copy up to date. Returns whether it had changed.
    pub fn update(&self, copy: &mut Snapshot<T>) -> bool {
        if copy.version == self.version {
            return false;
        }
        *copy = Snapshot {
            entries: self.entries(),
            version: self.version,
            dropped: self.dropped,
        };
        true
    }
}

pub struct Snapshot<T> {
    pub entries: Vec<Arc<T>>,
    pub version: u64,
    /// Older entries that had to go to limit the memory use.
    pub dropped: usize,
}

impl<T> Default for Snapshot<T> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            version: 0,
            dropped: 0,
        }
    }
}

/// The entries that match a filter. New entries are tested once, and all of
/// them only when the filter changes.
pub struct Filtered<T, Filter, Order> {
    filter: Option<Filter>,
    order: Option<Order>,
    version: u64,
    known: HashMap<u64, bool>,
    shown: Arc<Vec<Arc<T>>>,
}

impl<T, Filter, Order> Default for Filtered<T, Filter, Order> {
    fn default() -> Self {
        Self {
            filter: None,
            order: None,
            version: 0,
            known: HashMap::new(),
            shown: Arc::default(),
        }
    }
}

impl<T, Filter: PartialEq, Order: PartialEq> Filtered<T, Filter, Order> {
    #[allow(clippy::too_many_arguments)]
    pub fn get(
        &mut self,
        entries: &[Arc<T>],
        version: u64,
        filter: Filter,
        order: Order,
        id: impl Fn(&T) -> u64,
        matches: impl Fn(&T) -> bool,
        sort: impl FnOnce(&mut [Arc<T>]),
    ) -> Arc<Vec<Arc<T>>> {
        let same_filter = self.filter.as_ref() == Some(&filter);
        if same_filter && self.order.as_ref() == Some(&order) && self.version == version {
            return self.shown.clone();
        }
        if !same_filter {
            self.known.clear();
        }
        let mut known = HashMap::with_capacity(entries.len());
        let mut shown = Vec::new();
        for entry in entries {
            let id = id(entry);
            let is_match = self
                .known
                .get(&id)
                .copied()
                .unwrap_or_else(|| matches(entry));
            known.insert(id, is_match);
            if is_match {
                shown.push(entry.clone());
            }
        }
        sort(&mut shown);
        self.known = known;
        self.shown = Arc::new(shown);
        self.filter = Some(filter);
        self.order = Some(order);
        self.version = version;
        self.shown.clone()
    }
}

/// Looks for `needle` in any letter case. Captured bodies can be large, so
/// this avoids converting them first.
pub fn contains(haystack: &[u8], needle: &str) -> bool {
    if !needle.is_ascii() {
        let text = String::from_utf8_lossy(haystack).to_lowercase();
        return text.contains(&needle.to_lowercase());
    }
    let needle = needle.as_bytes();
    let Some(first) = needle.first() else {
        return true;
    };
    let (lower, upper) = (first.to_ascii_lowercase(), first.to_ascii_uppercase());
    memchr::memchr2_iter(lower, upper, haystack).any(|at| {
        haystack
            .get(at..at + needle.len())
            .is_some_and(|part| part.eq_ignore_ascii_case(needle))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_entries_go_first() {
        let mut log = Log::new(100, 3);
        let mut copy = Snapshot::default();
        assert!(!log.update(&mut copy));
        for (entry, size) in [(1, 10), (2, 10), (3, 10), (4, 10)] {
            log.push(Arc::new(entry), size);
        }
        assert!(log.update(&mut copy));
        assert_eq!(copy.entries, [2, 3, 4].map(Arc::new));
        // One entry above the limit still stays, but nothing else.
        log.push(Arc::new(5), 500);
        log.update(&mut copy);
        assert_eq!(
            (copy.entries.as_slice(), copy.dropped),
            (&[Arc::new(5)][..], 4)
        );
        assert!(!log.update(&mut copy));
        log.clear();
        assert!(log.update(&mut copy));
        assert!(copy.entries.is_empty());
    }

    #[test]
    fn everything_new_is_handed_out_once() {
        let mut log = Log::new(100, 3);
        let mut seen = 0;
        assert!(log.after(&mut seen).is_empty());
        log.push(Arc::new(1), 1);
        log.push(Arc::new(2), 1);
        assert_eq!(log.after(&mut seen), [1, 2].map(Arc::new));
        assert!(log.after(&mut seen).is_empty());
        log.push(Arc::new(3), 1);
        assert_eq!(log.after(&mut seen), [Arc::new(3)]);
        // The first two of these are gone already.
        (4..9).for_each(|entry| log.push(Arc::new(entry), 1));
        assert_eq!(log.after(&mut seen), [6, 7, 8].map(Arc::new));
        log.clear();
        assert!(log.after(&mut seen).is_empty());
        log.push(Arc::new(9), 1);
        assert_eq!(log.after(&mut seen), [Arc::new(9)]);
    }

    #[test]
    fn only_new_entries_are_tested() {
        let tested = std::cell::Cell::new(0);
        let mut filtered = Filtered::default();
        let mut run = |entries: &[u64], version: u64, minimum: u64, descending: bool| {
            let entries: Vec<_> = entries.iter().copied().map(Arc::new).collect();
            let shown = filtered.get(
                &entries,
                version,
                minimum,
                descending,
                |e| *e,
                |e| {
                    tested.set(tested.get() + 1);
                    *e >= minimum
                },
                |shown| {
                    if descending {
                        shown.reverse()
                    }
                },
            );
            shown.iter().map(|e| **e).collect::<Vec<_>>()
        };
        assert_eq!(run(&[1, 2, 3], 1, 2, false), [2, 3]);
        assert_eq!(run(&[1, 2, 3], 1, 2, true), [3, 2]);
        assert_eq!(run(&[2, 3, 4], 2, 2, true), [4, 3, 2]);
        assert_eq!(tested.get(), 4);
        assert_eq!(run(&[2, 3, 4], 2, 4, true), [4]);
        assert_eq!(tested.get(), 7);
    }

    #[test]
    fn search_ignores_case() {
        assert!(contains(b"\xff\x00Token=ABC", "token=abc"));
        assert!(contains(b"aab", "AB"));
        assert!(contains("ŞİFRE".as_bytes(), "şi̇fre"));
        assert!(contains(b"x", ""));
        assert!(!contains(b"toke", "token"));
    }
}
