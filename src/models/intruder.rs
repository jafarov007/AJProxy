//! The state of the Intruder.

use super::SortColumn;

use crate::intruder::{Change, Files, Key, Numbers, Payloads, Results, Source, View};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PayloadSource {
    #[default]
    List,
    File,
    Numbers,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct PayloadSet {
    pub name: String,
    pub source: PayloadSource,
    pub payloads_text: String,
    /// The path of the list on the disk. Its content is not saved.
    pub file: String,
    pub from: String,
    pub to: String,
    pub step: String,
    /// What is done with every payload before it is sent.
    pub changes: Vec<Change>,
}

impl PayloadSet {
    /// `None` as long as the file is being read, which `wake` ends.
    pub fn payloads(
        &self,
        files: &mut Files,
        wake: impl FnOnce() + Send + 'static,
    ) -> Option<Result<Payloads, String>> {
        let source = match self.source {
            PayloadSource::List => Ok(Source::from_text(&self.payloads_text)),
            PayloadSource::File if self.file.is_empty() => Err("Choose a file first".into()),
            PayloadSource::File => files.get(&self.file, wake)?.map(Source::Lines),
            PayloadSource::Numbers => Numbers::new(&self.from, &self.to, &self.step)
                .map(Source::Numbers)
                .map_err(String::from),
        };
        Some(source.map(|source| Payloads::new(source, &self.changes)))
    }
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
    /// What to take out of the answers, one column each.
    pub rules: Vec<crate::extract::Rule>,
    pub delay_seconds: f32,
    pub parallel: usize,
    #[serde(skip)]
    pub attack: Option<crate::intruder::Attack>,
    #[serde(skip)]
    pub total: usize,
    #[serde(skip)]
    pub results: Results,
    #[serde(skip)]
    pub view: View,
    /// The lists on the disk that the sets use.
    #[serde(skip)]
    pub files: Files,
    /// The attack starts as soon as these are read.
    #[serde(skip)]
    pub starts_when_read: bool,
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
    pub hidden: std::collections::HashSet<Key>,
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
            rules: vec![],
            delay_seconds: 0.0,
            parallel: 5,
            attack: None,
            total: 0,
            results: Default::default(),
            view: Default::default(),
            files: Default::default(),
            starts_when_read: false,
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
