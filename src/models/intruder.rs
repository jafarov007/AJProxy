//! The state of the Intruder.

use super::SortColumn;

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct PayloadSet {
    pub name: String,
    pub payloads_text: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct IntruderState {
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
    pub results: Vec<AttackResult>,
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

impl Default for IntruderState {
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

pub struct AttackResult {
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
