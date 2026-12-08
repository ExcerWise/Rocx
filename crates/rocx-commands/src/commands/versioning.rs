//! Local profile-directory version history (`version.*`) commands.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_review::{ReviewError, compare_packages};
use rocx_store::{DocumentProtectionEdit, StoreRejection, read_document_protection};
use rocx_versioning::{
    SnapshotInput, VersionEntry, VersionKind, VersionStore, VersioningError,
    validate_source_display_name, validate_version_id, validate_version_label,
};
use serde_json::{Value, json};

use super::review::{compare_stats_json, parse_compare_options};
use super::{
    CanExecuteState, RegisteredCommand, enabled_state, localized_disabled, obj_or_empty, opt_bool,
    opt_str, register_cmd, reject_unknown_keys, req_bool, req_str, resolve_write_str,
};
use crate::error::CommandError;
use crate::session::EditorSession;

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "version.list",
        false,
        false,
        can_version_store_cmd,
        exec_version_list,
    );
    register_cmd(
        entries,
        "version.saveNamed",
        false,
        false,
        can_version_store_cmd,
        exec_save_named,
    );
    register_cmd(
        entries,
        "version.rename",
        false,
        false,
        can_version_store_cmd,
        exec_rename_version,
    );
    register_cmd(
        entries,
        "version.setPinned",
        false,
        false,
        can_version_store_cmd,
        exec_set_pinned,
    );
    register_cmd(
        entries,
        "version.delete",
        false,
        false,
        can_version_store_cmd,
        exec_delete_version,
    );
    register_cmd(
        entries,
        "version.compareWithCurrent",
        false,
        false,
        can_version_store_cmd,
        exec_compare_with_current,
    );
    register_cmd(
        entries,
        "version.restoreAsCopy",
        false,
        false,
        can_version_store_cmd,
        exec_restore_as_copy,
    );
    register_cmd(
        entries,
        "version.restoreIntoCurrent",
        true,
        false,
        can_restore_into_current,
        exec_restore_into_current,
    );
    register_cmd(
        entries,
        "version.togglePane",
        false,
        false,
        can_version_pane,
        exec_toggle_version_pane,
    );
}

fn can_version_pane(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.version_history_pane_open())
}

fn can_version_store_cmd(session: &EditorSession) -> CanExecuteState {
    if session.version_store().is_none() {
        localized_disabled(session, "disabledReason.noVersionHistory")
    } else {
        enabled_state(false)
    }
}

fn can_restore_into_current(session: &EditorSession) -> CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::TrackedChanges => {
                return localized_disabled(session, "disabledReason.trackedOnly");
            }
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::Forms => {
                return localized_disabled(session, "disabledReason.viewing");
            }
            DocumentProtectionEdit::None => {}
        }
    }
    can_version_store_cmd(session)
}

fn require_version_store(session: &EditorSession) -> Result<Arc<VersionStore>, CommandError> {
    session.version_store().cloned().ok_or_else(|| {
        CommandError::Versioning(VersioningError::VersionNotFound(
            "version store is not configured".to_owned(),
        ))
    })
}

fn current_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn exec_version_list(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let store = require_version_store(session)?;
    let doc_key = session.version_doc_key()?;
    let entries = store.list_versions(&doc_key)?;
    let versions: Vec<Value> = entries.iter().map(version_entry_json).collect();
    Ok((
        false,
        json!({
            "docKey": doc_key.as_str(),
            "versions": versions,
        }),
    ))
}

fn exec_save_named(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["label"])?;
    let label = req_str(map, "label")?;
    validate_version_label(label)?;

    let store = require_version_store(session)?;
    let doc_key = session.version_doc_key()?;
    let docx_bytes = session.package().to_bytes()?;
    let source_display_name = session
        .lifecycle()
        .display_name
        .as_deref()
        .filter(|name| validate_source_display_name(name).is_ok());
    let input = SnapshotInput {
        doc_key: &doc_key,
        source_display_name,
        author: session.author().name.as_str(),
        label: Some(label),
        created_epoch_secs: current_epoch_secs(),
        docx_bytes: &docx_bytes,
    };
    let outcome = store.save_named_version(&input)?;
    Ok((
        true,
        json!({
            "docKey": doc_key.as_str(),
            "version": version_entry_json(&outcome.entry),
            "prunedVersions": outcome.pruned_versions,
        }),
    ))
}

fn exec_rename_version(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["versionId", "label"])?;
    let version_id = req_str(map, "versionId")?;
    let label = req_str(map, "label")?;
    validate_version_id(version_id)?;
    validate_version_label(label)?;

    let store = require_version_store(session)?;
    let doc_key = session.version_doc_key()?;
    let entry = store.rename_version(&doc_key, version_id, label)?;
    Ok((true, json!({ "version": version_entry_json(&entry) })))
}

fn exec_set_pinned(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["versionId", "pinned"])?;
    let version_id = req_str(map, "versionId")?;
    let pinned = req_bool(map, "pinned")?;
    validate_version_id(version_id)?;

    let store = require_version_store(session)?;
    let doc_key = session.version_doc_key()?;
    let entry = store.set_pinned(&doc_key, version_id, pinned)?;
    Ok((true, json!({ "version": version_entry_json(&entry) })))
}

fn exec_delete_version(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["versionId"])?;
    let version_id = req_str(map, "versionId")?;
    validate_version_id(version_id)?;

    let store = require_version_store(session)?;
    let doc_key = session.version_doc_key()?;
    store.delete_version(&doc_key, version_id)?;
    Ok((true, json!({ "versionId": version_id, "deleted": true })))
}

fn exec_compare_with_current(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "versionId",
            "author",
            "compareFormatting",
            "compareTables",
            "compareHeadersFooters",
            "compareNotes",
        ],
    )?;
    let version_id = req_str(map, "versionId")?;
    validate_version_id(version_id)?;
    let opts = parse_compare_options(session, map)?;

    let store = require_version_store(session)?;
    let doc_key = session.version_doc_key()?;
    let stored_pkg = store.load_version_package(&doc_key, version_id)?;
    let outcome = compare_packages(&stored_pkg, session.package(), &opts)?;
    session.set_pending_compare_package(Some(outcome.package));
    Ok((false, compare_stats_json(&outcome.stats, None)))
}

fn exec_restore_as_copy(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["versionId", "outputPath"])?;
    let version_id = req_str(map, "versionId")?;
    validate_version_id(version_id)?;
    let raw_out = opt_str(map, "outputPath")?;
    if let Some(out_str) = raw_out {
        let _ = resolve_write_str(session, out_str)?;
    }

    let store = require_version_store(session)?;
    let doc_key = session.version_doc_key()?;
    let restored = store.restore_as_copy(&doc_key, version_id)?;
    let written_path = if let Some(out_str) = raw_out {
        Some(super::io_ops::write_document_bytes(
            session.sandbox(),
            Path::new(out_str.trim()),
            &restored.restored_bytes,
        )?)
    } else {
        None
    };

    session.set_pending_compare_package(Some(restored.restored_package));
    Ok((
        false,
        json!({
            "versionId": version_id,
            "byteLen": restored.restored_bytes.len(),
            "outputPath": written_path.map(|p| p.to_string_lossy().into_owned()),
        }),
    ))
}

fn exec_restore_into_current(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["versionId"])?;
    let version_id = req_str(map, "versionId")?;
    validate_version_id(version_id)?;

    let prot = read_document_protection(session.package());
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::TrackedChanges => {
                return Err(CommandError::Review(ReviewError::ProtectedDocument(
                    DocumentProtectionEdit::TrackedChanges,
                )));
            }
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::Forms => {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
            DocumentProtectionEdit::None => {}
        }
    }

    let store = require_version_store(session)?;
    let doc_key = session.version_doc_key()?;
    let current_bytes = session.package().to_bytes()?;
    let source_display_name = session
        .lifecycle()
        .display_name
        .as_deref()
        .filter(|name| validate_source_display_name(name).is_ok());
    let current_input = SnapshotInput {
        doc_key: &doc_key,
        source_display_name,
        author: session.author().name.as_str(),
        label: None,
        created_epoch_secs: current_epoch_secs(),
        docx_bytes: &current_bytes,
    };
    let result = store.restore_into_current(&doc_key, version_id, &current_input)?;
    let safety_json = result.safety_snapshot.as_ref().map(version_entry_json);
    session.restore_version_package(result.restored_package)?;
    Ok((
        true,
        json!({
            "versionId": version_id,
            "safetySnapshot": safety_json,
        }),
    ))
}

fn exec_toggle_version_pane(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["open"])?;
    let prev = session.version_history_pane_open();
    let next = opt_bool(map, "open")?.unwrap_or(!prev);
    session.set_version_history_pane_open(next);
    Ok((prev != next, json!({ "open": next })))
}

const fn version_kind_str(kind: VersionKind) -> &'static str {
    match kind {
        VersionKind::AutoSave => "autoSave",
        VersionKind::Named => "named",
        VersionKind::PreRestore => "preRestore",
    }
}

fn version_entry_json(entry: &VersionEntry) -> Value {
    json!({
        "versionId": entry.version_id(),
        "sha256Hex": entry.sha256_hex(),
        "byteLen": entry.byte_len(),
        "kind": version_kind_str(entry.kind()),
        "pinned": entry.is_pinned(),
        "label": entry.label(),
        "author": entry.author(),
        "createdEpochSecs": entry.created_epoch_secs(),
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::{AuthorIdentity, CommandId, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, ops::find_element_in_part,
        project_final_paragraph_text, write_zip_deterministic,
    };
    use rocx_versioning::{VersionStore, VersionStoreConfig};
    use serde_json::{Value, json};

    use crate::commands::{CommandOutcome, CommandRequest};
    use crate::error::CommandError;
    use crate::sandbox::PathSandbox;
    use crate::session::{EditorSession, SessionConfig};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_ver_cmd_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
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

    fn cmd(id: &str) -> CommandId {
        CommandId::new(id).expect("valid CommandId")
    }

    fn exec(
        session: &mut EditorSession,
        id: &str,
        params: Value,
    ) -> Result<CommandOutcome, CommandError> {
        session.execute_command(CommandRequest::new(cmd(id), params))
    }

    fn build_pkg(body_text: &str, settings_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>{body_text}</w:t></w:r></w:p></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("parse pkg")
            .0
    }

    #[test]
    fn compare_and_version_commands_enforce_path_sandbox_and_round_trip() {
        let root = TempDirGuard::new("roundtrip");
        let read_dir = root.path().join("read");
        let write_dir = root.path().join("write");
        let outside_dir = root.path().join("outside");
        let versions_root = root.path().join("versions");
        fs::create_dir_all(&read_dir).unwrap();
        fs::create_dir_all(&write_dir).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();

        let vstore = Arc::new(
            VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root))
                .expect("version store"),
        );
        let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![write_dir.clone()]);
        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox,
            version_store: Some(Arc::clone(&vstore)),
            author: AuthorIdentity::new("Alice", Some("A")).expect("alice"),
            date_override: Some("2026-11-22T12:00:00Z".to_owned()),
            ..SessionConfig::default()
        })
        .expect("session");

        assert_compare_sandbox_gates(&mut session, &read_dir, &write_dir, &outside_dir);
        let v1_id = assert_version_save_rename_pin_and_compare(&mut session, &write_dir);
        assert_version_restore_and_delete(&mut session, &v1_id, &write_dir, &outside_dir);
        assert_version_protection_and_unconfigured(&vstore);
    }

    fn assert_compare_sandbox_gates(
        session: &mut EditorSession,
        read_dir: &Path,
        write_dir: &Path,
        outside_dir: &Path,
    ) {
        let orig_path = read_dir.join("orig.docx");
        let rev_path = read_dir.join("rev.docx");
        let outside_doc = outside_dir.join("outside.docx");
        fs::write(&orig_path, build_pkg("Alpha one", "").to_bytes().unwrap()).unwrap();
        fs::write(&rev_path, build_pkg("Alpha two", "").to_bytes().unwrap()).unwrap();
        fs::write(&outside_doc, build_pkg("Secret", "").to_bytes().unwrap()).unwrap();

        let outside_read = exec(
            session,
            "compare.documents",
            json!({
                "originalPath": outside_doc.to_string_lossy(),
                "revisedPath": rev_path.to_string_lossy(),
            }),
        )
        .expect_err("outside originalPath must fail");
        assert!(matches!(outside_read, CommandError::SandboxViolation(_)));

        let outside_write = exec(
            session,
            "compare.documents",
            json!({
                "originalPath": orig_path.to_string_lossy(),
                "revisedPath": rev_path.to_string_lossy(),
                "outputPath": outside_dir.join("escape.docx").to_string_lossy(),
            }),
        )
        .expect_err("outside outputPath must fail");
        assert!(matches!(outside_write, CommandError::SandboxViolation(_)));

        let diff_out = write_dir.join("diff.docx");
        let cmp_ok = exec(
            session,
            "compare.documents",
            json!({
                "originalPath": orig_path.to_string_lossy(),
                "revisedPath": rev_path.to_string_lossy(),
                "outputPath": diff_out.to_string_lossy(),
            }),
        )
        .expect("compare inside sandbox");
        assert_eq!(cmp_ok.data["modifiedParagraphs"], 1);
        assert!(diff_out.exists());
        assert!(session.take_pending_compare_package().is_some());
    }

    fn assert_version_save_rename_pin_and_compare(
        session: &mut EditorSession,
        write_dir: &Path,
    ) -> String {
        exec(
            session,
            "file.saveAs",
            json!({ "path": write_dir.join("active.docx").to_string_lossy() }),
        )
        .expect("bind active path");
        exec(session, "edit.insertText", json!({ "text": "Version one" })).expect("insert v1");

        let saved_v1 = exec(
            session,
            "version.saveNamed",
            json!({ "label": "Milestone 1" }),
        )
        .expect("saveNamed");
        let v1_id = saved_v1.data["version"]["versionId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(saved_v1.data["version"]["pinned"], true);

        let listed_1 = exec(session, "version.list", json!({})).expect("list 1");
        let list1_arr = listed_1.data["versions"].as_array().unwrap();
        assert_eq!(list1_arr.len(), 2);
        assert!(list1_arr.iter().any(|v| v["kind"] == "autoSave"));
        assert!(list1_arr.iter().any(|v| v["kind"] == "named"));

        let renamed = exec(
            session,
            "version.rename",
            json!({ "versionId": v1_id, "label": "Renamed 1" }),
        )
        .expect("rename");
        assert_eq!(renamed.data["version"]["label"], "Renamed 1");

        let unpinned = exec(
            session,
            "version.setPinned",
            json!({ "versionId": v1_id, "pinned": false }),
        )
        .expect("unpin");
        assert_eq!(unpinned.data["version"]["pinned"], false);

        exec(session, "edit.insertText", json!({ "text": " extra" })).expect("insert extra");
        let cmp_curr = exec(
            session,
            "version.compareWithCurrent",
            json!({ "versionId": v1_id }),
        )
        .expect("compareWithCurrent");
        assert_eq!(cmp_curr.data["modifiedParagraphs"], 1);
        assert!(session.take_pending_compare_package().is_some());
        v1_id
    }

    fn assert_version_restore_and_delete(
        session: &mut EditorSession,
        v1_id: &str,
        write_dir: &Path,
        outside_dir: &Path,
    ) {
        let escape_copy = exec(
            session,
            "version.restoreAsCopy",
            json!({
                "versionId": v1_id,
                "outputPath": outside_dir.join("copy_escape.docx").to_string_lossy(),
            }),
        )
        .expect_err("restoreAsCopy outside write_roots must fail");
        assert!(matches!(escape_copy, CommandError::SandboxViolation(_)));

        let copy_out = write_dir.join("restored_copy.docx");
        let copy_ok = exec(
            session,
            "version.restoreAsCopy",
            json!({
                "versionId": v1_id,
                "outputPath": copy_out.to_string_lossy(),
            }),
        )
        .expect("restoreAsCopy inside write_roots");
        assert!(copy_out.exists());
        assert!(copy_ok.data["byteLen"].as_u64().unwrap() > 0);
        assert!(session.take_pending_compare_package().is_some());

        let p0_before = session.store().body().index().paragraphs()[0];
        let p0_el_before = find_element_in_part(session.package().main_part(), p0_before).unwrap();
        assert_eq!(
            project_final_paragraph_text(p0_el_before),
            "Version one extra"
        );

        let pane = exec(session, "version.togglePane", json!({})).expect("togglePane");
        assert!(pane.snapshot.version_history_pane_open);

        let restored = exec(
            session,
            "version.restoreIntoCurrent",
            json!({ "versionId": v1_id }),
        )
        .expect("restoreIntoCurrent");
        assert_eq!(restored.data["safetySnapshot"]["kind"], "preRestore");
        let p0_after = session.store().body().index().paragraphs()[0];
        let p0_el_after = find_element_in_part(session.package().main_part(), p0_after).unwrap();
        assert_eq!(project_final_paragraph_text(p0_el_after), "Version one");

        let listed_after_restore = exec(session, "version.list", json!({})).expect("list 2");
        assert_eq!(
            listed_after_restore.data["versions"]
                .as_array()
                .unwrap()
                .len(),
            3
        );

        exec(session, "version.delete", json!({ "versionId": v1_id })).expect("delete v1");
        let listed_after_del = exec(session, "version.list", json!({})).expect("list 3");
        assert_eq!(
            listed_after_del.data["versions"].as_array().unwrap().len(),
            2
        );
    }

    fn assert_version_protection_and_unconfigured(vstore: &Arc<VersionStore>) {
        let no_vs = EditorSession::new_blank(SessionConfig::default()).expect("no vs");
        assert_eq!(
            no_vs.can_execute(&cmd("version.list")).reason_key,
            Some("disabledReason.noVersionHistory")
        );

        let mut tc_session = EditorSession::from_package(
            build_pkg(
                "Protected",
                r#"<w:trackRevisions/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
            ),
            None,
            SessionConfig {
                version_store: Some(Arc::clone(vstore)),
                ..SessionConfig::default()
            },
        )
        .expect("tc session");
        assert_eq!(
            tc_session
                .can_execute(&cmd("version.restoreIntoCurrent"))
                .reason_key,
            Some("disabledReason.trackedOnly")
        );
        let tc_err = exec(
            &mut tc_session,
            "version.restoreIntoCurrent",
            json!({ "versionId": "v1" }),
        )
        .expect_err("TrackedChanges must block restoreIntoCurrent");
        assert_eq!(
            tc_err.disabled_reason_key(),
            Some("disabledReason.trackedOnly")
        );
    }
}
