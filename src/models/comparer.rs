//! The state of the Comparer.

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
