use std::fmt;

use serde::{Deserialize, Serialize};

const DEFAULT_TAG: &str = "en-US";

/// Normalized BCP-47 language tag derived from OOXML `w:lang` values (defaults to `"en-US"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "String")]
pub struct LanguageTag(String);

impl LanguageTag {
    /// Returns the default `"en-US"` language tag.
    #[must_use]
    pub fn en_us() -> Self {
        Self(DEFAULT_TAG.to_owned())
    }

    /// Parses and normalizes an OOXML `w:lang` / BCP-47 string into canonical `lang` or `lang-REGION`.
    ///
    /// Empty or unrecognized inputs fall back cleanly to `"en-US"` without panicking.
    #[must_use]
    pub fn parse(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Self::en_us();
        }

        let mut parts = trimmed.split(['-', '_']).filter(|part| !part.is_empty());
        let Some(lang_raw) = parts.next() else {
            return Self::en_us();
        };

        if !is_valid_primary_language(lang_raw) {
            return Self::en_us();
        }
        let lang = lang_raw.to_ascii_lowercase();
        if matches!(lang.as_str(), "und" | "zxx") {
            return Self::en_us();
        }

        let Some(next) = parts.next() else {
            return Self(lang);
        };

        if let Some(region) = find_region_subtag(next, parts) {
            return Self(format!("{lang}-{region}"));
        }

        Self(lang)
    }

    /// Normalizes an optional OOXML `w:lang` attribute into a [`LanguageTag`].
    #[must_use]
    pub fn from_ooxml(raw: Option<&str>) -> Self {
        match raw {
            Some(value) => Self::parse(value),
            None => Self::en_us(),
        }
    }

    /// Returns the full canonical tag string (e.g. `"en-US"` or `"en"`).
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the lowercase primary language subtag (e.g. `"en"`).
    #[must_use]
    pub fn language(&self) -> &str {
        self.0
            .split_once('-')
            .map_or(self.0.as_str(), |(lang, _)| lang)
    }

    /// Returns the uppercase region subtag when present (e.g. `Some("US")`).
    #[must_use]
    pub fn region(&self) -> Option<&str> {
        self.0.split_once('-').map(|(_, region)| region)
    }
}

impl Default for LanguageTag {
    fn default() -> Self {
        Self::en_us()
    }
}

impl fmt::Display for LanguageTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<String> for LanguageTag {
    fn from(value: String) -> Self {
        Self::parse(&value)
    }
}

fn is_valid_primary_language(subtag: &str) -> bool {
    (2..=3).contains(&subtag.len()) && subtag.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_valid_region(subtag: &str) -> bool {
    (subtag.len() == 2 && subtag.bytes().all(|b| b.is_ascii_alphabetic()))
        || (subtag.len() == 3 && subtag.bytes().all(|b| b.is_ascii_digit()))
}

fn is_valid_script(subtag: &str) -> bool {
    subtag.len() == 4 && subtag.bytes().all(|b| b.is_ascii_alphabetic())
}

fn find_region_subtag<'a>(
    second: &'a str,
    mut rest: impl Iterator<Item = &'a str>,
) -> Option<String> {
    if is_valid_region(second) {
        return Some(second.to_ascii_uppercase());
    }
    if is_valid_script(second)
        && let Some(third) = rest.next()
        && is_valid_region(third)
    {
        return Some(third.to_ascii_uppercase());
    }
    None
}

/// Borrowed paragraph run input supplied to the proofing pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProofRunInput<'a> {
    /// Run text content.
    pub text: &'a str,
    /// Optional OOXML `w:lang` attribute for this run.
    pub lang: Option<&'a str>,
    /// True when OOXML `w:noProof` suppresses proofing for this run.
    pub no_proof: bool,
}
