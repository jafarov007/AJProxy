//! Adds the CA certificate to the trust stores of this computer, only when
//! the user asks for it.

#[cfg_attr(target_os = "linux", path = "cert_installer/linux.rs")]
#[cfg_attr(target_os = "macos", path = "cert_installer/macos.rs")]
#[cfg_attr(target_os = "windows", path = "cert_installer/windows.rs")]
mod platform;

use std::process::{Command, Stdio};
use std::sync::Mutex;

/// What to tell the user, or why it failed.
pub type Outcome = Result<String, String>;

lazy_static::lazy_static! {
    static ref JOB: Mutex<Job> = Mutex::new(Job::Idle);
}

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

/// The system asks for a password, which may take a while.
pub fn start(action: Action) {
    if let Ok(mut job) = JOB.lock() {
        if matches!(*job, Job::Running) {
            return;
        }
        *job = Job::Running;
    }
    std::thread::spawn(move || {
        let outcome = match super::cert::authority() {
            Ok(_) => match action {
                Action::Trust => platform::trust(&super::cert::get_cert_path()),
                Action::Distrust => platform::distrust(),
            },
            Err(error) => Err(error.to_string()),
        };
        if let Ok(mut job) = JOB.lock() {
            *job = Job::Done(outcome);
        }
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
fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!("{program} is not installed"),
            _ => format!("{program}: {error}"),
        })?;
    if output.status.success() {
        return Ok(());
    }
    let text = [output.stderr, output.stdout].concat();
    let text = String::from_utf8_lossy(&text);
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("failed");
    Err(format!("{program}: {}", line.trim()))
}
