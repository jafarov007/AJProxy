//! The texts that go into the markers: typed, from a file or numbers.

use std::collections::HashMap;
use std::fs;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::SystemTime;

use crate::codec;
use crate::models::EncodingType;

/// The payloads of one position. Copies share the content.
#[derive(Clone)]
pub struct Payloads {
    pub source: Source,
    changes: Arc<[Change]>,
}

#[derive(Clone)]
pub enum Source {
    Lines(Arc<Lines>),
    Numbers(Numbers),
}

/// What is done with every payload before it is sent.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Change {
    Before(String),
    After(String),
    Lowercase,
    Uppercase,
    Encode(EncodingType),
}

impl Change {
    fn apply(&self, text: String) -> String {
        match self {
            Self::Before(other) => format!("{other}{text}"),
            Self::After(other) => text + other.as_str(),
            Self::Lowercase => text.to_lowercase(),
            Self::Uppercase => text.to_uppercase(),
            // Only tokens can fail, and those are not offered.
            Self::Encode(kind) => codec::encode(*kind, text.as_bytes(), "")
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .unwrap_or(text),
        }
    }
}

impl Payloads {
    pub fn new(source: Source, changes: &[Change]) -> Self {
        Self {
            source,
            changes: changes.into(),
        }
    }

    pub fn from_text(text: &str) -> Self {
        Self::new(Source::from_text(text), &[])
    }

    pub fn len(&self) -> usize {
        match &self.source {
            Source::Lines(lines) => lines.len(),
            Source::Numbers(numbers) => numbers.len(),
        }
    }

    /// The payload as it is in the list.
    pub fn get(&self, index: usize) -> Option<String> {
        match &self.source {
            Source::Lines(lines) => lines.get(index),
            Source::Numbers(numbers) => numbers.get(index),
        }
    }

    /// The payload as it is sent.
    pub fn changed(&self, payload: String) -> String {
        let changes = self.changes.iter();
        changes.fold(payload, |text, change| change.apply(text))
    }
}

impl Source {
    pub fn from_text(text: &str) -> Self {
        Self::Lines(Arc::new(Lines::new(text.as_bytes().to_vec())))
    }
}

/// Lines that are not empty. Lists of passwords have millions of them, so
/// only the place of every 64th one is kept.
pub struct Lines {
    text: Vec<u8>,
    places: Vec<usize>,
    count: usize,
}

const EVERY: usize = 64;

impl Lines {
    pub fn new(mut text: Vec<u8>) -> Self {
        if text.starts_with(b"\xEF\xBB\xBF") {
            text.drain(..3);
        }
        let mut places = vec![];
        let mut count = 0;
        for (at, _) in lines_from(&text, 0) {
            if count % EVERY == 0 {
                places.push(at);
            }
            count += 1;
        }
        Self {
            text,
            places,
            count,
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn size(&self) -> usize {
        self.text.len()
    }

    pub fn get(&self, index: usize) -> Option<String> {
        let place = *self.places.get(index / EVERY)?;
        let (_, line) = lines_from(&self.text, place).nth(index % EVERY)?;
        Some(match std::str::from_utf8(line) {
            Ok(text) => text.to_string(),
            // Old lists are in Latin-1, where each byte is a letter.
            Err(_) => line.iter().map(|byte| *byte as char).collect(),
        })
    }
}

/// Lines with their places, without line ends and without empty ones.
fn lines_from(text: &[u8], mut at: usize) -> impl Iterator<Item = (usize, &[u8])> {
    std::iter::from_fn(move || {
        while at < text.len() {
            let start = at;
            let end = memchr::memchr(b'\n', &text[at..]).map_or(text.len(), |n| at + n);
            at = end + 1;
            let line = &text[start..end];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if !line.is_empty() {
                return Some((start, line));
            }
        }
        None
    })
}

/// Numbers from one to another, in both directions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Numbers {
    from: i64,
    /// Below zero when the numbers get smaller.
    step: i128,
    /// Shorter numbers get zeros in front.
    digits: usize,
    count: usize,
}

impl Numbers {
    /// Expects what somebody typed. `001` stands for numbers with at least
    /// three digits.
    pub fn new(from: &str, to: &str, step: &str) -> Result<Self, &'static str> {
        let number = |text: &str| text.trim().parse::<i64>().ok();
        let first = number(from).ok_or("Enter a whole number to start from")?;
        let last = number(to).ok_or("Enter a whole number to end at")?;
        let step = match step.trim() {
            "" => 1,
            step => number(step)
                .map(|step| i128::from(step).abs())
                .filter(|step| *step > 0)
                .ok_or("Enter a step such as 1 or 10")?,
        };
        let digits = |text: &str| {
            let text = text.trim().trim_start_matches(['-', '+']);
            if text.len() > 1 && text.starts_with('0') {
                text.len()
            } else {
                0
            }
        };
        let way = i128::from(last) - i128::from(first);
        Ok(Self {
            from: first,
            step: if way < 0 { -step } else { step },
            digits: digits(from).max(digits(to)),
            count: usize::try_from(way.abs() / step + 1).unwrap_or(usize::MAX),
        })
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn get(&self, index: usize) -> Option<String> {
        if index >= self.count {
            return None;
        }
        let number = i128::from(self.from) + index as i128 * self.step;
        let sign = if number < 0 { "-" } else { "" };
        let width = self.digits;
        Some(format!("{sign}{:0width$}", number.abs()))
    }
}

/// When a file was changed, and its size.
type Stamp = (Option<SystemTime>, u64);

type Read = Result<(Stamp, Arc<Lines>), String>;

enum File {
    Reading(Receiver<Read>),
    Ready(Read),
}

/// The lists on the disk that are in use. They are read in the background,
/// since large ones take a while.
#[derive(Default)]
pub struct Files(HashMap<String, File>);

impl Files {
    /// `None` as long as the file is being read. `wake` runs afterwards.
    pub fn get(
        &mut self,
        path: &str,
        wake: impl FnOnce() + Send + 'static,
    ) -> Option<Result<Arc<Lines>, String>> {
        let file = self.0.entry(path.to_string()).or_insert_with(|| {
            let (sender, receiver) = channel();
            let path = path.to_string();
            std::thread::spawn(move || {
                let _ = sender.send(read(&path));
                wake();
            });
            File::Reading(receiver)
        });
        if let File::Reading(receiver) = file {
            use std::sync::mpsc::TryRecvError;
            *file = match receiver.try_recv() {
                Ok(read) => File::Ready(read),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => {
                    File::Ready(Err("The file could not be read".into()))
                }
            };
        }
        match file {
            File::Reading(_) => None,
            File::Ready(read) => Some(read.as_ref().map(|r| r.1.clone()).map_err(Clone::clone)),
        }
    }

    /// Forgets files that changed or could not be read, so that the next
    /// `get` reads them again.
    pub fn check(&mut self) {
        self.0.retain(|path, file| match file {
            File::Reading(_) => true,
            File::Ready(Ok((stamp, _))) => stamp_of(path).is_ok_and(|(now, _)| now == *stamp),
            File::Ready(Err(_)) => false,
        });
    }

    /// Frees the lists that no set uses any more.
    pub fn keep_only(&mut self, paths: &[&str]) {
        self.0.retain(|path, _| paths.contains(&path.as_str()));
    }
}

fn stamp_of(path: &str) -> Result<(Stamp, fs::Metadata), String> {
    let data = fs::metadata(path).map_err(|e| format!("The file cannot be read: {e}"))?;
    Ok(((data.modified().ok(), data.len()), data))
}

fn read(path: &str) -> Read {
    /// The whole list is in memory during the attack.
    const MAX_SIZE: u64 = 1 << 30;

    let (stamp, data) = stamp_of(path)?;
    if !data.is_file() {
        return Err("This is not a file".into());
    }
    if data.len() > MAX_SIZE {
        return Err("The file is larger than 1 GB. Divide it first.".into());
    }
    let text = fs::read(path).map_err(|e| format!("The file cannot be read: {e}"))?;
    let lines = Lines::new(text);
    if lines.len() == 0 {
        return Err("The file has no lines".into());
    }
    Ok((stamp, Arc::new(lines)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(payloads: &Payloads) -> Vec<String> {
        (0..payloads.len())
            .map(|i| payloads.get(i).unwrap())
            .collect()
    }

    #[test]
    fn lines_are_found_again() {
        let text = "\u{feff}a\r\n\n b \nç\n\r\nlast";
        assert_eq!(all(&Payloads::from_text(text)), ["a", " b ", "ç", "last"]);
        assert_eq!(Payloads::from_text("\n\n").len(), 0);
        assert_eq!(Payloads::from_text("a\n").get(1), None);
        let many: Vec<_> = (0..1000).map(|i| format!("word {i}")).collect();
        assert_eq!(all(&Payloads::from_text(&many.join("\n\n"))), many);
        let old = Lines::new(b"caf\xE9\nna\xC3\xAFve".to_vec());
        assert_eq!(old.get(0).unwrap(), "café");
        assert_eq!(old.get(1).unwrap(), "naïve");
    }

    #[test]
    fn changes_are_made_in_order() {
        use Change::*;
        let changed = |text: &str, changes: &[Change]| {
            let payloads = Payloads::new(Source::from_text(text), changes);
            payloads.changed(payloads.get(0).unwrap())
        };
        let basic = [Before("admin:".into()), Encode(EncodingType::Base64)];
        assert_eq!(changed("secret", &basic), "YWRtaW46c2VjcmV0");
        let turned = [Encode(EncodingType::Base64), Before("admin:".into())];
        assert_eq!(changed("secret", &turned), "admin:c2VjcmV0");
        assert_eq!(changed("Ç", &[Lowercase, After("!".into())]), "ç!");
        let hash = [Encode(EncodingType::MD5), Uppercase];
        assert_eq!(changed("a", &hash), "0CC175B9C0F1B6A831C399E269772661");
        assert_eq!(changed("a b", &[Encode(EncodingType::URL)]), "a%20b");
        assert_eq!(changed("a", &[]), "a");
    }

    #[test]
    fn numbers_go_both_ways() {
        let list = |from, to, step| {
            let numbers = Numbers::new(from, to, step).unwrap();
            all(&Payloads::new(Source::Numbers(numbers), &[]))
        };
        assert_eq!(list("1", "4", ""), ["1", "2", "3", "4"]);
        assert_eq!(list("8", "11", "2"), ["8", "10"]);
        assert_eq!(list("1", "-1", "1"), ["1", "0", "-1"]);
        assert_eq!(list("098", "101", "1"), ["098", "099", "100", "101"]);
        assert_eq!(list("-01", "1", "1"), ["-01", "00", "01"]);
        assert_eq!(list("0", "0", "5"), ["0"]);
        let huge = Numbers::new(&i64::MIN.to_string(), &i64::MAX.to_string(), "1").unwrap();
        assert_eq!(huge.len(), usize::MAX);
        assert_eq!(huge.get(0).unwrap(), i64::MIN.to_string());
        for (from, to, step) in [("", "1", "1"), ("1", "x", "1"), ("1", "2", "0")] {
            assert!(Numbers::new(from, to, step).is_err());
        }
    }

    #[test]
    fn files_are_read_again_when_they_change() {
        let path = std::env::temp_dir().join(format!("ajproxy_list_{}", std::process::id()));
        let name = path.to_str().unwrap().to_string();
        let mut files = Files::default();
        let wait = |files: &mut Files, name: &str| loop {
            if let Some(result) = files.get(name, || {}) {
                return result.map(|lines| lines.len());
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        assert!(wait(&mut files, &name).is_err());
        fs::write(&path, "a\nb\n").unwrap();
        assert!(wait(&mut files, &name).is_err(), "nobody asked to look");
        files.check();
        assert_eq!(wait(&mut files, &name), Ok(2));
        fs::write(&path, "a\nb\nc\n").unwrap();
        files.check();
        assert_eq!(wait(&mut files, &name), Ok(3));
        fs::write(&path, "\n").unwrap();
        files.check();
        assert_eq!(wait(&mut files, &name), Err("The file has no lines".into()));
        fs::remove_file(&path).unwrap();
        let folder = std::env::temp_dir();
        let folder = folder.to_str().unwrap();
        assert_eq!(wait(&mut files, folder), Err("This is not a file".into()));
        files.keep_only(&[]);
        assert!(files.0.is_empty());
    }
}
