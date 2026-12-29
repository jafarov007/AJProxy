//! Client certificates, for servers that want to know who is there.

use std::cell::Cell;
use std::collections::HashSet;
use std::ffi::{c_int, c_void};
use std::fs;
use std::io;
use std::sync::{Arc, Mutex};

use openssl::asn1::{Asn1Time, Asn1TimeRef};
use openssl::nid::Nid;
use openssl::pkcs12::Pkcs12;
use openssl::pkey::{PKey, Private};
use openssl::provider::Provider;
use openssl::ssl::SslConnectorBuilder;
use openssl::x509::X509;

use super::hosts;
use crate::models::{ClientCertificate, Target};

static CHOSEN: Mutex<Chosen> = Mutex::new(Chosen {
    settings: vec![],
    loaded: vec![],
    version: 0,
});

/// All tests share the choice, and a new one ends the use of old connections.
/// Those that count on such a connection keep it with this from changing.
#[cfg(test)]
pub static STAYS: std::sync::RwLock<()> = std::sync::RwLock::new(());

struct Chosen {
    settings: Vec<ClientCertificate>,
    /// For each setting its certificate, or what is wrong with it.
    loaded: Vec<Result<Arc<Identity>, String>>,
    /// Changes with every change, so that old connections are not used again.
    version: u64,
}

pub struct Identity {
    pub cert: X509,
    pub key: PKey<Private>,
    /// The certificates between this one and the one that the server knows.
    pub chain: Vec<X509>,
}

fn chosen() -> std::sync::MutexGuard<'static, Chosen> {
    CHOSEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Reads the files of the certificates that are new or have changed.
pub fn choose(settings: &[ClientCertificate]) {
    let mut chosen = chosen();
    if chosen.settings == settings {
        return;
    }
    let loaded = settings.iter().map(|new| {
        let is_same =
            |old: &&ClientCertificate| old.files == new.files && old.password == new.password;
        let known = chosen.settings.iter().find(is_same);
        let at = known.and_then(|known| chosen.settings.iter().position(|old| old == known));
        match at.map(|at| chosen.loaded[at].clone()) {
            Some(Ok(identity)) => Ok(identity),
            _ => Identity::load(new).map(Arc::new),
        }
    });
    chosen.loaded = loaded.collect();
    chosen.settings = settings.to_vec();
    chosen.version += 1;
}

/// Whose certificate each one is, or why it cannot be used.
pub fn describe() -> Vec<Result<String, String>> {
    let chosen = chosen();
    let describe = |loaded: &Result<Arc<Identity>, String>| match loaded {
        Ok(identity) => Ok(identity.describe()),
        Err(problem) => Err(problem.clone()),
    };
    chosen.loaded.iter().map(describe).collect()
}

pub fn version() -> u64 {
    chosen().version
}

/// The certificate for a server. No other server gets to see it.
pub fn of(target: &Target) -> io::Result<Option<Arc<Identity>>> {
    let chosen = chosen();
    let host = target.host_and_port();
    let at = chosen
        .settings
        .iter()
        .position(|own| own.enabled && hosts::matches(&own.host, &host));
    match at.map(|at| &chosen.loaded[at]) {
        None => Ok(None),
        Some(Ok(identity)) => Ok(Some(identity.clone())),
        Some(Err(problem)) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("client certificate for {}: {problem}", target.host),
        )),
    }
}

/// Servers that asked for a certificate in the last handshake and got none.
static UNANSWERED: Mutex<Option<HashSet<Target>>> = Mutex::new(None);

thread_local! {
    static IS_ASKED: Cell<bool> = const { Cell::new(false) };
}

type WhenAsked = extern "C" fn(*mut c_void, *mut *mut c_void, *mut *mut c_void) -> c_int;

extern "C" {
    // Part of OpenSSL, but not of its bindings.
    fn SSL_CTX_set_client_cert_cb(context: *mut c_void, when_asked: Option<WhenAsked>);
}

/// OpenSSL calls this in the middle of a handshake, on the same thread, if
/// the server wants a certificate and there is none for it.
extern "C" fn when_asked(_: *mut c_void, _: *mut *mut c_void, _: *mut *mut c_void) -> c_int {
    IS_ASKED.set(true);
    // Goes on without one.
    0
}

/// Runs a handshake and remembers whether the server asked in vain. Many
/// servers then just close the connection, without a reason.
pub fn watch<T>(
    target: &Target,
    context: SslConnectorBuilder,
    handshake: impl FnOnce(SslConnectorBuilder) -> T,
) -> T {
    // The function has the type that OpenSSL expects, and lives forever.
    unsafe { SSL_CTX_set_client_cert_cb(context.as_ptr().cast(), Some(when_asked)) };
    IS_ASKED.set(false);
    let result = handshake(context);
    let mut unanswered = UNANSWERED.lock().unwrap_or_else(|e| e.into_inner());
    let unanswered = unanswered.get_or_insert_default();
    if IS_ASKED.get() {
        unanswered.insert(target.clone());
    } else {
        unanswered.remove(target);
    }
    result
}

pub fn asked_in_vain(target: &Target) -> bool {
    let unanswered = UNANSWERED.lock().unwrap_or_else(|e| e.into_inner());
    unanswered.as_ref().is_some_and(|all| all.contains(target))
}

/// OpenSSL writes `Aug 28 12:00:00 2026 GMT`.
pub fn short_date(time: &Asn1TimeRef) -> String {
    let text = time.to_string();
    let parts: Vec<_> = text.split_whitespace().collect();
    match parts[..] {
        [month, day, _, year, ..] => format!("{day} {month} {year}"),
        _ => text,
    }
}

impl Identity {
    /// Understands PKCS #12 (`.p12`, `.pfx`), PEM and DER.
    fn load(settings: &ClientCertificate) -> Result<Self, String> {
        let (mut certs, mut key) = (vec![], None);
        let mut is_locked = false;
        for file in &settings.files {
            let data = fs::read(file).map_err(|error| error.to_string())?;
            if let Ok(archive) = Pkcs12::from_der(&data) {
                // Many programs still pack these files with old ciphers.
                let _old_ciphers = Provider::try_load(None, "legacy", true);
                let content = archive.parse2(&settings.password).map_err(|error| {
                    match error.to_string() {
                        text if text.contains("mac verify failure") => {
                            "The password is wrong".into()
                        }
                        text => format!("The file cannot be read: {text}"),
                    }
                })?;
                key = key.or(content.pkey);
                certs.extend(content.cert);
                certs.extend(content.ca.into_iter().flatten());
                continue;
            }
            match X509::stack_from_pem(&data) {
                Ok(found) if !found.is_empty() => certs.extend(found),
                _ => certs.extend(X509::from_der(&data)),
            }
            let password = settings.password.as_bytes();
            // Without a callback, OpenSSL would ask in the terminal.
            let from_pem = PKey::private_key_from_pem_callback(&data, |buffer| {
                is_locked = true;
                let length = password.len().min(buffer.len());
                buffer[..length].copy_from_slice(&password[..length]);
                Ok(length)
            });
            let from_file = from_pem.or_else(|_| PKey::private_key_from_der(&data));
            key = key.or(from_file.ok());
        }
        let key = match key {
            Some(key) => key,
            None if is_locked => return Err("The password is wrong".into()),
            None => return Err("There is no private key, choose its file as well".into()),
        };
        let own = certs
            .iter()
            .position(|cert| cert.public_key().is_ok_and(|public| public.public_eq(&key)))
            .ok_or("There is no certificate for the private key")?;
        let cert = certs.swap_remove(own);
        // From one issuer to the next, as TLS wants it.
        let mut chain: Vec<X509> = vec![];
        loop {
            let last = chain.last().unwrap_or(&cert);
            let is_issuer =
                |other: &X509| other.issued(last) == openssl::x509::X509VerifyResult::OK;
            match certs.iter().position(is_issuer) {
                Some(at) => {
                    let next = certs.swap_remove(at);
                    chain.push(next);
                }
                None => break,
            }
        }
        Ok(Self { cert, key, chain })
    }

    fn describe(&self) -> String {
        let subject = self.cert.subject_name();
        let names = [
            Nid::COMMONNAME,
            Nid::PKCS9_EMAILADDRESS,
            Nid::ORGANIZATIONNAME,
        ];
        let name = names
            .iter()
            .find_map(|kind| subject.entries_by_nid(*kind).next())
            .and_then(|entry| entry.data().to_string().ok())
            .unwrap_or_else(|| "No name".into());
        let until = self.cert.not_after();
        let is_over = Asn1Time::days_from_now(0).is_ok_and(|now| until < now);
        let text = if is_over {
            "{}, expired {}"
        } else {
            "{}, until {}"
        };
        crate::lang::say(text, &[&name, &short_date(until)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::cert::Authority;
    use openssl::hash::MessageDigest;
    use openssl::stack::Stack;
    use openssl::symm::Cipher;

    #[test]
    fn all_usual_files_are_read() {
        let authority = Authority::create().unwrap();
        let (cert, key) = authority.client_certificate("Ann Smith").unwrap();
        let (_, other_key) = authority.client_certificate("Ann Smith").unwrap();
        let dir = std::env::temp_dir().join(format!("ajproxy-identity-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, data: &[u8]| {
            let path = dir.join(name);
            fs::write(&path, data).unwrap();
            path
        };
        let archive = |is_old: bool| {
            let _old_ciphers = is_old.then(|| Provider::try_load(None, "legacy", true));
            let mut others = Stack::new().unwrap();
            others.push(authority.cert.clone()).unwrap();
            let mut builder = Pkcs12::builder();
            builder.name("x").pkey(&key).cert(&cert).ca(others);
            if is_old {
                builder
                    .key_algorithm(Nid::PBE_WITHSHA1AND3_KEY_TRIPLEDES_CBC)
                    .cert_algorithm(Nid::PBE_WITHSHA1AND40BITRC2_CBC)
                    .mac_md(MessageDigest::sha1());
            }
            builder.build2("pw").unwrap().to_der().unwrap()
        };
        let pem = cert.to_pem().unwrap();
        let open = key.private_key_to_pem_pkcs8().unwrap();
        let locked = key
            .private_key_to_pem_pkcs8_passphrase(Cipher::aes_256_cbc(), b"pw")
            .unwrap();
        let both = [&authority.cert.to_pem().unwrap()[..], &pem, &locked].concat();

        let new = file("new.p12", &archive(false));
        let old = file("old.pfx", &archive(true));
        let one = file("one.pem", &both);
        let crt = file("a.crt", &pem);
        let der = file("a.cer", &cert.to_der().unwrap());
        let plain_key = file("a.key", &open);
        let wrong_key = file("b.key", &other_key.private_key_to_der().unwrap());
        let load = |files: &[&std::path::PathBuf], password: &str| {
            Identity::load(&ClientCertificate {
                files: files.iter().map(|f| f.display().to_string()).collect(),
                password: password.into(),
                ..Default::default()
            })
        };
        for (files, chain) in [
            (vec![&new], 1),
            (vec![&old], 1),
            (vec![&one], 1),
            (vec![&crt, &plain_key], 0),
            (vec![&plain_key, &der], 0),
        ] {
            let identity = load(&files, "pw").unwrap_or_else(|e| panic!("{files:?}: {e}"));
            assert!(identity.describe().starts_with("Ann Smith, until "));
            assert_eq!(identity.chain.len(), chain, "{files:?}");
            assert!(identity.cert.public_key().unwrap().public_eq(&identity.key));
        }
        for (files, problem) in [
            (vec![&new], "The password is wrong"),
            (vec![&old], "The password is wrong"),
            (vec![&one], "The password is wrong"),
            (vec![&crt], "no private key"),
            (vec![&crt, &wrong_key], "no certificate for"),
            (vec![], "no private key"),
        ] {
            let error = load(&files, "x").err().unwrap();
            assert!(error.contains(problem), "{files:?}: {error}");
        }
        fs::remove_dir_all(dir).unwrap();
        assert!(load(&[&crt], "").is_err());
    }
}
