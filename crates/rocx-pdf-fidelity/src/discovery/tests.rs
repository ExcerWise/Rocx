use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{SizeBucket, discover_pdfs, resolve_manifest_path, sample_stratified};
use crate::args::PdfFidelityOptions;

static SEQ: AtomicU64 = AtomicU64::new(1);

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rocx-pdf-disc-{name}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("mkdir");
    dir
}

#[test]
fn manifest_dedupes_resolves_flattened_and_samples_deterministically() {
    let root = temp_dir("manifest");
    fs::create_dir_all(root.join("AD/uni.ad")).unwrap();
    fs::create_dir_all(root.join("BR")).unwrap();
    fs::write(root.join("AD/uni.ad/a.pdf"), b"%PDF-1.4\na").unwrap();
    fs::write(root.join("BR/b.pdf"), b"%PDF-1.4\nbb").unwrap();

    let manifest = root.join("manifest.jsonl");
    let lines = [
        r#"{"local_path":"AD/uni.ad/a.pdf","size_bytes":10,"sha256":"aaa","country_code":"AD"}"#,
        r#"{"local_path":"AD/uni.ad/dup.pdf","size_bytes":10,"sha256":"aaa","country_code":"AD"}"#,
        r#"{"local_path":"BR/nested/b.pdf","size_bytes":11,"sha256":"bbb","country_code":"BR"}"#,
        r#"{"local_path":"AE/missing.pdf","size_bytes":12,"sha256":"ccc","country_code":"AE"}"#,
        r#"{"local_path":"AD/uni.ad/ignore.docx","size_bytes":12,"sha256":"ddd","country_code":"AD"}"#,
        "not json",
    ];
    fs::write(&manifest, lines.join("\n")).unwrap();

    let opts = PdfFidelityOptions {
        manifest: Some(manifest),
        corpus_root: Some(root.clone()),
        dedupe: true,
        ..PdfFidelityOptions::default()
    };
    let (pdfs, stats) = discover_pdfs(&opts).expect("discover");
    assert_eq!(stats.manifest_rows, 6);
    assert_eq!(stats.duplicates_skipped, 1);
    assert_eq!(stats.missing_files, 1);
    assert_eq!(pdfs.len(), 2);

    assert!(resolve_manifest_path(&root, "BR/nested/b.pdf", 11).is_some());
    assert!(resolve_manifest_path(&root, "BR/missing.pdf", 11).is_none());

    let s1 = sample_stratified(pdfs.clone(), 1, "seed-x");
    let s2 = sample_stratified(pdfs, 1, "seed-x");
    assert_eq!(s1, s2);
    assert_eq!(s1.len(), 1);
    assert_eq!(SizeBucket::from_bytes(10), SizeBucket::Xs);
    assert_eq!(SizeBucket::parse("md").unwrap(), SizeBucket::Md);
    assert!(SizeBucket::parse("huge").is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn directory_discovery_filters_and_sorts() {
    let root = temp_dir("dir");
    fs::create_dir_all(root.join("AE")).unwrap();
    fs::write(root.join("AE/one.PDF"), b"%PDF-1.4\n1").unwrap();
    fs::write(root.join("AE/two.txt"), b"skip").unwrap();
    let opts = PdfFidelityOptions {
        inputs: vec![root.clone()],
        ..PdfFidelityOptions::default()
    };
    let (pdfs, _) = discover_pdfs(&opts).expect("discover");
    assert_eq!(pdfs.len(), 1);
    assert_eq!(pdfs[0].country_code.as_deref(), Some("AE"));

    let _ = fs::remove_dir_all(&root);
}
