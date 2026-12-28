use std::path::{Path, PathBuf};

use super::Proxy;

/// Creates or updates the profile. Also returns whether it trusts the CA.
pub fn prepare(program: &Path, profiles: &Path, proxy: &Proxy) -> Result<(PathBuf, bool), String> {
    let name = format!("firefox_profile_{}", proxy.port);
    let profile = match home::home_dir().map(|home| home.join("snap/firefox/common")) {
        // As a Snap, Firefox cannot open hidden folders.
        Some(snap) if is_snap(program) => snap.join("ajproxy").join(name),
        _ => profiles.join(name),
    };
    std::fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
    std::fs::write(profile.join("user.js"), preferences(proxy)).map_err(|e| e.to_string())?;
    let trusted = trust(&profile);
    Ok((profile, trusted))
}

fn is_snap(program: &Path) -> bool {
    let is_in_snap = |path: &Path| path.starts_with("/snap");
    is_in_snap(program)
        || std::fs::canonicalize(program)
            .is_ok_and(|path| is_in_snap(&path) || path.ends_with("usr/bin/snap"))
        // Ubuntu's package is a script that starts the Snap.
        || std::fs::metadata(program).is_ok_and(|file| file.len() < 10_000)
            && std::fs::read_to_string(program).is_ok_and(|script| script.contains("/snap/bin/"))
}

fn preferences(proxy: &Proxy) -> String {
    let host = serde_json::Value::from(proxy.host.as_str());
    let port = proxy.port;
    [
        ("network.proxy.type", "1".to_string()),
        ("network.proxy.http", host.to_string()),
        ("network.proxy.http_port", port.to_string()),
        ("network.proxy.ssl", host.to_string()),
        ("network.proxy.ssl_port", port.to_string()),
        ("network.proxy.no_proxies_on", "\"\"".into()),
        // Local addresses use the proxy, too.
        ("network.proxy.allow_hijacking_localhost", "true".into()),
        ("network.proxy.failover_direct", "false".into()),
        // Uses the trust store of Windows and macOS.
        ("security.enterprise_roots.enabled", "true".into()),
        // Requests of the browser itself only clutter the history.
        ("network.captive-portal-service.enabled", "false".into()),
        ("network.connectivity-service.enabled", "false".into()),
        ("app.normandy.enabled", "false".into()),
        ("datareporting.policy.dataSubmissionEnabled", "false".into()),
        ("browser.shell.checkDefaultBrowser", "false".into()),
        ("browser.aboutwelcome.enabled", "false".into()),
        (
            "browser.startup.homepage_override.mstone",
            "\"ignore\"".into(),
        ),
    ]
    .map(|(name, value)| format!("user_pref(\"{name}\", {value});\n"))
    .concat()
}

/// Windows has an unrelated program of the same name.
#[cfg(windows)]
fn trust(_profile: &Path) -> bool {
    false
}

/// Adds the CA to the certificates of this profile.
#[cfg(not(windows))]
fn trust(profile: &Path) -> bool {
    use crate::proxy::cert::{get_cert_path, CA_NAME};
    let store = format!("sql:{}", profile.display());
    let cert = get_cert_path();
    let certutil = |args: &[&str]| {
        std::process::Command::new("certutil")
            .args(["-d", &store])
            .args(args)
            .stdin(std::process::Stdio::null())
            .output()
            .is_ok_and(|output| output.status.success())
    };
    if !profile.join("cert9.db").exists() && !certutil(&["-N", "--empty-password"]) {
        return false;
    }
    // Adding a different certificate under the same name would fail.
    certutil(&["-D", "-n", CA_NAME]);
    certutil(&[
        "-A",
        "-n",
        CA_NAME,
        "-t",
        "C,,",
        "-i",
        &cert.to_string_lossy(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_point_to_the_listener() {
        let text = preferences(&Proxy::new("0.0.0.0", 8081));
        assert!(text.contains("user_pref(\"network.proxy.ssl\", \"127.0.0.1\");\n"));
        assert!(text.contains("user_pref(\"network.proxy.ssl_port\", 8081);\n"));
    }
}
