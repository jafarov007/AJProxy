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
    /// How rarely an answer came.
    Rarity,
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
    pub time: Option<(i64, i64)>,
    pub out_of_scope: std::collections::BTreeSet<String>,
    pub only: Option<(String, std::sync::Arc<std::collections::HashSet<u32>>)>,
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
    /// Leaves out the hosts that the target map has out of scope.
    pub only_in_scope: bool,
    pub out_of_scope: std::collections::BTreeSet<String>,
    /// Requests that started between two times.
    pub time: Option<(i64, i64)>,
    /// Exactly these requests, with a name for them.
    pub only: Option<(String, std::sync::Arc<std::collections::HashSet<u32>>)>,
    pub sort: SortColumn,
    pub sort_ascending: bool,
    pub shown: crate::capture::Filtered<super::HttpEntry, FilterCriteria, (SortColumn, bool)>,
}

#[derive(Clone, Debug, Default)]
pub struct TrafficAction {
    pub send_to: Option<(u32, super::http::Tool)>,
    pub clear_history: bool,
    /// The entry whose response goes to the comparer.
    pub compare: Option<u32>,
    pub open_settings: bool,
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
    /// Whether the selected result is shown in full.
    #[serde(skip)]
    pub is_open: bool,
    #[serde(skip)]
    pub scroll_to_selected: bool,
    /// The running or last attack, with the names of its positions and sets.
    #[serde(skip)]
    pub plan: Option<std::sync::Arc<crate::intruder::Plan>>,
    #[serde(skip)]
    pub columns: Vec<String>,
    #[serde(skip)]
    pub set_names: Vec<String>,
    #[serde(skip)]
    pub started: Option<std::time::Instant>,
    #[serde(skip)]
    pub took: Option<std::time::Duration>,
    /// Status and size of the answers that are left out.
    #[serde(skip)]
    pub hidden: std::collections::HashSet<(u16, Option<usize>)>,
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
            is_open: false,
            scroll_to_selected: false,
            plan: None,
            columns: vec![],
            set_names: vec![],
            started: None,
            took: None,
            hidden: Default::default(),
            show_request: false,
            sort: SortColumn::Rarity,
            sort_ascending: true,
            filter_status_code: String::new(),
            ignore_status_code: String::new(),
            search_filter: String::new(),
        }
    }
}

pub struct BruteResult {
    pub id: usize,
    /// What each position was filled with.
    pub payloads: Vec<Option<String>>,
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
    /// Everything that was sent, the oldest first.
    #[serde(skip)]
    pub sends: Vec<RepeaterSend>,
    /// Number of the send whose response is shown.
    #[serde(skip)]
    pub shown: Option<usize>,
    /// Number of the send that the others are compared with.
    #[serde(skip, default = "first_send")]
    pub against: Option<usize>,
    /// Edits that were left for an earlier send.
    #[serde(skip)]
    pub unsent: Option<crate::net::Draft>,
    /// Number and text of the captured request this started from.
    #[serde(default)]
    pub origin: Option<(u32, String)>,
    #[serde(skip)]
    pub as_hex: bool,
    #[serde(skip)]
    pub is_raw: bool,
}

fn first_send() -> Option<usize> {
    Some(1)
}

pub struct RepeaterSend {
    pub number: usize,
    pub draft: crate::net::Draft,
    pub target: String,
    pub answer: Option<RepeaterAnswer>,
}

/// An answer, prepared for display.
pub struct RepeaterAnswer {
    pub text: String,
    /// The same with JSON spread over several lines.
    pub indented: Option<String>,
    pub status: u16,
    pub size: usize,
    pub duration_ms: u64,
    pub is_error: bool,
}

impl RepeaterAnswer {
    pub fn failed(error: String, duration_ms: u64) -> Self {
        Self {
            text: error,
            indented: None,
            status: 0,
            size: 0,
            duration_ms,
            is_error: true,
        }
    }
}

impl RepeaterTab {
    pub fn find(&self, number: usize) -> Option<&RepeaterSend> {
        self.sends.iter().find(|send| send.number == number)
    }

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
            sends: vec![],
            shown: None,
            against: Some(1),
            unsent: None,
            origin: None,
            as_hex: false,
            is_raw: false,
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

#[derive(Default)]
pub struct DecoderState {
    pub input: String,
    pub steps: Vec<EncodingType>,
    pub is_encoding: bool,
    /// The user chose the steps, so they are not looked for.
    pub is_manual: bool,
    /// The step whose result is shown, the last one if there is none.
    pub selected: Option<usize>,
    /// Signs and checks tokens.
    pub secret: String,
    /// Result of the last check, with a hash of what was checked.
    pub checked: Option<(u64, Result<bool, String>)>,
    /// Where a token was seen first, with a hash of it.
    pub seen: Option<(u64, Option<String>)>,
    pub cache: Option<(u64, std::sync::Arc<Vec<StepResult>>)>,
}

/// What a step of the decoder makes, or why it cannot.
pub type StepResult = Result<Vec<u8>, String>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[allow(clippy::upper_case_acronyms)] // the usual names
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

impl EncodingType {
    pub const ALL: [Self; 9] = [
        Self::URL,
        Self::Base64,
        Self::HTML,
        Self::Hex,
        Self::JWT,
        Self::MD5,
        Self::SHA1,
        Self::SHA256,
        Self::SHA512,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Base64 => "Base64",
            Self::URL => "URL",
            Self::HTML => "HTML",
            Self::Hex => "Hex",
            Self::JWT => "JWT",
            Self::MD5 => "MD5",
            Self::SHA1 => "SHA-1",
            Self::SHA256 => "SHA-256",
            Self::SHA512 => "SHA-512",
        }
    }

    pub fn is_hash(self) -> bool {
        matches!(self, Self::MD5 | Self::SHA1 | Self::SHA256 | Self::SHA512)
    }
}

pub struct ComparerState {
    pub left_text: String,
    pub right_text: String,
    pub left_label: String,
    pub right_label: String,
    pub diff_mode: DiffMode,
    pub ignore_case: bool,
    pub ignore_whitespace: bool,
    pub show_diff_only: bool,
    /// The texts are shown to be edited, not side by side.
    pub is_editing: bool,
    /// The difference that was jumped to.
    pub place: usize,
    pub jump: bool,
    pub search: String,
    pub cache: Option<(u64, std::sync::Arc<crate::comparer::Diff>)>,
}

impl Default for ComparerState {
    fn default() -> Self {
        Self {
            left_text: String::new(),
            right_text: String::new(),
            left_label: "Text".to_string(),
            right_label: "Text".to_string(),
            diff_mode: DiffMode::Words,
            ignore_case: false,
            ignore_whitespace: false,
            show_diff_only: false,
            is_editing: true,
            place: 0,
            jump: false,
            search: String::new(),
            cache: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DiffMode {
    #[default]
    Words,
    Lines,
    Bytes,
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
    /// Whether traffic and open tabs are saved for the next start.
    pub keep_traffic: bool,
    pub sidebar_collapsed: bool,
    pub appearance: crate::theme::Appearance,
    /// Origins that the target map leaves out of the scope.
    pub out_of_scope: std::collections::BTreeSet<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            intercept_requests: true,
            intercept_responses: false,
            passthrough_hosts: PASSED_ON.into(),
            listeners: vec![ProxyListenerConfig::default()],
            cert_message: None,
            filter_scripts_styles_fonts: true,
            filter_images_media: true,
            filter_noisy_domains: true,
            match_rules: vec![],
            header_injection_rules: vec![],
            ws_scope_hosts: vec![],
            enabled_extensions: vec![],
            keep_traffic: true,
            sidebar_collapsed: false,
            appearance: Default::default(),
            out_of_scope: Default::default(),
        }
    }
}

impl AppSettings {
    /// The listener that the browser opened by AJProxy uses.
    pub fn main_listener(&self) -> Option<&ProxyListenerConfig> {
        self.listeners.iter().find(|listener| listener.enabled)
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
    pub intruder: BruteForceState,
    pub tests: std::collections::BTreeMap<String, usize>,
}
