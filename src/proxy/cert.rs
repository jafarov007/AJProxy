//! The certificate authority that signs a certificate for every visited host.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use openssl::asn1::Asn1Time;
use openssl::bn::{BigNum, MsbOption};
use openssl::ec::{EcGroup, EcKey};
use openssl::hash::MessageDigest;
use openssl::nid::Nid;
use openssl::pkey::{PKey, Private};
use openssl::ssl::{select_next_proto, AlpnError, SslAcceptor, SslMethod};
use openssl::x509::extension::{
    AuthorityKeyIdentifier, BasicConstraints, ExtendedKeyUsage, KeyUsage, SubjectAlternativeName,
    SubjectKeyIdentifier,
};
use openssl::x509::{X509Builder, X509NameBuilder, X509};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use rustls::sign::CertifiedKey;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// Name under which trust stores list the certificate.
pub const CA_NAME: &str = "AJProxy Root CA";

static ACTIVE: Mutex<Option<Arc<Authority>>> = Mutex::new(None);

pub fn get_cert_dir() -> PathBuf {
    home::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(".config")
        .join("ajproxy")
}

pub fn get_cert_path() -> PathBuf {
    get_cert_dir().join("ca_cert_v2.pem")
}

/// Whoever has this key can impersonate any site to clients that trust the
/// certificate, so only the user may read it.
fn get_key_path() -> PathBuf {
    get_cert_dir().join("ca_key_v2.pem")
}

/// The authority in use. It is created on first use.
pub fn authority() -> Result<Arc<Authority>> {
    let mut active = ACTIVE
        .lock()
        .map_err(|_| "the certificate store is unavailable")?;
    if let Some(authority) = active.as_ref() {
        return Ok(authority.clone());
    }
    let (cert_path, key_path) = (get_cert_path(), get_key_path());
    let authority = if cert_path.exists() && key_path.exists() {
        restrict_to_owner(&key_path);
        Authority::from_files(&[cert_path, key_path])?
    } else {
        let authority = Authority::create()?;
        authority.save(&get_cert_dir())?;
        authority
    };
    let authority = Arc::new(authority);
    *active = Some(authority.clone());
    Ok(authority)
}

/// Replaces the authority with a new one.
pub fn create_new() -> Result<()> {
    activate(Authority::create()?)
}

/// Uses a certificate and its private key from one or two files.
pub fn import(paths: &[PathBuf]) -> Result<()> {
    activate(Authority::from_files(paths)?)
}

fn activate(authority: Authority) -> Result<()> {
    let mut active = ACTIVE
        .lock()
        .map_err(|_| "the certificate store is unavailable")?;
    authority.save(&get_cert_dir())?;
    *active = Some(Arc::new(authority));
    Ok(())
}

pub fn export(path: &Path) -> Result<()> {
    fs::write(path, authority()?.cert.to_pem()?)?;
    Ok(())
}

pub struct Authority {
    pub cert: X509,
    key: PKey<Private>,
    /// Shared by all host certificates, which only live as long as the app.
    host_key: PKey<Private>,
    acceptors: Mutex<HashMap<(String, bool), SslAcceptor>>,
    /// The same for HTTP/3, which another library takes care of.
    quic_keys: Mutex<HashMap<String, Arc<CertifiedKey>>>,
}

impl Authority {
    fn new(cert: X509, key: PKey<Private>) -> Result<Self> {
        if !cert.public_key()?.public_eq(&key) {
            return Err("the private key does not belong to the certificate".into());
        }
        if !String::from_utf8_lossy(&cert.to_text()?).contains("CA:TRUE") {
            return Err("this certificate may not sign others, a CA certificate is needed".into());
        }
        Ok(Self {
            cert,
            key,
            host_key: new_key()?,
            acceptors: Mutex::default(),
            quic_keys: Mutex::default(),
        })
    }

    pub fn create() -> Result<Self> {
        let key = new_key()?;
        let mut name = X509NameBuilder::new()?;
        name.append_entry_by_nid(Nid::COMMONNAME, CA_NAME)?;
        name.append_entry_by_nid(Nid::ORGANIZATIONNAME, "AJProxy")?;
        let name = name.build();

        let mut cert = start_certificate(&name, &name, &key, 3650)?;
        cert.append_extension(BasicConstraints::new().critical().ca().pathlen(0).build()?)?;
        cert.append_extension(
            KeyUsage::new()
                .critical()
                .key_cert_sign()
                .crl_sign()
                .build()?,
        )?;
        let id = SubjectKeyIdentifier::new().build(&cert.x509v3_context(None, None))?;
        cert.append_extension(id)?;
        cert.sign(&key, MessageDigest::sha256())?;
        Self::new(cert.build(), key)
    }

    fn from_files(paths: &[PathBuf]) -> Result<Self> {
        let (mut cert, mut key) = (None, None);
        for path in paths {
            let data = fs::read(path)?;
            cert = cert.or(X509::from_pem(&data)
                .or_else(|_| X509::from_der(&data))
                .ok());
            // The callback keeps OpenSSL from asking for a password in the terminal.
            let from_pem = PKey::private_key_from_pem_callback(&data, |_| Ok(0));
            key = key.or(from_pem.or_else(|_| PKey::private_key_from_der(&data)).ok());
        }
        let cert = cert.ok_or("no certificate found, PEM and DER files are supported")?;
        let key = key.ok_or(
            "no private key found, select the certificate together with its key (without password)",
        )?;
        Self::new(cert, key)
    }

    fn save(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir)?;
        crate::storage::write_private(
            &dir.join("ca_key_v2.pem"),
            &self.key.private_key_to_pem_pkcs8()?,
        )?;
        fs::write(dir.join("ca_cert_v2.pem"), self.cert.to_pem()?)?;
        Ok(())
    }

    /// The server side of a TLS connection that claims to be `host`.
    pub fn acceptor(&self, host: &str, http2: bool) -> Result<SslAcceptor> {
        let mut acceptors = self
            .acceptors
            .lock()
            .map_err(|_| "the cache is unavailable")?;
        if let Some(acceptor) = acceptors.get(&(host.to_string(), http2)) {
            return Ok(acceptor.clone());
        }
        let mut builder = SslAcceptor::mozilla_intermediate_v5(SslMethod::tls_server())?;
        builder.set_private_key(&self.host_key)?;
        builder.set_certificate(self.host_certificate(host)?.as_ref())?;
        // Lets clients recognize an imported intermediate certificate, and
        // the browser started by AJProxy its key.
        builder.add_extra_chain_cert(self.cert.clone())?;
        if http2 {
            builder.set_alpn_select_callback(|_, offered| {
                select_next_proto(b"\x02h2\x08http/1.1", offered).ok_or(AlpnError::NOACK)
            });
        }
        let acceptor = builder.build();
        acceptors.insert((host.to_string(), http2), acceptor.clone());
        Ok(acceptor)
    }

    /// What a server for HTTP/3 shows for a host.
    pub fn quic_key(&self, host: &str) -> Result<Arc<CertifiedKey>> {
        let mut keys = self
            .quic_keys
            .lock()
            .map_err(|_| "the cache is unavailable")?;
        if let Some(key) = keys.get(host) {
            return Ok(key.clone());
        }
        let own = self.host_certificate(host)?;
        let chain = [own.to_der()?, self.cert.to_der()?].map(CertificateDer::from);
        let key = PrivatePkcs8KeyDer::from(self.host_key.private_key_to_pkcs8()?);
        let key = rustls::crypto::aws_lc_rs::sign::any_supported_type(&key.into())?;
        let key = Arc::new(CertifiedKey::new(chain.into(), key));
        keys.insert(host.to_string(), key.clone());
        Ok(key)
    }

    fn host_certificate(&self, host: &str) -> Result<X509> {
        /// Longest common name that X.509 allows.
        const MAX_NAME: usize = 64;

        let mut name = X509NameBuilder::new()?;
        if host.len() <= MAX_NAME {
            name.append_entry_by_nid(Nid::COMMONNAME, host)?;
        } else {
            name.append_entry_by_nid(Nid::ORGANIZATIONNAME, "AJProxy")?;
        }
        // Browsers reject certificates that are valid for more than 398 days.
        let issuer = self.cert.subject_name();
        let mut cert = start_certificate(&name.build(), issuer, &self.host_key, 365)?;
        let mut names = SubjectAlternativeName::new();
        match host.parse::<std::net::IpAddr>() {
            Ok(_) => names.ip(host),
            Err(_) => names.dns(host),
        };
        let context = cert.x509v3_context(Some(&self.cert), None);
        let names = names.build(&context)?;
        // Missing when an imported certificate has no key identifier.
        let issuer_id = AuthorityKeyIdentifier::new().keyid(false).build(&context);
        cert.append_extension(names)?;
        if let Ok(id) = issuer_id {
            cert.append_extension(id)?;
        }
        cert.append_extension(BasicConstraints::new().critical().build()?)?;
        cert.append_extension(
            KeyUsage::new()
                .critical()
                .digital_signature()
                .key_encipherment()
                .build()?,
        )?;
        cert.append_extension(ExtendedKeyUsage::new().server_auth().build()?)?;
        cert.sign(&self.key, MessageDigest::sha256())?;
        Ok(cert.build())
    }

    #[cfg(test)]
    pub fn client_certificate(&self, name: &str) -> Result<(X509, PKey<Private>)> {
        let key = new_key()?;
        let mut subject = X509NameBuilder::new()?;
        subject.append_entry_by_nid(Nid::COMMONNAME, name)?;
        let issuer = self.cert.subject_name();
        let mut cert = start_certificate(&subject.build(), issuer, &key, 365)?;
        cert.append_extension(ExtendedKeyUsage::new().client_auth().build()?)?;
        cert.sign(&self.key, MessageDigest::sha256())?;
        Ok((cert.build(), key))
    }

    /// Hash that lets Chrome accept this authority for a single profile,
    /// without adding it to a trust store.
    pub fn key_hash(&self) -> Result<String> {
        let key = self.cert.public_key()?.public_key_to_der()?;
        let digest = openssl::hash::hash(MessageDigest::sha256(), &key)?;
        Ok(openssl::base64::encode_block(&digest))
    }

    /// The first and the last day, such as `28 Aug 2026`.
    pub fn validity(&self) -> [String; 2] {
        [self.cert.not_before(), self.cert.not_after()].map(crate::net::identity::short_date)
    }

    /// SHA-256 fingerprint, to compare with what a trust store shows.
    pub fn fingerprint(&self) -> Result<String> {
        let digest = self.cert.digest(MessageDigest::sha256())?;
        let pairs: Vec<String> = digest.iter().map(|b| format!("{b:02X}")).collect();
        Ok(pairs.join(":"))
    }
}

fn new_key() -> Result<PKey<Private>> {
    let group = EcGroup::from_curve_name(Nid::X9_62_PRIME256V1)?;
    Ok(PKey::from_ec_key(EcKey::generate(&group)?)?)
}

/// Fills in everything but the extensions and the signature.
fn start_certificate(
    subject: &openssl::x509::X509NameRef,
    issuer: &openssl::x509::X509NameRef,
    key: &PKey<Private>,
    days: i64,
) -> Result<X509Builder> {
    const DAY: i64 = 24 * 60 * 60;

    let mut serial = BigNum::new()?;
    serial.rand(127, MsbOption::ONE, false)?;
    let now = jiff::Timestamp::now().as_second();
    let mut cert = X509::builder()?;
    cert.set_version(2)?;
    cert.set_serial_number(serial.to_asn1_integer()?.as_ref())?;
    cert.set_subject_name(subject)?;
    cert.set_issuer_name(issuer)?;
    cert.set_pubkey(key)?;
    // Starts yesterday, since clocks of other devices may be behind.
    cert.set_not_before(Asn1Time::from_unix(now - DAY)?.as_ref())?;
    cert.set_not_after(Asn1Time::from_unix(now + days * DAY)?.as_ref())?;
    Ok(cert)
}

/// Earlier versions left the key readable for everyone on the computer.
fn restrict_to_owner(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use openssl::ssl::{SslConnector, SslVerifyMode};
    use std::net::{TcpListener, TcpStream};

    fn temporary_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ajproxy-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Whether a strict client that trusts `trusted` accepts the host.
    fn accepts(authority: &Authority, trusted: &Authority, host: &str) -> bool {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let acceptor = authority.acceptor(host, false).unwrap();
        let server = std::thread::spawn(move || {
            let _ = acceptor.accept(listener.accept().unwrap().0);
        });
        let mut connector = SslConnector::builder(SslMethod::tls()).unwrap();
        connector.set_verify(SslVerifyMode::PEER);
        connector
            .cert_store_mut()
            .add_cert(trusted.cert.clone())
            .unwrap();
        let result = connector
            .build()
            .connect(host, TcpStream::connect(address).unwrap());
        let is_accepted = result.is_ok();
        drop(result);
        server.join().unwrap();
        is_accepted
    }

    #[test]
    fn host_certificates_pass_strict_verification() {
        let authority = Authority::create().unwrap();
        let long = format!("{}.example.com", "a".repeat(60));
        for host in ["example.com", "127.0.0.1", "::1", long.as_str()] {
            assert!(accepts(&authority, &authority, host), "{host}");
        }
        assert!(!accepts(
            &authority,
            &Authority::create().unwrap(),
            "example.com"
        ));
    }

    #[test]
    fn saved_and_imported_authorities_stay_the_same() {
        let dir = temporary_dir("ca");
        let authority = Authority::create().unwrap();
        authority.save(&dir).unwrap();
        let (cert, key) = (dir.join("ca_cert_v2.pem"), dir.join("ca_key_v2.pem"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&key).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let loaded = Authority::from_files(&[key.clone(), cert.clone()]).unwrap();
        assert_eq!(
            loaded.fingerprint().unwrap(),
            authority.fingerprint().unwrap()
        );
        assert!(accepts(&loaded, &authority, "example.com"));

        let error = |paths: &[PathBuf]| Authority::from_files(paths).err().unwrap().to_string();
        assert!(error(std::slice::from_ref(&cert)).contains("no private key"));
        assert!(error(&[key]).contains("no certificate"));
        let other = dir.join("other.pem");
        fs::write(
            &other,
            new_key().unwrap().private_key_to_pem_pkcs8().unwrap(),
        )
        .unwrap();
        assert!(error(&[cert, other]).contains("does not belong"));
        fs::remove_dir_all(dir).unwrap();
    }
}
