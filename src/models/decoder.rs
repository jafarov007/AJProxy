//! The state of the Decoder.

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

#[derive(
    serde::Serialize, serde::Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, Hash,
)]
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
