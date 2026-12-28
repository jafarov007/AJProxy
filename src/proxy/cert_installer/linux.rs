use std::path::{Path, PathBuf};

use super::{run, Outcome};
use crate::proxy::cert::CA_NAME;

/// Where a distribution keeps extra authorities, and how it applies them.
const SYSTEM_STORES: [(&str, &str); 3] = [
    ("/usr/local/share/ca-certificates", "update-ca-certificates"),
    ("/etc/pki/ca-trust/source/anchors", "update-ca-trust"),
    (
        "/etc/ca-certificates/trust-source/anchors",
        "update-ca-trust",
    ),
];

pub fn trust(cert: &Path) -> Outcome {
    let cert = cert.to_string_lossy();
    let system = change_system(r#"install -m 644 "$2" "$1" && "$3""#, &cert);
    let browsers = change_browsers(|store| {
        // Adding a different certificate under the same name would fail.
        let _ = run("certutil", &["-D", "-d", store, "-n", CA_NAME]);
        run(
            "certutil",
            &["-A", "-d", store, "-n", CA_NAME, "-t", "C,,", "-i", &cert],
        )
    });
    summarize(system, browsers, "Trusted by")
}

pub fn distrust() -> Outcome {
    let system = change_system(r#"rm -f "$1" && "$3""#, "");
    let browsers = change_browsers(|store| {
        match run("certutil", &["-L", "-d", store, "-n", CA_NAME]) {
            Ok(()) => run("certutil", &["-D", "-d", store, "-n", CA_NAME]),
            // Not there in the first place.
            Err(_) => Ok(()),
        }
    });
    summarize(system, browsers, "No longer trusted by")
}

/// Runs a script as root with the target file, the certificate and the
/// update command as arguments, so that paths are never read as code.
fn change_system(script: &str, cert: &str) -> Result<(), String> {
    let (dir, update) = SYSTEM_STORES
        .iter()
        .find(|(dir, _)| Path::new(dir).is_dir())
        .ok_or("the certificate directory of this system is unknown")?;
    let file = format!("{dir}/ajproxy_ca.crt");
    run("pkexec", &["sh", "-c", script, "sh", &file, cert, update])
}

/// Applies a change to every browser profile and counts them.
fn change_browsers(change: impl Fn(&str) -> Result<(), String>) -> Result<usize, String> {
    let stores = browser_stores(&home::home_dir().unwrap_or_default());
    for store in &stores {
        change(&format!("sql:{}", store.display()))?;
    }
    Ok(stores.len())
}

fn browser_stores(home: &Path) -> Vec<PathBuf> {
    let chrome = [
        ".pki/nssdb",
        ".local/share/pki/nssdb",
        "snap/chromium/current/.pki/nssdb",
    ];
    let firefox = [
        ".mozilla/firefox",
        ".config/mozilla/firefox",
        "snap/firefox/common/.mozilla/firefox",
        ".var/app/org.mozilla.firefox/.mozilla/firefox",
    ];
    let profiles = firefox
        .iter()
        .filter_map(|dir| std::fs::read_dir(home.join(dir)).ok())
        .flat_map(|entries| entries.flatten().map(|entry| entry.path()));
    chrome
        .iter()
        .map(|dir| home.join(dir))
        .chain(profiles)
        .filter(|dir| dir.join("cert9.db").exists())
        .collect()
}

fn summarize(system: Result<(), String>, browsers: Result<usize, String>, verb: &str) -> Outcome {
    let profiles = |n: &usize| match n {
        1 => "1 browser profile".to_string(),
        n => format!("{n} browser profiles"),
    };
    match (system, browsers) {
        (Ok(()), Ok(0)) => Ok(format!("{verb} the system")),
        (Ok(()), Ok(n)) => Ok(format!("{verb} the system and {}", profiles(&n))),
        (Err(system), Ok(n)) if n > 0 => Err(format!(
            "{verb} {}, but not the system ({system})",
            profiles(&n)
        )),
        (Ok(()), Err(browsers)) => Err(format!(
            "{verb} the system, but not all browsers ({browsers})"
        )),
        (Err(system), Ok(_)) => Err(system),
        (Err(system), Err(browsers)) => Err(format!("{system}; {browsers}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_failures_are_not_reported_as_success() {
        assert!(summarize(Ok(()), Ok(2), "Trusted by").is_ok());
        let error = summarize(Err("pkexec: denied".into()), Ok(1), "Trusted by").unwrap_err();
        assert_eq!(
            error,
            "Trusted by 1 browser profile, but not the system (pkexec: denied)"
        );
        assert!(summarize(Ok(()), Err("no certutil".into()), "Trusted by").is_err());
        assert!(summarize(Err("a".into()), Ok(0), "Trusted by").is_err());
    }
}
