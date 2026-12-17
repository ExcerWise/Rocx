use super::{
    CaretPosition, CommandError, DocumentSelection, EditorSession, EquationInput, NodeId, NodeKind,
    OoxmlElement, OoxmlNode, PageFieldKind, StoreRejection, StoryScope, TransactionOptions,
    TreeDocOp, Value, XmlNamespace, check_paragraphs_unprotected, check_target_node_editable,
    collect_table_cell_ids, ensure_selection_editable, find_element_in_part,
    first_child_element_by_name, first_paragraph_inside, json, localized_reason, obj_or_empty,
    omml_to_latex, opt_bool, opt_node_id, opt_node_id_list, opt_str, opt_u64, opt_usize,
    parse_text_table_separator, parse_toc_entries, project_final_paragraph_text_nodes,
    reject_unknown_keys, req_str, resolve_table_location, sanitize_hyperlink_url,
    serialize_ooxml_element, story_part, story_part_and_id, u32_to_usize,
};

pub(super) fn find_parent_element(root: &OoxmlElement, target_id: NodeId) -> Option<&OoxmlElement> {
    for child in &root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.id == target_id {
            return Some(root);
        }
        if let Some(found) = find_parent_element(ce, target_id) {
            return Some(found);
        }
    }
    None
}

pub(super) fn resolve_selected_contiguous_paragraphs(
    session: &EditorSession,
    story: &StoryScope,
) -> Result<Vec<NodeId>, CommandError> {
    let sel = session.ordered_selection();
    let start_id = sel.start.paragraph_id;
    let end_id = sel.end.paragraph_id;
    if start_id == end_id {
        return Ok(vec![start_id]);
    }
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let parent = find_parent_element(&part.root, start_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected paragraphs must share the same container".to_owned(),
        ))
    })?;
    let start_idx = parent
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.id == start_id));
    let end_idx = parent
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.id == end_id));
    let (Some(s_idx), Some(e_idx)) = (start_idx, end_idx) else {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected paragraphs must share the same container".to_owned(),
        )));
    };
    let (lo, hi) = if s_idx <= e_idx {
        (s_idx, e_idx)
    } else {
        (e_idx, s_idx)
    };
    let mut ids = Vec::new();
    for node in &parent.children[lo..=hi] {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if elem.kind == NodeKind::Paragraph {
            ids.push(elem.id);
        } else if matches!(
            elem.kind,
            NodeKind::Table | NodeKind::ContentControl | NodeKind::SubDoc
        ) {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "selected paragraphs must be contiguous".to_owned(),
            )));
        }
    }
    Ok(ids)
}

pub(super) fn exec_convert_text_to_table(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["paragraphIds", "separator", "customChar", "columnCount"],
    )?;
    ensure_selection_editable(session)?;
    let story = session.selection().story().clone();
    let paragraph_ids = match opt_node_id_list(map, "paragraphIds")? {
        Some(ids) => ids,
        None => resolve_selected_contiguous_paragraphs(session, &story)?,
    };
    let separator = parse_text_table_separator(map)?;
    let column_count = opt_usize(map, "columnCount")?;

    {
        let (part_id, part) = story_part_and_id(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        check_paragraphs_unprotected(session, &story, &part_id, &part.root, &paragraph_ids)?;
    }

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::ConvertTextToTable {
            paragraph_ids,
            separator,
            column_count,
        }],
        TransactionOptions::interactive(),
    )?;

    let (table_id, cell_ids, first_para) = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let table_id = change
            .created_nodes
            .iter()
            .copied()
            .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.is_wml("tbl")))
            .ok_or_else(|| CommandError::BadRequest("converted table missing".to_owned()))?;
        let tbl_elem = find_element_in_part(part, table_id)
            .ok_or_else(|| CommandError::BadRequest("converted table missing".to_owned()))?;
        let mut cells = Vec::new();
        collect_table_cell_ids(tbl_elem, &mut cells);
        let first_p = cells
            .first()
            .and_then(|&cid| find_element_in_part(part, cid).and_then(first_paragraph_inside));
        (table_id, cells, first_p)
    };

    if let Some(pid) = first_para {
        let part_id = session.selection().part_id().clone();
        session.set_selection(DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 0,
            },
        ))?;
    }
    let cell_u64s: Vec<u64> = cell_ids.iter().map(|c| c.0).collect();
    Ok((true, json!({ "tableId": table_id.0, "cellIds": cell_u64s })))
}

pub(super) fn exec_convert_table_to_text(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tableId", "separator", "customChar"])?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let separator = parse_text_table_separator(map)?;
    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::ConvertTableToText {
            table_id,
            separator,
        }],
        TransactionOptions::interactive(),
    )?;

    let para_ids: Vec<NodeId> = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        change
            .created_nodes
            .iter()
            .copied()
            .filter(|&id| {
                find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Paragraph)
            })
            .collect()
    };
    if let Some(&first_p) = para_ids.first() {
        let part_id = session.selection().part_id().clone();
        session.set_selection(DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id,
                paragraph_id: first_p,
                utf16_offset: 0,
            },
        ))?;
    }
    let para_u64s: Vec<u64> = para_ids.iter().map(|p| p.0).collect();
    Ok((true, json!({ "paragraphIds": para_u64s })))
}

pub(super) fn exec_insert_hyperlink(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw_url = opt_str(map, "url")?.map(ToOwned::to_owned);
    let sanitized_url = match &raw_url {
        None => None,
        Some(u) => Some(sanitize_hyperlink_url(u).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                "unsafe hyperlink URL rejected: `{u}`"
            )))
        })?),
    };
    let anchor = opt_str(map, "anchor")?.map(ToOwned::to_owned);
    let tooltip = opt_str(map, "tooltip")?.map(ToOwned::to_owned);
    if sanitized_url.is_none() && anchor.is_none() {
        return Err(CommandError::BadRequest(
            "insert.hyperlink requires `url` or `anchor`".to_owned(),
        ));
    }

    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let explicit_start = opt_usize(map, "start")?;
    let explicit_end = opt_usize(map, "end")?;
    let display_text = opt_str(map, "text")?;

    let mut ops = Vec::new();
    let (start, end) = match (explicit_start, explicit_end) {
        (Some(s), Some(e)) => (s, e),
        _ if !is_collapsed && ordered.start.paragraph_id == ordered.end.paragraph_id => (
            u32_to_usize(ordered.start.utf16_offset),
            u32_to_usize(ordered.end.utf16_offset),
        ),
        _ => {
            let txt = display_text.ok_or_else(|| {
                CommandError::BadRequest(
                    "select range or pass `text` for insert.hyperlink".to_owned(),
                )
            })?;
            let len16 = txt.encode_utf16().count();
            if len16 == 0 {
                return Err(CommandError::BadRequest(
                    "hyperlink text cannot be empty".to_owned(),
                ));
            }
            let s = u32_to_usize(ordered.start.utf16_offset);
            ops.push(TreeDocOp::InsertText {
                paragraph_id,
                offset: s,
                text: txt.to_owned(),
            });
            (s, s + len16)
        }
    };

    ops.push(TreeDocOp::InsertHyperlink {
        paragraph_id,
        start,
        end,
        url: sanitized_url,
        anchor,
        tooltip,
    });
    let change = session.transact_story(story.clone(), ops, TransactionOptions::interactive())?;
    let hyperlink_id = story_part(session.package(), &story).and_then(|part| {
        change
            .created_nodes
            .iter()
            .copied()
            .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.is_wml("hyperlink")))
    });
    Ok((true, json!({ "hyperlinkId": hyperlink_id.map(|id| id.0) })))
}

pub(super) fn exec_remove_hyperlink(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let story = session.selection().story().clone();
    let hyperlink_id = match opt_node_id(map, "hyperlinkId")? {
        Some(id) => id,
        None => {
            let ordered = session.ordered_selection();
            let part = story_part(session.package(), &story)
                .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
            let para = find_element_in_part(part, ordered.start.paragraph_id)
                .ok_or_else(|| CommandError::BadRequest("paragraph missing".to_owned()))?;
            first_child_element_by_name(para, "hyperlink")
                .ok_or_else(|| CommandError::BadRequest("no hyperlink at caret".to_owned()))?
        }
    };
    session.transact_story(
        story,
        [TreeDocOp::RemoveHyperlink { hyperlink_id }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_insert_bookmark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let name = req_str(map, "name")?.to_owned();
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let start = opt_usize(map, "start")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let end = opt_usize(map, "end")?.unwrap_or(
        if ordered.start.paragraph_id == ordered.end.paragraph_id {
            u32_to_usize(ordered.end.utf16_offset)
        } else {
            start
        },
    );
    session.transact_story(
        story,
        [TreeDocOp::InsertBookmark {
            paragraph_id,
            start,
            end,
            name,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_delete_bookmark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let name = req_str(map, "name")?.to_owned();
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::DeleteBookmark { name }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_insert_page_field(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let placeholder = opt_str(map, "placeholder")?.map(ToOwned::to_owned);
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = ordered.start.paragraph_id;
    let offset = u32_to_usize(ordered.start.utf16_offset);
    let op = match opt_str(map, "kind")?.unwrap_or("page") {
        "page" | "PAGE" => TreeDocOp::InsertPageField {
            paragraph_id,
            offset,
            kind: PageFieldKind::Page,
            placeholder,
        },
        "numPages" | "NUMPAGES" => TreeDocOp::InsertPageField {
            paragraph_id,
            offset,
            kind: PageFieldKind::NumPages,
            placeholder,
        },
        "sectionPages" | "SECTIONPAGES" => TreeDocOp::InsertPageField {
            paragraph_id,
            offset,
            kind: PageFieldKind::SectionPages,
            placeholder,
        },
        "date" | "DATE" => TreeDocOp::InsertComplexField {
            paragraph_id,
            offset,
            instruction: "DATE".to_owned(),
            result: Some(placeholder.unwrap_or_else(|| "2026-01-01".to_owned())),
        },
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported page field kind `{other}`"
            )));
        }
    };
    session.transact_story(story, [op], TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

pub(super) fn parse_equation_input_params(
    map: &serde_json::Map<String, Value>,
    cmd_name: &str,
) -> Result<EquationInput, CommandError> {
    let latex = opt_str(map, "latex")?;
    let omml_xml = opt_str(map, "ommlXml")?;
    let linear_text = opt_str(map, "linearText")?;
    let display = opt_bool(map, "display")?.unwrap_or(false);
    match (latex, omml_xml, linear_text) {
        (Some(src), None, None) => Ok(EquationInput::Latex {
            source: src.to_owned(),
            display,
        }),
        (None, Some(xml), None) => Ok(EquationInput::OmmlXml(xml.to_owned())),
        (None, None, Some(txt)) => Ok(EquationInput::Linear {
            text: txt.to_owned(),
            display,
        }),
        (None, None, None) => Err(CommandError::BadRequest(format!(
            "{cmd_name} requires `latex`, `linearText`, or `ommlXml`"
        ))),
        _ => Err(CommandError::BadRequest(format!(
            "{cmd_name} accepts only one of `latex`, `linearText`, or `ommlXml`"
        ))),
    }
}

pub(super) fn find_first_equation_in_elem(elem: &OoxmlElement) -> Option<NodeId> {
    if elem.namespace == XmlNamespace::Omml
        && matches!(elem.local_name.as_ref(), "oMathPara" | "oMath")
    {
        return Some(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_first_equation_in_elem(ce)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn resolve_target_equation_id(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<NodeId, CommandError> {
    if let Some(id) = opt_node_id(map, "equationId")? {
        return Ok(id);
    }
    let part = story_part(session.package(), session.selection().story()).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let para = find_element_in_part(part, session.ordered_selection().start.paragraph_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    find_first_equation_in_elem(para)
        .ok_or_else(|| CommandError::BadRequest("missing `equationId`".to_owned()))
}

pub(super) fn read_equation_summary_json(
    session: &EditorSession,
    equation_id: NodeId,
) -> Result<Value, CommandError> {
    let part = story_part(session.package(), session.selection().story()).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let eq = find_element_in_part(part, equation_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    if eq.namespace != XmlNamespace::Omml
        || !matches!(eq.local_name.as_ref(), "oMath" | "oMathPara")
    {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "target node is not an OMML equation".to_owned(),
        )));
    }
    let display = eq.local_name.as_ref() == "oMathPara";
    let latex = omml_to_latex(eq);
    let omml_xml = serialize_ooxml_element(eq)
        .map_err(|e| CommandError::Rejected(StoreRejection::InvalidOperation(e.to_string())))?;
    Ok(json!({
        "equationId": equation_id.0,
        "display": display,
        "latex": latex,
        "ommlXml": omml_xml,
    }))
}

pub(super) fn exec_insert_equation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "latex",
            "display",
            "ommlXml",
            "linearText",
            "paragraphId",
            "offset",
        ],
    )?;
    let equation = parse_equation_input_params(map, "insert.equation")?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertEquation {
            paragraph_id,
            offset,
            equation,
        }],
        TransactionOptions::interactive(),
    )?;
    let eq_id = story_part(session.package(), &story).and_then(|part| {
        change.created_nodes.iter().copied().find(|&id| {
            find_element_in_part(part, id)
                .is_some_and(|e| matches!(e.local_name.as_ref(), "oMath" | "oMathPara"))
        })
    });
    Ok((true, json!({ "equationId": eq_id.map(|id| id.0) })))
}

pub(super) fn exec_equation_update(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["equationId", "latex", "display", "ommlXml", "linearText"],
    )?;
    let equation_id = resolve_target_equation_id(session, map)?;
    let equation = parse_equation_input_params(map, "equation.update")?;
    let story = session.selection().story().clone();
    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::UpdateEquation {
            equation_id,
            equation,
        }],
        TransactionOptions::interactive(),
    )?;
    let surviving_id = story_part(session.package(), &story)
        .and_then(|part| {
            if find_element_in_part(part, equation_id).is_some() {
                Some(equation_id)
            } else {
                change.dirty_nodes.iter().copied().rev().find(|&id| {
                    find_element_in_part(part, id).is_some_and(|e| {
                        e.namespace == XmlNamespace::Omml
                            && matches!(e.local_name.as_ref(), "oMath" | "oMathPara")
                    })
                })
            }
        })
        .unwrap_or(equation_id);
    Ok((true, read_equation_summary_json(session, surviving_id)?))
}

pub(super) fn exec_equation_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["equationId"])?;
    let equation_id = resolve_target_equation_id(session, map)?;
    Ok((false, read_equation_summary_json(session, equation_id)?))
}

pub(super) fn exec_remove_equation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let equation_id = opt_node_id(map, "equationId")?
        .ok_or_else(|| CommandError::BadRequest("missing `equationId`".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::RemoveEquation { equation_id }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

pub(super) fn exec_insert_toc(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    if !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.bodyOnlyToc"),
        )));
    }
    let anchor_block_id = opt_node_id(map, "anchorBlockId")?
        .unwrap_or(session.ordered_selection().start.paragraph_id);
    let insert_after = opt_bool(map, "insertAfter")?.unwrap_or(true);
    let heading_max_level = u8::try_from(opt_u64(map, "headingMaxLevel")?.unwrap_or(3))
        .map_err(|_| CommandError::BadRequest("invalid headingMaxLevel".to_owned()))?;
    let entries = parse_toc_entries(map.get("entries"))?;
    let change = session.transact_story(
        StoryScope::Body,
        [TreeDocOp::InsertToc {
            anchor_block_id,
            insert_after,
            heading_max_level,
            entries,
        }],
        TransactionOptions::interactive(),
    )?;
    let toc_id = change.created_nodes.iter().copied().find(|&id| {
        find_element_in_part(session.package().main_part(), id).is_some_and(|e| e.is_wml("sdt"))
    });
    Ok((true, json!({ "tocId": toc_id.map(|id| id.0) })))
}

pub(super) fn inline_unit_len(elem: &OoxmlElement) -> usize {
    match elem.kind {
        NodeKind::Text => elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_text)
            .map(|t| t.value.encode_utf16().count())
            .sum(),
        _ if elem.is_wml("tab")
            || elem.is_wml("br")
            || elem.is_wml("cr")
            || elem.is_wml("noBreakHyphen")
            || elem.is_wml("softHyphen")
            || elem.is_wml("sym")
            || elem.is_wml("footnoteReference")
            || elem.is_wml("endnoteReference")
            || elem.is_wml("drawing")
            || elem.is_wml("object")
            || elem.is_wml("pict")
            || elem.local_name.as_ref() == "oMath" =>
        {
            1
        }
        _ if elem.is_wml("del")
            || elem.is_wml("moveFrom")
            || matches!(
                elem.kind,
                NodeKind::DeletedText
                    | NodeKind::ParagraphProperties
                    | NodeKind::BookmarkStart
                    | NodeKind::BookmarkEnd
                    | NodeKind::FldChar
                    | NodeKind::InstrText
            ) =>
        {
            0
        }
        _ => elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|c| inline_unit_len(c))
            .sum(),
    }
}

pub(super) fn paragraph_bookmark_utf16_limit(para: &OoxmlElement) -> usize {
    para.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind != NodeKind::ParagraphProperties)
        .map(|c| inline_unit_len(c))
        .sum()
}

pub(super) fn caption_label_seq_end_utf16(para: &OoxmlElement) -> Option<(usize, String)> {
    let mut cursor = 0usize;
    let mut label_text = String::new();
    let mut seq_depth = 0usize;
    let mut in_seq_complex = false;

    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if matches!(
            ce.kind,
            NodeKind::ParagraphProperties | NodeKind::BookmarkStart | NodeKind::BookmarkEnd
        ) {
            continue;
        }
        let len = inline_unit_len(ce);
        cursor += len;
        label_text.push_str(&project_final_paragraph_text_nodes(&ce.children));
        if ce.kind == NodeKind::FldSimple && instr_starts_with_ci(ce.wml_attr("instr"), "SEQ") {
            return Some((cursor, label_text));
        }
        if step_complex_seq_child(ce, &mut seq_depth, &mut in_seq_complex) {
            return Some((cursor, label_text));
        }
    }
    None
}

pub(super) fn instr_starts_with_ci(instr: Option<&str>, prefix: &str) -> bool {
    instr.is_some_and(|s| s.trim_start().to_ascii_uppercase().starts_with(prefix))
}

pub(super) fn step_complex_seq_child(
    run: &OoxmlElement,
    seq_depth: &mut usize,
    in_seq_complex: &mut bool,
) -> bool {
    for sub in &run.children {
        let Some(se) = sub.as_element() else {
            continue;
        };
        if se.kind == NodeKind::InstrText
            && se
                .children
                .iter()
                .filter_map(OoxmlNode::as_text)
                .any(|t| instr_starts_with_ci(Some(&t.value), "SEQ"))
        {
            *in_seq_complex = true;
        }
        if se.kind == NodeKind::FldChar {
            match se.wml_attr("fldCharType") {
                Some("begin") => *seq_depth += 1,
                Some("end") => {
                    *seq_depth = seq_depth.saturating_sub(1);
                    if *in_seq_complex && *seq_depth == 0 {
                        return true;
                    }
                }
                _ => {}
            }
        }
    }
    false
}
