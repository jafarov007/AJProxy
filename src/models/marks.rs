//! Colors and notes that the user puts on requests.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::HttpEntry;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkColor {
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Violet,
}

impl MarkColor {
    pub const ALL: [(Self, &'static str); 6] = [
        (Self::Red, "Red"),
        (Self::Orange, "Orange"),
        (Self::Yellow, "Yellow"),
        (Self::Green, "Green"),
        (Self::Blue, "Blue"),
        (Self::Violet, "Violet"),
    ];

    pub fn name(self) -> &'static str {
        Self::ALL[self as usize].1
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mark {
    pub color: Option<MarkColor>,
    pub note: String,
}

impl Mark {
    fn is_empty(&self) -> bool {
        self.color.is_none() && self.note.trim().is_empty()
    }
}

/// The marks by the number of their request.
#[derive(Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Marks {
    /// Together with the time of the request, as the numbers start again
    /// when the history was cleared.
    by_id: BTreeMap<u32, (String, Mark)>,
}

impl Marks {
    pub fn get(&self, id: u32) -> Option<&Mark> {
        self.by_id.get(&id).map(|(_, mark)| mark)
    }

    pub fn is_empty(&self) -> bool {
        self.by_id.is_empty()
    }

    /// Replaces the mark of a request. An empty one removes it.
    pub fn set(&mut self, entry: &HttpEntry, mark: Mark) {
        match mark.is_empty() {
            true => self.by_id.remove(&entry.id),
            false => self.by_id.insert(entry.id, (entry.timestamp.clone(), mark)),
        };
    }

    pub fn clear(&mut self) {
        self.by_id.clear();
    }

    /// Forgets the marks of requests that are gone.
    pub fn keep_only(&mut self, entries: &[Arc<HttpEntry>]) {
        if self.is_empty() {
            return;
        }
        let known: BTreeSet<(u32, &str)> = entries
            .iter()
            .map(|entry| (entry.id, entry.timestamp.as_str()))
            .collect();
        self.by_id
            .retain(|id, (time, _)| known.contains(&(*id, time.as_str())));
    }

    /// The requests whose mark is right.
    pub fn find(&self, is_right: impl Fn(&Mark) -> bool) -> BTreeSet<u32> {
        self.by_id
            .iter()
            .filter(|(_, (_, mark))| is_right(mark))
            .map(|(id, _)| *id)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_stay_with_their_request() {
        let entry = |id, time: &str| HttpEntry {
            id,
            timestamp: time.into(),
            ..Default::default()
        };
        let mark = |color, note: &str| Mark {
            color,
            note: note.into(),
        };
        let (one, two) = (entry(1, "10:00"), entry(2, "10:01"));
        let mut marks = Marks::default();
        marks.set(&one, mark(Some(MarkColor::Green), ""));
        marks.set(&two, mark(None, "look here"));
        let saved = serde_json::to_string(&marks).unwrap();
        assert_eq!(
            saved,
            r#"{"1":["10:00",{"color":"green","note":""}],"2":["10:01",{"color":null,"note":"look here"}]}"#
        );
        let mut marks: Marks = serde_json::from_str(&saved).unwrap();
        // Another request that has got the same number.
        marks.keep_only(&[one, entry(2, "11:30")].map(Arc::new));
        assert_eq!(marks.get(1), Some(&mark(Some(MarkColor::Green), "")));
        assert_eq!(marks.get(2), None);
        marks.set(&entry(1, "10:00"), mark(None, "  "));
        assert!(marks.is_empty());
    }

    #[test]
    fn colors_have_their_names() {
        for (color, name) in MarkColor::ALL {
            assert_eq!(color.name(), name);
        }
    }
}
