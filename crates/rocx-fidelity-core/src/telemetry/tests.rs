use std::fs;
use std::path::PathBuf;

use rocx_contracts::{
    FidelityDiagnosticKind, FidelityDiagnostics, TelemetryLogRecord, TelemetryOperation,
};

use super::{collect_telemetry_summary, escape_html, sanitize_tsv_cell};

#[test]
fn collects_active_and_rotated_telemetry_records() {
    let dir: PathBuf = std::env::temp_dir().join(format!("rocx-fc-tel-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create log dir");

    let mut d1 = FidelityDiagnostics::new();
    d1.record(
        FidelityDiagnosticKind::FontOutlineFallbackSynthesized,
        "synth_bold",
    );
    let r1 = TelemetryLogRecord::new(TelemetryOperation::PdfExport, "pdf", "pdf", 2, &d1);
    let line1 = format!("{}\nnot-json\n\n", serde_json::to_string(&r1).unwrap());
    fs::write(dir.join("fidelity-telemetry.jsonl"), line1).unwrap();

    let mut d2 = FidelityDiagnostics::new();
    d2.record(
        FidelityDiagnosticKind::FontOutlineFallbackSynthesized,
        "synth_bold",
    );
    d2.record(FidelityDiagnosticKind::UnsupportedEmbeddedMedia, "wmf_skip");
    let r2 = TelemetryLogRecord::new(TelemetryOperation::PdfExport, "pdf", "pdf", 1, &d2);
    fs::write(
        dir.join("fidelity-telemetry.jsonl.1"),
        format!("{}\n", serde_json::to_string(&r2).unwrap()),
    )
    .unwrap();

    let summary = collect_telemetry_summary(&dir).expect("collect telemetry");
    assert_eq!(
        summary.get("font_outline_fallback_synthesized:synth_bold"),
        Some(&2)
    );
    assert_eq!(summary.get("unsupported_embedded_media:wmf_skip"), Some(&1));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn escaping_and_tsv_sanitization_work() {
    assert_eq!(
        escape_html("<a href=\"x\">'&'</a>"),
        "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;"
    );
    assert_eq!(sanitize_tsv_cell("a\tb\rc\nd"), "a b c d");
}
