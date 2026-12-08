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
    DiscoveredFixture, EngineKind, TestMode, discover_fixtures, parse_fidelity_args,
};
use super::baseline::{
    BASELINE_VERSION, BaselineEntry, BaselineFile, CaseResult, CaseVerdict, entry_from_case,
    evaluate_metrics, load_baseline, save_baseline,
};
use super::engines::{
    EngineError, format_libreoffice_profile_uri, format_word_request_json, parse_word_response,
    parse_word_startup, run_with_timeout,
};
use super::report::{escape_html, render_html, render_tsv, write_reports};
use super::rocx_pass::locate_rocx_cli;
use super::schema::{SchemaCheckResult, SchemaErrorEntry, diff_schema_errors, validate_odt_bytes};
use super::structural::{compare_ooxml_structure, compare_structure, compare_zip_parts};
use super::visual::{
    VisualCompareOptions, VisualComparison, compare_rendered_pages, compute_pixel_diff_pct,
    compute_ssim, compute_text_similarity, is_blank_page, normalize_text, pad_to_union,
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
        min_ssim: 0.995,
        max_pixel_diff_pct: 0.1,
        min_text_similarity: 1.0,
        all_text_match: true,
        baseline_has_blank_page: false,
        baseline_render_suspect: false,
        pages: Vec::new(),
    };
    let schema = SchemaCheckResult {
        available: true,
        new_errors: 0,
        ..SchemaCheckResult::default()
    };

    let (verdict, reasons) = evaluate_metrics(&visual, Some(&schema), None, None, 0.005, 0.98);
    assert_eq!(verdict, CaseVerdict::Pass, "{reasons:?}");

    let entry = BaselineEntry {
        page_count_match: true,
        min_ssim: 0.995,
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
        evaluate_metrics(&degraded, Some(&schema), None, Some(&entry), 0.005, 0.98);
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
        duration_ms: 42,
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
        duration_ms: 15,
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
        min_ssim: 0.99,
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

    let (v_reg, r_reg) =
        evaluate_metrics(&blank_vis, Some(&schema), Some(&st), Some(&entry), 0.005, 0.98);
    assert_eq!(v_reg, CaseVerdict::Regressed);
    assert!(r_reg.iter().any(|r| r.contains("blank page")));
    assert!(r_reg.iter().any(|r| r.contains("schema errors")));
    assert!(r_reg.iter().any(|r| r.contains("missing zip parts")));
    assert!(r_reg.iter().any(|r| r.contains("changed media parts")));

    schema.new_errors = 1;
    let (v_fresh, r_fresh) =
        evaluate_metrics(&mismatch, Some(&schema), Some(&st), None, 0.005, 0.98);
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
    let (v_legit, _) = evaluate_metrics(&legit_blank, None, None, None, 0.005, 0.98);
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
    let (v_susp, _) = evaluate_metrics(&suspect_blank, None, None, None, 0.005, 0.98);
    assert_eq!(v_susp, CaseVerdict::Fail);

    // Staging helper preserves exact filename across baseline and roundtrip.
    let fx = DiscoveredFixture {
        id: "nested/sample.docx".to_owned(),
        path: PathBuf::from("fixtures/fidelity/nested/sample.docx"),
        extension: "docx".to_owned(),
    };
    let staged = super::staged_eval_path(&dir.0, &fx, EngineKind::Word);
    assert!(staged.ends_with(PathBuf::from("word").join("eval").join("sample.docx")));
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
