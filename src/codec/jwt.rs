//! JSON Web Tokens: reading, checking and making them.

use openssl::bn::BigNum;
use openssl::ecdsa::EcdsaSig;
use openssl::hash::MessageDigest;
use openssl::pkey::{Id, PKey};
use openssl::rsa::Padding;
use openssl::sign::{RsaPssSaltlen, Signer, Verifier};

use super::{base64, json};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Token {
    /// What stands before the token, such as `Bearer `.
    pub prefix: String,
    /// The JSON texts as they are in the token.
    pub header: String,
    pub payload: String,
    /// The three parts as they are in the token.
    pub parts: [String; 3],
}

/// Reads a token, with or without `Bearer` before it.
pub fn parse(input: &str) -> Result<Token, String> {
    let input = input.trim();
    let start = input.rfind(char::is_whitespace).map_or(0, |at| at + 1);
    let (prefix, token) = input.split_at(start);
    if prefix.len() > 60 {
        return Err("This is not a token".into());
    }
    let parts: Vec<&str> = token.split('.').collect();
    let [header, payload, ref rest @ ..] = parts[..] else {
        return Err("A token has three parts with dots between them".into());
    };
    if rest.len() > 1 {
        return Err("A token has three parts with dots between them".into());
    }
    let json = |part: &str, name: &str| {
        let bytes = base64::decode(part).map_err(|e| format!("The {name}: {e}"))?;
        String::from_utf8(bytes).map_err(|_| format!("The {name} is not text"))
    };
    let header_json = json(header, "header")?;
    if !header_json.trim_start().starts_with('{') || json::indent(&header_json).is_none() {
        return Err("The header is not JSON".into());
    }
    Ok(Token {
        prefix: prefix.to_string(),
        header: header_json,
        payload: json(payload, "payload")?,
        parts: [header, payload, rest.first().unwrap_or(&"")].map(str::to_string),
    })
}

impl Token {
    /// The token as text that can be edited and given to `encode`.
    pub fn text(&self) -> String {
        let pretty = |text: &str| json::indent(text).unwrap_or_else(|| text.to_string());
        let prefix = match self.prefix.trim() {
            "" => String::new(),
            prefix => format!("{prefix}\n"),
        };
        format!(
            "{prefix}{}\n.\n{}\n.\n{}",
            pretty(&self.header),
            pretty(&self.payload),
            self.parts[2]
        )
    }

    pub fn algorithm(&self) -> String {
        algorithm(&self.header)
    }

    pub fn claims(&self) -> serde_json::Map<String, serde_json::Value> {
        serde_json::from_str(&self.payload).unwrap_or_default()
    }

    /// Whether the signature belongs to this secret or public key.
    pub fn check(&self, key: &str) -> Result<bool, String> {
        let signed = format!("{}.{}", self.parts[0], self.parts[1]);
        let signature = base64::decode(&self.parts[2])?;
        let algorithm = self.algorithm();
        if algorithm.starts_with("HS") {
            let right = sign(&algorithm, key.as_bytes(), signed.as_bytes())?;
            return Ok(right.len() == signature.len() && openssl::memcmp::eq(&right, &signature));
        }
        let failed = |e: openssl::error::ErrorStack| format!("The check failed: {e}");
        let key = PKey::public_key_from_pem(key.as_bytes())
            .map_err(|_| "Enter the public key in PEM form".to_string())?;
        if algorithm == "EdDSA" {
            let mut verifier = Verifier::new_without_digest(&key).map_err(failed)?;
            return Ok(verifier
                .verify_oneshot(&signature, signed.as_bytes())
                .unwrap_or(false));
        }
        let digest = digest(&algorithm)?;
        let fits = match key.id() {
            Id::RSA => algorithm.starts_with("RS") || algorithm.starts_with("PS"),
            Id::EC => algorithm.starts_with("ES"),
            _ => false,
        };
        if !fits {
            return Err(format!("This key does not fit {algorithm}"));
        }
        let mut verifier = Verifier::new(digest, &key).map_err(failed)?;
        if algorithm.starts_with("PS") {
            verifier
                .set_rsa_padding(Padding::PKCS1_PSS)
                .and_then(|()| verifier.set_rsa_pss_saltlen(RsaPssSaltlen::DIGEST_LENGTH))
                .map_err(failed)?;
        }
        verifier.update(signed.as_bytes()).map_err(failed)?;
        if !algorithm.starts_with("ES") {
            return Ok(verifier.verify(&signature).unwrap_or(false));
        }
        // Tokens hold the two numbers next to each other.
        let (r, s) = signature.split_at(signature.len() / 2);
        let number = |bytes: &[u8]| BigNum::from_slice(bytes);
        let der = number(r)
            .and_then(|r| EcdsaSig::from_private_components(r, number(s)?))
            .and_then(|signature| signature.to_der())
            .map_err(failed)?;
        Ok(verifier.verify(&der).unwrap_or(false))
    }
}

fn algorithm(header: &str) -> String {
    serde_json::from_str::<serde_json::Value>(header)
        .ok()
        .and_then(|header| Some(header.get("alg")?.as_str()?.to_string()))
        .unwrap_or_default()
}

fn digest(algorithm: &str) -> Result<MessageDigest, String> {
    match algorithm.get(2..) {
        Some("256") => Ok(MessageDigest::sha256()),
        Some("384") => Ok(MessageDigest::sha384()),
        Some("512") => Ok(MessageDigest::sha512()),
        _ => Err(format!("The algorithm “{algorithm}” is not supported")),
    }
}

fn sign(algorithm: &str, secret: &[u8], text: &[u8]) -> Result<Vec<u8>, String> {
    let digest = digest(algorithm)?;
    PKey::hmac(secret)
        .and_then(|key| Signer::new(digest, &key)?.sign_oneshot_to_vec(text))
        .map_err(|e| format!("The token could not be signed: {e}"))
}

/// Makes a token from the text that `Token::text` returns. Without a secret
/// the signature stays as it is written there.
pub fn encode(text: &str, secret: &str) -> Result<String, String> {
    let start = text.find('{').ok_or("Write the header as JSON first")?;
    let prefix = match text[..start].trim() {
        "" => String::new(),
        prefix => format!("{prefix} "),
    };
    let text = text[start..].replace("\r\n", "\n");
    let mut parts = text.split("\n.\n").map(str::trim);
    let header = parts.next().unwrap_or_default();
    let payload = parts
        .next()
        .ok_or("Put a line with only a dot between the header and the payload")?;
    let signature = parts.next().unwrap_or_default();

    let pack = |json: &str, name: &str| {
        let compact = json::compact(json).ok_or(format!("The {name} is not JSON"))?;
        Ok::<_, String>(base64::encode_url(compact.as_bytes()))
    };
    let signed = format!("{}.{}", pack(header, "header")?, pack(payload, "payload")?);
    let algorithm = algorithm(header);
    let signature = if algorithm.eq_ignore_ascii_case("none") {
        String::new()
    } else if algorithm.starts_with("HS") && !secret.is_empty() {
        base64::encode_url(&sign(&algorithm, secret.as_bytes(), signed.as_bytes())?)
    } else {
        signature.to_string()
    };
    Ok(format!("{prefix}{signed}.{signature}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";

    #[test]
    fn reads_and_checks_a_token() {
        let token = parse(&format!("Bearer {TOKEN}")).unwrap();
        assert_eq!(token.prefix, "Bearer ");
        assert_eq!(token.algorithm(), "HS256");
        assert_eq!(token.claims()["name"], "John Doe");
        assert_eq!(token.check("your-256-bit-secret"), Ok(true));
        assert_eq!(token.check("wrong"), Ok(false));
        assert!(parse("example.com").is_err());
    }

    #[test]
    fn an_unchanged_token_stays_the_same() {
        let text = parse(&format!("Bearer {TOKEN}")).unwrap().text();
        assert_eq!(encode(&text, "").unwrap(), format!("Bearer {TOKEN}"));
        let signed = encode(&text, "your-256-bit-secret").unwrap();
        assert_eq!(signed, format!("Bearer {TOKEN}"));
        let other = encode(&text.replace("John", "Jane"), "k").unwrap();
        assert_eq!(parse(&other).unwrap().check("k"), Ok(true));
        let unsigned = encode(&text.replace("HS256", "none"), "k").unwrap();
        assert!(unsigned.ends_with('.'));
    }

    #[test]
    fn checks_signatures_of_private_keys() {
        use openssl::{ec, nid, rsa};
        let signed = |algorithm: &str, sign: &dyn Fn(&[u8]) -> Vec<u8>| {
            let head = base64::encode_url(format!(r#"{{"alg":"{algorithm}"}}"#).as_bytes());
            let text = format!("{head}.{}", base64::encode_url(b"{}"));
            let signature = base64::encode_url(&sign(text.as_bytes()));
            parse(&format!("{text}.{signature}")).unwrap()
        };
        let pem = |key: &PKey<openssl::pkey::Private>| {
            String::from_utf8(key.public_key_to_pem().unwrap()).unwrap()
        };
        let sha256 = MessageDigest::sha256();
        let rsa = PKey::from_rsa(rsa::Rsa::generate(2048).unwrap()).unwrap();
        let token = signed("RS256", &|text| {
            Signer::new(sha256, &rsa)
                .unwrap()
                .sign_oneshot_to_vec(text)
                .unwrap()
        });
        assert_eq!(token.check(&pem(&rsa)), Ok(true));

        let group = ec::EcGroup::from_curve_name(nid::Nid::X9_62_PRIME256V1).unwrap();
        let private = ec::EcKey::generate(&group).unwrap();
        let key = PKey::from_ec_key(private.clone()).unwrap();
        let token = signed("ES256", &|text| {
            let hash = openssl::sha::sha256(text);
            let signature = EcdsaSig::sign(&hash, &private).unwrap();
            let mut out = signature.r().to_vec_padded(32).unwrap();
            out.extend(signature.s().to_vec_padded(32).unwrap());
            out
        });
        assert_eq!(token.check(&pem(&key)), Ok(true));
        assert!(token.check(&pem(&rsa)).is_err());
    }
}
