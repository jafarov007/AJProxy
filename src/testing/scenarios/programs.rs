//! Other programs: browsers, and the stores of trusted certificates. They
//! are found in the search path, so small scripts can take their place.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

use egui::Key;

use crate::proxy::cert_installer;
use crate::testing::*;

/// The only folder in which programs are found.
struct Programs(PathBuf);

impl Programs {
    /// Real programs from the computer.
    fn with(real: &[&str]) -> Self {
        let folder = home::home_dir().unwrap().join("bin");
        std::fs::create_dir_all(&folder).unwrap();
        for name in real {
            let output = Command::new("sh")
                .args(["-c", &format!("command -v {name}")])
                .output()
                .unwrap();
            let path = String::from_utf8(output.stdout).unwrap();
            assert!(!path.is_empty(), "{name} has to be installed for this test");
            std::os::unix::fs::symlink(path.trim(), folder.join(name)).unwrap();
        }
        std::env::set_var("PATH", &folder);
        Self(folder)
    }

    /// A script in place of a program. It writes down how it was called.
    fn pretend(&self, name: &str, script: &str) {
        let path = self.0.join(name);
        let log = self.0.join(format!("{name}.log"));
        let text = format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\nprintf '%s\\n' \"$@\" >> '{}'\n{script}\n",
            log.display()
        );
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn calls(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(format!("{name}.log"))).unwrap_or_default()
    }
}

#[test]
#[ignore = "a scenario"]
fn chrome_gets_a_profile_that_trusts_the_proxy() {
    let programs = Programs::with(&["certutil"]);
    programs.pretend("google-chrome", "sleep 3");
    let mut window = Window::open();
    window.click_nth("Open browser", 0);
    window.must_see(&["Starting the browser"]);
    window.wait_for("Chrome started");
    let calls = programs.calls("google-chrome");
    let hash = crate::proxy::cert::authority().unwrap().key_hash().unwrap();
    for part in [
        format!("--proxy-server=http://127.0.0.1:{}", window.port()),
        "--proxy-bypass-list=<-loopback>".into(),
        format!("--ignore-certificate-errors-spki-list={hash}"),
        "--disable-quic".into(),
        "--password-store=basic".into(),
        crate::browser::START_PAGE.into(),
    ] {
        assert!(calls.lines().any(|line| line == part), "{part}\n{calls}");
    }
}

#[test]
#[ignore = "a scenario"]
fn firefox_is_next_when_chrome_does_not_start() {
    let programs = Programs::with(&["certutil"]);
    programs.pretend("google-chrome", "exit 7");
    programs.pretend("firefox", "sleep 3");
    let mut window = Window::open();
    window.click_nth("Open browser", 0);
    window.wait_for("Firefox started");
    assert!(programs.calls("firefox").contains("--profile"));
    let profile = crate::storage::dir().join(format!("firefox_profile_{}", window.port()));
    let settings = std::fs::read_to_string(profile.join("user.js")).unwrap();
    assert!(
        settings.contains(&format!(
            "user_pref(\"network.proxy.http_port\", {});",
            window.port()
        )),
        "{settings}"
    );
    // The real program confirms that the profile trusts the certificate.
    let store = format!("sql:{}", profile.display());
    let output = Command::new("certutil")
        .args(["-L", "-d", &store])
        .output()
        .unwrap();
    let list = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(list.contains("AJProxy") && list.contains("C,,"), "{list}");
}

#[test]
#[ignore = "a scenario"]
fn a_computer_without_any_browser_is_explained() {
    let programs = Programs::with(&["certutil"]);
    programs.pretend("firefox", "echo no; exit 3");
    let mut window = Window::open();
    window.click_nth("Open browser", 0);
    // The built-in browser is this program itself, which is a test here.
    window.wait_for("Could not start a browser");
    window.must_see(&["Firefox: stopped with", "built-in browser: stopped with"]);
}

#[test]
#[ignore = "a scenario"]
fn a_missing_certutil_is_named_with_the_command_for_it() {
    let programs = Programs::with(&["certutil", "curl"]);
    make_profiles();
    let certutil = programs.0.join("certutil");
    let real = std::fs::canonicalize(&certutil).unwrap();
    std::fs::remove_file(&certutil).unwrap();
    programs.pretend("dnf", "exit 0");
    programs.pretend("firefox", "sleep 3");
    let command = "sudo dnf install nss-tools";
    let mut window = Window::open();
    let state = |window: &Window| {
        let text = window.curl(&["http://ajproxy/state"]).text();
        serde_json::from_str::<serde_json::Value>(&text).unwrap()["needs"].clone()
    };
    assert_eq!(state(&window), command);

    window.click_nth("Open browser", 0);
    window.wait_for("Firefox started, but it does not trust the certificate yet");
    window.wait_for("1 problem");
    window.click("1 problem");
    window.must_see(&["because certutil is not installed", command]);
    window.key(Key::Escape);

    window.go("Settings");
    window.wait_for("Chrome and Chromium");
    window.must_see(&["certutil is not installed", command]);
    window.click_near("Trust", "Firefox");
    window.wait("the end", |_| !cert_installer::is_running());
    window.settle();
    let notes = window.read().matches("certutil is not installed").count();
    assert_eq!(notes, 1, "the same is not said twice");

    // Once it is there, nothing is left to say.
    std::os::unix::fs::symlink(real, &certutil).unwrap();
    assert!(state(&window).is_null());
    window.click_near("Trust", "Firefox");
    window.wait_for("Trusted by 2 browser profiles");
    window.wait("the new state", |w| !w.sees("certutil is not installed"));
}

/// Browser profiles as Chrome and Firefox create them.
fn make_profiles() {
    let home = home::home_dir().unwrap();
    for dir in [
        ".pki/nssdb",
        ".mozilla/firefox/one.default",
        ".mozilla/firefox/two.test",
    ] {
        let dir = home.join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = format!("sql:{}", dir.display());
        let done = Command::new("certutil")
            .args(["-N", "--empty-password", "-d", &store])
            .status()
            .unwrap();
        assert!(done.success());
    }
}

#[test]
#[ignore = "a scenario"]
fn browsers_trust_the_certificate_on_request() {
    let programs = Programs::with(&["certutil"]);
    make_profiles();
    programs.pretend("pkexec", "echo 'Request dismissed' >&2; exit 126");
    let mut window = Window::open();
    window.go("Settings");
    window.wait_for("Chrome and Chromium");
    window.must_see(&["1 profile", "2 profiles", "This computer"]);
    window.must_not_see(&["Trusted"]);
    window.click_near("Trust", "Chrome and Chromium");
    window.wait_for("Trusted by 1 browser profile");
    window.wait("the new state", |w| w.find_all("Trusted").len() == 1);
    window.click_near("Trust", "Firefox");
    window.wait_for("Trusted by 2 browser profiles");
    window.wait("the new state", |w| w.find_all("Trusted").len() == 2);
    // The user does not enter the password.
    window.click("Trust");
    window.wait_for("Request dismissed");
    // A new certificate is not trusted by anybody.
    window.click("Create new");
    window.click("Replace certificate");
    window.wait("the new state", |w| {
        w.find_all("Trusted").is_empty() && w.find_all("Trust").len() == 3
    });
    window.click_near("Trust", "Firefox");
    window.wait("the new state", |w| w.find_all("Trusted").len() == 1);
    window.click("Remove trust");
    window.wait_for("No longer trusted by 3 browser profiles, but not the system");
    window.wait("the new state", |w| w.find_all("Trusted").is_empty());
}

#[test]
#[ignore = "a scenario"]
fn the_system_is_asked_with_plain_arguments() {
    let programs = Programs::with(&[]);
    programs.pretend("pkexec", "exit 0");
    let mut window = Window::open();
    window.go("Settings");
    window.wait_for("This computer");
    window.click("Trust");
    window.wait_for("Trusted by the system");
    let calls = programs.calls("pkexec");
    let lines: Vec<_> = calls.lines().collect();
    assert_eq!(&lines[..2], ["sh", "-c"]);
    assert!(lines[4].ends_with("/ajproxy_ca.crt"), "{calls}");
    assert_eq!(
        lines[5],
        crate::proxy::cert::get_cert_path().to_string_lossy()
    );
    window.click("Remove trust");
    window.wait_for("No longer trusted by the system");
}

#[test]
#[ignore = "a scenario"]
fn stores_are_not_asked_all_the_time() {
    let programs = Programs::with(&["certutil"]);
    make_profiles();
    let real = std::fs::canonicalize(programs.0.join("certutil")).unwrap();
    std::fs::remove_file(programs.0.join("certutil")).unwrap();
    programs.pretend("certutil", &format!("exec {} \"$@\"", real.display()));
    let mut window = Window::open();
    window.go("Settings");
    window.wait_for("Chrome and Chromium");
    window.wait("quiet", |_| !cert_installer::is_checking());
    let before = programs.calls("certutil").len();
    assert!(before > 0);
    for _ in 0..40 {
        window.settle();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(
        programs.calls("certutil").len(),
        before,
        "one answer is enough for a while"
    );
}
