use super::{
    CanExecuteState, CaretPosition, CommandError, Cow, DEFAULT_QUERY_OUTLINE_ENTRIES,
    DEFAULT_QUERY_TABLE_CELLS, DEFAULT_QUERY_TABLES, DEFAULT_QUERY_TEXT_CHARS, DocumentSelection,
    EditorSession, MAX_QUERY_OUTLINE_ENTRIES, MAX_QUERY_RESPONSE_BYTES, MAX_QUERY_TABLE_CELLS,
    MAX_QUERY_TABLES, MAX_QUERY_TEXT_CHARS, MAX_SELECTED_TEXT_CHARS, Map, MarkupFilter,
    MarkupViewMode, NodeId, NoteKind, OoxmlPackage, OoxmlPart, PartId, PartIndex,
    QUERY_ENVELOPE_RESERVE_BYTES, QueryProjCtx, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, StoryScope, TEXT_ENVELOPE_RESERVE_BYTES, TablesBudget,
    TargetMode, TextCapState, Value, append_projected_table, block_del_context_indexed,
    build_cascade, build_style_heading_fallbacks, builtin_registry, collect_cell_summary,
    enabled_state, find_element_with_index, json, markup_mode_str, obj_or_empty, opt_node_id,
    opt_str, opt_u64, opt_usize, project_paragraph_text_in_context, reject_unknown_keys, req_str,
    resolve_internal_target, resolve_para_for_mode, resolve_paragraph_heading_level,
    slice_utf16_span,
};

pub(super) fn can_always(_session: &EditorSession) -> CanExecuteState {
    enabled_state(false)
}

pub(super) fn parse_opt_story_scope(
    map: &Map<String, Value>,
    key: &str,
) -> Result<Option<StoryScope>, CommandError> {
    let Some(raw) = map.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    serde_json::from_value::<StoryScope>(raw.clone())
        .map(Some)
        .map_err(|err| CommandError::BadRequest(format!("invalid `{key}`: {err}")))
}

pub(super) fn resolve_story<'a>(
    session: &'a EditorSession,
    scope: &StoryScope,
) -> Result<(PartId, &'a OoxmlPart, Cow<'a, PartIndex>), CommandError> {
    let pkg = session.package();
    let part_id = resolve_validated_story_part_id(pkg, scope)?;
    let part = pkg
        .part(&part_id)
        .ok_or_else(|| CommandError::BadRequest(format!("story part `{part_id}` not found")))?;
    let index = match session.store().open_story(scope) {
        Some(story_store) if story_store.target_part_id() == &part_id => {
            Cow::Borrowed(story_store.index())
        }
        _ => Cow::Owned(PartIndex::build(part)),
    };
    Ok((part_id, part, index))
}

pub(super) fn resolve_validated_story_part_id(
    pkg: &OoxmlPackage,
    scope: &StoryScope,
) -> Result<PartId, CommandError> {
    let main_id = pkg.main_part_id();
    match scope {
        StoryScope::Body => Ok(main_id.clone()),
        StoryScope::HeaderFooter { rel_id } => {
            let rel = pkg
                .relationships()
                .find_by_id(Some(main_id), rel_id)
                .ok_or_else(|| {
                    CommandError::BadRequest(format!(
                        "unknown header/footer relationship `{rel_id}`"
                    ))
                })?;
            if rel.target_mode != TargetMode::Internal
                || (rel.rel_type != REL_TYPE_HEADER && rel.rel_type != REL_TYPE_FOOTER)
            {
                return Err(CommandError::BadRequest(format!(
                    "relationship `{rel_id}` is not a header or footer story"
                )));
            }
            resolve_internal_target(Some(main_id), &rel.raw_target)
                .map_err(|err| CommandError::BadRequest(format!("invalid story target: {err}")))
        }
        StoryScope::NotesPart { note_kind } => {
            let expected_rel = match note_kind {
                NoteKind::Footnote => REL_TYPE_FOOTNOTES,
                NoteKind::Endnote => REL_TYPE_ENDNOTES,
            };
            if let Some(rel) = pkg
                .relationships()
                .find_by_type(Some(main_id), expected_rel)
                && rel.target_mode == TargetMode::Internal
                && let Some(target) = &rel.resolved_target
                && pkg.part(target).is_some()
            {
                return Ok(target.clone());
            }
            let fallback = match note_kind {
                NoteKind::Footnote => "word/footnotes.xml",
                NoteKind::Endnote => "word/endnotes.xml",
            };
            PartId::new(fallback)
                .map_err(|err| CommandError::BadRequest(format!("invalid notes part: {err}")))
        }
        StoryScope::Comments => PartId::new("word/comments.xml")
            .map_err(|err| CommandError::BadRequest(format!("invalid comments part: {err}"))),
    }
}

pub(super) fn exec_doc_get_text(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["story", "maxChars"])?;
    let story = parse_opt_story_scope(map, "story")?.unwrap_or(StoryScope::Body);
    let max_chars = opt_usize(map, "maxChars")?
        .unwrap_or(DEFAULT_QUERY_TEXT_CHARS)
        .min(MAX_QUERY_TEXT_CHARS);

    let (_, part, index) = resolve_story(session, &story)?;
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let mut text = String::new();
    let mut total_chars = 0usize;
    let mut emitted_any = false;
    let mut cap = TextCapState::new(
        max_chars,
        MAX_QUERY_RESPONSE_BYTES.saturating_sub(TEXT_ENVELOPE_RESERVE_BYTES),
    );

    for &pid in index.paragraphs() {
        let ctx = block_del_context_indexed(part, &index, pid, mode, filter);
        if !ctx.visible {
            continue;
        }
        let Some(para) = find_element_with_index(part, &index, pid) else {
            continue;
        };
        if emitted_any {
            total_chars = total_chars.saturating_add(1);
            append_newline_capped(&mut text, &mut cap);
        }
        emitted_any = true;
        let para_text = project_paragraph_text_in_context(para, mode, filter, ctx);
        total_chars = total_chars.saturating_add(para_text.chars().count());
        if !cap.truncated {
            append_capped_text(&mut text, &para_text, &mut cap);
        }
    }

    Ok((
        false,
        json!({
            "text": text,
            "totalChars": total_chars,
            "returnedChars": cap.chars,
            "truncated": cap.truncated,
            "markupMode": markup_mode_str(mode),
        }),
    ))
}

pub(super) fn exec_doc_get_tables(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["offset", "limit", "maxCellsPerTable"])?;
    let offset = opt_usize(map, "offset")?.unwrap_or(0);
    let limit = opt_usize(map, "limit")?
        .unwrap_or(DEFAULT_QUERY_TABLES)
        .min(MAX_QUERY_TABLES);
    let max_cells_per_table = opt_usize(map, "maxCellsPerTable")?
        .unwrap_or(DEFAULT_QUERY_TABLE_CELLS)
        .min(MAX_QUERY_TABLE_CELLS);

    let main_part = session.package().main_part();
    let body_index = session.store().body().index();
    let all_tables = body_index.tables();
    let total_tables = all_tables.len();
    let start = offset.min(total_tables);
    let end = start.saturating_add(limit).min(total_tables);
    let mut truncated = end < total_tables;

    let proj_ctx = QueryProjCtx {
        part: main_part,
        index: body_index,
        mode: session.markup_mode(),
        filter: session.markup_filter(),
    };

    let mut tables = Vec::with_capacity(end.saturating_sub(start));
    let mut budget = TablesBudget {
        remaining_cells: MAX_QUERY_TABLE_CELLS,
        used_bytes: QUERY_ENVELOPE_RESERVE_BYTES,
        per_table_max_cells: max_cells_per_table,
    };
    for (local_i, &tbl_id) in all_tables[start..end].iter().enumerate() {
        let Some(tbl_elem) = find_element_with_index(main_part, body_index, tbl_id) else {
            continue;
        };
        if !append_projected_table(
            &mut tables,
            tbl_elem,
            start + local_i,
            &proj_ctx,
            &mut budget,
        ) {
            truncated = true;
            break;
        }
    }

    Ok((
        false,
        json!({
            "tables": tables,
            "totalTables": total_tables,
            "offset": offset,
            "limit": limit,
            "truncated": truncated,
        }),
    ))
}

pub(super) fn exec_doc_get_outline(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["maxEntries"])?;
    let max_entries = opt_usize(map, "maxEntries")?
        .unwrap_or(DEFAULT_QUERY_OUTLINE_ENTRIES)
        .min(MAX_QUERY_OUTLINE_ENTRIES);

    let main_part = session.package().main_part();
    let body_index = session.store().body().index();
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let cascade = build_cascade(session);
    let heading_fallbacks = build_style_heading_fallbacks(session.package());

    let mut entries = Vec::new();
    let mut total_entries = 0usize;
    let mut truncated = false;
    let mut used_bytes = QUERY_ENVELOPE_RESERVE_BYTES;
    let mut stopped_adding = false;

    for (p_idx, &pid) in body_index.paragraphs().iter().enumerate() {
        let ctx = block_del_context_indexed(main_part, body_index, pid, mode, filter);
        if !ctx.visible {
            continue;
        }
        let Some(para) = find_element_with_index(main_part, body_index, pid) else {
            continue;
        };
        let para_style = resolve_para_for_mode(&cascade, para, mode);
        let Some(level) = resolve_paragraph_heading_level(para, &para_style, &heading_fallbacks)
        else {
            continue;
        };
        total_entries += 1;
        if stopped_adding || entries.len() >= max_entries {
            truncated = true;
            continue;
        }
        let text = project_paragraph_text_in_context(para, mode, filter, ctx);
        if push_bounded_outline_entry(&mut entries, p_idx, pid, level, text, &mut used_bytes) {
            truncated = true;
            stopped_adding = true;
        }
    }

    Ok((
        false,
        json!({
            "entries": entries,
            "totalEntries": total_entries,
            "truncated": truncated,
        }),
    ))
}

pub(super) fn push_bounded_outline_entry(
    entries: &mut Vec<Value>,
    p_idx: usize,
    pid: NodeId,
    level: u8,
    text: String,
    used_bytes: &mut usize,
) -> bool {
    let mut entry = json!({
        "paragraphIndex": p_idx,
        "nodeId": pid.0,
        "level": level,
        "text": text,
    });
    let sep = usize::from(!entries.is_empty());
    let entry_bytes = serialized_json_bytes(&entry).saturating_add(sep);
    if used_bytes.saturating_add(entry_bytes) <= MAX_QUERY_RESPONSE_BYTES {
        *used_bytes = used_bytes.saturating_add(entry_bytes);
        entries.push(entry);
        return false;
    }
    if entries.is_empty() {
        let remaining = MAX_QUERY_RESPONSE_BYTES
            .saturating_sub(*used_bytes)
            .saturating_sub(160);
        if let Value::Object(ref mut obj) = entry
            && let Some(Value::String(s)) = obj.get("text")
        {
            let clipped = truncate_to_json_bytes(s, remaining);
            obj.insert("text".to_owned(), Value::String(clipped));
        }
        *used_bytes = MAX_QUERY_RESPONSE_BYTES;
        entries.push(entry);
    }
    true
}

pub(super) fn exec_doc_get_selection(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;

    let sel = session.selection();
    let story = sel.story();
    let resolved = resolve_story(session, story).ok();
    let anchor = sel.anchor();
    let focus = sel.focus();

    let anchor_idx = resolved
        .as_ref()
        .and_then(|(_, _, idx)| idx.paragraph_ordinal(anchor.paragraph_id));
    let focus_idx = resolved
        .as_ref()
        .and_then(|(_, _, idx)| idx.paragraph_ordinal(focus.paragraph_id));

    let (selected_text, text_truncated) = match resolved.as_ref() {
        Some((_, part, idx)) => extract_selection_text(session, sel, part, idx),
        None => (String::new(), false),
    };

    Ok((
        false,
        json!({
            "story": story,
            "partId": sel.part_id().as_str(),
            "isCollapsed": sel.is_collapsed(),
            "anchorParagraphId": anchor.paragraph_id.0,
            "anchorParagraphIndex": anchor_idx,
            "anchorOffset": anchor.utf16_offset,
            "focusParagraphId": focus.paragraph_id.0,
            "focusParagraphIndex": focus_idx,
            "focusOffset": focus.utf16_offset,
            "selectedText": selected_text,
            "textTruncated": text_truncated,
        }),
    ))
}

pub(super) fn exec_doc_set_selection(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "story",
            "paragraphIndex",
            "nodeId",
            "anchorOffset",
            "focusParagraphIndex",
            "focusNodeId",
            "focusOffset",
        ],
    )?;

    let anchor_para_idx_arg = opt_usize(map, "paragraphIndex")?;
    let anchor_node_id_arg = opt_node_id(map, "nodeId")?;
    if anchor_para_idx_arg.is_some() && anchor_node_id_arg.is_some() {
        return Err(CommandError::BadRequest(
            "`paragraphIndex` and `nodeId` are mutually exclusive".to_owned(),
        ));
    }

    let focus_para_idx_arg = opt_usize(map, "focusParagraphIndex")?;
    let focus_node_id_arg = opt_node_id(map, "focusNodeId")?;
    if focus_para_idx_arg.is_some() && focus_node_id_arg.is_some() {
        return Err(CommandError::BadRequest(
            "`focusParagraphIndex` and `focusNodeId` are mutually exclusive".to_owned(),
        ));
    }

    let raw_anchor_off = opt_u64(map, "anchorOffset")?
        .map(|v| u32::try_from(v).unwrap_or(u32::MAX))
        .unwrap_or(0);
    let raw_focus_off_opt =
        opt_u64(map, "focusOffset")?.map(|v| u32::try_from(v).unwrap_or(u32::MAX));

    let story =
        parse_opt_story_scope(map, "story")?.unwrap_or_else(|| session.selection().story().clone());
    let (part_id, next_sel) = {
        let (part_id, part, index) = resolve_story(session, &story)?;
        let paras = index.paragraphs();
        if paras.is_empty() {
            return Err(CommandError::BadRequest(
                "target story contains no paragraphs".to_owned(),
            ));
        }

        let current_anchor = session.selection().anchor().paragraph_id;
        let same_story = &story == session.selection().story();
        let default_anchor_pid = if same_story && index.paragraph_ordinal(current_anchor).is_some()
        {
            current_anchor
        } else {
            paras[0]
        };

        let proj_ctx = QueryProjCtx {
            part,
            index: &index,
            mode: session.markup_mode(),
            filter: session.markup_filter(),
        };
        let anchor_pid = resolve_target_paragraph_id(
            &index,
            anchor_para_idx_arg,
            anchor_node_id_arg,
            default_anchor_pid,
        )?;
        let anchor_off = clamp_paragraph_utf16_offset(&proj_ctx, anchor_pid, raw_anchor_off);

        let (focus_pid, focus_off) = if focus_para_idx_arg.is_some() || focus_node_id_arg.is_some()
        {
            let f_pid = resolve_target_paragraph_id(
                &index,
                focus_para_idx_arg,
                focus_node_id_arg,
                anchor_pid,
            )?;
            let f_off =
                clamp_paragraph_utf16_offset(&proj_ctx, f_pid, raw_focus_off_opt.unwrap_or(0));
            (f_pid, f_off)
        } else if let Some(raw_focus_off) = raw_focus_off_opt {
            let f_off = clamp_paragraph_utf16_offset(&proj_ctx, anchor_pid, raw_focus_off);
            (anchor_pid, f_off)
        } else {
            (anchor_pid, anchor_off)
        };

        let sel = DocumentSelection::new(
            story.clone(),
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: anchor_pid,
                utf16_offset: anchor_off,
            },
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: focus_pid,
                utf16_offset: focus_off,
            },
        )?;
        (part_id, sel)
    };

    let before = session.selection().clone();
    session.set_selection(next_sel)?;
    let after = session.selection();
    let changed = after != &before;

    let (_, _, final_index) = resolve_story(session, &story)?;
    let anchor_pos = after.anchor();
    let focus_pos = after.focus();
    let anchor_index = final_index.paragraph_ordinal(anchor_pos.paragraph_id);
    let focus_index = final_index.paragraph_ordinal(focus_pos.paragraph_id);

    Ok((
        changed,
        json!({
            "isCollapsed": after.is_collapsed(),
            "story": after.story(),
            "partId": part_id.as_str(),
            "anchorParagraphId": anchor_pos.paragraph_id.0,
            "anchorParagraphIndex": anchor_index,
            "anchorOffset": anchor_pos.utf16_offset,
            "focusParagraphId": focus_pos.paragraph_id.0,
            "focusParagraphIndex": focus_index,
            "focusOffset": focus_pos.utf16_offset,
        }),
    ))
}

pub(super) fn exec_doc_list_commands(
    _session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["prefix"])?;
    let prefix = opt_str(map, "prefix")?;

    let commands: Vec<Value> = builtin_registry()
        .iter_meta()
        .filter(|meta| prefix.is_none_or(|p| meta.id.starts_with(p)))
        .map(|meta| {
            json!({
                "id": meta.id,
                "mutatesDocument": meta.mutates_document,
                "blocksUnderTrackRevisions": meta.blocks_under_track_revisions,
            })
        })
        .collect();
    let total = commands.len();

    Ok((
        false,
        json!({
            "commands": commands,
            "total": total,
        }),
    ))
}

pub(super) fn exec_font_capabilities(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["family"])?;
    let family = req_str(map, "family")?.trim();
    if family.is_empty() {
        return Err(CommandError::BadRequest(
            "missing required non-empty `family` string".to_owned(),
        ));
    }
    let caps = session.fonts().inspect_font_capabilities(family);
    let data = serde_json::to_value(caps)
        .map_err(|e| CommandError::BadRequest(format!("serialize font capabilities: {e}")))?;
    Ok((false, data))
}

pub(super) fn resolve_target_paragraph_id(
    index: &PartIndex,
    para_idx: Option<usize>,
    node_id: Option<NodeId>,
    default_pid: NodeId,
) -> Result<NodeId, CommandError> {
    if let Some(idx) = para_idx {
        return index.paragraphs().get(idx).copied().ok_or_else(|| {
            CommandError::BadRequest(format!(
                "paragraphIndex {idx} out of range (0..{})",
                index.paragraphs().len()
            ))
        });
    }
    if let Some(nid) = node_id {
        if index.paragraph_ordinal(nid).is_some() {
            return Ok(nid);
        }
        return Err(CommandError::BadRequest(format!(
            "paragraph nodeId {} not found in story",
            nid.0
        )));
    }
    Ok(default_pid)
}

pub(super) fn clamp_paragraph_utf16_offset(
    ctx: &QueryProjCtx<'_>,
    pid: NodeId,
    raw_offset: u32,
) -> u32 {
    let Some(para) = find_element_with_index(ctx.part, ctx.index, pid) else {
        return 0;
    };
    let del_ctx = block_del_context_indexed(ctx.part, ctx.index, pid, ctx.mode, ctx.filter);
    let text = project_paragraph_text_in_context(para, ctx.mode, ctx.filter, del_ctx);
    DocumentSelection::clamp_utf16_to_valid_boundary(&text, raw_offset)
}

pub(super) fn json_escaped_char_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\x08' | '\x0C' | '\n' | '\r' | '\t' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

pub(super) fn serialized_json_bytes(val: &Value) -> usize {
    serde_json::to_vec(val).map_or(usize::MAX, |buf| buf.len())
}

pub(super) fn truncate_to_json_bytes(text: &str, max_json_bytes: usize) -> String {
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let ch_bytes = json_escaped_char_len(ch);
        if used.saturating_add(ch_bytes) > max_json_bytes {
            break;
        }
        out.push(ch);
        used = used.saturating_add(ch_bytes);
    }
    out
}

pub(super) fn append_newline_capped(out: &mut String, cap: &mut TextCapState) -> bool {
    if cap.truncated
        || cap.chars >= cap.max_chars
        || cap.json_bytes.saturating_add(2) > cap.max_json_bytes
    {
        cap.truncated = true;
        return true;
    }
    out.push('\n');
    cap.chars += 1;
    cap.json_bytes += 2;
    false
}

pub(super) fn append_capped_text(out: &mut String, text: &str, cap: &mut TextCapState) -> bool {
    for ch in text.chars() {
        let ch_bytes = json_escaped_char_len(ch);
        if cap.chars >= cap.max_chars
            || cap.json_bytes.saturating_add(ch_bytes) > cap.max_json_bytes
        {
            cap.truncated = true;
            return true;
        }
        out.push(ch);
        cap.chars += 1;
        cap.json_bytes += ch_bytes;
    }
    false
}

pub(super) fn clip_runs_array_to_budget(obj: &mut Map<String, Value>, budget: usize) {
    let Some(Value::Array(runs)) = obj.get("runs") else {
        return;
    };
    let text_json_bytes: usize = obj
        .get("text")
        .and_then(Value::as_str)
        .map_or(0, |s| s.chars().map(json_escaped_char_len).sum());
    let mut running = 256usize.saturating_add(text_json_bytes);
    let mut kept = Vec::new();
    for run in runs {
        let run_bytes = serialized_json_bytes(run).saturating_add(usize::from(!kept.is_empty()));
        if running.saturating_add(run_bytes) <= budget {
            running = running.saturating_add(run_bytes);
            kept.push(run.clone());
            continue;
        }
        if kept.is_empty() {
            kept.push(clip_single_run_to_budget(
                run,
                budget.saturating_sub(running),
            ));
        }
        break;
    }
    obj.insert("runs".to_owned(), Value::Array(kept));
}

pub(super) fn clip_single_run_to_budget(run: &Value, remaining: usize) -> Value {
    let mut cloned = run.clone();
    if let Value::Object(ref mut obj) = cloned {
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        let text_budget = remaining.saturating_sub(192);
        obj.insert(
            "text".to_owned(),
            Value::String(truncate_to_json_bytes(&text, text_budget)),
        );
    }
    cloned
}

pub(super) fn extract_selection_text(
    session: &EditorSession,
    sel: &DocumentSelection,
    part: &OoxmlPart,
    index: &PartIndex,
) -> (String, bool) {
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    if sel.is_caret_collapsed() {
        if !sel.table_cells().is_empty() {
            return extract_cell_selection_text(part, index, sel.table_cells(), mode, filter);
        }
        return (String::new(), false);
    }

    let ordered = session.ordered_selection();
    let Some(start_ord) = index.paragraph_ordinal(ordered.start.paragraph_id) else {
        return (String::new(), false);
    };
    let Some(end_ord) = index.paragraph_ordinal(ordered.end.paragraph_id) else {
        return (String::new(), false);
    };
    let (lo, hi) = if start_ord <= end_ord {
        (start_ord, end_ord)
    } else {
        (end_ord, start_ord)
    };

    let mut out = String::new();
    let mut cap = TextCapState::new(
        MAX_SELECTED_TEXT_CHARS,
        MAX_QUERY_RESPONSE_BYTES.saturating_sub(TEXT_ENVELOPE_RESERVE_BYTES),
    );
    let mut emitted_any = false;

    for (ord, &pid) in index.paragraphs()[lo..=hi].iter().enumerate() {
        let abs_ord = lo + ord;
        let del_ctx = block_del_context_indexed(part, index, pid, mode, filter);
        if !del_ctx.visible {
            continue;
        }
        let Some(para) = find_element_with_index(part, index, pid) else {
            continue;
        };
        if emitted_any && append_newline_capped(&mut out, &mut cap) {
            break;
        }
        emitted_any = true;

        let proj = project_paragraph_text_in_context(para, mode, filter, del_ctx);
        let u16_s = if abs_ord == lo {
            usize::try_from(ordered.start.utf16_offset).unwrap_or(0)
        } else {
            0
        };
        let u16_e = if abs_ord == hi {
            usize::try_from(ordered.end.utf16_offset).unwrap_or(usize::MAX)
        } else {
            usize::MAX
        };
        let slice = slice_utf16_span(&proj, u16_s, u16_e);
        if append_capped_text(&mut out, slice, &mut cap) {
            break;
        }
    }

    (out, cap.truncated)
}

pub(super) fn extract_cell_selection_text(
    part: &OoxmlPart,
    index: &PartIndex,
    cell_ids: &[NodeId],
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> (String, bool) {
    let proj_ctx = QueryProjCtx {
        part,
        index,
        mode,
        filter,
    };
    let mut out = String::new();
    let mut cap = TextCapState::new(
        MAX_SELECTED_TEXT_CHARS,
        MAX_QUERY_RESPONSE_BYTES.saturating_sub(TEXT_ENVELOPE_RESERVE_BYTES),
    );
    let mut emitted_any = false;

    for &cid in cell_ids {
        let Some(cell) = find_element_with_index(part, index, cid) else {
            continue;
        };
        let cell_summary = collect_cell_summary(cell, &proj_ctx, MAX_SELECTED_TEXT_CHARS);
        if emitted_any && append_newline_capped(&mut out, &mut cap) {
            break;
        }
        emitted_any = true;
        if append_capped_text(&mut out, &cell_summary.text, &mut cap) || cell_summary.text_truncated
        {
            cap.truncated = true;
            break;
        }
    }

    (out, cap.truncated)
}
