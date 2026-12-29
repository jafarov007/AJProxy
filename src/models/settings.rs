//! What is kept between starts.

use super::http::{HeaderInjectionRule, InterceptRule};
use super::{IntruderState, RepeaterTab};

/// The HTTP version that a listener uses inside TLS tunnels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Protocol {
    /// What client and server agree on.
    #[default]
    Auto,
    #[serde(rename = "HTTP/1.1")]
    Http1,
    /// HTTP/2 to every server that has it, whatever the client uses.
    #[serde(rename = "HTTP/2")]
    Http2,
}

impl Protocol {
    pub const ALL: [(Self, &'static str, &'static str); 3] = [
        (
            Self::Auto,
            "HTTP/1.1 and HTTP/2",
            "The version that client and server agree on",
        ),
        (Self::Http1, "HTTP/1.1", "Never offers HTTP/2"),
        (
            Self::Http2,
            "HTTP/2",
            "Talks HTTP/2 to every server that has it, even for older clients",
        ),
    ];
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ProxyListenerConfig {
    pub enabled: bool,
    pub bind_address: String,
    pub bind_port: u16,
    pub protocol: Protocol,
    pub tls_mitm: bool,
    /// Takes connections that a rule of the system sends here, from programs
    /// that know nothing of a proxy. Only possible on Linux.
    pub transparent: bool,
    /// Whether a transparent listener takes HTTP/3 as well. Otherwise the rule
    /// refuses it, and programs use HTTP/2 instead.
    pub capture_http3: bool,
}

impl ProxyListenerConfig {
    pub fn address(&self) -> String {
        match self.bind_address.trim() {
            ip if ip.contains(':') => format!("[{ip}]:{}", self.bind_port),
            ip => format!("{ip}:{}", self.bind_port),
        }
    }
}

impl Default for ProxyListenerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bind_address: "127.0.0.1".into(),
            bind_port: 8080,
            protocol: Protocol::Auto,
            tls_mitm: true,
            transparent: false,
            capture_http3: false,
        }
    }
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize,
)]
pub enum ProxyKind {
    #[default]
    #[serde(rename = "HTTP")]
    Http,
    #[serde(rename = "SOCKS5")]
    Socks5,
}

impl ProxyKind {
    pub const ALL: [(Self, &'static str); 2] = [(Self::Http, "HTTP"), (Self::Socks5, "SOCKS5")];

    pub fn name(self) -> &'static str {
        match self {
            Self::Http => "HTTP",
            Self::Socks5 => "SOCKS5",
        }
    }
}

/// Another proxy between AJProxy and the servers.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct UpstreamProxy {
    pub enabled: bool,
    pub kind: ProxyKind,
    /// Host and port.
    pub address: String,
    pub user: String,
    pub password: String,
    /// Hosts that are reached without it, separated by commas.
    pub direct_hosts: String,
}

impl UpstreamProxy {
    /// Accepts the address as other programs show it, such as
    /// `socks5://user:password@host:1080`.
    pub fn take_url_apart(&mut self) {
        let Some((scheme, rest)) = self.address.trim().split_once("://") else {
            return;
        };
        let kind = match scheme.to_ascii_lowercase().as_str() {
            "http" => ProxyKind::Http,
            "socks5" | "socks5h" => ProxyKind::Socks5,
            _ => return,
        };
        let rest = rest.trim_end_matches('/').to_string();
        let (login, address) = match rest.rsplit_once('@') {
            Some((login, address)) => (Some(login), address),
            None => (None, rest.as_str()),
        };
        if let Some(login) = login {
            let (user, password) = login.split_once(':').unwrap_or((login, ""));
            let decoded = |text: &str| {
                percent_encoding::percent_decode_str(text)
                    .decode_utf8_lossy()
                    .into_owned()
            };
            self.user = decoded(user);
            self.password = decoded(password);
        }
        self.kind = kind;
        self.address = address.to_string();
    }
}

impl Default for UpstreamProxy {
    fn default() -> Self {
        Self {
            enabled: false,
            kind: ProxyKind::Http,
            address: String::new(),
            user: String::new(),
            password: String::new(),
            direct_hosts: "localhost, 127.0.0.1".into(),
        }
    }
}

/// A certificate that shows a server who is there.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ClientCertificate {
    pub enabled: bool,
    /// The only host that gets to see it. Empty for none.
    pub host: String,
    /// One file, or two if the private key is in its own.
    pub files: Vec<String>,
    pub password: String,
}

impl Default for ClientCertificate {
    fn default() -> Self {
        Self {
            enabled: true,
            host: String::new(),
            files: vec![],
            password: String::new(),
        }
    }
}

/// What browsers load for themselves, and videos.
pub const PASSED_ON: &str =
    "*.google.com, *.gstatic.com, *.googlevideo.com, *.gvt1.com, *.ytimg.com";
/// The same in the first version, which passed the videos on without telling.
pub const PASSED_ON_AT_FIRST: &str = "*.google.com, *.gstatic.com";

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub intercept_requests: bool,
    pub intercept_responses: bool,
    pub passthrough_hosts: String,
    pub listeners: Vec<ProxyListenerConfig>,
    /// The name of the open project, empty for the first one.
    pub project: String,
    pub upstream_proxy: UpstreamProxy,
    pub client_certificates: Vec<ClientCertificate>,
    /// Result of the last certificate action.
    #[serde(skip)]
    pub cert_message: Option<Result<String, String>>,
    pub filter_scripts_styles_fonts: bool,
    pub filter_images_media: bool,
    pub filter_noisy_domains: bool,
    pub match_rules: Vec<InterceptRule>,
    pub header_injection_rules: Vec<HeaderInjectionRule>,
    /// Hosts whose WebSocket messages may be held. Empty for all.
    pub ws_scope_hosts: Vec<String>,
    pub enabled_extensions: Vec<String>,
    /// What the scanner does not look for.
    pub checks_off: std::collections::BTreeSet<String>,
    /// Whether traffic and open tabs are saved for the next start.
    pub keep_traffic: bool,
    pub sidebar_collapsed: bool,
    pub appearance: crate::theme::Appearance,
    pub language: crate::lang::Language,
    #[serde(flatten)]
    pub scope: super::Scope,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            intercept_requests: true,
            intercept_responses: false,
            passthrough_hosts: PASSED_ON.into(),
            listeners: vec![ProxyListenerConfig::default()],
            project: String::new(),
            upstream_proxy: UpstreamProxy::default(),
            client_certificates: vec![],
            cert_message: None,
            filter_scripts_styles_fonts: true,
            filter_images_media: true,
            filter_noisy_domains: true,
            match_rules: vec![],
            header_injection_rules: vec![],
            ws_scope_hosts: vec![],
            enabled_extensions: vec![],
            checks_off: Default::default(),
            keep_traffic: true,
            sidebar_collapsed: false,
            appearance: Default::default(),
            language: Default::default(),
            scope: Default::default(),
        }
    }
}

impl AppSettings {
    /// The listener that the browser opened by AJProxy uses.
    pub fn main_listener(&self) -> Option<&ProxyListenerConfig> {
        self.listeners.iter().find(|listener| listener.enabled)
    }

    /// How to connect to servers. This has to be known before the first
    /// connection, or it would go out directly.
    pub fn choose_connections(&self) {
        crate::net::identity::choose(&self.client_certificates);
        let listeners = self.listeners.iter().filter(|listener| listener.enabled);
        let ports: Vec<u16> = listeners.map(|listener| listener.bind_port).collect();
        crate::net::upstream::choose(&self.upstream_proxy, &ports);
    }

    pub fn noise_flags(&self) -> crate::proxy::filters::NoiseFilterFlags {
        crate::proxy::filters::NoiseFilterFlags {
            filter_scripts_styles_fonts: self.filter_scripts_styles_fonts,
            filter_images_media: self.filter_images_media,
            filter_noisy_domains: self.filter_noisy_domains,
        }
    }
}

/// Open work that is kept between starts.
#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub repeater_tabs: Vec<RepeaterTab>,
    pub sockets: Vec<super::WsRepeaterTab>,
    pub intruder: IntruderState,
    pub tests: std::collections::BTreeMap<String, usize>,
    pub marks: super::Marks,
    pub sessions: Vec<crate::session::Session>,
    pub access: super::AccessState,
    /// Findings of the scanner that are no problem here.
    pub hidden_findings: std::collections::BTreeSet<String>,
    /// What the scans of single requests have found.
    pub scan_findings: Vec<crate::probe::Finding>,
}
