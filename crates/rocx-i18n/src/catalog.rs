use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::{Arc, LazyLock, RwLock};

use rocx_contracts::EngineError;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::desktop_keys::{DESKTOP_EN_KEYS, lookup_desktop_key, lookup_desktop_key_for_locale};
use crate::limits::{
    MAX_CATALOG_KEYS, MAX_INTERPOLATED_BYTES, MAX_INTERPOLATION_PARAMS, MAX_KEY_BYTES,
    MAX_LOCALE_JSON_DEPTH, MAX_PLACEHOLDER_VALUE_BYTES,
};

const MAX_TEMPLATE_BRACE_DEPTH: usize = 8;

/// Errors produced by locale catalog loading and bounded message formatting.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum I18nError {
    /// Error lifted from Layer 0 contract validation.
    #[error(transparent)]
    Contract(#[from] EngineError),
    /// Embedded or supplied locale catalog JSON failed validation.
    #[error("invalid locale catalog `{locale}`: {reason}")]
    InvalidCatalog {
        /// BCP-47 locale tag associated with the invalid catalog.
        locale: &'static str,
        /// Validation failure reason.
        reason: String,
    },
    /// Key lookup, parameter count, placeholder value, or formatted output exceeded configured bounds.
    #[error("i18n limit exceeded: {0}")]
    LimitExceeded(String),
}

impl From<I18nError> for EngineError {
    fn from(err: I18nError) -> Self {
        match err {
            I18nError::Contract(inner) => inner,
            I18nError::InvalidCatalog { locale, reason } => {
                Self::SecurityViolation(format!("invalid locale catalog `{locale}`: {reason}"))
            }
            I18nError::LimitExceeded(msg) => Self::ResourceLimitExceeded(msg),
        }
    }
}

/// Horizontal text and UI chrome direction associated with a [`Locale`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[repr(u8)]
pub enum TextDirection {
    /// Left-to-right UI layout and reading direction.
    #[default]
    Ltr,
    /// Right-to-left UI layout and reading direction.
    Rtl,
}

impl TextDirection {
    /// Returns `true` when the direction is right-to-left.
    #[must_use]
    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::Rtl)
    }

    /// Returns `"ltr"` or `"rtl"`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Ltr => "ltr",
            Self::Rtl => "rtl",
        }
    }
}

// Preserve the original variant order for serialized preferences.
macro_rules! locales {
    ($($(#[$attr:meta])* $variant:ident $tag:literal $name:literal),+ $(,)?) => {
        /// Supported UI language.
        #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[repr(u8)]
        pub enum Locale { $(#[doc = $name] $(#[$attr])* $variant),+ }

        impl Locale {
            /// All shipped catalogs in stable order.
            pub const ALL: [Self; 34] = [$(Self::$variant),+];
            /// Canonical catalog identifier.
            #[must_use]
            pub const fn bcp47_tag(self) -> &'static str {
                match self { $(Self::$variant => $tag),+ }
            }
            /// Language name in its own script.
            #[must_use]
            pub const fn native_name(self) -> &'static str {
                match self { $(Self::$variant => $name),+ }
            }
            /// Choices sorted by native label.
            #[must_use]
            pub fn choices() -> [Self; Self::ALL.len()] {
                let mut choices=Self::ALL;
                choices.sort_by_key(|l| l.native_name());
                choices
            }
        }

        const fn raw_locale_json(locale: Locale) -> &'static str {
            match locale { $(Locale::$variant => include_str!(concat!("../locales/", $tag, ".json"))),+ }
        }
    };
}

locales! {
    Ar "ar" "العربية",
    De "de" "Deutsch",
    #[default]
    En "en" "English",
    Es "es" "Español",
    Fr "fr" "Français",
    He "he" "עברית",
    Hi "hi" "हिन्दी",
    Id "id" "Bahasa Indonesia",
    Ja "ja" "日本語",
    Ko "ko" "한국어",
    Pl "pl" "Polski",
    PtBr "pt-BR" "Português (Brasil)",
    Ru "ru" "Русский",
    Tr "tr" "Türkçe",
    ZhCn "zh-CN" "简体中文",
    Bg "bg" "Български",
    Hr "hr" "Hrvatski",
    Cs "cs" "Čeština",
    Da "da" "Dansk",
    Nl "nl" "Nederlands",
    Et "et" "Eesti",
    Fi "fi" "Suomi",
    El "el" "Ελληνικά",
    Hu "hu" "Magyar",
    Ga "ga" "Gaeilge",
    It "it" "Italiano",
    Lv "lv" "Latviešu",
    Lt "lt" "Lietuvių",
    Mt "mt" "Malti",
    PtPt "pt-PT" "Português (Portugal)",
    Ro "ro" "Română",
    Sk "sk" "Slovenčina",
    Sl "sl" "Slovenščina",
    Sv "sv" "Svenska",
}

impl Locale {
    /// Normalizes a BCP-47 or POSIX locale tag (supporting optional `.codeset` and `@modifier`
    /// suffixes) into one of the shipped locales, falling back to [`Locale::En`] for empty,
    /// malformed, or unsupported tags.
    #[must_use]
    pub fn from_bcp47(tag: &str) -> Self {
        let trimmed = tag.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_KEY_BYTES {
            return Self::En;
        }

        let Some(base) = strip_posix_suffixes(trimmed) else {
            return Self::En;
        };

        let mut parts = base.split(['-', '_']);
        let Some(lang) = parts.next() else {
            return Self::En;
        };
        if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Self::En;
        }

        for subtag in parts.clone() {
            if subtag.is_empty()
                || subtag.len() > 8
                || !subtag.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                return Self::En;
            }
        }

        if lang.eq_ignore_ascii_case("pt") {
            let region = parts.find(|s| s.len() != 4);
            return if region.is_some_and(|r| r.eq_ignore_ascii_case("BR")) {
                Self::PtBr
            } else {
                Self::PtPt
            };
        }
        match_primary_language(lang)
    }

    /// Validates a CLI `--locale` argument (rejecting empty strings, `..` traversal, and
    /// disallowed characters) and normalizes it via [`Self::from_bcp47`].
    #[must_use]
    pub fn parse_cli_tag(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.contains("..")
            || !trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'@'))
        {
            return None;
        }
        Some(Self::from_bcp47(trimmed))
    }

    /// Returns the UI text direction for this locale (`Rtl` for `Ar` and `He`, `Ltr` otherwise).
    #[must_use]
    pub const fn direction(self) -> TextDirection {
        match self {
            Self::Ar | Self::He => TextDirection::Rtl,
            _ => TextDirection::Ltr,
        }
    }
}

impl fmt::Display for Locale {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.bcp47_tag())
    }
}

mod flatten_object;
#[cfg(test)]
use self::flatten_object::cldr_plural_category;
pub(crate) use self::flatten_object::interpolate_template;
pub use self::flatten_object::{
    catalog, clear_all_runtime_locale_overlays, clear_runtime_locale_overlay,
    runtime_locale_overlay, set_runtime_locale_overlay,
};
use self::flatten_object::{
    flatten_overlay_object, match_primary_language, missing_key_result, missing_key_sentinel,
    parse_flattened_catalog, strip_posix_suffixes, validate_format_inputs,
};

/// Runtime localization overlay applying enterprise or custom key overrides atop a [`Catalog`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocaleOverlay {
    entries: BTreeMap<String, String>,
    direction: Option<TextDirection>,
}

impl LocaleOverlay {
    /// Creates an empty [`LocaleOverlay`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets an optional UI text direction override on this overlay.
    #[must_use]
    pub const fn with_direction(mut self, direction: TextDirection) -> Self {
        self.direction = Some(direction);
        self
    }

    /// Returns the optional UI text direction override carried by this overlay.
    #[must_use]
    pub const fn direction(&self) -> Option<TextDirection> {
        self.direction
    }

    /// Inserts or replaces an override `key -> value`, enforcing catalog length and capacity limits.
    pub fn insert(
        &mut self,
        key: impl Into<String>,
        value: impl Into<String>,
    ) -> Result<(), I18nError> {
        let key = key.into();
        let value = value.into();
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return Err(I18nError::LimitExceeded(format!(
                "overlay key length {} is invalid (1..={MAX_KEY_BYTES})",
                key.len()
            )));
        }
        if value.len() > MAX_INTERPOLATED_BYTES {
            return Err(I18nError::LimitExceeded(format!(
                "overlay value for `{key}` exceeds {MAX_INTERPOLATED_BYTES} bytes"
            )));
        }
        if !self.entries.contains_key(&key) && self.entries.len() >= MAX_CATALOG_KEYS {
            return Err(I18nError::LimitExceeded(format!(
                "overlay entry count exceeds {MAX_CATALOG_KEYS}"
            )));
        }
        self.entries.insert(key, value);
        Ok(())
    }

    /// Looks up `key` in this overlay without falling back to a base [`Catalog`].
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return None;
        }
        self.entries.get(key).map(String::as_str)
    }

    /// Returns the number of override entries stored in this overlay.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when this overlay contains no override entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Parses a JSON object (flat or nested) into a bounded [`LocaleOverlay`].
    ///
    /// Supports an optional `"_dir"` metadata field (`"ltr"` or `"rtl"`). Non-string leaf
    /// values and deeply nested objects exceeding `MAX_LOCALE_JSON_DEPTH` are rejected.
    pub fn from_json_str(raw: &str) -> Result<Self, I18nError> {
        let value: Value = serde_json::from_str(raw).map_err(|err| I18nError::InvalidCatalog {
            locale: "overlay",
            reason: err.to_string(),
        })?;
        let Value::Object(root) = value else {
            return Err(I18nError::InvalidCatalog {
                locale: "overlay",
                reason: "root JSON value must be an object".to_owned(),
            });
        };

        let mut overlay = Self::new();
        if let Some(dir_val) = root.get("_dir") {
            let dir = match dir_val.as_str() {
                Some("ltr") => TextDirection::Ltr,
                Some("rtl") => TextDirection::Rtl,
                _ => {
                    return Err(I18nError::InvalidCatalog {
                        locale: "overlay",
                        reason: "`_dir` must be \"ltr\" or \"rtl\"".to_owned(),
                    });
                }
            };
            overlay.direction = Some(dir);
        }

        flatten_overlay_object(&root, "", 1, &mut overlay)?;
        Ok(overlay)
    }
}

/// Parsed, deterministic localization catalog for one [`Locale`] with English and desktop fallbacks.
#[derive(Debug, Clone)]
pub struct Catalog {
    locale: Locale,
    imported: BTreeMap<String, Option<String>>,
    all_keys: BTreeSet<String>,
}

static EN_IMPORTED: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    let parsed = parse_flattened_catalog(Locale::En, raw_locale_json(Locale::En))
        .expect("embedded en.json catalog must parse cleanly");
    parsed
        .into_iter()
        .map(|(k, v)| {
            let text = v.unwrap_or_else(|| panic!("embedded en.json key `{k}` must not be null"));
            (k, text)
        })
        .collect()
});

static CATALOGS: LazyLock<BTreeMap<Locale, Catalog>> = LazyLock::new(|| {
    let mut map = BTreeMap::new();
    for locale in Locale::ALL {
        let catalog = Catalog::from_json_str(locale, raw_locale_json(locale))
            .expect("embedded locale JSON catalog must parse cleanly");
        map.insert(locale, catalog);
    }
    map
});

static RUNTIME_OVERLAYS: LazyLock<RwLock<BTreeMap<Locale, Arc<LocaleOverlay>>>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));

impl Catalog {
    /// Returns the static parsed [`Catalog`] for `locale`.
    #[must_use]
    pub fn for_locale(locale: Locale) -> &'static Self {
        CATALOGS
            .get(&locale)
            .expect("all Locale::ALL entries are initialized in CATALOGS")
    }

    pub(crate) fn from_json_str(locale: Locale, json_src: &str) -> Result<Self, I18nError> {
        let imported = parse_flattened_catalog(locale, json_src)?;
        let mut all_keys = BTreeSet::new();
        for key in imported.keys() {
            all_keys.insert(key.clone());
        }
        for key in EN_IMPORTED.keys() {
            all_keys.insert(key.clone());
        }
        for (key, _) in DESKTOP_EN_KEYS {
            all_keys.insert((*key).to_owned());
        }
        Ok(Self {
            locale,
            imported,
            all_keys,
        })
    }

    /// Returns the catalog's [`Locale`].
    #[must_use]
    pub const fn locale(&self) -> Locale {
        self.locale
    }

    /// Returns the UI text direction for this catalog's locale.
    #[must_use]
    pub const fn direction(&self) -> TextDirection {
        self.locale.direction()
    }

    /// Returns the effective UI text direction, applying any active runtime overlay override.
    #[must_use]
    pub fn effective_direction(&self) -> TextDirection {
        runtime_locale_overlay(self.locale)
            .and_then(|ov| ov.direction())
            .unwrap_or_else(|| self.direction())
    }

    /// Returns the number of non-metadata (`_` keys excluded) entries imported from the locale JSON.
    #[must_use]
    pub fn imported_key_count(&self) -> usize {
        self.imported.len()
    }

    /// Iterates over every resolvable key (imported, English fallback, and desktop-native keys)
    /// in deterministic lexicographical order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.all_keys.iter().map(String::as_str)
    }

    /// Iterates over keys imported from this locale's JSON catalog in deterministic order.
    pub fn imported_keys(&self) -> impl Iterator<Item = &str> {
        self.imported.keys().map(String::as_str)
    }

    /// Resolves `key` against the active locale's imported entries, then `en` imported entries,
    /// then desktop-native English keys (`DESKTOP_EN_KEYS`), without allocating.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        if key.is_empty() || key.len() > MAX_KEY_BYTES {
            return None;
        }
        if let Some(Some(value)) = self.imported.get(key) {
            return Some(value.as_str());
        }
        if self.locale != Locale::En
            && let Some(en_value) = EN_IMPORTED.get(key)
        {
            return Some(en_value.as_str());
        }
        lookup_desktop_key_for_locale(self.locale, key).or_else(|| lookup_desktop_key(key))
    }

    /// Resolves `key` into an owned `String` (checking any active runtime overlay first),
    /// falling back to `??<key>??` when missing.
    #[must_use]
    pub fn translate(&self, key: &str) -> String {
        let overlay = runtime_locale_overlay(self.locale);
        if let Some(value) = self.lookup_with_overlay(key, overlay.as_deref()) {
            return value.to_owned();
        }
        missing_key_sentinel(key)
    }

    /// Formats `key` using single-pass non-recursive placeholder interpolation bounded by
    /// `MAX_INTERPOLATION_PARAMS`, `MAX_PLACEHOLDER_VALUE_BYTES`, and `MAX_INTERPOLATED_BYTES`,
    /// checking any active runtime overlay first.
    pub fn format(&self, key: &str, params: &[(&str, &str)]) -> Result<String, I18nError> {
        let overlay = runtime_locale_overlay(self.locale);
        self.format_with_overlay(key, params, overlay.as_deref())
    }

    /// Resolves `key` checking `overlay` first, then falling back to [`Self::get`].
    #[must_use]
    pub fn lookup_with_overlay<'a>(
        &'a self,
        key: &str,
        overlay: Option<&'a LocaleOverlay>,
    ) -> Option<&'a str> {
        if let Some(ov) = overlay
            && let Some(value) = ov.get(key)
        {
            return Some(value);
        }
        self.get(key)
    }

    /// Formats `key` using `overlay` (when present) before falling back to this catalog.
    pub fn format_with_overlay(
        &self,
        key: &str,
        params: &[(&str, &str)],
        overlay: Option<&LocaleOverlay>,
    ) -> Result<String, I18nError> {
        validate_format_inputs(key, params)?;
        let Some(template) = self.lookup_with_overlay(key, overlay) else {
            return missing_key_result(key);
        };
        interpolate_template(template, self.locale, params, MAX_INTERPOLATED_BYTES)
    }
}

#[cfg(test)]
mod tests;
