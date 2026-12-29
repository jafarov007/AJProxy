//! The language of the window.
//!
//! The program is written in English, and `lang/turkish.txt` holds what it
//! says in Turkish. Texts are translated where they are drawn, so that logs,
//! saved files and reports stay the same in every language.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

const TURKISH: &str = include_str!("lang/turkish.txt");
const TURKISH_PAGE: &str = include_str!("lang/turkish_page.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Language {
    English,
    Turkish,
}

impl Language {
    pub const ALL: [(Language, &'static str); 2] = [
        (Language::English, "English"),
        (Language::Turkish, "Türkçe"),
    ];

    /// The first of these variables that is set decides, as in other programs.
    fn of(variables: [Option<String>; 3]) -> Self {
        let name = variables.into_iter().flatten().find(|v| !v.is_empty());
        match name.is_some_and(|name| name.starts_with("tr")) {
            true => Language::Turkish,
            false => Language::English,
        }
    }
}

impl Default for Language {
    /// The one of the system.
    fn default() -> Self {
        // Tests read the window, wherever they run.
        if cfg!(test) {
            return Language::English;
        }
        Self::of(["LC_ALL", "LC_MESSAGES", "LANG"].map(|name| std::env::var(name).ok()))
    }
}

static IS_TURKISH: AtomicBool = AtomicBool::new(false);

pub fn choose(language: Language) {
    IS_TURKISH.store(language == Language::Turkish, Ordering::Relaxed);
}

pub fn is_turkish() -> bool {
    IS_TURKISH.load(Ordering::Relaxed)
}

/// What belongs into a gap of a text.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gap {
    /// Stays as it is, such as the name of a host.
    Kept,
    /// Is a text of the program itself, `{t}` in the file.
    Translated,
    /// Only fits to a number, `{n}` in the file.
    Number,
}

struct Pattern {
    /// What stands around the gaps.
    parts: Vec<&'static str>,
    gaps: Vec<Gap>,
    turkish: &'static str,
}

#[derive(Default)]
struct Table {
    whole: HashMap<&'static str, &'static str>,
    /// The most exact ones first.
    patterns: Vec<Pattern>,
    /// Short ones such as `{} of {}`, which could also be something else. They
    /// are only used where the program says so, see `say`.
    named: HashMap<&'static str, (Vec<Gap>, &'static str)>,
}

/// The lines of a file, which look like `English => Turkish`.
fn lines(text: &'static str) -> impl Iterator<Item = (&'static str, &'static str)> {
    let with_breaks = |text: &'static str| match text.contains("\\n") {
        true => &*text.replace("\\n", "\n").leak(),
        false => text,
    };
    text.lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| line.split_once(" => "))
        .map(move |(english, turkish)| (with_breaks(english), with_breaks(turkish)))
}

fn split(text: &'static str) -> (Vec<&'static str>, Vec<Gap>) {
    let (mut parts, mut gaps, mut rest) = (vec![], vec![], text);
    loop {
        let next = [
            ("{}", Gap::Kept),
            ("{t}", Gap::Translated),
            ("{n}", Gap::Number),
        ]
        .into_iter()
        .filter_map(|(sign, gap)| Some((rest.find(sign)?, sign.len(), gap)))
        .min_by_key(|(at, ..)| *at);
        let Some((at, length, gap)) = next else { break };
        parts.push(&rest[..at]);
        gaps.push(gap);
        rest = &rest[at + length..];
    }
    parts.push(rest);
    (parts, gaps)
}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut table = Table::default();
        for (english, turkish) in lines(TURKISH) {
            if let Some(english) = english.strip_prefix('!') {
                let key = &*english.replace("{t}", "{}").leak();
                table.named.insert(key, (split(english).1, turkish));
                continue;
            }
            let (parts, gaps) = split(english);
            if gaps.is_empty() {
                table.whole.insert(english, turkish);
            } else {
                table.patterns.push(Pattern {
                    parts,
                    gaps,
                    turkish,
                });
            }
        }
        let length = |p: &Pattern| p.parts.iter().map(|part| part.len()).sum::<usize>();
        table
            .patterns
            .sort_by_key(|pattern| std::cmp::Reverse(length(pattern)));
        table
    })
}

impl Pattern {
    /// What stands in the gaps, if the text has this form.
    fn values<'a>(&self, text: &'a str) -> Option<Vec<&'a str>> {
        let (first, rest) = self.parts.split_first()?;
        let (last, middle) = rest.split_last()?;
        let mut text = text.strip_prefix(first)?.strip_suffix(last)?;
        let mut values = Vec::with_capacity(self.gaps.len());
        for part in middle {
            let (value, after) = text.split_once(part)?;
            values.push(value);
            text = after;
        }
        values.push(text);
        let is_number = |text: &str| text.bytes().all(|b| b.is_ascii_digit() || b == b',');
        let mut both = values.iter().zip(&self.gaps);
        both.all(|(value, gap)| *gap != Gap::Number || is_number(value))
            .then_some(values)
    }
}

/// Puts values into the gaps: `{}` takes the next one, `{2}` the second.
fn fill(text: &str, values: &[String]) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let (mut rest, mut next) = (text, 0);
    while let Some(at) = rest.find('{') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let gap = rest.find('}').map(|end| (&rest[1..end], end + 1));
        let index = match gap {
            Some(("", _)) => {
                next += 1;
                Some(next)
            }
            Some((number, _)) => number.parse::<usize>().ok(),
            None => None,
        };
        match (gap, index.and_then(|n| values.get(n.checked_sub(1)?))) {
            (Some((_, end)), Some(value)) => {
                out.push_str(value);
                rest = &rest[end..];
            }
            _ => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

fn translate(text: &str, depth: usize) -> Option<String> {
    let table = table();
    if let Some(turkish) = table.whole.get(text) {
        return Some(turkish.to_string());
    }
    let (pattern, values) = table
        .patterns
        .iter()
        .find_map(|pattern| Some((pattern, pattern.values(text)?)))?;
    let values: Vec<String> = values
        .into_iter()
        .zip(&pattern.gaps)
        .map(|(value, gap)| match gap {
            Gap::Translated if depth < 4 => {
                translate(value, depth + 1).unwrap_or_else(|| value.to_string())
            }
            _ => value.to_string(),
        })
        .collect();
    Some(fill(pattern.turkish, &values))
}

/// Longer ones are not from the program.
const LONGEST: usize = 1200;
/// How many texts are remembered. Many are drawn again in every frame.
const REMEMBERED: usize = 3000;

thread_local! {
    static KNOWN: RefCell<HashMap<String, Option<String>>> = RefCell::default();
}

/// A text of the program in the language of the user. What is not known stays
/// as it is.
pub fn t(text: &str) -> Cow<'_, str> {
    if text.contains(OWN) {
        return Cow::Owned(match text.strip_prefix(OWN) {
            Some(own) => own.replace(OWN, ""),
            None => translate(text, 0)
                .unwrap_or_else(|| text.into())
                .replace(OWN, ""),
        });
    }
    if !is_turkish() || text.is_empty() || text.len() > LONGEST {
        return Cow::Borrowed(text);
    }
    KNOWN.with_borrow_mut(|known| {
        if !known.contains_key(text) {
            if known.len() >= REMEMBERED && !cfg!(test) {
                known.clear();
            }
            known.insert(text.to_string(), translate(text, 0));
        }
        match &known[text] {
            Some(turkish) => Cow::Owned(turkish.clone()),
            None => Cow::Borrowed(text),
        }
    })
}

/// Marks a text that is not from the program.
const OWN: char = '\u{2}';

/// For a name that the user or a site has chosen. It could be a word that the
/// program also uses, and must not be translated then. The names that the
/// program gives, such as `Request 12`, are.
pub fn own(name: &str) -> String {
    let is_given = name.split_once(' ').is_some_and(|(word, number)| {
        ["Request", "Response", "Session", "Set", "Socket"].contains(&word)
            && number.bytes().all(|b| b.is_ascii_digit())
    });
    match is_turkish() && !is_given {
        true => format!("{OWN}{name}"),
        false => name.to_string(),
    }
}

/// What was drawn so far without a translation.
#[cfg(test)]
pub fn missed() -> Vec<String> {
    let is_missed =
        |(text, turkish): (&String, &Option<String>)| turkish.is_none().then(|| text.clone());
    let mut missed: Vec<_> =
        KNOWN.with_borrow(|known| known.iter().filter_map(is_missed).collect());
    missed.sort();
    missed
}

/// A short text with gaps, such as `{} of {}`.
pub fn say(english: &str, values: &[&dyn Display]) -> String {
    let values = values.iter().map(|value| value.to_string());
    if !is_turkish() {
        return fill(english, &values.collect::<Vec<_>>());
    }
    let known = table().named.get(english);
    let Some((gaps, turkish)) = known else {
        return t(&fill(english, &values.collect::<Vec<_>>())).into_owned();
    };
    let values: Vec<String> = values
        .zip(gaps)
        .map(|(value, gap)| match gap {
            Gap::Translated => t(&value).into_owned(),
            _ => value,
        })
        .collect();
    fill(turkish, &values).replace(OWN, "")
}

/// The start page in the language of the user.
pub fn page(english: &'static str) -> &'static str {
    static PAGE: OnceLock<String> = OnceLock::new();
    if !is_turkish() {
        return english;
    }
    PAGE.get_or_init(|| {
        lines(TURKISH_PAGE).fold(english.to_string(), |page, (english, turkish)| {
            page.replace(english, turkish)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn turkish(text: &str) -> String {
        translate(text, 0).unwrap_or_else(|| text.to_string())
    }

    #[test]
    fn the_system_chooses_the_language() {
        let of = |names: [&str; 3]| Language::of(names.map(|n| Some(n.to_string())));
        assert_eq!(of(["", "", "tr_TR.UTF-8"]), Language::Turkish);
        assert_eq!(of(["C", "", "tr_TR.UTF-8"]), Language::English);
        assert_eq!(Language::of([None, None, None]), Language::English);
    }

    #[test]
    fn gaps_are_filled_in_the_order_of_the_other_language() {
        assert_eq!(
            fill("{2} içinde {1}", &["a".into(), "b".into()]),
            "b içinde a"
        );
        assert_eq!(fill("{} ve {}", &["{2}".into(), "b".into()]), "{2} ve b");
        assert_eq!(fill("{name}, {3} {", &["a".into()]), "{name}, {3} {");
    }

    #[test]
    fn only_the_text_of_the_program_is_translated() {
        assert_eq!(turkish("Settings"), "Ayarlar");
        assert_eq!(turkish("settings.example.com"), "settings.example.com");
        // A project with the name of a page keeps it.
        assert_eq!(
            turkish("Settings deleted for good"),
            "Settings deleted for good"
        );
        assert_eq!(turkish("Request 12"), "İstek 12");
        assert_eq!(turkish("Request for the boss"), "Request for the boss");
        assert!(turkish("Settings could not be deleted: x").starts_with("Settings "));
    }

    /// Mistakes that are easy to make in the file.
    #[test]
    fn the_file_is_in_order() {
        for file in [TURKISH, TURKISH_PAGE] {
            let mut seen = HashSet::new();
            for line in file
                .lines()
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
            {
                let (english, turkish) = line.split_once(" => ").expect(line);
                assert!(seen.insert(english), "twice: {english}");
                assert!(!turkish.is_empty(), "no translation: {english}");
                let gaps = split(english).1.len();
                let filled: Vec<String> = (1..=gaps).map(|n| format!("<{n}>")).collect();
                let result = fill(turkish, &filled);
                for value in &filled {
                    // Some words are not needed in Turkish, but no value is lost.
                    assert_eq!(result.matches(value.as_str()).count(), 1, "{line}");
                }
                assert!(!result.contains("{}"), "too many gaps: {line}");
            }
        }
    }

    /// A text that was changed only in the page would stay English.
    #[test]
    fn every_translation_of_the_start_page_is_used() {
        let page = include_str!("proxy/landing/page.html");
        for (english, _) in lines(TURKISH_PAGE) {
            assert!(page.contains(english), "not in the page: {english}");
        }
    }

    /// A site or a user can use the same words as the program.
    #[test]
    fn names_of_somebody_else_are_marked() {
        choose(Language::Turkish);
        assert_eq!(t("Delete"), "Sil");
        assert_eq!(t(&own("Delete")), "Delete");
        assert_eq!(t(&own("Request 12")), "İstek 12");
        let scan = format!("Scan of {}", own("pages"));
        assert!(!t(&scan).contains(OWN));
        assert!(!say("{} and {}", &[&own("a"), &own("b")]).contains(OWN));
        choose(Language::English);
        assert_eq!(own("Delete"), "Delete");
    }

    /// Text of somebody else must not look like one of the program by chance.
    #[test]
    fn short_texts_with_gaps_are_named() {
        for pattern in &table().patterns {
            let letters = pattern.parts.concat();
            let letters = letters.chars().filter(|c| c.is_alphabetic()).count();
            let is_exact = pattern.gaps.contains(&Gap::Number);
            assert!(
                is_exact || letters >= 8,
                "needs a ! before it: {:?}",
                pattern.parts
            );
        }
    }
}
