use std::fs;

use rocx_fidelity_core::schema::SchemaCheckResult;
use rocx_fidelity_core::visual::VisualComparison;

use super::{
    PdfBaselineEntry, PdfBaselineFile, PdfCaseVerdict, PdfThresholds, evaluate_docx_schema,
    evaluate_first_import_text, evaluate_sandbox_stress, evaluate_text_roundtrip, evaluate_visual,
    load_pdf_baseline, save_pdf_baseline,
};
use crate::args::PdfFidelityOptions;
use crate::pipeline::PdfSandboxOutcome;
use crate::text_metrics::{FirstImportTextComparison, TextRoundtripComparison};

fn sample_visual(ssim: f64, text_sim: f64) -> VisualComparison {
    VisualComparison {
        baseline_pages: 1,
        roundtrip_pages: 1,
        page_count_match: true,
        page_sizes_match: true,
        min_ssim: ssim,
        min_worst_tile_ssim: ssim,
        max_pixel_diff_pct: 1.0,
        min_text_similarity: text_sim,
        all_text_match: text_sim >= 0.999,
        zero_text_pages: 0,
        baseline_has_blank_page: false,
        baseline_render_suspect: false,
        max_line_x_shift_pt: 0.0,
        shifted_line_count: 0,
        shifted_line_samples: Vec::new(),
        pages: Vec::new(),
    }
}

#[test]
fn visual_and_mode_evaluators_handle_fresh_and_ratchet_paths() {
    let th = PdfThresholds::from_opts(&PdfFidelityOptions::default());
    let (v, _, _) = evaluate_visual(&sample_visual(0.95, 0.99), false, None, &th);
    assert_eq!(v, PdfCaseVerdict::Pass);

    let (v_fail, _, debt) = evaluate_visual(&sample_visual(0.70, 0.80), false, None, &th);
    assert_eq!(v_fail, PdfCaseVerdict::Fail);
    assert!(!debt.is_empty());

    let entry = PdfBaselineEntry {
        page_count_match: Some(true),
        page_sizes_match: Some(true),
        min_ssim: Some(0.95),
        min_worst_tile_ssim: Some(0.90),
        max_pixel_diff_pct: Some(2.0),
        max_line_x_shift_pt: Some(1.0),
        min_text_similarity: Some(0.98),
        first_import_token_dice: Some(0.97),
        first_import_ordered_ratio: Some(0.96),
        roundtrip_exact_match: Some(true),
        roundtrip_object_markers_match: Some(true),
        schema_errors: Some(0),
        sandbox_outcome: Some(PdfSandboxOutcome::Ok),
    };
    let (v_reg, reasons, _) = evaluate_visual(&sample_visual(0.90, 0.95), false, Some(&entry), &th);
    assert_eq!(v_reg, PdfCaseVerdict::Regressed);
    assert!(reasons.len() >= 2);

    let first = FirstImportTextComparison {
        baseline_chars: 100,
        imported_chars: 80,
        char_ratio: 0.8,
        token_dice: 0.85,
        ordered_match_ratio: 0.80,
        exact_match: false,
        scanned_baseline: false,
        imported_object_markers: 0,
        first_diff_excerpt: Some("diff".to_owned()),
    };
    assert_eq!(
        evaluate_first_import_text(&first, Some(&entry), &th).0,
        PdfCaseVerdict::Regressed
    );

    let rt = TextRoundtripComparison {
        first_import_chars: 10,
        reload_chars: 9,
        exact_match: false,
        token_dice: 0.9,
        first_import_object_markers: 2,
        reload_object_markers: 1,
        object_markers_match: false,
        first_diff_excerpt: Some("x".to_owned()),
    };
    let (rt_v, rt_reasons, rt_debt) = evaluate_text_roundtrip(&rt, Some(&entry));
    assert_eq!(rt_v, PdfCaseVerdict::Regressed);
    assert!(
        rt_reasons
            .iter()
            .any(|r| r.contains("object markers regressed: 2 -> 1"))
    );
    assert!(
        rt_debt
            .iter()
            .any(|r| r.contains("object markers changed: 2 -> 1"))
    );

    let schema = SchemaCheckResult {
        available: true,
        roundtrip_errors: 2,
        new_errors: 2,
        ..SchemaCheckResult::default()
    };
    assert_eq!(
        evaluate_docx_schema(true, None, Some(&schema), Some(&entry)).0,
        PdfCaseVerdict::Regressed
    );
    assert_eq!(
        evaluate_sandbox_stress(PdfSandboxOutcome::Encrypted, None, None).0,
        PdfCaseVerdict::Pass
    );
    assert_eq!(
        evaluate_sandbox_stress(PdfSandboxOutcome::Timeout, Some("slow"), None).0,
        PdfCaseVerdict::Fail
    );
    assert_eq!(
        evaluate_sandbox_stress(PdfSandboxOutcome::UnsupportedOrCorrupt, None, Some(&entry)).0,
        PdfCaseVerdict::Regressed
    );
    assert_eq!(
        evaluate_sandbox_stress(PdfSandboxOutcome::Ok, None, Some(&entry)).0,
        PdfCaseVerdict::Pass
    );

    // Exercise remaining fresh visual failure floors and ratchet regressions.
    let mut bad = sample_visual(0.95, 0.99);
    bad.page_count_match = false;
    bad.page_sizes_match = false;
    bad.min_worst_tile_ssim = 0.2;
    bad.max_pixel_diff_pct = 50.0;
    bad.zero_text_pages = 1;
    bad.max_line_x_shift_pt = 15.0;
    bad.baseline_render_suspect = true;
    let (v_bad, bad_reasons, _) = evaluate_visual(&bad, false, None, &th);
    assert_eq!(v_bad, PdfCaseVerdict::Fail);
    assert!(bad_reasons.len() >= 6);
    let (v_reg_all, reg_reasons, _) = evaluate_visual(&bad, false, Some(&entry), &th);
    assert_eq!(v_reg_all, PdfCaseVerdict::Regressed);
    assert!(reg_reasons.len() >= 6);

    // Verify load errors for missing explicit file and wrong version.
    let missing = std::env::temp_dir().join("rocx-pdf-baseline-does-not-exist.json");
    assert!(load_pdf_baseline(&missing, true).is_err());
    assert!(
        load_pdf_baseline(&missing, false)
            .unwrap()
            .entries
            .is_empty()
    );
    let wrong_ver =
        std::env::temp_dir().join(format!("rocx-pdf-badver-{}.json", std::process::id()));
    fs::write(&wrong_ver, r#"{"version":99,"entries":{}}"#).unwrap();
    assert!(load_pdf_baseline(&wrong_ver, true).is_err());
    let _ = fs::remove_file(&wrong_ver);
}

#[test]
fn baseline_round_trips_json() {
    let path = std::env::temp_dir().join(format!("rocx-pdf-base-{}.json", std::process::id()));
    let _ = fs::remove_file(&path);
    let mut file = PdfBaselineFile::default();
    file.entries.insert(
        "a.pdf::rocx::visual-parity".to_owned(),
        PdfBaselineEntry {
            min_ssim: Some(0.95),
            ..PdfBaselineEntry::default()
        },
    );
    save_pdf_baseline(&path, &file).expect("save");
    let loaded = load_pdf_baseline(&path, true).expect("load");
    assert_eq!(loaded, file);
    let _ = fs::remove_file(&path);
}

#[test]
fn page_size_mismatch_reason_reports_first_mismatched_page_index() {
    use rocx_fidelity_core::visual::PageComparison;

    let th = PdfThresholds::from_opts(&PdfFidelityOptions::default());
    let mut vis = sample_visual(0.95, 0.99);
    vis.baseline_pages = 2;
    vis.roundtrip_pages = 2;
    vis.page_sizes_match = false;
    vis.pages = vec![
        PageComparison {
            page_index: 0,
            baseline_width: 1240,
            baseline_height: 1753,
            roundtrip_width: 1240,
            roundtrip_height: 1753,
            dimension_mismatch: false,
            size_mismatch: false,
            ssim: 0.99,
            worst_tile_ssim: 0.99,
            pixel_diff_pct: 0.0,
            text_similarity: 1.0,
            text_match: true,
            zero_text_on_nonempty_baseline: false,
            diff_image_rel: None,
        },
        PageComparison {
            page_index: 1,
            baseline_width: 1753,
            baseline_height: 1240,
            roundtrip_width: 1240,
            roundtrip_height: 1753,
            dimension_mismatch: true,
            size_mismatch: true,
            ssim: 0.99,
            worst_tile_ssim: 0.99,
            pixel_diff_pct: 0.0,
            text_similarity: 1.0,
            text_match: true,
            zero_text_on_nonempty_baseline: false,
            diff_image_rel: None,
        },
    ];
    let (verdict, reasons, _) = evaluate_visual(&vis, false, None, &th);
    assert_eq!(verdict, PdfCaseVerdict::Fail);
    assert!(
        reasons
            .iter()
            .any(|r| r.contains("page 2 1753x1240 -> 1240x1753 px")),
        "expected page 2 mismatch details, got {reasons:?}"
    );
}
