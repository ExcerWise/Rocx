use std::collections::BTreeMap;
use std::fs;

use super::{aggregate_trait_clusters, render_pdf_html, render_pdf_tsv, write_pdf_reports};
use crate::baseline::{PdfCaseResult, PdfCaseVerdict};
use crate::pipeline::PdfSandboxOutcome;

fn make_case(id: &str, mode: &str, verdict: PdfCaseVerdict, traits: &[&str]) -> PdfCaseResult {
    PdfCaseResult {
        key: format!("{id}::rocx::{mode}"),
        fixture: id.to_owned(),
        engine: "rocx".to_owned(),
        mode: mode.to_owned(),
        verdict,
        reasons: if verdict == PdfCaseVerdict::Fail {
            vec!["boom".to_owned()]
        } else {
            Vec::new()
        },
        parity_debt: Vec::new(),
        duration_ms: 42,
        size_bytes: Some(1234),
        country_code: Some("AD".to_owned()),
        traits: traits.iter().map(|s| (*s).to_owned()).collect(),
        pdf_traits: None,
        sandbox_outcome: Some(PdfSandboxOutcome::Ok),
        warning_count: Some(0),
        visual: None,
        first_import_text: None,
        text_roundtrip: None,
        schema: None,
        docx_invariants_ok: None,
    }
}

#[test]
fn report_writers_emit_json_tsv_html_and_rank_clusters() {
    let cases = vec![
        make_case("a.pdf", "sandbox-stress", PdfCaseVerdict::Pass, &["tagged"]),
        make_case(
            "b.pdf",
            "visual-parity",
            PdfCaseVerdict::Fail,
            &["untagged", "rtl"],
        ),
    ];
    let clusters = aggregate_trait_clusters(&cases);
    assert_eq!(clusters[0].failed, 1);

    let tsv = render_pdf_tsv(&cases);
    let header = tsv.lines().next().unwrap();
    for col in [
        "fixture",
        "engine",
        "mode",
        "status",
        "duration_ms",
        "first_import_text_sim",
        "sandbox_outcome",
        "traits",
        "object_markers_match",
    ] {
        assert!(header.split('\t').any(|h| h == col), "missing col {col}");
    }

    let dir = std::env::temp_dir().join(format!("rocx-pdf-rep-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut tel = BTreeMap::new();
    tel.insert("font_outline_fallback_synthesized:bold".to_owned(), 3);
    let rep = write_pdf_reports(&dir, &cases, &tel).expect("write reports");
    assert_eq!(rep.total_cases, 2);
    assert_eq!(rep.passed, 1);
    assert_eq!(rep.failed, 1);
    assert!(dir.join("report.json").is_file());
    assert!(dir.join("report.tsv").is_file());
    assert!(dir.join("index.html").is_file());
    let html = render_pdf_html(&rep);
    assert!(html.contains("Fidelity Telemetry (PII-Clean)"));
    assert!(html.contains("Failure Clustering by PDF Trait"));
    let _ = fs::remove_dir_all(&dir);
}
