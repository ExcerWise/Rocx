use super::{
    BTreeMap, BTreeSet, CommandError, DocumentProtectionEdit, EditorSession, EngineError,
    LifecycleOp, LoadedSubdoc, MAX_MASTER_AGGREGATE_BYTES, NodeId, OoxmlNode, OoxmlPackage,
    PackageKind, RegisteredCommand, StoreRejection, StoryScope, TransactionOptions, TreeDocOp,
    Value, can_always_hf_state, can_edit_bib_lifecycle, can_master_apply_template_to_all,
    can_master_convert_to_master, decode_subdoc_target_to_path, enabled_state,
    exec_master_apply_template_to_all, exec_master_collapse_subdocuments, exec_master_compile_book,
    exec_master_convert_to_master, exec_master_create_subdocument, exec_master_expand_subdocuments,
    exec_master_merge_subdocuments, exec_master_set_subdocument_lock,
    exec_master_split_subdocument, json, list_master_subdocs, localized_disabled, obj_or_empty,
    opt_bool, opt_node_id, package_expanded_bytes, package_has_subdocs, read_bounded_file,
    read_document_protection, read_tracking_settings, register_cmd, reject_unknown_keys, req_str,
    validate_subdoc_target_path,
};

pub(super) fn register_master_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "master.listSubDocuments",
        false,
        false,
        can_always_hf_state,
        exec_master_list_subdocuments,
    );
    register_cmd(
        entries,
        "master.insertSubDocument",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_insert_subdocument,
    );
    register_cmd(
        entries,
        "master.removeSubDocument",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_remove_subdocument,
    );
    register_cmd(
        entries,
        "master.reorderSubDocuments",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_reorder_subdocuments,
    );
    register_cmd(
        entries,
        "master.unlinkSubDocument",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_unlink_subdocument,
    );
    register_cmd(
        entries,
        "master.compileBook",
        true,
        true,
        can_always_hf_state,
        exec_master_compile_book,
    );
    register_cmd(
        entries,
        "master.expandSubDocuments",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_expand_subdocuments,
    );
    register_cmd(
        entries,
        "master.collapseSubDocuments",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_collapse_subdocuments,
    );
    register_cmd(
        entries,
        "master.setSubDocumentLock",
        false,
        false,
        can_set_master_subdoc_lock,
        exec_master_set_subdocument_lock,
    );
    register_cmd(
        entries,
        "master.createSubDocument",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_create_subdocument,
    );
    register_cmd(
        entries,
        "master.mergeSubDocuments",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_merge_subdocuments,
    );
    register_cmd(
        entries,
        "master.splitSubDocument",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_split_subdocument,
    );
    register_cmd(
        entries,
        "master.convertToMaster",
        false,
        false,
        can_master_convert_to_master,
        exec_master_convert_to_master,
    );
    register_cmd(
        entries,
        "master.applyTemplateToAll",
        true,
        true,
        can_master_apply_template_to_all,
        exec_master_apply_template_to_all,
    );
}

pub(super) fn can_set_master_subdoc_lock(session: &EditorSession) -> super::super::CanExecuteState {
    if session.is_viewing_mode() || super::super::is_read_only_protected(session.package()) {
        return localized_disabled(session, "disabledReason.viewing");
    }
    enabled_state(false)
}

pub(super) fn check_master_writable(pkg: &OoxmlPackage) -> Result<(), CommandError> {
    if read_tracking_settings(pkg).track_revisions {
        return Err(CommandError::Rejected(
            StoreRejection::TrackedChangesUnsupported,
        ));
    }
    let prot = read_document_protection(pkg);
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::None => {}
            DocumentProtectionEdit::TrackedChanges => {
                return Err(CommandError::Rejected(
                    StoreRejection::TrackedChangesUnsupported,
                ));
            }
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::Forms => {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
        }
    }
    Ok(())
}

pub(super) fn ensure_docx_extension(
    path: &std::path::Path,
    label: &str,
) -> Result<(), CommandError> {
    let ok = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("docx"));
    if !ok {
        return Err(CommandError::SandboxViolation(format!(
            "{label} must have a `.docx` extension: `{}`",
            path.display()
        )));
    }
    Ok(())
}

pub(super) fn serialize_subdoc_entries(session: &EditorSession) -> Vec<Value> {
    if session.is_master_expanded() {
        return session
            .master_expansion_state()
            .entries
            .iter()
            .enumerate()
            .map(|(order, entry)| {
                let block_ids: Vec<u64> = entry.owned_block_ids.iter().map(|id| id.0).collect();
                json!({
                    "relId": entry.rel_id,
                    "targetPath": entry.target_path,
                    "nodeId": entry.owned_block_ids.first().map_or(0, |id| id.0),
                    "order": order,
                    "locked": entry.locked,
                    "osReadOnly": entry.os_read_only,
                    "dirty": entry.dirty,
                    "blockIds": block_ids,
                })
            })
            .collect();
    }
    list_master_subdocs(session.package())
        .into_iter()
        .map(|entry| {
            let os_ro = resolve_subdoc_candidate_path(session, &entry.target_path)
                .ok()
                .and_then(|p| std::fs::metadata(&p).ok())
                .is_some_and(|m| m.permissions().readonly());
            json!({
                "relId": entry.rel_id,
                "targetPath": entry.target_path,
                "nodeId": entry.node_id.0,
                "order": entry.order,
                "locked": session.subdoc_lock_state(&entry.rel_id),
                "osReadOnly": os_ro,
                "dirty": false,
            })
        })
        .collect()
}

pub(super) fn canonicalize_subdoc_dir(
    session: &EditorSession,
    dir: &std::path::Path,
) -> Result<std::path::PathBuf, CommandError> {
    let checked = session.sandbox().resolve_read_dir(dir)?;
    std::fs::canonicalize(&checked).map_err(|_| {
        CommandError::SandboxViolation(format!(
            "master document parent directory failed canonicalization: `{}`",
            dir.display()
        ))
    })
}

pub(super) fn join_decoded_relative_components(
    mut base: std::path::PathBuf,
    decoded: &std::path::Path,
    raw_label: &str,
) -> Result<std::path::PathBuf, CommandError> {
    for comp in decoded.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !base.pop() {
                    return Err(CommandError::SandboxViolation(format!(
                        "subdocument relative path escapes root: `{raw_label}`"
                    )));
                }
            }
            std::path::Component::Normal(seg) => base.push(seg),
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                return Err(CommandError::SandboxViolation(format!(
                    "subdocument relative path contains forbidden prefix or root: `{raw_label}`"
                )));
            }
        }
    }
    Ok(base)
}

pub(super) fn master_parent_dir(
    session: &EditorSession,
    label: &str,
) -> Result<std::path::PathBuf, CommandError> {
    let master_path = session.lifecycle().source_path.as_deref().ok_or_else(|| {
        CommandError::SandboxViolation(format!(
            "cannot resolve relative subdocument `{label}` without a saved master document path"
        ))
    })?;
    let parent = master_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            CommandError::SandboxViolation(
                "master document has no valid parent directory".to_owned(),
            )
        })?;
    canonicalize_subdoc_dir(session, parent)
}

pub(super) fn resolve_subdoc_candidate_path(
    session: &EditorSession,
    raw_target: &str,
) -> Result<std::path::PathBuf, CommandError> {
    let trimmed = raw_target.trim();
    let decoded = decode_subdoc_target_to_path(trimmed)?;
    ensure_docx_extension(&decoded, "subdocument target")?;

    let candidate = if decoded.is_absolute() {
        decoded
    } else {
        if !trimmed
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("file:"))
            && (trimmed.contains("//") || trimmed.contains("\\\\"))
        {
            return Err(CommandError::SandboxViolation(format!(
                "subdocument relative path contains empty segments: `{trimmed}`"
            )));
        }
        let canon_parent = master_parent_dir(session, trimmed)?;
        join_decoded_relative_components(canon_parent, &decoded, trimmed)?
    };

    let resolved = session.sandbox().resolve_read_path(&candidate)?;
    crate::sandbox::ensure_safe_read_leaf(&candidate)?;
    let canon = std::fs::canonicalize(&resolved).map_err(|err| {
        CommandError::Io(rocx_io::IoError::InvalidInput(format!(
            "unable to canonicalize `{}`: {err}",
            resolved.display()
        )))
    })?;
    ensure_docx_extension(&canon, "resolved subdocument")?;
    Ok(canon)
}

pub(super) fn check_subdoc_insert_target_sandbox(
    session: &EditorSession,
    raw_target: &str,
) -> Result<(), CommandError> {
    let trimmed = raw_target.trim();
    let decoded = decode_subdoc_target_to_path(trimmed)?;
    ensure_docx_extension(&decoded, "subdocument target")?;
    if !session.sandbox().is_confined() {
        return Ok(());
    }
    let has_parent_dir = decoded
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir));
    if !has_parent_dir {
        return Ok(());
    }
    if session.lifecycle().source_path.is_some() {
        let canon_parent = master_parent_dir(session, trimmed)?;
        let candidate = join_decoded_relative_components(canon_parent, &decoded, trimmed)?;
        if !session
            .sandbox()
            .read_roots()
            .iter()
            .any(|r| candidate.starts_with(r) && candidate != *r)
        {
            return Err(CommandError::SandboxViolation(format!(
                "subdocument relative path `{trimmed}` escapes confined read roots"
            )));
        }
        return Ok(());
    }
    Err(CommandError::SandboxViolation(format!(
        "subdocument relative traversal `{trimmed}` rejected without a bound master path"
    )))
}

pub(super) fn verify_no_nested_subdoc_cycle(
    session: &EditorSession,
    sub_pkg: &OoxmlPackage,
    parent_target: &str,
    ancestors: &BTreeSet<std::path::PathBuf>,
) -> Result<(), CommandError> {
    for nested in list_master_subdocs(sub_pkg) {
        if let Ok(nested_canon) = resolve_subdoc_candidate_path(session, &nested.target_path)
            && ancestors.contains(&nested_canon)
        {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                format!(
                    "cyclic subdocument reference detected via `{parent_target}` -> `{}`",
                    nested.target_path
                ),
            )));
        }
    }
    Err(CommandError::Rejected(StoreRejection::InvalidOperation(
        format!("nested subdocument recursion (depth > 1) is forbidden in `{parent_target}`"),
    )))
}

pub(super) fn map_subdoc_inflate_err(
    err: rocx_store::StoreError,
    remaining: usize,
    limits: &rocx_contracts::ResourceLimits,
) -> CommandError {
    if let rocx_store::StoreError::Contract(EngineError::ResourceLimitExceeded(ref msg)) = err
        && ((remaining < limits.max_package_bytes && msg.contains("max_package_bytes"))
            || (remaining < limits.max_part_bytes && msg.contains("max_part_bytes")))
    {
        return CommandError::PayloadTooLarge(format!(
            "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes: {msg}"
        ));
    }
    err.into()
}

pub(super) fn load_one_subdoc_with_meta(
    session: &EditorSession,
    target_path: &str,
    ancestors: &mut BTreeSet<std::path::PathBuf>,
    total_expanded: &mut usize,
) -> Result<LoadedSubdoc, CommandError> {
    let canon = resolve_subdoc_candidate_path(session, target_path)?;
    if ancestors.contains(&canon) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            format!("cyclic subdocument reference detected: `{target_path}`"),
        )));
    }
    let os_read_only = std::fs::metadata(&canon)
        .map(|m| m.permissions().readonly())
        .unwrap_or(false);
    let limits = *session.resource_limits();
    let remaining = MAX_MASTER_AGGREGATE_BYTES.saturating_sub(*total_expanded);
    let max_zip = limits.max_package_bytes.min(remaining);
    let bytes = read_bounded_file(&canon, max_zip).map_err(|err| {
        if remaining < limits.max_package_bytes
            && let CommandError::Engine(EngineError::ResourceLimitExceeded(msg)) = err
        {
            CommandError::PayloadTooLarge(format!(
                "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes: {msg}"
            ))
        } else {
            err
        }
    })?;
    let narrowed_limits = rocx_contracts::ResourceLimits {
        max_package_bytes: limits.max_package_bytes.min(remaining),
        max_part_bytes: limits.max_part_bytes.min(remaining),
        ..limits
    };
    let (sub_pkg, _) = OoxmlPackage::from_bytes(&bytes, &narrowed_limits)
        .map_err(|err| map_subdoc_inflate_err(err, remaining, &limits))?;
    if sub_pkg.package_kind() != PackageKind::Document {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            format!("subdocument `{target_path}` is not a Word document package"),
        )));
    }
    let expanded = package_expanded_bytes(&sub_pkg)?;
    *total_expanded = total_expanded.saturating_add(expanded);
    if *total_expanded > MAX_MASTER_AGGREGATE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"
        )));
    }
    ancestors.insert(canon.clone());
    if package_has_subdocs(&sub_pkg) {
        let err = verify_no_nested_subdoc_cycle(session, &sub_pkg, target_path, ancestors);
        ancestors.remove(&canon);
        return err.map(|()| LoadedSubdoc {
            pkg: sub_pkg,
            canon_path: canon,
            os_read_only,
        });
    }
    ancestors.remove(&canon);
    Ok(LoadedSubdoc {
        pkg: sub_pkg,
        canon_path: canon,
        os_read_only,
    })
}

pub(super) fn load_one_subdoc_checked(
    session: &EditorSession,
    target_path: &str,
    ancestors: &mut BTreeSet<std::path::PathBuf>,
    total_expanded: &mut usize,
) -> Result<OoxmlPackage, CommandError> {
    load_one_subdoc_with_meta(session, target_path, ancestors, total_expanded).map(|l| l.pkg)
}

pub(super) fn init_master_ancestors(session: &EditorSession) -> BTreeSet<std::path::PathBuf> {
    let mut ancestors = BTreeSet::new();
    if let Some(master_path) = session.lifecycle().source_path.as_deref()
        && let Ok(canon) = std::fs::canonicalize(master_path)
    {
        ancestors.insert(canon);
    }
    ancestors
}

pub(super) fn exec_master_list_subdocuments(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        false,
        json!({
            "expanded": session.is_master_expanded(),
            "subDocuments": subdocs,
            "count": subdocs.len(),
        }),
    ))
}

pub(super) fn active_body_block_from_selection(session: &EditorSession) -> Option<NodeId> {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return None;
    }
    let body = super::super::outline::find_body_element(session.package())?;
    let movable_len = super::super::outline::body_movable_len(body);
    let ordered = session.ordered_selection();
    let idx = super::super::outline::find_body_child_index(
        body,
        movable_len,
        ordered.start.paragraph_id,
    )?;
    body.children
        .get(idx)
        .and_then(OoxmlNode::as_element)
        .map(|e| e.id)
}

pub(super) fn exec_master_insert_subdocument(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["targetPath", "insertAfterBlockId", "atSelection"])?;
    check_master_writable(session.package())?;
    if session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "cannot insert a subdocument link while subdocuments are expanded; collapse subdocuments first"
                .to_owned(),
        )));
    }
    let target_path = req_str(map, "targetPath")?.trim().to_owned();
    validate_subdoc_target_path(&target_path)?;
    check_subdoc_insert_target_sandbox(session, &target_path)?;
    let at_selection = opt_bool(map, "atSelection")?.unwrap_or(false);
    let insert_after_block_id = match opt_node_id(map, "insertAfterBlockId")? {
        Some(id) => Some(id),
        None if at_selection => active_body_block_from_selection(session),
        None => None,
    };
    let before_rels: BTreeSet<String> = list_master_subdocs(session.package())
        .into_iter()
        .map(|e| e.rel_id)
        .collect();
    session.apply_lifecycle_op(
        &LifecycleOp::InsertSubDocument {
            insert_after_block_id,
            target_path: target_path.clone(),
        },
        TransactionOptions::interactive(),
    )?;
    let entries = list_master_subdocs(session.package());
    let created = entries
        .iter()
        .find(|e| !before_rels.contains(&e.rel_id))
        .or_else(|| entries.last());
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "relId": created.map(|e| e.rel_id.clone()),
            "targetPath": target_path,
            "nodeId": created.map(|e| e.node_id.0),
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

pub(super) fn exec_master_remove_subdocument(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relId"])?;
    check_master_writable(session.package())?;
    if session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "cannot remove a subdocument link while subdocuments are expanded; collapse subdocuments first"
                .to_owned(),
        )));
    }
    let rel_id = req_str(map, "relId")?.trim().to_owned();
    session.apply_lifecycle_op(
        &LifecycleOp::RemoveSubDocument {
            rel_id: rel_id.clone(),
        },
        TransactionOptions::interactive(),
    )?;
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "removedRelId": rel_id,
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

pub(super) fn exec_master_reorder_subdocuments(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relIds"])?;
    check_master_writable(session.package())?;
    if session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "cannot reorder subdocument links while subdocuments are expanded; collapse subdocuments first"
                .to_owned(),
        )));
    }
    let raw_ids = map.get("relIds").and_then(Value::as_array).ok_or_else(|| {
        CommandError::BadRequest("`relIds` must be an array of strings".to_owned())
    })?;
    let mut rel_ids = Vec::with_capacity(raw_ids.len());
    for item in raw_ids {
        let Some(s) = item.as_str() else {
            return Err(CommandError::BadRequest(
                "`relIds` elements must be strings".to_owned(),
            ));
        };
        rel_ids.push(s.trim().to_owned());
    }
    let change = session.apply_lifecycle_op(
        &LifecycleOp::ReorderSubDocuments { rel_ids },
        TransactionOptions::interactive(),
    )?;
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        change.from_revision != change.to_revision,
        json!({
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

pub(super) fn exec_master_unlink_subdocument(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relId", "insertSectionBreak"])?;
    check_master_writable(session.package())?;
    if session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "cannot unlink a subdocument while subdocuments are expanded; collapse subdocuments first"
                .to_owned(),
        )));
    }
    let rel_id = req_str(map, "relId")?.trim().to_owned();
    let insert_section_break = opt_bool(map, "insertSectionBreak")?.unwrap_or(true);
    let entry = list_master_subdocs(session.package())
        .into_iter()
        .find(|e| e.rel_id == rel_id)
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                "subdocument relationship `{rel_id}` not found"
            )))
        })?;
    let mut ancestors = init_master_ancestors(session);
    let mut total_expanded = package_expanded_bytes(session.package())?;
    let sub_pkg = load_one_subdoc_checked(
        session,
        &entry.target_path,
        &mut ancestors,
        &mut total_expanded,
    )?;
    session.apply_lifecycle_op(
        &LifecycleOp::ReplaceSubDocumentWithBlocks {
            rel_id: rel_id.clone(),
            subdoc_package: Box::new(sub_pkg),
            insert_section_break,
        },
        TransactionOptions::interactive(),
    )?;
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "unlinkedRelId": rel_id,
            "targetPath": entry.target_path,
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

pub(super) fn unlock_compiled_export_session(tmp: &mut EditorSession) -> Result<(), CommandError> {
    let prot = read_document_protection(tmp.package());
    if prot.enforced || prot.edit != DocumentProtectionEdit::None {
        tmp.apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::None,
                enforced: false,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )?;
    }
    if read_tracking_settings(tmp.package()).track_revisions {
        tmp.transact_story(
            StoryScope::Body,
            vec![TreeDocOp::SetTrackRevisions { enabled: false }],
            TransactionOptions::interactive(),
        )?;
    }
    Ok(())
}
