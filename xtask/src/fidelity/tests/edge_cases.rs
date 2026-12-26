use std::fs;
use std::time::Duration;

use zip::CompressionMethod;

use super::super::schema::{
    SchemaErrorEntry, SchemaSignatureCount, ValidatorJsonReport, diff_validator_reports,
    validate_odt_bytes, validate_odt_container, validate_schema_pair,
};
use super::super::visual::{
    VisualCompareOptions, compare_pdf_against_baseline, extract_pdf_page_texts_and_lines,
    premul_to_straight_rgba, prepare_baseline_pdf, rasterize_pdf,
};
use super::super::{
    append_case_jsonl, case_key, is_encrypted_container_for_ext, is_encrypted_ole2_bytes,
    is_encrypted_ole2_file, load_resumed_cases, open_results_jsonl, prepare_log_dir,
    print_case_line_with_progress, run_fidelity_cli, sanitize_slug, staged_eval_path,
    summarize_or_fail,
};
use super::{
    CaseResult, CaseVerdict, DiscoveredFixture, EngineKind, FidelityOptions, TempDirGuard,
    TestMode, make_zip,
};

fn build_minimal_pdf(text: &str) -> Vec<u8> {
    let stream = format!("BT /F1 14 Tf 72 720 Td ({text}) Tj ET");
    let objs = [
        "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n".to_owned(),
        "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n".to_owned(),
        "3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>\nendobj\n".to_owned(),
        "4 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n".to_owned(),
        format!(
            "5 0 obj\n<< /Length {} >>\nstream\n{stream}\nendstream\nendobj\n",
            stream.len()
        ),
    ];
    let mut out = Vec::from(&b"%PDF-1.4\n"[..]);
    let mut offsets = Vec::with_capacity(objs.len());
    for obj in &objs {
        offsets.push(out.len());
        out.extend_from_slice(obj.as_bytes());
    }
    let xref_pos = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
            objs.len() + 1
        )
        .as_bytes(),
    );
    out
}

#[test]
fn schema_validator_diff_and_odt_checks_cover_all_error_branches() {
    // 1. diff_validator_reports with signature_counts, rule normalization, truncation, and count rise.
    let orig = ValidatorJsonReport {
        valid: false,
        error_count: 2,
        errors: Vec::new(),
        truncated: false,
        signature_counts: vec![SchemaSignatureCount {
            id: "Sch_UnexpectedElementContentExpectingComplex".to_owned(),
            part: "/word/document.xml".to_owned(),
            path: "/w:document/w:body".to_owned(),
            count: 2,
            sample_description: "orig".to_owned(),
        }],
    };
    let rt = ValidatorJsonReport {
        valid: false,
        error_count: 5,
        errors: Vec::new(),
        truncated: true,
        signature_counts: vec![
            SchemaSignatureCount {
                id: "Sch_InvalidElementContentExpectingComplex".to_owned(),
                part: "/word/document.xml".to_owned(),
                path: "/w:document/w:body".to_owned(),
                count: 2,
                sample_description: "normalized match".to_owned(),
            },
            SchemaSignatureCount {
                id: "Sch_AttributeInvalid".to_owned(),
                part: "/word/styles.xml".to_owned(),
                path: "/w:styles".to_owned(),
                count: 1,
                sample_description: "new err".to_owned(),
            },
        ],
    };
    let (new_errs, samples, note) = diff_validator_reports(&orig, &rt);
    assert_eq!(new_errs, 3); // max(1 added signature, 5 - 2 error_count delta)
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].id, "Sch_AttributeInvalid");
    assert!(note.is_some());

    // 2. Fallback to error list when signature_counts are empty.
    let orig_list = ValidatorJsonReport {
        valid: false,
        error_count: 1,
        errors: vec![SchemaErrorEntry {
            id: "A".to_owned(),
            part: "/p".to_owned(),
            path: "/x".to_owned(),
            description: "d".to_owned(),
        }],
        truncated: false,
        signature_counts: Vec::new(),
    };
    let rt_list = ValidatorJsonReport {
        valid: false,
        error_count: 3,
        errors: vec![
            SchemaErrorEntry {
                id: "A".to_owned(),
                part: "/p".to_owned(),
                path: "/x".to_owned(),
                description: "d".to_owned(),
            },
            SchemaErrorEntry {
                id: "B".to_owned(),
                part: "/p".to_owned(),
                path: "/y".to_owned(),
                description: "d2".to_owned(),
            },
        ],
        truncated: false,
        signature_counts: Vec::new(),
    };
    let (new_list, sample_list, list_note) = diff_validator_reports(&orig_list, &rt_list);
    assert_eq!(new_list, 2);
    assert_eq!(sample_list.len(), 1);
    assert!(list_note.is_none());

    // 3. ODT container validation error paths.
    assert_eq!(validate_odt_bytes(b"not a zip")[0].id, "OdfInvalidZip");
    assert_eq!(validate_odt_bytes(&make_zip(&[]))[0].id, "OdfEmptyArchive");

    let bad_odt = make_zip(&[
        (
            "content.xml",
            CompressionMethod::Deflated,
            b"<root><unclosed>",
        ),
        (
            "META-INF/manifest.xml",
            CompressionMethod::Deflated,
            b"<manifest></wrong>",
        ),
    ]);
    let bad_ids: Vec<String> = validate_odt_bytes(&bad_odt)
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert!(bad_ids.contains(&"OdfMimetypeNotFirst".to_owned()));
    assert!(bad_ids.contains(&"OdfMimetypeCompressed".to_owned()));
    assert!(bad_ids.contains(&"OdfMimetypeValue".to_owned()));
    assert!(bad_ids.contains(&"OdfMalformedXml".to_owned()));

    let missing_req = make_zip(&[(
        "mimetype",
        CompressionMethod::Stored,
        b"application/vnd.oasis.opendocument.text",
    )]);
    let missing_ids: Vec<String> = validate_odt_bytes(&missing_req)
        .into_iter()
        .map(|e| e.id)
        .collect();
    assert!(missing_ids.contains(&"OdfMissingPart".to_owned()));

    let good_odt = make_zip(&[
        (
            "mimetype",
            CompressionMethod::Stored,
            b"application/vnd.oasis.opendocument.text",
        ),
        ("content.xml", CompressionMethod::Deflated, b"<doc/>"),
        (
            "META-INF/manifest.xml",
            CompressionMethod::Deflated,
            b"<manifest/>",
        ),
    ]);
    assert!(validate_odt_bytes(&good_odt).is_empty());

    let dir = TempDirGuard::new("schema-odt");
    let orig_path = dir.0.join("orig.odt");
    let rt_path = dir.0.join("rt.odt");
    fs::write(&orig_path, &good_odt).unwrap();
    fs::write(&rt_path, &bad_odt).unwrap();
    assert_eq!(
        validate_odt_container(&dir.0.join("missing.odt"))[0].id,
        "OdfReadFailed"
    );

    let pair = validate_schema_pair("odt", &orig_path, &rt_path, Duration::from_secs(5));
    assert!(pair.available);
    assert_eq!(pair.original_errors, 0);
    assert!(pair.new_errors > 0);

    let unsupported = validate_schema_pair("rtf", &orig_path, &rt_path, Duration::from_secs(5));
    assert!(!unsupported.available);
}

#[test]
fn visual_pdf_rasterize_text_extract_and_compare_work_on_synthetic_pdfs() {
    assert!(rasterize_pdf(b"not a pdf", 72).is_err());
    assert!(extract_pdf_page_texts_and_lines(b"not a pdf").is_err());

    let straight = premul_to_straight_rgba(&[0, 0, 0, 0, 200, 100, 50, 255, 64, 32, 16, 128]);
    assert_eq!(&straight[0..8], &[0, 0, 0, 0, 200, 100, 50, 255]);
    assert!(straight[8] >= 127 && straight[11] == 128);

    let pdf_a = build_minimal_pdf("Hello Rocx Fidelity Verification Line");
    let pdf_b = build_minimal_pdf("Hello Rocx Fidelity Different Text!!");
    let imgs = rasterize_pdf(&pdf_a, 72).expect("rasterize minimal pdf");
    assert_eq!(imgs.len(), 1);
    let (texts, lines) = extract_pdf_page_texts_and_lines(&pdf_a).expect("extract text");
    assert!(texts[0].contains("Hello Rocx Fidelity"));
    assert!(!lines.is_empty());

    let dir = TempDirGuard::new("visual-pdf");
    let diff_dir = dir.0.join("diffs");
    let base = prepare_baseline_pdf(&pdf_a, 72).expect("prepare baseline");
    let opts = VisualCompareOptions {
        dpi: 72,
        ssim_floor: 0.99,
        worst_tile_ssim_floor: 0.99,
        max_x_shift_pt: 2.0,
        save_all_diffs: true,
        diff_dir: &diff_dir,
        report_root: &dir.0,
    };
    let mut budget = Some(2usize);
    let same = compare_pdf_against_baseline(&base, &pdf_a, &opts, budget.as_mut())
        .expect("compare identical pdf");
    assert!(same.page_count_match);
    assert!(same.min_ssim > 0.999);
    assert!(same.pages[0].diff_image_rel.is_some());
    assert_eq!(budget, Some(1));

    let diff = compare_pdf_against_baseline(&base, &pdf_b, &opts, budget.as_mut())
        .expect("compare differing pdf");
    assert!(diff.min_text_similarity < 1.0);
    assert_eq!(budget, Some(0));
}

#[test]
fn fidelity_mod_helpers_cover_resume_ole2_slugs_and_summaries() {
    assert!(run_fidelity_cli(["--help"]).is_ok());
    assert_eq!(
        case_key("doc1", EngineKind::LibreOffice, TestMode::Noop),
        "doc1::libreoffice::noop"
    );
    assert_eq!(sanitize_slug("a/b c.docx"), "a_b_c_docx");
    let long_slug = sanitize_slug(&"very-long-fixture-name-".repeat(4));
    assert!(long_slug.len() <= 48);

    let dir = TempDirGuard::new("mod-helpers");
    let log_dir = dir.0.join("logs");
    fs::create_dir_all(&log_dir).unwrap();
    let active = log_dir.join("fidelity-telemetry.jsonl");
    fs::write(&active, b"{}").unwrap();
    prepare_log_dir(&log_dir, true);
    assert!(active.is_file());
    prepare_log_dir(&log_dir, false);
    assert!(!active.is_file());

    // OLE2 encrypted detection: `.docx` with OLE2 magic is encrypted; `.doc` is valid CFB.
    let ole2_magic = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00];
    assert!(is_encrypted_ole2_bytes(&ole2_magic));
    assert!(!is_encrypted_ole2_bytes(b"PK\x03\x04"));
    let enc_docx = dir.0.join("enc.docx");
    fs::write(&enc_docx, ole2_magic).unwrap();
    assert!(is_encrypted_ole2_file(&enc_docx));
    assert!(!is_encrypted_ole2_file(&dir.0.join("missing.docx")));
    assert!(is_encrypted_container_for_ext(&enc_docx, "docx"));
    assert!(!is_encrypted_container_for_ext(&enc_docx, "doc"));

    // staged_eval_path bounds >64-char filenames.
    let long_name = format!("{}.docx", "a".repeat(80));
    let fixture = DiscoveredFixture {
        id: "suite/long".to_owned(),
        path: dir.0.join(&long_name),
        extension: "docx".to_owned(),
    };
    let staged = staged_eval_path(&dir.0, &fixture, EngineKind::Word);
    assert!(staged.file_name().unwrap().to_string_lossy().len() <= 64);

    // results.jsonl write, append, resume load (including blank + invalid lines skipped).
    let jsonl = dir.0.join("results.jsonl");
    assert!(load_resumed_cases(&jsonl).unwrap().is_empty());
    let pass_case = CaseResult {
        key: "k1".to_owned(),
        fixture: "f1".to_owned(),
        engine: "libreoffice".to_owned(),
        mode: "noop".to_owned(),
        verdict: CaseVerdict::Pass,
        reasons: Vec::new(),
        parity_debt: vec!["ssim below floor".to_owned()],
        duration_ms: 10,
        features: Vec::new(),
        visual: None,
        schema: None,
        structural: None,
    };
    let fail_case = CaseResult {
        key: "k2".to_owned(),
        verdict: CaseVerdict::Fail,
        reasons: vec!["boom".to_owned()],
        parity_debt: Vec::new(),
        ..pass_case.clone()
    };
    {
        let mut w = open_results_jsonl(&jsonl, false).unwrap();
        append_case_jsonl(&mut w, &pass_case).unwrap();
    }
    {
        let mut w = open_results_jsonl(&jsonl, true).unwrap();
        use std::io::Write as _;
        writeln!(w).unwrap();
        writeln!(w, "not valid json").unwrap();
        append_case_jsonl(&mut w, &fail_case).unwrap();
    }
    let loaded = load_resumed_cases(&jsonl).unwrap();
    assert_eq!(loaded.len(), 2);
    assert!(loaded.contains_key("k1") && loaded.contains_key("k2"));

    print_case_line_with_progress(1, 2, &pass_case);
    print_case_line_with_progress(2, 2, &fail_case);

    let opts = FidelityOptions {
        output_dir: dir.0.clone(),
        ..FidelityOptions::default()
    };
    assert!(summarize_or_fail(&opts, &[pass_case]).is_ok());
    assert!(summarize_or_fail(&opts, &[fail_case]).is_err());
}
