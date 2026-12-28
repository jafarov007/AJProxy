use std::path::{Path, PathBuf};

use super::{is_same, run, Kind, Outcome, Store};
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

pub fn trust(cert: &Path, only: Option<Kind>) -> Outcome {
    let cert = cert.to_string_lossy();
    let system = || change_system(r#"install -m 644 "$2" "$1" && "$3""#, &cert);
    let browsers = |kind: Option<Kind>| {
        change_browsers(kind, |store| {
            // Adding a different certificate under the same name would fail.
            let _ = run("certutil", &["-D", "-d", store, "-n", CA_NAME]);
            run(
                "certutil",
                &["-A", "-d", store, "-n", CA_NAME, "-t", "C,,", "-i", &cert],
            )
            .map(drop)
        })
    };
    apply(only, system, browsers, "Trusted by")
}

pub fn distrust(only: Option<Kind>) -> Outcome {
    let system = || change_system(r#"rm -f "$1" && "$3""#, "");
    let browsers = |kind: Option<Kind>| {
        change_browsers(kind, |store| {
            match run("certutil", &["-L", "-d", store, "-n", CA_NAME]) {
                Ok(_) => run("certutil", &["-D", "-d", store, "-n", CA_NAME]).map(drop),
                // Not there in the first place.
                Err(_) => Ok(()),
            }
        })
    };
    apply(only, system, browsers, "No longer trusted by")
}

fn apply(
    only: Option<Kind>,
    system: impl Fn() -> Result<(), String>,
    browsers: impl Fn(Option<Kind>) -> Result<usize, String>,
    verb: &str,
) -> Outcome {
    match only {
        None => summarize(system(), browsers(None), verb),
        Some(Kind::System) => system().map(|()| format!("{verb} the system")),
        Some(kind) => browsers(Some(kind)).map(|count| format!("{verb} {}", profiles(count))),
    }
}

/// Every store of this computer, with whether it knows the certificate.
pub fn stores(cert: &Path) -> Vec<Store> {
    let mut stores = Vec::new();
    if let Some((dir, _)) = system_store() {
        let own = std::fs::read_to_string(format!("{dir}/ajproxy_ca.crt"));
        stores.push(Store {
            kind: Kind::System,
            profiles: 1,
            trusted: usize::from(own.is_ok_and(|pem| is_same(&pem, cert))),
        });
    }
    let found = browser_stores(&home::home_dir().unwrap_or_default());
    for kind in [Kind::Chrome, Kind::Firefox] {
        let dirs: Vec<_> = found.iter().filter(|(of, _)| *of == kind).collect();
        if dirs.is_empty() {
            continue;
        }
        let knows = |dir: &&&(Kind, PathBuf)| {
            let store = format!("sql:{}", dir.1.display());
            run("certutil", &["-L", "-d", &store, "-n", CA_NAME, "-a"])
                .is_ok_and(|pem| is_same(&pem, cert))
        };
        stores.push(Store {
            kind,
            profiles: dirs.len(),
            trusted: dirs.iter().filter(knows).count(),
        });
    }
    stores
}

fn system_store() -> Option<&'static (&'static str, &'static str)> {
    SYSTEM_STORES
        .iter()
        .find(|(dir, _)| Path::new(dir).is_dir())
}

/// Runs a script as root with the target file, the certificate and the
/// update command as arguments, so that paths are never read as code.
fn change_system(script: &str, cert: &str) -> Result<(), String> {
    let (dir, update) =
        system_store().ok_or("the certificate directory of this system is unknown")?;
    let file = format!("{dir}/ajproxy_ca.crt");
    run("pkexec", &["sh", "-c", script, "sh", &file, cert, update]).map(drop)
}

/// Applies a change to every browser profile and counts them.
fn change_browsers(
    only: Option<Kind>,
    change: impl Fn(&str) -> Result<(), String>,
) -> Result<usize, String> {
    let mut stores = browser_stores(&home::home_dir().unwrap_or_default());
    stores.retain(|(kind, _)| only.is_none_or(|only| only == *kind));
    for (_, store) in &stores {
        change(&format!("sql:{}", store.display()))?;
    }
    Ok(stores.len())
}

fn browser_stores(home: &Path) -> Vec<(Kind, PathBuf)> {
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
        .flat_map(|entries| entries.flatten().map(|entry| (Kind::Firefox, entry.path())));
    chrome
        .iter()
        .map(|dir| (Kind::Chrome, home.join(dir)))
        .chain(profiles)
        .filter(|(_, dir)| dir.join("cert9.db").exists())
        .collect()
}

fn profiles(count: usize) -> String {
    match count {
        1 => "1 browser profile".to_string(),
        n => format!("{n} browser profiles"),
    }
}

fn summarize(system: Result<(), String>, browsers: Result<usize, String>, verb: &str) -> Outcome {
    match (system, browsers) {
        (Ok(()), Ok(0)) => Ok(format!("{verb} the system")),
        (Ok(()), Ok(n)) => Ok(format!("{verb} the system and {}", profiles(n))),
        (Err(system), Ok(n)) if n > 0 => Err(format!(
            "{verb} {}, but not the system ({system})",
            profiles(n)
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
