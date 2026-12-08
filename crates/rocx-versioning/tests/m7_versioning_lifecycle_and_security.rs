#![forbid(unsafe_code)]

//! Task 3 Layer-3 M7 `VersionStore` lifecycle, quota, restore, and security integration tests.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::ResourceLimits;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, WML_NS, diff_semantic_digests, semantic_digest, validate_package_invariants,
    write_zip_deterministic,
};
use rocx_versioning::{
    MANIFEST_FILE_NAME, MAX_VERSION_LABEL_BYTES, SnapshotInput, VersionDocKey, VersionKind,
    VersionLock, VersionStore, VersionStoreConfig, VersioningError, sha256_hex,
};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rust-docx-versioning-store-{name}-{}-{seq}",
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

fn build_docx_bytes(body_text: &str) -> Vec<u8> {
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
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>{body_text}</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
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
    let bytes = write_zip_deterministic(&entries).expect("write deterministic zip");
    let (pkg, _warnings) =
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("parse test docx");
    validate_package_invariants(&pkg).expect("validate test docx");
    bytes
}

fn list_blob_files(versions_root: &Path, doc_key: &VersionDocKey) -> BTreeSet<String> {
    let blobs_dir = versions_root.join(doc_key.as_str()).join("blobs");
    if !blobs_dir.exists() {
        return BTreeSet::new();
    }
    fs::read_dir(&blobs_dir)
        .expect("read blobs dir")
        .map(|entry| {
            entry
                .expect("dir entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

fn assert_evicted_and_kept(
    store: &VersionStore,
    doc_key: &VersionDocKey,
    first_id: &str,
    auto_ids: &[(String, Vec<u8>)],
    evicted_prefix_count: usize,
) {
    assert!(matches!(
        store.load_version_bytes(doc_key, first_id),
        Err(VersioningError::VersionNotFound(_))
    ));
    for (evicted_id, _) in auto_ids.iter().take(evicted_prefix_count) {
        assert!(matches!(
            store.load_version_bytes(doc_key, evicted_id),
            Err(VersioningError::VersionNotFound(_))
        ));
    }
    for (kept_id, kept_bytes) in auto_ids.iter().skip(evicted_prefix_count) {
        assert_eq!(
            store
                .load_version_bytes(doc_key, kept_id)
                .expect("kept auto-save"),
            *kept_bytes
        );
    }
}

fn assert_entries_newest_first(entries: &[rocx_versioning::VersionEntry]) {
    for pair in entries.windows(2) {
        assert!(
            pair[0].created_epoch_secs() >= pair[1].created_epoch_secs(),
            "entries must be sorted newest-first: {entries:?}"
        );
    }
}

#[test]
fn auto_save_deduplicates_identical_bytes_and_named_versions_survive_fifo_pruning() {
    let root = TempDirGuard::new("dedup-fifo");
    let doc_key = VersionDocKey::from_stable_id("doc-alpha").expect("doc key");
    let max_versions_per_doc = 4usize;
    let store = VersionStore::new(VersionStoreConfig {
        versions_root: root.path().to_path_buf(),
        max_versions_per_doc,
        ..VersionStoreConfig::default()
    })
    .expect("create VersionStore");

    let initial_bytes = build_docx_bytes("Initial draft");
    let first = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: Some("Proposal.docx"),
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_000,
            docx_bytes: &initial_bytes,
        })
        .expect("record first auto-save");
    assert!(!first.deduplicated);
    assert_eq!(first.pruned_versions, 0);
    assert_eq!(first.entry.kind(), VersionKind::AutoSave);
    assert!(!first.entry.is_pinned());

    let dup = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: Some("Proposal.docx"),
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_010,
            docx_bytes: &initial_bytes,
        })
        .expect("record duplicate auto-save");
    assert!(dup.deduplicated);
    assert_eq!(dup.pruned_versions, 0);
    assert_eq!(dup.entry, first.entry);
    assert_eq!(store.list_versions(&doc_key).expect("list").len(), 1);
    assert_eq!(list_blob_files(root.path(), &doc_key).len(), 1);

    let named_bytes = build_docx_bytes("Board-ready milestone");
    let named = store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: Some("Proposal.docx"),
            author: "Bob",
            label: Some("Board Milestone"),
            created_epoch_secs: 1_700_000_020,
            docx_bytes: &named_bytes,
        })
        .expect("save named version");
    assert!(!named.deduplicated);
    assert_eq!(named.entry.kind(), VersionKind::Named);
    assert!(named.entry.is_pinned());
    assert_eq!(named.entry.label(), Some("Board Milestone"));

    let total_extra = max_versions_per_doc + 5;
    let mut auto_ids = Vec::with_capacity(total_extra);
    for idx in 0..total_extra {
        let bytes = build_docx_bytes(&format!("Auto-save revision #{idx}"));
        let outcome = store
            .record_auto_save(&SnapshotInput {
                doc_key: &doc_key,
                source_display_name: Some("Proposal.docx"),
                author: "Alice",
                label: None,
                created_epoch_secs: 1_700_000_100 + idx as i64,
                docx_bytes: &bytes,
            })
            .expect("record auto-save");
        assert!(!outcome.deduplicated);
        auto_ids.push((outcome.entry.version_id().to_owned(), bytes));
    }

    let entries = store.list_versions(&doc_key).expect("list versions");
    assert_eq!(entries.len(), max_versions_per_doc + 1);
    assert_eq!(
        entries.iter().filter(|e| !e.is_pinned()).count(),
        max_versions_per_doc
    );
    assert!(
        entries
            .iter()
            .any(|e| e.version_id() == named.entry.version_id())
    );
    assert_entries_newest_first(&entries);
    assert_eq!(entries[0].version_id(), auto_ids.last().unwrap().0);

    assert_evicted_and_kept(&store, &doc_key, first.entry.version_id(), &auto_ids, 5);

    let blobs = list_blob_files(root.path(), &doc_key);
    assert_eq!(blobs.len(), max_versions_per_doc + 1);
    assert!(!blobs.contains(&format!("{}.docx", sha256_hex(&initial_bytes))));

    let loaded_named = store
        .load_version_bytes(&doc_key, named.entry.version_id())
        .expect("load surviving named version");
    assert_eq!(loaded_named, named_bytes);
}

#[test]
fn restore_into_current_creates_pre_restore_snapshot_and_restore_as_copy_is_read_only() {
    let root = TempDirGuard::new("restore");
    let doc_key = VersionDocKey::from_stable_id("doc-restore").expect("doc key");
    let store = VersionStore::new(VersionStoreConfig::with_versions_root(root.path()))
        .expect("create VersionStore");

    let v1_bytes = build_docx_bytes("Version One");
    let v1 = store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: Some("Contract.docx"),
            author: "Alice",
            label: Some("v1"),
            created_epoch_secs: 1_700_000_000,
            docx_bytes: &v1_bytes,
        })
        .expect("save v1");

    let v2_bytes = build_docx_bytes("Version Two");
    let _v2 = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: Some("Contract.docx"),
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_050,
            docx_bytes: &v2_bytes,
        })
        .expect("save v2");

    let before_copy_count = store.list_versions(&doc_key).expect("list before").len();
    assert_eq!(before_copy_count, 2);

    // restore_as_copy must be read-only and write zero safety snapshots.
    let copy_res = store
        .restore_as_copy(&doc_key, v1.entry.version_id())
        .expect("restore as copy");
    assert!(copy_res.safety_snapshot.is_none());
    assert_eq!(copy_res.restored_bytes, v1_bytes);
    let (v1_pkg, _) = OoxmlPackage::from_bytes(&v1_bytes, &ResourceLimits::DEFAULT).unwrap();
    assert!(
        diff_semantic_digests(
            &semantic_digest(&copy_res.restored_package),
            &semantic_digest(&v1_pkg)
        )
        .is_empty()
    );
    assert_eq!(
        store
            .list_versions(&doc_key)
            .expect("list after copy")
            .len(),
        before_copy_count
    );

    // restore_into_current records a PreRestore safety snapshot of the active document first.
    let current_unsaved_bytes = build_docx_bytes("Current Unsaved Edits");
    let into_res = store
        .restore_into_current(
            &doc_key,
            v1.entry.version_id(),
            &SnapshotInput {
                doc_key: &doc_key,
                source_display_name: Some("Contract.docx"),
                author: "Bob",
                label: None,
                created_epoch_secs: 1_700_000_100,
                docx_bytes: &current_unsaved_bytes,
            },
        )
        .expect("restore into current");

    let safety = into_res
        .safety_snapshot
        .expect("must return PreRestore safety snapshot");
    assert_eq!(safety.kind(), VersionKind::PreRestore);
    assert_eq!(into_res.restored_bytes, v1_bytes);
    assert_eq!(
        store
            .list_versions(&doc_key)
            .expect("list after into")
            .len(),
        3
    );

    // Restoring right back to the PreRestore snapshot recovers the unsaved edits cleanly.
    let undo_restore = store
        .restore_into_current(
            &doc_key,
            safety.version_id(),
            &SnapshotInput {
                doc_key: &doc_key,
                source_display_name: Some("Contract.docx"),
                author: "Bob",
                label: None,
                created_epoch_secs: 1_700_000_200,
                docx_bytes: &into_res.restored_bytes,
            },
        )
        .expect("restore back to PreRestore snapshot");
    assert_eq!(undo_restore.restored_bytes, current_unsaved_bytes);
    assert!(undo_restore.safety_snapshot.is_some());
}

#[test]
fn profile_quota_and_blob_size_limits_evict_or_refuse_cleanly() {
    let root = TempDirGuard::new("quotas");
    let doc_a = VersionDocKey::from_stable_id("quota-doc-a").expect("doc A");
    let doc_b = VersionDocKey::from_stable_id("quota-doc-b").expect("doc B");

    let sample_bytes = build_docx_bytes("Quota test baseline payload");
    let sample_len = sample_bytes.len() as u64;

    // 1. Oversized blob (> max_blob_bytes) fails with ResourceLimitExceeded.
    let small_blob_store = VersionStore::new(VersionStoreConfig {
        versions_root: root.path().join("blob-cap"),
        max_blob_bytes: sample_len - 1,
        max_versions_per_doc: 8,
        max_total_bytes: sample_len * 10,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create small blob store");

    let err = small_blob_store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_a,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_000,
            docx_bytes: &sample_bytes,
        })
        .expect_err("oversized blob must fail");
    assert!(matches!(err, VersioningError::ResourceLimitExceeded(_)));

    // 2. Profile-wide quota evicts oldest unpinned entries across documents.
    let doc_a_1 = build_docx_bytes("Doc A v1 payload");
    let doc_a_2 = build_docx_bytes("Doc A v2 payload");
    let doc_b_1 = build_docx_bytes("Doc B v1 payload");
    let doc_b_2 = build_docx_bytes("Doc B v2 payload");
    let max_single = [doc_a_1.len(), doc_a_2.len(), doc_b_1.len(), doc_b_2.len()]
        .into_iter()
        .max()
        .unwrap() as u64;
    let total_budget = max_single * 2 + 64;

    let quota_root = root.path().join("profile-cap");
    let quota_store = VersionStore::new(VersionStoreConfig {
        versions_root: quota_root.clone(),
        max_blob_bytes: max_single + 256,
        max_versions_per_doc: 8,
        max_total_bytes: total_budget,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create quota store");

    // Oldest overall unpinned entry is doc_a_1 (t=100), followed by doc_b_1 (t=200).
    let a1 = quota_store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_a,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &doc_a_1,
        })
        .expect("save doc_a_1");
    let b1 = quota_store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_b,
            source_display_name: None,
            author: "Bob",
            label: None,
            created_epoch_secs: 200,
            docx_bytes: &doc_b_1,
        })
        .expect("save doc_b_1");

    // Saving doc_b_2 (t=300) pushes total past 2 * max_single + 64 -> must evict oldest globally (doc_a_1).
    let b2 = quota_store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_b,
            source_display_name: None,
            author: "Bob",
            label: None,
            created_epoch_secs: 300,
            docx_bytes: &doc_b_2,
        })
        .expect("save doc_b_2 with cross-doc eviction");
    assert!(b2.pruned_versions >= 1);
    assert!(
        quota_store
            .list_versions(&doc_a)
            .expect("list a")
            .is_empty(),
        "oldest unpinned entry in doc_a must be evicted"
    );
    assert!(list_blob_files(&quota_root, &doc_a).is_empty());
    assert_eq!(quota_store.list_versions(&doc_b).expect("list b").len(), 2);
    assert!(matches!(
        quota_store.load_version_bytes(&doc_a, a1.entry.version_id()),
        Err(VersioningError::VersionNotFound(_))
    ));
    assert_eq!(
        quota_store
            .load_version_bytes(&doc_b, b1.entry.version_id())
            .expect("b1 survives"),
        doc_b_1
    );

    // 3. When all existing entries are pinned, exceeding max_total_bytes returns QuotaExceeded without deleting pinned versions.
    let pinned_root = root.path().join("pinned-cap");
    let pinned_store = VersionStore::new(VersionStoreConfig {
        versions_root: pinned_root,
        max_blob_bytes: max_single + 256,
        max_versions_per_doc: 8,
        max_total_bytes: total_budget,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create pinned quota store");

    let p1 = pinned_store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_a,
            source_display_name: None,
            author: "Alice",
            label: Some("Pinned A1"),
            created_epoch_secs: 100,
            docx_bytes: &doc_a_1,
        })
        .expect("save p1");
    let p2 = pinned_store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_b,
            source_display_name: None,
            author: "Bob",
            label: Some("Pinned B1"),
            created_epoch_secs: 200,
            docx_bytes: &doc_b_1,
        })
        .expect("save p2");

    let quota_err = pinned_store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_a,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 300,
            docx_bytes: &doc_a_2,
        })
        .expect_err("all pinned must fail with QuotaExceeded");
    assert!(matches!(quota_err, VersioningError::QuotaExceeded(_)));
    assert_eq!(
        pinned_store
            .load_version_bytes(&doc_a, p1.entry.version_id())
            .expect("p1 preserved"),
        doc_a_1
    );
    assert_eq!(
        pinned_store
            .load_version_bytes(&doc_b, p2.entry.version_id())
            .expect("p2 preserved"),
        doc_b_1
    );
}

fn assert_rejects_bad_bytes(store: &VersionStore, doc_key: &VersionDocKey) {
    assert!(matches!(
        store.record_auto_save(&SnapshotInput {
            doc_key,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_010,
            docx_bytes: b"not-a-zip-docx-at-all",
        }),
        Err(VersioningError::Store(_))
    ));
    assert!(matches!(
        store.record_auto_save(&SnapshotInput {
            doc_key,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_011,
            docx_bytes: b"",
        }),
        Err(VersioningError::CorruptBlob(_))
    ));
}

fn assert_rejects_bad_labels(
    store: &VersionStore,
    doc_key: &VersionDocKey,
    version_id: &str,
    valid_bytes: &[u8],
) {
    let long_label = "x".repeat(MAX_VERSION_LABEL_BYTES + 1);
    for bad_label in ["", "   ", "bad\nlabel", "bad\0label", long_label.as_str()] {
        assert!(
            matches!(
                store.save_named_version(&SnapshotInput {
                    doc_key,
                    source_display_name: None,
                    author: "Alice",
                    label: Some(bad_label),
                    created_epoch_secs: 1_700_000_020,
                    docx_bytes: valid_bytes,
                }),
                Err(VersioningError::InvalidLabel(_))
            ),
            "expected InvalidLabel for {bad_label:?}"
        );
        assert!(matches!(
            store.rename_version(doc_key, version_id, bad_label),
            Err(VersioningError::InvalidLabel(_))
        ));
    }
    assert!(matches!(
        store.save_named_version(&SnapshotInput {
            doc_key,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_021,
            docx_bytes: valid_bytes,
        }),
        Err(VersioningError::InvalidLabel(_))
    ));
}

fn assert_rejects_hostile_version_ids(
    store: &VersionStore,
    doc_key: &VersionDocKey,
    valid_bytes: &[u8],
) {
    for hostile_id in ["", ".", "..", "../secret", "a/b", r"a\b", "bad\0id"] {
        assert!(matches!(
            store.load_version_bytes(doc_key, hostile_id),
            Err(VersioningError::InvalidVersionId(_))
        ));
        assert!(matches!(
            store.load_version_package(doc_key, hostile_id),
            Err(VersioningError::InvalidVersionId(_))
        ));
        assert!(matches!(
            store.rename_version(doc_key, hostile_id, "Ok"),
            Err(VersioningError::InvalidVersionId(_))
        ));
        assert!(matches!(
            store.set_pinned(doc_key, hostile_id, true),
            Err(VersioningError::InvalidVersionId(_))
        ));
        assert!(matches!(
            store.delete_version(doc_key, hostile_id),
            Err(VersioningError::InvalidVersionId(_))
        ));
        assert!(matches!(
            store.restore_as_copy(doc_key, hostile_id),
            Err(VersioningError::InvalidVersionId(_))
        ));
        assert!(matches!(
            store.restore_into_current(
                doc_key,
                hostile_id,
                &SnapshotInput {
                    doc_key,
                    source_display_name: None,
                    author: "Alice",
                    label: None,
                    created_epoch_secs: 1_700_000_022,
                    docx_bytes: valid_bytes,
                }
            ),
            Err(VersioningError::InvalidVersionId(_))
        ));
    }
}

fn assert_tampered_blob_and_corrupt_manifest_fail_closed(
    store: &VersionStore,
    versions_root: &Path,
    doc_key: &VersionDocKey,
    version_id: &str,
    sha256: &str,
) {
    let blob_path = versions_root
        .join(doc_key.as_str())
        .join("blobs")
        .join(format!("{sha256}.docx"));
    let mut tampered = fs::read(&blob_path).expect("read stored blob");
    tampered[0] ^= 0xFF;
    fs::write(&blob_path, &tampered).expect("write tampered blob");

    assert!(matches!(
        store.load_version_bytes(doc_key, version_id),
        Err(VersioningError::CorruptBlob(_))
    ));
    assert!(matches!(
        store.load_version_package(doc_key, version_id),
        Err(VersioningError::CorruptBlob(_))
    ));
    assert!(matches!(
        store.restore_as_copy(doc_key, version_id),
        Err(VersioningError::CorruptBlob(_))
    ));

    let manifest_path = versions_root
        .join(doc_key.as_str())
        .join(MANIFEST_FILE_NAME);
    fs::write(&manifest_path, b"{not-valid-json").expect("corrupt manifest");
    assert!(matches!(
        store.list_versions(doc_key),
        Err(VersioningError::CorruptManifest(_))
    ));
    assert!(matches!(
        store.load_version_bytes(doc_key, version_id),
        Err(VersioningError::CorruptManifest(_))
    ));
}

#[test]
fn tampered_blobs_corrupt_manifests_lock_contention_and_hostile_ids_fail_closed() {
    let root = TempDirGuard::new("security");
    let doc_key = VersionDocKey::from_stable_id("sec-doc").expect("doc key");
    let locked_doc = VersionDocKey::from_stable_id("locked-doc").expect("locked doc key");
    let store = VersionStore::new(VersionStoreConfig::with_versions_root(root.path()))
        .expect("create VersionStore");

    let valid_bytes = build_docx_bytes("Security baseline");
    let saved = store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: Some("Secure.docx"),
            author: "Alice",
            label: Some("Clean"),
            created_epoch_secs: 1_700_000_000,
            docx_bytes: &valid_bytes,
        })
        .expect("save baseline");

    assert_rejects_bad_bytes(&store, &doc_key);
    assert_rejects_bad_labels(&store, &doc_key, saved.entry.version_id(), &valid_bytes);
    assert_rejects_hostile_version_ids(&store, &doc_key, &valid_bytes);

    let held_lock =
        VersionLock::try_acquire(root.path(), &locked_doc).expect("acquire external lock");
    assert!(matches!(
        store.record_auto_save(&SnapshotInput {
            doc_key: &locked_doc,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_030,
            docx_bytes: &valid_bytes,
        }),
        Err(VersioningError::LockHeld(_))
    ));
    drop(held_lock);

    assert_tampered_blob_and_corrupt_manifest_fail_closed(
        &store,
        root.path(),
        &doc_key,
        saved.entry.version_id(),
        saved.entry.sha256_hex(),
    );
}

#[test]
fn rename_set_pinned_and_delete_shared_vs_unshared_blob_gc() {
    let root = TempDirGuard::new("lifecycle-ops");
    let doc_key = VersionDocKey::from_stable_id("doc-lifecycle").expect("doc key");
    let store = VersionStore::new(VersionStoreConfig {
        versions_root: root.path().to_path_buf(),
        max_versions_per_doc: 2,
        ..VersionStoreConfig::default()
    })
    .expect("create VersionStore");

    let shared_bytes = build_docx_bytes("Shared snapshot content");
    let other_bytes = build_docx_bytes("Second snapshot content");
    let third_bytes = build_docx_bytes("Third snapshot content");
    let fourth_bytes = build_docx_bytes("Fourth snapshot content");

    // Record an auto-save and then save a Named Version with the exact same bytes (shared blob).
    let auto_shared = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: Some("Shared.docx"),
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_000,
            docx_bytes: &shared_bytes,
        })
        .expect("record auto-save");
    let named_shared = store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: Some("Shared.docx"),
            author: "Alice",
            label: Some("Initial Tag"),
            created_epoch_secs: 1_700_000_010,
            docx_bytes: &shared_bytes,
        })
        .expect("save named version sharing blob");
    assert_eq!(
        auto_shared.entry.sha256_hex(),
        named_shared.entry.sha256_hex()
    );
    assert_eq!(list_blob_files(root.path(), &doc_key).len(), 1);

    // Rename the Named Version and verify metadata updates in-place.
    let renamed = store
        .rename_version(&doc_key, named_shared.entry.version_id(), "Final Tag")
        .expect("rename version");
    assert_eq!(renamed.label(), Some("Final Tag"));
    assert!(renamed.is_pinned());
    assert_eq!(renamed.kind(), VersionKind::Named);

    // Pin the auto-save entry, push 2 more auto-saves (max_versions_per_doc = 2): pinned auto-save survives!
    let pinned_auto = store
        .set_pinned(&doc_key, auto_shared.entry.version_id(), true)
        .expect("pin auto-save");
    assert!(pinned_auto.is_pinned());

    let s2 = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_020,
            docx_bytes: &other_bytes,
        })
        .expect("save s2");
    let s3 = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_030,
            docx_bytes: &third_bytes,
        })
        .expect("save s3");
    let _s4 = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 1_700_000_040,
            docx_bytes: &fourth_bytes,
        })
        .expect("save s4");

    // s2 (oldest unpinned) was evicted, while pinned auto_shared survived.
    assert!(matches!(
        store.load_version_bytes(&doc_key, s2.entry.version_id()),
        Err(VersioningError::VersionNotFound(_))
    ));
    assert_eq!(
        store
            .load_version_bytes(&doc_key, auto_shared.entry.version_id())
            .expect("pinned auto_shared survives"),
        shared_bytes
    );

    // Delete auto_shared while named_shared still shares the blob -> blob MUST remain on disk!
    store
        .delete_version(&doc_key, auto_shared.entry.version_id())
        .expect("delete one sharing entry");
    let shared_blob_name = format!("{}.docx", sha256_hex(&shared_bytes));
    assert!(list_blob_files(root.path(), &doc_key).contains(&shared_blob_name));
    assert_eq!(
        store
            .load_version_bytes(&doc_key, named_shared.entry.version_id())
            .expect("other sharing entry still loads"),
        shared_bytes
    );

    // Delete named_shared (last reference to shared_bytes) -> blob MUST now be garbage-collected!
    store
        .delete_version(&doc_key, named_shared.entry.version_id())
        .expect("delete final sharing entry");
    assert!(!list_blob_files(root.path(), &doc_key).contains(&shared_blob_name));

    // Unpinning & deleting unknown version returns VersionNotFound.
    let unpinned_s3 = store
        .set_pinned(&doc_key, s3.entry.version_id(), false)
        .expect("unpin s3");
    assert!(!unpinned_s3.is_pinned());
    assert!(matches!(
        store.delete_version(&doc_key, "missing_id"),
        Err(VersioningError::VersionNotFound(_))
    ));
}

#[test]
fn quota_skips_locked_documents_and_unknown_doc_reads_create_no_files() {
    let root = TempDirGuard::new("locked-quota-and-readonly");
    let versions_root = root.path().join("versions");
    let unknown_doc = VersionDocKey::from_stable_id("unknown-doc").expect("unknown key");
    let doc_locked = VersionDocKey::from_stable_id("locked-other").expect("locked key");
    let doc_unlocked = VersionDocKey::from_stable_id("unlocked-other").expect("unlocked key");
    let doc_writer = VersionDocKey::from_stable_id("writer-doc").expect("writer key");

    let b1 = build_docx_bytes("Doc 1 payload");
    let b2 = build_docx_bytes("Doc 2 payload");
    let b3 = build_docx_bytes("Doc 3 payload");
    let max_single = [b1.len(), b2.len(), b3.len()].into_iter().max().unwrap() as u64;

    let store = VersionStore::new(VersionStoreConfig {
        versions_root: versions_root.clone(),
        max_blob_bytes: max_single + 256,
        max_versions_per_doc: 8,
        max_total_bytes: max_single * 2 + 64,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create store");

    // Reading an unknown document must return empty/NotFound and leave zero files on disk.
    assert!(
        store
            .list_versions(&unknown_doc)
            .expect("list unknown")
            .is_empty()
    );
    assert!(matches!(
        store.load_version_bytes(&unknown_doc, "v1"),
        Err(VersioningError::VersionNotFound(_))
    ));
    assert!(!versions_root.exists());

    let locked_saved = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_locked,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 50,
            docx_bytes: &b1,
        })
        .expect("save doc_locked");
    let unlocked_saved = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_unlocked,
            source_display_name: None,
            author: "Bob",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &b2,
        })
        .expect("save doc_unlocked");

    // Hold an external lock on doc_locked even though it is oldest (t=50):
    // saving doc_writer must skip doc_locked without blocking and evict doc_unlocked (t=100).
    let held = VersionLock::try_acquire(&versions_root, &doc_locked).expect("hold doc_locked");
    let writer_saved = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_writer,
            source_display_name: None,
            author: "Carol",
            label: None,
            created_epoch_secs: 200,
            docx_bytes: &b3,
        })
        .expect("evict unlocked while skipping locked");
    assert_eq!(writer_saved.pruned_versions, 1);
    assert!(
        store
            .list_versions(&doc_unlocked)
            .expect("list unlocked")
            .is_empty()
    );
    drop(held);

    assert_eq!(
        store
            .load_version_bytes(&doc_locked, locked_saved.entry.version_id())
            .expect("locked doc untouched"),
        b1
    );
    assert!(matches!(
        store.load_version_bytes(&doc_unlocked, unlocked_saved.entry.version_id()),
        Err(VersioningError::VersionNotFound(_))
    ));
}

#[test]
fn restore_into_current_fails_without_creating_safety_snapshot_on_invalid_target_or_input() {
    let root = TempDirGuard::new("restore-atomic-fail");
    let doc_key = VersionDocKey::from_stable_id("restore-fail-doc").expect("doc key");
    let store = VersionStore::new(VersionStoreConfig::with_versions_root(root.path()))
        .expect("create store");

    let v1_bytes = build_docx_bytes("Baseline valid version");
    let v1 = store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: None,
            author: "Alice",
            label: Some("v1"),
            created_epoch_secs: 100,
            docx_bytes: &v1_bytes,
        })
        .expect("save v1");

    // Missing target version_id must fail without adding a PreRestore snapshot.
    assert!(matches!(
        store.restore_into_current(
            &doc_key,
            "nonexistent",
            &SnapshotInput {
                doc_key: &doc_key,
                source_display_name: None,
                author: "Bob",
                label: None,
                created_epoch_secs: 200,
                docx_bytes: &v1_bytes,
            }
        ),
        Err(VersioningError::VersionNotFound(_))
    ));
    assert_eq!(store.list_versions(&doc_key).expect("list").len(), 1);

    // Invalid current_input must fail without mutating history.
    assert!(matches!(
        store.restore_into_current(
            &doc_key,
            v1.entry.version_id(),
            &SnapshotInput {
                doc_key: &doc_key,
                source_display_name: None,
                author: "Bob",
                label: None,
                created_epoch_secs: 200,
                docx_bytes: b"corrupt-current-bytes",
            }
        ),
        Err(VersioningError::Store(_))
    ));
    assert_eq!(store.list_versions(&doc_key).expect("list").len(), 1);

    // Tampered target blob must fail with CorruptBlob without adding PreRestore snapshot.
    let blob_path = root
        .path()
        .join(doc_key.as_str())
        .join("blobs")
        .join(format!("{}.docx", v1.entry.sha256_hex()));
    let mut tampered = fs::read(&blob_path).expect("read blob");
    tampered[0] ^= 0x55;
    fs::write(&blob_path, &tampered).expect("tamper blob");

    assert!(matches!(
        store.restore_into_current(
            &doc_key,
            v1.entry.version_id(),
            &SnapshotInput {
                doc_key: &doc_key,
                source_display_name: None,
                author: "Bob",
                label: None,
                created_epoch_secs: 200,
                docx_bytes: &v1_bytes,
            }
        ),
        Err(VersioningError::CorruptBlob(_))
    ));
    assert_eq!(store.list_versions(&doc_key).expect("list").len(), 1);
}

#[cfg(windows)]
#[test]
fn version_store_rejects_windows_ntfs_junction_doc_and_blobs_dirs() {
    use std::process::Command;

    let root = TempDirGuard::new("win-junction-store");
    let versions_root = root.path().join("versions");
    let outside = root.path().join("outside");
    fs::create_dir_all(&versions_root).expect("create versions root");
    fs::create_dir_all(&outside).expect("create outside dir");

    let doc_key = VersionDocKey::from_stable_id("junction-doc").expect("doc key");
    let junc_doc_dir = versions_root.join(doc_key.as_str());
    let status = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junc_doc_dir)
        .arg(&outside)
        .status()
        .expect("run mklink /J");
    assert!(status.success(), "mklink /J must succeed");

    let store = VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root))
        .expect("create store");
    let bytes = build_docx_bytes("Junction test");

    assert!(matches!(
        store.list_versions(&doc_key),
        Err(VersioningError::PathUnsafe(_))
    ));
    assert!(matches!(
        store.record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &bytes,
        }),
        Err(VersioningError::PathUnsafe(_))
    ));
    let _ = fs::remove_dir(&junc_doc_dir);

    // Also verify `<doc_key>/blobs` replaced with an NTFS junction fails closed on both load and write.
    let doc_key_blobs = VersionDocKey::from_stable_id("junction-blobs-doc").expect("doc key 2");
    let saved = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key_blobs,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &bytes,
        })
        .expect("save baseline");
    let blobs_dir = versions_root.join(doc_key_blobs.as_str()).join("blobs");
    fs::remove_dir_all(&blobs_dir).expect("remove real blobs dir");
    let blobs_status = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&blobs_dir)
        .arg(&outside)
        .status()
        .expect("run mklink /J on blobs");
    assert!(blobs_status.success(), "mklink /J on blobs must succeed");

    let bytes_two = build_docx_bytes("Junction blobs write");
    assert!(matches!(
        store.load_version_bytes(&doc_key_blobs, saved.entry.version_id()),
        Err(VersioningError::PathUnsafe(_))
    ));
    assert!(matches!(
        store.record_auto_save(&SnapshotInput {
            doc_key: &doc_key_blobs,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 200,
            docx_bytes: &bytes_two,
        }),
        Err(VersioningError::PathUnsafe(_))
    ));
    let _ = fs::remove_dir(&blobs_dir);
}

#[cfg(unix)]
#[test]
fn version_store_rejects_unix_symlinks() {
    use std::os::unix::fs::symlink;

    let root = TempDirGuard::new("unix-symlink-store");
    let versions_root = root.path().join("versions");
    let outside = root.path().join("outside");
    fs::create_dir_all(&versions_root).expect("versions root");
    fs::create_dir_all(&outside).expect("outside dir");
    let store = VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root))
        .expect("create store");
    let bytes = build_docx_bytes("Unix symlink baseline");
    let bytes2 = build_docx_bytes("Unix symlink second");

    // 1. Symlinked doc_dir.
    let doc_sym = VersionDocKey::from_stable_id("unix-sym-doc").expect("doc sym");
    symlink(&outside, versions_root.join(doc_sym.as_str())).expect("symlink doc_dir");
    assert!(matches!(
        store.list_versions(&doc_sym),
        Err(VersioningError::PathUnsafe(_))
    ));
    assert!(matches!(
        store.record_auto_save(&SnapshotInput {
            doc_key: &doc_sym,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &bytes,
        }),
        Err(VersioningError::PathUnsafe(_))
    ));
    fs::remove_file(versions_root.join(doc_sym.as_str())).expect("remove doc symlink");

    // 2. Symlinked blobs dir, manifest.json, and blob file on a real doc_dir.
    let doc_real = VersionDocKey::from_stable_id("unix-real-doc").expect("doc real");
    let saved = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_real,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &bytes,
        })
        .expect("save baseline");
    let doc_dir = versions_root.join(doc_real.as_str());
    let blobs_dir = doc_dir.join("blobs");
    let blob_name = format!("{}.docx", saved.entry.sha256_hex());
    let outside_blob = outside.join(&blob_name);
    fs::write(&outside_blob, &bytes).expect("outside blob");
    fs::remove_file(blobs_dir.join(&blob_name)).expect("remove real blob");
    symlink(&outside_blob, blobs_dir.join(&blob_name)).expect("symlink blob file");
    assert!(matches!(
        store.load_version_bytes(&doc_real, saved.entry.version_id()),
        Err(VersioningError::PathUnsafe(_))
    ));

    fs::remove_dir_all(&blobs_dir).expect("remove blobs dir");
    symlink(&outside, &blobs_dir).expect("symlink blobs dir");
    assert!(matches!(
        store.load_version_bytes(&doc_real, saved.entry.version_id()),
        Err(VersioningError::PathUnsafe(_))
    ));
    assert!(matches!(
        store.record_auto_save(&SnapshotInput {
            doc_key: &doc_real,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 200,
            docx_bytes: &bytes2,
        }),
        Err(VersioningError::PathUnsafe(_))
    ));

    let manifest_path = doc_dir.join(MANIFEST_FILE_NAME);
    let outside_manifest = outside.join(MANIFEST_FILE_NAME);
    fs::copy(&manifest_path, &outside_manifest).expect("copy manifest");
    fs::remove_file(&manifest_path).expect("remove real manifest");
    symlink(&outside_manifest, &manifest_path).expect("symlink manifest");
    assert!(matches!(
        store.list_versions(&doc_real),
        Err(VersioningError::PathUnsafe(_))
    ));
}

#[test]
fn restore_into_current_at_capacity_and_with_identical_existing_blob() {
    let root = TempDirGuard::new("restore-capacity");
    let doc_key = VersionDocKey::from_stable_id("restore-cap-doc").expect("doc key");

    let v1_bytes = build_docx_bytes("Restore cap v1");
    let v2_bytes = build_docx_bytes("Restore cap v2");
    let v3_bytes = build_docx_bytes("Restore cap v3");
    let max_single = [v1_bytes.len(), v2_bytes.len(), v3_bytes.len()]
        .into_iter()
        .max()
        .unwrap() as u64;

    // 1. At exact max_total_bytes with all entries pinned, restoring with current_input
    // matching an existing blob SHA-256 succeeds without QuotaExceeded and shares the blob.
    let pinned_store = VersionStore::new(VersionStoreConfig {
        versions_root: root.path().join("pinned-identical"),
        max_blob_bytes: max_single + 256,
        max_versions_per_doc: 2,
        max_total_bytes: (v1_bytes.len() + v2_bytes.len()) as u64,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create pinned store");

    let p1 = pinned_store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: None,
            author: "Alice",
            label: Some("v1"),
            created_epoch_secs: 100,
            docx_bytes: &v1_bytes,
        })
        .expect("save p1");
    let p2 = pinned_store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: None,
            author: "Alice",
            label: Some("v2"),
            created_epoch_secs: 200,
            docx_bytes: &v2_bytes,
        })
        .expect("save p2");

    let shared_restore = pinned_store
        .restore_into_current(
            &doc_key,
            p1.entry.version_id(),
            &SnapshotInput {
                doc_key: &doc_key,
                source_display_name: None,
                author: "Bob",
                label: None,
                created_epoch_secs: 300,
                docx_bytes: &v2_bytes,
            },
        )
        .expect("restore_into_current sharing existing blob at quota cap");
    let safety = shared_restore
        .safety_snapshot
        .expect("must create PreRestore snapshot");
    assert_eq!(safety.kind(), VersionKind::PreRestore);
    assert_eq!(safety.sha256_hex(), p2.entry.sha256_hex());
    assert_eq!(shared_restore.restored_bytes, v1_bytes);

    pinned_store
        .delete_version(&doc_key, p2.entry.version_id())
        .expect("delete p2 while PreRestore shares blob");
    assert_eq!(
        pinned_store
            .load_version_bytes(&doc_key, safety.version_id())
            .expect("PreRestore keeps shared blob alive"),
        v2_bytes
    );

    // 2. At max_versions_per_doc & max_total_bytes unpinned capacity, restore_into_current
    // evicts oldest unpinned version and preserves the new PreRestore safety snapshot.
    let unpinned_store = VersionStore::new(VersionStoreConfig {
        versions_root: root.path().join("unpinned-cap"),
        max_blob_bytes: max_single + 256,
        max_versions_per_doc: 2,
        max_total_bytes: max_single * 2 + 64,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create unpinned store");

    let u1 = unpinned_store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &v1_bytes,
        })
        .expect("save u1");
    let u2 = unpinned_store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_key,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 200,
            docx_bytes: &v2_bytes,
        })
        .expect("save u2");

    let cap_restore = unpinned_store
        .restore_into_current(
            &doc_key,
            u1.entry.version_id(),
            &SnapshotInput {
                doc_key: &doc_key,
                source_display_name: None,
                author: "Bob",
                label: None,
                created_epoch_secs: 300,
                docx_bytes: &v3_bytes,
            },
        )
        .expect("restore_into_current at capacity");
    let cap_safety = cap_restore.safety_snapshot.expect("safety snapshot");
    assert_eq!(cap_restore.restored_bytes, v1_bytes);
    assert_eq!(
        unpinned_store.list_versions(&doc_key).expect("list").len(),
        2
    );
    assert!(matches!(
        unpinned_store.load_version_bytes(&doc_key, u1.entry.version_id()),
        Err(VersioningError::VersionNotFound(_))
    ));
    assert_eq!(
        unpinned_store
            .load_version_bytes(&doc_key, u2.entry.version_id())
            .expect("u2 retained"),
        v2_bytes
    );
    assert_eq!(
        unpinned_store
            .load_version_bytes(&doc_key, cap_safety.version_id())
            .expect("safety snapshot retained"),
        v3_bytes
    );
}

#[test]
fn failed_cross_doc_quota_eviction_leaves_other_docs_untouched() {
    let root = TempDirGuard::new("failed-cross-doc");
    let doc_a = VersionDocKey::from_stable_id("fail-doc-a").expect("doc A");
    let doc_b = VersionDocKey::from_stable_id("fail-doc-b").expect("doc B");
    let doc_c = VersionDocKey::from_stable_id("fail-doc-c").expect("doc C");

    let a_bytes = build_docx_bytes("Small A");
    let b_bytes = build_docx_bytes("Small B");
    let mut state: u32 = 0x1234_5678;
    let mut varied = String::with_capacity(1024);
    for _ in 0..1024 {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let ch = b'A' + ((state >> 24) % 26) as u8;
        varied.push(ch as char);
    }
    let big_c_bytes = build_docx_bytes(&varied);
    let small_max = a_bytes.len().max(b_bytes.len()) as u64;
    assert!(big_c_bytes.len() as u64 > small_max + 200);

    // 1. QuotaExceeded after simulated eviction of unpinned doc_a (while doc_b is pinned)
    // must leave doc_a completely untouched (zero half-evicted entries or deleted blobs).
    let quota_root = root.path().join("quota-pinned-fail");
    let store = VersionStore::new(VersionStoreConfig {
        versions_root: quota_root.clone(),
        max_blob_bytes: big_c_bytes.len() as u64 + 256,
        max_versions_per_doc: 8,
        max_total_bytes: small_max * 2 + 64,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create store");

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
    let saved_b = store
        .save_named_version(&SnapshotInput {
            doc_key: &doc_b,
            source_display_name: None,
            author: "Bob",
            label: Some("Pinned B"),
            created_epoch_secs: 200,
            docx_bytes: &b_bytes,
        })
        .expect("save pinned doc B");

    let err = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_c,
            source_display_name: None,
            author: "Carol",
            label: None,
            created_epoch_secs: 300,
            docx_bytes: &big_c_bytes,
        })
        .expect_err("must fail with QuotaExceeded");
    assert!(matches!(err, VersioningError::QuotaExceeded(_)));
    assert_eq!(store.list_versions(&doc_a).expect("list A").len(), 1);
    assert_eq!(
        store
            .load_version_bytes(&doc_a, saved_a.entry.version_id())
            .expect("doc A intact"),
        a_bytes
    );
    assert_eq!(
        store
            .load_version_bytes(&doc_b, saved_b.entry.version_id())
            .expect("doc B intact"),
        b_bytes
    );
    assert!(store.list_versions(&doc_c).expect("list C").is_empty());

    // 2. When doc_b is externally locked, doc_c needing both doc_a and doc_b evicted fails
    // with QuotaExceeded and leaves doc_a untouched.
    let locked_root = root.path().join("locked-target-fail");
    let locked_store = VersionStore::new(VersionStoreConfig {
        versions_root: locked_root.clone(),
        max_blob_bytes: big_c_bytes.len() as u64 + 256,
        max_versions_per_doc: 8,
        max_total_bytes: small_max * 2 + 64,
        resource_limits: ResourceLimits::DEFAULT,
    })
    .expect("create locked store");

    let la = locked_store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_a,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &a_bytes,
        })
        .expect("save doc A");
    let lb = locked_store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_b,
            source_display_name: None,
            author: "Bob",
            label: None,
            created_epoch_secs: 200,
            docx_bytes: &b_bytes,
        })
        .expect("save doc B");

    let held_b = VersionLock::try_acquire(&locked_root, &doc_b).expect("hold doc B");
    let lock_quota_err = locked_store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_c,
            source_display_name: None,
            author: "Carol",
            label: None,
            created_epoch_secs: 300,
            docx_bytes: &big_c_bytes,
        })
        .expect_err("must fail with QuotaExceeded when doc B locked");
    assert!(matches!(lock_quota_err, VersioningError::QuotaExceeded(_)));
    drop(held_b);

    assert_eq!(
        locked_store
            .load_version_bytes(&doc_a, la.entry.version_id())
            .expect("doc A untouched"),
        a_bytes
    );
    assert_eq!(
        locked_store
            .load_version_bytes(&doc_b, lb.entry.version_id())
            .expect("doc B untouched"),
        b_bytes
    );
}

#[cfg(any(windows, unix))]
#[test]
fn cross_doc_quota_scan_fails_closed_on_symlinked_other_doc_dir() {
    let root = TempDirGuard::new("symlink-other-doc-scan");
    let versions_root = root.path().join("versions");
    let outside = root.path().join("outside");
    fs::create_dir_all(&versions_root).expect("versions root");
    fs::create_dir_all(&outside).expect("outside dir");

    let doc_writer = VersionDocKey::from_stable_id("writer-scan-doc").expect("writer key");
    let other_symlink_key = VersionDocKey::from_stable_id("hostile-other-doc").expect("other key");
    let hostile_path = versions_root.join(other_symlink_key.as_str());

    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&hostile_path)
            .arg(&outside)
            .status()
            .expect("run mklink /J");
        assert!(status.success(), "mklink /J must succeed");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, &hostile_path).expect("create symlink");
    }

    let store = VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root))
        .expect("create store");
    let bytes = build_docx_bytes("Writer payload");
    let err = store
        .record_auto_save(&SnapshotInput {
            doc_key: &doc_writer,
            source_display_name: None,
            author: "Alice",
            label: None,
            created_epoch_secs: 100,
            docx_bytes: &bytes,
        })
        .expect_err("symlinked other doc dir must fail closed");
    assert!(matches!(err, VersioningError::PathUnsafe(_)));

    let _ = fs::remove_dir(&hostile_path);
    let _ = fs::remove_file(&hostile_path);
}
