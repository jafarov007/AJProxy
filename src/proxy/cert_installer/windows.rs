use std::path::Path;

use super::{run, Outcome};
use crate::proxy::cert::CA_NAME;

/// Uses the store of the user, which needs no administrator. Windows asks
/// for confirmation.
pub fn trust(cert: &Path) -> Outcome {
    run(
        "certutil",
        &["-user", "-addstore", "Root", &cert.to_string_lossy()],
    )?;
    Ok("Trusted by this user account".into())
}

pub fn distrust() -> Outcome {
    run("certutil", &["-user", "-delstore", "Root", CA_NAME])?;
    Ok("No longer trusted by this user account".into())
}
