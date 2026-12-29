#![forbid(unsafe_code)]

//! Real-world integration test for Master Document assessment and conversion on ECMA-376 Part 4.

use std::path::{Path, PathBuf};
use std::time::Instant;

use rocx_commands::{
    CommandRequest, EditorSession, PathSandbox, SessionConfig, SplitStrategy,
    assess_document_for_master_conversion_opt, compute_splits_for_strategy_opt,
};
use rocx_contracts::{CommandId, PartId, ResourceLimits};
use rocx_store::{
    MAX_MASTER_SUBDOCS, OoxmlPackage, list_master_subdocs, validate_package_invariants,
};
use serde_json::json;

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("rocx_{prefix}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp output dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn ecma_part4_master_conversion() {
    let fixture_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/fidelity/Office Open XML Part 4 - Markup Language Reference.docx");
    if !fixture_path.exists() {
        eprintln!(
            "notice: ECMA Part 4 fixture not found at `{}`, skipping test",
            fixture_path.display()
        );
        return;
    }

    let meta_before = std::fs::metadata(&fixture_path).expect("stat fixture before");
    let orig_len = meta_before.len();
    let orig_mtime = meta_before.modified().expect("fixture mtime before");

    let out_guard = TempDirGuard::new("ecma_part4_master");
    let out_dir = out_guard.path().to_path_buf();
    let fixture_dir = fixture_path
        .parent()
        .expect("fixture parent dir")
        .to_path_buf();

    let t_open = Instant::now();
    let cfg = SessionConfig {
        resource_limits: ResourceLimits::ELEVATED,
        sandbox: PathSandbox::confined(vec![fixture_dir, out_dir.clone()], vec![out_dir.clone()]),
        ..SessionConfig::default()
    };
    let fixture_bytes = std::fs::read(&fixture_path).expect("read ECMA Part 4");
    let (pkg, _) = OoxmlPackage::from_bytes(&fixture_bytes, &ResourceLimits::ELEVATED)
        .expect("parse ECMA Part 4");
    let mut session = EditorSession::from_package(pkg, Some(fixture_path.clone()), cfg)
        .expect("open ECMA Part 4");
    eprintln!("opened ECMA Part 4 in {:?}", t_open.elapsed());

    let t_assess = Instant::now();
    let assessment = assess_document_for_master_conversion_opt(session.package(), None);
    eprintln!(
        "assessed (layout=None) in {:?}: should_offer={}, pages={}, headings={:?}, sections={}, has_toc={}, has_index={}, strategy={:?}, splits={}, keep_preamble={}",
        t_assess.elapsed(),
        assessment.should_offer,
        assessment.page_count,
        assessment.heading_counts,
        assessment.section_count,
        assessment.has_toc,
        assessment.has_index,
        assessment.recommended_strategy,
        assessment.suggested_splits.len(),
        assessment.keep_preamble_default,
    );

    assert!(assessment.should_offer, "ECMA Part 4 must trigger offer");
    assert!(
        assessment.page_count >= 5000,
        "expected >= 5000 pages from docProps/app.xml, got {}",
        assessment.page_count
    );
    assert!(
        assessment.heading_counts[0] >= 14,
        "expected >= 14 level-1 chapters (Heading1 + Appendix1), got {}",
        assessment.heading_counts[0]
    );
    assert!(assessment.has_toc, "ECMA Part 4 must detect TOC");
    assert!(assessment.has_index, "ECMA Part 4 must detect Index");
    assert!(
        assessment.section_count >= 12,
        "expected >= 12 sections, got {}",
        assessment.section_count
    );
    assert!(
        !assessment.suggested_splits.is_empty()
            && assessment.suggested_splits.len() <= MAX_MASTER_SUBDOCS,
        "suggested splits must be in 1..={MAX_MASTER_SUBDOCS}"
    );

    let h2_splits =
        compute_splits_for_strategy_opt(session.package(), None, SplitStrategy::Heading2);
    assert!(
        !h2_splits.is_empty() && h2_splits.len() <= MAX_MASTER_SUBDOCS,
        "Heading2 splits ({}) must be capped at <= {MAX_MASTER_SUBDOCS}",
        h2_splits.len()
    );
    assert!(
        h2_splits
            .windows(2)
            .all(|w| w[0].start_block_idx < w[1].start_block_idx),
        "Heading2 splits must be strictly increasing"
    );

    let split_start_blocks: Vec<usize> = assessment
        .suggested_splits
        .iter()
        .map(|s| s.start_block_idx)
        .collect();
    let t_convert = Instant::now();
    let outcome = session
        .execute_command(CommandRequest::new(
            CommandId::new("master.convertToMaster").expect("valid CommandId"),
            json!({
                "targetDir": out_dir.to_string_lossy(),
                "folderLayout": "subdocsInSubfolder",
                "subfolderName": "chapters",
                "masterFilename": "ECMA_Part4_Master.docx",
                "prefix": "part4_",
                "splitStartBlocks": split_start_blocks,
                "keepPreambleInMaster": assessment.keep_preamble_default,
            }),
        ))
        .expect("execute master.convertToMaster");
    eprintln!("converted ECMA Part 4 in {:?}", t_convert.elapsed());
    assert!(
        !outcome.changed,
        "conversion must not mutate active session"
    );

    let meta_after = std::fs::metadata(&fixture_path).expect("stat fixture after");
    assert_eq!(meta_after.len(), orig_len, "fixture byte length changed");
    assert_eq!(
        meta_after.modified().expect("fixture mtime after"),
        orig_mtime,
        "fixture mtime changed"
    );

    let master_path = PathBuf::from(
        outcome.data["masterPath"]
            .as_str()
            .expect("masterPath string"),
    );
    let master_bytes = std::fs::read(&master_path).expect("read generated master");
    let (master_pkg, _) =
        OoxmlPackage::from_bytes(&master_bytes, &ResourceLimits::DEFAULT).expect("parse master");
    validate_package_invariants(&master_pkg).expect("master package invariants");

    let subdoc_paths: Vec<PathBuf> = outcome.data["subdocPaths"]
        .as_array()
        .expect("subdocPaths array")
        .iter()
        .map(|v| PathBuf::from(v.as_str().expect("subdoc path string")))
        .collect();
    let links = list_master_subdocs(&master_pkg);
    assert_eq!(links.len(), subdoc_paths.len());

    let source_has_comments = session
        .package()
        .part(&PartId::new("word/comments.xml").expect("valid part id"))
        .is_some();

    let mut total_subdoc_bytes: u64 = 0;
    let mut smallest_subdoc: Option<(String, usize, OoxmlPackage)> = None;
    for (idx, (link, sub_path)) in links.iter().zip(&subdoc_paths).enumerate() {
        let file_name = sub_path
            .file_name()
            .and_then(|n| n.to_str())
            .expect("subdoc file name");
        assert!(
            file_name.starts_with("part4_") && file_name.ends_with(".docx"),
            "subdoc `{file_name}` must use prefix `part4_` and `.docx`"
        );
        assert!(
            link.target_path.starts_with("chapters/part4_"),
            "link `{}` must point inside chapters/ with prefix",
            link.target_path
        );
        let sub_bytes = std::fs::read(sub_path).expect("read generated subdocument");
        eprintln!(
            "  chapter[{idx:02}]: {file_name} -> {} bytes",
            sub_bytes.len()
        );
        assert!(
            (sub_bytes.len() as u64) < orig_len,
            "subdocument {idx} ({} bytes) must be strictly smaller than source ({orig_len} bytes)",
            sub_bytes.len()
        );
        total_subdoc_bytes = total_subdoc_bytes.saturating_add(sub_bytes.len() as u64);
        let (sub_pkg, _) =
            OoxmlPackage::from_bytes(&sub_bytes, &ResourceLimits::DEFAULT).expect("parse subdoc");
        validate_package_invariants(&sub_pkg)
            .unwrap_or_else(|e| panic!("subdocument {idx} (`{file_name}`) invalid: {e}"));
        if source_has_comments
            && let Some(comments_part) =
                sub_pkg.part(&PartId::new("word/comments.xml").expect("valid part id"))
        {
            assert!(
                !comments_part.root.children.is_empty(),
                "extracted comments.xml in `{file_name}` must be valid"
            );
        }
        if smallest_subdoc
            .as_ref()
            .is_none_or(|(_, best_len, _)| sub_bytes.len() < *best_len)
        {
            smallest_subdoc = Some((file_name.to_owned(), sub_bytes.len(), sub_pkg));
        }
    }

    let avg_subdoc_bytes = total_subdoc_bytes / (subdoc_paths.len() as u64);
    eprintln!(
        "average subdocument size: {avg_subdoc_bytes} bytes (source: {orig_len} bytes, master: {} bytes)",
        master_bytes.len()
    );
    assert!(
        avg_subdoc_bytes < orig_len / 2,
        "average subdocument size ({avg_subdoc_bytes} bytes) must be < half of source ({} bytes)",
        orig_len / 2
    );

    // Verify generated Master Document lays out cleanly under ResourceLimits::DEFAULT.
    let t_master_layout = Instant::now();
    let mut master_sess = EditorSession::from_package(master_pkg, None, SessionConfig::default())
        .expect("session for master doc");
    let master_layout = master_sess
        .ensure_layout()
        .expect("layout generated master doc");
    eprintln!(
        "laid out generated master ({} pages) in {:?}",
        master_layout.pages.len(),
        t_master_layout.elapsed()
    );
    assert!(!master_layout.pages.is_empty());

    // Verify smallest chapter subdocument lays out cleanly under ResourceLimits::DEFAULT.
    let (smallest_name, smallest_len, smallest_pkg) =
        smallest_subdoc.expect("at least one subdocument");
    let t_sub_layout = Instant::now();
    let mut sub_sess = EditorSession::from_package(smallest_pkg, None, SessionConfig::default())
        .expect("session for smallest subdoc");
    let sub_layout = sub_sess.ensure_layout().expect("layout smallest subdoc");
    eprintln!(
        "laid out smallest chapter `{smallest_name}` ({smallest_len} bytes, {} pages) in {:?}",
        sub_layout.pages.len(),
        t_sub_layout.elapsed()
    );
    assert!(!sub_layout.pages.is_empty());
}
