//! Adds the CA certificate to the trust stores of this computer, only when
//! the user asks for it.

#[cfg_attr(target_os = "linux", path = "cert_installer/linux.rs")]
#[cfg_attr(target_os = "macos", path = "cert_installer/macos.rs")]
#[cfg_attr(target_os = "windows", path = "cert_installer/windows.rs")]
mod platform;

use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What to tell the user, or why it failed.
pub type Outcome = Result<String, String>;

static JOB: Mutex<Job> = Mutex::new(Job::Idle);

enum Job {
    Idle,
    Running,
    Done(Outcome),
}

#[derive(Clone, Copy)]
pub enum Action {
    Trust,
    Distrust,
}

/// Who keeps a list of trusted authorities.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum Kind {
    System,
    Chrome,
    Firefox,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Store {
    pub kind: Kind,
    pub profiles: usize,
    /// Profiles that trust the current certificate.
    pub trusted: usize,
}

impl Store {
    pub fn is_trusted(&self) -> bool {
        self.trusted == self.profiles
    }

    pub fn name(&self) -> &'static str {
        match self.kind {
            Kind::System if crate::looks_like_linux() => "This computer",
            Kind::System => "Your user account",
            Kind::Chrome => "Chrome and Chromium",
            Kind::Firefox => "Firefox",
        }
    }
}

struct Known {
    stores: Option<Vec<Store>>,
    /// See `missing_tool`.
    tool: Option<String>,
    checked_at: Option<Instant>,
    is_checking: bool,
    /// Counts the changes, so that a check which started before the last one
    /// does not hide it.
    changes: u32,
}

static KNOWN: Mutex<Known> = Mutex::new(Known {
    stores: None,
    tool: None,
    checked_at: None,
    is_checking: false,
    changes: 0,
});

/// Which stores trust the current certificate, `None` until that is known.
/// Asking them runs programs, so it happens in the background.
pub fn stores() -> Option<Vec<Store>> {
    let mut known = KNOWN.lock().ok()?;
    let is_old = known
        .checked_at
        .is_none_or(|at| at.elapsed() > Duration::from_secs(20));
    #[cfg(test)]
    let is_old = is_old && !crate::testing::draws_pages();
    if is_old && !known.is_checking {
        known.is_checking = true;
        let changes = known.changes;
        std::thread::spawn(move || {
            let stores = platform::stores(&super::cert::get_cert_path());
            let tool = how_to_install_the_tool();
            if let Ok(mut known) = KNOWN.lock() {
                known.tool = tool;
                known.stores = Some(stores);
                known.checked_at = (known.changes == changes).then(Instant::now);
                known.is_checking = false;
            }
            crate::wake::wake_ui();
        });
    }
    known.stores.clone()
}

/// The command that installs `certutil`, if browsers on this computer need it
/// and it is missing. As old as `stores`.
pub fn missing_tool() -> Option<String> {
    KNOWN.lock().ok()?.tool.clone()
}

/// The same, asked right now. Firefox and Chrome keep their certificates in
/// stores that only this program can change. Not every Linux has it, and an
/// AppImage cannot bring it along like a package.
pub fn how_to_install_the_tool() -> Option<String> {
    if !cfg!(target_os = "linux") || is_in_path("certutil") {
        return None;
    }
    let commands = [
        ("apt", "sudo apt install libnss3-tools"),
        ("dnf", "sudo dnf install nss-tools"),
        ("zypper", "sudo zypper install mozilla-nss-tools"),
        ("pacman", "sudo pacman -S nss"),
        ("apk", "sudo apk add nss-tools"),
    ];
    let known = commands.iter().find(|(manager, _)| is_in_path(manager));
    // The usual name, for whoever has to look for it.
    Some(known.map_or("libnss3-tools", |(_, command)| command).into())
}

fn is_in_path(program: &str) -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path).any(|dir| dir.join(program).is_file());
    found
}

/// Asks the stores again, after the certificate or a store changed.
pub fn check_again() {
    if let Ok(mut known) = KNOWN.lock() {
        known.checked_at = None;
        known.changes += 1;
    }
}

#[cfg(all(test, target_os = "linux"))]
pub fn is_checking() -> bool {
    KNOWN.lock().unwrap().is_checking
}

#[cfg(test)]
pub fn pretend(stores: Vec<Store>) {
    if let Ok(mut known) = KNOWN.lock() {
        known.stores = Some(stores);
    }
}

/// The system asks for a password, which may take a while. `only` limits the
/// change to one store.
pub fn start(action: Action, only: Option<Kind>) {
    if let Ok(mut job) = JOB.lock() {
        if matches!(*job, Job::Running) {
            return;
        }
        *job = Job::Running;
    }
    std::thread::spawn(move || {
        let outcome = match super::cert::authority() {
            Ok(_) => match action {
                Action::Trust => platform::trust(&super::cert::get_cert_path(), only),
                Action::Distrust => platform::distrust(only),
            },
            Err(error) => Err(error.to_string()),
        };
        if let Ok(mut job) = JOB.lock() {
            *job = Job::Done(outcome);
        }
        check_again();
        crate::wake::wake_ui();
    });
}

pub fn is_running() -> bool {
    JOB.lock().is_ok_and(|job| matches!(*job, Job::Running))
}

/// The result of the last job, once.
pub fn take_outcome() -> Option<Outcome> {
    let mut job = JOB.lock().ok()?;
    if !matches!(*job, Job::Done(_)) {
        return None;
    }
    match std::mem::replace(&mut *job, Job::Idle) {
        Job::Done(outcome) => Some(outcome),
        _ => None,
    }
}

/// Runs a program and returns what it printed as an error when it fails.
fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => match how_to_install_the_tool() {
                Some(command) if program == "certutil" => {
                    format!("certutil is not installed. Run this in a terminal: {command}")
                }
                _ => format!("{program} is not installed"),
            },
            _ => format!("{program}: {error}"),
        })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).to_string());
    }
    let text = [output.stderr, output.stdout].concat();
    let text = String::from_utf8_lossy(&text);
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("failed");
    Err(format!("{program}: {}", line.trim()))
}

/// Whether a PEM text holds the certificate of this file.
#[cfg_attr(windows, allow(dead_code))]
fn is_same(pem: &str, cert: &std::path::Path) -> bool {
    use openssl::x509::X509;
    let read = |pem: &[u8]| X509::from_pem(pem).and_then(|cert| cert.to_der()).ok();
    let own = std::fs::read(cert).ok().and_then(|pem| read(&pem));
    own.is_some() && read(pem.as_bytes()) == own
}
