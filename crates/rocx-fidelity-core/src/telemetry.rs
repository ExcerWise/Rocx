//! Shared PII-free telemetry aggregation and report cell escaping helpers.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use rocx_contracts::TelemetryLogRecord;

const TELEMETRY_FILES: &[&str] = &[
    "fidelity-telemetry.jsonl",
    "fidelity-telemetry.jsonl.1",
    "fidelity-telemetry.jsonl.2",
    "fidelity-telemetry.jsonl.3",
    "fidelity-telemetry.jsonl.4",
];

/// Aggregates PII-free counts by `"{kind}:{code}"` across `fidelity-telemetry.jsonl`
/// and any rotated `.1`..`.4` archives in `log_dir`.
pub fn collect_telemetry_summary(log_dir: &Path) -> Result<BTreeMap<String, u64>, String> {
    let mut summary: BTreeMap<String, u64> = BTreeMap::new();
    for file_name in TELEMETRY_FILES {
        let path = log_dir.join(file_name);
        if !path.is_file() {
            continue;
        }
        let raw = fs::read_to_string(&path)
            .map_err(|err| format!("read telemetry log `{}`: {err}", path.display()))?;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(record) = serde_json::from_str::<TelemetryLogRecord>(trimmed) else {
                continue;
            };
            for entry in record.diagnostics {
                let bucket = format!("{}:{}", entry.kind.as_str(), entry.code);
                let total = summary.entry(bucket).or_insert(0);
                *total = total.saturating_add(u64::from(entry.count));
            }
            if record.overflow_count > 0 {
                let overflow = summary.entry("overflow".to_owned()).or_insert(0);
                *overflow = overflow.saturating_add(u64::from(record.overflow_count));
            }
        }
    }
    Ok(summary)
}

/// Replaces TSV field separators and newlines so cells remain on a single line.
#[must_use]
pub fn sanitize_tsv_cell(raw: &str) -> String {
    raw.replace(['\t', '\r', '\n'], " ")
}

/// Escapes special HTML characters in dynamic strings.
#[must_use]
pub fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests;
