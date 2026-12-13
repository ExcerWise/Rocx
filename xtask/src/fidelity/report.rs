use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use rocx_contracts::TelemetryLogRecord;
use serde::Serialize;

use super::baseline::{CaseResult, CaseVerdict};
use super::features::{FeatureClusterSummary, aggregate_feature_clusters};

/// Top-level JSON report emitted to `<output>/report.json`.
#[derive(Debug, Serialize)]
pub struct FidelityReport {
    pub total_cases: usize,
    pub passed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub regressed: usize,
    #[serde(default)]
    pub parity_debt_cases: usize,
    #[serde(default)]
    pub feature_clusters: Vec<FeatureClusterSummary>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub telemetry_summary: BTreeMap<String, u64>,
    pub cases: Vec<CaseResult>,
}

/// Writes `report.json`, `report.tsv`, and `index.html` under `output_dir`.
#[cfg(test)]
pub fn write_reports(output_dir: &Path, cases: &[CaseResult]) -> Result<(), String> {
    write_reports_with_telemetry(output_dir, cases, &BTreeMap::new())
}

/// Writes `report.json`, `report.tsv`, and `index.html` with PII-free telemetry counts.
pub fn write_reports_with_telemetry(
    output_dir: &Path,
    cases: &[CaseResult],
    telemetry_summary: &BTreeMap<String, u64>,
) -> Result<(), String> {
    fs::create_dir_all(output_dir)
        .map_err(|err| format!("create report dir `{}`: {err}", output_dir.display()))?;

    let mut summary = build_summary(cases);
    summary.telemetry_summary = telemetry_summary.clone();
    let json_path = output_dir.join("report.json");
    if cases.len() > 2000 {
        let file = fs::File::create(&json_path)
            .map_err(|err| format!("create `{}`: {err}", json_path.display()))?;
        let mut writer = std::io::BufWriter::new(file);
        serde_json::to_writer(&mut writer, &summary)
            .map_err(|err| format!("serialize report.json: {err}"))?;
        std::io::Write::write_all(&mut writer, b"\n")
            .map_err(|err| format!("write `{}`: {err}", json_path.display()))?;
    } else {
        let mut json = serde_json::to_string_pretty(&summary)
            .map_err(|err| format!("serialize report.json: {err}"))?;
        json.push('\n');
        fs::write(&json_path, json)
            .map_err(|err| format!("write `{}`: {err}", json_path.display()))?;
    }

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
    let mut parity_debt_cases = 0usize;

    for case in cases {
        match case.verdict {
            CaseVerdict::Pass => {
                passed += 1;
                if !case.parity_debt.is_empty() {
                    parity_debt_cases += 1;
                }
            }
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
        parity_debt_cases,
        feature_clusters: aggregate_feature_clusters(cases),
        telemetry_summary: BTreeMap::new(),
        cases: cases.to_vec(),
    }
}

/// Aggregates PII-free counts by `"{kind}:{code}"` from `<log_dir>/fidelity-telemetry.jsonl`.
pub fn collect_telemetry_summary(log_dir: &Path) -> Result<BTreeMap<String, u64>, String> {
    let path = log_dir.join("fidelity-telemetry.jsonl");
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    let raw = fs::read_to_string(&path)
        .map_err(|err| format!("read telemetry log `{}`: {err}", path.display()))?;
    let mut summary: BTreeMap<String, u64> = BTreeMap::new();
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
    Ok(summary)
}

/// Formats tabular TSV results matching `corpus_roundtrip.rs` conventions.
pub fn render_tsv(cases: &[CaseResult]) -> String {
    let mut out = String::from(
        "fixture\tengine\tmode\tstatus\tpages_base\tpages_rt\tsize_match\tmin_ssim\tworst_tile_ssim\tmax_pixel_diff_pct\tmin_text_sim\tzero_text_pages\tnew_schema_errs\tsemantic_diffs\tmissing_parts\tduration_ms\treason\tmax_x_shift_pt\tparity_debt\n",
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
        let debt = sanitize_tsv_cell(&case.parity_debt.join("; "));
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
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
            sem_diffs,
            missing,
            case.duration_ms,
            reason,
            xshift,
            debt
        ));
    }
    out
}

fn sanitize_tsv_cell(raw: &str) -> String {
    raw.replace(['\t', '\r', '\n'], " ")
}

/// Renders a self-contained HTML dashboard with expandable diff PNG panels.
pub fn render_html(report: &FidelityReport) -> String {
    const HTML_LARGE_THRESHOLD: usize = 5000;
    const HTML_NONPASS_CAP: usize = 2000;

    let mut rows = String::new();
    let cap_banner = if report.cases.len() > HTML_LARGE_THRESHOLD {
        let mut shown = 0usize;
        for case in &report.cases {
            if !case.verdict.is_ok() {
                rows.push_str(&render_html_row(case));
                shown += 1;
                if shown >= HTML_NONPASS_CAP {
                    break;
                }
            }
        }
        format!(
            "<p><strong>Large corpus note:</strong> Showing {shown} non-passing case(s) out of {} total cases; see <code>report.tsv</code> and <code>results.jsonl</code> for all rows.</p>",
            report.cases.len()
        )
    } else {
        for case in &report.cases {
            rows.push_str(&render_html_row(case));
        }
        String::new()
    };
    let cluster_section = render_feature_clusters_html(&report.feature_clusters);
    let telemetry_section = render_telemetry_summary_html(&report.telemetry_summary);

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<title>Rocx Roundtrip Fidelity Report</title>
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
<h1>Rocx Roundtrip Fidelity Report</h1>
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
<h2>Fixture Cases</h2>
<table>
  <thead>
    <tr>
      <th>Fixture</th><th>Engine</th><th>Mode</th><th>Status</th>
      <th>Pages</th><th>Size</th><th>Min SSIM</th><th>Worst Tile</th><th>Max Pixel Diff</th><th>Text Sim</th>
      <th>Max X-Shift</th><th>Schema +Err</th><th>Details &amp; Visual Diff</th>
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
        cluster_section,
        telemetry_section,
        cap_banner,
        rows
    )
}

fn render_telemetry_summary_html(telemetry: &BTreeMap<String, u64>) -> String {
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
        "<h2>Fidelity Telemetry (PII-Clean)</h2>\n<table>\n  <thead><tr><th>Diagnostic Bucket</th><th>Events</th></tr></thead>\n  <tbody>\n{rows}  </tbody>\n</table>"
    )
}

fn render_feature_clusters_html(clusters: &[FeatureClusterSummary]) -> String {
    if clusters.is_empty() {
        return String::new();
    }
    let mut rows = String::new();
    for c in clusters {
        rows.push_str(&format!(
            "    <tr><td><span class=\"tag\">{}</span></td><td>{}</td><td>{}</td><td>{}</td><td>{:.1}%</td><td>{:.4}</td></tr>\n",
            escape_html(&c.feature),
            c.total,
            c.passed,
            c.failed + c.regressed,
            c.pass_rate_pct,
            c.mean_min_ssim
        ));
    }
    format!(
        "<h2>Failure Clustering by OOXML Feature</h2>\n<table>\n  <thead><tr><th>Feature</th><th>Total</th><th>Passed</th><th>Failed/Regressed</th><th>Pass Rate</th><th>Mean Min SSIM</th></tr></thead>\n  <tbody>\n{rows}  </tbody>\n</table>"
    )
}

fn render_html_row(case: &CaseResult) -> String {
    let pages = case.visual.as_ref().map_or_else(
        || "-".to_owned(),
        |v| format!("{} / {}", v.baseline_pages, v.roundtrip_pages),
    );
    let size_ok = case.visual.as_ref().map_or_else(
        || "-".to_owned(),
        |v| if v.page_sizes_match { "ok".to_owned() } else { "mismatch".to_owned() },
    );
    let ssim = case
        .visual
        .as_ref()
        .map_or_else(|| "-".to_owned(), |v| format!("{:.4}", v.min_ssim));
    let tile_ssim = case
        .visual
        .as_ref()
        .map_or_else(|| "-".to_owned(), |v| format!("{:.4}", v.min_worst_tile_ssim));
    let pdiff = case.visual.as_ref().map_or_else(
        || "-".to_owned(),
        |v| format!("{:.3}%", v.max_pixel_diff_pct),
    );
    let tsim = case.visual.as_ref().map_or_else(
        || "-".to_owned(),
        |v| {
            if v.zero_text_pages > 0 {
                format!("{:.4} ({} empty)", v.min_text_similarity, v.zero_text_pages)
            } else {
                format!("{:.4}", v.min_text_similarity)
            }
        },
    );
    let schema = case
        .schema
        .as_ref()
        .map_or_else(|| "-".to_owned(), |s| s.new_errors.to_string());
    let x_shift = case
        .visual
        .as_ref()
        .map_or_else(|| "-".to_owned(), |v| format!("{:.2}pt", v.max_line_x_shift_pt));

    let mut details = String::new();
    if !case.features.is_empty() {
        details.push_str("<div>");
        for feat in &case.features {
            details.push_str(&format!("<span class=\"tag\">{}</span>", escape_html(feat)));
        }
        details.push_str("</div>");
    }
    if !case.reasons.is_empty() {
        details.push_str(&escape_html(&case.reasons.join("; ")));
    }
    if case.verdict == CaseVerdict::Pass && !case.parity_debt.is_empty() {
        details.push_str(&format!(
            "<div><strong>Parity debt:</strong> {}</div>",
            escape_html(&case.parity_debt.join("; "))
        ));
    }
    if let Some(vis) = &case.visual {
        if !vis.shifted_line_samples.is_empty() {
            details.push_str("<details><summary>Horizontal X-shift samples</summary><ul>");
            for s in &vis.shifted_line_samples {
                details.push_str(&format!(
                    "<li>p{}/p{}: {:.1}pt -&gt; {:.1}pt (shift {:.1}pt) &mdash; {}</li>",
                    s.baseline_page,
                    s.roundtrip_page,
                    s.baseline_x_pt,
                    s.roundtrip_x_pt,
                    s.effective_shift_pt,
                    escape_html(&s.text)
                ));
            }
            details.push_str("</ul></details>");
        }
        for page in &vis.pages {
            if let Some(rel) = &page.diff_image_rel {
                let esc_rel = escape_html(rel);
                details.push_str(&format!(
                    "<details><summary>Page {} diff (SSIM {:.4}, tile {:.4})</summary><img class=\"diff\" src=\"{esc_rel}\" alt=\"Page {} diff\"></details>",
                    page.page_index + 1,
                    page.ssim,
                    page.worst_tile_ssim,
                    page.page_index + 1
                ));
            }
        }
    }

    let debt_badge = if case.verdict == CaseVerdict::Pass && !case.parity_debt.is_empty() {
        " <span class=\"badge debt\">debt</span>"
    } else {
        ""
    };

    format!(
        "    <tr><td>{}</td><td>{}</td><td>{}</td><td><span class=\"badge {}\">{}</span>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
        escape_html(&case.fixture),
        escape_html(&case.engine),
        escape_html(&case.mode),
        case.verdict.as_str(),
        case.verdict.as_str(),
        debt_badge,
        escape_html(&pages),
        escape_html(&size_ok),
        escape_html(&ssim),
        escape_html(&tile_ssim),
        escape_html(&pdiff),
        escape_html(&tsim),
        escape_html(&x_shift),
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
