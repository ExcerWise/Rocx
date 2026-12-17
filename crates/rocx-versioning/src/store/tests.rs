use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::ResourceLimits;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
};

use super::{SnapshotInput, VersionStore, VersionStoreConfig};
use crate::error::VersioningError;
use crate::lock::VersionDocKey;
use crate::manifest::{MANIFEST_FILE_NAME, VersionManifest, read_manifest};

static STORE_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        let seq = STORE_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rust-docx-versioning-unit-{name}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn minimal_docx_bytes(text: &str) -> Vec<u8> {
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
    );
    let entries = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ];
    write_zip_deterministic(&entries).expect("write zip")
}

#[test]
fn atomic_quota_commit_rolls_back_other_doc_manifests_on_target_write_failure() {
    let root = TempDirGuard::new("rollback");
    let store = VersionStore::new(VersionStoreConfig {
        versions_root: root.path().to_path_buf(),
        max_blob_bytes: 1024 * 1024,
        max_versions_per_doc: 8,
        max_total_bytes: 10 * 1024 * 1024,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create store");

    let doc_a = VersionDocKey::from_stable_id("rollback-doc-a").expect("doc A");
    let doc_b = VersionDocKey::from_stable_id("rollback-doc-b").expect("doc B");
    let a_bytes = minimal_docx_bytes("Doc A payload");
    let b_bytes = minimal_docx_bytes("Doc B payload");

    let saved_a = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_a,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &a_bytes,
        })
        .expect("save doc A");

    let mut remove_ids = BTreeSet::new();
    remove_ids.insert(Box::<str>::from(saved_a.entry.version_id()));
    let prepared = vec![
        store
            .prepare_single_other_eviction(&doc_a, &remove_ids)
            .expect("prepare eviction"),
    ];

    // Sabotage target doc_b's manifest.json path with a directory so write_manifest fails
    // AFTER doc_a's updated manifest was written, forcing rollback of doc_a.
    let target_dir = store.doc_dir(&doc_b);
    fs::create_dir_all(target_dir.join(MANIFEST_FILE_NAME))
        .expect("create dir hazard at target manifest");
    let target_manifest = VersionManifest::new(doc_b.clone(), None);
    let b_sha = super::sha256_hex(&b_bytes);

    let err = store
        .execute_atomic_quota_commit(
            &target_dir,
            &b_sha,
            &b_bytes,
            None,
            &target_manifest,
            prepared,
        )
        .expect_err("target write must fail");
    assert!(matches!(err, VersioningError::PathUnsafe(_)));

    let reloaded_a = read_manifest(&store.doc_dir(&doc_a), &doc_a).expect("read rolled-back A");
    assert_eq!(reloaded_a.entries, vec![saved_a.entry.clone()]);
    assert_eq!(
        store
            .load_version_bytes(&doc_a, saved_a.entry.version_id())
            .expect("doc A blob preserved"),
        a_bytes
    );
    assert!(
        !target_dir
            .join("blobs")
            .join(format!("{b_sha}.docx"))
            .exists(),
        "orphan target blob must be cleaned up on rollback"
    );
}

#[test]
fn locked_eviction_prep_refuses_concurrently_pinned_or_contended_target_with_zero_writes() {
    use std::collections::BTreeMap;

    let root = TempDirGuard::new("prep-toctou");
    let a_bytes = minimal_docx_bytes("TOCTOU A");
    let b_bytes = minimal_docx_bytes("TOCTOU B");
    let c_bytes = minimal_docx_bytes("TOCTOU C");
    let cap = (a_bytes.len() + b_bytes.len()) as u64 + 64;

    let store = VersionStore::new(VersionStoreConfig {
        versions_root: root.path().to_path_buf(),
        max_blob_bytes: 1024 * 1024,
        max_versions_per_doc: 8,
        max_total_bytes: cap,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create store");

    let doc_a = VersionDocKey::from_stable_id("toctou-a").expect("doc A");
    let doc_b = VersionDocKey::from_stable_id("toctou-b").expect("doc B");
    let doc_c = VersionDocKey::from_stable_id("toctou-c").expect("doc C");

    let saved_a = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_a,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &a_bytes,
        })
        .expect("save A");
    let saved_b = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_b,
            source_display_name: None,
            author: "Bob",
            label: None,
            created_epoch_secs: 200,
            docx_bytes: &b_bytes,
        })
        .expect("save B");

    // 1. Concurrent pin on doc_a preserves it under lock and verify_locked_quota_total fails closed.
    store
        .set_pinned(&doc_a, saved_a.entry.version_id(), true)
        .expect("concurrently pin A");
    let mut evicted_map = BTreeMap::new();
    let mut set_a = BTreeSet::new();
    set_a.insert(Box::<str>::from(saved_a.entry.version_id()));
    evicted_map.insert(doc_a.clone(), set_a);

    let prepared = store
        .lock_and_prepare_evictions(&evicted_map)
        .expect("lock and prepare A");
    assert!(!prepared[0].changed);
    assert_eq!(prepared[0].actually_pruned, 0);

    let mut candidate_c = VersionManifest::new(doc_c, None);
    candidate_c.entries.push(super::VersionEntry {
        version_id: "ver_000001_aaaaaaaa".into(),
        sha256_hex: super::sha256_hex(&c_bytes).into_boxed_str(),
        byte_len: c_bytes.len() as u64,
        kind: super::VersionKind::AutoSave,
        pinned: false,
        label: None,
        author: "Carol".into(),
        created_epoch_secs: 300,
    });
    let mut other_states = BTreeMap::new();
    other_states.insert(
        doc_b.clone(),
        super::OtherDocState {
            manifest: None,
            fixed_bytes: b_bytes.len() as u64,
            locked: false,
        },
    );
    let err = super::verify_locked_quota_total(&candidate_c, &other_states, &prepared, cap)
        .expect_err("pinned A cannot satisfy cap");
    super::release_prepared_evictions(prepared);
    assert!(matches!(err, VersioningError::QuotaExceeded(_)));

    // 2. Contended second eviction target (doc_b) fails lock_and_prepare_evictions without writing doc_a.
    store
        .set_pinned(&doc_a, saved_a.entry.version_id(), false)
        .expect("unpin A");
    let mut set_b = BTreeSet::new();
    set_b.insert(Box::<str>::from(saved_b.entry.version_id()));
    evicted_map.insert(doc_b.clone(), set_b);

    let held_b = super::VersionLock::try_acquire(root.path(), &doc_b).expect("hold B");
    let lock_err = store
        .lock_and_prepare_evictions(&evicted_map)
        .expect_err("contended B must fail");
    drop(held_b);
    assert!(matches!(lock_err, VersioningError::LockHeld(_)));

    assert_eq!(
        store
            .load_version_bytes(&doc_a, saved_a.entry.version_id())
            .expect("doc A untouched"),
        a_bytes
    );
    assert_eq!(
        store
            .load_version_bytes(&doc_b, saved_b.entry.version_id())
            .expect("doc B untouched"),
        b_bytes
    );
}

#[test]
fn fifo_pruning_runs_before_manifest_budget_check() {
    let root = TempDirGuard::new("budget-after-prune");
    let store = VersionStore::new(VersionStoreConfig {
        versions_root: root.path().to_path_buf(),
        max_blob_bytes: 1024 * 1024,
        max_versions_per_doc: 1,
        max_total_bytes: 64 * 1024 * 1024,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create store");

    let doc_key = VersionDocKey::from_stable_id("budget-prune-doc").expect("doc key");
    let bytes_old = minimal_docx_bytes("Budget old");
    let bytes_new = minimal_docx_bytes("Budget new");
    let sha_old = super::sha256_hex(&bytes_old);

    let long_label = "L".repeat(crate::limits::MAX_VERSION_LABEL_BYTES);
    let long_author = "A".repeat(crate::limits::MAX_AUTHOR_NAME_BYTES);
    let sample_entry = super::VersionEntry {
        version_id: "ver_000001_aaaaaaaa".into(),
        sha256_hex: sha_old.clone().into_boxed_str(),
        byte_len: bytes_old.len() as u64,
        kind: super::VersionKind::Named,
        pinned: true,
        label: Some(long_label.clone().into_boxed_str()),
        author: long_author.clone().into_boxed_str(),
        created_epoch_secs: 1,
    };
    let entry_json_bytes = serde_json::to_vec(&sample_entry).expect("sample").len() + 6;
    let target_pinned = (crate::limits::MAX_MANIFEST_BYTES / entry_json_bytes).saturating_sub(3);

    let mut manifest = VersionManifest::new(doc_key.clone(), None);
    for idx in 1..=target_pinned {
        manifest.entries.push(super::VersionEntry {
            version_id: format!("ver_{idx:06}_aaaaaaaa").into_boxed_str(),
            sha256_hex: sha_old.clone().into_boxed_str(),
            byte_len: bytes_old.len() as u64,
            kind: super::VersionKind::Named,
            pinned: true,
            label: Some(long_label.clone().into_boxed_str()),
            author: long_author.clone().into_boxed_str(),
            created_epoch_secs: idx as i64,
        });
    }
    // Push one unpinned entry, then pad with pinned entries while staying <= MAX_MANIFEST_BYTES
    // so the next AutoSave crosses MAX_MANIFEST_BYTES before FIFO pruning runs.
    manifest.entries.push(super::VersionEntry {
        version_id: "ver_999997_bbbbbbbb".into(),
        sha256_hex: sha_old.clone().into_boxed_str(),
        byte_len: bytes_old.len() as u64,
        kind: super::VersionKind::AutoSave,
        pinned: false,
        label: Some(long_label.into_boxed_str()),
        author: long_author.clone().into_boxed_str(),
        created_epoch_secs: 1,
    });
    while serde_json::to_vec(&manifest).expect("manifest").len() + entry_json_bytes
        <= crate::limits::MAX_MANIFEST_BYTES
    {
        let idx = manifest.entries.len() + 1;
        manifest.entries.push(super::VersionEntry {
            version_id: format!("ver_{idx:06}_cccccccc").into_boxed_str(),
            sha256_hex: sha_old.clone().into_boxed_str(),
            byte_len: bytes_old.len() as u64,
            kind: super::VersionKind::Named,
            pinned: true,
            label: Some(
                "P".repeat(crate::limits::MAX_VERSION_LABEL_BYTES)
                    .into_boxed_str(),
            ),
            author: long_author.clone().into_boxed_str(),
            created_epoch_secs: idx as i64,
        });
    }
    let gap = crate::limits::MAX_MANIFEST_BYTES
        .saturating_sub(serde_json::to_vec(&manifest).expect("manifest").len());
    if gap > 200 {
        let pad_len = gap
            .saturating_sub(200)
            .clamp(1, crate::limits::MAX_VERSION_LABEL_BYTES);
        manifest.entries.push(super::VersionEntry {
            version_id: "ver_999996_dddddddd".into(),
            sha256_hex: sha_old.clone().into_boxed_str(),
            byte_len: bytes_old.len() as u64,
            kind: super::VersionKind::Named,
            pinned: true,
            label: Some("P".repeat(pad_len).into_boxed_str()),
            author: "Pad".into(),
            created_epoch_secs: 2,
        });
    }
    let encoded_len = serde_json::to_vec(&manifest).expect("manifest").len();
    assert!(encoded_len <= crate::limits::MAX_MANIFEST_BYTES);
    assert!(encoded_len + 450 > crate::limits::MAX_MANIFEST_BYTES);
    let doc_dir = store.doc_dir(&doc_key);
    super::write_manifest(&doc_dir, &manifest).expect("seed near-budget manifest");
    super::write_blob_if_needed(&doc_dir, &sha_old, &bytes_old).expect("seed old blob");

    let outcome = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: None,
            author: &long_author,
            label: None,
            created_epoch_secs: 999_999,
            docx_bytes: &bytes_new,
        })
        .expect("FIFO prune before manifest budget check must allow save");
    assert_eq!(outcome.pruned_versions, 1);
}

#[test]
fn duplicate_auto_save_restores_missing_truncated_and_corrupt_blobs() {
    let root = TempDirGuard::new("repair-duplicate");
    let store = VersionStore::new(VersionStoreConfig::with_versions_root(root.path())).unwrap();
    let key = VersionDocKey::from_stable_id("duplicate").unwrap();
    let bytes = minimal_docx_bytes("Original");
    let mut input = SnapshotInput {
        doc_key: &key,
        source_display_name: None,
        author: "Test",
        label: Some("Pinned"),
        created_epoch_secs: 1,
        docx_bytes: &bytes,
    };
    let saved = store.save_named_version(&input).unwrap();
    input.label = None;
    let blob = root
        .path()
        .join(key.as_str())
        .join("blobs")
        .join(format!("{}.docx", saved.entry.sha256_hex()));
    for damaged in [None, Some(vec![1]), Some(vec![0; bytes.len()])] {
        match damaged {
            None => fs::remove_file(&blob).unwrap(),
            Some(data) => fs::write(&blob, data).unwrap(),
        }
        let duplicate = store.record_auto_save(&input).unwrap();
        assert!(duplicate.deduplicated);
        assert_eq!(duplicate.entry, saved.entry);
        assert_eq!(
            store
                .load_version_bytes(&key, saved.entry.version_id())
                .unwrap(),
            bytes
        );
    }
    let dir = store.doc_dir(&key);
    let mut manifest = read_manifest(&dir, &key).unwrap();
    let path = dir.join(MANIFEST_FILE_NAME);
    let original_manifest = fs::read(&path).unwrap();
    manifest.entries[0].byte_len += 1;
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(matches!(
        store.record_auto_save(&input),
        Err(VersioningError::CorruptBlob(_))
    ));
    assert_eq!(fs::read(&blob).unwrap(), bytes);
    fs::write(path, original_manifest).unwrap();
    fs::remove_file(&blob).unwrap();
    fs::create_dir(&blob).unwrap();
    assert!(store.record_auto_save(&input).is_err());
    assert_eq!(store.list_versions(&key).unwrap().len(), 1);
}

#[test]
fn version_store_full_lifecycle_dedup_rename_pin_restore_and_corruption_errors() {
    assert!(matches!(
        VersionStore::new(VersionStoreConfig::default()),
        Err(VersioningError::PathUnsafe(_))
    ));
    let bad_blob_cfg = VersionStoreConfig {
        versions_root: PathBuf::from("ok"),
        max_blob_bytes: 0,
        ..VersionStoreConfig::default()
    };
    assert!(matches!(
        VersionStore::new(bad_blob_cfg),
        Err(VersioningError::ResourceLimitExceeded(_))
    ));

    let root = TempDirGuard::new("full-life");
    let store = VersionStore::new(VersionStoreConfig::with_versions_root(root.path()))
        .expect("valid store");
    let doc_key = VersionDocKey::from_stable_id("lifecycle-doc").expect("key");
    assert!(
        store
            .list_versions(&doc_key)
            .expect("empty list")
            .is_empty()
    );
    assert!(matches!(
        store.load_version_bytes(&doc_key, "ver_000001_aaaaaaaa"),
        Err(VersioningError::VersionNotFound(_))
    ));

    let b1 = minimal_docx_bytes("Version One");
    let b2 = minimal_docx_bytes("Version Two");
    let out1 = store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: Some("Report.docx"),
            author: "Alice",
            label: Some("Milestone 1"),
            created_epoch_secs: 100,
            docx_bytes: &b1,
        })
        .expect("save named");
    assert!(!out1.deduplicated);

    let dedup = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: Some("Report.docx"),
            author: "Alice",
            label: None,
            created_epoch_secs: 105,
            docx_bytes: &b1,
        })
        .expect("dedup auto save");
    assert!(dedup.deduplicated);

    let renamed = store
        .rename_version(&doc_key, &out1.entry.version_id, "Renamed M1")
        .expect("rename");
    assert_eq!(renamed.label.as_deref(), Some("Renamed M1"));

    let unpinned = store
        .set_pinned(&doc_key, &out1.entry.version_id, false)
        .expect("unpin");
    assert!(!unpinned.pinned);

    let restored_copy = store
        .restore_as_copy(&doc_key, &out1.entry.version_id)
        .expect("restore copy");
    assert!(restored_copy.safety_snapshot.is_none());

    let restored_cur = store
        .restore_into_current(
            &doc_key,
            &out1.entry.version_id,
            &SnapshotInput {
                doc_key: &doc_key,
                source_display_name: Some("Report.docx"),
                author: "Bob",
                label: None,
                created_epoch_secs: 200,
                docx_bytes: &b2,
            },
        )
        .expect("restore into current");
    assert!(restored_cur.safety_snapshot.is_some());
    assert!(
        store
            .load_version_package(&doc_key, &out1.entry.version_id)
            .is_ok()
    );

    let list = store.list_versions(&doc_key).expect("list");
    assert_eq!(list.len(), 2);

    // Tamper blob file to trigger CorruptBlob verification failure.
    let blob_path = root
        .path()
        .join(doc_key.as_str())
        .join("blobs")
        .join(format!("{}.docx", out1.entry.sha256_hex));
    fs::write(&blob_path, b"tampered").expect("tamper blob");
    assert!(matches!(
        store.load_version_bytes(&doc_key, &out1.entry.version_id),
        Err(VersioningError::CorruptBlob(_))
    ));

    store
        .delete_version(&doc_key, &out1.entry.version_id)
        .expect("delete version");
    assert_eq!(
        store.list_versions(&doc_key).expect("after delete").len(),
        1
    );
}
