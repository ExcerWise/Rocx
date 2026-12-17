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

/// Supported UI localization catalog identifier (15 Apache-2.0 locales).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[repr(u8)]
pub enum Locale {
    /// Arabic (`ar`, RTL).
    Ar,
    /// German (`de`, LTR).
    De,
    /// English (`en`, LTR, default fallback).
    #[default]
    En,
    /// Spanish (`es`, LTR).
    Es,
    /// French (`fr`, LTR).
    Fr,
    /// Hebrew (`he`, RTL).
    He,
    /// Hindi (`hi`, LTR).
    Hi,
    /// Indonesian (`id`, LTR).
    Id,
    /// Japanese (`ja`, LTR).
    Ja,
    /// Korean (`ko`, LTR).
    Ko,
    /// Polish (`pl`, LTR).
    Pl,
    /// Portuguese (Brazil) (`pt-BR`, LTR).
    PtBr,
    /// Russian (`ru`, LTR).
    Ru,
    /// Turkish (`tr`, LTR).
    Tr,
    /// Simplified Chinese (`zh-CN`, LTR).
    ZhCn,
}

impl Locale {
    /// Every shipped locale in deterministic enum order.
    pub const ALL: [Self; 15] = [
        Self::Ar,
        Self::De,
        Self::En,
        Self::Es,
        Self::Fr,
        Self::He,
        Self::Hi,
        Self::Id,
        Self::Ja,
        Self::Ko,
        Self::Pl,
        Self::PtBr,
        Self::Ru,
        Self::Tr,
        Self::ZhCn,
    ];

    /// Returns the canonical BCP-47 tag matching the locale catalog filename.
    #[must_use]
    pub const fn bcp47_tag(self) -> &'static str {
        match self {
            Self::Ar => "ar",
            Self::De => "de",
            Self::En => "en",
            Self::Es => "es",
            Self::Fr => "fr",
            Self::He => "he",
            Self::Hi => "hi",
            Self::Id => "id",
            Self::Ja => "ja",
            Self::Ko => "ko",
            Self::Pl => "pl",
            Self::PtBr => "pt-BR",
            Self::Ru => "ru",
            Self::Tr => "tr",
            Self::ZhCn => "zh-CN",
        }
    }

    /// Normalizes a BCP-47 or POSIX locale tag (supporting optional `.codeset` and `@modifier`
    /// suffixes) into one of the 15 shipped locales, falling back to [`Locale::En`] for empty,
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

        for subtag in parts {
            if subtag.is_empty()
                || subtag.len() > 8
                || !subtag.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                return Self::En;
            }
        }

        match_primary_language(lang)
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

fn is_valid_posix_suffix(suffix: &str) -> bool {
    !suffix.is_empty()
        && suffix.len() <= 32
        && suffix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn strip_posix_suffixes(trimmed: &str) -> Option<&str> {
    let before_mod = match trimmed.split_once('@') {
        Some((prefix, modifier)) => {
            if !is_valid_posix_suffix(modifier) {
                return None;
            }
            prefix
        }
        None => trimmed,
    };

    match before_mod.split_once('.') {
        Some((base, codeset)) => is_valid_posix_suffix(codeset).then_some(base),
        None => Some(before_mod),
    }
}

fn match_primary_language(lang: &str) -> Locale {
    if lang.eq_ignore_ascii_case("ar") {
        Locale::Ar
    } else if lang.eq_ignore_ascii_case("de") {
        Locale::De
    } else if lang.eq_ignore_ascii_case("es") {
        Locale::Es
    } else if lang.eq_ignore_ascii_case("fr") {
        Locale::Fr
    } else if lang.eq_ignore_ascii_case("he") || lang.eq_ignore_ascii_case("iw") {
        Locale::He
    } else if lang.eq_ignore_ascii_case("hi") {
        Locale::Hi
    } else if lang.eq_ignore_ascii_case("id") || lang.eq_ignore_ascii_case("in") {
        Locale::Id
    } else if lang.eq_ignore_ascii_case("ja") {
        Locale::Ja
    } else if lang.eq_ignore_ascii_case("ko") {
        Locale::Ko
    } else if lang.eq_ignore_ascii_case("pl") {
        Locale::Pl
    } else if lang.eq_ignore_ascii_case("pt") {
        Locale::PtBr
    } else if lang.eq_ignore_ascii_case("ru") {
        Locale::Ru
    } else if lang.eq_ignore_ascii_case("tr") {
        Locale::Tr
    } else if lang.eq_ignore_ascii_case("zh") {
        Locale::ZhCn
    } else {
        Locale::En
    }
}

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

fn flatten_overlay_object(
    object: &serde_json::Map<String, Value>,
    prefix: &str,
    depth: usize,
    overlay: &mut LocaleOverlay,
) -> Result<(), I18nError> {
    if depth > MAX_LOCALE_JSON_DEPTH {
        return Err(I18nError::InvalidCatalog {
            locale: "overlay",
            reason: format!("JSON nesting depth exceeded {MAX_LOCALE_JSON_DEPTH}"),
        });
    }

    for (raw_key, val) in object {
        if raw_key.starts_with('_') {
            continue;
        }
        let full_key = if prefix.is_empty() {
            raw_key.clone()
        } else {
            format!("{prefix}.{raw_key}")
        };
        if full_key.len() > MAX_KEY_BYTES {
            return Err(I18nError::LimitExceeded(format!(
                "overlay key `{full_key}` exceeds {MAX_KEY_BYTES} bytes"
            )));
        }
        match val {
            Value::Object(child) => flatten_overlay_object(child, &full_key, depth + 1, overlay)?,
            Value::String(text) => overlay.insert(full_key, text.clone())?,
            other => {
                return Err(I18nError::InvalidCatalog {
                    locale: "overlay",
                    reason: format!("unsupported leaf value for `{full_key}`: {other}"),
                });
            }
        }
    }
    Ok(())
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

/// Returns the static parsed [`Catalog`] for `locale`.
#[must_use]
pub fn catalog(locale: Locale) -> &'static Catalog {
    Catalog::for_locale(locale)
}

static RUNTIME_OVERLAYS: LazyLock<RwLock<BTreeMap<Locale, Arc<LocaleOverlay>>>> =
    LazyLock::new(|| RwLock::new(BTreeMap::new()));

/// Registers or replaces the process-wide runtime [`LocaleOverlay`] for `locale`.
pub fn set_runtime_locale_overlay(locale: Locale, overlay: Arc<LocaleOverlay>) {
    if let Ok(mut guard) = RUNTIME_OVERLAYS.write() {
        guard.insert(locale, overlay);
    }
}

/// Removes any process-wide runtime [`LocaleOverlay`] registered for `locale`.
pub fn clear_runtime_locale_overlay(locale: Locale) {
    if let Ok(mut guard) = RUNTIME_OVERLAYS.write() {
        guard.remove(&locale);
    }
}

/// Removes all process-wide runtime [`LocaleOverlay`] entries.
pub fn clear_all_runtime_locale_overlays() {
    if let Ok(mut guard) = RUNTIME_OVERLAYS.write() {
        guard.clear();
    }
}

/// Returns the active process-wide runtime [`LocaleOverlay`] for `locale`, if registered.
#[must_use]
pub fn runtime_locale_overlay(locale: Locale) -> Option<Arc<LocaleOverlay>> {
    RUNTIME_OVERLAYS
        .read()
        .ok()
        .and_then(|guard| guard.get(&locale).cloned())
}

impl Catalog {
    /// Returns the static parsed [`Catalog`] for `locale`.
    #[must_use]
    pub fn for_locale(locale: Locale) -> &'static Self {
        CATALOGS
            .get(&locale)
            .expect("all 15 Locale::ALL entries are initialized in CATALOGS")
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

fn missing_key_sentinel(key: &str) -> String {
    if key.len() > MAX_KEY_BYTES {
        "??<key-too-long>??".to_owned()
    } else {
        format!("??{key}??")
    }
}

fn missing_key_result(key: &str) -> Result<String, I18nError> {
    if 4usize.saturating_add(key.len()) > MAX_INTERPOLATED_BYTES {
        return Err(I18nError::LimitExceeded(format!(
            "missing-key sentinel exceeds {MAX_INTERPOLATED_BYTES} bytes"
        )));
    }
    Ok(format!("??{key}??"))
}

fn validate_format_inputs(key: &str, params: &[(&str, &str)]) -> Result<(), I18nError> {
    if key.len() > MAX_KEY_BYTES {
        return Err(I18nError::LimitExceeded(format!(
            "key length {} exceeds {MAX_KEY_BYTES} bytes",
            key.len()
        )));
    }
    if params.len() > MAX_INTERPOLATION_PARAMS {
        return Err(I18nError::LimitExceeded(format!(
            "parameter count {} exceeds {MAX_INTERPOLATION_PARAMS}",
            params.len()
        )));
    }
    for (name, value) in params {
        if name.len() > MAX_KEY_BYTES {
            return Err(I18nError::LimitExceeded(format!(
                "parameter name length {} exceeds {MAX_KEY_BYTES} bytes",
                name.len()
            )));
        }
        if value.len() > MAX_PLACEHOLDER_VALUE_BYTES {
            return Err(I18nError::LimitExceeded(format!(
                "placeholder `{name}` length {} exceeds {MAX_PLACEHOLDER_VALUE_BYTES} bytes",
                value.len()
            )));
        }
    }
    Ok(())
}

pub(crate) fn interpolate_template(
    template: &str,
    locale: Locale,
    params: &[(&str, &str)],
    max_bytes: usize,
) -> Result<String, I18nError> {
    let mut out = String::with_capacity(template.len().min(max_bytes));
    interpolate_into(&mut out, template, locale, params, max_bytes, 0, None)?;
    Ok(out)
}

fn interpolate_into(
    out: &mut String,
    template: &str,
    locale: Locale,
    params: &[(&str, &str)],
    max_bytes: usize,
    depth: usize,
    count_text: Option<&str>,
) -> Result<(), I18nError> {
    let bytes = template.as_bytes();
    let mut cursor = 0usize;

    while cursor < bytes.len() {
        let Some(rel_special) = find_next_special(&bytes[cursor..], count_text.is_some()) else {
            push_checked(out, &template[cursor..], max_bytes)?;
            break;
        };
        let special_idx = cursor + rel_special;
        push_checked(out, &template[cursor..special_idx], max_bytes)?;

        if bytes[special_idx] == b'#' {
            if let Some(count) = count_text {
                push_checked(out, count, max_bytes)?;
            }
            cursor = special_idx + 1;
            continue;
        }

        let Some(brace_end) = find_matching_brace(bytes, special_idx) else {
            push_checked(out, "{", max_bytes)?;
            cursor = special_idx + 1;
            continue;
        };

        let inner = &template[special_idx + 1..brace_end];
        let full = &template[special_idx..=brace_end];
        append_placeholder_or_plural(out, inner, full, locale, params, max_bytes, depth)?;
        cursor = brace_end + 1;
    }

    Ok(())
}

fn find_next_special(slice: &[u8], expand_hash: bool) -> Option<usize> {
    slice
        .iter()
        .position(|&b| b == b'{' || (expand_hash && b == b'#'))
}

fn append_placeholder_or_plural(
    out: &mut String,
    inner: &str,
    full: &str,
    locale: Locale,
    params: &[(&str, &str)],
    max_bytes: usize,
    depth: usize,
) -> Result<(), I18nError> {
    if !inner.contains(',') && !inner.contains('{') {
        if let Some(value) = lookup_param(params, inner) {
            return push_checked(out, value, max_bytes);
        }
        return push_checked(out, full, max_bytes);
    }

    if depth < MAX_TEMPLATE_BRACE_DEPTH
        && try_append_plural(out, inner, locale, params, max_bytes, depth)?
    {
        return Ok(());
    }
    push_checked(out, full, max_bytes)
}

fn push_checked(out: &mut String, piece: &str, max_bytes: usize) -> Result<(), I18nError> {
    if out.len().saturating_add(piece.len()) > max_bytes {
        return Err(I18nError::LimitExceeded(format!(
            "interpolated output exceeds {max_bytes} bytes"
        )));
    }
    out.push_str(piece);
    Ok(())
}

fn lookup_param<'a>(params: &[(&str, &'a str)], name: &str) -> Option<&'a str> {
    params
        .iter()
        .rev()
        .find(|(param_name, _)| *param_name == name)
        .map(|(_, value)| *value)
}

fn find_matching_brace(bytes: &[u8], open_idx: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut idx = open_idx + 1;
    while idx < bytes.len() {
        match bytes[idx] {
            b'{' => {
                depth += 1;
                if depth > MAX_TEMPLATE_BRACE_DEPTH {
                    return None;
                }
            }
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
        idx += 1;
    }
    None
}

fn try_append_plural(
    out: &mut String,
    inner: &str,
    locale: Locale,
    params: &[(&str, &str)],
    max_bytes: usize,
    depth: usize,
) -> Result<bool, I18nError> {
    let Some((var_raw, rest)) = inner.split_once(',') else {
        return Ok(false);
    };
    let Some((kind_raw, branches_raw)) = rest.split_once(',') else {
        return Ok(false);
    };
    if kind_raw.trim() != "plural" {
        return Ok(false);
    }

    let Some(val_raw) = lookup_param(params, var_raw.trim()) else {
        return Ok(false);
    };
    let Ok(count) = val_raw.trim().parse::<i64>() else {
        return Ok(false);
    };
    let Some(branches) = parse_plural_branches(branches_raw) else {
        return Ok(false);
    };
    let Some(selected) = select_plural_branch(&branches, locale, count) else {
        return Ok(false);
    };

    let count_text = count.to_string();
    interpolate_into(
        out,
        selected,
        locale,
        params,
        max_bytes,
        depth + 1,
        Some(&count_text),
    )?;
    Ok(true)
}

fn parse_plural_branches(branches_raw: &str) -> Option<Vec<(&str, &str)>> {
    let mut branches = Vec::new();
    let bytes = branches_raw.as_bytes();
    let mut cursor = 0usize;

    while cursor < bytes.len() {
        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() {
            break;
        }

        let selector_start = cursor;
        while cursor < bytes.len() && !bytes[cursor].is_ascii_whitespace() && bytes[cursor] != b'{'
        {
            cursor += 1;
        }
        let selector = branches_raw[selector_start..cursor].trim();
        if selector.is_empty() {
            return None;
        }

        while cursor < bytes.len() && bytes[cursor].is_ascii_whitespace() {
            cursor += 1;
        }
        if cursor >= bytes.len() || bytes[cursor] != b'{' {
            return None;
        }

        let body_start = cursor + 1;
        let body_end = find_matching_brace(bytes, cursor)?;
        branches.push((selector, &branches_raw[body_start..body_end]));
        cursor = body_end + 1;
    }

    Some(branches)
}

fn select_plural_branch<'a>(
    branches: &[(&'a str, &'a str)],
    locale: Locale,
    count: i64,
) -> Option<&'a str> {
    let exact = format!("={count}");
    if let Some((_, text)) = branches.iter().find(|(sel, _)| *sel == exact) {
        return Some(*text);
    }

    let category = cldr_plural_category(locale, count);
    if let Some((_, text)) = branches.iter().find(|(sel, _)| *sel == category) {
        return Some(*text);
    }

    branches
        .iter()
        .find(|(sel, _)| *sel == "other")
        .map(|(_, text)| *text)
}

fn cldr_plural_category(locale: Locale, count: i64) -> &'static str {
    let n = count.unsigned_abs();
    match locale {
        Locale::Ar => arabic_plural_category(n),
        Locale::He => hebrew_plural_category(n),
        Locale::Pl => polish_plural_category(n),
        Locale::Ru => russian_plural_category(n),
        Locale::Fr | Locale::Hi | Locale::PtBr => {
            if n <= 1 {
                "one"
            } else {
                "other"
            }
        }
        Locale::Id | Locale::Ja | Locale::Ko | Locale::ZhCn => "other",
        Locale::De | Locale::En | Locale::Es | Locale::Tr => {
            if n == 1 {
                "one"
            } else {
                "other"
            }
        }
    }
}

fn hebrew_plural_category(n: u64) -> &'static str {
    match n {
        1 => "one",
        2 => "two",
        _ => "other",
    }
}

fn arabic_plural_category(n: u64) -> &'static str {
    match n {
        0 => "zero",
        1 => "one",
        2 => "two",
        _ => {
            let mod100 = n % 100;
            if (3..=10).contains(&mod100) {
                "few"
            } else if (11..=99).contains(&mod100) {
                "many"
            } else {
                "other"
            }
        }
    }
}

fn polish_plural_category(n: u64) -> &'static str {
    if n == 1 {
        return "one";
    }
    let mod10 = n % 10;
    let mod100 = n % 100;
    if (2..=4).contains(&mod10) && !(12..=14).contains(&mod100) {
        "few"
    } else {
        "many"
    }
}

fn russian_plural_category(n: u64) -> &'static str {
    let mod10 = n % 10;
    let mod100 = n % 100;
    if mod10 == 1 && mod100 != 11 {
        "one"
    } else if (2..=4).contains(&mod10) && !(12..=14).contains(&mod100) {
        "few"
    } else {
        "many"
    }
}

fn parse_flattened_catalog(
    locale: Locale,
    json_src: &str,
) -> Result<BTreeMap<String, Option<String>>, I18nError> {
    let value: Value = serde_json::from_str(json_src).map_err(|err| I18nError::InvalidCatalog {
        locale: locale.bcp47_tag(),
        reason: err.to_string(),
    })?;

    let Value::Object(root) = value else {
        return Err(I18nError::InvalidCatalog {
            locale: locale.bcp47_tag(),
            reason: "root JSON value must be an object".to_owned(),
        });
    };

    let mut out = BTreeMap::new();
    flatten_object(locale, &root, "", 1, &mut out)?;
    Ok(out)
}

fn flatten_object(
    locale: Locale,
    object: &serde_json::Map<String, Value>,
    prefix: &str,
    depth: usize,
    out: &mut BTreeMap<String, Option<String>>,
) -> Result<(), I18nError> {
    if depth > MAX_LOCALE_JSON_DEPTH {
        return Err(I18nError::InvalidCatalog {
            locale: locale.bcp47_tag(),
            reason: format!("JSON nesting depth exceeded {MAX_LOCALE_JSON_DEPTH}"),
        });
    }

    for (raw_key, val) in object {
        if raw_key.starts_with('_') {
            continue;
        }
        let full_key = if prefix.is_empty() {
            raw_key.clone()
        } else {
            format!("{prefix}.{raw_key}")
        };
        if full_key.len() > MAX_KEY_BYTES {
            return Err(I18nError::InvalidCatalog {
                locale: locale.bcp47_tag(),
                reason: format!("key `{full_key}` exceeds {MAX_KEY_BYTES} bytes"),
            });
        }

        match val {
            Value::Object(child) => flatten_object(locale, child, &full_key, depth + 1, out)?,
            Value::String(text) => {
                insert_leaf_checked(locale, out, full_key, Some(text.clone()))?;
            }
            Value::Null => insert_leaf_checked(locale, out, full_key, None)?,
            other => {
                return Err(I18nError::InvalidCatalog {
                    locale: locale.bcp47_tag(),
                    reason: format!("unsupported leaf value for `{full_key}`: {other}"),
                });
            }
        }
    }

    Ok(())
}

fn insert_leaf_checked(
    locale: Locale,
    out: &mut BTreeMap<String, Option<String>>,
    key: String,
    value: Option<String>,
) -> Result<(), I18nError> {
    if out.len() >= MAX_CATALOG_KEYS && !out.contains_key(&key) {
        return Err(I18nError::InvalidCatalog {
            locale: locale.bcp47_tag(),
            reason: format!("catalog key count exceeds {MAX_CATALOG_KEYS}"),
        });
    }
    if let Some(ref text) = value
        && text.len() > MAX_INTERPOLATED_BYTES
    {
        return Err(I18nError::InvalidCatalog {
            locale: locale.bcp47_tag(),
            reason: format!("value for `{key}` exceeds {MAX_INTERPOLATED_BYTES} bytes"),
        });
    }
    out.insert(key, value);
    Ok(())
}

const fn raw_locale_json(locale: Locale) -> &'static str {
    match locale {
        Locale::Ar => include_str!("../locales/ar.json"),
        Locale::De => include_str!("../locales/de.json"),
        Locale::En => include_str!("../locales/en.json"),
        Locale::Es => include_str!("../locales/es.json"),
        Locale::Fr => include_str!("../locales/fr.json"),
        Locale::He => include_str!("../locales/he.json"),
        Locale::Hi => include_str!("../locales/hi.json"),
        Locale::Id => include_str!("../locales/id.json"),
        Locale::Ja => include_str!("../locales/ja.json"),
        Locale::Ko => include_str!("../locales/ko.json"),
        Locale::Pl => include_str!("../locales/pl.json"),
        Locale::PtBr => include_str!("../locales/pt-BR.json"),
        Locale::Ru => include_str!("../locales/ru.json"),
        Locale::Tr => include_str!("../locales/tr.json"),
        Locale::ZhCn => include_str!("../locales/zh-CN.json"),
    }
}

#[cfg(test)]
mod tests;
