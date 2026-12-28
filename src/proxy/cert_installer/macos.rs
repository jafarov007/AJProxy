use std::path::Path;

use super::{is_same, run, Kind, Outcome, Store};
use crate::proxy::cert::CA_NAME;

/// Uses the keychain of the user. macOS shows its own password dialog.
pub fn trust(cert: &Path, _only: Option<Kind>) -> Outcome {
    let keychain = keychain()?;
    let cert = cert.to_string_lossy();
    run(
        "security",
        &[
            "add-trusted-cert",
            "-r",
            "trustRoot",
            "-k",
            &keychain,
            &cert,
        ],
    )?;
    Ok("Trusted by this user account".into())
}

pub fn distrust(_only: Option<Kind>) -> Outcome {
    run(
        "security",
        &["delete-certificate", "-c", CA_NAME, "-t", &keychain()?],
    )?;
    Ok("No longer trusted by this user account".into())
}

pub fn stores(cert: &Path) -> Vec<Store> {
    let is_trusted = keychain()
        .and_then(|keychain| {
            run(
                "security",
                &["find-certificate", "-c", CA_NAME, "-p", &keychain],
            )
        })
        .is_ok_and(|pem| is_same(&pem, cert));
    vec![Store {
        kind: Kind::System,
        profiles: 1,
        trusted: usize::from(is_trusted),
    }]
}

fn keychain() -> Result<String, String> {
    let home = home::home_dir().ok_or("the home directory is unknown")?;
    Ok(home
        .join("Library/Keychains/login.keychain-db")
        .to_string_lossy()
        .to_string())
}
