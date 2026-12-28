//! Which addresses the crawler visits, and why it leaves out the others.

use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::BuildHasher;
use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use super::links::{Kind, Link};
use crate::access::word_of_change;
use crate::models::{Scope, Target};

/// Of addresses that only differ in numbers.
const MOST_ALIKE: usize = 3;
/// Of addresses in the same folder with the same parameters.
const MOST_IN_FOLDER: usize = 60;
/// How often a folder may be inside of one with its name.
const MOST_REPEATED: usize = 3;
/// More are not kept for the screen.
const MOST_SKIPPED: usize = 5000;
/// Of links to the same other host.
const MOST_OUTSIDE: usize = 20;
/// A site could make up addresses until the memory is full.
const MOST_WAITING: usize = 20_000;
const MOST_SEEN: usize = 1_000_000;

/// Words that change something on many sites, though they are harmless in
/// the names of pages, so nobody but the crawler heeds them.
const ACTIONS: [&str; 36] = [
    "accept",
    "activate",
    "add",
    "approve",
    "archive",
    "ban",
    "block",
    "buy",
    "checkout",
    "clear",
    "confirm",
    "deactivate",
    "decline",
    "drop",
    "empty",
    "enable",
    "erase",
    "execute",
    "install",
    "invite",
    "kill",
    "lock",
    "pay",
    "purchase",
    "purge",
    "reject",
    "restart",
    "restore",
    "run",
    "send",
    "shutdown",
    "start",
    "stop",
    "submit",
    "uninstall",
    "vote",
];
const ACTIONS_IN_TURKISH: [&str; 12] = [
    "ekle", "engelle", "gonder", "guncelle", "kapat", "ode", "onayla", "reddet", "satinal",
    "temizle", "baslat", "durdur",
];
/// Files that say nothing about the site.
const LOOKS: [&str; 18] = [
    "css", "png", "jpg", "jpeg", "gif", "svg", "webp", "avif", "ico", "bmp", "woff", "woff2",
    "ttf", "otf", "eot", "map", "mp3", "mp4",
];
const FILES: [&str; 25] = [
    "pdf", "zip", "gz", "tgz", "tar", "rar", "7z", "bz2", "xz", "exe", "msi", "dmg", "pkg", "deb",
    "rpm", "apk", "iso", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "csv", "webm",
];

#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    OutOfScope,
    /// With the word that says so.
    MayChange(String),
    /// The page asks before it follows the link.
    IsAction,
    Form,
    File,
    ManyAlike,
    TooDeep,
}

impl Reason {
    pub fn text(&self) -> String {
        match self {
            Self::OutOfScope => "Out of scope".into(),
            Self::MayChange(word) => format!("May change something: “{word}”"),
            Self::IsAction => "The page asks before it does this".into(),
            Self::Form => "A form".into(),
            Self::File => "A file".into(),
            Self::ManyAlike => "Others like it are visited".into(),
            Self::TooDeep => "Too deep".into(),
        }
    }
}

/// A host that somebody has allowed by name. The mode for all hosts is not
/// enough here, as links lead everywhere.
pub fn is_allowed(scope: &Scope, target: &Target) -> bool {
    scope.only_allowed && scope.allows(target)
}

pub fn target_of(url: &Url) -> Option<Target> {
    Target::from_url(url.as_str())
}

/// Why nobody may visit this address, whatever was visited before.
pub fn reason(link: &Link, scope: &Scope) -> Option<Reason> {
    if !target_of(&link.url).is_some_and(|target| is_allowed(scope, &target)) {
        return Some(Reason::OutOfScope);
    }
    if matches!(link.kind, Kind::Form(_)) {
        return Some(Reason::Form);
    }
    let address = link.url[url::Position::BeforePath..].to_string();
    let looks = link.looks.replace(['-', '_'], " ");
    let word = word_of_change(&address)
        .or_else(|| word_of_change(&link.text))
        .or_else(|| word_of_change(&link.text.replace(' ', "")))
        .or_else(|| word_of_change(&looks))
        .or_else(|| action_in(&address))
        .or_else(|| action_in(&link.text).filter(|_| link.text.split(' ').count() < 4));
    if let Some(word) = word {
        return Some(Reason::MayChange(word));
    }
    if link.is_action {
        return Some(Reason::IsAction);
    }
    let ending = ending(&link.url);
    FILES.contains(&ending.as_str()).then_some(Reason::File)
}

fn action_in(text: &str) -> Option<String> {
    let text = crate::access::plain(text);
    let mut words = text.split(|c: char| !c.is_ascii_alphanumeric());
    let is_action = |word: &&str| ACTIONS.contains(word) || ACTIONS_IN_TURKISH.contains(word);
    words.find(is_action).map(String::from)
}

fn ending(url: &Url) -> String {
    let name = url.path().rsplit('/').next().unwrap_or_default();
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    ending.to_ascii_lowercase()
}

/// The address without what counts or names a single thing.
fn shape(url: &Url) -> String {
    static NUMBERS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}|\b[0-9a-fA-F]{16,}\b|[0-9]+",
        )
        .expect("a pattern that was tested")
    });
    let mut pairs: Vec<_> = url.query_pairs().collect();
    pairs.sort();
    let query: Vec<_> = pairs.iter().map(|(n, v)| format!("{n}={v}")).collect();
    let text = format!(
        "{}{}?{}",
        &url[..url::Position::BeforePath],
        url.path(),
        query.join("&")
    );
    NUMBERS.replace_all(&text, "#").into_owned()
}

/// The folder, and the names of the parameters.
fn folder(url: &Url) -> String {
    let path = url.path();
    let end = path.rfind('/').unwrap_or(0);
    let mut names: Vec<_> = url.query_pairs().map(|(name, _)| name).collect();
    names.sort();
    names.dedup();
    // A page with parameters is a folder of its own.
    let path = if names.is_empty() { &path[..end] } else { path };
    let start = &url[..url::Position::BeforePath];
    format!("{start}{path}?{}", names.join("&"))
}

fn goes_in_circles(url: &Url) -> bool {
    let mut counts = HashMap::new();
    let parts = url.path().split('/').filter(|part| !part.is_empty());
    parts.into_iter().any(|part| {
        let count = counts.entry(part).or_insert(0);
        *count += 1;
        *count > MOST_REPEATED
    })
}

#[derive(Clone, Debug)]
pub struct Step {
    pub link: Link,
    /// How many links lead there from the start.
    pub depth: usize,
    pub tries: usize,
}

#[derive(Clone, Debug)]
pub struct Skipped {
    pub link: Link,
    pub reason: Reason,
}

/// Everything that was found and not visited yet.
#[derive(Default)]
pub struct Frontier {
    /// Numbers for addresses, shapes and folders, which take less space.
    hasher: RandomState,
    seen: HashSet<u64>,
    shapes: HashMap<u64, usize>,
    folders: HashMap<u64, usize>,
    outside: HashMap<String, usize>,
    links: VecDeque<Step>,
    /// They may not exist, so they come last.
    mentions: VecDeque<Step>,
    pub skipped: Vec<Skipped>,
    /// Those that say little: links to other hosts, and those with others
    /// like them.
    rest: [Vec<Skipped>; 2],
    /// How many were left out in all.
    pub skipped_count: usize,
}

impl Frontier {
    pub fn waiting(&self) -> usize {
        self.links.len() + self.mentions.len()
    }

    /// The next ones, in order.
    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        self.links.iter().chain(&self.mentions)
    }

    /// Takes in a link, unless it is known. Returns whether it is new and
    /// will be visited.
    pub fn add(&mut self, link: Link, depth: usize, deepest: usize, scope: &Scope) -> bool {
        let is_form = matches!(link.kind, Kind::Form(_));
        let name = match &link.kind {
            // The search on top of every page is always the same one.
            Kind::Form(form) => {
                let names: Vec<_> = form.fields.iter().map(|(name, _)| name.as_str()).collect();
                format!("{} {} {names:?}", form.method, folder(&link.url))
            }
            _ => link.url.to_string(),
        };
        let is_plain = !is_form && LOOKS.contains(&ending(&link.url).as_str());
        let is_full = self.seen.len() >= MOST_SEEN || self.waiting() >= MOST_WAITING;
        if is_plain || is_full || !self.seen.insert(self.hasher.hash_one(name)) {
            return false;
        }
        if let Some(reason) = reason(&link, scope) {
            self.skip(link, reason);
            return false;
        }
        if depth > deepest || goes_in_circles(&link.url) {
            self.skip(link, Reason::TooDeep);
            return false;
        }
        let alike = self.shapes.entry(self.hasher.hash_one(shape(&link.url)));
        let alike = alike.or_default();
        let in_folder = self.folders.entry(self.hasher.hash_one(folder(&link.url)));
        let in_folder = in_folder.or_default();
        if *alike >= MOST_ALIKE || *in_folder >= MOST_IN_FOLDER {
            self.skip(link, Reason::ManyAlike);
            return false;
        }
        *alike += 1;
        *in_folder += 1;
        let step = Step {
            link,
            depth,
            tries: 0,
        };
        match step.link.kind {
            Kind::Mention => self.mentions.push_back(step),
            _ => self.links.push_back(step),
        }
        true
    }

    pub fn skip(&mut self, link: Link, reason: Reason) {
        self.skipped_count += 1;
        let list = match reason {
            Reason::OutOfScope => {
                let host = link.url.host_str().unwrap_or_default().to_string();
                if self.outside.len() >= MOST_SKIPPED {
                    return;
                }
                let count = self.outside.entry(host).or_default();
                *count += 1;
                if *count > MOST_OUTSIDE {
                    return;
                }
                &mut self.rest[0]
            }
            Reason::ManyAlike => &mut self.rest[1],
            _ => &mut self.skipped,
        };
        if list.len() < MOST_SKIPPED {
            list.push(Skipped { link, reason });
        }
    }

    /// How many are kept.
    pub fn listed(&self) -> usize {
        self.skipped.len() + self.rest[0].len() + self.rest[1].len()
    }

    pub fn listed_at(&self, mut at: usize) -> Option<&Skipped> {
        for list in [&self.skipped, &self.rest[0], &self.rest[1]] {
            if let Some(own) = list.get(at) {
                return Some(own);
            }
            at -= list.len();
        }
        None
    }

    pub fn next(&mut self) -> Option<Step> {
        self.links.pop_front().or_else(|| self.mentions.pop_front())
    }

    pub fn put_back(&mut self, step: Step) {
        self.links.push_front(step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope() -> Scope {
        Scope {
            only_allowed: true,
            allowed_hosts: "a.test".into(),
            ..Default::default()
        }
    }

    fn link(to: &str, text: &str) -> Link {
        Link {
            url: Url::parse("https://a.test/").unwrap().join(to).unwrap(),
            kind: Kind::Link,
            text: text.into(),
            looks: String::new(),
            is_action: false,
        }
    }

    #[test]
    fn only_harmless_links_on_allowed_hosts() {
        for (to, text) in [
            ("/", "Home"),
            ("/orders/7", "Order 7"),
            ("/silver-rings", "Silver"),
            ("/about?x=preset", "Our addresses"),
            ("/blog/hello", "How we send orders and pay for them"),
            ("/urunler?sirala=fiyat", "Ürünler"),
        ] {
            assert_eq!(reason(&link(to, text), &scope()), None, "{to} {text}");
        }
        for (to, text) in [
            ("/account/logout", ""),
            ("/a?x=7", "Delete"),
            ("/a?x=7", "Sil"),
            ("/a?x=7", "Çıkış yap"),
            ("/a?x=7", "ÇIKIŞ"),
            ("/a?x=7", "Log out"),
            ("/a?x=7", "Sign  out"),
            ("/a?x=7", "İptal et"),
            ("/a?x=7", "Kaldır"),
            ("/a?x=7", "Add to cart"),
            ("/hesap/%C3%A7%C4%B1k%C4%B1%C5%9F", ""),
            ("/cart/add/7", ""),
            ("/do?action=remove", ""),
            ("/uye/sil?id=1", ""),
            ("/%64elete/1", ""),
        ] {
            let found = reason(&link(to, text), &scope());
            assert!(matches!(found, Some(Reason::MayChange(_))), "{to} {text}");
        }
        let trash = Link {
            looks: "btn fa-trash".into(),
            ..link("/a?x=7", "")
        };
        assert!(matches!(
            reason(&trash, &scope()),
            Some(Reason::MayChange(_))
        ));
        let ask = Link {
            is_action: true,
            ..link("/a", "")
        };
        assert_eq!(reason(&ask, &scope()), Some(Reason::IsAction));
        assert_eq!(reason(&link("/a.PDF", ""), &scope()), Some(Reason::File));
        for to in [
            "https://b.test/",
            "http://aa.test/",
            "https://a.test.evil.test/",
        ] {
            assert_eq!(reason(&link(to, ""), &scope()), Some(Reason::OutOfScope));
        }
        // Without a site that somebody named, nothing is allowed.
        let everything = Scope::default();
        assert_eq!(
            reason(&link("/", ""), &everything),
            Some(Reason::OutOfScope)
        );
    }

    #[test]
    fn a_site_without_an_end_has_one() {
        let mut frontier = Frontier::default();
        let mut add = |to: &str| frontier.add(link(to, ""), 1, 20, &scope());
        assert!(add("/a") && !add("/a") && add("/a?x=1") && add("/A"));
        assert!(!add("/a.css"), "nobody needs it");
        let days = (1..200).filter(|day| add(&format!("/calendar/2026-01-{day}?d={day}")));
        assert_eq!(days.count(), MOST_ALIKE);
        let ids = (0..200).filter(|i| add(&format!("/x/{i:08x}-0000-4000-8000-00000000000a")));
        assert_eq!(ids.count(), MOST_ALIKE);
        let word = |i: u32| char::from_u32('a' as u32 + i % 26).unwrap();
        let words = (0..600).map(|i| format!("{}{}", word(i / 26), word(i)));
        let posts = words.clone().filter(|word| add(&format!("/blog/{word}")));
        assert_eq!(posts.count(), MOST_IN_FOLDER);
        let searches = words.filter(|word| add(&format!("/search?q={word}")));
        assert_eq!(searches.count(), MOST_IN_FOLDER);
        assert!(add("/en/a/en/b/en/c") && !add("/en/a/en/b/en/c/en/d"));
        assert!(!frontier.add(link("/deep", ""), 21, 20, &scope()));
        let last = frontier.skipped.last().unwrap();
        assert_eq!(last.reason, Reason::TooDeep);

        let before = frontier.listed();
        for i in 0..1000 {
            let form = Link {
                kind: Kind::Form(Default::default()),
                ..link(&format!("/help/{i}.html"), "Search")
            };
            frontier.add(form, 1, 20, &scope());
            frontier.add(link(&format!("https://b.test/{i}"), ""), 1, 20, &scope());
        }
        assert_eq!(frontier.listed(), before + 1 + MOST_OUTSIDE);
        assert!(frontier.listed_at(frontier.listed()).is_none());
    }

    #[test]
    fn guesses_come_after_links() {
        let mut frontier = Frontier::default();
        let guess = Link {
            kind: Kind::Mention,
            ..link("/api", "")
        };
        frontier.add(guess, 1, 9, &scope());
        frontier.add(link("/page", ""), 1, 9, &scope());
        assert_eq!(frontier.waiting(), 2);
        assert_eq!(frontier.next().unwrap().link.url.path(), "/page");
        assert_eq!(frontier.next().unwrap().link.url.path(), "/api");
        assert!(frontier.next().is_none());
    }
}
