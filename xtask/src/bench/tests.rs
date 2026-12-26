use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::aggregate::{
    aggregate_records, assert_no_pii_leaks, build_log_histogram, compute_latency_stats,
};
use super::args::{BenchCommand, parse_bench_args};
use super::checkpoint::{CheckpointWriter, build_alternated_schedule, load_checkpoint};
use super::manifest::{Candidate, resolve_university_path, select_stratified};
use super::types::{
    BenchEngine, BenchFormat, BenchResultRecord, ManifestEntry, OutcomeCode, SizeBucket,
};
use super::validate::{validate_docx_bytes, validate_pdf_bytes};

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("rocx-bench-test-{label}-{nanos}"))
}

fn make_docx_zip(include_main: bool) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut buf);
        let name = if include_main {
            "word/document.xml"
        } else {
            "other.xml"
        };
        writer
            .start_file(name, SimpleFileOptions::default())
            .expect("start zip entry");
        writer.write_all(b"<w:document/>").expect("write entry");
        writer.finish().expect("finish zip");
    }
    buf.into_inner()
}

fn make_entry(id: &str, format: BenchFormat, size_bytes: u64) -> ManifestEntry {
    ManifestEntry {
        file_id: id.to_owned(),
        format,
        size_bytes,
        size_bucket: SizeBucket::from_bytes(size_bytes),
        sha256: format!("{id:0<64}"),
        collection: "test-corpus".to_owned(),
        region: None,
        rel_path: format!("test-corpus/{id}.{}", format.as_str()),
    }
}

fn make_record(
    entry: &ManifestEntry,
    engine: BenchEngine,
    outcome: OutcomeCode,
    open_ms: f64,
    save_ms: f64,
    pdf_ms: f64,
    pages: Option<usize>,
) -> BenchResultRecord {
    BenchResultRecord {
        file_id: entry.file_id.clone(),
        format: entry.format,
        size_bytes: entry.size_bytes,
        size_bucket: entry.size_bucket,
        engine,
        block_index: 0,
        outcome,
        open_ms: Some(open_ms),
        paginate_ms: None,
        save_docx_ms: Some(save_ms),
        export_pdf_ms: Some(pdf_ms),
        close_ms: Some(1.0),
        recycle_ms: None,
        recycled: false,
        output_docx_bytes: Some(1024),
        output_pdf_bytes: Some(2048),
        output_pages: pages,
        word_page_count: pages,
        working_set_bytes: Some(100 * 1024 * 1024),
        peak_working_set_bytes: Some(120 * 1024 * 1024),
        engine_version: Some(if engine == BenchEngine::Word {
            "16.0 (20625)".to_owned()
        } else {
            "Rocx 0.3.1".to_owned()
        }),
        dialog_title: None,
        error_detail: None,
    }
}

#[test]
fn parses_all_bench_subcommands_and_rejects_bad_flags() {
    let manifest_cmd = parse_bench_args(["manifest", "--per-format", "250", "--seed", "s1"])
        .expect("manifest args");
    assert!(
        matches!(manifest_cmd, BenchCommand::Manifest(m) if m.per_format == 250 && m.seed == "s1")
    );

    let run_cmd = parse_bench_args([
        "run",
        "--engines",
        "word,rocx",
        "--block-size",
        "25",
        "--resume",
        "--measure-paginate",
    ])
    .expect("run args");
    assert!(
        matches!(run_cmd, BenchCommand::Run(r) if r.block_size == 25 && r.resume && r.measure_paginate)
    );

    assert!(parse_bench_args(["manifest", "--per-format", "0"]).is_err());
    assert!(parse_bench_args(["run", "--block-size", "0"]).is_err());
    assert!(parse_bench_args(["run", "--engines", "invalid"]).is_err());
    assert!(parse_bench_args(["run", "--parallel-workers", "0"]).is_err());
    assert!(parse_bench_args(["unknown"]).is_err());
    assert!(parse_bench_args(std::iter::empty::<&str>()).is_err());

    let agg_cmd = parse_bench_args(["aggregate", "--block-size", "50"]).expect("aggregate args");
    assert!(matches!(agg_cmd, BenchCommand::Aggregate(_)));

    let export_cmd =
        parse_bench_args(["export-site", "--site-out", "out.json"]).expect("export-site args");
    assert!(matches!(export_cmd, BenchCommand::ExportSite(_)));
}

#[test]
fn size_buckets_and_formats_classify_boundaries() {
    assert_eq!(SizeBucket::from_bytes(0), SizeBucket::XsLt100k);
    assert_eq!(SizeBucket::from_bytes(100 * 1024 - 1), SizeBucket::XsLt100k);
    assert_eq!(SizeBucket::from_bytes(100 * 1024), SizeBucket::Sm100k1m);
    assert_eq!(SizeBucket::from_bytes(1024 * 1024), SizeBucket::Md1m10m);
    assert_eq!(
        SizeBucket::from_bytes(10 * 1024 * 1024),
        SizeBucket::LgGe10m
    );

    assert_eq!(
        BenchFormat::from_extension(".DOCX"),
        Some(BenchFormat::Docx)
    );
    assert_eq!(BenchFormat::from_extension("doc"), Some(BenchFormat::Doc));
    assert_eq!(BenchFormat::from_extension("pdf"), Some(BenchFormat::Pdf));
    assert_eq!(BenchFormat::from_extension("rtf"), None);
}

#[test]
fn select_stratified_deduplicates_sha256_and_balances_buckets() {
    let make_cand = |fmt, bucket_bytes, hash: &str, collection: &str| Candidate {
        format: fmt,
        size_bytes: bucket_bytes,
        size_bucket: SizeBucket::from_bytes(bucket_bytes),
        sha256: hash.to_owned(),
        collection: collection.to_owned(),
        region: None,
        rel_path: format!("{collection}/{hash}.{}", fmt.as_str()),
        abs_path: PathBuf::from(hash),
        verified_hash: true,
    };

    let cands = vec![
        make_cand(BenchFormat::Docx, 1_000, &"a".repeat(64), "test-corpus"),
        // Duplicate SHA-256 must be skipped.
        make_cand(BenchFormat::Docx, 1_000, &"a".repeat(64), "fidelity"),
        make_cand(BenchFormat::Docx, 500_000, &"b".repeat(64), "test-corpus"),
        make_cand(BenchFormat::Docx, 2_000_000, &"c".repeat(64), "test-corpus"),
        make_cand(
            BenchFormat::Doc,
            12_000_000,
            &"d".repeat(64),
            "universities",
        ),
        make_cand(BenchFormat::Pdf, 50_000, &"e".repeat(64), "test-corpus"),
    ];

    let selected_one = select_stratified(cands.clone(), 2, "seed-x").expect("select 1");
    let selected_two = select_stratified(cands, 2, "seed-x").expect("select 2");
    assert_eq!(selected_one, selected_two);
    assert_eq!(selected_one.len(), 4);
    let docx_count = selected_one
        .iter()
        .filter(|e| e.format == BenchFormat::Docx)
        .count();
    assert_eq!(docx_count, 2);
    // Two distinct size buckets should be picked before taking a second from the same bucket.
    let docx_buckets: std::collections::HashSet<_> = selected_one
        .iter()
        .filter(|e| e.format == BenchFormat::Docx)
        .map(|e| e.size_bucket)
        .collect();
    assert_eq!(docx_buckets.len(), 2);
}

#[test]
fn output_validation_catches_invalid_docx_and_pdf() {
    let valid_docx = make_docx_zip(true);
    assert!(validate_docx_bytes(&valid_docx).is_ok());

    let missing_main = make_docx_zip(false);
    assert!(validate_docx_bytes(&missing_main).is_err());
    assert!(validate_docx_bytes(&[]).is_err());
    assert!(validate_docx_bytes(b"not a zip").is_err());

    assert!(validate_pdf_bytes(&[]).is_err());
    assert!(validate_pdf_bytes(b"not a pdf").is_err());
    assert!(validate_pdf_bytes(b"%PDF-1.7\ntruncated").is_err());
}

#[test]
fn checkpoint_tolerates_truncated_tail_and_alternates_blocks() {
    let dir = unique_temp_dir("checkpoint");
    std::fs::create_dir_all(&dir).expect("mkdir");
    let path = dir.join("results.jsonl");

    let e1 = make_entry("doc-1", BenchFormat::Doc, 2_000);
    let e2 = make_entry("doc-2", BenchFormat::Doc, 4_000);
    let r1 = make_record(
        &e1,
        BenchEngine::Word,
        OutcomeCode::Ok,
        10.0,
        20.0,
        30.0,
        Some(1),
    );
    let r2 = make_record(
        &e2,
        BenchEngine::Rocx,
        OutcomeCode::Ok,
        5.0,
        8.0,
        12.0,
        Some(1),
    );

    let mut writer = CheckpointWriter::open_append(&path).expect("open writer");
    writer.append(&r1).expect("append r1");
    writer.append(&r1).expect("append duplicate r1");
    writer.append(&r2).expect("append r2");
    drop(writer);

    // Simulate a torn final write after crash.
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .expect("reopen");
    writeln!(f, "{{\"file_id\":\"partial").expect("write torn line");

    let (records, keys) = load_checkpoint(&path).expect("load checkpoint");
    assert_eq!(records.len(), 2);
    assert!(keys.contains(&("doc-1".to_owned(), BenchEngine::Word)));
    assert!(keys.contains(&("doc-2".to_owned(), BenchEngine::Rocx)));

    let sched = build_alternated_schedule(5, 2, &[BenchEngine::Word, BenchEngine::Rocx]);
    assert_eq!(sched.len(), 10);
    // Block 0: Word first; Block 1: Rocx first; Block 2: Word first.
    assert_eq!(sched[0].engine, BenchEngine::Word);
    assert_eq!(sched[4].engine, BenchEngine::Rocx);
    assert_eq!(sched[8].engine, BenchEngine::Word);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn aggregation_computes_paired_stats_outcomes_and_page_agreement() {
    let e1 = make_entry("docx-1", BenchFormat::Docx, 50_000);
    let e2 = make_entry("docx-2", BenchFormat::Docx, 200_000);
    let e3 = make_entry("pdf-1", BenchFormat::Pdf, 50_000);
    let manifest = vec![e1.clone(), e2.clone(), e3.clone()];

    let records = vec![
        make_record(
            &e1,
            BenchEngine::Word,
            OutcomeCode::Ok,
            100.0,
            200.0,
            400.0,
            Some(3),
        ),
        make_record(
            &e1,
            BenchEngine::Rocx,
            OutcomeCode::Ok,
            20.0,
            40.0,
            80.0,
            Some(3),
        ),
        // Asymmetric outcome: Word ok, Rocx limit_exceeded (must NOT pollute paired timing).
        make_record(
            &e2,
            BenchEngine::Word,
            OutcomeCode::Ok,
            999.0,
            999.0,
            999.0,
            Some(5),
        ),
        make_record(
            &e2,
            BenchEngine::Rocx,
            OutcomeCode::LimitExceeded,
            50.0,
            0.0,
            0.0,
            None,
        ),
        make_record(
            &e3,
            BenchEngine::Word,
            OutcomeCode::Encrypted,
            0.0,
            0.0,
            0.0,
            None,
        ),
        make_record(
            &e3,
            BenchEngine::Rocx,
            OutcomeCode::Encrypted,
            0.0,
            0.0,
            0.0,
            None,
        ),
    ];

    let report = aggregate_records(&manifest, &records, "sha-test", "0.3.1", 50);
    assert_eq!(report.environment.total_manifest_files, 3);
    assert_eq!(report.environment.paired_all_ok_files, 1);

    let all_open = report
        .paired_stages
        .iter()
        .find(|s| s.format == "all" && s.stage == "open")
        .expect("all/open");
    assert_eq!(all_open.paired_count, 1);
    assert_eq!(all_open.word_only_ok, 1);
    assert_eq!(all_open.rocx_only_ok, 0);
    assert_eq!(all_open.median_speedup, 5.0);
    assert_eq!(all_open.rocx_faster_pct, 100.0);

    assert_eq!(report.page_agreement.compared, 1);
    assert_eq!(report.page_agreement.exact_match, 1);
    assert_eq!(report.page_agreement.exact_match_pct, 100.0);

    let rocx_all = &report.outcomes["rocx"]["all"];
    assert_eq!(
        rocx_all.ok
            + rocx_all.encrypted
            + rocx_all.unsupported_or_corrupt
            + rocx_all.limit_exceeded
            + rocx_all.modal_blocked
            + rocx_all.timeout
            + rocx_all.crash_or_error,
        rocx_all.total
    );
    assert_eq!(rocx_all.limit_exceeded, 1);
    assert_eq!(rocx_all.encrypted, 1);

    let empty = compute_latency_stats(&[]);
    assert_eq!(empty.count, 0);
    let hist = build_log_histogram(&[10.0, 120.0], &[300.0, 20_000.0]);
    assert_eq!(hist.iter().map(|b| b.rocx_count).sum::<usize>(), 2);
    assert_eq!(hist.iter().map(|b| b.word_count).sum::<usize>(), 2);
}

#[test]
fn pii_scrubber_rejects_paths_and_leaked_terms() {
    assert!(assert_no_pii_leaks("{\"paired\":10000}", &["secret_doc.docx".to_owned()]).is_ok());
    assert!(assert_no_pii_leaks("{\"p\":\"P:\\\\source\\\\Rocx\"}", &[]).is_err());
    assert!(assert_no_pii_leaks("{\"p\":\"/home/alice/file\"}", &[]).is_err());
    assert!(
        assert_no_pii_leaks(
            "{\"p\":\"secret_doc.docx\"}",
            &["secret_doc.docx".to_owned()]
        )
        .is_err()
    );
}

#[test]
fn resolve_university_path_supports_direct_flattened_and_rejects_size_mismatch() {
    let root = unique_temp_dir("uni-path");
    let direct = root.join("AE").join("example.edu").join("a.docx");
    let flat = root.join("BR").join("b.doc");
    std::fs::create_dir_all(direct.parent().expect("direct parent")).expect("mkdir direct");
    std::fs::create_dir_all(flat.parent().expect("flat parent")).expect("mkdir flat");
    std::fs::write(&direct, b"12345").expect("write direct");
    std::fs::write(&flat, b"1234567").expect("write flat");

    assert_eq!(
        resolve_university_path(&root, "AE/example.edu/a.docx", 5),
        Some(direct)
    );
    assert_eq!(
        resolve_university_path(&root, "BR/uni.edu.br/b.doc", 7),
        Some(flat)
    );
    assert_eq!(
        resolve_university_path(&root, "BR/uni.edu.br/b.doc", 99),
        None
    );
    assert_eq!(
        resolve_university_path(&root, "DE/uni.de/missing.docx", 5),
        None
    );

    let _ = std::fs::remove_dir_all(&root);
}
