//! Baseline ratchets, result models, and mode-specific evaluation rules for PDF fidelity.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use rocx_fidelity_core::schema::SchemaCheckResult;
use rocx_fidelity_core::visual::VisualComparison;
use serde::{Deserialize, Serialize};

use crate::args::PdfFidelityOptions;
use crate::pipeline::PdfSandboxOutcome;
use crate::text_metrics::{FirstImportTextComparison, TextRoundtripComparison};
use crate::traits::PdfTraits;

/// Schema version for `fixtures/fidelity/pdf-baseline.json`.
pub const PDF_BASELINE_VERSION: u32 = 1;

/// Evaluation verdict for one `(fixture, engine, mode)` execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PdfCaseVerdict {
    Pass,
    Skipped,
    Fail,
    Regressed,
}

impl PdfCaseVerdict {
    /// Short lowercase label matching `report.tsv` conventions.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Skipped => "skipped",
            Self::Fail => "fail",
            Self::Regressed => "regressed",
        }
    }

    /// Returns `true` when the case is non-failing (`pass` or `skipped`).
    #[must_use]
    pub const fn is_ok(self) -> bool {
        matches!(self, Self::Pass | Self::Skipped)
    }
}

/// Threshold settings for PDF fidelity evaluation and ratchet checks.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfThresholds {
    pub ssim_floor: f64,
    pub ssim_tolerance: f64,
    pub worst_tile_ssim_floor: f64,
    pub max_pixel_diff_pct: f64,
    pub text_floor: f64,
    pub first_import_text_floor: f64,
    pub max_x_shift_pt: f64,
    pub ignore_page_size_mismatch: bool,
}

impl PdfThresholds {
    /// Extracts thresholds from parsed CLI options.
    #[must_use]
    pub const fn from_opts(opts: &PdfFidelityOptions) -> Self {
        Self {
            ssim_floor: opts.ssim_floor,
            ssim_tolerance: opts.ssim_tolerance,
            worst_tile_ssim_floor: opts.worst_tile_ssim_floor,
            max_pixel_diff_pct: opts.max_pixel_diff_pct,
            text_floor: opts.text_floor,
            first_import_text_floor: opts.first_import_text_floor,
            max_x_shift_pt: opts.max_x_shift_pt,
            ignore_page_size_mismatch: opts.ignore_page_size_mismatch,
        }
    }
}

/// Ratchet baseline entry recorded per `"{fixture_id}::{engine}::{mode}"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PdfBaselineEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_count_match: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_sizes_match: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_ssim: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_worst_tile_ssim: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_pixel_diff_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_line_x_shift_pt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_text_similarity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_import_token_dice: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_import_ordered_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roundtrip_exact_match: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roundtrip_object_markers_match: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema_errors: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_outcome: Option<PdfSandboxOutcome>,
}

/// Tracked PDF fidelity ratchet baseline file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfBaselineFile {
    pub version: u32,
    pub entries: BTreeMap<String, PdfBaselineEntry>,
}

impl Default for PdfBaselineFile {
    fn default() -> Self {
        Self {
            version: PDF_BASELINE_VERSION,
            entries: BTreeMap::new(),
        }
    }
}

/// Full outcome of one PDF fidelity test case.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfCaseResult {
    pub key: String,
    pub fixture: String,
    pub engine: String,
    pub mode: String,
    pub verdict: PdfCaseVerdict,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parity_debt: Vec<String>,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country_code: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub traits: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf_traits: Option<PdfTraits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_outcome: Option<PdfSandboxOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<VisualComparison>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_import_text: Option<FirstImportTextComparison>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_roundtrip: Option<TextRoundtripComparison>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<SchemaCheckResult>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docx_invariants_ok: Option<bool>,
}

/// Loads `pdf-baseline.json` when present or returns an empty baseline.
pub fn load_pdf_baseline(path: &Path, explicit: bool) -> Result<PdfBaselineFile, String> {
    if !path.is_file() {
        if explicit {
            return Err(format!("baseline file not found: {}", path.display()));
        }
        return Ok(PdfBaselineFile::default());
    }
    let bytes =
        fs::read(path).map_err(|err| format!("read baseline `{}`: {err}", path.display()))?;
    let parsed: PdfBaselineFile = serde_json::from_slice(&bytes)
        .map_err(|err| format!("parse baseline `{}`: {err}", path.display()))?;
    if parsed.version != PDF_BASELINE_VERSION {
        return Err(format!(
            "unsupported pdf baseline version {} (expected {PDF_BASELINE_VERSION})",
            parsed.version
        ));
    }
    Ok(parsed)
}

/// Writes `baseline` deterministically as pretty JSON.
pub fn save_pdf_baseline(path: &Path, baseline: &PdfBaselineFile) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("create baseline dir `{}`: {err}", parent.display()))?;
    }
    let mut json = serde_json::to_string_pretty(baseline)
        .map_err(|err| format!("serialize pdf baseline: {err}"))?;
    json.push('\n');
    fs::write(path, json).map_err(|err| format!("write baseline `{}`: {err}", path.display()))
}

/// Builds a baseline entry from a completed case result.
#[must_use]
pub fn baseline_entry_from_case(case: &PdfCaseResult) -> Option<PdfBaselineEntry> {
    if case.verdict == PdfCaseVerdict::Skipped {
        return None;
    }
    let mut entry = PdfBaselineEntry::default();
    if let Some(vis) = &case.visual {
        entry.page_count_match = Some(vis.page_count_match);
        entry.page_sizes_match = Some(vis.page_sizes_match);
        entry.min_ssim = Some(vis.min_ssim);
        entry.min_worst_tile_ssim = Some(vis.min_worst_tile_ssim);
        entry.max_pixel_diff_pct = Some(vis.max_pixel_diff_pct);
        entry.max_line_x_shift_pt = Some(vis.max_line_x_shift_pt);
        entry.min_text_similarity = Some(vis.min_text_similarity);
    }
    if let Some(first) = &case.first_import_text {
        entry.first_import_token_dice = Some(first.token_dice);
        entry.first_import_ordered_ratio = Some(first.ordered_match_ratio);
    }
    if let Some(rt) = &case.text_roundtrip {
        entry.roundtrip_exact_match = Some(rt.exact_match);
        entry.roundtrip_object_markers_match = Some(rt.object_markers_match);
    }
    if let Some(s) = &case.schema {
        entry.schema_errors = Some(s.roundtrip_errors);
    }
    entry.sandbox_outcome = case.sandbox_outcome;
    Some(entry)
}

/// Evaluates visual parity / DOCX interop metrics against floors or a ratchet entry.
#[must_use]
pub fn evaluate_visual(
    visual: &VisualComparison,
    scanned_baseline: bool,
    baseline: Option<&PdfBaselineEntry>,
    th: &PdfThresholds,
) -> (PdfCaseVerdict, Vec<String>, Vec<String>) {
    let debt = check_visual_floors(visual, scanned_baseline, th);
    let Some(entry) = baseline else {
        let verdict = if debt.is_empty() {
            PdfCaseVerdict::Pass
        } else {
            PdfCaseVerdict::Fail
        };
        return (verdict, debt.clone(), debt);
    };

    let mut reasons = Vec::new();
    if entry.page_count_match == Some(true) && !visual.page_count_match {
        reasons.push(format!(
            "page count regressed: {} -> {}",
            visual.baseline_pages, visual.roundtrip_pages
        ));
    }
    if !th.ignore_page_size_mismatch
        && entry.page_sizes_match == Some(true)
        && !visual.page_sizes_match
    {
        reasons.push(format_page_size_mismatch(
            "page size/orientation regressed beyond +/-2 pt",
            visual,
        ));
    }
    if let Some(base_ssim) = entry.min_ssim
        && visual.min_ssim < (base_ssim - th.ssim_tolerance).max(-1.0)
    {
        reasons.push(format!(
            "SSIM regressed: {:.4} < {:.4}",
            visual.min_ssim,
            base_ssim - th.ssim_tolerance
        ));
    }
    if let Some(base_tile) = entry.min_worst_tile_ssim
        && visual.min_worst_tile_ssim < (base_tile - th.ssim_tolerance).max(-1.0)
    {
        reasons.push(format!(
            "worst-tile SSIM regressed: {:.4} < {:.4}",
            visual.min_worst_tile_ssim,
            base_tile - th.ssim_tolerance
        ));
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
        && visual.max_line_x_shift_pt > th.max_x_shift_pt
    {
        reasons.push(format!(
            "line X-shift regressed: {:.2}pt > {:.2}pt",
            visual.max_line_x_shift_pt,
            base_shift + 3.0
        ));
    }
    if !scanned_baseline
        && let Some(base_text) = entry.min_text_similarity
        && visual.min_text_similarity + 0.01 < base_text
    {
        reasons.push(format!(
            "text similarity regressed: {:.4} < {:.4}",
            visual.min_text_similarity, base_text
        ));
    }
    if !scanned_baseline && visual.zero_text_pages > 0 {
        reasons.push(format!(
            "{} page(s) extracted empty text despite non-empty baseline",
            visual.zero_text_pages
        ));
    }
    let verdict = if reasons.is_empty() {
        PdfCaseVerdict::Pass
    } else {
        PdfCaseVerdict::Regressed
    };
    (verdict, reasons, debt)
}

fn check_visual_floors(
    visual: &VisualComparison,
    scanned_baseline: bool,
    th: &PdfThresholds,
) -> Vec<String> {
    let mut reasons = Vec::new();
    if visual.baseline_render_suspect && !scanned_baseline {
        reasons.push("baseline PDF rendered blank despite non-empty text".to_owned());
    }
    if !visual.page_count_match {
        reasons.push(format!(
            "page count mismatch: {} -> {}",
            visual.baseline_pages, visual.roundtrip_pages
        ));
    }
    if !th.ignore_page_size_mismatch && !visual.page_sizes_match {
        reasons.push(format_page_size_mismatch(
            "page size mismatch exceeds +/-2 pt tolerance",
            visual,
        ));
    }
    if visual.min_ssim < th.ssim_floor {
        reasons.push(format!(
            "min SSIM {:.4} below floor {:.4}",
            visual.min_ssim, th.ssim_floor
        ));
    }
    if visual.min_worst_tile_ssim < th.worst_tile_ssim_floor {
        reasons.push(format!(
            "worst-tile SSIM {:.4} below floor {:.4}",
            visual.min_worst_tile_ssim, th.worst_tile_ssim_floor
        ));
    }
    if visual.max_pixel_diff_pct > th.max_pixel_diff_pct {
        reasons.push(format!(
            "max pixel diff {:.3}% exceeds {:.3}%",
            visual.max_pixel_diff_pct, th.max_pixel_diff_pct
        ));
    }
    if !scanned_baseline {
        if visual.zero_text_pages > 0 {
            reasons.push(format!(
                "{} page(s) have empty extracted text against non-empty baseline",
                visual.zero_text_pages
            ));
        }
        if visual.min_text_similarity < th.text_floor {
            reasons.push(format!(
                "min text similarity {:.4} below floor {:.4}",
                visual.min_text_similarity, th.text_floor
            ));
        }
    }
    if visual.max_line_x_shift_pt > th.max_x_shift_pt {
        reasons.push(format!(
            "line X-shift {:.2}pt exceeds {:.2}pt",
            visual.max_line_x_shift_pt, th.max_x_shift_pt
        ));
    }
    reasons
}

fn format_page_size_mismatch(prefix: &str, visual: &VisualComparison) -> String {
    if let Some(page) = visual.pages.iter().find(|p| p.size_mismatch) {
        format!(
            "{prefix} (first mismatch: page {} {}x{} -> {}x{} px)",
            page.page_index + 1,
            page.baseline_width,
            page.baseline_height,
            page.roundtrip_width,
            page.roundtrip_height
        )
    } else {
        prefix.to_owned()
    }
}

/// Evaluates first-import text fidelity against floors or a ratchet entry.
#[must_use]
pub fn evaluate_first_import_text(
    cmp: &FirstImportTextComparison,
    baseline: Option<&PdfBaselineEntry>,
    th: &PdfThresholds,
) -> (PdfCaseVerdict, Vec<String>, Vec<String>) {
    if cmp.scanned_baseline {
        return (PdfCaseVerdict::Pass, Vec::new(), Vec::new());
    }
    let mut debt = Vec::new();
    if cmp.token_dice < th.first_import_text_floor {
        debt.push(format!(
            "first-import Dice {:.4} below floor {:.4}",
            cmp.token_dice, th.first_import_text_floor
        ));
    }
    if cmp.ordered_match_ratio < th.first_import_text_floor {
        debt.push(format!(
            "ordered reading-order ratio {:.4} below floor {:.4}",
            cmp.ordered_match_ratio, th.first_import_text_floor
        ));
    }
    let Some(entry) = baseline else {
        let verdict = if debt.is_empty() {
            PdfCaseVerdict::Pass
        } else {
            PdfCaseVerdict::Fail
        };
        return (verdict, debt.clone(), debt);
    };
    let mut reasons = Vec::new();
    if let Some(base_dice) = entry.first_import_token_dice
        && cmp.token_dice + 0.01 < base_dice
    {
        reasons.push(format!(
            "first-import Dice regressed: {:.4} < {:.4}",
            cmp.token_dice, base_dice
        ));
    }
    if let Some(base_ord) = entry.first_import_ordered_ratio
        && cmp.ordered_match_ratio + 0.01 < base_ord
    {
        reasons.push(format!(
            "reading-order ratio regressed: {:.4} < {:.4}",
            cmp.ordered_match_ratio, base_ord
        ));
    }
    let verdict = if reasons.is_empty() {
        PdfCaseVerdict::Pass
    } else {
        PdfCaseVerdict::Regressed
    };
    (verdict, reasons, debt)
}

/// Evaluates closed-loop PDF text round-trip survival.
#[must_use]
pub fn evaluate_text_roundtrip(
    cmp: &TextRoundtripComparison,
    baseline: Option<&PdfBaselineEntry>,
) -> (PdfCaseVerdict, Vec<String>, Vec<String>) {
    let mut debt = Vec::new();
    if !cmp.exact_match {
        let detail = cmp
            .first_diff_excerpt
            .as_deref()
            .unwrap_or("normalized text changed");
        debt.push(format!("roundtrip text changed: {detail}"));
    }
    if !cmp.object_markers_match {
        debt.push(format!(
            "roundtrip object markers changed: {} -> {}",
            cmp.first_import_object_markers, cmp.reload_object_markers
        ));
    }
    let Some(entry) = baseline else {
        let verdict = if debt.is_empty() {
            PdfCaseVerdict::Pass
        } else {
            PdfCaseVerdict::Fail
        };
        return (verdict, debt.clone(), debt);
    };
    let mut reasons = Vec::new();
    if entry.roundtrip_exact_match == Some(true) && !cmp.exact_match {
        reasons.push("roundtrip text regressed from exact match".to_owned());
    }
    if entry.roundtrip_object_markers_match == Some(true) && !cmp.object_markers_match {
        reasons.push(format!(
            "roundtrip object markers regressed: {} -> {}",
            cmp.first_import_object_markers, cmp.reload_object_markers
        ));
    }
    let verdict = if reasons.is_empty() {
        PdfCaseVerdict::Pass
    } else {
        PdfCaseVerdict::Regressed
    };
    (verdict, reasons, debt)
}

/// Evaluates DOCX export package invariants and OOXML schema validation.
#[must_use]
pub fn evaluate_docx_schema(
    invariants_ok: bool,
    invariant_err: Option<&str>,
    schema: Option<&SchemaCheckResult>,
    baseline: Option<&PdfBaselineEntry>,
) -> (PdfCaseVerdict, Vec<String>, Vec<String>) {
    let mut debt = Vec::new();
    if !invariants_ok {
        debt.push(format!(
            "docx invariants failed: {}",
            invariant_err.unwrap_or("unknown")
        ));
    }
    if let Some(s) = schema
        && s.roundtrip_errors > 0
    {
        debt.push(format!("{} OOXML schema error(s)", s.roundtrip_errors));
    }
    let Some(entry) = baseline else {
        let verdict = if debt.is_empty() {
            PdfCaseVerdict::Pass
        } else {
            PdfCaseVerdict::Fail
        };
        return (verdict, debt.clone(), debt);
    };
    let mut reasons = Vec::new();
    if !invariants_ok {
        reasons.push(format!(
            "docx invariants failed: {}",
            invariant_err.unwrap_or("unknown")
        ));
    }
    if let (Some(base_errs), Some(s)) = (entry.schema_errors, schema)
        && s.roundtrip_errors > base_errs
    {
        reasons.push(format!(
            "OOXML schema errors increased: {} > {base_errs}",
            s.roundtrip_errors
        ));
    }
    let verdict = if reasons.is_empty() {
        PdfCaseVerdict::Pass
    } else {
        PdfCaseVerdict::Regressed
    };
    (verdict, reasons, debt)
}

/// Evaluates OS-sandbox stability & containment outcomes.
#[must_use]
pub fn evaluate_sandbox_stress(
    outcome: PdfSandboxOutcome,
    detail: Option<&str>,
    baseline: Option<&PdfBaselineEntry>,
) -> (PdfCaseVerdict, Vec<String>) {
    let is_contained = matches!(
        outcome,
        PdfSandboxOutcome::Ok
            | PdfSandboxOutcome::Encrypted
            | PdfSandboxOutcome::LimitExceeded
            | PdfSandboxOutcome::UnsupportedOrCorrupt
    );
    if !is_contained {
        let msg = detail.unwrap_or("sandbox failure");
        return (
            PdfCaseVerdict::Fail,
            vec![format!("{}: {msg}", outcome.as_str())],
        );
    }
    if let Some(entry) = baseline
        && entry.sandbox_outcome == Some(PdfSandboxOutcome::Ok)
        && outcome != PdfSandboxOutcome::Ok
    {
        return (
            PdfCaseVerdict::Regressed,
            vec![format!(
                "sandbox outcome regressed: ok -> {}",
                outcome.as_str()
            )],
        );
    }
    (PdfCaseVerdict::Pass, Vec::new())
}

#[cfg(test)]
mod tests;
