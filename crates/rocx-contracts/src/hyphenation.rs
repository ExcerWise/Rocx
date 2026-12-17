use super::{Deserialize, EngineError, Serialize};

/// End-of-page / end-of-column hyphenation placement policy (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum HyphenationAcrossPageRule {
    /// Allow hyphenated words to split across a page or column break (default).
    #[default]
    Allow = 0,
    /// Move the entire split word to the next page or column.
    MoveWord = 1,
    /// Move the entire final hyphenated line to the next page or column.
    MoveLine = 2,
}

impl HyphenationAcrossPageRule {
    /// Returns the canonical camelCase identifier string for this rule.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::MoveWord => "moveWord",
            Self::MoveLine => "moveLine",
        }
    }

    /// Parses an across-page hyphenation rule identifier (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "allow" => Some(Self::Allow),
            "moveword" | "move_word" | "move-word" => Some(Self::MoveWord),
            "moveline" | "move_line" | "move-line" => Some(Self::MoveLine),
            _ => None,
        }
    }
}

/// Custom justified word-spacing percentage targets (`8` bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct WordSpacingControl {
    /// Whether custom word-spacing percentages override default justification (`false` by default).
    pub enabled: bool,
    /// Minimum allowed inter-word spacing percentage (`50..=100`, default `80`).
    pub min_pct: u16,
    /// Desired inter-word spacing percentage (`50..=200`, default `100`).
    pub desired_pct: u16,
    /// Maximum allowed inter-word spacing percentage (`100..=500`, default `133`).
    pub max_pct: u16,
}

impl WordSpacingControl {
    /// Minimum permitted lower-bound word-spacing percentage (`50%`).
    pub const MIN_PCT_LOWER: u16 = 50;
    /// Maximum permitted lower-bound word-spacing percentage (`100%`).
    pub const MIN_PCT_UPPER: u16 = 100;
    /// Maximum permitted desired word-spacing percentage (`200%`).
    pub const DESIRED_PCT_UPPER: u16 = 200;
    /// Minimum permitted upper-bound word-spacing percentage (`100%`).
    pub const MAX_PCT_LOWER: u16 = 100;
    /// Maximum permitted upper-bound word-spacing percentage (`500%`).
    pub const MAX_PCT_UPPER: u16 = 500;
    /// Default minimum word-spacing percentage (`80%`).
    pub const DEFAULT_MIN_PCT: u16 = 80;
    /// Default desired word-spacing percentage (`100%`).
    pub const DEFAULT_DESIRED_PCT: u16 = 100;
    /// Default maximum word-spacing percentage (`133%`).
    pub const DEFAULT_MAX_PCT: u16 = 133;

    /// Validates word-spacing percentage bounds and ordering (`min <= desired <= max`).
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(Self::MIN_PCT_LOWER..=Self::MIN_PCT_UPPER).contains(&self.min_pct) {
            return Err(EngineError::InvalidDimension(format!(
                "word spacing min_pct {} must be in {}..={}",
                self.min_pct,
                Self::MIN_PCT_LOWER,
                Self::MIN_PCT_UPPER
            )));
        }
        if !(Self::MIN_PCT_LOWER..=Self::DESIRED_PCT_UPPER).contains(&self.desired_pct) {
            return Err(EngineError::InvalidDimension(format!(
                "word spacing desired_pct {} must be in {}..={}",
                self.desired_pct,
                Self::MIN_PCT_LOWER,
                Self::DESIRED_PCT_UPPER
            )));
        }
        if !(Self::MAX_PCT_LOWER..=Self::MAX_PCT_UPPER).contains(&self.max_pct) {
            return Err(EngineError::InvalidDimension(format!(
                "word spacing max_pct {} must be in {}..={}",
                self.max_pct,
                Self::MAX_PCT_LOWER,
                Self::MAX_PCT_UPPER
            )));
        }
        if self.min_pct > self.desired_pct || self.desired_pct > self.max_pct {
            return Err(EngineError::InvalidDimension(format!(
                "word spacing percentages must satisfy {} <= {} <= {}",
                self.min_pct, self.desired_pct, self.max_pct
            )));
        }
        Ok(())
    }
}

impl Default for WordSpacingControl {
    fn default() -> Self {
        Self {
            enabled: false,
            min_pct: Self::DEFAULT_MIN_PCT,
            desired_pct: Self::DEFAULT_DESIRED_PCT,
            max_pct: Self::DEFAULT_MAX_PCT,
        }
    }
}

/// Document-level automatic hyphenation and word-spacing configuration (`word/settings.xml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct HyphenationSettings {
    /// Enables automatic Liang hyphenation across eligible paragraphs (`false` by default).
    pub auto_hyphenation: bool,
    /// Allows automatic hyphenation of ALL-CAPS words (`true` by default; `false` emits `w:doNotHyphenateCaps`).
    pub hyphenate_caps: bool,
    /// Hyphenation zone width in twips (`0..=14_400`, default `360` = `0.25 in`).
    pub hyphenation_zone_twips: u32,
    /// Maximum consecutive hyphenated lines (`0` = unlimited, `0..=50`, default `0`).
    pub consecutive_hyphen_limit: u16,
    /// Minimum word character length eligible for hyphenation (`2..=32`, default `5`).
    pub min_word_length: u8,
    /// Minimum characters required before a hyphen break (`1..=16`, default `2`).
    pub min_leading_chars: u8,
    /// Minimum characters required after a hyphen break (`1..=16`, default `2`).
    pub min_trailing_chars: u8,
    /// Policy when a hyphenated word lands at a page or column break.
    pub across_page_rule: HyphenationAcrossPageRule,
    /// Justified inter-word spacing target bounds.
    pub word_spacing: WordSpacingControl,
}

impl HyphenationSettings {
    /// Default hyphenation zone in twips (`0.25 in`).
    pub const DEFAULT_ZONE_TWIPS: u32 = 360;
    /// Maximum allowed hyphenation zone in twips (`10 in`).
    pub const MAX_ZONE_TWIPS: u32 = 14_400;
    /// Maximum allowed consecutive hyphen limit.
    pub const MAX_CONSECUTIVE_LIMIT: u16 = 50;
    /// Minimum eligible word length.
    pub const MIN_WORD_LENGTH: u8 = 2;
    /// Maximum eligible word length.
    pub const MAX_WORD_LENGTH: u8 = 32;
    /// Default minimum word length.
    pub const DEFAULT_MIN_WORD_LENGTH: u8 = 5;
    /// Minimum characters before/after hyphen.
    pub const MIN_EDGE_CHARS: u8 = 1;
    /// Maximum characters before/after hyphen.
    pub const MAX_EDGE_CHARS: u8 = 16;
    /// Default characters before/after hyphen.
    pub const DEFAULT_EDGE_CHARS: u8 = 2;

    /// Returns `true` when every field equals [`HyphenationSettings::default()`].
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Validates all numeric bounds, character-count constraints, and word-spacing invariants.
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.hyphenation_zone_twips > Self::MAX_ZONE_TWIPS {
            return Err(EngineError::InvalidDimension(format!(
                "hyphenation zone {} twips exceeds maximum {}",
                self.hyphenation_zone_twips,
                Self::MAX_ZONE_TWIPS
            )));
        }
        if self.consecutive_hyphen_limit > Self::MAX_CONSECUTIVE_LIMIT {
            return Err(EngineError::InvalidDimension(format!(
                "consecutive hyphen limit {} exceeds maximum {}",
                self.consecutive_hyphen_limit,
                Self::MAX_CONSECUTIVE_LIMIT
            )));
        }
        if !(Self::MIN_WORD_LENGTH..=Self::MAX_WORD_LENGTH).contains(&self.min_word_length) {
            return Err(EngineError::InvalidDimension(format!(
                "min_word_length {} must be in {}..={}",
                self.min_word_length,
                Self::MIN_WORD_LENGTH,
                Self::MAX_WORD_LENGTH
            )));
        }
        if !(Self::MIN_EDGE_CHARS..=Self::MAX_EDGE_CHARS).contains(&self.min_leading_chars) {
            return Err(EngineError::InvalidDimension(format!(
                "min_leading_chars {} must be in {}..={}",
                self.min_leading_chars,
                Self::MIN_EDGE_CHARS,
                Self::MAX_EDGE_CHARS
            )));
        }
        if !(Self::MIN_EDGE_CHARS..=Self::MAX_EDGE_CHARS).contains(&self.min_trailing_chars) {
            return Err(EngineError::InvalidDimension(format!(
                "min_trailing_chars {} must be in {}..={}",
                self.min_trailing_chars,
                Self::MIN_EDGE_CHARS,
                Self::MAX_EDGE_CHARS
            )));
        }
        let min_combined = u16::from(self.min_leading_chars) + u16::from(self.min_trailing_chars);
        if min_combined > u16::from(self.min_word_length) {
            return Err(EngineError::InvalidDimension(format!(
                "min_leading_chars ({}) + min_trailing_chars ({}) exceeds min_word_length ({})",
                self.min_leading_chars, self.min_trailing_chars, self.min_word_length
            )));
        }
        self.word_spacing.validate()
    }
}

impl Default for HyphenationSettings {
    fn default() -> Self {
        Self {
            auto_hyphenation: false,
            hyphenate_caps: true,
            hyphenation_zone_twips: Self::DEFAULT_ZONE_TWIPS,
            consecutive_hyphen_limit: 0,
            min_word_length: Self::DEFAULT_MIN_WORD_LENGTH,
            min_leading_chars: Self::DEFAULT_EDGE_CHARS,
            min_trailing_chars: Self::DEFAULT_EDGE_CHARS,
            across_page_rule: HyphenationAcrossPageRule::Allow,
            word_spacing: WordSpacingControl::default(),
        }
    }
}
