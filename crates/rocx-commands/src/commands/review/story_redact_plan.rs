use super::{
    AuthorIdentity, CaretPosition, ChangeAtom, ChangeGroup, CommandError, CommentEntry,
    CommentThread, CommentThreadId, CompareOptions, CompareStats, DocumentSelection, EditorSession,
    EngineError, FormatId, ImportOptions, MAX_COMMENT_TEXT_BYTES, MAX_SCAN_DEPTH, Map,
    MarkupViewMode, NodeId, NodeKind, NoteKind, OoxmlElement, OoxmlPackage, OoxmlPart, PartId,
    Path, REL_TYPE_COMMENTS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES,
    REL_TYPE_HEADER, RedactPlan, RedactionPdfOptions, RevisionKind, StoryScope, TargetMode,
    TransactionOptions, TreeDocOp, Value, find_element_in_part, is_valid_xml_text, is_xml_safe,
    json, merge_descending_intervals, obj_or_empty, opt_bool, opt_str, opt_u32,
    parse_redaction_style, part_name_key, project_final_paragraph_text, push_replace_range_ops,
    reject_unknown_keys, req_str, resolve_write_str, story_part,
};

pub(super) fn apply_story_redact_plan(
    store: &mut rocx_store::TreePackageStore,
    story: &StoryScope,
    plan: &RedactPlan,
    replacement: &str,
) -> Result<usize, CommandError> {
    let mut applied_count = 0usize;

    let mut range_ops = Vec::new();
    for ((s, paragraph_id), raw_ranges) in &plan.para_ranges {
        if s != story || plan.whole_paragraphs.contains(&(s.clone(), *paragraph_id)) {
            continue;
        }
        for (start, end) in merge_descending_intervals(raw_ranges.clone()) {
            push_replace_range_ops(&mut range_ops, *paragraph_id, start, end, replacement);
            applied_count += 1;
        }
    }
    if !range_ops.is_empty() {
        store.transact_story(story.clone(), range_ops, TransactionOptions::interactive())?;
    }

    let mut drawing_ops = Vec::new();
    for ((s, node_id), &is_media_or_ole) in &plan.delete_drawings {
        if s != story {
            continue;
        }
        let exists = story_part(store.package(), story)
            .is_some_and(|part| find_element_in_part(part, *node_id).is_some());
        if !exists {
            continue;
        }
        let op = if is_media_or_ole {
            TreeDocOp::DeleteEmbeddedObject { node_id: *node_id }
        } else {
            TreeDocOp::DeleteDrawing {
                drawing_id: *node_id,
            }
        };
        drawing_ops.push(op);
        applied_count += 1;
    }
    if !drawing_ops.is_empty() {
        store.transact_story(
            story.clone(),
            drawing_ops,
            TransactionOptions::interactive(),
        )?;
    }

    let mut whole_ops = Vec::new();
    for (s, paragraph_id) in &plan.whole_paragraphs {
        if s != story {
            continue;
        }
        let Some(part) = story_part(store.package(), story) else {
            continue;
        };
        let Some(elem) = find_element_in_part(part, *paragraph_id) else {
            continue;
        };
        let final_len = project_final_paragraph_text(elem).encode_utf16().count();
        push_replace_range_ops(&mut whole_ops, *paragraph_id, 0, final_len, replacement);
        applied_count += 1;
    }
    if !whole_ops.is_empty() {
        store.transact_story(story.clone(), whole_ops, TransactionOptions::interactive())?;
    }

    let mut block_ops = Vec::new();
    for (s, block_id) in &plan.delete_blocks {
        if s != story {
            continue;
        }
        let exists = story_part(store.package(), story)
            .is_some_and(|part| find_element_in_part(part, *block_id).is_some());
        if !exists {
            continue;
        }
        block_ops.push(TreeDocOp::DeleteBlock {
            block_id: *block_id,
        });
        applied_count += 1;
    }
    if !block_ops.is_empty() {
        store.transact_story(story.clone(), block_ops, TransactionOptions::interactive())?;
    }

    Ok(applied_count)
}

pub(super) fn apply_redact_plan_atomically(
    session: &mut EditorSession,
    plan: &RedactPlan,
    replacement: &str,
) -> Result<usize, CommandError> {
    if plan.is_empty_mutations() {
        return Ok(0);
    }
    let stories = plan.stories();
    let selection_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(StoryScope::Body, selection_before, |store| {
        let mut applied_count = 0usize;
        for story in stories {
            applied_count += apply_story_redact_plan(store, &story, plan, replacement)?;
        }
        Ok((applied_count, None))
    })
}

pub(super) fn exec_redact_export_flattened_pdf(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["outputPath", "dpi", "style", "stripAllMetadata"])?;
    let raw_out = req_str(map, "outputPath")?;
    let _ = resolve_write_str(session, raw_out)?;

    let dpi_u32 = opt_u32(map, "dpi")?.unwrap_or(u32::from(RedactionPdfOptions::DEFAULT_DPI));
    let dpi = u16::try_from(dpi_u32).map_err(|_| {
        CommandError::Engine(EngineError::InvalidDimension(format!(
            "redaction PDF dpi {dpi_u32} exceeds u16 range"
        )))
    })?;
    let style = parse_redaction_style(opt_str(map, "style")?)?;
    let strip_all_metadata = opt_bool(map, "stripAllMetadata")?.unwrap_or(true);
    let opts = RedactionPdfOptions {
        dpi,
        style,
        strip_all_metadata,
    };

    let pdf_bytes = session.build_flattened_redacted_pdf(&opts)?;
    let written_path = super::super::io_ops::write_document_bytes(
        session.sandbox(),
        Path::new(raw_out.trim()),
        &pdf_bytes,
    )?;
    Ok((
        false,
        json!({
            "path": written_path.to_string_lossy(),
            "bytes": pdf_bytes.len(),
            "dpi": opts.dpi,
            "style": opts.style.as_id_str(),
            "stripAllMetadata": opts.strip_all_metadata,
            "marksApplied": session.redaction_marks().len(),
        }),
    ))
}

pub(in super::super) fn parse_compare_options(
    session: &EditorSession,
    map: &Map<String, Value>,
) -> Result<CompareOptions, CommandError> {
    let author = match opt_str(map, "author")? {
        Some(name) => AuthorIdentity::new(name, None)?,
        None => session.author().clone(),
    };
    Ok(CompareOptions {
        author,
        date_override: session.date_override().map(str::to_owned),
        compare_formatting: opt_bool(map, "compareFormatting")?.unwrap_or(true),
        compare_tables: opt_bool(map, "compareTables")?.unwrap_or(true),
        compare_headers_footers: opt_bool(map, "compareHeadersFooters")?.unwrap_or(true),
        compare_notes: opt_bool(map, "compareNotes")?.unwrap_or(true),
    })
}

pub(super) fn import_docx_for_compare(
    session: &EditorSession,
    path: &Path,
    bytes: &[u8],
    limits: rocx_contracts::ResourceLimits,
) -> Result<OoxmlPackage, CommandError> {
    let sandboxed = session.import_via_sandbox_or_custom(
        &FormatId::Docx,
        bytes,
        &ImportOptions {
            limits,
            source_path: Some(path.to_path_buf()),
            ..ImportOptions::default()
        },
        &rocx_sandbox::SandboxPolicy::standard(),
    )?;
    Ok(sandboxed.import.package)
}

pub(in super::super) fn compare_stats_json(
    stats: &CompareStats,
    output_path: Option<&Path>,
) -> Value {
    let identical = stats.inserted_blocks == 0
        && stats.deleted_blocks == 0
        && stats.modified_paragraphs == 0
        && stats.modified_tables == 0
        && stats.formatting_changes == 0;
    json!({
        "insertedBlocks": stats.inserted_blocks,
        "deletedBlocks": stats.deleted_blocks,
        "modifiedParagraphs": stats.modified_paragraphs,
        "modifiedTables": stats.modified_tables,
        "formattingChanges": stats.formatting_changes,
        "fallbackWholeBlockDiffs": stats.fallback_whole_block_diffs,
        "identical": identical,
        "outputPath": output_path.map(|p| p.to_string_lossy().into_owned()),
    })
}

pub(super) fn validate_comment_text_param(text: &str) -> Result<(), CommandError> {
    if !is_valid_xml_text(text) || text.contains('\r') {
        return Err(CommandError::BadRequest(
            "comment text must be valid XML 1.0 text without CR".to_owned(),
        ));
    }
    if text.len() > MAX_COMMENT_TEXT_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "comment text exceeds {MAX_COMMENT_TEXT_BYTES} UTF-8 bytes"
        )));
    }
    Ok(())
}

pub(super) fn validate_comment_id_param(value: &str, field: &str) -> Result<(), CommandError> {
    if value.is_empty()
        || value.len() > CommentThreadId::MAX_BYTES
        || !is_xml_safe(value)
        || value.chars().any(char::is_whitespace)
    {
        return Err(CommandError::BadRequest(format!(
            "invalid `{field}` identifier"
        )));
    }
    Ok(())
}

/// Resolves an OPC [`PartId`] to its corresponding [`StoryScope`], including notes and comments.
#[must_use]
pub fn story_scope_for_part_id(pkg: &OoxmlPackage, part_id: &PartId) -> Option<StoryScope> {
    let target_key = part_name_key(part_id.as_str());
    let main_id = pkg.main_part_id();
    if target_key == part_name_key(main_id.as_str()) {
        return Some(StoryScope::Body);
    }
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        let Some(target) = rel.resolved_target.as_ref() else {
            continue;
        };
        if rel.target_mode != TargetMode::Internal || part_name_key(target.as_str()) != target_key {
            continue;
        }
        match rel.rel_type.as_str() {
            REL_TYPE_HEADER | REL_TYPE_FOOTER => {
                return Some(StoryScope::HeaderFooter {
                    rel_id: rel.id.clone(),
                });
            }
            REL_TYPE_FOOTNOTES => {
                return Some(StoryScope::NotesPart {
                    note_kind: NoteKind::Footnote,
                });
            }
            REL_TYPE_ENDNOTES => {
                return Some(StoryScope::NotesPart {
                    note_kind: NoteKind::Endnote,
                });
            }
            REL_TYPE_COMMENTS => {
                return Some(StoryScope::Comments);
            }
            _ => {}
        }
    }
    match target_key.as_str() {
        "word/footnotes.xml" => Some(StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        }),
        "word/endnotes.xml" => Some(StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        }),
        "word/comments.xml" => Some(StoryScope::Comments),
        _ => None,
    }
}

/// Moves the collapsed caret in `session` to the start of `(part_id, paragraph_id)`.
pub fn move_selection_to_part_paragraph(
    session: &mut EditorSession,
    part_id: &PartId,
    paragraph_id: NodeId,
) {
    let Some(story) = story_scope_for_part_id(session.package(), part_id) else {
        return;
    };
    let pos = CaretPosition {
        part_id: part_id.clone(),
        paragraph_id,
        utf16_offset: 0,
    };
    let _ = session.set_selection(DocumentSelection::collapsed(story, pos));
}

/// Locates the best navigation target `(PartId, paragraph_id)` for a tracked [`ChangeGroup`].
#[must_use]
pub fn find_group_paragraph(pkg: &OoxmlPackage, group: &ChangeGroup) -> Option<(PartId, NodeId)> {
    if let Some(found) = group
        .atoms
        .iter()
        .find_map(|a| a.paragraph_id.map(|pid| (a.part_id.clone(), pid)))
    {
        return Some(found);
    }
    let part = pkg.part(&group.primary_part_id)?;
    if let Some(node) = find_element_in_part(part, group.primary_node_id)
        && let Some(pid) = first_paragraph_descendant(node, 0)
    {
        return Some((group.primary_part_id.clone(), pid));
    }
    first_paragraph_descendant(&part.root, 0).map(|pid| (group.primary_part_id.clone(), pid))
}

/// Finds the first paragraph node in `elem`'s subtree up to `MAX_SCAN_DEPTH`.
#[must_use]
pub fn first_paragraph_descendant(elem: &OoxmlElement, depth: usize) -> Option<NodeId> {
    if depth > MAX_SCAN_DEPTH {
        return None;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        return Some(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = first_paragraph_descendant(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

/// Locates the paragraph hosting comment anchor `comment_id` across `pkg`, prioritizing `preferred_part`.
#[must_use]
pub fn find_comment_anchor_paragraph(
    pkg: &OoxmlPackage,
    comment_id: &str,
    preferred_part: Option<&PartId>,
) -> Option<(PartId, NodeId)> {
    if let Some(pid) = preferred_part
        && let Some(part) = pkg.part(pid)
        && let Some(para_id) = find_comment_anchor_in_part(part, comment_id)
    {
        return Some((pid.clone(), para_id));
    }
    if let Some(para_id) = find_comment_anchor_in_part(pkg.main_part(), comment_id) {
        return Some((pkg.main_part_id().clone(), para_id));
    }
    for (part_id, part) in pkg.parts() {
        if part_id == pkg.main_part_id() || preferred_part == Some(part_id) {
            continue;
        }
        if let Some(para_id) = find_comment_anchor_in_part(part, comment_id) {
            return Some((part_id.clone(), para_id));
        }
    }
    None
}

/// Finds the paragraph ID containing a comment start/end/reference marker for `comment_id` in `part`.
#[must_use]
pub fn find_comment_anchor_in_part(part: &OoxmlPart, comment_id: &str) -> Option<NodeId> {
    let mut stack = vec![(&part.root, None::<NodeId>, 0usize)];
    while let Some((elem, cur_para, depth)) = stack.pop() {
        if depth > MAX_SCAN_DEPTH {
            continue;
        }
        let next_para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            Some(elem.id)
        } else {
            cur_para
        };
        if (matches!(
            elem.kind,
            NodeKind::CommentRangeStart | NodeKind::CommentRangeEnd | NodeKind::CommentReference
        ) || elem.is_wml("commentRangeStart")
            || elem.is_wml("commentRangeEnd")
            || elem.is_wml("commentReference"))
            && elem.wml_attr("id") == Some(comment_id)
            && let Some(pid) = next_para
        {
            return Some(pid);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, next_para, depth + 1));
            }
        }
    }
    None
}

pub(crate) const fn markup_mode_str(mode: MarkupViewMode) -> &'static str {
    match mode {
        MarkupViewMode::AllMarkup => "allMarkup",
        MarkupViewMode::SimpleMarkup => "simpleMarkup",
        MarkupViewMode::NoMarkup => "noMarkup",
        MarkupViewMode::Original => "original",
    }
}

pub(super) const fn revision_kind_str(kind: RevisionKind) -> &'static str {
    match kind {
        RevisionKind::Insertion => "insertion",
        RevisionKind::Deletion => "deletion",
        RevisionKind::MoveFrom => "moveFrom",
        RevisionKind::MoveTo => "moveTo",
        RevisionKind::FormatChange => "formatChange",
        RevisionKind::ParagraphMarkInsert => "paragraphMarkInsert",
        RevisionKind::ParagraphMarkDelete => "paragraphMarkDelete",
        RevisionKind::TableRowInsert => "tableRowInsert",
        RevisionKind::TableRowDelete => "tableRowDelete",
        RevisionKind::TableCellMerge => "tableCellMerge",
        RevisionKind::TableCellInsert => "tableCellInsert",
        RevisionKind::TableCellDelete => "tableCellDelete",
        RevisionKind::NumberingChange => "numberingChange",
        RevisionKind::CustomXmlInsert => "customXmlInsert",
        RevisionKind::CustomXmlDelete => "customXmlDelete",
        RevisionKind::CustomXmlMoveFrom => "customXmlMoveFrom",
        RevisionKind::CustomXmlMoveTo => "customXmlMoveTo",
    }
}

pub(super) fn serialize_change_atom(atom: &ChangeAtom) -> Value {
    json!({
        "revisionId": atom.revision_id(),
        "partId": atom.part_id.as_str(),
        "nodeId": atom.node_id.0,
        "paragraphId": atom.paragraph_id.map(|id| id.0),
        "kind": revision_kind_str(atom.kind),
        "author": atom.author(),
        "date": atom.date(),
        "summaryText": atom.summary_text(),
        "locked": atom.locked,
    })
}

pub(super) fn serialize_change_group(
    group: &ChangeGroup,
    author_color: u8,
    visible: bool,
) -> Value {
    let summary_text = group.atoms.first().map_or("", ChangeAtom::summary_text);
    let paragraph_id = group
        .atoms
        .iter()
        .find_map(|a| a.paragraph_id.map(|id| id.0));
    let atoms: Vec<Value> = group.atoms.iter().map(serialize_change_atom).collect();
    json!({
        "groupId": group.group_id.0,
        "kind": revision_kind_str(group.primary_kind),
        "author": group.author,
        "date": group.date,
        "primaryPartId": group.primary_part_id.as_str(),
        "primaryNodeId": group.primary_node_id.0,
        "paragraphId": paragraph_id,
        "revisionIds": group.revision_ids,
        "summaryText": summary_text,
        "locked": group.locked,
        "visible": visible,
        "authorColor": author_color,
        "atoms": atoms,
    })
}

pub(super) fn serialize_comment_entry(entry: &CommentEntry) -> Value {
    json!({
        "id": entry.id,
        "paraId": entry.para_id,
        "author": entry.author,
        "initials": entry.initials,
        "date": entry.date,
        "text": entry.text,
    })
}

pub(super) fn serialize_comment_thread(thread: &CommentThread) -> Value {
    let replies: Vec<Value> = thread.replies.iter().map(serialize_comment_entry).collect();
    json!({
        "root": serialize_comment_entry(&thread.root),
        "replies": replies,
        "done": thread.done,
        "anchoredPart": thread.anchored_part.as_ref().map(PartId::as_str),
        "anchorPage": thread.anchor_page,
        "anchorYPt": thread.anchor_y_pt,
        "authorColor": thread.author_color.index(),
    })
}
