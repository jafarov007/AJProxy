//! Opens a browser that sends everything through AJProxy.
//!
//! Every browser gets a profile of its own, which knows the proxy and trusts
//! its certificate. The user's profiles and trust stores stay unchanged.

mod firefox;
#[cfg(feature = "built-in-browser")]
pub mod window;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::proxy::{cert, cert_installer};

/// Comes from the proxy itself, see `landing.rs`.
pub const START_PAGE: &str = "http://ajproxy/";

#[cfg(target_os = "linux")]
const CHROME: &[&str] = &[
    "google-chrome",
    "google-chrome-stable",
    "chromium",
    "chromium-browser",
    "brave-browser",
    "microsoft-edge",
];
#[cfg(target_os = "macos")]
const CHROME: &[&str] = &[
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Chromium.app/Contents/MacOS/Chromium",
    "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
];
#[cfg(target_os = "windows")]
const CHROME: &[&str] = &[
    r"%ProgramFiles%\Google\Chrome\Application\chrome.exe",
    r"%ProgramFiles(x86)%\Google\Chrome\Application\chrome.exe",
    r"%LocalAppData%\Google\Chrome\Application\chrome.exe",
    r"%ProgramFiles(x86)%\Microsoft\Edge\Application\msedge.exe",
    r"%ProgramFiles%\Microsoft\Edge\Application\msedge.exe",
];

#[cfg(target_os = "linux")]
const FIREFOX: &[&str] = &["firefox", "firefox-esr"];
#[cfg(target_os = "macos")]
const FIREFOX: &[&str] = &["/Applications/Firefox.app/Contents/MacOS/firefox"];
#[cfg(target_os = "windows")]
const FIREFOX: &[&str] = &[
    r"%ProgramFiles%\Mozilla Firefox\firefox.exe",
    r"%ProgramFiles(x86)%\Mozilla Firefox\firefox.exe",
];

/// The address of a listener as seen from this computer.
#[derive(Clone, Debug, PartialEq)]
pub struct Proxy {
    pub host: String,
    pub port: u16,
}

impl Proxy {
    /// A listener on all interfaces is reached over the loopback one.
    pub fn new(bind_address: &str, port: u16) -> Self {
        let host = match bind_address.trim().trim_matches(['[', ']']) {
            "" | "0.0.0.0" => "127.0.0.1",
            "::" => "::1",
            address => address,
        };
        Self {
            host: host.to_string(),
            port,
        }
    }

    fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

/// Starts the first browser that works and returns what to tell the user.
/// Takes a moment, so call it from a separate thread.
pub fn open(proxy: &Proxy, url: &str) -> Result<String, String> {
    let profiles = crate::storage::dir();
    let mut problems = Vec::new();

    for program in installed(CHROME) {
        let profile = profiles.join(format!("chrome_profile_{}", proxy.port));
        let args = chrome_args(proxy, &profile, url)?;
        match start(Command::new(&program).args(args)) {
            Ok(()) => return Ok(format!("{} started", name(&program))),
            Err(error) => problems.push(format!("{}: {error}", name(&program))),
        }
    }
    for program in installed(FIREFOX) {
        let result = firefox::prepare(&program, &profiles, proxy).and_then(|(profile, trusted)| {
            let mut command = Command::new(&program);
            command
                .args(["--no-remote", "--profile"])
                .arg(profile)
                .arg(url);
            start(&mut command).map(|()| trusted)
        });
        match result {
            Ok(true) => return Ok("Firefox started".into()),
            Ok(false) => {
                if let Some(command) = cert_installer::how_to_install_the_tool() {
                    crate::problems::tell(
                        "Firefox does not trust the certificate, because certutil is not installed",
                        format!(
                            "HTTPS pages show a warning and cannot be read. Run this in a \
                             terminal, close Firefox and press Open browser again: {command}"
                        ),
                    );
                    return Ok(
                        "Firefox started, but it does not trust the certificate yet. \
                               The problems at the top say what to do"
                            .into(),
                    );
                }
                return Ok(
                    "Firefox started. If it shows certificate warnings, trust the CA in \
                           Settings first"
                        .into(),
                );
            }
            Err(error) => problems.push(format!("{}: {error}", name(&program))),
        }
    }

    // The web view of macOS ignores the proxy, so it would show nothing.
    if cfg!(target_os = "macos") || cfg!(not(feature = "built-in-browser")) {
        problems.push("install Chrome or Firefox".into());
        return Err(problems.join("; "));
    }
    let own = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut command = Command::new(own);
    command.args([
        "--internal-browser",
        &proxy.host,
        &proxy.port.to_string(),
        url,
    ]);
    match start(&mut command) {
        Ok(()) => Ok("Built-in browser started".into()),
        Err(error) => {
            problems.push(format!("built-in browser: {error}"));
            Err(problems.join("; "))
        }
    }
}

fn chrome_args(proxy: &Proxy, profile: &Path, url: &str) -> Result<Vec<String>, String> {
    let key_hash = cert::authority()
        .and_then(|authority| authority.key_hash())
        .map_err(|e| e.to_string())?;
    Ok(vec![
        // Trusts the CA in this profile only.
        format!("--ignore-certificate-errors-spki-list={key_hash}"),
        format!("--proxy-server=http://{}", proxy.authority()),
        // Local addresses use the proxy, too.
        "--proxy-bypass-list=<-loopback>".into(),
        format!("--user-data-dir={}", profile.display()),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        // QUIC would go around the proxy.
        "--disable-quic".into(),
        // Otherwise a locked keyring asks for a password before any page loads.
        "--password-store=basic".into(),
        url.into(),
    ])
}

/// Finds programs by path, or by name in the search path.
fn installed(candidates: &[&str]) -> Vec<PathBuf> {
    let search_path = std::env::var_os("PATH").unwrap_or_default();
    candidates
        .iter()
        .filter_map(|candidate| {
            let candidate = expand(candidate);
            if Path::new(&candidate).is_absolute() {
                return Some(PathBuf::from(candidate)).filter(|path| path.is_file());
            }
            std::env::split_paths(&search_path)
                .map(|dir| dir.join(&candidate))
                .find(|path| path.is_file())
        })
        .collect()
}

/// Replaces a leading `%NAME%` with the environment variable.
fn expand(path: &str) -> String {
    let Some((name, rest)) = path.strip_prefix('%').and_then(|rest| rest.split_once('%')) else {
        return path.to_string();
    };
    std::env::var(name).unwrap_or_default() + rest
}

fn name(program: &Path) -> String {
    match program
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase()
    {
        name if name.contains("chromium") => "Chromium".into(),
        name if name.contains("chrome") => "Chrome".into(),
        name if name.contains("edge") => "Edge".into(),
        name if name.contains("brave") => "Brave".into(),
        name if name.contains("firefox") => "Firefox".into(),
        name => name,
    }
}

/// Starts a program and makes sure that it does not fail right away, as the
/// placeholders for missing Snap packages do.
fn start(command: &mut Command) -> Result<(), String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    for _ in 0..15 {
        std::thread::sleep(Duration::from_millis(100));
        match child.try_wait() {
            Ok(None) => {}
            // It handed the address to a browser that is already open.
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => return Err(format!("stopped with {status}")),
            Err(error) => return Err(error.to_string()),
        }
    }
    // Clean up after it once the user closes it.
    std::thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_browser_uses_a_reachable_address() {
        assert_eq!(Proxy::new("0.0.0.0", 1).authority(), "127.0.0.1:1");
        assert_eq!(Proxy::new("::", 1).authority(), "[::1]:1");
        assert_eq!(Proxy::new("192.168.1.5", 80).authority(), "192.168.1.5:80");
    }

    #[cfg(unix)]
    #[test]
    fn programs_that_fail_at_once_are_noticed() {
        assert!(start(&mut Command::new("false")).is_err());
        assert!(start(&mut Command::new("true")).is_ok());
        assert!(start(&mut Command::new("/no/such/program")).is_err());
    }
}
