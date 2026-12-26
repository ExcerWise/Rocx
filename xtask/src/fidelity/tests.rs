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
use super::features::{
    aggregate_feature_clusters, detect_docx_features, detect_docx_features_from_bytes,
};
use super::report::{
    collect_telemetry_summary, escape_html, render_html, render_tsv, write_reports,
    write_reports_with_telemetry,
};
use super::rocx_pass::{RocxPassOutcome, RocxPassRequest, execute_rocx_pass, locate_rocx_cli};
use super::schema::{
    SchemaCheckResult, SchemaErrorEntry, diff_schema_errors, validate_odt_bytes,
    validate_schema_pair,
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
        (
            "[Content_Types].xml",
            CompressionMethod::Deflated,
            content_types,
        ),
        ("_rels/.rels", CompressionMethod::Deflated, rels),
        (
            "word/document.xml",
            CompressionMethod::Deflated,
            doc_xml.as_bytes(),
        ),
    ])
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

mod edge_cases;
mod parses_cli_flags;
mod phase1_metric_blind;
