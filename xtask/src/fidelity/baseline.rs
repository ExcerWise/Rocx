use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::schema::SchemaCheckResult;
use super::structural::StructuralComparison;
use super::visual::VisualComparison;

/// Schema version for `fixtures/fidelity/baseline.json`.
pub const BASELINE_VERSION: u32 = 1;

/// Threshold and tolerance settings controlling fresh passes and baseline regression checks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThresholdConfig {
    pub ssim_tolerance: f64,
    pub ssim_floor: f64,
    pub text_floor: f64,
    pub worst_tile_ssim_floor: f64,
    pub max_pixel_diff_pct: f64,
    pub max_x_shift_pt: f64,
    pub ignore_page_size_mismatch: bool,
}

impl Default for ThresholdConfig {
    fn default() -> Self {
        Self {
            ssim_tolerance: 0.005,
            ssim_floor: 0.98,
            text_floor: 0.95,
            worst_tile_ssim_floor: 0.70,
            max_pixel_diff_pct: 15.0,
            max_x_shift_pt: 6.0,
            ignore_page_size_mismatch: false,
        }
    }
}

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_sizes_match: Option<bool>,
    pub min_ssim: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_worst_tile_ssim: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_pixel_diff_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_line_x_shift_pt: Option<f64>,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parity_debt: Vec<String>,
    pub duration_ms: u64,
    #[serde(default)]
    pub features: Vec<String>,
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
        page_sizes_match: Some(visual.page_sizes_match),
        min_ssim: visual.min_ssim,
        min_worst_tile_ssim: Some(visual.min_worst_tile_ssim),
        max_pixel_diff_pct: Some(visual.max_pixel_diff_pct),
        max_line_x_shift_pt: Some(visual.max_line_x_shift_pt),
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
    thresholds: &ThresholdConfig,
) -> (CaseVerdict, Vec<String>) {
    let mut reasons = Vec::new();
    check_hard_invariants(visual, structural, &mut reasons);

    if let Some(entry) = baseline {
        check_regression(visual, schema, structural, entry, thresholds, &mut reasons);
        let verdict = if reasons.is_empty() {
            CaseVerdict::Pass
        } else {
            CaseVerdict::Regressed
        };
        return (verdict, reasons);
    }

    check_fresh_thresholds(visual, schema, structural, thresholds, &mut reasons);
    let verdict = if reasons.is_empty() {
        CaseVerdict::Pass
    } else {
        CaseVerdict::Fail
    };
    (verdict, reasons)
}

/// Computes absolute-floor gaps (`parity_debt`) independently of whether a baseline ratchet allows a pass.
pub fn evaluate_parity_debt(
    visual: &VisualComparison,
    schema: Option<&SchemaCheckResult>,
    structural: Option<&StructuralComparison>,
    thresholds: &ThresholdConfig,
) -> Vec<String> {
    let mut debt = Vec::new();
    check_hard_invariants(visual, structural, &mut debt);
    check_fresh_thresholds(visual, schema, structural, thresholds, &mut debt);
    debt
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
    thresholds: &ThresholdConfig,
    reasons: &mut Vec<String>,
) {
    if entry.page_count_match && !visual.page_count_match {
        reasons.push(format!(
            "page count regressed: {} -> {}",
            visual.baseline_pages, visual.roundtrip_pages
        ));
    }
    if !thresholds.ignore_page_size_mismatch
        && entry.page_sizes_match == Some(true)
        && !visual.page_sizes_match
    {
        reasons.push("page size/orientation regressed beyond +/-2 pt tolerance".to_owned());
    }
    let min_allowed = (entry.min_ssim - thresholds.ssim_tolerance).max(-1.0);
    if visual.min_ssim < min_allowed {
        reasons.push(format!(
            "SSIM regressed: {:.4} < {:.4} (baseline {:.4} - tol {:.4})",
            visual.min_ssim, min_allowed, entry.min_ssim, thresholds.ssim_tolerance
        ));
    }
    if let Some(base_tile) = entry.min_worst_tile_ssim {
        let tile_allowed = (base_tile - thresholds.ssim_tolerance).max(-1.0);
        if visual.min_worst_tile_ssim < tile_allowed {
            reasons.push(format!(
                "worst-tile SSIM regressed: {:.4} < {:.4} (baseline {:.4} - tol {:.4})",
                visual.min_worst_tile_ssim, tile_allowed, base_tile, thresholds.ssim_tolerance
            ));
        }
    }
    if let Some(base_pdiff) = entry.max_pixel_diff_pct
        && visual.max_pixel_diff_pct > base_pdiff + 0.5
    {
        reasons.push(format!(
            "pixel diff regressed: {:.3}% > {:.3}%",
            visual.max_pixel_diff_pct,
            base_pdiff + 0.5
        ));
    }
    if let Some(base_shift) = entry.max_line_x_shift_pt
        && visual.max_line_x_shift_pt > base_shift + 3.0
        && visual.max_line_x_shift_pt > thresholds.max_x_shift_pt
    {
        reasons.push(format!(
            "line horizontal shift regressed: {:.2}pt > {:.2}pt",
            visual.max_line_x_shift_pt,
            base_shift + 3.0
        ));
    }
    if visual.zero_text_pages > 0 && entry.min_text_similarity > 0.0 {
        reasons.push(format!(
            "{} page(s) extracted empty text despite non-empty baseline",
            visual.zero_text_pages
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
    thresholds: &ThresholdConfig,
    reasons: &mut Vec<String>,
) {
    if !visual.page_count_match {
        reasons.push(format!(
            "page count mismatch: {} -> {}",
            visual.baseline_pages, visual.roundtrip_pages
        ));
    }
    if !thresholds.ignore_page_size_mismatch && !visual.page_sizes_match {
        reasons.push("page size mismatch exceeds +/-2 pt tolerance".to_owned());
    }
    if visual.min_ssim < thresholds.ssim_floor {
        reasons.push(format!(
            "min SSIM {:.4} below floor {:.4}",
            visual.min_ssim, thresholds.ssim_floor
        ));
    }
    if visual.min_worst_tile_ssim < thresholds.worst_tile_ssim_floor {
        reasons.push(format!(
            "worst-tile SSIM {:.4} below floor {:.4}",
            visual.min_worst_tile_ssim, thresholds.worst_tile_ssim_floor
        ));
    }
    if visual.max_pixel_diff_pct > thresholds.max_pixel_diff_pct {
        reasons.push(format!(
            "max pixel diff {:.3}% exceeds limit {:.3}%",
            visual.max_pixel_diff_pct, thresholds.max_pixel_diff_pct
        ));
    }
    if visual.zero_text_pages > 0 {
        reasons.push(format!(
            "{} page(s) have empty extracted text against non-empty baseline",
            visual.zero_text_pages
        ));
    }
    if visual.min_text_similarity < thresholds.text_floor {
        reasons.push(format!(
            "min text similarity {:.4} below floor {:.4}",
            visual.min_text_similarity, thresholds.text_floor
        ));
    }
    if visual.max_line_x_shift_pt > thresholds.max_x_shift_pt {
        let sample_note = visual
            .shifted_line_samples
            .first()
            .map(|s| {
                format!(
                    " (e.g. p{}/p{} {:.1}pt -> {:.1}pt: {:?})",
                    s.baseline_page,
                    s.roundtrip_page,
                    s.baseline_x_pt,
                    s.roundtrip_x_pt,
                    s.text
                )
            })
            .unwrap_or_default();
        reasons.push(format!(
            "line horizontal shift {:.2}pt exceeds {:.2}pt ({} line(s)){sample_note}",
            visual.max_line_x_shift_pt, thresholds.max_x_shift_pt, visual.shifted_line_count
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
