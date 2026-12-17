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
mod tests;
