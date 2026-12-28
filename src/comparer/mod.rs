//! Finds the differences between two texts and lines up what belongs
//! together.

use similar::{capture_diff_slices_deadline, Algorithm, DiffOp};
use std::ops::Range;
use std::time::{Duration, Instant};

use crate::models::{ComparerState, DiffMode};

/// Larger texts get a rougher result instead of a window that stands still.
const TIME_LIMIT: Duration = Duration::from_millis(400);
const BYTES_PER_ROW: usize = 16;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    /// Number of the line, or of the first byte.
    pub number: usize,
    pub text: String,
    /// The parts of the text that differ.
    pub marks: Vec<Range<usize>>,
}

/// Lines that belong together. A missing one leaves a gap.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub sides: [Option<Side>; 2],
    pub is_same: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Diff {
    pub rows: Vec<Row>,
    /// First row of every place that differs.
    pub places: Vec<usize>,
    /// From 0 to 100.
    pub similarity: f32,
}

pub fn compute_diff(state: &ComparerState) -> Diff {
    let (left, right) = (&state.left_text, &state.right_text);
    let (rows, equal, total) = match state.diff_mode {
        DiffMode::Bytes => bytes(left.as_bytes(), right.as_bytes(), state.ignore_case),
        mode => lines(left, right, state, mode == DiffMode::Words),
    };
    let starts = |i: &usize| !rows[*i].is_same && (*i == 0 || rows[*i - 1].is_same);
    let places = (0..rows.len()).filter(starts).collect();
    let similarity = match total {
        0 => 100.0,
        _ => 200.0 * equal as f32 / total as f32,
    };
    Diff {
        rows,
        places,
        similarity,
    }
}

fn diff<T: std::hash::Hash + Eq + Ord>(old: &[T], new: &[T]) -> Vec<DiffOp> {
    let deadline = Some(Instant::now() + TIME_LIMIT);
    capture_diff_slices_deadline(Algorithm::Myers, old, new, deadline)
}

/// The text as it is compared.
fn key(text: &str, state: &ComparerState) -> String {
    let mut key = match state.ignore_whitespace {
        true => text.split_whitespace().collect::<Vec<_>>().join(" "),
        false => text.to_string(),
    };
    if state.ignore_case {
        key = key.to_lowercase();
    }
    key
}

fn lines(left: &str, right: &str, state: &ComparerState, words: bool) -> (Vec<Row>, usize, usize) {
    let (old, new): (Vec<_>, Vec<_>) = (left.lines().collect(), right.lines().collect());
    let keys = |lines: &[&str]| lines.iter().map(|l| key(l, state)).collect::<Vec<_>>();
    let (old_keys, new_keys) = (keys(&old), keys(&new));

    let side = |lines: &[&str], i: usize, marks| {
        Some(Side {
            number: i + 1,
            text: lines[i].to_string(),
            marks,
        })
    };
    let mut rows = vec![];
    let mut equal = 0;
    for op in diff(&old_keys, &new_keys) {
        let (a, b) = (op.old_range(), op.new_range());
        if let DiffOp::Equal { len, .. } = op {
            equal += len;
            rows.extend(a.zip(b).map(|(i, j)| Row {
                sides: [side(&old, i, vec![]), side(&new, j, vec![])],
                is_same: true,
            }));
            continue;
        }
        for (i, j) in pair(&old_keys[a.clone()], &new_keys[b.clone()]) {
            let (i, j) = (i.map(|i| i + a.start), j.map(|j| j + b.start));
            let marks = match (i, j) {
                (Some(i), Some(j)) if words => word_marks(old[i], new[j], state),
                _ => [vec![], vec![]],
            };
            let [left, right] = marks;
            rows.push(Row {
                sides: [
                    i.and_then(|i| side(&old, i, left)),
                    j.and_then(|j| side(&new, j, right)),
                ],
                is_same: false,
            });
        }
    }
    (rows, equal, old.len() + new.len())
}

/// Lines up changed lines so that similar ones stand next to each other.
fn pair(old: &[String], new: &[String]) -> Vec<(Option<usize>, Option<usize>)> {
    const MAX_CELLS: usize = 2500;
    const MIN_SCORE: f32 = 0.3;

    if old.is_empty()
        || new.is_empty()
        || old.len() * new.len() > MAX_CELLS
        || (old.len(), new.len()) == (1, 1)
    {
        let count = old.len().max(new.len());
        return (0..count)
            .map(|i| ((i < old.len()).then_some(i), (i < new.len()).then_some(i)))
            .collect();
    }
    let old_words: Vec<_> = old.iter().map(|line| words_of(line)).collect();
    let new_words: Vec<_> = new.iter().map(|line| words_of(line)).collect();
    // best[i][j]: the highest sum for the lines from i and j on.
    let mut best = vec![vec![0.0_f32; new.len() + 1]; old.len() + 1];
    let mut scores = vec![vec![0.0_f32; new.len()]; old.len()];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            let score = likeness(&old_words[i], &new_words[j]);
            scores[i][j] = if score < MIN_SCORE { -1.0 } else { score };
            best[i][j] = best[i + 1][j]
                .max(best[i][j + 1])
                .max(best[i + 1][j + 1] + scores[i][j]);
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut pairs = vec![];
    while i < old.len() && j < new.len() {
        if scores[i][j] > 0.0 && best[i][j] == best[i + 1][j + 1] + scores[i][j] {
            pairs.push((Some(i), Some(j)));
            (i, j) = (i + 1, j + 1);
        } else if best[i][j] == best[i + 1][j] {
            pairs.push((Some(i), None));
            i += 1;
        } else {
            pairs.push((None, Some(j)));
            j += 1;
        }
    }
    pairs.extend((i..old.len()).map(|i| (Some(i), None)));
    pairs.extend((j..new.len()).map(|j| (None, Some(j))));
    pairs
}

fn words_of(line: &str) -> Vec<&str> {
    const MAX_WORDS: usize = 60;
    line.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty())
        .take(MAX_WORDS)
        .collect()
}

/// Share of the words that two lines have in common.
fn likeness(old: &[&str], new: &[&str]) -> f32 {
    let total = old.len() + new.len();
    if total == 0 {
        return 0.5;
    }
    let mut left = new.to_vec();
    let common = old.iter().filter(|word| {
        let found = left.iter().position(|other| other == *word);
        found.map(|at| left.swap_remove(at)).is_some()
    });
    2.0 * common.count() as f32 / total as f32
}

/// Words, spaces and single signs.
fn tokens(line: &str) -> Vec<&str> {
    let class = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => 0,
        c if c.is_whitespace() => 1,
        _ => 2,
    };
    let mut tokens = vec![];
    let mut start = 0;
    let mut last = None;
    for (at, c) in line.char_indices() {
        if at > start && (last != Some(class(c)) || class(c) == 2) {
            tokens.push(&line[start..at]);
            start = at;
        }
        last = Some(class(c));
    }
    if start < line.len() {
        tokens.push(&line[start..]);
    }
    tokens
}

fn word_marks(old: &str, new: &str, state: &ComparerState) -> [Vec<Range<usize>>; 2] {
    let texts = [old, new];
    let tokens = texts.map(tokens);
    let keys = [0, 1].map(|side| {
        let key = |token: &&str| match state.ignore_whitespace && token.trim().is_empty() {
            true => " ".to_string(),
            false if state.ignore_case => token.to_lowercase(),
            false => token.to_string(),
        };
        tokens[side].iter().map(key).collect::<Vec<_>>()
    });
    let mut marks = [vec![], vec![]];
    for op in diff(&keys[0], &keys[1]) {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        for (side, range) in [op.old_range(), op.new_range()].into_iter().enumerate() {
            let start = tokens[side][..range.start]
                .iter()
                .map(|t| t.len())
                .sum::<usize>();
            let length = tokens[side][range.clone()]
                .iter()
                .map(|t| t.len())
                .sum::<usize>();
            let is_space = texts[side][start..start + length].trim().is_empty();
            if length > 0 && !(state.ignore_whitespace && is_space) {
                add_mark(&mut marks[side], start..start + length, texts[side]);
            }
        }
    }
    marks
}

/// Joins marks with only a sign or a space between them.
fn add_mark(marks: &mut Vec<Range<usize>>, mark: Range<usize>, text: &str) {
    match marks.last_mut() {
        Some(last) if text[last.end..mark.start].chars().count() <= 1 => last.end = mark.end,
        _ => marks.push(mark),
    }
}

/// Both texts as rows of bytes. Gaps keep equal bytes above each other.
fn bytes(old: &[u8], new: &[u8], ignore_case: bool) -> (Vec<Row>, usize, usize) {
    let keys = |bytes: &[u8]| match ignore_case {
        true => bytes.to_ascii_lowercase(),
        false => bytes.to_vec(),
    };
    let mut equal = 0;
    let mut cells: Vec<([Option<usize>; 2], bool)> = Vec::with_capacity(old.len().max(new.len()));
    for op in diff(&keys(old), &keys(new)) {
        let (a, b) = (op.old_range(), op.new_range());
        let is_same = matches!(op, DiffOp::Equal { .. });
        if is_same {
            equal += a.len();
        }
        for i in 0..a.len().max(b.len()) {
            let at = |range: &Range<usize>| Some(range.start + i).filter(|at| *at < range.end);
            cells.push(([at(&a), at(&b)], is_same));
        }
    }
    let rows = cells
        .chunks(BYTES_PER_ROW)
        .map(|cells| Row {
            sides: [byte_row(old, cells, 0), byte_row(new, cells, 1)],
            is_same: cells.iter().all(|(_, is_same)| *is_same),
        })
        .collect();
    (rows, equal, old.len() + new.len())
}

fn byte_row(bytes: &[u8], cells: &[([Option<usize>; 2], bool)], side: usize) -> Option<Side> {
    let number = cells.iter().find_map(|(at, _)| at[side])?;
    let mut hex = String::new();
    let mut text = String::new();
    let mut marks: Vec<Range<usize>> = vec![];
    let mut text_marks = vec![];
    for (at, is_same) in cells {
        let byte = at[side].map(|at| bytes[at]);
        let start = hex.len();
        match byte {
            Some(byte) => hex += &format!("{byte:02x} "),
            None => hex += "   ",
        }
        if let (Some(_), false) = (byte, is_same) {
            let mark = start..start + 2;
            match marks.last_mut() {
                Some(last) if last.end + 1 == mark.start => last.end = mark.end,
                _ => marks.push(mark),
            }
            text_marks.push(text.len()..text.len() + 1);
        }
        text.push(match byte {
            Some(byte) if byte.is_ascii_graphic() => byte as char,
            Some(b' ') | None => ' ',
            Some(_) => '.',
        });
    }
    let start = BYTES_PER_ROW * 3 + 1;
    for mark in text_marks {
        let mark = mark.start + start..mark.end + start;
        match marks.last_mut() {
            Some(last) if last.end == mark.start => last.end = mark.end,
            _ => marks.push(mark),
        }
    }
    Some(Side {
        number,
        text: format!("{hex:start$}{text}"),
        marks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compare(left: &str, right: &str, change: impl Fn(&mut ComparerState)) -> Diff {
        let mut state = ComparerState {
            left_text: left.into(),
            right_text: right.into(),
            ..Default::default()
        };
        change(&mut state);
        compute_diff(&state)
    }

    fn marked(row: &Row) -> [Vec<&str>; 2] {
        [0, 1].map(|i| {
            let side = row.sides[i].as_ref();
            side.map_or(vec![], |s| {
                s.marks.iter().map(|m| &s.text[m.clone()]).collect()
            })
        })
    }

    #[test]
    fn similar_lines_stand_next_to_each_other() {
        let left = "a\nx-role: support\ncontent-length: 138\n\"by\": null,\nz";
        let right = "a\ncontent-length: 190\n\"by\": \"auto\",\n\"refund\": 1,\nz";
        let diff = compare(left, right, |_| {});
        let numbers: Vec<_> = diff
            .rows
            .iter()
            .map(|row| [0, 1].map(|i| row.sides[i].as_ref().map_or(0, |s| s.number)))
            .collect();
        assert_eq!(numbers, [[1, 1], [2, 0], [3, 2], [4, 3], [0, 4], [5, 5]]);
        assert_eq!(marked(&diff.rows[2]), [vec!["138"], vec!["190"]]);
        assert_eq!(marked(&diff.rows[3]), [vec!["null"], vec!["\"auto\""]]);
        assert_eq!(diff.places, [1]);
        assert_eq!(diff.similarity, 40.0);
    }

    #[test]
    fn case_and_space_can_be_ignored() {
        let ignore = |state: &mut ComparerState| {
            (state.ignore_case, state.ignore_whitespace) = (true, true);
        };
        assert_eq!(compare("Host:  A", "host: a", ignore).similarity, 100.0);
        assert!(compare("Host:  A", "host: a", |_| {}).similarity < 100.0);
        let diff = compare("Host:  A b", "host: a c", ignore);
        assert_eq!(marked(&diff.rows[0]), [["b"], ["c"]]);
    }

    #[test]
    fn bytes_stay_above_each_other() {
        let mode = |state: &mut ComparerState| state.diff_mode = DiffMode::Bytes;
        let diff = compare("0123456789abcdefXYZ", "0123456789cdefXYZ", mode);
        assert_eq!(diff.rows.len(), 2);
        assert_eq!(marked(&diff.rows[0]), [vec!["61 62", "ab"], vec![]]);
        assert!(diff.rows[1].is_same);
        assert_eq!(diff.rows[1].sides[1].as_ref().unwrap().number, 14);
        assert_eq!(compare("", "", mode).similarity, 100.0);
    }

    #[test]
    fn tokens_make_up_the_line() {
        let line = "a_1: \"ü\"  =x";
        assert_eq!(tokens(line).concat(), line);
        assert_eq!(tokens(line).len(), 9);
    }
}
