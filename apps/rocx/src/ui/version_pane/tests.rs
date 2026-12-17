use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_commands::{CommandRequest, EditorSession, PathSandbox, SessionConfig};
use rocx_contracts::{AuthorIdentity, CommandId, ResourceLimits};
use rocx_store::{OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, XmlNamespace};
use rocx_versioning::{VersionKind, VersionStore, VersionStoreConfig};
use serde_json::json;

use super::{
    VersionHistoryPaneItem, VersionHistoryPaneModel, all_version_and_compare_i18n_keys,
    format_compact_byte_size, format_utc_timestamp, pinned_badge_element_id,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("rocx-vp-{prefix}-{}-{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn cmd(name: &str, params: serde_json::Value) -> CommandRequest {
    CommandRequest::new(CommandId::new(name).expect("valid command"), params)
}

fn with_protection(session: &EditorSession, edit_mode: &str) -> EditorSession {
    let mut pkg = session.package().clone();
    rocx_store::ensure_settings_part(&mut pkg).expect("settings part");
    let prot = OoxmlElement {
        id: rocx_contracts::NodeId(0),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("documentProtection"),
        meta: None,
        attributes: Box::new([
            OoxmlAttribute::new(
                XmlNamespace::Wml,
                Arc::from("edit"),
                Some(Arc::from("w")),
                edit_mode,
            ),
            OoxmlAttribute::new(
                XmlNamespace::Wml,
                Arc::from("enforcement"),
                Some(Arc::from("w")),
                "1",
            ),
        ]),
        children: Box::new([]),
    };
    rocx_store::upsert_settings_element(&mut pkg, "documentProtection", Some(prot))
        .expect("upsert protection");
    let bytes = pkg.to_bytes().expect("serialize");
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
    EditorSession::from_package(
        reloaded,
        session.lifecycle().source_path.clone(),
        SessionConfig {
            version_store: session.version_store().cloned(),
            author: session.author().clone(),
            ..SessionConfig::default()
        },
    )
    .expect("protected session")
}

fn body_plain_text(session: &EditorSession) -> String {
    let mut out = String::new();
    for &pid in session.store().body().index().paragraphs() {
        if let Some(el) = rocx_store::ops::find_element_in_part(session.package().main_part(), pid)
        {
            out.push_str(&session.project_paragraph_text(el));
        }
    }
    out
}

#[test]
fn version_history_pane_model_and_actions_cover_lifecycle_and_reversible_restore() {
    assert!(!all_version_and_compare_i18n_keys().is_empty());
    assert_eq!(format_utc_timestamp(0), "1970-01-01 00:00 UTC");
    assert_eq!(format_utc_timestamp(1_795_348_800), "2026-11-22 12:00 UTC");
    assert_eq!(format_compact_byte_size(512), "512 B");
    assert_eq!(format_compact_byte_size(1_536), "1.5 KiB");
    assert_eq!(format_compact_byte_size(2 * 1024 * 1024), "2.0 MiB");

    assert_no_store_pane_model();

    let tmp = TempDirGuard::new("lifecycle");
    let doc_dir = tmp.path().join("docs");
    fs::create_dir_all(&doc_dir).expect("docs dir");
    let vstore = Arc::new(
        VersionStore::new(VersionStoreConfig::with_versions_root(
            tmp.path().join("versions"),
        ))
        .expect("vstore"),
    );
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![doc_dir.clone()], vec![doc_dir.clone()]),
        version_store: Some(Arc::clone(&vstore)),
        author: AuthorIdentity::new("Alice", None).expect("author"),
        ..SessionConfig::default()
    })
    .expect("session");

    let named_id = assert_save_rename_pin_and_compare(&mut session, &doc_dir);
    assert_restore_delete_and_protection(&mut session, &named_id);
}

fn assert_no_store_pane_model() {
    let no_store_session =
        EditorSession::new_blank(SessionConfig::default()).expect("no-store session");
    let no_store_model = VersionHistoryPaneModel::from_session(&no_store_session);
    assert!(!no_store_model.has_version_store);
    assert!(!no_store_model.can_save_named);
    assert!(no_store_model.items.is_empty());
    assert!(no_store_model.disabled_reason.is_some());
}

fn assert_save_rename_pin_and_compare(session: &mut EditorSession, doc_dir: &Path) -> String {
    let active_path = doc_dir.join("active.docx");
    session
        .execute_command(cmd("edit.insertText", json!({ "text": "Version one" })))
        .expect("insert v1");
    session
        .execute_command(cmd(
            "file.saveAs",
            json!({ "path": active_path.to_string_lossy() }),
        ))
        .expect("saveAs auto-save");

    let named_out = session
        .execute_command(cmd("version.saveNamed", json!({ "label": "Milestone 1" })))
        .expect("saveNamed");
    let named_id = named_out.data["version"]["versionId"]
        .as_str()
        .expect("versionId")
        .to_owned();

    session
        .execute_command(cmd("edit.insertText", json!({ "text": " latest" })))
        .expect("insert latest");

    let model = VersionHistoryPaneModel::from_session(session);
    assert!(model.has_version_store);
    assert!(model.can_save_named);
    assert!(model.can_restore_into_current);
    assert_eq!(model.items.len(), 2);
    let named_item = model
        .items
        .iter()
        .find(|i| i.version_id == named_id)
        .expect("named item present");
    assert_eq!(named_item.kind, VersionKind::Named);
    assert_eq!(named_item.kind_label_key, "versionHistory.namedVersion");
    assert!(named_item.pinned);
    assert!(named_item.formatted_utc.ends_with(" UTC"));
    assert!(!named_item.formatted_size.is_empty());

    session
        .execute_command(cmd(
            "version.rename",
            json!({ "versionId": named_id, "label": "Renamed 1" }),
        ))
        .expect("rename");
    session
        .execute_command(cmd(
            "version.setPinned",
            json!({ "versionId": named_id, "pinned": false }),
        ))
        .expect("unpin");
    let after_rename = VersionHistoryPaneModel::from_session(session);
    let renamed_item = after_rename
        .items
        .iter()
        .find(|i| i.version_id == named_id)
        .expect("renamed item");
    assert_eq!(renamed_item.label.as_deref(), Some("Renamed 1"));
    assert!(!renamed_item.pinned);

    session
        .execute_command(cmd(
            "version.compareWithCurrent",
            json!({ "versionId": named_id }),
        ))
        .expect("compareWithCurrent");
    assert!(session.take_pending_compare_package().is_some());
    named_id
}

fn assert_restore_delete_and_protection(session: &mut EditorSession, named_id: &str) {
    session
        .execute_command(cmd(
            "version.restoreAsCopy",
            json!({ "versionId": named_id }),
        ))
        .expect("restoreAsCopy");
    assert!(session.take_pending_compare_package().is_some());
    assert_eq!(body_plain_text(session), "Version one latest");

    let restored = session
        .execute_command(cmd(
            "version.restoreIntoCurrent",
            json!({ "versionId": named_id }),
        ))
        .expect("restoreIntoCurrent");
    let safety_id = restored.data["safetySnapshot"]["versionId"]
        .as_str()
        .expect("safety id")
        .to_owned();
    assert_eq!(restored.data["safetySnapshot"]["kind"], "preRestore");
    assert_eq!(body_plain_text(session), "Version one");

    let after_restore = VersionHistoryPaneModel::from_session(session);
    assert_eq!(after_restore.items.len(), 3);
    let safety_item = after_restore
        .items
        .iter()
        .find(|i| i.version_id == safety_id)
        .expect("safety item");
    assert_eq!(safety_item.kind, VersionKind::PreRestore);
    assert_eq!(safety_item.kind_label_key, "versionHistory.preRestore");

    session
        .execute_command(cmd(
            "version.restoreIntoCurrent",
            json!({ "versionId": safety_id }),
        ))
        .expect("restore safety back");
    assert_eq!(body_plain_text(session), "Version one latest");

    session
        .execute_command(cmd("version.delete", json!({ "versionId": named_id })))
        .expect("delete renamed");
    let after_delete = VersionHistoryPaneModel::from_session(session);
    assert!(!after_delete.items.iter().any(|i| i.version_id == named_id));

    let read_only = with_protection(session, "readOnly");
    let ro_model = VersionHistoryPaneModel::from_session(&read_only);
    assert!(!ro_model.can_restore_into_current);
    assert!(ro_model.disabled_reason.is_some());

    let tracked_only = with_protection(session, "trackedChanges");
    let tc_model = VersionHistoryPaneModel::from_session(&tracked_only);
    assert!(!tc_model.can_restore_into_current);
    assert!(tc_model.disabled_reason.is_some());
}

#[test]
fn pinned_badge_element_ids_are_distinct_within_same_second() {
    let same_epoch = 1_795_348_800_i64;
    let item_a = VersionHistoryPaneItem {
        version_id: "v1".to_owned(),
        label: Some("First".to_owned()),
        kind: VersionKind::Named,
        kind_label_key: "versionHistory.namedVersion",
        author: "Alice".to_owned(),
        created_epoch_secs: same_epoch,
        formatted_utc: format_utc_timestamp(same_epoch),
        byte_len: 1024,
        formatted_size: format_compact_byte_size(1024),
        pinned: true,
    };
    let item_b = VersionHistoryPaneItem {
        version_id: "v2".to_owned(),
        label: Some("Second".to_owned()),
        created_epoch_secs: same_epoch,
        ..item_a.clone()
    };
    assert_eq!(item_a.created_epoch_secs, item_b.created_epoch_secs);
    assert!(item_a.pinned && item_b.pinned);

    let id_a = pinned_badge_element_id(0);
    let id_b = pinned_badge_element_id(1);
    assert_ne!(id_a, id_b);
}

#[test]
fn timestamp_and_compact_size_formatting_cover_boundaries() {
    assert_eq!(format_utc_timestamp(0), "1970-01-01 00:00 UTC");
    assert_eq!(format_utc_timestamp(-86_400), "1969-12-31 00:00 UTC");
    assert_eq!(format_utc_timestamp(1_582_934_400), "2020-02-29 00:00 UTC");

    assert_eq!(format_compact_byte_size(0), "0 B");
    assert_eq!(format_compact_byte_size(1023), "1023 B");
    assert_eq!(format_compact_byte_size(1024), "1.0 KiB");
    assert_eq!(format_compact_byte_size(1024 * 1024), "1.0 MiB");
}
