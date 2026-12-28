//! Encodings, alone and as a chain of steps.

pub mod base64;
pub mod hash;
pub mod json;
pub mod jwt;

use openssl::hash::MessageDigest;

use crate::models::EncodingType::{self, *};

/// Applies one step. The secret signs tokens.
pub fn encode(kind: EncodingType, input: &[u8], secret: &str) -> Result<Vec<u8>, String> {
    let text =
        || std::str::from_utf8(input).map_err(|_| "This is binary data, not text".to_string());
    Ok(match kind {
        Base64 => base64::encode(input).into_bytes(),
        URL => urlencoding::encode_binary(input).into_owned().into_bytes(),
        HTML => html_escape::encode_text(text()?).into_owned().into_bytes(),
        Hex => hex::encode(input).into_bytes(),
        JWT => jwt::encode(text()?, secret)?.into_bytes(),
        MD5 => hash::digest(MessageDigest::md5(), input)?,
        SHA1 => hash::digest(MessageDigest::sha1(), input)?,
        SHA256 => hash::digest(MessageDigest::sha256(), input)?,
        SHA512 => hash::digest(MessageDigest::sha512(), input)?,
    })
}

/// Undoes one step. Hashes cannot be undone, so they are made here, too.
pub fn decode(kind: EncodingType, input: &[u8]) -> Result<Vec<u8>, String> {
    if kind.is_hash() {
        return encode(kind, input, "");
    }
    if kind == URL {
        return Ok(urlencoding::decode_binary(input).into_owned());
    }
    let text = std::str::from_utf8(input).map_err(|_| "This is binary data, not text")?;
    Ok(match kind {
        Base64 => base64::decode(text)?,
        HTML => html_escape::decode_html_entities(text)
            .into_owned()
            .into_bytes(),
        Hex => {
            let clean: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            hex::decode(clean).map_err(|e| format!("This is not hexadecimal: {e}"))?
        }
        _ => jwt::parse(text)?.text().into_bytes(),
    })
}

/// The result of every step. Steps after a failed one are left out.
pub fn run(
    input: &str,
    steps: &[EncodingType],
    is_encoding: bool,
    secret: &str,
) -> Vec<Result<Vec<u8>, String>> {
    let mut results: Vec<Result<Vec<u8>, String>> = vec![];
    for kind in steps {
        let before = match results.last() {
            None => input.trim_end_matches(['\r', '\n']).as_bytes(),
            Some(Ok(before)) => before,
            Some(Err(_)) => break,
        };
        let result = match is_encoding {
            true => encode(*kind, before, secret),
            false => decode(*kind, before),
        };
        results.push(result);
    }
    results
}

/// Works out how a text was encoded.
pub fn find_steps(input: &str) -> Vec<EncodingType> {
    const MAX_STEPS: usize = 8;

    let mut steps = vec![];
    let mut text = input.trim().to_string();
    while steps.len() < MAX_STEPS {
        let Some(kind) = find_step(&text) else {
            break;
        };
        steps.push(kind);
        let result = decode(kind, text.as_bytes()).ok();
        match result.and_then(|bytes| String::from_utf8(bytes).ok()) {
            Some(next) if kind != JWT => text = next.trim().to_string(),
            _ => break,
        }
    }
    steps
}

fn find_step(text: &str) -> Option<EncodingType> {
    if jwt::parse(text).is_ok() {
        return Some(JWT);
    }
    let decoded = |kind| decode(kind, text.as_bytes()).ok();
    let changes =
        |kind| decoded(kind).is_some_and(|bytes| bytes != text.as_bytes() && is_readable(&bytes));
    if text.contains('%') && changes(URL) {
        return Some(URL);
    }
    if text.contains('&') && text.contains(';') && changes(HTML) {
        return Some(HTML);
    }
    if text.len() < 8 {
        return None;
    }
    [Hex, Base64].into_iter().find(|kind| {
        decoded(*kind).is_some_and(|bytes| is_readable(&bytes) || is_known_file(&bytes))
    })
}

fn is_readable(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_ok_and(|text| {
        text.chars()
            .all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
    })
}

fn is_known_file(bytes: &[u8]) -> bool {
    kind_of_file(bytes).is_some()
}

/// Recognizes binary data by its first bytes.
pub fn kind_of_file(bytes: &[u8]) -> Option<&'static str> {
    const KINDS: [(&[u8], &str); 11] = [
        (b"\x89PNG", "PNG image"),
        (b"\xff\xd8\xff", "JPEG image"),
        (b"GIF8", "GIF image"),
        (b"PK\x03\x04", "ZIP archive"),
        (b"\x1f\x8b\x08", "gzip data"),
        (b"%PDF", "PDF document"),
        (b"\xac\xed\x00\x05", "Serialized Java object"),
        (
            b"\x00\x01\x00\x00\x00\xff\xff\xff\xff",
            "Serialized .NET object",
        ),
        (b"\x30\x82", "Certificate or key (DER)"),
        (b"SQLite format 3", "SQLite database"),
        (b"\x28\xb5\x2f\xfd", "Zstandard data"),
    ];
    KINDS
        .iter()
        .find(|(start, _)| bytes.starts_with(start))
        .map(|(_, name)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoded(kind: EncodingType, text: &str) -> String {
        String::from_utf8(encode(kind, text.as_bytes(), "").unwrap()).unwrap()
    }

    #[test]
    fn encodings_can_be_undone() {
        for (kind, text, expected) in [
            (Base64, "AJProxy", "QUpQcm94eQ=="),
            (URL, "AJProxy?a=1&b=2", "AJProxy%3Fa%3D1%26b%3D2"),
            (Hex, "AJProxy", "414a50726f7879"),
            (HTML, "<b>'x'</b>", "&lt;b&gt;'x'&lt;/b&gt;"),
        ] {
            assert_eq!(encoded(kind, text), expected);
            assert_eq!(decode(kind, expected.as_bytes()).unwrap(), text.as_bytes());
        }
    }

    #[test]
    fn hashes() {
        for (kind, expected) in [
            (MD5, "85e116c92d51a1a2c5947d4eeaa7afb8"),
            (SHA1, "722be805eeeaca41cb0f42eba0f04bc7a4e927e9"),
            (
                SHA256,
                "67343bf679639d416fa24f6dd52e202c60df1a3e179884031284bcd2f83f3d74",
            ),
        ] {
            assert_eq!(encoded(kind, "AJProxy"), expected);
        }
    }

    #[test]
    fn base64_forms() {
        for text in ["/+8=", "/+8", "_-8", "_- 8=\n"] {
            assert_eq!(base64::decode(text).unwrap(), [0xff, 0xef], "{text}");
        }
    }

    #[test]
    fn steps_are_found() {
        let twice = encoded(URL, &encoded(Base64, "{\"user\": \"ü\"}"));
        assert_eq!(find_steps(&twice), [URL, Base64]);
        assert_eq!(find_steps("a%20&lt;b&gt;"), [URL, HTML]);
        assert_eq!(find_steps("68656c6c6f20776f726c64"), [Hex]);
        assert_eq!(find_steps(&encoded(Base64, "PK\u{3}\u{4}")), [Base64]);
        for plain in [
            "",
            "hello world",
            "password",
            "1798371127",
            "100% sure",
            "a & b; c",
        ] {
            assert_eq!(find_steps(plain), [], "{plain}");
        }
    }

    #[test]
    fn a_failed_step_ends_the_chain() {
        let results = run("%21%21", &[URL, Base64, Hex], false, "");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0], Ok(b"!!".to_vec()));
        assert!(results[1].is_err());
    }
}
