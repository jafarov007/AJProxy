//! What the history shows, and in which order.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortColumn {
    #[default]
    Id,
    /// How rarely an answer came.
    Rarity,
    /// A value that a rule takes out of the answers.
    Value(usize),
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
    /// Leaves out hosts that are not in it.
    pub scope: Option<super::Scope>,
    pub only: Option<(String, std::sync::Arc<std::collections::HashSet<u32>>)>,
    /// The ones with the chosen marks, if any are chosen.
    pub marked: Option<std::collections::BTreeSet<u32>>,
    /// Only those of the crawler, or only the others.
    pub crawled: Option<bool>,
    /// The ones whose note contains the search text.
    pub noted: std::collections::BTreeSet<u32>,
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
    pub scope: super::Scope,
    /// Requests that started between two times.
    pub time: Option<(i64, i64)>,
    /// Exactly these requests, with a name for them.
    pub only: Option<(String, std::sync::Arc<std::collections::HashSet<u32>>)>,
    pub mark_filters: Vec<super::MarkColor>,
    pub only_with_note: bool,
    pub crawled: Option<bool>,
    pub sort: SortColumn,
    pub sort_ascending: bool,
    pub shown: crate::capture::Filtered<super::HttpEntry, FilterCriteria, (SortColumn, bool)>,
}

#[derive(Clone, Debug, Default)]
pub struct TrafficAction {
    /// The answer describes an API that somebody wants to see.
    pub open_api: Option<u32>,
    pub send_to: Option<(u32, super::http::Tool)>,
    pub clear_history: bool,
    /// The entry whose response goes to the comparer.
    pub compare: Option<u32>,
    pub open_settings: bool,
    pub open_file: bool,
}
