//! What went wrong in the background, for the list in the top bar and for a
//! file that can be attached to a report.
//!
//! Neither holds messages, only which host had which problem.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::models::now;
use crate::storage;

/// The list and the file only grow up to this.
const MOST: usize = 100;
const MAX_FILE: u64 = 1 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub text: String,
    /// The exact error, for those who can read it.
    pub detail: String,
    /// The host whose traffic could pass undecrypted to avoid this.
    pub host: Option<String>,
    /// How often it happened, and when for the last time.
    pub count: usize,
    pub last: String,
}

struct State {
    list: Vec<Problem>,
    file: Option<PathBuf>,
}

static STATE: Mutex<State> = Mutex::new(State {
    list: Vec::new(),
    file: None,
});

/// Follows the setting to keep traffic, as the file tells visited hosts.
pub fn keep_file(is_on: bool) {
    let path = storage::dir().join("problems.log");
    if !is_on {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(older(&path));
    }
    if let Ok(mut state) = STATE.lock() {
        state.file = is_on.then_some(path);
    }
}

/// Shows a problem that the user can do something about.
pub fn tell(text: impl Into<String>, detail: impl ToString) {
    add(text.into(), detail.to_string(), None);
}

/// The same for one that ends when the host is no longer decrypted.
pub fn tell_about_host(host: &str, text: String, detail: impl ToString) {
    add(text, detail.to_string(), Some(host.to_string()));
}

/// Only writes it down. For what happens in everyday traffic.
pub fn note(text: &str) {
    eprintln!("[AJProxy] {text}");
    let file = STATE.lock().ok().and_then(|state| state.file.clone());
    if let Some(file) = file {
        // There is nobody left to tell when this fails.
        let _ = write(&file, text);
    }
}

fn add(text: String, detail: String, host: Option<String>) {
    note(&format!("{text}: {detail}"));
    if let Ok(mut state) = STATE.lock() {
        let old = state.list.iter().position(|old| old.text == text);
        let count = old.map_or(0, |at| state.list.remove(at).count) + 1;
        state.list.insert(
            0,
            Problem {
                text,
                detail,
                host,
                count,
                last: now(),
            },
        );
        state.list.truncate(MOST);
    }
    crate::proxy::store::wake_ui();
}

/// The newest ones first.
pub fn list() -> Vec<Problem> {
    STATE
        .lock()
        .map(|state| state.list.clone())
        .unwrap_or_default()
}

pub fn clear() {
    if let Ok(mut state) = STATE.lock() {
        state.list.clear();
    }
}

/// Also notes errors of the program itself. The connection or page in which
/// one happens ends, everything else goes on.
pub fn watch_for_crashes() {
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        usual(info);
        // Not the message, as it can quote traffic.
        let place = info.location().map(ToString::to_string).unwrap_or_default();
        let version = env!("CARGO_PKG_VERSION");
        tell(
            "An error in AJProxy itself",
            format!("version {version}, {place}"),
        );
    }));
}

fn write(path: &Path, text: &str) -> std::io::Result<()> {
    if fs::metadata(path).is_ok_and(|file| file.len() > MAX_FILE) {
        fs::rename(path, older(path))?;
    }
    let mut file = storage::private(OpenOptions::new().create(true).append(true)).open(path)?;
    // A single call, so that lines of several threads do not mix.
    file.write_all(format!("{} {}\n", now(), text.replace('\n', " ")).as_bytes())
}

fn older(path: &Path) -> PathBuf {
    path.with_extension("old.log")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_stays_small() {
        let path =
            std::env::temp_dir().join(format!("ajproxy-{}-problems.log", std::process::id()));
        for _ in 0..25 {
            write(&path, &"x\n".repeat(50_000)).unwrap();
        }
        let sizes = [&path, &older(&path)].map(|path| fs::metadata(path).unwrap().len());
        assert!(
            sizes.iter().all(|size| *size < MAX_FILE + 200_000),
            "{sizes:?}"
        );
        write(&path, "one line\nonly").unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.ends_with(" one line only\n"));
        fs::remove_file(older(&path)).unwrap();
        fs::remove_file(path).unwrap();
    }
}
