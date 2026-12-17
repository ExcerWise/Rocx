use super::{
    BTreeMap, BTreeSet, CommandError, EditorSession, ExpandedSubdocProjection, LifecycleOp,
    MAX_MASTER_SUBDOCS, NodeId, NodeKind, OoxmlNode, OoxmlPackage, StoreRejection, StoryScope,
    TransactionOptions, Value, active_body_block_from_selection, allocate_fresh_subdoc_rel_id,
    block_first_heading_text, check_master_writable, collapse_expanded_master_package,
    enabled_state, extract_blocks_to_subdocument_package, init_master_ancestors,
    insert_boundary_break_in_cloned_pkg, json, list_master_subdocs, load_one_subdoc_with_meta,
    localized_disabled, merge_subdoc_packages, obj_or_empty, opt_node_id, opt_str,
    package_expanded_bytes, package_has_subdocs, reject_unknown_keys,
    resolve_subdoc_write_target_and_uri, serialize_subdoc_entries,
};

pub(super) fn exec_master_create_subdocument(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["startBlockId", "endBlockId", "outputPath"])?;
    check_master_writable(session.package())?;
    let current_subdoc_count = if session.is_master_expanded() {
        session.master_expansion_state().entries.len()
    } else {
        list_master_subdocs(session.package()).len()
    };
    if current_subdoc_count >= MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document chapter count cannot exceed {MAX_MASTER_SUBDOCS}"
        )));
    }

    let start_param = opt_node_id(map, "startBlockId")?;
    let end_param = opt_node_id(map, "endBlockId")?;
    let output_param = opt_str(map, "outputPath")?;

    let (start_idx, end_idx, block_ids, heading_hint, trailing_sect) = {
        let pkg = session.package();
        let body = super::super::outline::find_body_element(pkg).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "document body missing".to_owned(),
            ))
        })?;
        let movable_len = super::super::outline::body_movable_len(body);
        if movable_len == 0 {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "document has no body blocks to extract".to_owned(),
            )));
        }
        let cascade = super::super::formatting::build_cascade(session);
        let fallbacks = super::super::outline::build_style_heading_fallbacks(pkg);
        let (s_idx, e_idx) = match (start_param, end_param) {
            (Some(sid), Some(eid)) => {
                let s = super::super::outline::find_body_child_index(body, movable_len, sid)
                    .ok_or(StoreRejection::NodeNotFound)?;
                let e = super::super::outline::find_body_child_index(body, movable_len, eid)
                    .ok_or(StoreRejection::NodeNotFound)?;
                if s > e {
                    return Err(CommandError::BadRequest(
                        "`startBlockId` must precede or equal `endBlockId`".to_owned(),
                    ));
                }
                (s, e + 1)
            }
            (Some(sid), None) => {
                let s = super::super::outline::find_body_child_index(body, movable_len, sid)
                    .ok_or(StoreRejection::NodeNotFound)?;
                super::super::outline::compute_outline_subtree_range(body, s, &cascade, &fallbacks)
                    .ok_or(StoreRejection::NodeNotFound)?
            }
            (None, Some(_)) => {
                return Err(CommandError::BadRequest(
                    "`endBlockId` requires `startBlockId`".to_owned(),
                ));
            }
            (None, None) => {
                if !matches!(session.selection().story(), StoryScope::Body) {
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "selection must be in document body to create a subdocument".to_owned(),
                    )));
                }
                let ordered = session.ordered_selection();
                let s = super::super::outline::find_body_child_index(
                    body,
                    movable_len,
                    ordered.start.paragraph_id,
                )
                .ok_or(StoreRejection::NodeNotFound)?;
                let e = super::super::outline::find_body_child_index(
                    body,
                    movable_len,
                    ordered.end.paragraph_id,
                )
                .ok_or(StoreRejection::NodeNotFound)?;
                if s != e {
                    let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
                    (lo, hi + 1)
                } else {
                    super::super::outline::compute_outline_subtree_range(
                        body, s, &cascade, &fallbacks,
                    )
                    .ok_or(StoreRejection::NodeNotFound)?
                }
            }
        };

        let existing_subdoc_nodes: BTreeSet<NodeId> = list_master_subdocs(pkg)
            .into_iter()
            .map(|e| e.node_id)
            .collect();
        let mut collected_ids = Vec::with_capacity(e_idx - s_idx);
        for child in &body.children[s_idx..e_idx] {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if existing_subdoc_nodes.contains(&ce.id) || ce.kind == NodeKind::SubDoc {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "cannot create a subdocument from existing subdocument links".to_owned(),
                )));
            }
            if session.is_master_expanded()
                && (session.owning_subdoc_for_node(ce.id).is_some()
                    || session.is_subdoc_boundary_break_node(ce.id))
            {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "cannot create a subdocument from blocks already belonging to a subdocument"
                        .to_owned(),
                )));
            }
            collected_ids.push(ce.id);
        }
        if collected_ids.is_empty() {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "selected range contains no blocks to extract".to_owned(),
            )));
        }
        let hint = block_first_heading_text(body, s_idx, e_idx);
        let sect = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .cloned();
        (s_idx, e_idx, collected_ids, hint, sect)
    };

    let (write_path, target_uri) =
        resolve_subdoc_write_target_and_uri(session, output_param, None, &heading_hint)?;
    let sub_pkg = extract_blocks_to_subdocument_package(
        session.package(),
        &block_ids,
        trailing_sect.as_deref(),
        None,
    )?;
    let sub_bytes = sub_pkg.to_bytes()?;
    let written_path =
        crate::sandbox::write_atomic_bytes(session.sandbox(), &write_path, &sub_bytes)?;
    let canon_written = std::fs::canonicalize(&written_path).unwrap_or(written_path);
    let fresh_rel_id = allocate_fresh_subdoc_rel_id(session);

    if session.is_master_expanded() {
        let insert_break_idx = if start_idx > 0 { start_idx } else { end_idx };
        let (next_pkg, break_id) =
            insert_boundary_break_in_cloned_pkg(session.package(), insert_break_idx)?;
        let (leading_break_id, trailing_break_id) = if start_idx > 0 {
            (Some(break_id), None)
        } else {
            (None, Some(break_id))
        };

        let body_after = super::super::outline::find_body_element(&next_pkg).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "document body missing".to_owned(),
            ))
        })?;
        let block_order: BTreeMap<NodeId, usize> = body_after
            .children
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n.as_element().map(|e| (e.id, i)))
            .collect();
        let new_first_pos = block_order.get(&block_ids[0]).copied().unwrap_or(0);

        let mut next_state = session.master_expansion_state().clone();
        let insert_entry_idx = next_state
            .entries
            .iter()
            .position(|e| {
                e.owned_block_ids
                    .first()
                    .and_then(|id| block_order.get(id))
                    .is_some_and(|&pos| pos > new_first_pos)
            })
            .unwrap_or(next_state.entries.len());

        next_state.entries.insert(
            insert_entry_idx,
            crate::session::ExpandedSubdocState {
                rel_id: fresh_rel_id.clone(),
                target_path: target_uri.clone(),
                resolved_path: canon_written,
                locked: false,
                os_read_only: false,
                dirty: false,
                original_package: sub_pkg,
                owned_block_ids: block_ids.clone(),
                leading_break_id,
                trailing_break_id,
            },
        );
        session.replace_package_with_master_state(
            next_pkg,
            next_state,
            TransactionOptions::interactive(),
        )?;
        session.invalidate_layout();
        let subdocs = serialize_subdoc_entries(session);
        return Ok((
            true,
            json!({
                "relId": fresh_rel_id,
                "targetPath": target_uri,
                "resolvedPath": session
                    .master_expansion_state()
                    .entries[insert_entry_idx]
                    .resolved_path
                    .to_string_lossy(),
                "blockIds": block_ids.iter().map(|id| id.0).collect::<Vec<_>>(),
                "count": subdocs.len(),
                "subDocuments": subdocs,
            }),
        ));
    }

    let proj = ExpandedSubdocProjection {
        rel_id: fresh_rel_id,
        target_path: target_uri.clone(),
        block_ids,
        leading_break_id: None,
        trailing_break_id: None,
    };
    let next_pkg = collapse_expanded_master_package(session.package(), &[proj])?;
    let next_state = session.master_expansion_state().clone();
    session.replace_package_with_master_state(
        next_pkg,
        next_state,
        TransactionOptions::interactive(),
    )?;
    session.invalidate_layout();
    let created_rel = list_master_subdocs(session.package())
        .into_iter()
        .find(|e| e.target_path == target_uri)
        .map(|e| e.rel_id);
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "relId": created_rel,
            "targetPath": target_uri,
            "resolvedPath": canon_written.to_string_lossy(),
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

pub(super) fn parse_rel_id_list(
    map: &serde_json::Map<String, Value>,
) -> Result<Vec<String>, CommandError> {
    let raw_ids = map.get("relIds").and_then(Value::as_array).ok_or_else(|| {
        CommandError::BadRequest("`relIds` must be an array of strings".to_owned())
    })?;
    if raw_ids.len() < 2 {
        return Err(CommandError::BadRequest(
            "`relIds` must contain at least 2 contiguous subdocument IDs".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity(raw_ids.len());
    let mut seen = BTreeSet::new();
    for item in raw_ids {
        let Some(s) = item.as_str() else {
            return Err(CommandError::BadRequest(
                "`relIds` elements must be strings".to_owned(),
            ));
        };
        let trimmed = s.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_owned()) {
            return Err(CommandError::BadRequest(
                "`relIds` must contain unique non-empty relationship IDs".to_owned(),
            ));
        }
        out.push(trimmed.to_owned());
    }
    Ok(out)
}

pub(super) fn exec_master_merge_subdocuments(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relIds"])?;
    check_master_writable(session.package())?;
    let rel_ids = parse_rel_id_list(map)?;

    if session.is_master_expanded() {
        let state = session.master_expansion_state().clone();
        let mut indices = Vec::with_capacity(rel_ids.len());
        for rid in &rel_ids {
            let pos = state
                .entries
                .iter()
                .position(|e| &e.rel_id == rid)
                .ok_or_else(|| {
                    CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                        "subdocument relationship `{rid}` not found"
                    )))
                })?;
            indices.push(pos);
        }
        for pair in indices.windows(2) {
            if pair[0] + 1 != pair[1] {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "merged subdocuments must be contiguous in document order".to_owned(),
                )));
            }
        }
        let first_idx = indices[0];
        let last_idx = *indices.last().expect("len >= 2");
        for &idx in &indices {
            let entry = &state.entries[idx];
            if entry.locked || entry.os_read_only {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
            let _ = session.sandbox().resolve_write_path(&entry.resolved_path)?;
        }

        let mut extracted_pkgs = Vec::with_capacity(indices.len());
        for &idx in &indices {
            let entry = &state.entries[idx];
            if entry.dirty {
                extracted_pkgs.push(extract_blocks_to_subdocument_package(
                    session.package(),
                    &entry.owned_block_ids,
                    None,
                    Some(&entry.original_package),
                )?);
            } else {
                extracted_pkgs.push(entry.original_package.clone());
            }
        }
        let other_refs: Vec<&OoxmlPackage> = extracted_pkgs[1..].iter().collect();
        let merged_pkg = merge_subdoc_packages(&extracted_pkgs[0], &other_refs, true)?;
        let merged_bytes = merged_pkg.to_bytes()?;
        let base_path = state.entries[first_idx].resolved_path.clone();
        let _ = crate::sandbox::write_atomic_bytes(session.sandbox(), &base_path, &merged_bytes)?;

        // Remove interior boundary breaks between the merged entries, or insert one if none existed
        // so TreePackageStore records a package change aligned with MasterExpansionState undo.
        let mut interior_breaks = Vec::new();
        for (offset, &idx) in indices.iter().enumerate() {
            let e = &state.entries[idx];
            if offset > 0
                && let Some(lid) = e.leading_break_id
            {
                interior_breaks.push(lid);
            }
            if offset + 1 < indices.len()
                && let Some(tid) = e.trailing_break_id
            {
                interior_breaks.push(tid);
            }
        }
        let mut next_pkg = session.package().clone();
        if !interior_breaks.is_empty() {
            let break_set: BTreeSet<NodeId> = interior_breaks.iter().copied().collect();
            let mut main_part = next_pkg.main_part().clone();
            let body_elem =
                super::super::outline::find_body_element(&next_pkg).ok_or_else(|| {
                    CommandError::Rejected(StoreRejection::InvalidOperation(
                        "document body missing".to_owned(),
                    ))
                })?;
            let filtered_children: Vec<OoxmlNode> = body_elem
                .children
                .iter()
                .filter(|n| !n.as_element().is_some_and(|e| break_set.contains(&e.id)))
                .cloned()
                .collect();
            let updated_body = body_elem.with_children(filtered_children);
            let updated_root_children: Vec<OoxmlNode> = main_part
                .root
                .children
                .iter()
                .map(|n| {
                    if n.as_element().is_some_and(|e| e.id == body_elem.id) {
                        OoxmlNode::Element(updated_body.clone())
                    } else {
                        n.clone()
                    }
                })
                .collect();
            main_part.root = main_part.root.with_children(updated_root_children);
            rocx_store::ensure_part(&mut next_pkg, main_part)?;
            rocx_store::validate_package_invariants(&next_pkg)?;
        } else {
            let split_target = state.entries[first_idx]
                .owned_block_ids
                .last()
                .copied()
                .ok_or_else(|| {
                    CommandError::Rejected(StoreRejection::InvalidOperation(
                        "merged base subdocument has no blocks".to_owned(),
                    ))
                })?;
            let body = super::super::outline::find_body_element(&next_pkg).ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(
                    "document body missing".to_owned(),
                ))
            })?;
            let movable_len = super::super::outline::body_movable_len(body);
            let pos = super::super::outline::find_body_child_index(body, movable_len, split_target)
                .unwrap_or(0);
            let (pkg_with_brk, brk_id) = insert_boundary_break_in_cloned_pkg(&next_pkg, pos + 1)?;
            let mut next_state = state;
            next_state.entries[first_idx].owned_block_ids.push(brk_id);
            for &idx in &indices[1..] {
                let absorbed = next_state.entries[idx].owned_block_ids.clone();
                next_state.entries[first_idx]
                    .owned_block_ids
                    .extend(absorbed);
            }
            next_state.entries[first_idx].trailing_break_id =
                next_state.entries[last_idx].trailing_break_id;
            next_state.entries[first_idx].original_package = merged_pkg;
            next_state.entries[first_idx].dirty = false;
            for &idx in indices[1..].iter().rev() {
                let removed = next_state.entries.remove(idx);
                next_state.collapsed_locks.remove(&removed.rel_id);
            }
            session.replace_package_with_master_state(
                pkg_with_brk,
                next_state,
                TransactionOptions::interactive(),
            )?;
            session.invalidate_layout();
            let subdocs = serialize_subdoc_entries(session);
            return Ok((
                true,
                json!({
                    "mergedIntoRelId": rel_ids[0],
                    "removedRelIds": &rel_ids[1..],
                    "count": subdocs.len(),
                    "subDocuments": subdocs,
                }),
            ));
        }

        let mut next_state = state;
        for &idx in &indices[1..] {
            let absorbed = next_state.entries[idx].owned_block_ids.clone();
            next_state.entries[first_idx]
                .owned_block_ids
                .extend(absorbed);
        }
        next_state.entries[first_idx].trailing_break_id =
            next_state.entries[last_idx].trailing_break_id;
        next_state.entries[first_idx].original_package = merged_pkg;
        next_state.entries[first_idx].dirty = false;
        for &idx in indices[1..].iter().rev() {
            let removed = next_state.entries.remove(idx);
            next_state.collapsed_locks.remove(&removed.rel_id);
        }
        session.replace_package_with_master_state(
            next_pkg,
            next_state,
            TransactionOptions::interactive(),
        )?;
        session.invalidate_layout();
        let subdocs = serialize_subdoc_entries(session);
        return Ok((
            true,
            json!({
                "mergedIntoRelId": rel_ids[0],
                "removedRelIds": &rel_ids[1..],
                "count": subdocs.len(),
                "subDocuments": subdocs,
            }),
        ));
    }

    let existing = list_master_subdocs(session.package());
    let mut indices = Vec::with_capacity(rel_ids.len());
    for rid in &rel_ids {
        let pos = existing
            .iter()
            .position(|e| &e.rel_id == rid)
            .ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                    "subdocument relationship `{rid}` not found"
                )))
            })?;
        indices.push(pos);
    }
    for pair in indices.windows(2) {
        if pair[0] + 1 != pair[1] {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "merged subdocuments must be contiguous in document order".to_owned(),
            )));
        }
    }
    for rid in &rel_ids {
        if session.subdoc_lock_state(rid) {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
    }

    let mut ancestors = init_master_ancestors(session);
    let mut total_expanded = package_expanded_bytes(session.package())?;
    let mut loaded = Vec::with_capacity(indices.len());
    for &idx in &indices {
        let item = load_one_subdoc_with_meta(
            session,
            &existing[idx].target_path,
            &mut ancestors,
            &mut total_expanded,
        )?;
        if item.os_read_only {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
        let _ = session.sandbox().resolve_write_path(&item.canon_path)?;
        loaded.push(item);
    }
    let other_refs: Vec<&OoxmlPackage> = loaded[1..].iter().map(|l| &l.pkg).collect();
    let merged_pkg = merge_subdoc_packages(&loaded[0].pkg, &other_refs, true)?;
    let merged_bytes = merged_pkg.to_bytes()?;
    let _ = crate::sandbox::write_atomic_bytes(
        session.sandbox(),
        &loaded[0].canon_path,
        &merged_bytes,
    )?;

    let sel_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(StoryScope::Body, sel_before, |store| {
        for rid in &rel_ids[1..] {
            store.apply_lifecycle_op(
                &LifecycleOp::RemoveSubDocument {
                    rel_id: rid.clone(),
                },
                TransactionOptions::with_history(false),
            )?;
        }
        Ok(((), sel_before))
    })?;
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "mergedIntoRelId": rel_ids[0],
            "removedRelIds": &rel_ids[1..],
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

pub(super) fn exec_master_split_subdocument(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relId", "splitBeforeNodeId", "outputPath"])?;
    check_master_writable(session.package())?;
    if !session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "expand subdocuments before splitting a subdocument".to_owned(),
        )));
    }
    if session.master_expansion_state().entries.len() >= MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document chapter count cannot exceed {MAX_MASTER_SUBDOCS}"
        )));
    }

    let rel_param = opt_str(map, "relId")?.map(str::trim);
    let split_param = opt_node_id(map, "splitBeforeNodeId")?;
    let output_param = opt_str(map, "outputPath")?;

    let target_node = match split_param {
        Some(id) => id,
        None => active_body_block_from_selection(session).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "selection must be inside an expanded subdocument to split".to_owned(),
            ))
        })?,
    };

    let body = super::super::outline::find_body_element(session.package()).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "document body missing".to_owned(),
        ))
    })?;
    let movable_len = super::super::outline::body_movable_len(body);
    let body_block_idx =
        super::super::outline::find_body_child_index(body, movable_len, target_node)
            .ok_or(StoreRejection::NodeNotFound)?;
    let split_block_id = body.children[body_block_idx]
        .as_element()
        .map(|e| e.id)
        .ok_or(StoreRejection::NodeNotFound)?;

    let state = session.master_expansion_state().clone();
    let entry_idx = session
        .owning_subdoc_index_for_node(split_block_id)
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "split target block does not belong to an expanded subdocument".to_owned(),
            ))
        })?;
    let (top_ids, bottom_ids, entry_resolved_path, entry_original_package, heading_hint) = {
        let entry = &state.entries[entry_idx];
        if let Some(expected_rel) = rel_param
            && entry.rel_id != expected_rel
        {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                format!(
                    "split target block belongs to `{}` rather than `{expected_rel}`",
                    entry.rel_id
                ),
            )));
        }
        if entry.locked || entry.os_read_only {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }

        let split_pos = entry
            .owned_block_ids
            .iter()
            .position(|&id| id == split_block_id)
            .ok_or(StoreRejection::NodeNotFound)?;
        if split_pos == 0 {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "splitBeforeNodeId must be an interior block of the subdocument (not the first block)"
                    .to_owned(),
            )));
        }

        (
            entry.owned_block_ids[..split_pos].to_vec(),
            entry.owned_block_ids[split_pos..].to_vec(),
            entry.resolved_path.clone(),
            entry.original_package.clone(),
            block_first_heading_text(body, body_block_idx, body_block_idx + 1),
        )
    };
    let fallback_dir = entry_resolved_path.parent();
    let (second_write_path, second_target_uri) =
        resolve_subdoc_write_target_and_uri(session, output_param, fallback_dir, &heading_hint)?;

    let _ = session.sandbox().resolve_write_path(&entry_resolved_path)?;
    let _ = session.sandbox().resolve_write_path(&second_write_path)?;

    let top_pkg = extract_blocks_to_subdocument_package(
        session.package(),
        &top_ids,
        None,
        Some(&entry_original_package),
    )?;
    let bottom_pkg = extract_blocks_to_subdocument_package(
        session.package(),
        &bottom_ids,
        None,
        Some(&entry_original_package),
    )?;
    let top_bytes = top_pkg.to_bytes()?;
    let bottom_bytes = bottom_pkg.to_bytes()?;

    let _ =
        crate::sandbox::write_atomic_bytes(session.sandbox(), &entry_resolved_path, &top_bytes)?;
    let second_written =
        crate::sandbox::write_atomic_bytes(session.sandbox(), &second_write_path, &bottom_bytes)?;
    let second_canon = std::fs::canonicalize(&second_written).unwrap_or(second_written);

    let (next_pkg, break_id) =
        insert_boundary_break_in_cloned_pkg(session.package(), body_block_idx)?;
    let new_rel_id = allocate_fresh_subdoc_rel_id(session);

    let mut next_state = state;
    let old_trailing = next_state.entries[entry_idx].trailing_break_id;
    next_state.entries[entry_idx].owned_block_ids = top_ids;
    next_state.entries[entry_idx].trailing_break_id = Some(break_id);
    next_state.entries[entry_idx].original_package = top_pkg;
    next_state.entries[entry_idx].dirty = false;

    next_state.entries.insert(
        entry_idx + 1,
        crate::session::ExpandedSubdocState {
            rel_id: new_rel_id.clone(),
            target_path: second_target_uri.clone(),
            resolved_path: second_canon.clone(),
            locked: false,
            os_read_only: false,
            dirty: false,
            original_package: bottom_pkg,
            owned_block_ids: bottom_ids,
            leading_break_id: None,
            trailing_break_id: old_trailing,
        },
    );

    session.replace_package_with_master_state(
        next_pkg,
        next_state,
        TransactionOptions::interactive(),
    )?;
    session.invalidate_layout();
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "firstRelId": session.master_expansion_state().entries[entry_idx].rel_id,
            "newRelId": new_rel_id,
            "targetPath": second_target_uri,
            "resolvedPath": second_canon.to_string_lossy(),
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

pub(super) fn can_master_convert_to_master(
    session: &EditorSession,
) -> super::super::CanExecuteState {
    if package_has_subdocs(session.package()) || session.is_master_expanded() {
        return localized_disabled(session, "disabledReason.alreadyMasterDocument");
    }
    let has_movable_blocks = super::super::outline::find_body_element(session.package())
        .is_some_and(|body| {
            let len = super::super::outline::body_movable_len(body);
            body.children[..len]
                .iter()
                .any(|node| node.as_element().is_some())
        });
    if !has_movable_blocks {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
}

pub(super) fn parse_master_folder_layout(
    raw: Option<&str>,
) -> Result<super::super::master_convert::MasterFolderLayout, CommandError> {
    use super::super::master_convert::MasterFolderLayout;
    match raw.map(str::trim) {
        None | Some("sameFolder") => Ok(MasterFolderLayout::SameFolder),
        Some("allInSubfolder") => Ok(MasterFolderLayout::AllInSubfolder),
        Some("subdocsInSubfolder") => Ok(MasterFolderLayout::SubdocsInSubfolder),
        Some(other) => Err(CommandError::BadRequest(format!(
            "invalid `folderLayout` value `{other}`"
        ))),
    }
}
