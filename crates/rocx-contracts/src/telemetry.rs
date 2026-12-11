#![forbid(unsafe_code)]

//! Closed, PII-free fidelity diagnostic counters and telemetry log record types.
//!
//! By construction, these types never accept file paths, filenames, usernames,
//! hostnames, document text, titles, authors, font paths, or URLs.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Schema version for JSONL entries written to `<logs>/fidelity-telemetry.jsonl`.
pub const TELEMETRY_SCHEMA_VERSION: u32 = 1;

/// Maximum distinct `(kind, code)` diagnostic keys retained per [`FidelityDiagnostics`] batch.
pub const MAX_DIAGNOSTIC_KEYS: usize = 64;

const MAX_CODE_LEN: usize = 48;
const MAX_FORMAT_LEN: usize = 16;

/// Categorized fidelity downgrades, unsupported features, and font fallback events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FidelityDiagnosticKind {
    UnsupportedXmlElement,
    UnsupportedFillPattern,
    UnsupportedBorderStyle,
    UnsupportedEmbeddedMedia,
    FontOutlineFallbackSynthesized,
    FontOutlineFallbackVariable,
    FontOutlineFallbackUnsubsettable,
    MissingMediaRelationship,
    UnsupportedChartKind,
    UnsupportedShapePreset,
    TextFallbackDropped,
}

impl FidelityDiagnosticKind {
    /// Canonical lowercase snake_case identifier for aggregation and display.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedXmlElement => "unsupported_xml_element",
            Self::UnsupportedFillPattern => "unsupported_fill_pattern",
            Self::UnsupportedBorderStyle => "unsupported_border_style",
            Self::UnsupportedEmbeddedMedia => "unsupported_embedded_media",
            Self::FontOutlineFallbackSynthesized => "font_outline_fallback_synthesized",
            Self::FontOutlineFallbackVariable => "font_outline_fallback_variable",
            Self::FontOutlineFallbackUnsubsettable => "font_outline_fallback_unsubsettable",
            Self::MissingMediaRelationship => "missing_media_relationship",
            Self::UnsupportedChartKind => "unsupported_chart_kind",
            Self::UnsupportedShapePreset => "unsupported_shape_preset",
            Self::TextFallbackDropped => "text_fallback_dropped",
        }
    }
}

/// High-level operation emitting a [`TelemetryLogRecord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TelemetryOperation {
    Convert,
    PdfExport,
    Paint,
}

/// Single sanitized diagnostic bucket recorded during import, layout, paint, or PDF export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FidelityDiagnosticEntry {
    pub kind: FidelityDiagnosticKind,
    pub code: String,
    pub count: u32,
}

/// Bounded collection of PII-free fidelity diagnostic counts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FidelityDiagnostics {
    buckets: BTreeMap<(FidelityDiagnosticKind, String), u32>,
    overflow_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct WireFidelityDiagnostics {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    entries: Vec<FidelityDiagnosticEntry>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    overflow_count: u32,
}

const fn is_zero_u32(val: &u32) -> bool {
    *val == 0
}

impl Serialize for FidelityDiagnostics {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        WireFidelityDiagnostics {
            entries: self.entries(),
            overflow_count: self.overflow_count,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for FidelityDiagnostics {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = WireFidelityDiagnostics::deserialize(deserializer)?;
        let mut out = Self::new();
        out.overflow_count = wire.overflow_count;
        for entry in wire.entries {
            out.record_sanitized(&entry.code, entry.kind, entry.count);
        }
        Ok(out)
    }
}

impl FidelityDiagnostics {
    /// Creates an empty [`FidelityDiagnostics`] collector.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` when zero diagnostics and zero overflow events were recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buckets.is_empty() && self.overflow_count == 0
    }

    /// Returns the number of dropped-key overflow events above [`MAX_DIAGNOSTIC_KEYS`].
    #[must_use]
    pub const fn overflow_count(&self) -> u32 {
        self.overflow_count
    }

    /// Records a single occurrence of `(kind, static_code)`.
    pub fn record(&mut self, kind: FidelityDiagnosticKind, static_code: &'static str) {
        self.record_count(kind, static_code, 1);
    }

    /// Records `count` occurrences of `(kind, static_code)`.
    pub fn record_count(
        &mut self,
        kind: FidelityDiagnosticKind,
        static_code: &'static str,
        count: u32,
    ) {
        self.record_sanitized(static_code, kind, count);
    }

    fn record_sanitized(&mut self, raw_code: &str, kind: FidelityDiagnosticKind, count: u32) {
        if count == 0 {
            return;
        }
        let code = sanitize_static_code(raw_code);
        let key = (kind, code);
        if let Some(existing) = self.buckets.get_mut(&key) {
            *existing = existing.saturating_add(count);
            return;
        }
        if self.buckets.len() >= MAX_DIAGNOSTIC_KEYS {
            self.overflow_count = self.overflow_count.saturating_add(count);
            return;
        }
        self.buckets.insert(key, count);
    }

    /// Merges all buckets and overflow counts from `other` into `self`.
    pub fn merge(&mut self, other: &Self) {
        for ((kind, code), count) in &other.buckets {
            self.record_sanitized(code, *kind, *count);
        }
        self.overflow_count = self.overflow_count.saturating_add(other.overflow_count);
    }

    /// Returns deterministic entries sorted by `(kind, code)`.
    #[must_use]
    pub fn entries(&self) -> Vec<FidelityDiagnosticEntry> {
        self.buckets
            .iter()
            .map(|((kind, code), count)| FidelityDiagnosticEntry {
                kind: *kind,
                code: code.clone(),
                count: *count,
            })
            .collect()
    }

    /// Returns the total event count across all buckets plus overflow.
    #[must_use]
    pub fn total_events(&self) -> u64 {
        let bucket_sum: u64 = self.buckets.values().map(|&c| u64::from(c)).sum();
        bucket_sum.saturating_add(u64::from(self.overflow_count))
    }
}

/// PII-free structured telemetry line persisted as JSONL inside `<profile>/logs/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelemetryLogRecord {
    pub schema_version: u32,
    pub timestamp_utc: String,
    pub app_version: String,
    pub operation: TelemetryOperation,
    pub source_format: String,
    pub target_format: String,
    pub page_count: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<FidelityDiagnosticEntry>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub overflow_count: u32,
}

impl TelemetryLogRecord {
    /// Builds a sanitized [`TelemetryLogRecord`] containing zero document identifiers or paths.
    #[must_use]
    pub fn new(
        operation: TelemetryOperation,
        source_format: &str,
        target_format: &str,
        page_count: usize,
        diagnostics: &FidelityDiagnostics,
    ) -> Self {
        Self {
            schema_version: TELEMETRY_SCHEMA_VERSION,
            timestamp_utc: utc_timestamp_now(),
            app_version: sanitize_static_code(env!("CARGO_PKG_VERSION")),
            operation,
            source_format: sanitize_format_token(source_format),
            target_format: sanitize_format_token(target_format),
            page_count: u32::try_from(page_count).unwrap_or(u32::MAX),
            diagnostics: diagnostics.entries(),
            overflow_count: diagnostics.overflow_count(),
        }
    }
}

/// Restricts diagnostic code identifiers strictly to lowercase ASCII `[a-z0-9_-]`.
#[must_use]
pub fn sanitize_static_code(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_CODE_LEN));
    for ch in raw.chars() {
        if out.len() >= MAX_CODE_LEN {
            break;
        }
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() || matches!(lower, '_' | '-') {
            out.push(lower);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "unknown".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn sanitize_format_token(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_FORMAT_LEN));
    for ch in raw.chars() {
        if out.len() >= MAX_FORMAT_LEN {
            break;
        }
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_alphanumeric() {
            out.push(lower);
        }
    }
    if out.is_empty() {
        "unknown".to_owned()
    } else {
        out
    }
}

/// Returns current UTC timestamp formatted as `YYYY-MM-DDTHH:MM:SSZ`.
#[must_use]
pub fn utc_timestamp_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format_unix_secs_utc(secs)
}

/// Formats UTC epoch seconds deterministically without external date crates.
#[must_use]
pub fn format_unix_secs_utc(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86_400) as i64;
    let rem = epoch_secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

// Howard Hinnant's Euclidean affine civil calendar algorithm (epoch 1970-01-01).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = i64::from(yoe) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_keys_and_saturates_counts_and_merges_cleanly() {
        let mut diag = FidelityDiagnostics::new();
        assert!(diag.is_empty());

        diag.record(FidelityDiagnosticKind::FontOutlineFallbackVariable, "Variable_Font");
        diag.record(FidelityDiagnosticKind::FontOutlineFallbackVariable, "variable_font");
        diag.record_count(FidelityDiagnosticKind::UnsupportedFillPattern, "pct35", 4);
        assert_eq!(diag.entries().len(), 2);
        assert_eq!(diag.total_events(), 6);

        let mut extra = FidelityDiagnostics::new();
        for idx in 0..70 {
            let code: &'static str = Box::leak(format!("elem_{idx}").into_boxed_str());
            extra.record(FidelityDiagnosticKind::UnsupportedXmlElement, code);
        }
        assert_eq!(extra.entries().len(), MAX_DIAGNOSTIC_KEYS);
        assert_eq!(extra.overflow_count(), 6);

        diag.merge(&extra);
        assert_eq!(diag.entries().len(), MAX_DIAGNOSTIC_KEYS);
        assert!(diag.overflow_count() >= 8);
    }

    #[test]
    fn sanitizes_codes_formats_timestamps_and_serializes_without_pii() {
        assert_eq!(sanitize_static_code("W:AltChunk/Bad Path!"), "w_altchunk_bad_path");
        assert_eq!(sanitize_static_code("   "), "unknown");
        assert_eq!(format_unix_secs_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_unix_secs_utc(1_700_000_000), "2023-11-14T22:13:20Z");

        let mut diag = FidelityDiagnostics::new();
        diag.record(FidelityDiagnosticKind::UnsupportedChartKind, "surface3d_chart");
        let record = TelemetryLogRecord::new(
            TelemetryOperation::PdfExport,
            "DOCX",
            "pdf",
            12,
            &diag,
        );
        let json = serde_json::to_string(&record).expect("serialize");
        let reparsed: TelemetryLogRecord = serde_json::from_str(&json).expect("roundtrip");
        assert_eq!(reparsed, record);
        assert_eq!(reparsed.source_format, "docx");
        assert_eq!(reparsed.target_format, "pdf");

        let diag_json = serde_json::to_string(&diag).expect("diag serialize");
        let diag_back: FidelityDiagnostics =
            serde_json::from_str(&diag_json).expect("diag roundtrip");
        assert_eq!(diag_back, diag);
    }
}
