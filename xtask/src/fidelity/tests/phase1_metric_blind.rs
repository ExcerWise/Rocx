use super::*;

#[test]
fn phase1_metric_blind_spots_catch_local_diffs_size_mismatch_and_zero_text() {
    // 1. Localized 32x32 black box on 512x512 white sheet: global SSIM > 0.97, worst tile < 0.2.
    let white = RgbaImage::from_pixel(512, 512, Rgba([255, 255, 255, 255]));
    let mut with_box = white.clone();
    for y in 128..160 {
        for x in 128..160 {
            with_box.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
    let global = compute_ssim(&white, &with_box);
    let worst = compute_worst_tile_ssim(&white, &with_box, TILE_SIZE_PX).expect("non-uniform tile");
    assert!(global > 0.97, "expected high global SSIM, got {global}");
    assert!(worst < 0.2, "expected low worst tile SSIM, got {worst}");

    // Uniform identical pages skip all tiles -> compute_worst_tile_ssim returns None (page falls back to global SSIM).
    assert!(compute_worst_tile_ssim(&white, &white, TILE_SIZE_PX).is_none());

    // 2. Page size +/- 2 pt tolerance: 1 px rounding at 150 DPI is tolerated; A4 vs Letter fails.
    assert!(!is_page_size_mismatch(1240, 1754, 1241, 1753, 150));
    assert!(is_page_size_mismatch(1240, 1754, 1275, 1650, 150));

    // 3. Zero-text gate + size mismatch + worst tile + text floor + pixel diff gates.
    let dir = TempDirGuard::new("blind_spots");
    let opts = VisualCompareOptions {
        dpi: 150,
        ssim_floor: 0.98,
        worst_tile_ssim_floor: 0.70,
        max_x_shift_pt: 6.0,
        save_all_diffs: false,
        diff_dir: &dir.0.join("diffs"),
        report_root: &dir.0,
    };
    let cmp = compare_rendered_pages(
        std::slice::from_ref(&white),
        &[with_box],
        &["Important document title".to_owned()],
        &[String::new()],
        &opts,
    )
    .expect("compare");
    assert_eq!(cmp.zero_text_pages, 1);
    assert!(cmp.pages[0].zero_text_on_nonempty_baseline);
    assert!(cmp.min_worst_tile_ssim < 0.70);
    assert!(cmp.pages[0].diff_image_rel.is_some());

    let thresholds = ThresholdConfig::default();
    let (verdict, reasons) = evaluate_metrics(&cmp, None, None, None, &thresholds);
    assert_eq!(verdict, CaseVerdict::Fail);
    assert!(reasons.iter().any(|r| r.contains("worst-tile SSIM")));
    assert!(reasons.iter().any(|r| r.contains("empty extracted text")));
    assert!(reasons.iter().any(|r| r.contains("min text similarity")));

    // 4. Legacy baseline JSON without new fields deserializes cleanly and still ratchets.
    let legacy_json = r#"{
        "version": 1,
        "entries": {
            "a.docx::word::parity": {
                "page_count_match": true,
                "min_ssim": 0.99,
                "all_text_match": true,
                "min_text_similarity": 1.0,
                "new_schema_errors": 0,
                "missing_parts": 0,
                "changed_media_parts": 0
            }
        }
    }"#;
    let parsed: BaselineFile = serde_json::from_str(legacy_json).expect("legacy baseline parses");
    let legacy_entry = parsed.entries.get("a.docx::word::parity").expect("entry");
    assert_eq!(legacy_entry.page_sizes_match, None);
    assert_eq!(legacy_entry.min_worst_tile_ssim, None);
    assert_eq!(legacy_entry.max_pixel_diff_pct, None);

    // Tightening new optional baseline fields catches localized and size regressions.
    let strict_entry = BaselineEntry {
        page_sizes_match: Some(true),
        min_worst_tile_ssim: Some(0.95),
        max_pixel_diff_pct: Some(0.5),
        ..legacy_entry.clone()
    };
    let mut reg_vis = cmp;
    reg_vis.min_ssim = 0.99;
    reg_vis.page_sizes_match = false;
    reg_vis.max_pixel_diff_pct = 1.5;
    let (reg_verdict, reg_reasons) =
        evaluate_metrics(&reg_vis, None, None, Some(&strict_entry), &thresholds);
    assert_eq!(reg_verdict, CaseVerdict::Regressed);
    assert!(reg_reasons.iter().any(|r| r.contains("page size")));
    assert!(reg_reasons.iter().any(|r| r.contains("worst-tile SSIM")));
    assert!(reg_reasons.iter().any(|r| r.contains("pixel diff")));
    assert!(reg_reasons.iter().any(|r| r.contains("empty text")));
}

#[test]
fn negative_baseline_worst_tile_ssim_does_not_false_regress() {
    let thresholds = ThresholdConfig::default();
    let neg_entry = BaselineEntry {
        page_count_match: true,
        page_sizes_match: Some(true),
        min_ssim: 0.95,
        min_worst_tile_ssim: Some(-0.25),
        max_pixel_diff_pct: Some(5.0),
        max_line_x_shift_pt: None,
        all_text_match: false,
        min_text_similarity: 0.95,
        new_schema_errors: 0,
        missing_parts: 0,
        changed_media_parts: 0,
    };
    let mut neg_vis = strict_entry_vis(&neg_entry);
    let (v_same, r_same) = evaluate_metrics(&neg_vis, None, None, Some(&neg_entry), &thresholds);
    assert_eq!(v_same, CaseVerdict::Pass, "{r_same:?}");

    neg_vis.min_worst_tile_ssim = -0.30;
    let (v_drop, _) = evaluate_metrics(&neg_vis, None, None, Some(&neg_entry), &thresholds);
    assert_eq!(v_drop, CaseVerdict::Regressed);
}

#[test]
fn detects_ooxml_features_and_clusters_failures() {
    let solid_shd_only = make_zip(&[(
        "word/document.xml",
        CompressionMethod::Deflated,
        br#"<w:document><w:body><w:p><w:pPr><w:shd w:val="solid" w:fill="EEEEEE"/></w:pPr></w:p></w:body></w:document>"#,
    )]);
    assert!(detect_docx_features_from_bytes(&solid_shd_only).is_empty());

    let rich_docx = make_zip(&[
        (
            "word/document.xml",
            CompressionMethod::Deflated,
            br#"<w:document><w:body>
                <w:p><w:pPr><w:framePr w:w="1000"/><w:shd w:val="pct25" w:fill="FFFFFF"/></w:pPr></w:p>
                <w:tbl><w:tblPr><w:tblpPr w:horzAnchor="page"/></w:tblPr></w:tbl>
                <w:sdt/><m:oMath/><w:object/><wpg:wgp><wps:txbx/></wpg:wgp>
                <w:sectPr><w:pgBorders/></w:sectPr>
            </w:body></w:document>"#,
        ),
        (
            "word/settings.xml",
            CompressionMethod::Deflated,
            br#"<w:settings><w:gutterAtTop/><w:bidi/></w:settings>"#,
        ),
        ("word/charts/chart1.xml", CompressionMethod::Deflated, b"<c:chartSpace><c:chart/></c:chartSpace>"),
        ("word/comments.xml", CompressionMethod::Deflated, b"<w:comments/>"),
        ("word/footnotes.xml", CompressionMethod::Deflated, b"<w:footnotes/>"),
        ("word/media/pic1.EMF", CompressionMethod::Stored, b"EMF"),
    ]);
    let detected = detect_docx_features_from_bytes(&rich_docx);
    for expected in [
        "bidi",
        "chart",
        "comments",
        "floatingTable",
        "footnotesEndnotes",
        "framePr",
        "groupShape",
        "gutterAtTop",
        "oMath",
        "oleObject",
        "pageBorders",
        "shadingPattern",
        "sdt",
        "textbox",
        "wmfEmf",
    ] {
        assert!(
            detected.iter().any(|f| f == expected),
            "missing feature tag {expected} in {detected:?}"
        );
    }

    // Corrupt/non-DOCX inputs degrade cleanly to empty vectors.
    assert!(detect_docx_features_from_bytes(b"not a zip").is_empty());
    let dir = TempDirGuard::new("features");
    let odt_path = dir.0.join("sample.odt");
    fs::write(&odt_path, &rich_docx).expect("write odt");
    assert!(detect_docx_features(&odt_path).is_empty());

    // Feature cluster aggregation ranks highest failing features first.
    let base_vis = VisualComparison {
        baseline_pages: 1,
        roundtrip_pages: 1,
        page_count_match: true,
        page_sizes_match: true,
        min_ssim: 0.99,
        min_worst_tile_ssim: 0.95,
        max_pixel_diff_pct: 0.1,
        min_text_similarity: 1.0,
        all_text_match: true,
        zero_text_pages: 0,
        baseline_has_blank_page: false,
        baseline_render_suspect: false,
        max_line_x_shift_pt: 0.0,
        shifted_line_count: 0,
        shifted_line_samples: Vec::new(),
        pages: Vec::new(),
    };
    let mut c1 = CaseResult {
        key: "a.docx::word::parity".to_owned(),
        fixture: "a.docx".to_owned(),
        engine: "word".to_owned(),
        mode: "parity".to_owned(),
        verdict: CaseVerdict::Fail,
        reasons: vec!["bad".to_owned()],
        parity_debt: Vec::new(),
        duration_ms: 10,
        features: vec!["chart".to_owned(), "sdt".to_owned()],
        visual: Some(VisualComparison {
            min_ssim: 0.80,
            ..base_vis.clone()
        }),
        schema: None,
        structural: None,
    };
    let c2 = CaseResult {
        key: "b.docx::word::parity".to_owned(),
        fixture: "b.docx".to_owned(),
        engine: "word".to_owned(),
        mode: "parity".to_owned(),
        verdict: CaseVerdict::Regressed,
        reasons: vec!["regressed".to_owned()],
        parity_debt: Vec::new(),
        duration_ms: 10,
        features: vec!["chart".to_owned()],
        visual: Some(VisualComparison {
            min_ssim: 0.90,
            ..base_vis.clone()
        }),
        schema: None,
        structural: None,
    };
    c1.features.sort();
    let c3 = CaseResult {
        key: "c.docx::word::parity".to_owned(),
        fixture: "c.docx".to_owned(),
        engine: "word".to_owned(),
        mode: "parity".to_owned(),
        verdict: CaseVerdict::Pass,
        reasons: Vec::new(),
        parity_debt: Vec::new(),
        duration_ms: 10,
        features: vec!["sdt".to_owned()],
        visual: Some(base_vis),
        schema: None,
        structural: None,
    };
    let clusters = aggregate_feature_clusters(&[c1.clone(), c2.clone(), c3.clone()]);
    assert_eq!(clusters[0].feature, "chart");
    assert_eq!(clusters[0].failed + clusters[0].regressed, 2);
    assert_eq!(clusters[1].feature, "sdt");
    assert!((clusters[1].pass_rate_pct - 50.0).abs() < 1e-6);

    write_reports(&dir.0, &[c1, c2, c3]).expect("write cluster report");
    let html = fs::read_to_string(dir.0.join("index.html")).expect("read html");
    assert!(html.contains("Failure Clustering by OOXML Feature"));
    assert!(html.contains("chart"));
}

#[test]
fn loads_suite_manifest_with_path_safety_dedup_and_core_filter() {
    let dir = TempDirGuard::new("suite");
    let fix_dir = dir.0.join("fixtures");
    fs::create_dir_all(&fix_dir).expect("fix dir");
    fs::write(fix_dir.join("01-first.docx"), b"1").expect("01");
    fs::write(fix_dir.join("08-eighth.docx"), b"8").expect("08");
    fs::write(fix_dir.join("09-ninth.docx"), b"9").expect("09");
    fs::write(fix_dir.join("extra.txt"), b"txt").expect("txt");

    let core = discover_core_fixtures(&fix_dir, None, None).expect("core");
    let core_ids: Vec<&str> = core.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(core_ids, vec!["01-first.docx", "08-eighth.docx"]);

    let manifest_path = dir.0.join("smoke.json");
    fs::write(
        &manifest_path,
        r#"{"version":1,"fixtures":["fixtures/01-first.docx","fixtures\\01-first.docx","fixtures/09-ninth.docx"]}"#,
    )
    .expect("write manifest");
    let loaded = load_suite_manifest(&manifest_path, &dir.0).expect("load manifest");
    let ids: Vec<&str> = loaded.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["fixtures/01-first.docx", "fixtures/09-ninth.docx"]
    );

    // Rejects path traversal, absolute paths, unsupported extensions, and missing files.
    for bad in [
        r#"{"version":1,"fixtures":["../escape.docx"]}"#,
        r#"{"version":1,"fixtures":["/abs/doc.docx"]}"#,
        r#"{"version":1,"fixtures":["C:\\abs\\doc.docx"]}"#,
        r#"{"version":1,"fixtures":["fixtures/extra.txt"]}"#,
        r#"{"version":1,"fixtures":["fixtures/missing.docx"]}"#,
        r#"{"version":2,"fixtures":["fixtures/01-first.docx"]}"#,
    ] {
        fs::write(&manifest_path, bad).expect("write bad manifest");
        assert!(
            load_suite_manifest(&manifest_path, &dir.0).is_err(),
            "expected err for {bad}"
        );
    }

    // Smoke + parity auto-selects parity-baseline.json unless overridden.
    let auto_parity = parse_fidelity_args(["--suite", "smoke", "--modes", "parity"]).expect("args");
    assert_eq!(
        auto_parity.baseline_path,
        PathBuf::from(PARITY_BASELINE_PATH)
    );

    let explicit_base = parse_fidelity_args([
        "--suite",
        "smoke",
        "--modes",
        "parity",
        "--baseline",
        "custom.json",
    ])
    .expect("explicit base");
    assert_eq!(explicit_base.baseline_path, PathBuf::from("custom.json"));
}

#[test]
fn aggregates_telemetry_jsonl_logs_and_renders_summary_html() {
    let dir = TempDirGuard::new("telemetry_sum");
    let log_dir = dir.0.join("logs");
    fs::create_dir_all(&log_dir).expect("log dir");
    assert!(
        collect_telemetry_summary(&dir.0)
            .expect("missing empty")
            .is_empty()
    );

    let log_file = log_dir.join("fidelity-telemetry.jsonl");
    let line1 = r#"{"schema_version":1,"timestamp_utc":"2026-12-11T22:00:00Z","app_version":"0.2.2","operation":"convert","source_format":"docx","target_format":"pdf","page_count":2,"diagnostics":[{"kind":"font_outline_fallback_variable","code":"variable_font","count":3}]}"#;
    let line2 = r#"{"schema_version":1,"timestamp_utc":"2026-12-11T22:00:01Z","app_version":"0.2.2","operation":"convert","source_format":"docx","target_format":"pdf","page_count":1,"diagnostics":[{"kind":"font_outline_fallback_variable","code":"variable_font","count":2},{"kind":"unsupported_border_style","code":"border_fallback_solid","count":1}],"overflow_count":4}"#;
    fs::write(&log_file, format!("{line1}\nnot-json\n{line2}\n")).expect("write jsonl");

    let summary = collect_telemetry_summary(&log_dir).expect("collect");
    assert_eq!(
        summary.get("font_outline_fallback_variable:variable_font"),
        Some(&5)
    );
    assert_eq!(
        summary.get("unsupported_border_style:border_fallback_solid"),
        Some(&1)
    );
    assert_eq!(summary.get("overflow"), Some(&4));

    let out_dir = dir.0.join("out");
    write_reports_with_telemetry(&out_dir, &[], &summary).expect("write report");
    let html = fs::read_to_string(out_dir.join("index.html")).expect("read html");
    assert!(html.contains("Fidelity Telemetry (PII-Clean)"));
    assert!(html.contains("font_outline_fallback_variable:variable_font"));
}

#[test]
fn parses_strict_floors_max_x_shift_and_reports_parity_debt() {
    assert!(parse_fidelity_args(["--max-x-shift-pt", "-1"]).is_err());
    assert!(parse_fidelity_args(["--max-x-shift-pt", "NaN"]).is_err());
    let opts = parse_fidelity_args(["--strict-floors", "--max-x-shift-pt", "4.5"]).expect("args");
    assert!(opts.strict_floors);
    assert!((opts.max_x_shift_pt - 4.5).abs() < 1e-9);

    let base_lines = vec![
        PositionedLine {
            page_index: 10,
            min_x_pt: 56.7,
            max_x_pt: 220.0,
            y_pt: 300.0,
            text: "POST /api/v2/drones/{droneId}".to_owned(),
        },
        PositionedLine {
            page_index: 0,
            min_x_pt: 380.0,
            max_x_pt: 520.0,
            y_pt: 100.0,
            text: "Right aligned text width delta".to_owned(),
        },
        PositionedLine {
            page_index: 0,
            min_x_pt: 72.0,
            max_x_pt: 220.0,
            y_pt: 120.0,
            text: "Duplicate identical heading".to_owned(),
        },
        PositionedLine {
            page_index: 1,
            min_x_pt: 72.0,
            max_x_pt: 220.0,
            y_pt: 120.0,
            text: "Duplicate identical heading".to_owned(),
        },
    ];
    let rt_lines = vec![
        // Shifted to different page AND shifted +36pt horizontally
        PositionedLine {
            page_index: 9,
            min_x_pt: 92.7,
            max_x_pt: 256.0,
            y_pt: 310.0,
            text: "POST /api/v2/drones/{droneId}".to_owned(),
        },
        // Same right edge (dx1 = 0) despite slight metric width diff (dx0 = 4pt)
        PositionedLine {
            page_index: 0,
            min_x_pt: 384.0,
            max_x_pt: 520.0,
            y_pt: 100.0,
            text: "Right aligned text width delta".to_owned(),
        },
        PositionedLine {
            page_index: 0,
            min_x_pt: 108.0,
            max_x_pt: 256.0,
            y_pt: 120.0,
            text: "Duplicate identical heading".to_owned(),
        },
    ];
    let (max_shift, shifted_count, samples) = compute_line_x_shifts(&base_lines, &rt_lines, 6.0);
    assert!((max_shift - 36.0).abs() < 1e-6);
    assert_eq!(shifted_count, 1);
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].baseline_page, 11);
    assert_eq!(samples[0].roundtrip_page, 10);

    let mut vis = strict_entry_vis(&BaselineEntry {
        page_count_match: false,
        page_sizes_match: Some(true),
        min_ssim: 0.75,
        min_worst_tile_ssim: Some(0.40),
        max_pixel_diff_pct: Some(25.0),
        max_line_x_shift_pt: Some(36.0),
        all_text_match: false,
        min_text_similarity: 0.80,
        new_schema_errors: 0,
        missing_parts: 0,
        changed_media_parts: 0,
    });
    vis.max_line_x_shift_pt = 36.0;
    vis.shifted_line_count = 1;
    vis.shifted_line_samples = vec![LineXShiftSample {
        text: "POST /api/v2/drones/{droneId}".to_owned(),
        baseline_page: 11,
        roundtrip_page: 10,
        baseline_x_pt: 56.7,
        roundtrip_x_pt: 92.7,
        effective_shift_pt: 36.0,
    }];

    let thresholds = ThresholdConfig::default();
    let baseline = BaselineEntry {
        page_count_match: false,
        page_sizes_match: Some(true),
        min_ssim: 0.75,
        min_worst_tile_ssim: Some(0.40),
        max_pixel_diff_pct: Some(25.0),
        max_line_x_shift_pt: Some(36.0),
        all_text_match: false,
        min_text_similarity: 0.80,
        new_schema_errors: 0,
        missing_parts: 0,
        changed_media_parts: 0,
    };

    // Ratchet passes, while parity_debt and --strict-floors fail with clear reasons.
    let (ratchet_v, ratchet_r) = evaluate_metrics(&vis, None, None, Some(&baseline), &thresholds);
    assert_eq!(ratchet_v, CaseVerdict::Pass, "{ratchet_r:?}");
    let debt = evaluate_parity_debt(&vis, None, None, &thresholds);
    assert!(
        debt.iter()
            .any(|d| d.contains("line horizontal shift 36.00pt"))
    );
    let (strict_v, _) = evaluate_metrics(&vis, None, None, None, &thresholds);
    assert_eq!(strict_v, CaseVerdict::Fail);

    // Report surfaces Parity Debt badge and max_x_shift_pt column.
    let dir = TempDirGuard::new("debt_report");
    let debt_case = CaseResult {
        key: "cir.docx::word::parity".to_owned(),
        fixture: "cir.docx".to_owned(),
        engine: "word".to_owned(),
        mode: "parity".to_owned(),
        verdict: CaseVerdict::Pass,
        reasons: Vec::new(),
        parity_debt: debt,
        duration_ms: 20,
        features: Vec::new(),
        visual: Some(vis),
        schema: None,
        structural: None,
    };
    write_reports(&dir.0, std::slice::from_ref(&debt_case)).expect("write report");
    let tsv = render_tsv(std::slice::from_ref(&debt_case));
    assert!(tsv.contains("max_x_shift_pt\tparity_debt"));
    assert!(tsv.contains("36.00\t"));
    let html = fs::read_to_string(dir.0.join("index.html")).expect("read html");
    assert!(html.contains("Parity Debt"));
    assert!(html.contains("<span class=\"badge debt\">debt</span>"));
    assert!(html.contains("36.00pt"));
}

#[test]
fn parses_corpus_flags_and_discovers_dotx_and_doc_with_ext_offset_limit() {
    let opts = parse_fidelity_args([
        "--ext",
        "dotx,doc",
        "--offset",
        "1",
        "--limit",
        "2",
        "--clean-work",
        "--resume",
        "--max-diff-images",
        "50",
    ])
    .expect("valid corpus flags");
    assert_eq!(
        opts.extensions.as_deref(),
        Some(&["dotx".to_owned(), "doc".to_owned()][..])
    );
    assert_eq!(opts.offset, 1);
    assert_eq!(opts.limit, Some(2));
    assert!(opts.clean_work);
    assert!(opts.resume);
    assert_eq!(opts.max_diff_images, Some(50));

    assert!(parse_fidelity_args(["--ext", "pdf"]).is_err());
    assert!(parse_fidelity_args(["--ext", ""]).is_err());
    assert!(parse_fidelity_args(["--offset", "abc"]).is_err());
    assert!(parse_fidelity_args(["--max-diff-images", "-1"]).is_err());

    let dir = TempDirGuard::new("corpus_discover");
    fs::write(dir.0.join("a.doc"), b"doc").expect("a");
    fs::write(dir.0.join("b.docx"), b"docx").expect("b");
    fs::write(dir.0.join("c.dotx"), b"dotx").expect("c");
    fs::write(dir.0.join("d.odt"), b"odt").expect("d");

    let sel_opts = FidelityOptions {
        inputs: vec![dir.0.clone()],
        inputs_explicit: true,
        extensions: Some(vec!["doc".to_owned(), "dotx".to_owned()]),
        offset: 1,
        limit: Some(1),
        ..FidelityOptions::default()
    };
    let selected = discover_fixtures_for_options(&sel_opts).expect("select");
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, "c.dotx");
    assert_eq!(selected[0].extension, "dotx");
}

#[test]
fn handles_doc_ole2_exemption_and_skips_doc_noop_dirty() {
    let dir = TempDirGuard::new("doc_ole2");
    let doc_path = dir.0.join("legacy.doc");
    let docx_path = dir.0.join("encrypted.docx");
    let ole2_header = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00];
    fs::write(&doc_path, ole2_header).expect("write doc");
    fs::write(&docx_path, ole2_header).expect("write docx");

    assert!(!super::super::is_encrypted_container_for_ext(
        &doc_path, "doc"
    ));
    assert!(super::super::is_encrypted_container_for_ext(
        &docx_path, "docx"
    ));
    assert!(super::super::is_unopenable_source_error(
        "The password is incorrect."
    ));
    assert!(super::super::is_unopenable_source_error(
        "Word cannot open the document."
    ));

    let noop = execute_rocx_pass(&RocxPassRequest {
        rocx_cli: std::path::Path::new("rocx-cli.exe"),
        input: &doc_path,
        ext: "doc",
        mode: TestMode::Noop,
        work_dir: &dir.0.join("w1"),
        log_dir: &dir.0.join("logs"),
        timeout: Duration::from_secs(5),
        default_paper: None,
    });
    assert!(matches!(noop, RocxPassOutcome::Skipped(_)));

    let dirty = execute_rocx_pass(&RocxPassRequest {
        rocx_cli: std::path::Path::new("rocx-cli.exe"),
        input: &doc_path,
        ext: "doc",
        mode: TestMode::Dirty,
        work_dir: &dir.0.join("w2"),
        log_dir: &dir.0.join("logs"),
        timeout: Duration::from_secs(5),
        default_paper: None,
    });
    assert!(matches!(dirty, RocxPassOutcome::Skipped(_)));
}

#[test]
fn resumes_from_results_jsonl_and_caps_large_html_and_diff_budget() {
    let dir = TempDirGuard::new("resume_jsonl");
    let jsonl = dir.0.join("results.jsonl");
    let case_ok = CaseResult {
        key: "a.docx::word::noop".to_owned(),
        fixture: "a.docx".to_owned(),
        engine: "word".to_owned(),
        mode: "noop".to_owned(),
        verdict: CaseVerdict::Pass,
        reasons: Vec::new(),
        parity_debt: Vec::new(),
        duration_ms: 10,
        features: Vec::new(),
        visual: None,
        schema: None,
        structural: None,
    };
    let mut writer = fs::File::create(&jsonl).expect("create jsonl");
    super::super::append_case_jsonl(&mut writer, &case_ok).expect("append ok");
    writer
        .write_all(b"{\"key\":\"truncated-partial")
        .expect("append truncated tail");
    drop(writer);

    let loaded = super::super::load_resumed_cases(&jsonl).expect("load resumed");
    assert_eq!(loaded.len(), 1);
    assert!(loaded.contains_key("a.docx::word::noop"));

    let a = RgbaImage::from_pixel(16, 16, Rgba([255, 255, 255, 255]));
    let mut b = RgbaImage::from_pixel(16, 16, Rgba([255, 255, 255, 255]));
    for y in 0..8 {
        for x in 0..8 {
            b.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
    let diff_dir = dir.0.join("diffs");
    let vis_opts = VisualCompareOptions {
        dpi: 150,
        ssim_floor: 0.98,
        worst_tile_ssim_floor: 0.70,
        max_x_shift_pt: 6.0,
        save_all_diffs: false,
        diff_dir: &diff_dir,
        report_root: &dir.0,
    };
    let mut budget = 0usize;
    let cmp_budget_zero = super::super::visual::compare_rendered_pages_with_budget(
        std::slice::from_ref(&a),
        std::slice::from_ref(&b),
        &["hi".to_owned()],
        &["hi".to_owned()],
        &vis_opts,
        Some(&mut budget),
    )
    .expect("compare with zero budget");
    assert!(cmp_budget_zero.pages[0].diff_image_rel.is_none());
    let _ = (
        RenderedBaseline {
            pages: vec![a],
            texts: vec!["hi".to_owned()],
            lines: Vec::new(),
        },
        compare_pdf_against_baseline,
        compare_pdfs,
        validate_schema_pair,
    );

    // Large HTML capping (> 5000 cases) renders summary & non-passing subset only.
    let mut large_cases = Vec::with_capacity(5005);
    for idx in 0..5004 {
        let mut c = case_ok.clone();
        c.key = format!("doc_{idx}.docx::word::noop");
        c.fixture = format!("doc_{idx}.docx");
        large_cases.push(c);
    }
    let mut fail_case = case_ok.clone();
    fail_case.key = "bad.docx::word::noop".to_owned();
    fail_case.fixture = "bad.docx".to_owned();
    fail_case.verdict = CaseVerdict::Fail;
    fail_case.reasons = vec!["broken".to_owned()];
    large_cases.push(fail_case);

    let html = render_html(&super::super::report::FidelityReport {
        total_cases: large_cases.len(),
        passed: 5004,
        skipped: 0,
        failed: 1,
        regressed: 0,
        parity_debt_cases: 0,
        feature_clusters: Vec::new(),
        telemetry_summary: BTreeMap::new(),
        cases: large_cases,
    });
    assert!(html.contains("Large corpus note:"));
    assert!(html.contains("bad.docx"));
    assert!(!html.contains("doc_0.docx"));

    assert!(super::super::is_unopenable_source_error(
        "Office has detected a problem with this file. To help protect your computer this file cannot be opened."
    ));
    assert!(super::super::is_unopenable_source_error(
        "You are attempting to open a file type that is blocked by your File Block settings in the Trust Center."
    ));
}

#[test]
fn page_sizes_match_is_independent_of_page_count_mismatch() {
    let page = RgbaImage::from_pixel(1240, 1754, Rgba([255, 255, 255, 255]));
    let dir = TempDirGuard::new("page_size_indep");
    let opts = VisualCompareOptions {
        dpi: 150,
        ssim_floor: 0.98,
        worst_tile_ssim_floor: 0.70,
        max_x_shift_pt: 6.0,
        save_all_diffs: false,
        diff_dir: &dir.0.join("diffs"),
        report_root: &dir.0,
    };
    let cmp = compare_rendered_pages(
        &[page.clone(), page.clone()],
        std::slice::from_ref(&page),
        &["p1".to_owned(), "p2".to_owned()],
        &["p1".to_owned()],
        &opts,
    )
    .expect("compare mismatched page count");
    assert!(!cmp.page_count_match);
    assert!(
        cmp.page_sizes_match,
        "matching dimensions on compared pages must keep page_sizes_match true"
    );

    let letter = RgbaImage::from_pixel(1275, 1650, Rgba([255, 255, 255, 255]));
    let cmp_diff_size = compare_rendered_pages(
        &[page.clone(), page],
        &[letter],
        &["p1".to_owned(), "p2".to_owned()],
        &["p1".to_owned()],
        &opts,
    )
    .expect("compare mismatched page size");
    assert!(!cmp_diff_size.page_count_match);
    assert!(!cmp_diff_size.page_sizes_match);
}

#[test]
fn compare_zip_parts_ignores_dropped_orphaned_rels_but_flags_owned_rels() {
    let orig = make_zip(&[
        (
            "[Content_Types].xml",
            CompressionMethod::Deflated,
            b"<Types/>",
        ),
        (
            "word/document.xml",
            CompressionMethod::Deflated,
            b"<w:document/>",
        ),
        (
            "word/_rels/document.xml.rels",
            CompressionMethod::Deflated,
            b"<Relationships/>",
        ),
        // Orphaned: word/comments.xml does not exist in orig.
        (
            "word/_rels/comments.xml.rels",
            CompressionMethod::Deflated,
            b"<Relationships/>",
        ),
    ]);
    let rt_clean = make_zip(&[
        (
            "[Content_Types].xml",
            CompressionMethod::Deflated,
            b"<Types/>",
        ),
        (
            "word/document.xml",
            CompressionMethod::Deflated,
            b"<w:document/>",
        ),
        (
            "word/_rels/document.xml.rels",
            CompressionMethod::Deflated,
            b"<Relationships/>",
        ),
    ]);
    let rep = compare_zip_parts(&orig, &rt_clean).expect("compare clean");
    assert!(
        rep.missing_parts.is_empty(),
        "dropping orphaned comments.xml.rels should not fail missing_parts: {:?}",
        rep.missing_parts
    );

    let rt_missing_doc_rels = make_zip(&[
        (
            "[Content_Types].xml",
            CompressionMethod::Deflated,
            b"<Types/>",
        ),
        (
            "word/document.xml",
            CompressionMethod::Deflated,
            b"<w:document/>",
        ),
    ]);
    let rep_bad = compare_zip_parts(&orig, &rt_missing_doc_rels).expect("compare missing owned");
    assert_eq!(rep_bad.missing_parts, vec!["word/_rels/document.xml.rels"]);
}

#[test]
fn compare_zip_parts_ignores_sanitized_ole_embeddings_but_flags_valid_ones() {
    use super::super::structural::is_expected_sanitized_ole;

    let ole_magic = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1valid-ole-payload";
    let pe_magic = b"MZ\x90\x00\x03\x00\x00\x00fake-pe";
    let orig = make_zip(&[
        (
            "[Content_Types].xml",
            CompressionMethod::Deflated,
            b"<Types/>",
        ),
        (
            "word/document.xml",
            CompressionMethod::Deflated,
            b"<w:document/>",
        ),
        (
            "word/embeddings/valid.bin",
            CompressionMethod::Deflated,
            ole_magic,
        ),
        (
            "word/embeddings/empty.bin",
            CompressionMethod::Deflated,
            b"",
        ),
        (
            "word/embeddings/payload.bin",
            CompressionMethod::Deflated,
            pe_magic,
        ),
        (
            "word/embeddings/script.bat",
            CompressionMethod::Deflated,
            b"@echo hi",
        ),
    ]);
    let rt_sanitized = make_zip(&[
        (
            "[Content_Types].xml",
            CompressionMethod::Deflated,
            b"<Types/>",
        ),
        (
            "word/document.xml",
            CompressionMethod::Deflated,
            b"<w:document/>",
        ),
        (
            "word/embeddings/valid.bin",
            CompressionMethod::Deflated,
            ole_magic,
        ),
    ]);
    let rep_ok = compare_zip_parts(&orig, &rt_sanitized).expect("compare sanitized");
    assert!(
        rep_ok.missing_parts.is_empty(),
        "policy-sanitized embeddings should not fail missing_parts: {:?}",
        rep_ok.missing_parts
    );

    let rt_dropped_valid = make_zip(&[
        (
            "[Content_Types].xml",
            CompressionMethod::Deflated,
            b"<Types/>",
        ),
        (
            "word/document.xml",
            CompressionMethod::Deflated,
            b"<w:document/>",
        ),
    ]);
    let rep_bad = compare_zip_parts(&orig, &rt_dropped_valid).expect("compare dropped valid");
    assert_eq!(rep_bad.missing_parts, vec!["word/embeddings/valid.bin"]);
    assert_eq!(
        rep_bad.lost_extension_parts,
        vec!["word/embeddings/valid.bin"]
    );

    // Oversized OLE embedding (> MAX_EMBEDDED_OBJECT_BYTES) is exempted; non-embedding parts are not.
    let oversized = vec![0xAAu8; rocx_store::MAX_EMBEDDED_OBJECT_BYTES + 1];
    assert!(is_expected_sanitized_ole(
        "word/embeddings/big.bin",
        &oversized
    ));
    assert!(!is_expected_sanitized_ole(
        "word/embeddings/small.bin",
        ole_magic
    ));
    assert!(!is_expected_sanitized_ole("word/media/empty.png", b""));
}

#[test]
fn diff_validator_reports_uses_signature_counts_without_200_error_truncation_false_positives() {
    use super::super::schema::{SchemaSignatureCount, ValidatorJsonReport, diff_validator_reports};

    // Original had 250 errors: 200 in styles.xml (in `errors`) and 50 in document.xml (only in `signature_counts`).
    // Roundtrip fixed styles.xml, leaving only the 50 pre-existing document.xml errors.
    let orig = ValidatorJsonReport {
        valid: false,
        error_count: 250,
        errors: vec![SchemaErrorEntry {
            id: "Sch_UnexpectedElementContentExpectingComplex".to_owned(),
            part: "/word/styles.xml".to_owned(),
            path: "/w:styles[1]".to_owned(),
            description: "style order".to_owned(),
        }],
        truncated: false,
        signature_counts: vec![
            SchemaSignatureCount {
                id: "Sch_UnexpectedElementContentExpectingComplex".to_owned(),
                part: "/word/styles.xml".to_owned(),
                path: "/w:styles[1]".to_owned(),
                count: 200,
                sample_description: "style order".to_owned(),
            },
            SchemaSignatureCount {
                id: "Sch_AttributeUnionFailedEx".to_owned(),
                part: "/word/document.xml".to_owned(),
                path: "/w:document[1]/w:body[1]/w:p[1]".to_owned(),
                count: 50,
                sample_description: "hash color".to_owned(),
            },
        ],
    };
    let rt_cleaned = ValidatorJsonReport {
        valid: false,
        error_count: 50,
        errors: vec![SchemaErrorEntry {
            id: "Sch_AttributeUnionFailedEx".to_owned(),
            part: "/word/document.xml".to_owned(),
            path: "/w:document[1]/w:body[1]/w:p[1]".to_owned(),
            description: "hash color".to_owned(),
        }],
        truncated: false,
        signature_counts: vec![SchemaSignatureCount {
            id: "Sch_AttributeUnionFailedEx".to_owned(),
            part: "/word/document.xml".to_owned(),
            path: "/w:document[1]/w:body[1]/w:p[1]".to_owned(),
            count: 50,
            sample_description: "hash color".to_owned(),
        }],
    };
    let (new_cnt, samples, note) = diff_validator_reports(&orig, &rt_cleaned);
    assert_eq!(new_cnt, 0);
    assert!(samples.is_empty());
    assert!(note.is_none());

    // Genuine new error in roundtrip is still caught.
    let mut rt_regressed = rt_cleaned;
    rt_regressed.error_count = 51;
    rt_regressed.signature_counts.push(SchemaSignatureCount {
        id: "Sch_MissRequiredAttribute".to_owned(),
        part: "/word/document.xml".to_owned(),
        path: "/w:document[1]/w:body[1]/w:p[9]".to_owned(),
        count: 1,
        sample_description: "missing val".to_owned(),
    });
    let (reg_cnt, reg_samples, _) = diff_validator_reports(&orig, &rt_regressed);
    assert_eq!(reg_cnt, 1);
    assert_eq!(reg_samples.len(), 1);
    assert_eq!(reg_samples[0].id, "Sch_MissRequiredAttribute");
}

#[test]
fn baseline_render_suspect_allows_isolated_blank_page_when_other_pages_render() {
    let dir = TempDirGuard::new("baseline_render_suspect");
    let blank = RgbaImage::from_pixel(32, 32, Rgba([255, 255, 255, 255]));
    let mut inked = blank.clone();
    for y in 4..16 {
        for x in 4..20 {
            inked.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
    let opts = VisualCompareOptions {
        dpi: 72,
        ssim_floor: 0.99,
        worst_tile_ssim_floor: 0.70,
        max_x_shift_pt: 2.0,
        save_all_diffs: false,
        diff_dir: &dir.0,
        report_root: &dir.0,
    };

    // Multi-page doc where page 1 renders visibly and page 2 has white-colored footer text.
    let mixed = compare_rendered_pages(
        &[inked.clone(), blank.clone()],
        &[inked.clone(), blank.clone()],
        &["Visible body".to_owned(), "White footer".to_owned()],
        &["Visible body".to_owned(), "White footer".to_owned()],
        &opts,
    )
    .expect("mixed compare");
    assert!(mixed.baseline_has_blank_page);
    assert!(!mixed.baseline_render_suspect);

    // Multi-page doc where every text-bearing page is blank still triggers suspect render.
    let all_blank = compare_rendered_pages(
        &[blank.clone(), blank.clone()],
        &[blank.clone(), blank.clone()],
        &["Missing page 1".to_owned(), "Missing page 2".to_owned()],
        &["Missing page 1".to_owned(), "Missing page 2".to_owned()],
        &opts,
    )
    .expect("all blank compare");
    assert!(all_blank.baseline_render_suspect);
}

#[test]
fn is_unopenable_source_error_recognizes_word_source_crashes_and_invalid_drawing_nesting() {
    use super::super::is_unopenable_source_error;

    assert!(is_unopenable_source_error(
        "baseline render (word) failed: exited with 1: You can't put drawing objects into a text box, callout, comment, footnote, or endnote."
    ));
    assert!(is_unopenable_source_error(
        "baseline render (word) failed: exited with 1: The remote procedure call failed. (0x800706BE)"
    ));
    assert!(is_unopenable_source_error(
        "baseline render (word) failed: exited with 1: There are too many edits in the document. This operation will be incomplete. Save your work."
    ));
    assert!(is_unopenable_source_error(
        "baseline render (word) failed: exited with 1: Could not get dispatch ID for SaveAs2 (error: 0x800706BA))."
    ));
    assert!(is_unopenable_source_error(
        "baseline render (word) failed: exited with 1: 0x800A175D"
    ));
    assert!(!is_unopenable_source_error(
        "baseline render (word) failed: timed out after 60s"
    ));
}

#[test]
fn baseline_skip_reason_skips_all_word_baseline_failures_without_relaxing_other_engines() {
    use super::super::baseline_skip_reason;

    for err in [
        "baseline render (word) failed: timed out after 60s",
        "baseline render (word) failed: exited with 1: There is not enough memory or disk space to update the display.",
        "baseline render (word) failed: exited with 1: Word produced missing or empty PDF at out.pdf",
        "baseline render (word) failed: exited with 1: You cannot close Microsoft Word because a dialog box is open.",
        "baseline render (word) failed: exited with 1: The operation is canceled.",
        "baseline render (word) failed: exited with 1: The file appears to be corrupted.",
    ] {
        assert!(
            baseline_skip_reason(EngineKind::Word, err).is_some(),
            "expected Word baseline skip for: {err}"
        );
    }

    assert!(
        baseline_skip_reason(
            EngineKind::LibreOffice,
            "baseline render (libreoffice) failed: exited with 1: The file appears to be corrupted."
        )
        .is_some()
    );
    assert!(
        baseline_skip_reason(
            EngineKind::LibreOffice,
            "baseline render (libreoffice) failed: timed out after 60s"
        )
        .is_none()
    );
}
