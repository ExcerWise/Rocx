use super::{
    BTreeMap, CommandError, CommentService, CommentThread, EditorSession, MarkupFilter,
    MarkupViewMode, OoxmlPackage, Path, ReviewError, RevisionChangeId, RevisionInventory,
    RevisionNavigator, StoreRejection, StoryScope, Value, accept_all_filtered, accept_change_group,
    apply_merge_session_handoff, compare_packages, compare_stats_json,
    encode_optional_merge_base64, find_comment_anchor_paragraph, find_element_in_part,
    find_group_paragraph, import_docx_for_compare, json, merge_packages, merge_stats_json,
    move_selection_to_part_paragraph, obj_or_empty, opt_bool, opt_str, opt_u64,
    parse_compare_options, parse_merge_options, project_final_paragraph_text, read_bounded_file,
    reject_all_filtered, reject_change_group, reject_unknown_keys, req_str, resolve_read_str,
    resolve_write_str, serialize_change_group, serialize_comment_thread, story_part, u32_to_usize,
    validate_comment_id_param, validate_comment_text_param,
};

pub(super) fn exec_next_change(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_step_change(session, params, true)
}

pub(super) fn exec_prev_change(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_step_change(session, params, false)
}

pub(super) fn exec_step_change(
    session: &mut EditorSession,
    params: &Value,
    forward: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let inv = RevisionInventory::scan(session.package())?;
    let filter = session.markup_filter();
    let prev_id = session.active_change_id();
    let sel_before = session.selection().clone();

    let mut nav = RevisionNavigator::with_current(prev_id);
    let target = if forward {
        nav.next(&inv, filter)
    } else {
        nav.prev(&inv, filter)
    }
    .cloned()
    .ok_or_else(|| {
        CommandError::Review(ReviewError::RevisionNotFound("none visible".to_owned()))
    })?;

    session.set_active_change_id(Some(target.group_id));
    if let Some((part_id, para_id)) = find_group_paragraph(session.package(), &target) {
        move_selection_to_part_paragraph(session, &part_id, para_id);
    }

    let changed = prev_id != Some(target.group_id) || session.selection() != &sel_before;
    let color = inv
        .author_colors
        .get(&target.author)
        .copied()
        .unwrap_or_default();
    Ok((
        changed,
        json!({
            "groupId": target.group_id.0,
            "group": serialize_change_group(&target, color.index(), true),
        }),
    ))
}

pub(super) fn exec_accept_change(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_single(session, params, true, false)
}

pub(super) fn exec_accept_and_next(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_single(session, params, true, true)
}

pub(super) fn exec_reject_change(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_single(session, params, false, false)
}

pub(super) fn exec_reject_and_next(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_single(session, params, false, true)
}

pub(super) fn resolve_target_group_id(
    session: &EditorSession,
    inv: &RevisionInventory,
    explicit_gid: Option<RevisionChangeId>,
) -> Result<RevisionChangeId, CommandError> {
    if let Some(gid) = explicit_gid {
        return Ok(gid);
    }
    if let Some(active) = session.active_change_id()
        && inv
            .group(active)
            .is_some_and(|g| g.is_visible(session.markup_filter()))
    {
        return Ok(active);
    }
    inv.next_group(None, session.markup_filter())
        .map(|g| g.group_id)
        .ok_or_else(|| {
            CommandError::Review(ReviewError::RevisionNotFound(
                "no visible changes".to_owned(),
            ))
        })
}

pub(super) fn exec_resolve_single(
    session: &mut EditorSession,
    params: &Value,
    accept: bool,
    advance: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["groupId"])?;
    let explicit_gid = opt_u64(map, "groupId")?.map(RevisionChangeId);

    let filter = session.markup_filter().clone();
    let inv_before = RevisionInventory::scan(session.package())?;
    let target_id = resolve_target_group_id(session, &inv_before, explicit_gid)?;
    let next_candidate = if advance {
        inv_before
            .next_group(Some(target_id), &filter)
            .map(|g| g.group_id)
            .filter(|&id| id != target_id)
    } else {
        None
    };

    let selection_before = Some(session.final_selection_mark());
    let report = session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        let rep = if accept {
            accept_change_group(store, target_id, &filter)?
        } else {
            reject_change_group(store, target_id, &filter)?
        };
        Ok((rep, None))
    })?;

    advance_or_clear_active_change(session, &filter, advance, next_candidate)?;
    Ok((
        report.resolved_groups > 0,
        json!({
            "resolvedGroups": report.resolved_groups,
            "skippedLocked": report.skipped_locked,
            "skippedFiltered": report.skipped_filtered,
            "activeChangeId": session.active_change_id().map(|id| id.0),
        }),
    ))
}

pub(super) fn advance_or_clear_active_change(
    session: &mut EditorSession,
    filter: &MarkupFilter,
    advance: bool,
    next_candidate: Option<RevisionChangeId>,
) -> Result<(), CommandError> {
    if !advance {
        session.clear_stale_review_ids();
        session.normalize_selection_after_mutation();
        return Ok(());
    }
    let inv_after = RevisionInventory::scan(session.package())?;
    let next_group = next_candidate
        .and_then(|id| inv_after.group(id))
        .filter(|g| g.is_visible(filter))
        .or_else(|| inv_after.next_group(None, filter))
        .cloned();
    session.set_active_change_id(next_group.as_ref().map(|g| g.group_id));
    if let Some(next) = next_group
        && let Some((part_id, para_id)) = find_group_paragraph(session.package(), &next)
    {
        move_selection_to_part_paragraph(session, &part_id, para_id);
    } else {
        session.normalize_selection_after_mutation();
    }
    Ok(())
}

pub(super) fn exec_accept_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_all(session, params, true)
}

pub(super) fn exec_reject_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_resolve_all(session, params, false)
}

pub(super) fn exec_resolve_all(
    session: &mut EditorSession,
    params: &Value,
    accept: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let filter = session.markup_filter().clone();
    let selection_before = Some(session.final_selection_mark());
    let report = session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        let rep = if accept {
            accept_all_filtered(store, &filter)?
        } else {
            reject_all_filtered(store, &filter)?
        };
        Ok((rep, None))
    })?;

    session.clear_stale_review_ids();
    session.normalize_selection_after_mutation();
    Ok((
        report.resolved_groups > 0,
        json!({
            "resolvedGroups": report.resolved_groups,
            "skippedLocked": report.skipped_locked,
            "skippedFiltered": report.skipped_filtered,
            "activeChangeId": session.active_change_id().map(|id| id.0),
        }),
    ))
}

pub(super) fn exec_toggle_reviewing_pane(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["open"])?;
    let prev = session.reviewing_pane_open();
    let next = opt_bool(map, "open")?.unwrap_or(!prev);
    session.set_reviewing_pane_open(next);
    Ok((prev != next, json!({ "open": next })))
}

pub(super) fn exec_list_changes(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let inv = RevisionInventory::scan(session.package())?;
    let filter = session.markup_filter();
    let changes: Vec<Value> = inv
        .groups
        .iter()
        .map(|g| {
            let color = inv
                .author_colors
                .get(&g.author)
                .copied()
                .unwrap_or_default();
            serialize_change_group(g, color.index(), g.is_visible(filter))
        })
        .collect();
    let author_colors: BTreeMap<&str, u8> = inv
        .author_colors
        .iter()
        .map(|(k, v)| (k.as_str(), v.index()))
        .collect();
    Ok((
        false,
        json!({
            "changes": changes,
            "reviewers": inv.reviewers,
            "authorColors": author_colors,
            "activeChangeId": session.active_change_id().map(|id| id.0),
        }),
    ))
}

pub(super) fn exec_comment_create(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["text"])?;
    let text = req_str(map, "text")?;
    validate_comment_text_param(text)?;

    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let part_id = ordered.start.part_id.clone();
    let para_id = ordered.start.paragraph_id;
    let (start_final, end_final) = resolve_comment_final_span(session, &story, &ordered)?;

    let cfg = session.authoring_config();
    let selection_before = Some(session.final_selection_mark());
    let comment_id = session.with_atomic_package_undo(story, selection_before, |store| {
        let cid = CommentService::create_comment(
            store,
            &part_id,
            para_id,
            start_final,
            end_final,
            text,
            &cfg,
        )?;
        Ok((cid, None))
    })?;
    session.set_active_comment_id(Some(comment_id.clone()));
    if session.markup_mode() == MarkupViewMode::NoMarkup {
        session.set_markup_mode(MarkupViewMode::SimpleMarkup);
    }
    Ok((true, json!({ "commentId": comment_id })))
}

pub(super) fn resolve_comment_final_span(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &crate::selection::OrderedSelection,
) -> Result<(usize, usize), CommandError> {
    let para_id = ordered.start.paragraph_id;
    let start_proj = u32_to_usize(ordered.start.utf16_offset);
    if para_id == ordered.end.paragraph_id {
        let end_proj = u32_to_usize(ordered.end.utf16_offset);
        if start_proj < end_proj {
            let ranges = session.projected_to_final_ranges(story, para_id, start_proj, end_proj);
            if let (Some(first), Some(last)) = (ranges.first(), ranges.last()) {
                return Ok((first.0, last.1.max(first.0)));
            }
        }
        let start = session.projected_to_final_caret(story, para_id, start_proj);
        let end = session
            .projected_to_final_caret(story, para_id, end_proj)
            .max(start);
        return Ok((start, end));
    }
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let para = find_element_in_part(part, para_id).ok_or(StoreRejection::NodeNotFound)?;
    let final_len = project_final_paragraph_text(para).encode_utf16().count();
    let proj_len = session.project_paragraph_text(para).encode_utf16().count();
    let start = if start_proj < proj_len {
        let ranges = session.projected_to_final_ranges(story, para_id, start_proj, proj_len);
        ranges.first().map_or_else(
            || session.projected_to_final_after(story, para_id, start_proj),
            |r| r.0,
        )
    } else {
        session.projected_to_final_after(story, para_id, start_proj)
    };
    Ok((start, final_len.max(start)))
}

pub(super) fn exec_comment_reply(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["parentCommentId", "text"])?;
    let parent_id = req_str(map, "parentCommentId")?;
    validate_comment_id_param(parent_id, "parentCommentId")?;
    let text = req_str(map, "text")?;
    validate_comment_text_param(text)?;

    let cfg = session.authoring_config();
    let selection_before = Some(session.final_selection_mark());
    let reply_id =
        session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
            let rid = CommentService::reply_to_comment(store, parent_id, text, &cfg)?;
            Ok((rid, None))
        })?;
    session.set_active_comment_id(Some(reply_id.clone()));
    Ok((
        true,
        json!({ "commentId": reply_id, "parentCommentId": parent_id }),
    ))
}

pub(super) fn exec_comment_edit(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["commentId", "text"])?;
    let comment_id = req_str(map, "commentId")?;
    validate_comment_id_param(comment_id, "commentId")?;
    let text = req_str(map, "text")?;
    validate_comment_text_param(text)?;

    let selection_before = Some(session.final_selection_mark());
    let rev_before = session.store().revision();
    session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        CommentService::edit_comment(store, comment_id, text)?;
        Ok(((), None))
    })?;
    let changed = session.store().revision() != rev_before;
    Ok((changed, json!({ "commentId": comment_id })))
}

pub(super) fn exec_comment_resolve(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_comment_set_done(session, params, true)
}

pub(super) fn exec_comment_reopen(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_comment_set_done(session, params, false)
}

pub(super) fn exec_comment_set_done(
    session: &mut EditorSession,
    params: &Value,
    done: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["commentId"])?;
    let comment_id = req_str(map, "commentId")?;
    validate_comment_id_param(comment_id, "commentId")?;
    let selection_before = Some(session.final_selection_mark());
    let rev_before = session.store().revision();
    session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        CommentService::set_thread_done(store, comment_id, done)?;
        Ok(((), None))
    })?;
    let changed = session.store().revision() != rev_before;
    Ok((changed, json!({ "commentId": comment_id, "done": done })))
}

pub(super) fn exec_comment_delete(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["commentId"])?;
    let comment_id = req_str(map, "commentId")?;
    validate_comment_id_param(comment_id, "commentId")?;
    let selection_before = Some(session.final_selection_mark());
    let rev_before = session.store().revision();
    session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        CommentService::delete_comment_or_thread(store, comment_id)?;
        Ok(((), None))
    })?;
    session.clear_stale_review_ids();
    session.normalize_selection_after_mutation();
    let changed = session.store().revision() != rev_before;
    Ok((
        changed,
        json!({
            "commentId": comment_id,
            "activeCommentId": session.active_comment_id(),
        }),
    ))
}

pub(super) fn exec_comment_next(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_step_comment(session, params, true)
}

pub(super) fn exec_comment_prev(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_step_comment(session, params, false)
}

pub(super) fn exec_step_comment(
    session: &mut EditorSession,
    params: &Value,
    forward: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let layout_opt = session.cached_layout().cloned();
    let threads = CommentService::list_threads(session.package(), layout_opt.as_deref())?;
    if threads.is_empty() {
        return Err(CommandError::Review(ReviewError::CommentNotFound(
            "no comments in document".to_owned(),
        )));
    }

    let prev_id = session.active_comment_id().map(str::to_owned);
    let sel_before = session.selection().clone();
    let next_idx = pick_next_thread_index(&threads, prev_id.as_deref(), forward);
    let target = &threads[next_idx];
    session.set_active_comment_id(Some(target.root.id.clone()));

    if let Some((part_id, para_id)) = find_comment_anchor_paragraph(
        session.package(),
        &target.root.id,
        target.anchored_part.as_ref(),
    ) {
        move_selection_to_part_paragraph(session, &part_id, para_id);
    }

    let changed =
        prev_id.as_deref() != Some(target.root.id.as_str()) || session.selection() != &sel_before;
    Ok((
        changed,
        json!({
            "commentId": target.root.id,
            "thread": serialize_comment_thread(target),
        }),
    ))
}

pub(super) fn pick_next_thread_index(
    threads: &[CommentThread],
    active: Option<&str>,
    forward: bool,
) -> usize {
    let current_idx = active.and_then(|cur| {
        threads
            .iter()
            .position(|t| t.root.id == cur || t.replies.iter().any(|r| r.id == cur))
    });
    match (current_idx, forward) {
        (None, true) => 0,
        (None, false) => threads.len() - 1,
        (Some(idx), true) => (idx + 1) % threads.len(),
        (Some(idx), false) => {
            if idx == 0 {
                threads.len() - 1
            } else {
                idx - 1
            }
        }
    }
}

pub(super) fn exec_comment_toggle_pane(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["open"])?;
    let prev = session.comments_pane_open();
    let next = opt_bool(map, "open")?.unwrap_or(!prev);
    session.set_comments_pane_open(next);
    Ok((prev != next, json!({ "open": next })))
}

pub(super) fn exec_comment_list_threads(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let layout = session.ensure_layout_arc()?;
    let threads = CommentService::list_threads(session.package(), Some(&layout))?;
    let serialized: Vec<Value> = threads.iter().map(serialize_comment_thread).collect();
    Ok((
        false,
        json!({
            "threads": serialized,
            "activeCommentId": session.active_comment_id(),
        }),
    ))
}

pub(super) fn exec_compare_documents(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "originalPath",
            "revisedPath",
            "author",
            "compareFormatting",
            "compareTables",
            "compareHeadersFooters",
            "compareNotes",
            "outputPath",
        ],
    )?;
    let raw_orig = req_str(map, "originalPath")?;
    let raw_rev = req_str(map, "revisedPath")?;
    let opts = parse_compare_options(session, map)?;
    let raw_out = opt_str(map, "outputPath")?;

    let orig_path = resolve_read_str(session, raw_orig)?;
    let rev_path = resolve_read_str(session, raw_rev)?;
    if let Some(out_str) = raw_out {
        let _ = resolve_write_str(session, out_str)?;
    }

    let limits = *session.resource_limits();
    let orig_bytes = read_bounded_file(&orig_path, limits.max_package_bytes)?;
    let rev_bytes = read_bounded_file(&rev_path, limits.max_package_bytes)?;
    let orig_pkg = import_docx_for_compare(session, &orig_path, &orig_bytes, limits)?;
    let rev_pkg = import_docx_for_compare(session, &rev_path, &rev_bytes, limits)?;

    let outcome = compare_packages(&orig_pkg, &rev_pkg, &opts)?;
    let written_path = if let Some(out_str) = raw_out {
        let out_bytes = outcome.package.to_bytes()?;
        Some(super::super::io_ops::write_document_bytes(
            session.sandbox(),
            Path::new(out_str.trim()),
            &out_bytes,
        )?)
    } else {
        None
    };

    session.set_pending_compare_package(Some(outcome.package));
    Ok((
        false,
        compare_stats_json(&outcome.stats, written_path.as_deref()),
    ))
}

pub(super) fn exec_compare_merge_3way(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "basePath",
            "oursPath",
            "theirsPath",
            "outputPath",
            "conflictPolicy",
            "oursAuthor",
            "theirsAuthor",
            "compareFormatting",
            "compareTables",
            "compareHeadersFooters",
            "compareNotes",
            "mergeComments",
            "returnBase64",
            "activatePreview",
        ],
    )?;
    let base_path = resolve_read_str(session, req_str(map, "basePath")?)?;
    let ours_path = resolve_read_str(session, req_str(map, "oursPath")?)?;
    let theirs_path = resolve_read_str(session, req_str(map, "theirsPath")?)?;
    let raw_out = opt_str(map, "outputPath")?;
    if let Some(out_str) = raw_out {
        let _ = resolve_write_str(session, out_str)?;
    }

    let opts = parse_merge_options(session, map)?;
    let return_base64 = opt_bool(map, "returnBase64")?.unwrap_or(raw_out.is_none());
    let activate_preview = opt_bool(map, "activatePreview")?.unwrap_or(false);

    let limits = *session.resource_limits();
    let base_pkg = load_docx_for_compare(session, &base_path, limits)?;
    let ours_pkg = load_docx_for_compare(session, &ours_path, limits)?;
    let theirs_pkg = load_docx_for_compare(session, &theirs_path, limits)?;

    let outcome = merge_packages(&base_pkg, &ours_pkg, &theirs_pkg, &opts)?;
    let need_bytes = raw_out.is_some() || return_base64;
    let merged_bytes = if need_bytes {
        Some(outcome.package.to_bytes()?)
    } else {
        None
    };

    let written_path = if let (Some(out_str), Some(bytes)) = (raw_out, merged_bytes.as_deref()) {
        Some(super::super::io_ops::write_document_bytes(
            session.sandbox(),
            Path::new(out_str.trim()),
            bytes,
        )?)
    } else {
        None
    };

    let docx_base64 = encode_optional_merge_base64(return_base64, merged_bytes.as_deref())?;
    let changed = apply_merge_session_handoff(
        session,
        outcome.package,
        written_path.as_deref(),
        activate_preview,
    )?;

    Ok((
        changed,
        merge_stats_json(
            &outcome.stats,
            opts.conflict_policy,
            written_path.as_deref(),
            docx_base64,
            activate_preview,
        ),
    ))
}

pub(super) fn load_docx_for_compare(
    session: &EditorSession,
    path: &Path,
    limits: rocx_contracts::ResourceLimits,
) -> Result<OoxmlPackage, CommandError> {
    let bytes = read_bounded_file(path, limits.max_package_bytes)?;
    import_docx_for_compare(session, path, &bytes, limits)
}

impl EditorSession {
    /// Diagnoses a failed merge using the same read limits and format checks as merge.
    pub fn check_merge_input(&self, path: &str) -> Result<(), CommandError> {
        let resolved = resolve_read_str(self, path)?;
        load_docx_for_compare(self, &resolved, *self.resource_limits()).map(|_| ())
    }
}
