use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::schema::SchemaCheckResult;
use super::structural::StructuralComparison;
use super::visual::VisualComparison;

/// Schema version for `fixtures/fidelity/baseline.json`.
pub const BASELINE_VERSION: u32 = 1;

/// Tracked ratchet baseline file mapping `"{fixture}::{engine}::{mode}"` to expected bounds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BaselineFile {
    pub version: u32,
    pub entries: BTreeMap<String, BaselineEntry>,
}

impl Default for BaselineFile {
    fn default() -> Self {
        Self {
            version: BASELINE_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

/// Recorded baseline metrics for one fixture/engine/mode case.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BaselineEntry {
    pub page_count_match: bool,
    pub min_ssim: f64,
    pub all_text_match: bool,
    pub min_text_similarity: f64,
    pub new_schema_errors: usize,
    pub missing_parts: usize,
    pub changed_media_parts: usize,
}

/// Evaluation verdict for one test case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaseVerdict {
    Pass,
    Skipped,
    Fail,
    Regressed,
}

impl CaseVerdict {
    /// Short lowercase label for TSV and HTML output.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Skipped => "skipped",
            Self::Fail => "fail",
            Self::Regressed => "regressed",
        }
    }

    /// Returns `true` when the case counts as passing (non-failing).
    pub const fn is_ok(self) -> bool {
        matches!(self, Self::Pass | Self::Skipped)
    }
}

/// Full outcome of one `(fixture, engine, mode)` execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaseResult {
    pub key: String,
    pub fixture: String,
    pub engine: String,
    pub mode: String,
    pub verdict: CaseVerdict,
    pub reasons: Vec<String>,
    pub duration_ms: u64,
    pub visual: Option<VisualComparison>,
    pub schema: Option<SchemaCheckResult>,
    pub structural: Option<StructuralComparison>,
}

/// Loads `baseline.json` if it exists, or returns an empty baseline.
pub fn load_baseline(path: &Path, explicit: bool) -> Result<BaselineFile, String> {
    if !path.is_file() {
        if explicit {
            return Err(format!("baseline file not found: {}", path.display()));
        }
        return Ok(BaselineFile::default());
    }
    let bytes =
        fs::read(path).map_err(|err| format!("read baseline `{}`: {err}", path.display()))?;
    let parsed: BaselineFile = serde_json::from_slice(&bytes)
        .map_err(|err| format!("parse baseline `{}`: {err}", path.display()))?;
    if parsed.version != BASELINE_VERSION {
        return Err(format!(
            "unsupported baseline version {} (expected {BASELINE_VERSION})",
            parsed.version
        ));
    }
    Ok(parsed)
}

/// Writes `baseline` deterministically as pretty-printed JSON.
pub fn save_baseline(path: &Path, baseline: &BaselineFile) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("create baseline dir `{}`: {err}", parent.display()))?;
    }
    let mut json = serde_json::to_string_pretty(baseline)
        .map_err(|err| format!("serialize baseline: {err}"))?;
    json.push('\n');
    fs::write(path, json).map_err(|err| format!("write baseline `{}`: {err}", path.display()))
}

/// Builds a baseline entry from observed metrics when visual comparison succeeded.
pub fn entry_from_case(case: &CaseResult) -> Option<BaselineEntry> {
    let visual = case.visual.as_ref()?;
    let (new_schema_errors, missing_parts, changed_media_parts) = extract_counts(case);
    Some(BaselineEntry {
        page_count_match: visual.page_count_match,
        min_ssim: visual.min_ssim,
        all_text_match: visual.all_text_match,
        min_text_similarity: visual.min_text_similarity,
        new_schema_errors,
        missing_parts,
        changed_media_parts,
    })
}

fn extract_counts(case: &CaseResult) -> (usize, usize, usize) {
    let schema_errs = case.schema.as_ref().map_or(0, |s| s.new_errors);
    let missing_parts = case
        .structural
        .as_ref()
        .map_or(0, |s| s.retention.missing_parts.len());
    let changed_media = case
        .structural
        .as_ref()
        .map_or(0, |s| s.retention.changed_media_parts.len());
    (schema_errs, missing_parts, changed_media)
}

/// Evaluates observed metrics against an optional baseline entry (ratchet model).
pub fn evaluate_metrics(
    visual: &VisualComparison,
    schema: Option<&SchemaCheckResult>,
    structural: Option<&StructuralComparison>,
    baseline: Option<&BaselineEntry>,
    ssim_tolerance: f64,
    ssim_floor: f64,
) -> (CaseVerdict, Vec<String>) {
    let mut reasons = Vec::new();
    check_hard_invariants(visual, structural, &mut reasons);

    if let Some(entry) = baseline {
        check_regression(visual, schema, structural, entry, ssim_tolerance, &mut reasons);
        let verdict = if reasons.is_empty() {
            CaseVerdict::Pass
        } else {
            CaseVerdict::Regressed
        };
        return (verdict, reasons);
    }

    check_fresh_thresholds(visual, schema, structural, ssim_floor, &mut reasons);
    let verdict = if reasons.is_empty() {
        CaseVerdict::Pass
    } else {
        CaseVerdict::Fail
    };
    (verdict, reasons)
}

fn check_hard_invariants(
    visual: &VisualComparison,
    structural: Option<&StructuralComparison>,
    reasons: &mut Vec<String>,
) {
    if visual.baseline_render_suspect {
        reasons.push("baseline PDF contains a blank page despite non-empty text (check fonts or engine render)".to_owned());
    }
    if let Some(st) = structural
        && let Some(ooxml) = &st.ooxml
        && !ooxml.invariants_ok
    {
        reasons.push(format!(
            "package invariants failed: {}",
            ooxml.invariant_error.as_deref().unwrap_or("unknown")
        ));
    }
}

fn check_regression(
    visual: &VisualComparison,
    schema: Option<&SchemaCheckResult>,
    structural: Option<&StructuralComparison>,
    entry: &BaselineEntry,
    ssim_tolerance: f64,
    reasons: &mut Vec<String>,
) {
    if entry.page_count_match && !visual.page_count_match {
        reasons.push(format!(
            "page count regressed: {} -> {}",
            visual.baseline_pages, visual.roundtrip_pages
        ));
    }
    let min_allowed = (entry.min_ssim - ssim_tolerance).max(0.0);
    if visual.min_ssim < min_allowed {
        reasons.push(format!(
            "SSIM regressed: {:.4} < {:.4} (baseline {:.4} - tol {:.4})",
            visual.min_ssim, min_allowed, entry.min_ssim, ssim_tolerance
        ));
    }
    if entry.all_text_match && !visual.all_text_match {
        reasons.push("extracted page text regressed from exact match".to_owned());
    } else if visual.min_text_similarity + 0.01 < entry.min_text_similarity {
        reasons.push(format!(
            "text similarity regressed: {:.4} < {:.4}",
            visual.min_text_similarity, entry.min_text_similarity
        ));
    }
    let new_schema = schema.map_or(0, |s| s.new_errors);
    if new_schema > entry.new_schema_errors {
        reasons.push(format!(
            "new schema errors increased: {new_schema} > {}",
            entry.new_schema_errors
        ));
    }
    if let Some(st) = structural {
        let missing = st.retention.missing_parts.len();
        if missing > entry.missing_parts {
            reasons.push(format!(
                "missing zip parts increased: {missing} > {}",
                entry.missing_parts
            ));
        }
        let changed_media = st.retention.changed_media_parts.len();
        if changed_media > entry.changed_media_parts {
            reasons.push(format!(
                "changed media parts increased: {changed_media} > {}",
                entry.changed_media_parts
            ));
        }
    }
}

fn check_fresh_thresholds(
    visual: &VisualComparison,
    schema: Option<&SchemaCheckResult>,
    structural: Option<&StructuralComparison>,
    ssim_floor: f64,
    reasons: &mut Vec<String>,
) {
    if !visual.page_count_match {
        reasons.push(format!(
            "page count mismatch: {} -> {}",
            visual.baseline_pages, visual.roundtrip_pages
        ));
    }
    if visual.min_ssim < ssim_floor {
        reasons.push(format!(
            "min SSIM {:.4} below floor {:.4}",
            visual.min_ssim, ssim_floor
        ));
    }
    if let Some(s) = schema
        && s.new_errors > 0
    {
        reasons.push(format!("{} new schema error(s)", s.new_errors));
    }
    if let Some(st) = structural {
        if !st.retention.missing_parts.is_empty() {
            reasons.push(format!(
                "{} missing zip part(s)",
                st.retention.missing_parts.len()
            ));
        }
        if !st.retention.changed_media_parts.is_empty() {
            reasons.push(format!(
                "{} changed media part(s)",
                st.retention.changed_media_parts.len()
            ));
        }
    }
}
