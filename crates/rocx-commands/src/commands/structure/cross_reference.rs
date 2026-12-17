use super::{
    BTreeMap, CommandError, CompiledIndexParagraph, ConcordanceRule, DocumentLayout, EditorSession,
    IndexEntrySpec, IndexSpec, NodeId, NodeKind, OoxmlElement, OoxmlNode, OoxmlPart, PartIndex,
    StoreRejection, StoryScope, TransactionOptions, TreeDocOp, Value, XrefTargetSpec,
    build_alphabetical_index_entries, caption_label_seq_end_utf16, check_target_node_editable,
    collect_body_xe_ops_for_rules, ensure_selection_editable, find_element_in_part,
    format_index_paragraphs, inline_unit_len, json, localized_reason, obj_or_empty, opt_bool,
    opt_i32, opt_node_id, opt_str, opt_u64, opt_usize, paragraph_bookmark_utf16_limit,
    project_final_paragraph_text, reject_unknown_keys, req_str, story_part, u32_to_usize,
};

pub(super) fn project_final_paragraph_text_nodes(nodes: &[OoxmlNode]) -> String {
    let mut out = String::new();
    for node in nodes {
        let Some(el) = node.as_element() else {
            continue;
        };
        if el.is_wml("del")
            || el.is_wml("moveFrom")
            || matches!(
                el.kind,
                NodeKind::DeletedText | NodeKind::ParagraphProperties
            )
        {
            continue;
        }
        if el.kind == NodeKind::Text {
            for ch in &el.children {
                if let Some(t) = ch.as_text() {
                    out.push_str(&t.value);
                }
            }
        } else {
            out.push_str(&project_final_paragraph_text_nodes(&el.children));
        }
    }
    out
}

pub(super) fn find_note_ref_in_body(
    part: &OoxmlPart,
    body_idx: &PartIndex,
    is_footnote: bool,
    target_note_id: Option<i32>,
    target_para_id: Option<NodeId>,
) -> Option<(NodeId, usize, usize)> {
    let elem_name = if is_footnote {
        "footnoteReference"
    } else {
        "endnoteReference"
    };
    let mut ordinal = 0usize;
    for &pid in body_idx.paragraphs() {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let mut cursor = 0usize;
        for ch in &para.children {
            let Some(ce) = ch.as_element() else {
                continue;
            };
            if ce.kind == NodeKind::ParagraphProperties {
                continue;
            }
            let len = inline_unit_len(ce);
            if let Some(found) = scan_run_for_note_ref(ce, elem_name) {
                ordinal += 1;
                let id_matches = target_note_id.is_none_or(|nid| nid == found);
                let para_matches = target_para_id.is_none_or(|p| p == pid);
                if id_matches && para_matches {
                    return Some((pid, cursor, ordinal));
                }
            }
            cursor += len;
        }
    }
    None
}

pub(super) fn scan_run_for_note_ref(elem: &OoxmlElement, elem_name: &str) -> Option<i32> {
    if elem.is_wml(elem_name) {
        return elem
            .wml_attr("id")
            .and_then(|s| s.trim().parse::<i32>().ok());
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && let Some(id) = scan_run_for_note_ref(ce, elem_name)
        {
            return Some(id);
        }
    }
    None
}

pub(super) fn find_existing_para_bookmark(
    para: &OoxmlElement,
    req_start: usize,
    req_end: usize,
) -> Option<String> {
    let mut cursor = 0usize;
    let mut open: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for ch in &para.children {
        let Some(ce) = ch.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ParagraphProperties {
            continue;
        }
        if ce.kind == NodeKind::BookmarkStart {
            if let (Some(id), Some(name)) = (ce.wml_attr("id"), ce.wml_attr("name")) {
                open.insert(id.to_owned(), (name.to_owned(), cursor));
            }
            continue;
        }
        if ce.kind == NodeKind::BookmarkEnd {
            if let Some(id) = ce.wml_attr("id")
                && let Some((name, start)) = open.remove(id)
                && start == req_start
                && cursor == req_end
            {
                return Some(name);
            }
            continue;
        }
        cursor += inline_unit_len(ce);
    }
    None
}

pub(super) fn allocate_deterministic_ref_bookmark(
    index: &PartIndex,
    prefix: &str,
    seed: u64,
) -> String {
    let base = format!("{prefix}{seed}");
    if index.bookmark(&base).is_none() {
        return base;
    }
    for suffix in 1..10_000usize {
        let candidate = format!("{base}_{suffix}");
        if index.bookmark(&candidate).is_none() {
            return candidate;
        }
    }
    format!("{base}_overflow")
}

pub(super) fn resolve_bookmark_xref_target(
    session: &mut EditorSession,
    insert_as: &str,
    h_flag: &str,
    map: &serde_json::Map<String, Value>,
) -> Result<XrefTargetSpec, CommandError> {
    let insert_para_id = session.ordered_selection().start.paragraph_id;
    let layout = session.ensure_print_layout_arc()?;
    let body_idx = session.store().body().index();
    let bm = req_str(map, "bookmark")?.to_owned();
    if body_idx.bookmark(&bm).is_none() {
        return Err(CommandError::BadRequest(format!(
            "bookmark `{bm}` not found"
        )));
    }
    let info = layout.bookmarks.get(&bm);
    let placeholder = match insert_as {
        "pageNumber" => info.map_or_else(|| "1".to_owned(), |b| b.display_page_number.clone()),
        "aboveBelow" => info
            .map(|b| relative_pos_label(body_idx.paragraphs(), b.paragraph_id, insert_para_id))
            .unwrap_or_else(|| "below".to_owned()),
        _ => info.map_or_else(|| bm.clone(), |b| b.text.clone()),
    };
    let instruction = match insert_as {
        "pageNumber" => format!("PAGEREF {bm}{h_flag}"),
        "aboveBelow" => format!("REF {bm} \\p{h_flag}"),
        _ => format!("REF {bm}{h_flag}"),
    };
    Ok(XrefTargetSpec {
        bookmark: bm,
        create_bm: None,
        instruction,
        placeholder,
    })
}

pub(super) fn resolve_target_para_and_span(
    session: &EditorSession,
    target_kind: &str,
    insert_as: &str,
    map: &serde_json::Map<String, Value>,
) -> Result<(NodeId, usize, usize, String, &'static str), CommandError> {
    let main_part = session.package().main_part();
    let body_idx = session.store().body().index();
    if matches!(target_kind, "footnote" | "endnote") {
        let (pid, pos, ord) = find_note_ref_in_body(
            main_part,
            body_idx,
            target_kind == "footnote",
            opt_i32(map, "noteId")?,
            opt_node_id(map, "paragraphId")?,
        )
        .ok_or_else(|| CommandError::BadRequest(format!("{target_kind} target not found")))?;
        let lim =
            find_element_in_part(main_part, pid).map_or(pos + 1, paragraph_bookmark_utf16_limit);
        return Ok((
            pid,
            pos.min(lim),
            (pos + 1).min(lim),
            ord.to_string(),
            "_RefNote",
        ));
    }
    if !matches!(target_kind, "heading" | "caption" | "numberedItem") {
        return Err(CommandError::BadRequest(format!(
            "unsupported cross-reference targetKind `{target_kind}`"
        )));
    }
    let pid = resolve_target_paragraph_id(body_idx, map)?;
    let para = find_element_in_part(main_part, pid)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    if target_kind == "caption" && insert_as == "labelAndNumber" {
        let (seq_end, lbl_text) = caption_label_seq_end_utf16(para).unwrap_or_else(|| {
            (
                paragraph_bookmark_utf16_limit(para),
                project_final_paragraph_text(para),
            )
        });
        return Ok((pid, 0, seq_end, lbl_text.trim().to_owned(), "_RefLbl"));
    }
    let end = paragraph_bookmark_utf16_limit(para);
    let txt = project_final_paragraph_text(para).trim().to_owned();
    Ok((pid, 0, end, txt, "_Ref"))
}

pub(super) fn resolve_target_paragraph_id(
    body_idx: &PartIndex,
    map: &serde_json::Map<String, Value>,
) -> Result<NodeId, CommandError> {
    if let Some(p) = opt_node_id(map, "paragraphId")? {
        return Ok(p);
    }
    if let Some(bm) = opt_str(map, "bookmark")? {
        return body_idx
            .bookmark(bm)
            .ok_or_else(|| CommandError::BadRequest(format!("bookmark `{bm}` not found")));
    }
    Err(CommandError::BadRequest(
        "missing target `paragraphId`".to_owned(),
    ))
}

pub(super) fn resolve_xref_target(
    session: &mut EditorSession,
    target_kind: &str,
    insert_as: &str,
    hyperlink: bool,
    map: &serde_json::Map<String, Value>,
) -> Result<XrefTargetSpec, CommandError> {
    let h_flag = if hyperlink { " \\h" } else { "" };
    if target_kind == "bookmark" {
        return resolve_bookmark_xref_target(session, insert_as, h_flag, map);
    }
    let (target_pid, bm_start, bm_end, default_text, prefix) =
        resolve_target_para_and_span(session, target_kind, insert_as, map)?;
    let insert_para_id = session.ordered_selection().start.paragraph_id;
    let layout = session.ensure_print_layout_arc()?;
    let main_part = session.package().main_part();
    let body_idx = session.store().body().index();
    let target_para = find_element_in_part(main_part, target_pid)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;

    let (bm_name, create_bm) =
        if let Some(existing) = find_existing_para_bookmark(target_para, bm_start, bm_end) {
            (existing, None)
        } else {
            check_target_node_editable(session, &StoryScope::Body, target_pid)?;
            let fresh = allocate_deterministic_ref_bookmark(body_idx, prefix, target_pid.0);
            let op = TreeDocOp::InsertBookmark {
                paragraph_id: target_pid,
                start: bm_start,
                end: bm_end,
                name: fresh.clone(),
            };
            (fresh, Some(op))
        };

    let instruction = match insert_as {
        "pageNumber" => format!("PAGEREF {bm_name}{h_flag}"),
        "aboveBelow" => format!("REF {bm_name} \\p{h_flag}"),
        "noteNumber" if matches!(target_kind, "footnote" | "endnote") => {
            format!("NOTEREF {bm_name}{h_flag}")
        }
        _ => format!("REF {bm_name}{h_flag}"),
    };
    let page_num = lookup_target_page_number(&layout, &bm_name, target_pid);
    let placeholder = match insert_as {
        "pageNumber" => page_num,
        "aboveBelow" => relative_pos_label(body_idx.paragraphs(), target_pid, insert_para_id),
        _ => default_text,
    };

    Ok(XrefTargetSpec {
        bookmark: bm_name,
        create_bm,
        instruction,
        placeholder,
    })
}

pub(super) fn lookup_target_page_number(
    layout: &DocumentLayout,
    bm_name: &str,
    target_pid: NodeId,
) -> String {
    layout
        .bookmarks
        .get(bm_name)
        .map(|b| b.display_page_number.clone())
        .or_else(|| {
            layout
                .caption_entries
                .iter()
                .find(|c| c.paragraph_id == target_pid)
                .map(|c| c.page_number.clone())
        })
        .unwrap_or_else(|| "1".to_owned())
}

pub(super) fn relative_pos_label(
    paragraphs: &[NodeId],
    target_pid: NodeId,
    current_pid: NodeId,
) -> String {
    let t_idx = paragraphs.iter().position(|&id| id == target_pid);
    let c_idx = paragraphs.iter().position(|&id| id == current_pid);
    match (t_idx, c_idx) {
        (Some(t), Some(c)) if t < c => "above".to_owned(),
        _ => "below".to_owned(),
    }
}

pub(super) fn exec_insert_cross_reference(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "targetKind",
            "insertAs",
            "hyperlink",
            "bookmark",
            "paragraphId",
            "noteId",
            "offset",
        ],
    )?;
    ensure_selection_editable(session)?;

    let target_kind = opt_str(map, "targetKind")?.unwrap_or_else(|| {
        if map.contains_key("bookmark") && !map.contains_key("paragraphId") {
            "bookmark"
        } else {
            "heading"
        }
    });
    let insert_as = match opt_str(map, "insertAs")? {
        None => {
            if matches!(target_kind, "footnote" | "endnote") {
                "noteNumber"
            } else {
                "text"
            }
        }
        Some(v @ ("text" | "pageNumber" | "labelAndNumber" | "aboveBelow" | "noteNumber")) => v,
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "unsupported `insertAs` mode `{other}`"
            )));
        }
    };
    let hyperlink = opt_bool(map, "hyperlink")?.unwrap_or(true);
    let resolved = resolve_xref_target(session, target_kind, insert_as, hyperlink, map)?;

    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let insert_pid = ordered.start.paragraph_id;
    let insert_offset =
        opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let insert_field_op = TreeDocOp::InsertComplexField {
        paragraph_id: insert_pid,
        offset: insert_offset,
        instruction: resolved.instruction.clone(),
        result: Some(resolved.placeholder.clone()),
    };

    let bm_created = resolved.create_bm.is_some();
    if let Some(bm_op) = resolved.create_bm {
        if matches!(story, StoryScope::Body) {
            session.transact_story(
                StoryScope::Body,
                [bm_op, insert_field_op],
                TransactionOptions::interactive(),
            )?;
        } else {
            let sel_before = session.final_selection_mark();
            session.with_atomic_package_undo(story.clone(), Some(sel_before), |store| {
                store.transact_story(
                    StoryScope::Body,
                    [bm_op],
                    TransactionOptions::with_history(false),
                )?;
                store.transact_story(
                    story,
                    [insert_field_op],
                    TransactionOptions::with_history(false),
                )?;
                Ok(((), Some(sel_before)))
            })?;
        }
    } else {
        session.transact_story(story, [insert_field_op], TransactionOptions::interactive())?;
    }

    Ok((
        true,
        json!({
            "bookmark": resolved.bookmark,
            "instruction": resolved.instruction,
            "placeholder": resolved.placeholder,
            "bookmarkCreated": bm_created,
        }),
    ))
}

pub(super) fn slice_utf16_range(text: &str, start_u16: usize, end_u16: usize) -> String {
    if start_u16 >= end_u16 {
        return String::new();
    }
    let mut out = String::new();
    let mut pos = 0usize;
    for ch in text.chars() {
        let next = pos + ch.len_utf16();
        if next > start_u16 && pos < end_u16 {
            out.push(ch);
        }
        pos = next;
        if pos >= end_u16 {
            break;
        }
    }
    out
}

pub(super) fn selected_plain_text_for_index(session: &EditorSession) -> String {
    if session.selection().is_collapsed() {
        return String::new();
    }
    let ordered = session.ordered_selection();
    let Some(part) = story_part(session.package(), session.selection().story()) else {
        return String::new();
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return String::new();
    };
    let full = project_final_paragraph_text(para);
    let start = u32_to_usize(ordered.start.utf16_offset);
    let end = if ordered.start.paragraph_id == ordered.end.paragraph_id {
        u32_to_usize(ordered.end.utf16_offset)
    } else {
        full.encode_utf16().count()
    };
    slice_utf16_range(&full, start, end).trim().to_owned()
}

pub(super) fn exec_insert_mark_tc_entry(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["paragraphId", "offset", "text", "level", "identifier"],
    )?;
    ensure_selection_editable(session)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    check_target_node_editable(session, &story, paragraph_id)?;
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let text = if let Some(t) = opt_str(map, "text")? {
        t.to_owned()
    } else {
        let sel = selected_plain_text_for_index(session);
        if sel.is_empty() {
            return Err(CommandError::BadRequest(
                "insert.markTcEntry requires `text` or non-empty selection".to_owned(),
            ));
        }
        sel
    };
    let lvl_u64 = opt_u64(map, "level")?.unwrap_or(1);
    let level = u8::try_from(lvl_u64)
        .ok()
        .filter(|v| (1..=9).contains(v))
        .ok_or_else(|| CommandError::BadRequest("TC `level` must be in 1..=9".to_owned()))?;
    let identifier = opt_str(map, "identifier")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    session.transact_story(
        story,
        [TreeDocOp::InsertTcEntry {
            paragraph_id,
            offset,
            text: text.clone(),
            level,
            identifier,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((
        true,
        json!({ "paragraphId": paragraph_id.0, "text": text, "level": level }),
    ))
}

pub(super) fn exec_insert_mark_index_entry(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "paragraphId",
            "offset",
            "mainEntry",
            "subEntry",
            "crossRef",
            "rangeBookmark",
            "bold",
            "italic",
            "markAll",
        ],
    )?;
    ensure_selection_editable(session)?;

    let selected = selected_plain_text_for_index(session);
    let main_entry = opt_str(map, "mainEntry")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| selected.clone());
    if main_entry.is_empty() {
        return Err(CommandError::BadRequest(
            "insert.markIndexEntry requires `mainEntry` or non-empty selection".to_owned(),
        ));
    }
    let spec = IndexEntrySpec {
        main_entry,
        sub_entry: opt_str(map, "subEntry")?
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        cross_ref: opt_str(map, "crossRef")?
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        range_bookmark: opt_str(map, "rangeBookmark")?
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        bold: opt_bool(map, "bold")?.unwrap_or(false),
        italic: opt_bool(map, "italic")?.unwrap_or(false),
    };
    let mark_all = opt_bool(map, "markAll")?.unwrap_or(false);

    if !mark_all {
        let story = session.selection().story().clone();
        let ordered = session.ordered_selection();
        let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
        check_target_node_editable(session, &story, paragraph_id)?;
        let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.end.utf16_offset));
        session.transact_story(
            story,
            [TreeDocOp::InsertXeEntry {
                paragraph_id,
                offset,
                spec: spec.clone(),
            }],
            TransactionOptions::interactive(),
        )?;
        return Ok((
            true,
            json!({ "markedCount": 1, "mainEntry": spec.main_entry }),
        ));
    }

    let search_term = if !selected.is_empty() {
        selected
    } else {
        spec.main_entry.clone()
    };
    let rules = vec![ConcordanceRule {
        search_term,
        spec: spec.clone(),
    }];
    let ops = collect_body_xe_ops_for_rules(session.package().main_part(), &rules);
    let marked_count = ops.len();
    if marked_count > 0 {
        session.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
    }
    Ok((
        marked_count > 0,
        json!({ "markedCount": marked_count, "mainEntry": spec.main_entry }),
    ))
}

pub(super) fn parse_compiled_index_paragraphs(
    raw: Option<&Value>,
) -> Result<Vec<CompiledIndexParagraph>, CommandError> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`paragraphs` must be an array".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item.as_object().ok_or_else(|| {
            CommandError::BadRequest("index paragraph entry must be an object".to_owned())
        })?;
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| CommandError::BadRequest("index paragraph missing `text`".to_owned()))?
            .to_owned();
        let style_id = obj
            .get("styleId")
            .and_then(Value::as_str)
            .unwrap_or("Index1")
            .to_owned();
        let is_heading = obj
            .get("isHeading")
            .and_then(Value::as_bool)
            .unwrap_or(style_id == "IndexHeading");
        out.push(CompiledIndexParagraph {
            text,
            style_id,
            is_heading,
        });
    }
    Ok(out)
}

pub(super) fn exec_insert_index(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "insertAfterParagraphId",
            "columns",
            "headingLetter",
            "runIn",
            "entryType",
            "separator",
            "paragraphs",
        ],
    )?;
    ensure_selection_editable(session)?;
    if !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.bodyOnlyToc"),
        )));
    }
    let insert_after_paragraph_id = if map.contains_key("insertAfterParagraphId") {
        opt_node_id(map, "insertAfterParagraphId")?
    } else {
        Some(session.ordered_selection().start.paragraph_id)
    };
    if let Some(pid) = insert_after_paragraph_id {
        check_target_node_editable(session, &StoryScope::Body, pid)?;
    }

    let cols_u64 = opt_u64(map, "columns")?.unwrap_or(2);
    let columns = u8::try_from(cols_u64)
        .ok()
        .filter(|c| (1..=4).contains(c))
        .ok_or_else(|| CommandError::BadRequest("index `columns` must be in 1..=4".to_owned()))?;
    let heading_letter = opt_bool(map, "headingLetter")?.unwrap_or(true);
    let run_in = opt_bool(map, "runIn")?.unwrap_or(false);
    let entry_type = opt_str(map, "entryType")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let separator = opt_str(map, "separator")?.unwrap_or(", ").to_owned();

    let paragraphs = if map.get("paragraphs").is_some() {
        parse_compiled_index_paragraphs(map.get("paragraphs"))?
    } else {
        let layout = session.ensure_print_layout_arc()?;
        let spec = IndexSpec {
            columns,
            heading_template: heading_letter.then(|| "A".to_owned()),
            separator: separator.clone(),
            run_in,
            entry_type: entry_type.clone(),
        };
        let groups =
            build_alphabetical_index_entries(&layout.index_entries, &spec, &layout.bookmarks);
        format_index_paragraphs(&groups, &spec)
    };

    let change = session.transact_story(
        StoryScope::Body,
        [TreeDocOp::InsertIndex {
            insert_after_paragraph_id,
            columns,
            heading_letter,
            run_in,
            entry_type,
            separator: (separator != ", ").then_some(separator),
            paragraphs,
        }],
        TransactionOptions::interactive(),
    )?;
    let index_id = change.created_nodes.iter().copied().find(|&id| {
        find_element_in_part(session.package().main_part(), id).is_some_and(|e| e.is_wml("sdt"))
    });
    Ok((true, json!({ "indexId": index_id.map(|id| id.0) })))
}
