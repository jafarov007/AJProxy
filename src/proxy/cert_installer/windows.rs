use std::path::Path;

use super::{run, Kind, Outcome, Store};
use crate::proxy::cert::CA_NAME;

/// Uses the store of the user, which needs no administrator. Windows asks
/// for confirmation.
pub fn trust(cert: &Path, _only: Option<Kind>) -> Outcome {
    run(
        "certutil",
        &["-user", "-addstore", "Root", &cert.to_string_lossy()],
    )?;
    Ok("Trusted by this user account".into())
}

pub fn distrust(_only: Option<Kind>) -> Outcome {
    run("certutil", &["-user", "-delstore", "Root", CA_NAME])?;
    Ok("No longer trusted by this user account".into())
}

pub fn stores(cert: &Path) -> Vec<Store> {
    use openssl::{hash::MessageDigest, x509::X509};
    let thumbprint = std::fs::read(cert)
        .ok()
        .and_then(|pem| {
            X509::from_pem(&pem)
                .ok()?
                .digest(MessageDigest::sha1())
                .ok()
        })
        .map(hex::encode);
    let is_trusted =
        thumbprint.is_some_and(|id| run("certutil", &["-user", "-store", "Root", &id]).is_ok());
    vec![Store {
        kind: Kind::System,
        profiles: 1,
        trusted: usize::from(is_trusted),
    }]
}
