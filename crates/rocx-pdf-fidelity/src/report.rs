//! JSON, TSV, and self-contained HTML report generation with trait clustering and telemetry.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::Path;

use rocx_fidelity_core::telemetry::{escape_html, sanitize_tsv_cell};
use serde::{Deserialize, Serialize};

use crate::baseline::{PdfCaseResult, PdfCaseVerdict};

/// Per-trait (script, structure, country) aggregated pass/fail stats.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TraitClusterSummary {
    pub trait_tag: String,
    pub total: usize,
    pub passed: usize,
    pub failed: usize,
    pub regressed: usize,
    pub skipped: usize,
    pub pass_rate_pct: f64,
    pub mean_min_ssim: f64,
}

/// Top-level JSON report emitted to `<output>/report.json`.
#[derive(Debug, Clone, Serialize)]
pub struct PdfFidelityReport {
    pub total_cases: usize,
    pub passed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub regressed: usize,
    pub parity_debt_cases: usize,
    pub mode_counts: BTreeMap<String, BTreeMap<String, usize>>,
    pub sandbox_outcomes: BTreeMap<String, usize>,
    pub trait_clusters: Vec<TraitClusterSummary>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub telemetry_summary: BTreeMap<String, u64>,
    pub cases: Vec<PdfCaseResult>,
}

/// Writes `report.json`, `report.tsv`, and `index.html` into `output_dir`.
pub fn write_pdf_reports(
    output_dir: &Path,
    cases: &[PdfCaseResult],
    telemetry_summary: &BTreeMap<String, u64>,
) -> Result<PdfFidelityReport, String> {
    fs::create_dir_all(output_dir)
        .map_err(|err| format!("create report dir `{}`: {err}", output_dir.display()))?;
    let report = build_pdf_report(cases, telemetry_summary);

    let json_path = output_dir.join("report.json");
    if cases.len() > 2_000 {
        let file = File::create(&json_path)
            .map_err(|err| format!("create `{}`: {err}", json_path.display()))?;
        let mut writer = BufWriter::new(file);
        serde_json::to_writer(&mut writer, &report)
            .map_err(|err| format!("serialize report.json: {err}"))?;
        writer
            .write_all(b"\n")
            .map_err(|err| format!("write `{}`: {err}", json_path.display()))?;
    } else {
        let mut json = serde_json::to_string_pretty(&report)
            .map_err(|err| format!("serialize report.json: {err}"))?;
        json.push('\n');
        fs::write(&json_path, json)
            .map_err(|err| format!("write `{}`: {err}", json_path.display()))?;
    }

    let tsv_path = output_dir.join("report.tsv");
    fs::write(&tsv_path, render_pdf_tsv(cases))
        .map_err(|err| format!("write `{}`: {err}", tsv_path.display()))?;

    let html_path = output_dir.join("index.html");
    fs::write(&html_path, render_pdf_html(&report))
        .map_err(|err| format!("write `{}`: {err}", html_path.display()))?;

    Ok(report)
}

/// Aggregates case verdicts, per-mode counts, sandbox outcomes, and trait clusters.
#[must_use]
pub fn build_pdf_report(
    cases: &[PdfCaseResult],
    telemetry_summary: &BTreeMap<String, u64>,
) -> PdfFidelityReport {
    let mut passed = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut regressed = 0usize;
    let mut parity_debt_cases = 0usize;
    let mut mode_counts: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
    let mut sandbox_outcomes: BTreeMap<String, usize> = BTreeMap::new();

    for case in cases {
        match case.verdict {
            PdfCaseVerdict::Pass => {
                passed += 1;
                if !case.parity_debt.is_empty() {
                    parity_debt_cases += 1;
                }
            }
            PdfCaseVerdict::Skipped => skipped += 1,
            PdfCaseVerdict::Fail => failed += 1,
            PdfCaseVerdict::Regressed => regressed += 1,
        }
        *mode_counts
            .entry(case.mode.clone())
            .or_default()
            .entry(case.verdict.as_str().to_owned())
            .or_insert(0) += 1;
        if case.mode == "sandbox-stress"
            && let Some(outcome) = case.sandbox_outcome
        {
            *sandbox_outcomes
                .entry(outcome.as_str().to_owned())
                .or_insert(0) += 1;
        }
    }

    PdfFidelityReport {
        total_cases: cases.len(),
        passed,
        skipped,
        failed,
        regressed,
        parity_debt_cases,
        mode_counts,
        sandbox_outcomes,
        trait_clusters: aggregate_trait_clusters(cases),
        telemetry_summary: telemetry_summary.clone(),
        cases: cases.to_vec(),
    }
}

#[derive(Default)]
struct ClusterAcc {
    total: usize,
    passed: usize,
    failed: usize,
    regressed: usize,
    skipped: usize,
    ssim_sum: f64,
    ssim_count: usize,
}

/// Groups case outcomes by trait tag, sorted by failures descending.
#[must_use]
pub fn aggregate_trait_clusters(cases: &[PdfCaseResult]) -> Vec<TraitClusterSummary> {
    let mut map: BTreeMap<&str, ClusterAcc> = BTreeMap::new();
    for case in cases {
        for tag in &case.traits {
            let acc = map.entry(tag.as_str()).or_default();
            acc.total += 1;
            match case.verdict {
                PdfCaseVerdict::Pass => acc.passed += 1,
                PdfCaseVerdict::Fail => acc.failed += 1,
                PdfCaseVerdict::Regressed => acc.regressed += 1,
                PdfCaseVerdict::Skipped => acc.skipped += 1,
            }
            if let Some(vis) = &case.visual {
                acc.ssim_sum += vis.min_ssim;
                acc.ssim_count += 1;
            }
        }
    }
    let mut out: Vec<TraitClusterSummary> = map
        .into_iter()
        .map(|(tag, acc)| {
            let eval = acc.total.saturating_sub(acc.skipped);
            let pass_rate_pct = if eval == 0 {
                0.0
            } else {
                (acc.passed as f64) * 100.0 / (eval as f64)
            };
            let mean_min_ssim = if acc.ssim_count == 0 {
                0.0
            } else {
                acc.ssim_sum / (acc.ssim_count as f64)
            };
            TraitClusterSummary {
                trait_tag: tag.to_owned(),
                total: acc.total,
                passed: acc.passed,
                failed: acc.failed,
                regressed: acc.regressed,
                skipped: acc.skipped,
                pass_rate_pct,
                mean_min_ssim,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        (b.failed + b.regressed)
            .cmp(&(a.failed + a.regressed))
            .then_with(|| b.total.cmp(&a.total))
            .then_with(|| a.trait_tag.cmp(&b.trait_tag))
    });
    out
}

/// Renders TSV preserving all standard `fidelity_history.py` columns plus PDF-specific fields.
#[must_use]
pub fn render_pdf_tsv(cases: &[PdfCaseResult]) -> String {
    let mut out = String::from(
        "fixture\tengine\tmode\tstatus\tpages_base\tpages_rt\tsize_match\tmin_ssim\t\
         worst_tile_ssim\tmax_pixel_diff_pct\tmin_text_sim\tzero_text_pages\t\
         new_schema_errs\tsemantic_diffs\tmissing_parts\tduration_ms\treason\t\
         max_x_shift_pt\tparity_debt\tfirst_import_text_sim\tordered_text_ratio\t\
         roundtrip_text_match\tsandbox_outcome\ttraits\tobject_markers_match\n",
    );
    for case in cases {
        let (pb, pr, smatch, ssim, tile_ssim, pdiff, tsim, ztext, xshift) = match &case.visual {
            Some(v) => (
                v.baseline_pages.to_string(),
                v.roundtrip_pages.to_string(),
                v.page_sizes_match.to_string(),
                format!("{:.4}", v.min_ssim),
                format!("{:.4}", v.min_worst_tile_ssim),
                format!("{:.3}", v.max_pixel_diff_pct),
                format!("{:.4}", v.min_text_similarity),
                v.zero_text_pages.to_string(),
                format!("{:.2}", v.max_line_x_shift_pt),
            ),
            None => (
                "-".to_owned(),
                "-".to_owned(),
                "-".to_owned(),
                "-".to_owned(),
                "-".to_owned(),
                "-".to_owned(),
                "-".to_owned(),
                "-".to_owned(),
                "-".to_owned(),
            ),
        };
        let schema_errs = case
            .schema
            .as_ref()
            .map_or("-".to_owned(), |s| s.roundtrip_errors.to_string());
        let first_sim = case
            .first_import_text
            .as_ref()
            .map_or("-".to_owned(), |f| format!("{:.4}", f.token_dice));
        let ordered_sim = case
            .first_import_text
            .as_ref()
            .map_or("-".to_owned(), |f| format!("{:.4}", f.ordered_match_ratio));
        let rt_match = case
            .text_roundtrip
            .as_ref()
            .map_or("-".to_owned(), |r| r.exact_match.to_string());
        let obj_markers_match = case
            .text_roundtrip
            .as_ref()
            .map_or("-".to_owned(), |r| r.object_markers_match.to_string());
        let sb_outcome = case
            .sandbox_outcome
            .map_or("-".to_owned(), |s| s.as_str().to_owned());
        let reason = sanitize_tsv_cell(&case.reasons.join("; "));
        let debt = sanitize_tsv_cell(&case.parity_debt.join("; "));
        let traits = sanitize_tsv_cell(&case.traits.join(","));

        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t-\t-\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            sanitize_tsv_cell(&case.fixture),
            sanitize_tsv_cell(&case.engine),
            sanitize_tsv_cell(&case.mode),
            case.verdict.as_str(),
            pb,
            pr,
            smatch,
            ssim,
            tile_ssim,
            pdiff,
            tsim,
            ztext,
            schema_errs,
            case.duration_ms,
            reason,
            xshift,
            debt,
            first_sim,
            ordered_sim,
            rt_match,
            sb_outcome,
            traits,
            obj_markers_match
        ));
    }
    out
}

/// Renders a self-contained HTML dashboard with trait clusters, telemetry, and expandable diffs.
#[must_use]
pub fn render_pdf_html(report: &PdfFidelityReport) -> String {
    const LARGE_THRESHOLD: usize = 5_000;
    const NONPASS_CAP: usize = 2_000;

    let mut rows = String::new();
    let cap_banner = if report.cases.len() > LARGE_THRESHOLD {
        let mut shown = 0usize;
        for case in &report.cases {
            if !case.verdict.is_ok() {
                rows.push_str(&render_html_row(case));
                shown += 1;
                if shown >= NONPASS_CAP {
                    break;
                }
            }
        }
        format!(
            "<p><strong>Large corpus note:</strong> Showing {shown} non-passing case(s) out of {} total; see <code>report.tsv</code> and <code>results.jsonl</code>.</p>",
            report.cases.len()
        )
    } else {
        for case in &report.cases {
            rows.push_str(&render_html_row(case));
        }
        String::new()
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Rocx PDF Fidelity Report</title>
<style>
  body {{ font-family: system-ui, -apple-system, Segoe UI, sans-serif; margin: 24px; color: #1f2937; background: #f8fafc; }}
  h1 {{ margin: 0 0 12px 0; font-size: 22px; }}
  h2 {{ margin: 18px 0 8px 0; font-size: 16px; }}
  .summary {{ display: flex; gap: 12px; margin-bottom: 18px; flex-wrap: wrap; }}
  .card {{ background: #fff; border: 1px solid #e2e8f0; border-radius: 6px; padding: 10px 14px; min-width: 110px; }}
  .card strong {{ display: block; font-size: 20px; }}
  table {{ width: 100%; border-collapse: collapse; background: #fff; border: 1px solid #e2e8f0; font-size: 13px; margin-bottom: 18px; }}
  th, td {{ padding: 8px 10px; border-bottom: 1px solid #e2e8f0; text-align: left; vertical-align: top; }}
  th {{ background: #f1f5f9; font-weight: 600; }}
  .badge {{ display: inline-block; padding: 2px 8px; border-radius: 999px; font-weight: 600; font-size: 12px; }}
  .tag {{ display: inline-block; padding: 1px 6px; border-radius: 4px; background: #e2e8f0; color: #334155; font-size: 11px; margin: 1px 2px 1px 0; }}
  .pass {{ background: #dcfce7; color: #166534; }}
  .skipped {{ background: #e2e8f0; color: #334155; }}
  .fail {{ background: #fee2e2; color: #991b1b; }}
  .regressed {{ background: #ffedd5; color: #9a3412; }}
  .debt {{ background: #fef3c7; color: #92400e; }}
  img.diff {{ max-width: 100%; border: 1px solid #cbd5e1; margin-top: 6px; }}
  details summary {{ cursor: pointer; color: #2563eb; }}
</style>
</head>
<body>
<h1>Rocx PDF Fidelity Report</h1>
<div class="summary">
  <div class="card"><span>Total</span><strong>{}</strong></div>
  <div class="card"><span>Passed</span><strong>{}</strong></div>
  <div class="card"><span>Skipped</span><strong>{}</strong></div>
  <div class="card"><span>Failed</span><strong>{}</strong></div>
  <div class="card"><span>Regressed</span><strong>{}</strong></div>
  <div class="card"><span>Parity Debt</span><strong>{}</strong></div>
</div>
{}
{}
{}
{}
<h2>PDF Cases</h2>
<table>
  <thead>
    <tr>
      <th>Fixture</th><th>Engine</th><th>Mode</th><th>Status</th>
      <th>SSIM</th><th>Text Sim</th><th>1st Import</th><th>Roundtrip</th>
      <th>Schema Err</th><th>Sandbox</th><th>Details &amp; Visual Diff</th>
    </tr>
  </thead>
  <tbody>
{}
  </tbody>
</table>
</body>
</html>
"#,
        report.total_cases,
        report.passed,
        report.skipped,
        report.failed,
        report.regressed,
        report.parity_debt_cases,
        render_mode_table(&report.mode_counts),
        render_trait_clusters(&report.trait_clusters),
        render_telemetry_table(&report.telemetry_summary),
        cap_banner,
        rows
    )
}

fn render_mode_table(mode_counts: &BTreeMap<String, BTreeMap<String, usize>>) -> String {
    if mode_counts.is_empty() {
        return String::new();
    }
    let mut rows = String::new();
    for (mode, counts) in mode_counts {
        rows.push_str(&format!(
            "    <tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
            escape_html(mode),
            counts.get("pass").copied().unwrap_or(0),
            counts.get("skipped").copied().unwrap_or(0),
            counts.get("fail").copied().unwrap_or(0),
            counts.get("regressed").copied().unwrap_or(0),
        ));
    }
    format!(
        "<h2>Per-Mode Summary</h2>\n<table><thead><tr><th>Mode</th><th>Pass</th><th>Skipped</th><th>Fail</th><th>Regressed</th></tr></thead><tbody>\n{rows}</tbody></table>"
    )
}

fn render_trait_clusters(clusters: &[TraitClusterSummary]) -> String {
    if clusters.is_empty() {
        return String::new();
    }
    let mut rows = String::new();
    for c in clusters.iter().take(40) {
        rows.push_str(&format!(
            "    <tr><td><span class=\"tag\">{}</span></td><td>{}</td><td>{}</td><td>{}</td><td>{:.1}%</td><td>{:.4}</td></tr>\n",
            escape_html(&c.trait_tag),
            c.total,
            c.passed,
            c.failed + c.regressed,
            c.pass_rate_pct,
            c.mean_min_ssim
        ));
    }
    format!(
        "<h2>Failure Clustering by PDF Trait</h2>\n<table><thead><tr><th>Trait</th><th>Total</th><th>Passed</th><th>Failed/Regressed</th><th>Pass Rate</th><th>Mean Min SSIM</th></tr></thead><tbody>\n{rows}</tbody></table>"
    )
}

fn render_telemetry_table(telemetry: &BTreeMap<String, u64>) -> String {
    if telemetry.is_empty() {
        return String::new();
    }
    let mut rows = String::new();
    for (bucket, count) in telemetry {
        rows.push_str(&format!(
            "    <tr><td><span class=\"tag\">{}</span></td><td>{}</td></tr>\n",
            escape_html(bucket),
            count
        ));
    }
    format!(
        "<h2>Fidelity Telemetry (PII-Clean)</h2>\n<table><thead><tr><th>Diagnostic Bucket</th><th>Events</th></tr></thead><tbody>\n{rows}</tbody></table>"
    )
}

fn render_html_row(case: &PdfCaseResult) -> String {
    let ssim = case
        .visual
        .as_ref()
        .map_or_else(|| "-".to_owned(), |v| format!("{:.4}", v.min_ssim));
    let tsim = case.visual.as_ref().map_or_else(
        || "-".to_owned(),
        |v| format!("{:.4}", v.min_text_similarity),
    );
    let first = case.first_import_text.as_ref().map_or_else(
        || "-".to_owned(),
        |f| format!("{:.3} / {:.3}", f.token_dice, f.ordered_match_ratio),
    );
    let rt = case.text_roundtrip.as_ref().map_or_else(
        || "-".to_owned(),
        |r| {
            if r.exact_match {
                "exact".to_owned()
            } else {
                format!("{:.3}", r.token_dice)
            }
        },
    );
    let schema = case
        .schema
        .as_ref()
        .map_or_else(|| "-".to_owned(), |s| s.roundtrip_errors.to_string());
    let sb = case
        .sandbox_outcome
        .map_or_else(|| "-".to_owned(), |s| s.as_str().to_owned());

    let mut details = String::new();
    if !case.reasons.is_empty() {
        details.push_str(&escape_html(&case.reasons.join("; ")));
    }
    if case.verdict == PdfCaseVerdict::Pass && !case.parity_debt.is_empty() {
        details.push_str(&format!(
            "<div><strong>Debt:</strong> {}</div>",
            escape_html(&case.parity_debt.join("; "))
        ));
    }
    if let Some(vis) = &case.visual {
        for page in &vis.pages {
            if let Some(rel) = &page.diff_image_rel {
                let esc_rel = escape_html(rel);
                details.push_str(&format!(
                    "<details><summary>Page {} diff (SSIM {:.4})</summary><img class=\"diff\" src=\"{esc_rel}\" alt=\"Page {} diff\"></details>",
                    page.page_index + 1,
                    page.ssim,
                    page.page_index + 1
                ));
            }
        }
    }
    let debt_badge = if case.verdict == PdfCaseVerdict::Pass && !case.parity_debt.is_empty() {
        " <span class=\"badge debt\">debt</span>"
    } else {
        ""
    };
    format!(
        "    <tr><td>{}</td><td>{}</td><td>{}</td><td><span class=\"badge {}\">{}</span>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
        escape_html(&case.fixture),
        escape_html(&case.engine),
        escape_html(&case.mode),
        case.verdict.as_str(),
        case.verdict.as_str(),
        debt_badge,
        escape_html(&ssim),
        escape_html(&tsim),
        escape_html(&first),
        escape_html(&rt),
        escape_html(&schema),
        escape_html(&sb),
        details
    )
}

#[cfg(test)]
mod tests;
