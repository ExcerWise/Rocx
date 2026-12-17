use super::*;

#[test]
fn bounds_keys_and_saturates_counts_and_merges_cleanly() {
    let mut diag = FidelityDiagnostics::new();
    assert!(diag.is_empty());

    diag.record(
        FidelityDiagnosticKind::FontOutlineFallbackVariable,
        "Variable_Font",
    );
    diag.record(
        FidelityDiagnosticKind::FontOutlineFallbackVariable,
        "variable_font",
    );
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
    assert_eq!(
        sanitize_static_code("W:AltChunk/Bad Path!"),
        "w_altchunk_bad_path"
    );
    assert_eq!(sanitize_static_code("   "), "unknown");
    assert_eq!(format_unix_secs_utc(0), "1970-01-01T00:00:00Z");
    assert_eq!(format_unix_secs_utc(1_700_000_000), "2023-11-14T22:13:20Z");

    let mut diag = FidelityDiagnostics::new();
    diag.record(
        FidelityDiagnosticKind::UnsupportedChartKind,
        "surface3d_chart",
    );
    let record = TelemetryLogRecord::new(TelemetryOperation::PdfExport, "DOCX", "pdf", 12, &diag);
    let json = serde_json::to_string(&record).expect("serialize");
    let reparsed: TelemetryLogRecord = serde_json::from_str(&json).expect("roundtrip");
    assert_eq!(reparsed, record);
    assert_eq!(reparsed.source_format, "docx");
    assert_eq!(reparsed.target_format, "pdf");

    let diag_json = serde_json::to_string(&diag).expect("diag serialize");
    let diag_back: FidelityDiagnostics = serde_json::from_str(&diag_json).expect("diag roundtrip");
    assert_eq!(diag_back, diag);
}
