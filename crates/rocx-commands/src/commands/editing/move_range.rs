use super::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, CaretDirection, CaretMoveUnit,
    CaretPosition, CommandError, DocumentSelection, EditorSession, FormatPainterState,
    MoveRangeGeometry, MoveRangeParams, NodeId, NodeKind, OoxmlElement, OoxmlProperty,
    OrderedSelection, ParagraphOffsetMap, PasteMode, SelectionMark, StoreRejection, StoryScope,
    TrackedDeleteView, TransactionOptions, TreeDocOp, UnicodeSegmentation, Value, XmlNamespace,
    check_paragraphs_unprotected, collect_story_paragraphs, delete_non_collapsed_in_store,
    ensure_selection_editable, export_range_selection, find_element_in_part, insert_clip_blocks_at,
    json, localized_reason, obj_or_empty, opt_bool, opt_node_id, opt_str, opt_u32,
    reject_unknown_keys, req_node_id, req_str, story_part, story_part_and_id, u32_to_usize,
    usize_to_u32,
};

pub(super) fn exec_select_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let story = session.selection().story().clone();
    let part_id = session.selection().part_id().clone();
    let (first_para, last_para, last_len) = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let paras = collect_story_paragraphs(part);
        let Some(&first) = paras.first() else {
            return Ok((false, json!({})));
        };
        let &last = paras.last().unwrap_or(&first);
        let len = find_element_in_part(part, last).map_or(0, |e| {
            session.project_paragraph_text(e).encode_utf16().count()
        });
        (first, last, usize_to_u32(len)?)
    };
    session.set_pending_run_props(None);
    session.set_selection(DocumentSelection::new(
        story,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: first_para,
            utf16_offset: 0,
        },
        CaretPosition {
            part_id,
            paragraph_id: last_para,
            utf16_offset: last_len,
        },
    )?)?;
    Ok((true, json!({})))
}

pub(super) fn req_u32(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<u32, CommandError> {
    opt_u32(map, key)?
        .ok_or_else(|| CommandError::BadRequest(format!("missing required integer `{key}`")))
}

pub(super) fn parse_move_range_params(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<MoveRangeParams, CommandError> {
    reject_unknown_keys(
        map,
        &[
            "sourceStartParagraphId",
            "sourceStartOffset",
            "sourceEndParagraphId",
            "sourceEndOffset",
            "targetParagraphId",
            "targetOffset",
            "copy",
        ],
    )?;
    let part_id = session.ordered_selection().start.part_id;
    let target = CaretPosition {
        part_id: part_id.clone(),
        paragraph_id: req_node_id(map, "targetParagraphId")?,
        utf16_offset: req_u32(map, "targetOffset")?,
    };
    let copy = opt_bool(map, "copy")?.unwrap_or(false);

    let s_pid = opt_node_id(map, "sourceStartParagraphId")?;
    let s_off = opt_u32(map, "sourceStartOffset")?;
    let e_pid = opt_node_id(map, "sourceEndParagraphId")?;
    let e_off = opt_u32(map, "sourceEndOffset")?;

    let (source_start, source_end) = match (s_pid, s_off, e_pid, e_off) {
        (Some(sp), Some(so), Some(ep), Some(eo)) => (
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: sp,
                utf16_offset: so,
            },
            CaretPosition {
                part_id,
                paragraph_id: ep,
                utf16_offset: eo,
            },
        ),
        (None, None, None, None) => {
            if session.selection().is_collapsed() {
                return Err(CommandError::BadRequest(
                    "edit.moveRange requires source range or non-collapsed selection".to_owned(),
                ));
            }
            let ordered = session.ordered_selection();
            (ordered.start, ordered.end)
        }
        _ => {
            return Err(CommandError::BadRequest(
                "incomplete source range parameters for edit.moveRange".to_owned(),
            ));
        }
    };

    Ok(MoveRangeParams {
        source_start,
        source_end,
        target,
        copy,
    })
}

pub(super) fn validate_para_offset_bound(
    session: &EditorSession,
    part: &rocx_store::OoxmlPart,
    para_id: NodeId,
    offset: u32,
) -> Result<(), CommandError> {
    let para = find_element_in_part(part, para_id).ok_or(StoreRejection::NodeNotFound)?;
    let len = session.project_paragraph_text(para).encode_utf16().count();
    if u32_to_usize(offset) > len {
        return Err(CommandError::BadRequest(format!(
            "offset {offset} exceeds paragraph length {len}"
        )));
    }
    Ok(())
}

pub(super) fn compute_adjusted_target(
    session: &EditorSession,
    part: &rocx_store::OoxmlPart,
    req: &MoveRangeParams,
    indices: (usize, usize, usize),
) -> Result<(NodeId, usize), CommandError> {
    let (start_idx, end_idx, target_idx) = indices;
    let target_final = session.projected_to_final_caret(
        session.selection().story(),
        req.target.paragraph_id,
        u32_to_usize(req.target.utf16_offset),
    );
    let target_pos = (target_idx, req.target.utf16_offset);
    let start_pos = (start_idx, req.source_start.utf16_offset);
    if req.copy || target_pos < start_pos || target_idx > end_idx {
        return Ok((req.target.paragraph_id, target_final));
    }

    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let start_para = find_element_in_part(part, req.source_start.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let start_map = ParagraphOffsetMap::build_in_part(part, start_para, mode, filter);
    let start_proj = u32_to_usize(req.source_start.utf16_offset);
    let end_proj = u32_to_usize(req.source_end.utf16_offset);

    if start_idx == end_idx {
        let deleted_len: usize = start_map
            .proj_to_final_ranges(start_proj, end_proj)
            .iter()
            .map(|(s, e)| e - s)
            .sum();
        return Ok((
            req.source_start.paragraph_id,
            target_final.saturating_sub(deleted_len),
        ));
    }

    let start_tail = start_map.proj_to_final_ranges(start_proj, start_map.total_proj());
    let start_final_caret = start_tail
        .first()
        .map_or_else(|| start_map.proj_to_final_insert(start_proj), |r| r.0);
    let end_para = find_element_in_part(part, req.source_end.paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let end_map = ParagraphOffsetMap::build_in_part(part, end_para, mode, filter);
    let end_head_deleted: usize = end_map
        .proj_to_final_ranges(0, end_proj)
        .iter()
        .map(|(s, e)| e - s)
        .sum();
    Ok((
        req.source_start.paragraph_id,
        start_final_caret + target_final.saturating_sub(end_head_deleted),
    ))
}

pub(super) fn validate_move_range_geometry(
    session: &EditorSession,
    story: &StoryScope,
    req: &MoveRangeParams,
) -> Result<MoveRangeGeometry, CommandError> {
    let (part_id, part) = story_part_and_id(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let paras = collect_story_paragraphs(part);
    let find_idx = |pid: NodeId| {
        paras
            .iter()
            .position(|&id| id == pid)
            .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))
    };
    let start_idx = find_idx(req.source_start.paragraph_id)?;
    let end_idx = find_idx(req.source_end.paragraph_id)?;
    let target_idx = find_idx(req.target.paragraph_id)?;

    validate_para_offset_bound(
        session,
        part,
        req.source_start.paragraph_id,
        req.source_start.utf16_offset,
    )?;
    validate_para_offset_bound(
        session,
        part,
        req.source_end.paragraph_id,
        req.source_end.utf16_offset,
    )?;
    validate_para_offset_bound(
        session,
        part,
        req.target.paragraph_id,
        req.target.utf16_offset,
    )?;

    let start_pos = (start_idx, req.source_start.utf16_offset);
    let end_pos = (end_idx, req.source_end.utf16_offset);
    let target_pos = (target_idx, req.target.utf16_offset);
    if start_pos >= end_pos {
        return Err(CommandError::BadRequest(
            "edit.moveRange source range must be ordered and non-empty".to_owned(),
        ));
    }
    if !req.copy && target_pos >= start_pos && target_pos < end_pos {
        return Err(CommandError::BadRequest(
            "edit.moveRange target cannot lie inside source range".to_owned(),
        ));
    }

    let mut check_pids: Vec<NodeId> = if req.copy {
        vec![
            req.source_start.paragraph_id,
            req.source_end.paragraph_id,
            req.target.paragraph_id,
        ]
    } else {
        let mut span = paras[start_idx..=end_idx].to_vec();
        span.push(req.target.paragraph_id);
        span
    };
    check_pids.sort_unstable();
    check_pids.dedup();
    check_paragraphs_unprotected(session, story, &part_id, &part.root, &check_pids)?;

    let adj_target = compute_adjusted_target(session, part, req, (start_idx, end_idx, target_idx))?;
    let source_ordered = OrderedSelection {
        start: req.source_start.clone(),
        end: req.source_end.clone(),
    };
    Ok(MoveRangeGeometry {
        source_ordered,
        adj_target,
    })
}

pub(super) fn exec_move_range(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    ensure_selection_editable(session)?;
    let map = obj_or_empty(params)?;
    let req = parse_move_range_params(session, map)?;
    let story = session.selection().story().clone();
    let geom = validate_move_range_geometry(session, &story, &req)?;

    let (part_id, part) = story_part_and_id(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let clip_doc = export_range_selection(session, &part_id, part, &story, &geom.source_ordered)?;
    if clip_doc.is_empty() {
        return Ok((false, json!({ "moved": false, "copied": false })));
    }

    let mode = session.markup_mode();
    let filter = session.markup_filter().clone();
    let selection_before = Some(session.final_selection_mark());
    let copy = req.copy;
    let source_ordered = geom.source_ordered;
    let adj_target = geom.adj_target;

    let (mutated, (dest_start_para, dest_start_final), (dest_end_para, dest_end_final)) =
        session.with_atomic_package_undo(story.clone(), selection_before, |store| {
            let rev_before = store.revision();
            if !copy {
                let _ = delete_non_collapsed_in_store(
                    store,
                    &story,
                    &source_ordered,
                    TrackedDeleteView {
                        mode,
                        filter: &filter,
                        tracked: None,
                    },
                )?;
            }
            let end_cursor = insert_clip_blocks_at(
                store,
                &story,
                adj_target,
                &clip_doc,
                &[],
                PasteMode::KeepSourceFormatting,
                None,
            )?;
            let mutated = store.revision() != rev_before;
            let mark = SelectionMark {
                paragraph_id: end_cursor.0,
                start: end_cursor.1,
                end: end_cursor.1,
            };
            Ok(((mutated, adj_target, end_cursor), Some(mark)))
        })?;

    session.set_pending_run_props(None);
    let dest_start_proj =
        session.final_to_projected_offset(&story, dest_start_para, dest_start_final);
    let dest_end_proj = session.final_to_projected_offset(&story, dest_end_para, dest_end_final);
    session.set_selection(DocumentSelection::new(
        story,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: dest_start_para,
            utf16_offset: dest_start_proj,
        },
        CaretPosition {
            part_id,
            paragraph_id: dest_end_para,
            utf16_offset: dest_end_proj,
        },
    )?)?;

    Ok((
        mutated,
        json!({
            "moved": mutated && !copy,
            "copied": mutated && copy,
            "targetParagraphId": dest_start_para.0,
            "targetOffset": dest_start_proj,
            "endParagraphId": dest_end_para.0,
            "endOffset": dest_end_proj,
        }),
    ))
}

pub(super) fn exec_move_caret(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let unit = match opt_str(map, "unit")?.unwrap_or("char") {
        "char" | "character" | "grapheme" => CaretMoveUnit::Char,
        "word" => CaretMoveUnit::Word,
        "line" => CaretMoveUnit::Line,
        "paragraph" | "paragraphBoundary" => CaretMoveUnit::ParagraphBoundary,
        "document" | "documentBoundary" => CaretMoveUnit::DocumentBoundary,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported moveCaret unit `{other}`"
            )));
        }
    };
    let dir = match req_str(map, "direction")? {
        "left" | "backward" => CaretDirection::Left,
        "right" | "forward" => CaretDirection::Right,
        "up" => CaretDirection::Up,
        "down" => CaretDirection::Down,
        "start" | "home" => CaretDirection::Start,
        "end" => CaretDirection::End,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported moveCaret direction `{other}`"
            )));
        }
    };
    let extend = opt_bool(map, "extend")?.unwrap_or(false);
    let before = session.selection().clone();
    session.set_pending_run_props(None);
    session.move_caret(unit, dir, extend)?;
    let moved = session.selection() != &before;
    Ok((moved, json!({})))
}

pub(super) fn exec_undo(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let changed = session.undo().is_some();
    Ok((changed, json!({ "undone": changed })))
}

pub(super) fn exec_redo(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let changed = session.redo().is_some();
    Ok((changed, json!({ "redone": changed })))
}

pub(super) fn exec_format_painter_toggle(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let sticky = opt_bool(map, "sticky")?;
    if session.format_painter().active && sticky.is_none() {
        *session.format_painter_mut() = FormatPainterState::default();
        return Ok((true, json!({ "active": false, "sticky": false })));
    }
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let part = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let para = find_element_in_part(part, ordered.start.paragraph_id)
        .ok_or_else(|| CommandError::BadRequest("selection paragraph missing".to_owned()))?;
    let copied_para_props = extract_paragraph_d8_props(para);
    let copied_run_props = super::super::formatting::extract_run_d8_props_at_offset(
        para,
        session.projected_to_final_caret(
            &story,
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        ),
    );
    let is_sticky = sticky.unwrap_or(false);
    *session.format_painter_mut() = FormatPainterState {
        active: true,
        sticky: is_sticky,
        copied_run_props,
        copied_para_props,
    };
    Ok((true, json!({ "active": true, "sticky": is_sticky })))
}

pub(super) fn exec_format_painter_apply(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let painter = session.format_painter().clone();
    if !painter.active {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.noCopiedFormatting"),
        )));
    }
    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let mut ops = Vec::new();
    let para_ids = super::super::formatting::selected_paragraphs(session, &story, &ordered)?;
    for pid in &para_ids {
        ops.push(TreeDocOp::SetParagraphProperties {
            paragraph_id: *pid,
            properties: painter.copied_para_props.clone(),
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        });
    }
    if is_collapsed {
        ops.push(TreeDocOp::SetParagraphMarkProperties {
            paragraph_id: ordered.start.paragraph_id,
            properties: painter.copied_run_props.clone(),
        });
    } else {
        let ranges = super::super::formatting::selected_run_ranges(session, &story, &ordered)?;
        for (pid, start, end) in ranges {
            ops.push(TreeDocOp::SetRunProperties {
                paragraph_id: pid,
                start,
                end,
                properties: painter.copied_run_props.clone(),
            });
        }
    }
    if ops.is_empty() {
        return Ok((false, json!({})));
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    if !painter.sticky {
        *session.format_painter_mut() = FormatPainterState::default();
    }
    Ok((true, json!({})))
}

pub(super) fn exec_ime_start(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    ensure_selection_editable(session)?;
    session.begin_ime_composition()?;
    Ok((true, json!({ "active": true })))
}

pub(super) fn exec_ime_update(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    ensure_selection_editable(session)?;
    let text = req_str(map, "text")?;
    let default_cursor = text.encode_utf16().count();
    let cursor_usize = super::super::opt_usize(map, "cursorUtf16")?.unwrap_or(default_cursor);
    let cursor = u32::try_from(cursor_usize)
        .map_err(|_| CommandError::BadRequest("cursorUtf16 exceeds u32".to_owned()))?;
    let changed = session.update_ime_composition(text, cursor)?.is_some();
    Ok((
        changed,
        json!({ "active": session.ime().active().is_some() }),
    ))
}

pub(super) fn exec_ime_commit(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    ensure_selection_editable(session)?;
    let text = opt_str(map, "text")?;
    let changed = session.commit_ime_composition(text)?.is_some();
    Ok((changed, json!({ "active": false })))
}

pub(super) fn exec_ime_cancel(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let was_active = session.ime().active().is_some();
    session.cancel_ime_composition()?;
    Ok((was_active, json!({ "active": false })))
}

pub(super) fn parse_delete_unit_word(raw: Option<&str>) -> Result<bool, CommandError> {
    match raw.unwrap_or("char") {
        "char" | "character" | "grapheme" => Ok(false),
        "word" => Ok(true),
        other => Err(CommandError::BadRequest(format!(
            "unsupported delete unit `{other}`"
        ))),
    }
}

pub(super) fn prev_boundary_utf16(text: &str, utf16_pos: usize, by_word: bool) -> usize {
    let mut acc = 0usize;
    let mut prev = 0usize;
    if by_word {
        for tok in text.split_word_bounds() {
            let next = acc + tok.encode_utf16().count();
            if next >= utf16_pos {
                return prev;
            }
            prev = next;
            acc = next;
        }
        prev
    } else {
        for g in text.graphemes(true) {
            let next = acc + g.encode_utf16().count();
            if next >= utf16_pos {
                return prev;
            }
            prev = next;
            acc = next;
        }
        prev
    }
}

pub(super) fn next_boundary_utf16(text: &str, utf16_pos: usize, by_word: bool) -> usize {
    let mut acc = 0usize;
    if by_word {
        for tok in text.split_word_bounds() {
            let next = acc + tok.encode_utf16().count();
            if next > utf16_pos {
                return next;
            }
            acc = next;
        }
    } else {
        for g in text.graphemes(true) {
            let next = acc + g.encode_utf16().count();
            if next > utf16_pos {
                return next;
            }
            acc = next;
        }
    }
    text.encode_utf16().count()
}

pub(super) fn adjacent_sibling_paragraph(
    root: &OoxmlElement,
    target_para: NodeId,
    previous: bool,
) -> Option<NodeId> {
    let mut idx_in_children = None;
    for (i, child) in root.children.iter().enumerate() {
        if let Some(elem) = child.as_element() {
            if elem.id == target_para {
                idx_in_children = Some(i);
                break;
            }
            if let Some(found) = adjacent_sibling_paragraph(elem, target_para, previous) {
                return Some(found);
            }
        }
    }
    let idx = idx_in_children?;
    let adj_idx = if previous {
        idx.checked_sub(1)?
    } else {
        idx.checked_add(1)?
    };
    let adj_elem = root.children.get(adj_idx)?.as_element()?;
    (adj_elem.kind == NodeKind::Paragraph).then_some(adj_elem.id)
}

pub(super) fn find_created_in_store(
    store: &rocx_store::TreePackageStore,
    story: &StoryScope,
    created: &[NodeId],
    split_para: NodeId,
) -> NodeId {
    if let Some(part) = story_part(store.package(), story) {
        for &cid in created {
            if let Some(elem) = find_element_in_part(part, cid)
                && elem.kind == NodeKind::Paragraph
            {
                return cid;
            }
        }
        return find_paragraph_after_in_store(store, story, split_para);
    }
    split_para
}

pub(super) fn find_paragraph_after_in_store(
    store: &rocx_store::TreePackageStore,
    story: &StoryScope,
    split_para: NodeId,
) -> NodeId {
    if let Some(part) = story_part(store.package(), story) {
        let paras = collect_story_paragraphs(part);
        if let Some(pos) = paras.iter().position(|&id| id == split_para)
            && let Some(&next) = paras.get(pos + 1)
        {
            return next;
        }
    }
    split_para
}

pub(super) fn extract_paragraph_d8_props(para: &OoxmlElement) -> Vec<OoxmlProperty> {
    let Some(ppr) = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
    else {
        return Vec::new();
    };
    ppr.children
        .iter()
        .filter_map(|c| {
            let elem = c.as_element()?;
            if elem.namespace != XmlNamespace::Wml
                || matches!(elem.local_name.as_ref(), "numPr" | "tabs")
                || !ACCEPTED_PARAGRAPH_PROPERTIES.contains(&elem.local_name.as_ref())
            {
                return None;
            }
            Some(OoxmlProperty::with_attrs(
                elem.local_name.as_ref(),
                elem.attributes
                    .iter()
                    .map(|a| (a.local_name.as_ref(), a.value.as_ref())),
            ))
        })
        .collect()
}

pub(crate) fn extract_d8_from_rpr(rpr: &OoxmlElement) -> Vec<OoxmlProperty> {
    rpr.children
        .iter()
        .filter_map(|c| {
            let elem = c.as_element()?;
            if elem.namespace != XmlNamespace::Wml
                || !ACCEPTED_RUN_PROPERTIES.contains(&elem.local_name.as_ref())
            {
                return None;
            }
            Some(OoxmlProperty::with_attrs(
                elem.local_name.as_ref(),
                elem.attributes
                    .iter()
                    .map(|a| (a.local_name.as_ref(), a.value.as_ref())),
            ))
        })
        .collect()
}
