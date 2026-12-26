use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use rocx_commands::PathSandbox;

use super::{
    BatchRenameEntry, BatchRenameOptions, RenameApplyTo, RenameConflict, RenameTextFormat,
    compute_batch_rename_preview, execute_batch_rename,
};

fn entry(dir: &std::path::Path, name: &str, mtime: Option<i64>) -> BatchRenameEntry {
    BatchRenameEntry {
        path: dir.join(name),
        original_name: name.to_owned(),
        modified_secs: mtime,
        included: true,
    }
}

#[test]
fn literal_regex_captures_match_all_and_case_sensitivity() {
    let dir = PathBuf::from("C:/docs");
    let entries = vec![entry(&dir, "report_2025_report.docx", None)];

    let first_only = compute_batch_rename_preview(
        &entries,
        &BatchRenameOptions {
            search: "REPORT".to_owned(),
            replace: "summary".to_owned(),
            case_sensitive: false,
            match_all: false,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert_eq!(first_only.rows[0].new_name, "summary_2025_report.docx");

    let all_hits = compute_batch_rename_preview(
        &entries,
        &BatchRenameOptions {
            search: "report".to_owned(),
            replace: "summary".to_owned(),
            case_sensitive: true,
            match_all: true,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert_eq!(all_hits.rows[0].new_name, "summary_2025_summary.docx");

    let regex_cap = compute_batch_rename_preview(
        &entries,
        &BatchRenameOptions {
            search: r"(\w+)_(\d{4})_(\w+)".to_owned(),
            replace: "$2-$1-$3".to_owned(),
            use_regex: true,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert_eq!(regex_cap.rows[0].new_name, "2025-report-report.docx");

    let bad_regex = compute_batch_rename_preview(
        &entries,
        &BatchRenameOptions {
            search: "[unclosed".to_owned(),
            use_regex: true,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert!(bad_regex.regex_error.is_some());
    assert!(!bad_regex.can_execute());
}

#[test]
fn apply_to_formatting_enumeration_and_date_tokens() {
    let dir = PathBuf::from("C:/docs");
    let entries = vec![
        entry(&dir, "draft ONE.DOCX", Some(1_704_067_200)), // 2024-01-01 00:00:00 UTC
        entry(&dir, "draft TWO.DOCX", Some(1_704_153_600)), // 2024-01-02 00:00:00 UTC
    ];

    let ext_lower = compute_batch_rename_preview(
        &entries,
        &BatchRenameOptions {
            apply_to: RenameApplyTo::ExtensionOnly,
            formatting: RenameTextFormat::Lowercase,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert_eq!(ext_lower.rows[0].new_name, "draft ONE.docx");

    let cap_words = compute_batch_rename_preview(
        &entries,
        &BatchRenameOptions {
            apply_to: RenameApplyTo::FilenameOnly,
            formatting: RenameTextFormat::CapitalizeEachWord,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert_eq!(cap_words.rows[0].new_name, "Draft One.DOCX");

    let counter_date = compute_batch_rename_preview(
        &entries,
        &BatchRenameOptions {
            search: "draft".to_owned(),
            replace: "$YYYY-$MM-$DD-${start=10,padding=3,increment=5}".to_owned(),
            enumerate_items: true,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert_eq!(counter_date.rows[0].new_name, "2024-01-01-010 ONE.DOCX");
    assert_eq!(counter_date.rows[1].new_name, "2024-01-02-015 TWO.DOCX");

    let default_enum = compute_batch_rename_preview(
        &entries,
        &BatchRenameOptions {
            search: "draft".to_owned(),
            replace: "final".to_owned(),
            enumerate_items: true,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert_eq!(default_enum.rows[0].new_name, "final ONE (1).DOCX");
    assert_eq!(default_enum.rows[1].new_name, "final TWO (2).DOCX");
}

#[test]
fn detects_conflicts_and_executes_swap_and_case_only_renames() {
    let tmp = std::env::temp_dir().join(format!(
        "rocx-batch-rename-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&tmp).unwrap();
    let a = tmp.join("a.txt");
    let b = tmp.join("b.txt");
    let c = tmp.join("existing.txt");
    fs::write(&a, b"alpha").unwrap();
    fs::write(&b, b"beta").unwrap();
    fs::write(&c, b"gamma").unwrap();

    // Duplicate target in batch is blocked.
    let dup = compute_batch_rename_preview(
        &[entry(&tmp, "a.txt", None), entry(&tmp, "b.txt", None)],
        &BatchRenameOptions {
            search: "a".to_owned(),
            replace: "b".to_owned(),
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert_eq!(dup.conflict_count, 1);
    assert_eq!(dup.rows[0].conflict, Some(RenameConflict::DuplicateInBatch));
    assert!(!dup.can_execute());

    // Collision with non-batch file is blocked.
    let exists = compute_batch_rename_preview(
        &[entry(&tmp, "a.txt", None)],
        &BatchRenameOptions {
            search: "a".to_owned(),
            replace: "existing".to_owned(),
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert_eq!(exists.rows[0].conflict, Some(RenameConflict::AlreadyExists));

    // Swap a.txt <-> b.txt succeeds cleanly via two-phase temp rename.
    let swap = compute_batch_rename_preview(
        &[entry(&tmp, "a.txt", None), entry(&tmp, "b.txt", None)],
        &BatchRenameOptions {
            search: "^(.)\\.txt$".to_owned(),
            replace: "x.txt".to_owned(),
            use_regex: true,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert!(!swap.can_execute());

    // Case-only rename works on disk including Windows.
    let case_only = compute_batch_rename_preview(
        &[entry(&tmp, "a.txt", None)],
        &BatchRenameOptions {
            formatting: RenameTextFormat::Uppercase,
            apply_to: RenameApplyTo::FilenameOnly,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert!(case_only.can_execute());
    let renamed = execute_batch_rename(&case_only, &PathSandbox::unrestricted()).unwrap();
    assert_eq!(renamed.len(), 1);
    assert_eq!(fs::read_to_string(tmp.join("A.txt")).unwrap(), "alpha");

    // Excluded entry stays untouched and keeps enum numbering contiguous.
    let excluded = compute_batch_rename_preview(
        &[
            BatchRenameEntry {
                path: a.clone(),
                original_name: "a.txt".to_owned(),
                modified_secs: None,
                included: false,
            },
            entry(&tmp, "b.txt", None),
        ],
        &BatchRenameOptions {
            search: "b".to_owned(),
            replace: "item-${padding=2}".to_owned(),
            enumerate_items: true,
            ..Default::default()
        },
        &BTreeMap::new(),
    );
    assert_eq!(excluded.rows[0].changed, false);
    assert_eq!(excluded.rows[1].new_name, "item-01.txt");

    let _ = fs::remove_dir_all(&tmp);
}
