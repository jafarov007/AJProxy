use std::path::Path;

use super::{run, Outcome};
use crate::proxy::cert::CA_NAME;

/// Uses the keychain of the user. macOS shows its own password dialog.
pub fn trust(cert: &Path) -> Outcome {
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

pub fn distrust() -> Outcome {
    run(
        "security",
        &["delete-certificate", "-c", CA_NAME, "-t", &keychain()?],
    )?;
    Ok("No longer trusted by this user account".into())
}

fn keychain() -> Result<String, String> {
    let home = home::home_dir().ok_or("the home directory is unknown")?;
    Ok(home
        .join("Library/Keychains/login.keychain-db")
        .to_string_lossy()
        .to_string())
}
