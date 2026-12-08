use std::fs;
use std::path::Path;

use serde::Serialize;

use super::baseline::{CaseResult, CaseVerdict};

/// Top-level JSON report emitted to `<output>/report.json`.
#[derive(Debug, Serialize)]
pub struct FidelityReport {
    pub total_cases: usize,
    pub passed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub regressed: usize,
    pub cases: Vec<CaseResult>,
}

/// Writes `report.json`, `report.tsv`, and `index.html` under `output_dir`.
pub fn write_reports(output_dir: &Path, cases: &[CaseResult]) -> Result<(), String> {
    fs::create_dir_all(output_dir)
        .map_err(|err| format!("create report dir `{}`: {err}", output_dir.display()))?;

    let summary = build_summary(cases);
    let json_path = output_dir.join("report.json");
    let mut json = serde_json::to_string_pretty(&summary)
        .map_err(|err| format!("serialize report.json: {err}"))?;
    json.push('\n');
    fs::write(&json_path, json)
        .map_err(|err| format!("write `{}`: {err}", json_path.display()))?;

    let tsv_path = output_dir.join("report.tsv");
    fs::write(&tsv_path, render_tsv(cases))
        .map_err(|err| format!("write `{}`: {err}", tsv_path.display()))?;

    let html_path = output_dir.join("index.html");
    fs::write(&html_path, render_html(&summary))
        .map_err(|err| format!("write `{}`: {err}", html_path.display()))?;

    Ok(())
}

fn build_summary(cases: &[CaseResult]) -> FidelityReport {
    let mut passed = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut regressed = 0usize;

    for case in cases {
        match case.verdict {
            CaseVerdict::Pass => passed += 1,
            CaseVerdict::Skipped => skipped += 1,
            CaseVerdict::Fail => failed += 1,
            CaseVerdict::Regressed => regressed += 1,
        }
    }

    FidelityReport {
        total_cases: cases.len(),
        passed,
        skipped,
        failed,
        regressed,
        cases: cases.to_vec(),
    }
}

/// Formats tabular TSV results matching `corpus_roundtrip.rs` conventions.
pub fn render_tsv(cases: &[CaseResult]) -> String {
    let mut out = String::from(
        "fixture\tengine\tmode\tstatus\tpages_base\tpages_rt\tmin_ssim\tmax_pixel_diff_pct\tmin_text_sim\tnew_schema_errs\tsemantic_diffs\tmissing_parts\tduration_ms\treason\n",
    );
    for case in cases {
        let (pb, pr, ssim, pdiff, tsim) = match &case.visual {
            Some(v) => (
                v.baseline_pages.to_string(),
                v.roundtrip_pages.to_string(),
                format!("{:.4}", v.min_ssim),
                format!("{:.3}", v.max_pixel_diff_pct),
                format!("{:.4}", v.min_text_similarity),
            ),
            None => (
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
            .map_or("-".to_owned(), |s| s.new_errors.to_string());
        let sem_diffs = case
            .structural
            .as_ref()
            .and_then(|s| s.ooxml.as_ref())
            .map_or("-".to_owned(), |o| o.semantic_diff_count.to_string());
        let missing = case
            .structural
            .as_ref()
            .map_or("-".to_owned(), |s| s.retention.missing_parts.len().to_string());
        let reason = sanitize_tsv_cell(&case.reasons.join("; "));
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            sanitize_tsv_cell(&case.fixture),
            sanitize_tsv_cell(&case.engine),
            sanitize_tsv_cell(&case.mode),
            case.verdict.as_str(),
            pb,
            pr,
            ssim,
            pdiff,
            tsim,
            schema_errs,
            sem_diffs,
            missing,
            case.duration_ms,
            reason
        ));
    }
    out
}

fn sanitize_tsv_cell(raw: &str) -> String {
    raw.replace(['\t', '\r', '\n'], " ")
}

/// Renders a self-contained HTML dashboard with expandable diff PNG panels.
pub fn render_html(report: &FidelityReport) -> String {
    let mut rows = String::new();
    for case in &report.cases {
        rows.push_str(&render_html_row(case));
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Rocx Roundtrip Fidelity Report</title>
<style>
  body {{ font-family: system-ui, -apple-system, Segoe UI, sans-serif; margin: 24px; color: #1f2937; background: #f8fafc; }}
  h1 {{ margin: 0 0 12px 0; font-size: 22px; }}
  .summary {{ display: flex; gap: 12px; margin-bottom: 18px; flex-wrap: wrap; }}
  .card {{ background: #fff; border: 1px solid #e2e8f0; border-radius: 6px; padding: 10px 14px; min-width: 110px; }}
  .card strong {{ display: block; font-size: 20px; }}
  table {{ width: 100%; border-collapse: collapse; background: #fff; border: 1px solid #e2e8f0; font-size: 13px; }}
  th, td {{ padding: 8px 10px; border-bottom: 1px solid #e2e8f0; text-align: left; vertical-align: top; }}
  th {{ background: #f1f5f9; font-weight: 600; }}
  .badge {{ display: inline-block; padding: 2px 8px; border-radius: 999px; font-weight: 600; font-size: 12px; }}
  .pass {{ background: #dcfce7; color: #166534; }}
  .skipped {{ background: #e2e8f0; color: #334155; }}
  .fail {{ background: #fee2e2; color: #991b1b; }}
  .regressed {{ background: #ffedd5; color: #9a3412; }}
  img.diff {{ max-width: 100%; border: 1px solid #cbd5e1; margin-top: 6px; }}
  details summary {{ cursor: pointer; color: #2563eb; }}
</style>
</head>
<body>
<h1>Rocx Roundtrip Fidelity Report</h1>
<div class="summary">
  <div class="card"><span>Total</span><strong>{}</strong></div>
  <div class="card"><span>Passed</span><strong>{}</strong></div>
  <div class="card"><span>Skipped</span><strong>{}</strong></div>
  <div class="card"><span>Failed</span><strong>{}</strong></div>
  <div class="card"><span>Regressed</span><strong>{}</strong></div>
</div>
<table>
  <thead>
    <tr>
      <th>Fixture</th><th>Engine</th><th>Mode</th><th>Status</th>
      <th>Pages</th><th>Min SSIM</th><th>Max Pixel Diff</th><th>Text Sim</th>
      <th>Schema +Err</th><th>Details &amp; Visual Diff</th>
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
        rows
    )
}

fn render_html_row(case: &CaseResult) -> String {
    let pages = case.visual.as_ref().map_or_else(
        || "-".to_owned(),
        |v| format!("{} / {}", v.baseline_pages, v.roundtrip_pages),
    );
    let ssim = case
        .visual
        .as_ref()
        .map_or_else(|| "-".to_owned(), |v| format!("{:.4}", v.min_ssim));
    let pdiff = case.visual.as_ref().map_or_else(
        || "-".to_owned(),
        |v| format!("{:.3}%", v.max_pixel_diff_pct),
    );
    let tsim = case.visual.as_ref().map_or_else(
        || "-".to_owned(),
        |v| format!("{:.4}", v.min_text_similarity),
    );
    let schema = case
        .schema
        .as_ref()
        .map_or_else(|| "-".to_owned(), |s| s.new_errors.to_string());

    let mut details = String::new();
    if !case.reasons.is_empty() {
        details.push_str(&escape_html(&case.reasons.join("; ")));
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

    format!(
        "    <tr><td>{}</td><td>{}</td><td>{}</td><td><span class=\"badge {}\">{}</span></td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
        escape_html(&case.fixture),
        escape_html(&case.engine),
        escape_html(&case.mode),
        case.verdict.as_str(),
        case.verdict.as_str(),
        escape_html(&pages),
        escape_html(&ssim),
        escape_html(&pdiff),
        escape_html(&tsim),
        escape_html(&schema),
        details
    )
}

/// Escapes special HTML characters in dynamic strings.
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
