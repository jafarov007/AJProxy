#![allow(dead_code)]
use super::http::{HeaderInjectionRule, InterceptRule};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Dashboard,
    Traffic,
    WebSockets,
    Intercept,
    Repeater,
    BruteForce,
    Decoder,
    Comparer,
    SiteMap,
    Modules,
    Settings,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortColumn {
    #[default]
    Id,
    Method,
    Host,
    Path,
    Status,
    Type,
    Size,
    Time,
}

/// What a request has to match to be listed.
#[derive(Clone, PartialEq)]
pub struct FilterCriteria {
    pub search_query: String,
    pub status_classes: Vec<u16>,
    pub hide_zero_size: bool,
    pub host_filters: Vec<String>,
    pub method_filters: Vec<String>,
    pub path_filters: Vec<String>,
}

#[derive(Default)]
pub struct FilterState {
    pub search_query: String,
    /// Leading digit of the status codes to show, e.g. 4 for 4xx.
    pub status_classes: Vec<u16>,
    pub hide_zero_size: bool,
    pub host_filters: Vec<String>,
    pub new_host_filter_input: String,
    pub method_filters: Vec<String>,
    pub new_method_filter_input: String,
    pub path_filters: Vec<String>,
    pub new_path_filter_input: String,
    pub sort: SortColumn,
    pub sort_ascending: bool,
    pub shown: crate::capture::Filtered<super::HttpEntry, FilterCriteria, (SortColumn, bool)>,
}

#[derive(Clone, Debug, Default)]
pub struct TrafficAction {
    pub send_to: Option<(u32, super::http::Tool)>,
    pub clear_history: bool,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PayloadSet {
    pub name: String,
    pub payloads_text: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct BruteForceState {
    pub target_url: String,
    pub template: crate::net::Draft,
    pub payload_sets: Vec<PayloadSet>,
    pub active_set_index: usize,
    /// The payload set used by each position.
    pub position_set_indices: Vec<usize>,
    pub attack_type: crate::intruder::AttackType,
    pub url_encode: bool,
    pub delay_seconds: f32,
    pub parallel: usize,
    #[serde(skip)]
    pub attack: Option<crate::intruder::Attack>,
    #[serde(skip)]
    pub total: usize,
    #[serde(skip)]
    pub results: Vec<BruteResult>,
    /// Bytes held by stored responses.
    #[serde(skip)]
    pub stored_bytes: usize,
    #[serde(skip)]
    pub selected: Option<usize>,
    #[serde(skip)]
    pub show_request: bool,
    #[serde(skip)]
    pub sort: SortColumn,
    #[serde(skip)]
    pub sort_ascending: bool,
    #[serde(skip)]
    pub filter_status_code: String,
    #[serde(skip)]
    pub ignore_status_code: String,
    #[serde(skip)]
    pub search_filter: String,
}

impl Default for BruteForceState {
    fn default() -> Self {
        Self {
            target_url: String::new(),
            template: crate::net::Draft {
                text: "POST /login HTTP/1.1\r\nHost: example.com\r\nContent-Type: application/json\r\n\r\n{\n  \"email\": \"§user@example.com§\",\n  \"password\": \"§password§\"\n}".into(),
                binary_body: None,
            },
            payload_sets: Vec::new(),
            active_set_index: 0,
            position_set_indices: Vec::new(),
            attack_type: Default::default(),
            url_encode: true,
            delay_seconds: 0.0,
            parallel: 5,
            attack: None,
            total: 0,
            results: Vec::new(),
            stored_bytes: 0,
            selected: None,
            show_request: false,
            sort: SortColumn::Id,
            sort_ascending: true,
            filter_status_code: String::new(),
            ignore_status_code: String::new(),
            search_filter: String::new(),
        }
    }
}

pub struct BruteResult {
    pub id: usize,
    pub payload: String,
    /// Zero when no response arrived.
    pub status_code: u16,
    pub length: usize,
    pub duration_ms: u64,
    pub request: crate::net::Draft,
    pub response: Result<crate::net::Response, String>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct RepeaterTab {
    pub name: String,
    pub target_host: String,
    pub target_port: String,
    pub is_tls: bool,
    pub draft: crate::net::Draft,
    pub fix_content_length: bool,
    #[serde(skip)]
    pub in_flight: Option<crate::repeater::InFlight>,
    #[serde(skip)]
    pub answer: Option<RepeaterAnswer>,
}

/// The last answer, prepared for display.
pub struct RepeaterAnswer {
    pub text: String,
    pub status: u16,
    pub size: usize,
    pub duration_ms: u64,
    pub is_error: bool,
}

impl RepeaterTab {
    pub fn blank(number: usize) -> Self {
        Self {
            name: format!("Request {number}"),
            target_host: String::new(),
            target_port: "443".into(),
            is_tls: true,
            draft: crate::net::Draft {
                text: "GET / HTTP/1.1\r\nHost: example.com\r\nAccept: */*\r\n\r\n".into(),
                binary_body: None,
            },
            fix_content_length: true,
            in_flight: None,
            answer: None,
        }
    }

    pub fn target(&self) -> super::http::Target {
        super::http::Target {
            host: self.target_host.trim().to_string(),
            port: self.target_port.trim().to_string(),
            is_tls: self.is_tls,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DecoderState {
    pub input: String,
    pub output: String,
    pub encoding: EncodingType,
    pub direction: TransformDirection,
    pub error_msg: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum EncodingType {
    #[default]
    Base64,
    URL,
    HTML,
    Hex,
    JWT,
    MD5,
    SHA1,
    SHA256,
    SHA512,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TransformDirection {
    #[default]
    Decode,
    Encode,
}

#[derive(Clone, Debug)]
pub struct ComparerState {
    pub left_text: String,
    pub right_text: String,
    pub left_label: String,
    pub right_label: String,
    pub diff_mode: DiffMode,
    pub sync_scroll: bool,
    pub ignore_case: bool,
    pub ignore_whitespace: bool,
    pub show_diff_only: bool,
}

impl Default for ComparerState {
    fn default() -> Self {
        Self {
            left_text: String::new(),
            right_text: String::new(),
            left_label: "Item A".to_string(),
            right_label: "Item B".to_string(),
            diff_mode: DiffMode::Words,
            sync_scroll: true,
            ignore_case: false,
            ignore_whitespace: false,
            show_diff_only: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DiffMode {
    #[default]
    Words,
    Lines,
    Bytes,
}

#[derive(Clone, Debug)]
pub struct SiteMapNode {
    pub name: String,
    pub full_path: String,
    pub children: Vec<SiteMapNode>,
    pub request_count: usize,
    pub in_scope: bool,
    pub expanded: bool,
}

#[derive(Clone, Debug)]
pub struct ModuleInfo {
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub category: ModuleCategory,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleCategory {
    Scanner,
    Analyzer,
    Custom,
}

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
            "Auto",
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
        }
    }
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub intercept_requests: bool,
    pub intercept_responses: bool,
    pub passthrough_hosts: String,
    pub listeners: Vec<ProxyListenerConfig>,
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
    /// Whether traffic and open tabs are saved for the next start.
    pub keep_traffic: bool,
    pub sidebar_collapsed: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            intercept_requests: true,
            intercept_responses: false,
            passthrough_hosts: "*.google.com, *.gstatic.com".into(),
            listeners: vec![ProxyListenerConfig::default()],
            cert_message: None,
            filter_scripts_styles_fonts: true,
            filter_images_media: true,
            filter_noisy_domains: true,
            match_rules: vec![],
            header_injection_rules: vec![],
            ws_scope_hosts: vec![],
            keep_traffic: true,
            sidebar_collapsed: false,
        }
    }
}

impl AppSettings {
    /// The listener that the browser opened by AJProxy uses.
    pub fn main_listener(&self) -> Option<&ProxyListenerConfig> {
        self.listeners.iter().find(|listener| listener.enabled)
    }

    pub fn noise_flags(&self) -> crate::proxy::store::NoiseFilterFlags {
        crate::proxy::store::NoiseFilterFlags {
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
    pub intruder: BruteForceState,
}
