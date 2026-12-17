use super::{
    BTreeSet, CommandError, DocumentProtectionEdit, EditorSession, LoadedSubdoc,
    MAX_MASTER_AGGREGATE_BYTES, MAX_MASTER_SUBDOCS, NodeId, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, SectionBreakType, StoreRejection, StoryScope, TransactionOptions, TreeDocOp,
    TreePackageStore, Value, assemble_master_document, check_master_writable,
    collapse_expanded_master_package, decode_subdoc_target_to_path, encode_subdoc_target_uri,
    ensure_docx_extension, extract_blocks_to_subdocument_package, init_master_ancestors,
    join_decoded_relative_components, json, list_master_subdocs, load_one_subdoc_checked,
    load_one_subdoc_with_meta, merge_subdocs_into_master_with_spans, obj_or_empty, opt_bool,
    opt_str, package_expanded_bytes, project_final_paragraph_text, read_document_protection,
    refresh_all_fields_in_session, reject_unknown_keys, req_str, resolve_subdoc_candidate_path,
    resolve_write_str, serialize_subdoc_entries, unlock_compiled_export_session,
    write_document_bytes,
};

pub(super) fn exec_master_compile_book(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    if !super::super::is_non_mutating_master_export("master.compileBook", Some(params)) {
        check_master_writable(session.package())?;
    }
    reject_unknown_keys(map, &["outputPath", "insertChapterSectionBreaks"])?;
    let output_path = opt_str(map, "outputPath")?.map(str::trim);
    let insert_breaks = opt_bool(map, "insertChapterSectionBreaks")?.unwrap_or(true);

    if let Some(raw_out) = output_path {
        if raw_out.is_empty() {
            return Err(CommandError::BadRequest(
                "`outputPath` must not be empty".to_owned(),
            ));
        }
        let resolved_out = resolve_write_str(session, raw_out)?;
        ensure_docx_extension(std::path::Path::new(raw_out), "outputPath")?;
        ensure_docx_extension(&resolved_out, "outputPath")?;
    }

    if session.is_master_expanded() {
        let Some(raw_out) = output_path else {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "master document is already expanded; collapse subdocuments or pass `outputPath` to export"
                    .to_owned(),
            )));
        };
        let chapter_count = session.master_expansion_state().entries.len();
        let mut tmp = EditorSession::from_package(
            session.package().clone(),
            None,
            session.clone_ephemeral_config(),
        )?;
        unlock_compiled_export_session(&mut tmp)?;
        let _ = refresh_all_fields_in_session(&mut tmp)?;
        let layout = tmp.ensure_print_layout_arc()?;
        let page_count = layout.pages.len();
        let bytes = tmp.package().to_bytes()?;
        let written_path =
            write_document_bytes(session.sandbox(), std::path::Path::new(raw_out), &bytes)?;
        return Ok((
            false,
            json!({
                "chapterCount": chapter_count,
                "pageCount": page_count,
                "outputPath": written_path.to_string_lossy(),
                "replacedActiveDocument": false,
            }),
        ));
    }

    let entries = list_master_subdocs(session.package());
    if entries.len() > MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document subdocument count {} exceeds {MAX_MASTER_SUBDOCS}",
            entries.len()
        )));
    }
    let mut ancestors = init_master_ancestors(session);
    let mut total_expanded = package_expanded_bytes(session.package())?;
    if total_expanded > MAX_MASTER_AGGREGATE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"
        )));
    }

    let mut loaded: Vec<(String, OoxmlPackage)> = Vec::with_capacity(entries.len());
    for entry in &entries {
        let pkg = load_one_subdoc_checked(
            session,
            &entry.target_path,
            &mut ancestors,
            &mut total_expanded,
        )?;
        loaded.push((entry.rel_id.clone(), pkg));
    }
    let refs: Vec<(&str, &OoxmlPackage)> = loaded
        .iter()
        .map(|(rid, pkg)| (rid.as_str(), pkg))
        .collect();
    let compiled = assemble_master_document(session.package(), &refs, insert_breaks)?;
    let mut tmp = EditorSession::from_package(compiled, None, session.clone_ephemeral_config())?;
    if output_path.is_some() {
        unlock_compiled_export_session(&mut tmp)?;
    }
    let _ = refresh_all_fields_in_session(&mut tmp)?;
    let layout = tmp.ensure_print_layout_arc()?;
    let page_count = layout.pages.len();

    if let Some(raw_out) = output_path {
        let bytes = tmp.package().to_bytes()?;
        let written_path =
            write_document_bytes(session.sandbox(), std::path::Path::new(raw_out), &bytes)?;
        return Ok((
            false,
            json!({
                "chapterCount": loaded.len(),
                "pageCount": page_count,
                "outputPath": written_path.to_string_lossy(),
                "replacedActiveDocument": false,
            }),
        ));
    }

    let refreshed_pkg = tmp.package().clone();
    session.replace_package_in_tx(refreshed_pkg, TransactionOptions::interactive())?;
    let _ = session.ensure_print_layout_arc()?;
    Ok((
        true,
        json!({
            "chapterCount": loaded.len(),
            "pageCount": page_count,
            "replacedActiveDocument": true,
        }),
    ))
}

pub(super) fn exec_master_expand_subdocuments(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["insertChapterSectionBreaks"])?;
    let insert_breaks = opt_bool(map, "insertChapterSectionBreaks")?.unwrap_or(true);
    if session.is_master_expanded() {
        let subdocs = serialize_subdoc_entries(session);
        return Ok((
            false,
            json!({
                "expanded": true,
                "chapterCount": subdocs.len(),
                "count": subdocs.len(),
                "subDocuments": subdocs,
            }),
        ));
    }
    check_master_writable(session.package())?;
    let entries = list_master_subdocs(session.package());
    if entries.is_empty() {
        return Ok((
            false,
            json!({
                "expanded": false,
                "chapterCount": 0,
                "count": 0,
                "subDocuments": [],
            }),
        ));
    }
    if entries.len() > MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document subdocument count {} exceeds {MAX_MASTER_SUBDOCS}",
            entries.len()
        )));
    }
    let mut ancestors = init_master_ancestors(session);
    let mut total_expanded = package_expanded_bytes(session.package())?;
    if total_expanded > MAX_MASTER_AGGREGATE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"
        )));
    }
    let mut loaded: Vec<LoadedSubdoc> = Vec::with_capacity(entries.len());
    for entry in &entries {
        loaded.push(load_one_subdoc_with_meta(
            session,
            &entry.target_path,
            &mut ancestors,
            &mut total_expanded,
        )?);
    }
    let refs: Vec<(&str, &OoxmlPackage)> = entries
        .iter()
        .zip(loaded.iter())
        .map(|(e, l)| (e.rel_id.as_str(), &l.pkg))
        .collect();
    let (expanded_pkg, spans) =
        merge_subdocs_into_master_with_spans(session.package(), &refs, insert_breaks)?;

    let mut tmp =
        EditorSession::from_package(expanded_pkg, None, session.clone_ephemeral_config())?;
    let _ = refresh_all_fields_in_session(&mut tmp)?;
    let refreshed_pkg = tmp.package().clone();

    let prev_collapsed_locks = session.master_expansion_state().collapsed_locks.clone();
    let mut state_entries = Vec::with_capacity(entries.len());
    for (span, item) in spans.into_iter().zip(loaded) {
        let prot = read_document_protection(&item.pkg);
        let subdoc_protected = prot.enforced && prot.edit != DocumentProtectionEdit::None;
        let locked = prev_collapsed_locks
            .get(&span.rel_id)
            .copied()
            .unwrap_or(item.os_read_only || subdoc_protected);
        state_entries.push(crate::session::ExpandedSubdocState {
            rel_id: span.rel_id,
            target_path: span.target_path,
            resolved_path: item.canon_path,
            locked,
            os_read_only: item.os_read_only,
            dirty: false,
            original_package: item.pkg,
            owned_block_ids: span.block_ids,
            leading_break_id: span.leading_break_id,
            trailing_break_id: span.trailing_break_id,
        });
    }
    let next_state = crate::session::MasterExpansionState {
        expanded: true,
        entries: state_entries,
        collapsed_locks: prev_collapsed_locks,
    };
    session.replace_package_with_master_state(
        refreshed_pkg,
        next_state,
        TransactionOptions::interactive(),
    )?;
    session.invalidate_layout();
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "expanded": true,
            "chapterCount": subdocs.len(),
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

pub(super) fn exec_master_collapse_subdocuments(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["saveChanges", "discardChanges"])?;
    let save_changes = opt_bool(map, "saveChanges")?.unwrap_or(true);
    let discard_changes = opt_bool(map, "discardChanges")?.unwrap_or(false);
    if !session.is_master_expanded() {
        let subdocs = serialize_subdoc_entries(session);
        return Ok((
            false,
            json!({
                "expanded": false,
                "savedCount": 0,
                "count": subdocs.len(),
                "subDocuments": subdocs,
            }),
        ));
    }
    check_master_writable(session.package())?;
    let state = session.master_expansion_state().clone();
    let mut prepared_saves: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();
    for entry in &state.entries {
        if entry.dirty && !entry.locked {
            if save_changes {
                let _ = session.sandbox().resolve_write_path(&entry.resolved_path)?;
                let extracted = extract_blocks_to_subdocument_package(
                    session.package(),
                    &entry.owned_block_ids,
                    None,
                    Some(&entry.original_package),
                )?;
                let bytes = extracted.to_bytes()?;
                prepared_saves.push((entry.resolved_path.clone(), bytes));
            } else if !discard_changes {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "one or more expanded subdocuments have unsaved changes".to_owned(),
                )));
            }
        }
    }

    let projections = state.projections();
    let collapsed_pkg = collapse_expanded_master_package(session.package(), &projections)?;

    let saved_count = prepared_saves.len();
    for (target_path, bytes) in prepared_saves {
        crate::sandbox::write_atomic_bytes(session.sandbox(), &target_path, &bytes)?;
    }

    let mut next_collapsed_locks = state.collapsed_locks;
    for entry in &state.entries {
        next_collapsed_locks.insert(entry.rel_id.clone(), entry.locked);
    }
    let next_state = crate::session::MasterExpansionState {
        expanded: false,
        entries: Vec::new(),
        collapsed_locks: next_collapsed_locks,
    };
    session.replace_package_with_master_state(
        collapsed_pkg,
        next_state,
        TransactionOptions::interactive(),
    )?;
    session.invalidate_layout();
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "expanded": false,
            "savedCount": saved_count,
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

pub(super) fn exec_master_set_subdocument_lock(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relId", "locked", "syncFileReadOnly"])?;
    if session.is_viewing_mode() || super::super::is_read_only_protected(session.package()) {
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }
    let rel_id = req_str(map, "relId")?.trim().to_owned();
    let locked = opt_bool(map, "locked")?
        .ok_or_else(|| CommandError::BadRequest("missing required boolean `locked`".to_owned()))?;
    let sync_ro = opt_bool(map, "syncFileReadOnly")?.unwrap_or(false);

    let (resolved_path_opt, mut os_ro) = if session.is_master_expanded() {
        let entry = session
            .master_expansion_state()
            .entries
            .iter()
            .find(|e| e.rel_id == rel_id)
            .ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                    "subdocument relationship `{rel_id}` not found"
                )))
            })?;
        (Some(entry.resolved_path.clone()), entry.os_read_only)
    } else {
        let entry = list_master_subdocs(session.package())
            .into_iter()
            .find(|e| e.rel_id == rel_id)
            .ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                    "subdocument relationship `{rel_id}` not found"
                )))
            })?;
        let path_opt = if sync_ro {
            Some(resolve_subdoc_candidate_path(session, &entry.target_path)?)
        } else {
            resolve_subdoc_candidate_path(session, &entry.target_path).ok()
        };
        let ro = path_opt
            .as_deref()
            .and_then(|p| std::fs::metadata(p).ok())
            .is_some_and(|m| m.permissions().readonly());
        (path_opt, ro)
    };

    if sync_ro {
        let fs_path = resolved_path_opt.ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                "cannot resolve filesystem path for `{rel_id}`"
            )))
        })?;
        let write_path = session.sandbox().resolve_write_path(&fs_path)?;
        let meta = std::fs::metadata(&write_path).map_err(|err| {
            CommandError::Io(rocx_io::IoError::InvalidInput(format!(
                "unable to inspect permissions for `{}`: {err}",
                write_path.display()
            )))
        })?;
        let mut perms = meta.permissions();
        perms.set_readonly(locked);
        std::fs::set_permissions(&write_path, perms).map_err(|err| {
            CommandError::Io(rocx_io::IoError::InvalidInput(format!(
                "unable to set read-only permission on `{}`: {err}",
                write_path.display()
            )))
        })?;
        os_ro = locked;
    }

    session.set_subdoc_lock_state(&rel_id, locked, sync_ro.then_some(os_ro));
    session.invalidate_layout();
    Ok((
        false,
        json!({
            "relId": rel_id,
            "locked": locked,
            "osReadOnly": os_ro,
        }),
    ))
}

pub(crate) fn is_reserved_dos_stem(stem: &str) -> bool {
    if stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
    {
        return true;
    }
    let bytes = stem.as_bytes();
    if bytes.len() == 4 && matches!(bytes[3], b'1'..=b'9') {
        let prefix = &stem[..3];
        return prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT");
    }
    false
}

pub(crate) fn sanitize_subdoc_filename_stem(heading_text: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in heading_text.trim().chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_sep = false;
        } else if (ch == ' ' || ch == '-' || ch == '_') && !out.is_empty() && !prev_sep {
            out.push(if ch == ' ' { '_' } else { ch });
            prev_sep = true;
        }
        if out.chars().count() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches(['_', '-', '.', ' ']).to_owned();
    if trimmed.is_empty() || is_reserved_dos_stem(&trimmed) {
        "Subdocument".to_owned()
    } else {
        trimmed
    }
}

pub(super) fn derive_non_colliding_subdoc_path(
    dir: &std::path::Path,
    heading_text: &str,
) -> std::path::PathBuf {
    let stem = sanitize_subdoc_filename_stem(heading_text);
    if stem == "Subdocument" {
        for idx in 1..=10_000 {
            let candidate = dir.join(format!("{stem}_{idx}.docx"));
            if !candidate.exists() {
                return candidate;
            }
        }
    }
    let first = dir.join(format!("{stem}.docx"));
    if !first.exists() {
        return first;
    }
    for idx in 2..=10_000 {
        let candidate = dir.join(format!("{stem}_{idx}.docx"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}_{}.docx", std::process::id()))
}

pub(super) fn resolve_subdoc_write_target_and_uri(
    session: &EditorSession,
    output_path_opt: Option<&str>,
    fallback_dir: Option<&std::path::Path>,
    heading_hint: &str,
) -> Result<(std::path::PathBuf, String), CommandError> {
    let master_dir = session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty());

    let (write_candidate, raw_rel_opt) = if let Some(raw_out) = output_path_opt {
        let trimmed = raw_out.trim();
        if trimmed.is_empty() {
            return Err(CommandError::BadRequest(
                "`outputPath` must not be empty".to_owned(),
            ));
        }
        let decoded = decode_subdoc_target_to_path(trimmed)?;
        ensure_docx_extension(&decoded, "outputPath")?;
        if decoded.is_absolute() {
            (decoded, None)
        } else if let Some(base_dir) = master_dir.or(fallback_dir) {
            let canon_base = session
                .sandbox()
                .resolve_write_path(&base_dir.join(".__subdoc_probe__.docx"))
                .ok()
                .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
                .unwrap_or_else(|| base_dir.to_path_buf());
            let joined = join_decoded_relative_components(canon_base, &decoded, trimmed)?;
            (joined, Some(decoded))
        } else {
            (decoded, None)
        }
    } else {
        let base_dir = master_dir.or(fallback_dir).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "master document must be saved before creating a subdocument without `outputPath`"
                    .to_owned(),
            ))
        })?;
        let candidate = derive_non_colliding_subdoc_path(base_dir, heading_hint);
        (candidate, None)
    };

    let verified_write = session.sandbox().resolve_write_path(&write_candidate)?;
    ensure_docx_extension(&verified_write, "outputPath")?;
    let target_uri = if let Some(mp_dir) = master_dir
        && let Ok(canon_mp_dir) = std::fs::canonicalize(mp_dir)
        && let Some(parent) = verified_write.parent()
        && let Some(fname) = verified_write.file_name()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
        && let Ok(rel_dir) = canon_parent.strip_prefix(&canon_mp_dir)
    {
        let rel = if rel_dir.as_os_str().is_empty() {
            std::path::PathBuf::from(fname)
        } else {
            rel_dir.join(fname)
        };
        encode_subdoc_target_uri(&rel.to_string_lossy())
    } else if let Some(rel) = raw_rel_opt {
        encode_subdoc_target_uri(&rel.to_string_lossy())
    } else {
        encode_subdoc_target_uri(&verified_write.to_string_lossy())
    };
    Ok((verified_write, target_uri))
}

pub(super) fn allocate_fresh_subdoc_rel_id(session: &EditorSession) -> String {
    let pkg = session.package();
    let main_id = pkg.main_part_id();
    let existing: BTreeSet<&str> = pkg
        .relationships()
        .for_owner(Some(main_id))
        .iter()
        .map(|r| r.id.as_str())
        .chain(
            session
                .master_expansion_state()
                .entries
                .iter()
                .map(|e| e.rel_id.as_str()),
        )
        .collect();
    let mut seq = 1usize;
    loop {
        let cand = format!("rId{seq}");
        if !existing.contains(cand.as_str()) {
            return cand;
        }
        seq += 1;
    }
}

pub(super) fn block_first_heading_text(
    body: &OoxmlElement,
    start_idx: usize,
    end_idx: usize,
) -> String {
    for child in &body.children[start_idx..end_idx] {
        if let Some(elem) = child.as_element()
            && elem.kind == NodeKind::Paragraph
        {
            let text = project_final_paragraph_text(elem);
            if !text.trim().is_empty() {
                return text;
            }
        }
    }
    String::new()
}

pub(super) fn insert_boundary_break_in_cloned_pkg(
    pkg: &OoxmlPackage,
    insert_at_body_idx: usize,
) -> Result<(OoxmlPackage, NodeId), CommandError> {
    let mut tmp = TreePackageStore::new(pkg.clone());
    let body = super::super::outline::find_body_element(tmp.package()).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "document body missing".to_owned(),
        ))
    })?;
    let body_id = body.id;
    let movable_len = super::super::outline::body_movable_len(body);
    let any_para = body.children[..movable_len]
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .map(|e| {
            let len16 = project_final_paragraph_text(e).encode_utf16().count();
            (e.id, len16)
        })
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "cannot insert subdocument boundary break without a paragraph".to_owned(),
            ))
        })?;
    let anchor_idx = body.children[..movable_len]
        .iter()
        .position(|n| n.id() == any_para.0)
        .unwrap_or(0);
    let split_change = tmp.transact_story(
        StoryScope::Body,
        [TreeDocOp::SplitParagraph {
            paragraph_id: any_para.0,
            offset: any_para.1,
            tail_style_id: None,
        }],
        TransactionOptions::with_history(false),
    )?;
    let break_id = split_change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            tmp.body()
                .index()
                .location(id)
                .is_some_and(|loc| loc.parent == Some(body_id))
        })
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "failed to create section break paragraph".to_owned(),
            ))
        })?;
    let cur_idx = anchor_idx + 1;
    let clamped_pre = insert_at_body_idx.min(movable_len);
    let target_post_split = if clamped_pre <= anchor_idx {
        clamped_pre
    } else {
        clamped_pre + 1
    };
    let mut ops = vec![TreeDocOp::SetSectionMark {
        paragraph_id: break_id,
        break_type: Some(SectionBreakType::NextPage),
    }];
    if cur_idx != target_post_split {
        ops.push(TreeDocOp::MoveBodyBlockRange {
            start_index: cur_idx,
            end_index: cur_idx + 1,
            target_index: target_post_split,
        });
    }
    tmp.transact_story(
        StoryScope::Body,
        ops,
        TransactionOptions::with_history(false),
    )?;
    Ok((tmp.package().clone(), break_id))
}
