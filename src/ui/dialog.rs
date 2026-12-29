//! Asks for files with the dialogs of the system.

use std::path::PathBuf;

/// Name of a kind of file, with its possible endings. Without endings, every
/// file can be chosen.
pub type Kind<'a> = (&'a str, &'a [&'a str]);

#[cfg_attr(test, allow(dead_code))]
mod system {
    use super::*;
    use crate::lang::t;
    use rfd::FileDialog;

    pub fn save(name: &str, (kind, endings): Kind) -> Option<PathBuf> {
        let dialog = FileDialog::new().set_file_name(name);
        dialog.add_filter(t(kind), endings).save_file()
    }

    pub fn open(title: &str, (kind, endings): Kind) -> Option<PathBuf> {
        let dialog = FileDialog::new().set_title(t(title));
        match endings {
            [] => dialog.pick_file(),
            _ => dialog.add_filter(t(kind), endings).pick_file(),
        }
    }

    pub fn open_several(title: &str, (kind, endings): Kind) -> Option<Vec<PathBuf>> {
        let dialog = FileDialog::new().set_title(t(title));
        dialog.add_filter(t(kind), endings).pick_files()
    }
}

#[cfg(test)]
pub use pretended::{open, open_several, save};

#[cfg(not(test))]
pub use system::{open, open_several, save};

/// Tests choose the files in advance. A dialog that they do not expect fails.
#[cfg(test)]
pub mod pretended {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    static ANSWER: Mutex<Option<Option<Vec<PathBuf>>>> = Mutex::new(None);
    static CLOSES_ALL: AtomicBool = AtomicBool::new(false);

    /// `None` stands for closing the dialog.
    pub fn answer_next(files: Option<Vec<PathBuf>>) {
        *ANSWER.lock().unwrap() = Some(files);
    }

    /// From now on every dialog is closed without an answer.
    pub fn close_all() {
        CLOSES_ALL.store(true, Ordering::Relaxed);
    }

    pub fn is_answered() -> bool {
        ANSWER.lock().unwrap().is_none()
    }

    fn take(what: &str) -> Option<Vec<PathBuf>> {
        if CLOSES_ALL.load(Ordering::Relaxed) {
            return None;
        }
        let answer = ANSWER.lock().unwrap().take();
        answer.unwrap_or_else(|| panic!("an unexpected dialog opened: {what}"))
    }

    pub fn save(name: &str, _: Kind) -> Option<PathBuf> {
        // The dialog suggests the name, the test only chooses the folder.
        take(name).map(|files| files[0].join(name))
    }

    pub fn open(title: &str, _: Kind) -> Option<PathBuf> {
        take(title).map(|files| files[0].clone())
    }

    pub fn open_several(title: &str, _: Kind) -> Option<Vec<PathBuf>> {
        take(title)
    }
}
