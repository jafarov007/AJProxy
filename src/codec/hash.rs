//! Digests as hexadecimal text.

use openssl::hash::{hash, MessageDigest};

pub fn digest(kind: MessageDigest, input: &[u8]) -> Result<Vec<u8>, String> {
    let digest = hash(kind, input).map_err(|e| format!("The hash failed: {e}"))?;
    Ok(hex::encode(digest).into_bytes())
}
