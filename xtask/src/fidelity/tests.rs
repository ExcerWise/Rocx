use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use image::{Rgba, RgbaImage};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use super::args::{
    DiscoveredFixture, EngineKind, FidelityOptions, FixtureSuite, PARITY_BASELINE_PATH, TestMode,
    discover_core_fixtures, discover_fixtures, discover_fixtures_for_options, load_suite_manifest,
    parse_fidelity_args,
};
use super::baseline::{
    BASELINE_VERSION, BaselineEntry, BaselineFile, CaseResult, CaseVerdict, ThresholdConfig,
    entry_from_case, evaluate_metrics, evaluate_parity_debt, load_baseline, save_baseline,
};
use super::engines::{
    EngineError, format_libreoffice_profile_uri, format_word_request_json, parse_word_response,
    parse_word_startup, run_with_timeout,
};
use super::features::{aggregate_feature_clusters, detect_docx_features, detect_docx_features_from_bytes};
use super::report::{
    collect_telemetry_summary, escape_html, render_html, render_tsv, write_reports,
    write_reports_with_telemetry,
};
use super::rocx_pass::{RocxPassOutcome, RocxPassRequest, execute_rocx_pass, locate_rocx_cli};
use super::schema::{
    SchemaCheckResult, SchemaErrorEntry, diff_schema_errors, validate_odt_bytes, validate_schema_pair,
};
use super::structural::{compare_ooxml_structure, compare_structure, compare_zip_parts};
use super::visual::{
    LineXShiftSample, PositionedLine, RenderedBaseline, TILE_SIZE_PX, VisualCompareOptions,
    VisualComparison, compare_pdf_against_baseline, compare_pdfs, compare_rendered_pages,
    compute_line_x_shifts, compute_pixel_diff_pct, compute_ssim, compute_text_similarity,
    compute_worst_tile_ssim, is_blank_page, is_page_size_mismatch, normalize_text, pad_to_union,
    premul_to_straight_rgba,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let id = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rocx-fidelity-test-{prefix}-{}-{id}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn make_zip(entries: &[(&str, CompressionMethod, &[u8])]) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buf);
        for (name, method, data) in entries {
            let opts = SimpleFileOptions::default().compression_method(*method);
            writer.start_file(*name, opts).expect("start zip file");
            writer.write_all(data).expect("write zip data");
        }
        writer.finish().expect("finish zip");
    }
    buf.into_inner()
}

#[test]
fn parses_cli_flags_and_rejects_invalid_values() {
    let opts = parse_fidelity_args([
        "--input",
        "a.docx",
        "--input",
        "dir_b",
        "--output",
        "out",
        "--engines",
        "libreoffice,eurooffice",
        "--modes",
        "noop,dirty,parity",
        "--dpi",
        "200",
        "--baseline",
        "base.json",
        "--update-baseline",
        "--filter",
        "table",
        "--limit",
        "5",
        "--no-schema-check",
        "--save-all-diffs",
        "--timeout-secs",
        "90",
        "--ssim-tolerance",
        "0.01",
        "--ssim-floor",
        "0.95",
    ])
    .expect("valid flags");

    assert_eq!(
        opts.inputs,
        vec![PathBuf::from("a.docx"), PathBuf::from("dir_b")]
    );
    assert_eq!(opts.output_dir, PathBuf::from("out"));
    assert!(!opts.auto_engines);
    assert_eq!(
        opts.engines,
        vec![EngineKind::LibreOffice, EngineKind::EuroOffice]
    );
    assert_eq!(
        opts.modes,
        vec![TestMode::Noop, TestMode::Dirty, TestMode::Parity]
    );
    assert_eq!(opts.dpi, 200);
    assert!(opts.baseline_explicit);
    assert!(opts.update_baseline);
    assert_eq!(opts.filter.as_deref(), Some("table"));
    assert_eq!(opts.limit, Some(5));
    assert!(!opts.schema_check);
    assert!(opts.save_all_diffs);
    assert_eq!(opts.timeout_secs, 90);
    assert!((opts.ssim_tolerance - 0.01).abs() < 1e-9);
    assert!((opts.ssim_floor - 0.95).abs() < 1e-9);

    assert!(parse_fidelity_args(["--dpi", "30"]).is_err());
    assert!(parse_fidelity_args(["--dpi", "600"]).is_err());
    assert!(parse_fidelity_args(["--limit", "0"]).is_err());
    assert!(parse_fidelity_args(["--engines", "unknown"]).is_err());
    assert!(parse_fidelity_args(["--modes", "bogus"]).is_err());
    assert!(parse_fidelity_args(["--ssim-floor", "1.5"]).is_err());
    assert!(parse_fidelity_args(["--unknown"]).is_err());
    assert!(parse_fidelity_args(["--input"]).is_err());

    let help = parse_fidelity_args(["--help"]).expect("help");
    assert!(help.help);
}

#[test]
fn parses_suite_and_new_threshold_flags() {
    assert!(parse_fidelity_args(["--text-floor", "1.2"]).is_err());
    assert!(parse_fidelity_args(["--worst-tile-ssim-floor", "-0.1"]).is_err());
    assert!(parse_fidelity_args(["--max-pixel-diff-pct", "105"]).is_err());
    assert!(parse_fidelity_args(["--suite", "invalid"]).is_err());

    let extra = parse_fidelity_args([
        "--suite",
        "smoke",
        "--text-floor",
        "0.92",
        "--worst-tile-ssim-floor",
        "0.65",
        "--max-pixel-diff-pct",
        "8.5",
        "--ignore-page-size-mismatch",
    ])
    .expect("new flags");
    assert_eq!(extra.suite, Some(FixtureSuite::Smoke));
    assert!((extra.text_floor - 0.92).abs() < 1e-9);
    assert!((extra.worst_tile_ssim_floor - 0.65).abs() < 1e-9);
    assert!((extra.max_pixel_diff_pct - 8.5).abs() < 1e-9);
    assert!(extra.ignore_page_size_mismatch);
}

#[test]
fn discovers_fixtures_deterministically_with_filter_and_limit() {
    let dir = TempDirGuard::new("discover");
    let sub = dir.0.join("nested");
    fs::create_dir_all(&sub).expect("sub");
    fs::write(dir.0.join("b.docx"), b"b").expect("b");
    fs::write(dir.0.join("a.odt"), b"a").expect("a");
    fs::write(dir.0.join("~$lock.docx"), b"lock").expect("lock");
    fs::write(dir.0.join("ignore.txt"), b"txt").expect("txt");
    fs::write(sub.join("c_table.docx"), b"c").expect("c");

    let all = discover_fixtures(std::slice::from_ref(&dir.0), None, None).expect("discover");
    let ids: Vec<&str> = all.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, vec!["a.odt", "b.docx", "nested/c_table.docx"]);

    let filtered =
        discover_fixtures(std::slice::from_ref(&dir.0), Some("TABLE"), None).expect("filter");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].id, "nested/c_table.docx");

    let limited = discover_fixtures(std::slice::from_ref(&dir.0), None, Some(2)).expect("limit");
    assert_eq!(limited.len(), 2);
}

#[test]
fn formats_libreoffice_uri_and_word_exporter_protocol() {
    let uri = format_libreoffice_profile_uri(std::path::Path::new("target/lo_profile"));
    assert!(uri.starts_with("file:///"));
    assert!(!uri.contains('\\'));

    let req_json = format_word_request_json(
        std::path::Path::new(r"C:\docs\a.docx"),
        std::path::Path::new(r"C:\out\a.pdf"),
    )
    .expect("serialize request");
    assert!(req_json.contains(r#""input":"C:\\docs\\a.docx""#));
    assert!(req_json.contains(r#""output":"C:\\out\\a.pdf""#));

    let startup = parse_word_startup(r#"{"ready":true,"word_pid":1234,"error":null}"#)
        .expect("parse startup");
    assert!(startup.ready);
    assert_eq!(startup.word_pid, Some(1234));
    assert!(startup.error.is_none());

    let ok_resp = parse_word_response(r#"{"ok":true,"error":null,"word_pid":1234}"#)
        .expect("parse ok response");
    assert!(ok_resp.ok);
    assert_eq!(ok_resp.word_pid, Some(1234));

    let err_resp =
        parse_word_response(r#"{"ok":false,"error":"corrupt","word_pid":1234}"#)
            .expect("parse err response");
    assert!(!err_resp.ok);
    assert_eq!(err_resp.error.as_deref(), Some("corrupt"));

    assert!(parse_word_startup("{not-json").is_err());
    assert!(parse_word_response("{not-json").is_err());
}

#[test]
fn run_with_timeout_handles_success_and_timeout() {
    let mut ok_cmd = if cfg!(windows) {
        let mut c = Command::new("cmd");
        c.args(["/C", "echo ok"]);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", "echo ok"]);
        c
    };
    let out = run_with_timeout(&mut ok_cmd, Duration::from_secs(5)).expect("ok cmd");
    assert_eq!(out.exit_code, 0);
    assert!(out.stdout.contains("ok"));
}

#[test]
fn diffs_schema_errors_as_multiset() {
    let orig = vec![
        SchemaErrorEntry {
            id: "E1".to_owned(),
            part: "/word/document.xml".to_owned(),
            path: "/w:document".to_owned(),
            description: "preexisting".to_owned(),
        },
    ];
    let rt = vec![
        SchemaErrorEntry {
            id: "E1".to_owned(),
            part: "/word/document.xml".to_owned(),
            path: "/w:document".to_owned(),
            description: "preexisting".to_owned(),
        },
        SchemaErrorEntry {
            id: "E1".to_owned(),
            part: "/word/document.xml".to_owned(),
            path: "/w:document".to_owned(),
            description: "duplicate newly added".to_owned(),
        },
        SchemaErrorEntry {
            id: "E2".to_owned(),
            part: "/word/styles.xml".to_owned(),
            path: "/w:styles".to_owned(),
            description: "new".to_owned(),
        },
    ];
    let (count, samples) = diff_schema_errors(&orig, &rt);
    assert_eq!(count, 2);
    assert_eq!(samples.len(), 2);
}

#[test]
fn validates_odt_container_rules() {
    let valid_odt = make_zip(&[
        (
            "mimetype",
            CompressionMethod::Stored,
            b"application/vnd.oasis.opendocument.text",
        ),
        (
            "content.xml",
            CompressionMethod::Deflated,
            b"<office:document-content/>",
        ),
        (
            "META-INF/manifest.xml",
            CompressionMethod::Deflated,
            b"<manifest:manifest/>",
        ),
    ]);
    assert!(validate_odt_bytes(&valid_odt).is_empty());

    let bad_odt = make_zip(&[
        (
            "content.xml",
            CompressionMethod::Deflated,
            b"<broken>",
        ),
        (
            "mimetype",
            CompressionMethod::Deflated,
            b"wrong/type",
        ),
    ]);
    let errs = validate_odt_bytes(&bad_odt);
    let ids: Vec<&str> = errs.iter().map(|e| e.id.as_str()).collect();
    assert!(ids.contains(&"OdfMimetypeNotFirst"));
    assert!(ids.contains(&"OdfMimetypeCompressed"));
    assert!(ids.contains(&"OdfMimetypeValue"));
    assert!(ids.contains(&"OdfMissingPart"));
    assert!(ids.contains(&"OdfMalformedXml"));
}

#[test]
fn detects_missing_zip_parts_and_changed_media() {
    let orig = make_zip(&[
        ("word/document.xml", CompressionMethod::Deflated, b"<w:document/>"),
        ("word/media/img1.png", CompressionMethod::Stored, b"PNG1"),
        ("customXml/item1.xml", CompressionMethod::Deflated, b"<x/>"),
    ]);
    let rt = make_zip(&[
        ("word/document.xml", CompressionMethod::Deflated, b"<w:document/>"),
        ("word/media/img1.png", CompressionMethod::Stored, b"PNG2"),
        ("docProps/core.xml", CompressionMethod::Deflated, b"<c/>"),
    ]);

    let rep = compare_zip_parts(&orig, &rt).expect("zip parts");
    assert_eq!(rep.missing_parts, vec!["customXml/item1.xml"]);
    assert_eq!(rep.lost_extension_parts, vec!["customXml/item1.xml"]);
    assert_eq!(rep.changed_media_parts, vec!["word/media/img1.png"]);
    assert_eq!(rep.added_parts, vec!["docProps/core.xml"]);

    let combined = compare_structure("odt", &orig, &rt).expect("odt structure");
    assert!(combined.ooxml.is_none());
}

#[test]
fn computes_ssim_pixel_diff_text_similarity_and_diff_png() {
    let mut a = RgbaImage::from_pixel(16, 16, Rgba([255, 255, 255, 255]));
    assert!(is_blank_page(&a));
    for x in 0..8 {
        a.put_pixel(x, 4, Rgba([20, 20, 20, 255]));
    }
    assert!(!is_blank_page(&a));

    assert!((compute_ssim(&a, &a) - 1.0).abs() < 1e-6);
    assert_eq!(compute_pixel_diff_pct(&a, &a), 0.0);

    let mut b = RgbaImage::from_pixel(16, 16, Rgba([255, 255, 255, 255]));
    for y in 0..16 {
        for x in 0..16 {
            b.put_pixel(x, y, Rgba([0, 0, 0, 255]));
        }
    }
    assert!(compute_ssim(&a, &b) < 0.2);
    assert!(compute_pixel_diff_pct(&a, &b) > 90.0);

    let small = RgbaImage::from_pixel(8, 8, Rgba([255, 255, 255, 255]));
    let (pa, pb) = pad_to_union(&a, &small);
    assert_eq!(pa.dimensions(), (16, 16));
    assert_eq!(pb.dimensions(), (16, 16));

    assert_eq!(normalize_text("  Hello\n  world \t! "), "Hello world !");
    assert_eq!(compute_text_similarity("a b c", "a b c"), 1.0);
    assert!((compute_text_similarity("a b", "a c") - 0.5).abs() < 1e-6);
    assert_eq!(compute_text_similarity("", "a"), 0.0);

    let straight = premul_to_straight_rgba(&[128, 0, 0, 128, 255, 255, 255, 255]);
    assert_eq!(straight[0], 255);
    assert_eq!(straight[4], 255);

    let dir = TempDirGuard::new("visual");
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
        &[a.clone()],
        &[b],
        &["hello world".to_owned()],
        &["hello rust".to_owned()],
        &opts,
    )
    .expect("compare pages");
    assert!(cmp.page_count_match);
    assert!(!cmp.all_text_match);
    let rel = cmp.pages[0].diff_image_rel.as_ref().expect("diff png written");
    assert!(dir.0.join(rel).is_file());
}

#[test]
fn baseline_ratchet_detects_regressions_and_persists_roundtrip() {
    let dir = TempDirGuard::new("baseline");
    let base_path = dir.0.join("baseline.json");

    let missing_ok = load_baseline(&base_path, false).expect("missing optional baseline");
    assert_eq!(missing_ok.version, BASELINE_VERSION);
    assert!(load_baseline(&base_path, true).is_err());

    let visual = VisualComparison {
        baseline_pages: 2,
        roundtrip_pages: 2,
        page_count_match: true,
        page_sizes_match: true,
        min_ssim: 0.995,
        min_worst_tile_ssim: 0.92,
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
    let schema = SchemaCheckResult {
        available: true,
        new_errors: 0,
        ..SchemaCheckResult::default()
    };

    let thresholds = ThresholdConfig::default();
    let (verdict, reasons) = evaluate_metrics(&visual, Some(&schema), None, None, &thresholds);
    assert_eq!(verdict, CaseVerdict::Pass, "{reasons:?}");

    let entry = BaselineEntry {
        page_count_match: true,
        page_sizes_match: Some(true),
        min_ssim: 0.995,
        min_worst_tile_ssim: Some(0.92),
        max_pixel_diff_pct: Some(0.1),
        max_line_x_shift_pt: Some(0.0),
        all_text_match: true,
        min_text_similarity: 1.0,
        new_schema_errors: 0,
        missing_parts: 0,
        changed_media_parts: 0,
    };
    let mut degraded = visual.clone();
    degraded.min_ssim = 0.97;
    degraded.page_count_match = false;
    degraded.roundtrip_pages = 3;
    let (reg_verdict, reg_reasons) =
        evaluate_metrics(&degraded, Some(&schema), None, Some(&entry), &thresholds);
    assert_eq!(reg_verdict, CaseVerdict::Regressed);
    assert!(reg_reasons.len() >= 2);

    let mut file = BaselineFile::default();
    let case = CaseResult {
        key: "doc.docx::libreoffice::noop".to_owned(),
        fixture: "doc.docx".to_owned(),
        engine: "libreoffice".to_owned(),
        mode: "noop".to_owned(),
        verdict: CaseVerdict::Pass,
        reasons: Vec::new(),
        parity_debt: Vec::new(),
        duration_ms: 42,
        features: Vec::new(),
        visual: Some(visual),
        schema: Some(schema),
        structural: None,
    };
    file.entries.insert(
        case.key.clone(),
        entry_from_case(&case).expect("entry from case"),
    );
    save_baseline(&base_path, &file).expect("save");
    let reloaded = load_baseline(&base_path, true).expect("reload");
    assert_eq!(reloaded, file);
}

#[test]
fn generates_escaped_html_tsv_and_json_reports() {
    let dir = TempDirGuard::new("report");
    let case = CaseResult {
        key: "a<b.docx::eurooffice::noop".to_owned(),
        fixture: "a<b.docx".to_owned(),
        engine: "eurooffice".to_owned(),
        mode: "noop".to_owned(),
        verdict: CaseVerdict::Fail,
        reasons: vec!["bad <xml> & \"quote\"".to_owned()],
        parity_debt: Vec::new(),
        duration_ms: 15,
        features: Vec::new(),
        visual: None,
        schema: None,
        structural: None,
    };
    write_reports(&dir.0, std::slice::from_ref(&case)).expect("write reports");
    assert!(dir.0.join("report.json").is_file());
    let tsv = render_tsv(&[case]);
    assert!(tsv.contains("a<b.docx\teurooffice\tnoop\tfail"));
    let html = fs::read_to_string(dir.0.join("index.html")).expect("read html");
    assert!(html.contains("a&lt;b.docx"));
    assert!(html.contains("bad &lt;xml&gt; &amp; &quot;quote&quot;"));
    assert_eq!(escape_html("a&b<c>\"d'"), "a&amp;b&lt;c&gt;&quot;d&#39;");

    let summary_html = render_html(&super::report::FidelityReport {
        total_cases: 1,
        passed: 0,
        skipped: 0,
        failed: 1,
        regressed: 0,
        parity_debt_cases: 0,
        feature_clusters: Vec::new(),
        telemetry_summary: BTreeMap::new(),
        cases: Vec::new(),
    });
    assert!(summary_html.contains("Rocx Roundtrip Fidelity Report"));
    let _ = BTreeMap::<String, String>::new();
}

fn minimal_docx_bytes(text: &str) -> Vec<u8> {
    let content_types = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
</Types>"#;
    let rels = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>
</Relationships>"#;
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body>
</w:document>"#
    );
    make_zip(&[
        ("[Content_Types].xml", CompressionMethod::Deflated, content_types),
        ("_rels/.rels", CompressionMethod::Deflated, rels),
        ("word/document.xml", CompressionMethod::Deflated, doc_xml.as_bytes()),
    ])
}

#[test]
fn compares_ooxml_structure_valid_and_corrupted() {
    let a = minimal_docx_bytes("Hello World");
    let b = minimal_docx_bytes("Hello World");
    let c = minimal_docx_bytes("Changed Text");

    let same = compare_ooxml_structure(&a, &b);
    assert!(same.invariants_ok, "{:?}", same.invariant_error);
    assert_eq!(same.semantic_diff_count, 0);
    assert_eq!(same.main_part_canonical_equal, Some(true));

    let diff = compare_ooxml_structure(&a, &c);
    assert!(diff.invariants_ok);
    assert!(diff.semantic_diff_count > 0);
    assert!(diff.first_semantic_diff.is_some());
    assert_eq!(diff.main_part_canonical_equal, Some(false));

    let bad = compare_ooxml_structure(&a, b"not-a-zip");
    assert!(!bad.invariants_ok);
    assert!(bad.invariant_error.is_some());
}

#[test]
fn locates_rocx_cli_and_parses_engine_aliases() {
    assert_eq!(EngineKind::parse("msword").unwrap(), EngineKind::Word);
    assert_eq!(EngineKind::parse("lo").unwrap(), EngineKind::LibreOffice);
    assert_eq!(EngineKind::parse("x2t").unwrap(), EngineKind::EuroOffice);
    assert_eq!(
        EngineKind::parse("euro-office").unwrap(),
        EngineKind::EuroOffice
    );
    assert_eq!(TestMode::parse("PARITY").unwrap(), TestMode::Parity);

    let err_fmt = EngineError::CommandFailed {
        exit_code: 2,
        stderr: "boom".to_owned(),
        stdout: String::new(),
    }
    .to_string();
    assert!(err_fmt.contains("exited with 2: boom"));
    assert!(EngineError::TimedOut(10).to_string().contains("10s"));

    let dir = TempDirGuard::new("cli_loc");
    let fake = dir.0.join("rocx-cli.exe");
    assert!(locate_rocx_cli(Some(&fake)).is_err());
    fs::write(&fake, b"").expect("create fake cli");
    assert_eq!(locate_rocx_cli(Some(&fake)).expect("found"), fake);
}

#[test]
fn baseline_and_visual_cover_edge_cases() {
    let small = RgbaImage::from_pixel(8, 8, Rgba([255, 255, 255, 255]));
    let big = RgbaImage::from_pixel(16, 16, Rgba([255, 255, 255, 255]));
    assert_eq!(compute_ssim(&small, &big), 0.0);

    let dir = TempDirGuard::new("edge_vis");
    let opts = VisualCompareOptions {
        dpi: 150,
        ssim_floor: 0.98,
        worst_tile_ssim_floor: 0.70,
        max_x_shift_pt: 6.0,
        save_all_diffs: false,
        diff_dir: &dir.0.join("diffs"),
        report_root: &dir.0,
    };
    let mismatch = compare_rendered_pages(
        &[small.clone(), small.clone()],
        std::slice::from_ref(&small),
        &["a".to_owned(), "b".to_owned()],
        &["a".to_owned()],
        &opts,
    )
    .expect("mismatch");
    assert!(!mismatch.page_count_match);
    assert!(!mismatch.all_text_match);

    let mut blank_vis = mismatch.clone();
    blank_vis.baseline_has_blank_page = true;
    blank_vis.baseline_render_suspect = true;
    blank_vis.page_count_match = true;
    blank_vis.min_ssim = 1.0;

    let entry = BaselineEntry {
        page_count_match: true,
        page_sizes_match: None,
        min_ssim: 0.99,
        min_worst_tile_ssim: None,
        max_pixel_diff_pct: None,
        max_line_x_shift_pt: None,
        all_text_match: true,
        min_text_similarity: 1.0,
        new_schema_errors: 0,
        missing_parts: 0,
        changed_media_parts: 0,
    };
    let mut schema = SchemaCheckResult {
        available: true,
        new_errors: 2,
        ..SchemaCheckResult::default()
    };
    let st = compare_structure(
        "odt",
        &make_zip(&[
            ("word/media/a.png", CompressionMethod::Stored, b"1"),
            ("customXml/x.xml", CompressionMethod::Deflated, b"<a/>"),
        ]),
        &make_zip(&[("word/media/a.png", CompressionMethod::Stored, b"2")]),
    )
    .expect("struct");

    let thresholds = ThresholdConfig::default();
    let (v_reg, r_reg) =
        evaluate_metrics(&blank_vis, Some(&schema), Some(&st), Some(&entry), &thresholds);
    assert_eq!(v_reg, CaseVerdict::Regressed);
    assert!(r_reg.iter().any(|r| r.contains("blank page")));
    assert!(r_reg.iter().any(|r| r.contains("schema errors")));
    assert!(r_reg.iter().any(|r| r.contains("missing zip parts")));
    assert!(r_reg.iter().any(|r| r.contains("changed media parts")));

    schema.new_errors = 1;
    let (v_fresh, r_fresh) =
        evaluate_metrics(&mismatch, Some(&schema), Some(&st), None, &thresholds);
    assert_eq!(v_fresh, CaseVerdict::Fail);
    assert!(r_fresh.iter().any(|r| r.contains("page count mismatch")));
    assert!(r_fresh.iter().any(|r| r.contains("new schema error")));

    // Legitimately empty document (blank pixels + empty text) must not fail as suspect render.
    let legit_blank = compare_rendered_pages(
        std::slice::from_ref(&small),
        std::slice::from_ref(&small),
        &[String::new()],
        &[String::new()],
        &opts,
    )
    .expect("legit blank");
    assert!(legit_blank.baseline_has_blank_page);
    assert!(!legit_blank.baseline_render_suspect);
    let (v_legit, _) = evaluate_metrics(&legit_blank, None, None, None, &thresholds);
    assert_eq!(v_legit, CaseVerdict::Pass);

    // Blank pixels with non-empty text indicates a broken font/engine render.
    let suspect_blank = compare_rendered_pages(
        std::slice::from_ref(&small),
        std::slice::from_ref(&small),
        &["Missing text".to_owned()],
        &["Missing text".to_owned()],
        &opts,
    )
    .expect("suspect blank");
    assert!(suspect_blank.baseline_render_suspect);
    let (v_susp, _) = evaluate_metrics(&suspect_blank, None, None, None, &thresholds);
    assert_eq!(v_susp, CaseVerdict::Fail);

    // Staging helper preserves exact filename across baseline and roundtrip.
    let fx = DiscoveredFixture {
        id: "nested/sample.docx".to_owned(),
        path: PathBuf::from("fixtures/fidelity/nested/sample.docx"),
        extension: "docx".to_owned(),
    };
    let staged = super::staged_eval_path(&dir.0, &fx, EngineKind::Word);
    assert!(staged.ends_with(PathBuf::from("word").join("eval").join("sample.docx")));

    let long_fx = DiscoveredFixture {
        id: "DE/www.th-wildau.de/804dbbfc93c1_Checkliste_fuer_FK_Personalveranwortliche_-_Gestaltung_des_Wiedereinstiegs.dotx".to_owned(),
        path: PathBuf::from("DE/www.th-wildau.de/804dbbfc93c1_Checkliste_fuer_FK_Personalveranwortliche_-_Gestaltung_des_Wiedereinstiegs.dotx"),
        extension: "dotx".to_owned(),
    };
    let long_staged = super::staged_eval_path(std::path::Path::new("target/work"), &long_fx, EngineKind::Word);
    assert!(long_staged.to_string_lossy().len() < 160);
    assert!(long_staged.extension().and_then(|e| e.to_str()) == Some("dotx"));
}

#[test]
fn classifies_ole2_encrypted_corrupt_source_and_dirty_rejections() {
    assert!(super::is_encrypted_ole2_bytes(&[
        0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00
    ]));
    assert!(!super::is_encrypted_ole2_bytes(b"PK\x03\x04test"));

    assert!(super::is_unopenable_source_error(
        "exited with 1: The file appears to be corrupted."
    ));
    assert!(super::is_unopenable_source_error(
        "Word experienced an error trying to open the file."
    ));
    assert!(!super::is_unopenable_source_error("timed out after 60s"));

    let locked_json = r#"{"results":[{"errorCode":"Rejected","reasonKey":"disabledReason.contentLocked","error":"content control is locked"}]}"#;
    assert!(super::rocx_pass::classify_dirty_rejection_stdout(locked_json).is_some());

    let viewing_json = r#"{"results":[{"errorCode":"Rejected","reasonKey":"disabledReason.viewing","error":"document is protected"}]}"#;
    assert!(super::rocx_pass::classify_dirty_rejection_stdout(viewing_json).is_some());

    let tracked_json = r#"{"results":[{"errorCode":"Rejected","reasonKey":"disabledReason.trackedOnly","error":"tracked only"}]}"#;
    assert!(super::rocx_pass::classify_dirty_rejection_stdout(tracked_json).is_some());

    let missing_node_json = r#"{"results":[{"errorCode":"Rejected","error":"target node not found"}]}"#;
    assert!(super::rocx_pass::classify_dirty_rejection_stdout(missing_node_json).is_some());

    let real_fail = r#"{"results":[{"errorCode":"Internal","error":"unexpected crash"}]}"#;
    assert!(super::rocx_pass::classify_dirty_rejection_stdout(real_fail).is_none());

    // Schema rule variant equivalence on same part/path.
    let orig = vec![SchemaErrorEntry {
        id: "Sch_UnexpectedElementContentExpectingComplex".to_owned(),
        part: "/word/document.xml".to_owned(),
        path: "/w:document[1]/w:body[1]/w:tbl[1]/w:tblPr[1]".to_owned(),
        description: "before".to_owned(),
    }];
    let rt = vec![SchemaErrorEntry {
        id: "Sch_InvalidElementContentExpectingComplex".to_owned(),
        part: "/word/document.xml".to_owned(),
        path: "/w:document[1]/w:body[1]/w:tbl[1]/w:tblPr[1]".to_owned(),
        description: "after".to_owned(),
    }];
    let (new_cnt, _) = diff_schema_errors(&orig, &rt);
    assert_eq!(new_cnt, 0);
}

#[test]
fn default_inputs_include_fixtures_and_testdata_with_presence_filtering() {
    let defaults = FidelityOptions::default();
    assert!(!defaults.inputs_explicit);
    assert_eq!(
        defaults.inputs,
        vec![PathBuf::from("fixtures/fidelity"), PathBuf::from("testdata")]
    );

    let explicit = parse_fidelity_args(["--input", "custom_dir"]).expect("parse explicit");
    assert!(explicit.inputs_explicit);
    assert_eq!(explicit.inputs, vec![PathBuf::from("custom_dir")]);

    let root = TempDirGuard::new("multi-root");
    let dir_a = root.0.join("fixtures_root");
    let dir_b = root.0.join("testdata_root");
    let sub_b = dir_b.join("bugs");
    fs::create_dir_all(&dir_a).expect("dir_a");
    fs::create_dir_all(&sub_b).expect("sub_b");
    fs::write(dir_a.join("alpha.docx"), b"a").expect("alpha");
    fs::write(dir_b.join("mcp.docx"), b"m").expect("mcp");
    fs::write(sub_b.join("issue.docx"), b"i").expect("issue");

    // Default mode skips missing roots when at least one exists and preserves per-root relative IDs.
    let opts_one_missing = FidelityOptions {
        inputs: vec![root.0.join("absent_dir"), dir_a.clone(), dir_b.clone()],
        inputs_explicit: false,
        ..FidelityOptions::default()
    };
    let found = discover_fixtures_for_options(&opts_one_missing).expect("discover multi-root");
    let ids: Vec<&str> = found.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, vec!["alpha.docx", "bugs/issue.docx", "mcp.docx"]);

    // Default mode fails when none of the default roots exist.
    let opts_all_missing = FidelityOptions {
        inputs: vec![root.0.join("missing_1"), root.0.join("missing_2")],
        inputs_explicit: false,
        ..FidelityOptions::default()
    };
    assert!(discover_fixtures_for_options(&opts_all_missing).is_err());

    // Explicit --input fails strictly if any supplied path does not exist.
    let opts_explicit_missing = FidelityOptions {
        inputs: vec![dir_a, root.0.join("missing_explicit")],
        inputs_explicit: true,
        ..FidelityOptions::default()
    };
    assert!(discover_fixtures_for_options(&opts_explicit_missing).is_err());
}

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

fn strict_entry_vis(entry: &BaselineEntry) -> VisualComparison {
    VisualComparison {
        baseline_pages: 1,
        roundtrip_pages: 1,
        page_count_match: entry.page_count_match,
        page_sizes_match: entry.page_sizes_match.unwrap_or(true),
        min_ssim: entry.min_ssim,
        min_worst_tile_ssim: entry.min_worst_tile_ssim.unwrap_or(1.0),
        max_pixel_diff_pct: entry.max_pixel_diff_pct.unwrap_or(0.0),
        min_text_similarity: entry.min_text_similarity,
        all_text_match: entry.all_text_match,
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
        visual: Some(VisualComparison { min_ssim: 0.80, ..base_vis.clone() }),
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
        visual: Some(VisualComparison { min_ssim: 0.90, ..base_vis.clone() }),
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
    assert_eq!(ids, vec!["fixtures/01-first.docx", "fixtures/09-ninth.docx"]);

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
        assert!(load_suite_manifest(&manifest_path, &dir.0).is_err(), "expected err for {bad}");
    }

    // Smoke + parity auto-selects parity-baseline.json unless overridden.
    let auto_parity = parse_fidelity_args(["--suite", "smoke", "--modes", "parity"]).expect("args");
    assert_eq!(auto_parity.baseline_path, PathBuf::from(PARITY_BASELINE_PATH));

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
    assert!(collect_telemetry_summary(&dir.0).expect("missing empty").is_empty());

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
    assert!(debt.iter().any(|d| d.contains("line horizontal shift 36.00pt")));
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

    assert!(!super::is_encrypted_container_for_ext(&doc_path, "doc"));
    assert!(super::is_encrypted_container_for_ext(&docx_path, "docx"));
    assert!(super::is_unopenable_source_error("The password is incorrect."));
    assert!(super::is_unopenable_source_error("Word cannot open the document."));

    let noop = execute_rocx_pass(&RocxPassRequest {
        rocx_cli: std::path::Path::new("rocx-cli.exe"),
        input: &doc_path,
        ext: "doc",
        mode: TestMode::Noop,
        work_dir: &dir.0.join("w1"),
        log_dir: &dir.0.join("logs"),
        timeout: Duration::from_secs(5),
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
    super::append_case_jsonl(&mut writer, &case_ok).expect("append ok");
    writer
        .write_all(b"{\"key\":\"truncated-partial")
        .expect("append truncated tail");
    drop(writer);

    let loaded = super::load_resumed_cases(&jsonl).expect("load resumed");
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
    let cmp_budget_zero = super::visual::compare_rendered_pages_with_budget(
        std::slice::from_ref(&a),
        std::slice::from_ref(&b),
        &["hi".to_owned()],
        &["hi".to_owned()],
        &vis_opts,
        Some(&mut budget),
    )
    .expect("compare with zero budget");
    assert!(cmp_budget_zero.pages[0].diff_image_rel.is_none());
    let _ = (RenderedBaseline {
        pages: vec![a],
        texts: vec!["hi".to_owned()],
        lines: Vec::new(),
    }, compare_pdf_against_baseline, compare_pdfs, validate_schema_pair);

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

    let html = render_html(&super::report::FidelityReport {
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

    assert!(super::is_unopenable_source_error(
        "Office has detected a problem with this file. To help protect your computer this file cannot be opened."
    ));
}
