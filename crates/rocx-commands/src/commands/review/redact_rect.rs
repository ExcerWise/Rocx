use super::{
    AuthorIdentity, BTreeSet, CanExecuteState, CommandError, DocumentProtectionEdit, EditorSession,
    FindOptions, FormatId, MAX_CLIPBOARD_BYTES, MAX_REDACTION_LABEL_BYTES, MAX_SCAN_DEPTH, Map,
    MarkupViewMode, MergeConflictPolicy, MergeOptions, MergeStats, NodeId, NodeKind, OoxmlElement,
    OoxmlPackage, PartId, Path, PrivacyScrubOptions, RedactPlan, RedactionStyle, RedactionTarget,
    StoryScope, TransactionOptions, TreeDocOp, Value, apply_redact_plan_atomically, enabled_state,
    find_all, find_element_in_part, is_valid_xml_text, is_xml_safe, json, localized_disabled,
    obj_or_empty, opt_bool, opt_str, opt_u64, project_final_paragraph_text,
    read_document_protection, read_embedded_object_summary, reject_unknown_keys, req_f64, req_str,
    req_usize, selected_paragraphs, story_part, story_scope_for_part_id, u32_to_usize,
    usize_to_u32,
};

pub(super) fn encode_optional_merge_base64(
    return_base64: bool,
    merged_bytes: Option<&[u8]>,
) -> Result<Option<String>, CommandError> {
    if !return_base64 {
        return Ok(None);
    }
    let Some(bytes) = merged_bytes else {
        return Ok(None);
    };
    if bytes.len() > MAX_CLIPBOARD_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "merged package base64 exceeds {MAX_CLIPBOARD_BYTES} byte limit"
        )));
    }
    Ok(Some(data_encoding::BASE64.encode(bytes)))
}

pub(super) fn apply_merge_session_handoff(
    session: &mut EditorSession,
    package: OoxmlPackage,
    written_path: Option<&Path>,
    activate_preview: bool,
) -> Result<bool, CommandError> {
    if !activate_preview {
        session.set_pending_compare_package(Some(package));
        return Ok(false);
    }
    let display_name = written_path
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned());
    session.replace_loaded_document(
        package,
        written_path.map(Path::to_path_buf),
        display_name,
        FormatId::Docx,
        false,
        Vec::new(),
    )?;
    session.set_markup_mode(MarkupViewMode::AllMarkup);
    Ok(true)
}

pub(super) fn parse_merge_options(
    session: &EditorSession,
    map: &Map<String, Value>,
) -> Result<MergeOptions, CommandError> {
    let conflict_policy = match opt_str(map, "conflictPolicy")? {
        Some(raw) => MergeConflictPolicy::from_id_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unsupported conflictPolicy `{raw}`"))
        })?,
        None => MergeConflictPolicy::KeepBothAsTracked,
    };
    let ours_author = match opt_str(map, "oursAuthor")? {
        Some(name) => AuthorIdentity::new(name, None)?,
        None => AuthorIdentity {
            name: "Ours".to_owned(),
            initials: "O".to_owned(),
        },
    };
    let theirs_author = match opt_str(map, "theirsAuthor")? {
        Some(name) => AuthorIdentity::new(name, None)?,
        None => AuthorIdentity {
            name: "Theirs".to_owned(),
            initials: "T".to_owned(),
        },
    };
    Ok(MergeOptions {
        conflict_policy,
        ours_author,
        theirs_author,
        date_override: session.date_override().map(str::to_owned),
        compare_formatting: opt_bool(map, "compareFormatting")?.unwrap_or(true),
        compare_tables: opt_bool(map, "compareTables")?.unwrap_or(true),
        compare_headers_footers: opt_bool(map, "compareHeadersFooters")?.unwrap_or(true),
        compare_notes: opt_bool(map, "compareNotes")?.unwrap_or(true),
        merge_comments: opt_bool(map, "mergeComments")?.unwrap_or(true),
    })
}

pub(super) fn merge_stats_json(
    stats: &MergeStats,
    conflict_policy: MergeConflictPolicy,
    output_path: Option<&Path>,
    docx_base64: Option<String>,
    activated_preview: bool,
) -> Value {
    json!({
        "oursInsertedBlocks": stats.ours_inserted_blocks,
        "theirsInsertedBlocks": stats.theirs_inserted_blocks,
        "oursDeletedBlocks": stats.ours_deleted_blocks,
        "theirsDeletedBlocks": stats.theirs_deleted_blocks,
        "modifiedParagraphs": stats.modified_paragraphs,
        "modifiedTables": stats.modified_tables,
        "conflictCount": stats.conflict_count,
        "mergedComments": stats.merged_comments,
        "conflictPolicy": conflict_policy.as_id_str(),
        "outputPath": output_path.map(|p| p.to_string_lossy().into_owned()),
        "docxBase64": docx_base64,
        "activatedPreview": activated_preview,
    })
}

pub(super) fn can_strip_privacy(session: &EditorSession) -> CanExecuteState {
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
    enabled_state(false)
}

pub(super) fn exec_privacy_audit_metadata(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let report = session.audit_privacy_metadata();
    Ok((
        false,
        json!({
            "hasFindings": report.has_findings(),
            "hasCoreMetadata": report.has_core_metadata,
            "author": report.author,
            "lastSavedBy": report.last_saved_by,
            "company": report.company,
            "customPropertyCount": report.custom_property_count,
            "commentCount": report.comment_count,
            "revisionCount": report.revision_count,
            "rsidCount": report.rsid_count,
            "hasPrinterSettings": report.has_printer_settings,
            "imagesWithMetadata": report.images_with_metadata,
            "peopleCount": report.people_count,
        }),
    ))
}

pub(super) fn parse_privacy_scrub_options(
    map: &Map<String, Value>,
) -> Result<PrivacyScrubOptions, CommandError> {
    let allowed = [
        "all",
        "stripCoreProperties",
        "stripAppProperties",
        "stripCustomProperties",
        "stripComments",
        "acceptAndStripRevisions",
        "stripRsids",
        "stripPrinterAndAuthorSettings",
        "stripImageMetadata",
        "preserveAccessibilityProperties",
        "preserveZoteroPrefs",
    ];
    reject_unknown_keys(map, &allowed)?;
    let explicit_toggle = allowed[1..9].iter().any(|k| map.contains_key(*k));
    let mut opts = match opt_bool(map, "all")? {
        Some(true) => PrivacyScrubOptions::all(),
        Some(false) => PrivacyScrubOptions::default(),
        None if !explicit_toggle => PrivacyScrubOptions::all(),
        None => PrivacyScrubOptions::default(),
    };
    if let Some(v) = opt_bool(map, "stripCoreProperties")? {
        opts.strip_core_properties = v;
    }
    if let Some(v) = opt_bool(map, "stripAppProperties")? {
        opts.strip_app_properties = v;
    }
    if let Some(v) = opt_bool(map, "stripCustomProperties")? {
        opts.strip_custom_properties = v;
    }
    if let Some(v) = opt_bool(map, "stripComments")? {
        opts.strip_comments = v;
    }
    if let Some(v) = opt_bool(map, "acceptAndStripRevisions")? {
        opts.accept_and_strip_revisions = v;
    }
    if let Some(v) = opt_bool(map, "stripRsids")? {
        opts.strip_rsids = v;
    }
    if let Some(v) = opt_bool(map, "stripPrinterAndAuthorSettings")? {
        opts.strip_printer_and_author_settings = v;
    }
    if let Some(v) = opt_bool(map, "stripImageMetadata")? {
        opts.strip_image_metadata = v;
    }
    if let Some(v) = opt_bool(map, "preserveAccessibilityProperties")? {
        opts.preserve_accessibility_properties = v;
    }
    if let Some(v) = opt_bool(map, "preserveZoteroPrefs")? {
        opts.preserve_zotero_prefs = v;
    }
    Ok(opts)
}

pub(super) fn exec_privacy_strip_metadata(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let opts = parse_privacy_scrub_options(map)?;
    let rev_before = session.store().revision();
    let report = session.scrub_privacy_metadata(&opts, TransactionOptions::interactive())?;
    let changed = session.store().revision() != rev_before;
    Ok((
        changed,
        json!({
            "clearedCoreFields": report.cleared_core_fields,
            "clearedAppFields": report.cleared_app_fields,
            "removedCustomProperties": report.removed_custom_properties,
            "removedComments": report.removed_comments,
            "resolvedRevisions": report.resolved_revisions,
            "strippedRsids": report.stripped_rsids,
            "removedPrinterSettings": report.removed_printer_settings,
            "scrubbedImages": report.scrubbed_images,
            "removedPeople": report.removed_people,
        }),
    ))
}

pub(super) fn can_redact_selection(session: &EditorSession) -> CanExecuteState {
    let sel = session.selection();
    if !sel.is_collapsed()
        || sel.selected_drawing().is_some()
        || !sel.table_cells().is_empty()
        || sel.selected_sdt().is_some()
    {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

pub(super) fn can_apply_redaction(session: &EditorSession) -> CanExecuteState {
    if !session.has_any_redactions() {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
}

pub(super) fn parse_redaction_style(raw: Option<&str>) -> Result<RedactionStyle, CommandError> {
    match raw {
        None => Ok(RedactionStyle::Black),
        Some(s) => RedactionStyle::from_id_str(s)
            .ok_or_else(|| CommandError::BadRequest(format!("unsupported redaction style `{s}`"))),
    }
}

pub(super) fn parse_redaction_label(
    map: &Map<String, Value>,
) -> Result<Option<String>, CommandError> {
    let Some(raw) = opt_str(map, "label")? else {
        return Ok(None);
    };
    if raw.len() > MAX_REDACTION_LABEL_BYTES || !is_xml_safe(raw) {
        return Err(CommandError::BadRequest(format!(
            "redaction label must be valid text <= {MAX_REDACTION_LABEL_BYTES} bytes"
        )));
    }
    Ok(Some(raw.to_owned()))
}

pub(super) fn serialize_redaction_mark(mark: &rocx_contracts::RedactionMark) -> Value {
    let target = match &mark.target {
        RedactionTarget::ParagraphRange {
            part_id,
            paragraph_id,
            utf16_start,
            utf16_end,
        } => json!({
            "kind": "paragraphRange",
            "partId": part_id.as_str(),
            "paragraphId": paragraph_id.0,
            "utf16Start": utf16_start,
            "utf16End": utf16_end,
        }),
        RedactionTarget::BlockNode { part_id, node_id } => json!({
            "kind": "blockNode",
            "partId": part_id.as_str(),
            "nodeId": node_id.0,
        }),
        RedactionTarget::PageRect {
            page_index,
            x_pt,
            y_pt,
            width_pt,
            height_pt,
        } => json!({
            "kind": "pageRect",
            "pageIndex": page_index,
            "xPt": x_pt,
            "yPt": y_pt,
            "widthPt": width_pt,
            "heightPt": height_pt,
        }),
    };
    json!({
        "id": mark.id,
        "style": mark.style.as_id_str(),
        "label": mark.label,
        "target": target,
    })
}

pub(super) fn exec_redact_add_selection(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["style", "label"])?;
    let style = parse_redaction_style(opt_str(map, "style")?)?;
    let label = parse_redaction_label(map)?;
    let targets = collect_selection_redaction_targets(session)?;
    let items = targets
        .into_iter()
        .map(|target| (target, style, label.clone()))
        .collect();
    let added = session.add_redaction_marks_batch(items)?;
    let marks_json: Vec<Value> = added.iter().map(serialize_redaction_mark).collect();
    Ok((
        !added.is_empty(),
        json!({
            "mark": marks_json.first().cloned(),
            "marks": marks_json,
            "addedCount": added.len(),
            "marksCount": session.redaction_marks().len(),
        }),
    ))
}

pub(super) fn collect_selection_redaction_targets(
    session: &EditorSession,
) -> Result<Vec<RedactionTarget>, CommandError> {
    let sel = session.selection();
    let story = sel.story().clone();
    let part_id = super::super::story_part_and_id(session.package(), &story)
        .map(|(pid, _)| pid)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    if let Some(drawing_id) = sel.selected_drawing()
        && sel.is_caret_collapsed()
    {
        return Ok(vec![RedactionTarget::BlockNode {
            part_id,
            node_id: drawing_id,
        }]);
    }
    if let Some(sdt_id) = sel.selected_sdt()
        && sel.is_caret_collapsed()
    {
        return Ok(vec![RedactionTarget::BlockNode {
            part_id,
            node_id: sdt_id,
        }]);
    }
    if !sel.table_cells().is_empty() {
        let targets =
            collect_table_cell_selection_targets(session, &story, &part_id, sel.table_cells());
        if !targets.is_empty() {
            return Ok(targets);
        }
    }
    if sel.is_collapsed() {
        return Err(CommandError::BadRequest(
            "redact.addSelection requires a non-collapsed selection, table cell, content control, or selected drawing".to_owned(),
        ));
    }
    let ordered = session.ordered_selection();
    if ordered.start.paragraph_id == ordered.end.paragraph_id {
        return Ok(vec![RedactionTarget::ParagraphRange {
            part_id,
            paragraph_id: ordered.start.paragraph_id,
            utf16_start: ordered.start.utf16_offset,
            utf16_end: ordered.end.utf16_offset,
        }]);
    }
    collect_multi_para_redaction_targets(session, &story, &part_id, &ordered)
}

fn collect_table_cell_selection_targets(
    session: &EditorSession,
    story: &StoryScope,
    part_id: &PartId,
    selected_cells: &[NodeId],
) -> Vec<RedactionTarget> {
    let selected_set: BTreeSet<NodeId> = selected_cells.iter().copied().collect();
    let Some(part) = story_part(session.package(), story) else {
        return selected_cells
            .iter()
            .map(|&node_id| RedactionTarget::BlockNode {
                part_id: part_id.clone(),
                node_id,
            })
            .collect();
    };
    let mut handled_cells: BTreeSet<NodeId> = BTreeSet::new();
    let mut out = Vec::new();
    collect_table_selection_targets_in_elem(
        &part.root,
        part_id,
        &selected_set,
        &mut handled_cells,
        &mut out,
    );
    for &cid in selected_cells {
        if !handled_cells.contains(&cid) {
            out.push(RedactionTarget::BlockNode {
                part_id: part_id.clone(),
                node_id: cid,
            });
        }
    }
    out
}

fn collect_table_selection_targets_in_elem(
    elem: &OoxmlElement,
    part_id: &PartId,
    selected: &BTreeSet<NodeId>,
    handled: &mut BTreeSet<NodeId>,
    out: &mut Vec<RedactionTarget>,
) {
    if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
        let rows: Vec<&OoxmlElement> = elem
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .filter(|c| c.kind == NodeKind::TableRow || c.is_wml("tr"))
            .map(std::ops::Deref::deref)
            .collect();
        let all_cells: Vec<NodeId> = rows
            .iter()
            .flat_map(|r| {
                r.children
                    .iter()
                    .filter_map(rocx_store::OoxmlNode::as_element)
                    .filter(|c| c.kind == NodeKind::TableCell || c.is_wml("tc"))
                    .map(|c| c.id)
            })
            .collect();
        if !all_cells.is_empty() && all_cells.iter().all(|id| selected.contains(id)) {
            handled.extend(all_cells);
            out.push(RedactionTarget::BlockNode {
                part_id: part_id.clone(),
                node_id: elem.id,
            });
            return;
        }
        for row in rows {
            let row_cells: Vec<NodeId> = row
                .children
                .iter()
                .filter_map(rocx_store::OoxmlNode::as_element)
                .filter(|c| c.kind == NodeKind::TableCell || c.is_wml("tc"))
                .map(|c| c.id)
                .collect();
            if !row_cells.is_empty() && row_cells.iter().all(|id| selected.contains(id)) {
                handled.extend(row_cells);
                out.push(RedactionTarget::BlockNode {
                    part_id: part_id.clone(),
                    node_id: row.id,
                });
            }
        }
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_table_selection_targets_in_elem(ce, part_id, selected, handled, out);
        }
    }
}

pub(super) fn collect_multi_para_redaction_targets(
    session: &EditorSession,
    story: &StoryScope,
    part_id: &PartId,
    ordered: &crate::selection::OrderedSelection,
) -> Result<Vec<RedactionTarget>, CommandError> {
    let pids = selected_paragraphs(session, story, ordered)?;
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let mut targets = Vec::new();
    for (idx, &pid) in pids.iter().enumerate() {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let proj_len = usize_to_u32(session.project_paragraph_text(para).encode_utf16().count())?;
        let (start, end) = if idx == 0 {
            (ordered.start.utf16_offset.min(proj_len), proj_len)
        } else if idx + 1 == pids.len() {
            (0, ordered.end.utf16_offset.min(proj_len))
        } else {
            (0, proj_len)
        };
        if start < end {
            targets.push(RedactionTarget::ParagraphRange {
                part_id: part_id.clone(),
                paragraph_id: pid,
                utf16_start: start,
                utf16_end: end,
            });
        } else if idx > 0 && idx + 1 < pids.len() {
            targets.push(RedactionTarget::BlockNode {
                part_id: part_id.clone(),
                node_id: pid,
            });
        }
    }
    if targets.is_empty() {
        return Err(CommandError::BadRequest(
            "redact.addSelection found no non-empty range to mark".to_owned(),
        ));
    }
    Ok(targets)
}

pub(super) fn exec_redact_add_rect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "pageIndex",
            "xPt",
            "yPt",
            "widthPt",
            "heightPt",
            "style",
            "label",
        ],
    )?;
    let page_index = req_usize(map, "pageIndex")?;
    let x_pt = req_f64(map, "xPt")?;
    let y_pt = req_f64(map, "yPt")?;
    let width_pt = req_f64(map, "widthPt")?;
    let height_pt = req_f64(map, "heightPt")?;
    if !x_pt.is_finite()
        || !y_pt.is_finite()
        || !width_pt.is_finite()
        || !height_pt.is_finite()
        || x_pt < 0.0
        || y_pt < 0.0
        || width_pt <= 0.0
        || height_pt <= 0.0
    {
        return Err(CommandError::BadRequest(
            "redaction rectangle coordinates must be finite with positive size".to_owned(),
        ));
    }
    let style = parse_redaction_style(opt_str(map, "style")?)?;
    let label = parse_redaction_label(map)?;
    let mark = session.add_redaction_mark(
        RedactionTarget::PageRect {
            page_index,
            x_pt,
            y_pt,
            width_pt,
            height_pt,
        },
        style,
        label,
    )?;
    Ok((
        true,
        json!({
            "mark": serialize_redaction_mark(&mark),
            "marksCount": session.redaction_marks().len(),
        }),
    ))
}

pub(super) fn exec_redact_find_and_mark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["query", "matchCase", "wholeWord", "style", "label"])?;
    let query = req_str(map, "query")?;
    if query.is_empty() {
        return Err(CommandError::BadRequest(
            "redact.findAndMark `query` cannot be empty".to_owned(),
        ));
    }
    let match_case = opt_bool(map, "matchCase")?.unwrap_or(false);
    let whole_word = opt_bool(map, "wholeWord")?.unwrap_or(false);
    let style = parse_redaction_style(opt_str(map, "style")?)?;
    let label = parse_redaction_label(map)?;

    let matches = find_all(
        session,
        query,
        &FindOptions {
            match_case,
            whole_word,
            scope: rocx_contracts::FindScope::AllStories,
            ..FindOptions::default()
        },
    )?;
    let mut items = Vec::with_capacity(matches.len());
    for m in matches {
        let start = usize_to_u32(m.start_utf16)?;
        let end = usize_to_u32(m.end_utf16)?;
        if start < end {
            items.push((
                RedactionTarget::ParagraphRange {
                    part_id: m.part_id,
                    paragraph_id: m.paragraph_id,
                    utf16_start: start,
                    utf16_end: end,
                },
                style,
                label.clone(),
            ));
        }
    }
    let added = session.add_redaction_marks_batch(items)?;
    let marks_json: Vec<Value> = added.iter().map(serialize_redaction_mark).collect();
    Ok((
        !added.is_empty(),
        json!({
            "addedCount": added.len(),
            "marks": marks_json,
            "marksCount": session.redaction_marks().len(),
        }),
    ))
}

pub(super) fn exec_redact_list_marks(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let marks: Vec<Value> = session
        .redaction_marks()
        .iter()
        .map(serialize_redaction_mark)
        .collect();
    Ok((false, json!({ "marks": marks, "count": marks.len() })))
}

pub(super) fn exec_redact_remove_mark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["id"])?;
    let id = opt_u64(map, "id")?
        .ok_or_else(|| CommandError::BadRequest("missing required integer `id`".to_owned()))?;
    if !session.remove_redaction_mark(id) {
        return Err(CommandError::BadRequest(format!(
            "redaction mark `{id}` not found"
        )));
    }
    Ok((
        true,
        json!({ "removed": true, "id": id, "marksCount": session.redaction_marks().len() }),
    ))
}

pub(super) fn exec_redact_clear_marks(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let cleared = session.clear_redaction_marks();
    Ok((
        cleared > 0,
        json!({ "clearedCount": cleared, "marksCount": 0 }),
    ))
}

pub(super) fn exec_redact_apply_to_document(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["replacement"])?;
    let replacement = opt_str(map, "replacement")?.unwrap_or("[REDACTED]");
    if !is_valid_xml_text(replacement) || replacement.contains('\r') || replacement.len() > 256 {
        return Err(CommandError::BadRequest(
            "redaction replacement must be valid XML 1.0 text <= 256 bytes without CR".to_owned(),
        ));
    }
    if !session.has_any_redactions() {
        return Ok((
            false,
            json!({
                "appliedCount": 0,
                "skippedRects": 0,
                "skippedNodes": 0,
                "unremovableNodes": [],
            }),
        ));
    }

    let plan = build_redact_apply_plan(session, replacement)?;
    let applied_ops = apply_redact_plan_atomically(session, &plan, replacement)?;
    if applied_ops > 0 {
        // Text offsets no longer describe the original content once it is replaced.
        session.consume_applied_marks(&plan.applied_marks);
        session.normalize_selection_after_mutation();
        if let Some(selected_drawing) = session.selection().selected_drawing() {
            let story = session.selection().story();
            let still_exists = story_part(session.package(), story)
                .is_some_and(|part| find_element_in_part(part, selected_drawing).is_some());
            if !still_exists {
                session.selection_mut_direct().set_selected_drawing(None);
            }
        }
    }
    Ok((
        applied_ops > 0,
        json!({
            "appliedCount": applied_ops,
            "skippedRects": plan.skipped_rects,
            "skippedNodes": plan.unremovable_nodes.len(),
            "unremovableNodes": plan.unremovable_nodes,
        }),
    ))
}

pub(super) fn build_redact_apply_plan(
    session: &EditorSession,
    replacement: &str,
) -> Result<RedactPlan, CommandError> {
    let mut plan = RedactPlan::default();
    let marks = session.redaction_marks().to_vec();
    for mark in marks {
        match mark.target {
            RedactionTarget::PageRect { .. } => {
                plan.skipped_rects += 1;
            }
            RedactionTarget::ParagraphRange {
                part_id,
                paragraph_id,
                utf16_start,
                utf16_end,
            } => {
                let Some(story) = story_scope_for_part_id(session.package(), &part_id) else {
                    plan.unremovable_nodes.push(paragraph_id.0);
                    continue;
                };
                let ranges = session.projected_to_final_ranges(
                    &story,
                    paragraph_id,
                    u32_to_usize(utf16_start),
                    u32_to_usize(utf16_end),
                );
                if ranges.is_empty() {
                    plan.unremovable_nodes.push(paragraph_id.0);
                    continue;
                }
                plan.applied_marks.insert(mark.id);
                plan.para_ranges
                    .entry((story, paragraph_id))
                    .or_default()
                    .extend(ranges);
            }
            RedactionTarget::BlockNode { part_id, node_id } => {
                collect_block_redact_target(session, &part_id, node_id, mark.id, &mut plan);
            }
        }
    }
    for entry in session.style_redacted_paragraphs() {
        let Some(story) = story_scope_for_part_id(session.package(), &entry.part_id) else {
            continue;
        };
        let Some(part) = session.package().part(&entry.part_id) else {
            continue;
        };
        let Some(para) = find_element_in_part(part, entry.paragraph_id) else {
            continue;
        };
        let mut drawings = Vec::new();
        collect_descendant_drawings(session.package(), &entry.part_id, para, 0, &mut drawings);
        for (id, is_media_or_ole) in drawings {
            plan.delete_drawings
                .insert((story.clone(), id), is_media_or_ole);
        }
        if project_final_paragraph_text(para) != replacement {
            plan.whole_paragraphs.insert((story, entry.paragraph_id));
        }
    }
    Ok(plan)
}

fn collect_descendant_paragraphs(elem: &OoxmlElement, depth: usize, out: &mut Vec<NodeId>) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        out.push(elem.id);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_descendant_paragraphs(ce, depth + 1, out);
        }
    }
}

fn collect_descendant_drawings(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
    depth: usize,
    out: &mut Vec<(NodeId, bool)>,
) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    if elem.kind == NodeKind::Drawing || elem.kind == NodeKind::EmbeddedObject {
        let is_media_or_ole = elem.kind == NodeKind::EmbeddedObject
            || read_embedded_object_summary(pkg, part_id, elem, None).is_some();
        out.push((elem.id, is_media_or_ole));
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_descendant_drawings(pkg, part_id, ce, depth + 1, out);
        }
    }
}

pub(super) fn collect_block_redact_target(
    session: &EditorSession,
    part_id: &PartId,
    node_id: NodeId,
    mark_id: u64,
    plan: &mut RedactPlan,
) {
    let Some(story) = story_scope_for_part_id(session.package(), part_id) else {
        plan.unremovable_nodes.push(node_id.0);
        return;
    };
    let Some(part) = session.package().part(part_id) else {
        plan.unremovable_nodes.push(node_id.0);
        return;
    };
    let Some(elem) = find_element_in_part(part, node_id) else {
        plan.unremovable_nodes.push(node_id.0);
        return;
    };
    match elem.kind {
        NodeKind::Paragraph => {
            // Consume text targets so a later Apply cannot redact replacement text.
            // Removed objects retain their IDs for stale-target reporting.
            plan.applied_marks.insert(mark_id);
            plan.whole_paragraphs.insert((story, node_id));
        }
        NodeKind::TableCell | NodeKind::ContentControl => {
            let mut paras = Vec::new();
            let mut drawings = Vec::new();
            collect_descendant_paragraphs(elem, 0, &mut paras);
            collect_descendant_drawings(session.package(), part_id, elem, 0, &mut drawings);
            if paras.is_empty() && drawings.is_empty() {
                plan.unremovable_nodes.push(node_id.0);
                return;
            }
            plan.applied_marks.insert(mark_id);
            for pid in paras {
                plan.whole_paragraphs.insert((story.clone(), pid));
            }
            for (did, is_media_or_ole) in drawings {
                plan.delete_drawings
                    .insert((story.clone(), did), is_media_or_ole);
            }
        }
        NodeKind::Table | NodeKind::TableRow => {
            plan.delete_blocks.insert((story, node_id));
        }
        NodeKind::Drawing | NodeKind::EmbeddedObject => {
            let is_media_or_ole = elem.kind == NodeKind::EmbeddedObject
                || read_embedded_object_summary(session.package(), part_id, elem, None).is_some();
            plan.delete_drawings
                .insert((story, node_id), is_media_or_ole);
        }
        _ => {
            plan.unremovable_nodes.push(node_id.0);
        }
    }
}

pub(super) fn merge_descending_intervals(mut raw: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    if raw.is_empty() {
        return raw;
    }
    raw.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(raw.len());
    for (s, e) in raw {
        if let Some(last) = merged.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
            continue;
        }
        merged.push((s, e));
    }
    merged.reverse();
    merged
}

pub(super) fn push_replace_range_ops(
    ops: &mut Vec<TreeDocOp>,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    replacement: &str,
) {
    if end > start {
        ops.push(TreeDocOp::DeleteText {
            paragraph_id,
            start,
            end,
        });
    }
    ops.push(TreeDocOp::InsertText {
        paragraph_id,
        offset: start,
        text: replacement.to_owned(),
    });
}
