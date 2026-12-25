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

#[derive(Clone, Debug, Default)]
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
    pub attack: Option<crate::intruder::Attack>,
    pub total: usize,
    pub results: Vec<BruteResult>,
    /// Bytes held by stored responses.
    pub stored_bytes: usize,
    pub selected: Option<usize>,
    pub show_request: bool,
    pub sort: SortColumn,
    pub sort_ascending: bool,
    pub filter_status_code: String,
    pub ignore_status_code: String,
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

pub struct RepeaterTab {
    pub name: String,
    pub target_host: String,
    pub target_port: String,
    pub protocol: String,
    pub is_tls: bool,
    pub draft: crate::net::Draft,
    pub fix_content_length: bool,
    pub in_flight: Option<crate::repeater::InFlight>,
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
            protocol: "HTTP/1.1".into(),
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
pub enum EncodingType { #[default] Base64, URL, HTML, Hex, JWT, MD5, SHA1, SHA256, SHA512 }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TransformDirection { #[default] Decode, Encode }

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
pub enum ModuleCategory { Scanner, Analyzer, Custom }

#[derive(Clone, Debug)]
pub struct ProxyListenerConfig {
    pub enabled: bool,
    pub bind_address: String,
    pub bind_port: u16,
    pub protocol: String,
    pub tls_mitm: bool,
}

impl Default for ProxyListenerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            bind_address: "127.0.0.1".into(),
            bind_port: 8080,
            protocol: "Auto".into(),
            tls_mitm: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct AppSettings {
    pub listen_address: String,
    pub listen_port: u16,
    pub proxy_host: String,
    pub proxy_port: u16,
    pub tls_enabled: bool,
    pub protocol_preference: String,
    pub intercept_requests: bool,
    pub intercept_responses: bool,
    pub passthrough_hosts: String,
    pub ca_cert_path: String,
    pub listeners: Vec<ProxyListenerConfig>,
    /// Result of the last certificate action.
    pub cert_message: Option<Result<String, String>>,
    pub filter_scripts_styles_fonts: bool,
    pub filter_images_media: bool,
    pub filter_noisy_domains: bool,
    pub match_rules: Vec<InterceptRule>,
    pub header_injection_rules: Vec<HeaderInjectionRule>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            listen_address: "127.0.0.1".into(),
            listen_port: 8080,
            proxy_host: "127.0.0.1".into(),
            proxy_port: 8080,
            tls_enabled: true,
            protocol_preference: "Auto".into(),
            intercept_requests: true,
            intercept_responses: false,
            passthrough_hosts: "*.google.com, *.gstatic.com".into(),
            ca_cert_path: "~/.ajproxy/ca.crt".into(),
            listeners: vec![
                ProxyListenerConfig {
                    enabled: true,
                    bind_address: "127.0.0.1".into(),
                    bind_port: 8080,
                    protocol: "Auto".into(),
                    tls_mitm: true,
                },
            ],
            cert_message: None,
            filter_scripts_styles_fonts: true,
            filter_images_media: true,
            filter_noisy_domains: true,
            match_rules: vec![],
            header_injection_rules: vec![],
        }
    }
}

impl AppSettings {
    pub fn sync_active_listener(&mut self) {
        if let Some(active) = self.listeners.iter().find(|l| l.enabled) {
            self.listen_address = active.bind_address.clone();
            self.listen_port = active.bind_port;
        } else if let Some(first) = self.listeners.first() {
            self.listen_address = first.bind_address.clone();
            self.listen_port = first.bind_port;
        }
    }

    pub fn noise_flags(&self) -> crate::proxy::store::NoiseFilterFlags {
        crate::proxy::store::NoiseFilterFlags {
            filter_scripts_styles_fonts: self.filter_scripts_styles_fonts,
            filter_images_media: self.filter_images_media,
            filter_noisy_domains: self.filter_noisy_domains,
        }
    }
}
