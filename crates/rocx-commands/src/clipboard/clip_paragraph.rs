use super::{
    ACCEPTED_RUN_PROPERTIES, BTreeSet, ClipBlock, ClipDocument, ClipInline, ClipLink,
    ClipParagraph, CommandError, DocumentSelection, EditorSession, MAX_INLINE_DEPTH,
    MaterializeConfig, NodeId, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlProperty,
    OrderedSelection, ParagraphOffsetMap, PartId, PasteMode, StoreRejection, StoryScope,
    TrackedAuthoringConfig, TrackedAuthoringEngine, TrackedDeleteView, TransactionOptions,
    TreeDocOp, TreePackageStore, XmlNamespace, build_image_post_insert_ops,
    collect_story_paragraphs,
    delete_non_collapsed_in_store, extract_run_d8_props_at_offset, find_element_in_part,
    insert_clip_table, is_skipped_visible_elem, parse_plain_text, project_final_paragraph_text,
    render_plain_text, story_part, story_part_id, upsert_prop,
};

pub(super) fn flatten_doc_to_plain(doc: &ClipDocument) -> Result<ClipDocument, CommandError> {
    let plain = render_plain_text(doc)?;
    Ok(parse_plain_text(&plain))
}

pub(super) fn snapshot_dest_run_props(
    session: &EditorSession,
    story: &StoryScope,
) -> Vec<OoxmlProperty> {
    if let Some(pending) = session.pending_run_props() {
        return pending.to_vec();
    }
    let ordered = session.ordered_selection();
    let final_off = session.projected_to_final_caret(
        story,
        ordered.start.paragraph_id,
        usize::try_from(ordered.start.utf16_offset).unwrap_or(0),
    );
    let Some(part) = story_part(session.package(), story) else {
        return Vec::new();
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return Vec::new();
    };
    extract_run_d8_props_at_offset(para, final_off)
}

pub(crate) fn insert_clip_blocks_at(
    store: &mut TreePackageStore,
    story: &StoryScope,
    mut cursor: (NodeId, usize),
    doc: &ClipDocument,
    dest_rpr: &[OoxmlProperty],
    paste_mode: PasteMode,
    tracked: Option<&TrackedAuthoringConfig>,
) -> Result<(NodeId, usize), CommandError> {
    let part_id = story_part_id(store.package(), story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    let total_blocks = doc.blocks.len();
    for (idx, block) in doc.blocks.iter().enumerate() {
        match block {
            ClipBlock::Paragraph(p) => {
                if idx > 0 {
                    let prev_was_para = matches!(doc.blocks[idx - 1], ClipBlock::Paragraph(_));
                    if prev_was_para {
                        cursor = split_para_at_cursor(store, story, &part_id, cursor, tracked)?;
                    }
                }
                let _ = insert_clip_paragraph(
                    store,
                    story,
                    &mut cursor,
                    p,
                    dest_rpr,
                    (paste_mode, idx > 0),
                    tracked,
                )?;
            }
            ClipBlock::Table(tbl) => {
                let has_more = idx + 1 < total_blocks;
                cursor =
                    insert_clip_table(store, story, cursor, tbl, dest_rpr, paste_mode, has_more)?;
            }
        }
    }
    Ok(cursor)
}

pub(super) fn materialize_inner(
    store: &mut TreePackageStore,
    story: &StoryScope,
    sel: &DocumentSelection,
    ordered: &OrderedSelection,
    doc: &ClipDocument,
    dest_rpr: &[OoxmlProperty],
    cfg: MaterializeConfig<'_>,
) -> Result<(bool, NodeId, usize), CommandError> {
    let rev_before = store.revision();
    let initial_cursor = delete_selection_for_paste(store, story, sel, ordered, cfg)?;
    let cursor = insert_clip_blocks_at(
        store,
        story,
        initial_cursor,
        doc,
        dest_rpr,
        cfg.paste_mode,
        cfg.tracked,
    )?;

    Ok((store.revision() != rev_before, cursor.0, cursor.1))
}

pub(super) fn delete_selection_for_paste(
    store: &mut TreePackageStore,
    story: &StoryScope,
    sel: &DocumentSelection,
    ordered: &OrderedSelection,
    cfg: MaterializeConfig<'_>,
) -> Result<(NodeId, usize), CommandError> {
    if let Some(drawing_id) = sel.selected_drawing()
        && sel.is_caret_collapsed()
    {
        if cfg.tracked.is_some() {
            return Err(CommandError::Rejected(
                StoreRejection::TrackedChangesUnsupported,
            ));
        }
        store.transact_story(
            story.clone(),
            [TreeDocOp::DeleteDrawing { drawing_id }],
            TransactionOptions::with_history(false),
        )?;
        let raw_off = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
        let max_off = story_part(store.package(), story)
            .and_then(|part| find_element_in_part(part, ordered.start.paragraph_id))
            .map_or(0, |para| {
                project_final_paragraph_text(para).encode_utf16().count()
            });
        return Ok((ordered.start.paragraph_id, raw_off.min(max_off)));
    }

    if !sel.table_cells().is_empty() {
        if let Some(auth_cfg) = cfg.tracked {
            clear_table_cells_tracked_in_store(store, story, sel.table_cells(), auth_cfg)?;
        } else {
            clear_table_cells_contents_in_store(store, story, sel.table_cells())?;
        }
        return Ok((ordered.start.paragraph_id, 0));
    }

    if !sel.is_caret_collapsed() {
        return delete_non_collapsed_in_store(
            store,
            story,
            ordered,
            TrackedDeleteView {
                mode: cfg.markup_mode,
                filter: cfg.markup_filter,
                tracked: cfg.tracked,
            },
        );
    }

    let proj_off = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
    let final_off = story_part(store.package(), story)
        .and_then(|part| {
            find_element_in_part(part, ordered.start.paragraph_id).map(|para| (part, para))
        })
        .map_or(proj_off, |(part, para)| {
            ParagraphOffsetMap::build_in_part(part, para, cfg.markup_mode, cfg.markup_filter)
                .proj_to_final_insert(proj_off)
        });
    Ok((ordered.start.paragraph_id, final_off))
}

pub(super) fn collect_clear_table_cell_spans(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    cell_ids: &[NodeId],
) -> Vec<(NodeId, usize)> {
    let Some(part) = story_part(pkg, story) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen_paras = BTreeSet::new();
    for &cid in cell_ids {
        let Some(tc) = find_element_in_part(part, cid) else {
            continue;
        };
        for child in &tc.children {
            if let Some(p) = child.as_element().filter(|e| e.kind == NodeKind::Paragraph)
                && seen_paras.insert(p.id)
            {
                let len16 = project_final_paragraph_text(p).encode_utf16().count();
                if len16 > 0 {
                    out.push((p.id, len16));
                }
            }
        }
    }
    out
}

pub(super) fn build_clear_table_cells_ops(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    cell_ids: &[NodeId],
) -> Vec<TreeDocOp> {
    collect_clear_table_cell_spans(pkg, story, cell_ids)
        .into_iter()
        .map(|(paragraph_id, len16)| TreeDocOp::DeleteText {
            paragraph_id,
            start: 0,
            end: len16,
        })
        .collect()
}

pub(super) fn clear_table_cells_tracked_in_store(
    store: &mut TreePackageStore,
    story: &StoryScope,
    cell_ids: &[NodeId],
    cfg: &TrackedAuthoringConfig,
) -> Result<(), CommandError> {
    let Some(part_id) = story_part_id(store.package(), story) else {
        return Ok(());
    };
    let spans = collect_clear_table_cell_spans(store.package(), story, cell_ids);
    for (pid, len16) in spans {
        TrackedAuthoringEngine::delete_range(store, &part_id, pid, 0, len16, cfg)?;
    }
    Ok(())
}

pub(super) fn clear_table_cells_contents_in_store(
    store: &mut TreePackageStore,
    story: &StoryScope,
    cell_ids: &[NodeId],
) -> Result<(), CommandError> {
    let ops = build_clear_table_cells_ops(store.package(), story, cell_ids);
    if !ops.is_empty() {
        store.transact_story(story.clone(), ops, TransactionOptions::with_history(false))?;
    }
    Ok(())
}

pub(crate) fn clear_table_cells_contents(
    session: &mut EditorSession,
    story: &StoryScope,
    cell_ids: &[NodeId],
) -> Result<(), CommandError> {
    if let Some(cfg) = session.tracked_authoring_config_opt() {
        let sel_mark = Some(session.final_selection_mark());
        session.with_atomic_package_undo(story.clone(), sel_mark, |store| {
            clear_table_cells_tracked_in_store(store, story, cell_ids, &cfg)?;
            Ok(((), sel_mark))
        })?;
        return Ok(());
    }
    let ops = build_clear_table_cells_ops(session.package(), story, cell_ids);
    if !ops.is_empty() {
        session.transact_story(story.clone(), ops, TransactionOptions::interactive())?;
    }
    Ok(())
}

pub(super) fn split_para_at_cursor(
    store: &mut TreePackageStore,
    story: &StoryScope,
    part_id: &PartId,
    cursor: (NodeId, usize),
    tracked: Option<&TrackedAuthoringConfig>,
) -> Result<(NodeId, usize), CommandError> {
    if let Some(cfg) = tracked {
        TrackedAuthoringEngine::split_paragraph(store, part_id, cursor.0, cursor.1, cfg)?;
        let part = story_part(store.package(), story)
            .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
        let paras = collect_story_paragraphs(part);
        let new_pid = paras
            .iter()
            .position(|&id| id == cursor.0)
            .and_then(|pos| paras.get(pos + 1).copied())
            .ok_or_else(|| {
                CommandError::InternalError("tracked split paragraph missing tail".to_owned())
            })?;
        return Ok((new_pid, 0));
    }
    let change = store.transact_story(
        story.clone(),
        [TreeDocOp::SplitParagraph {
            paragraph_id: cursor.0,
            offset: cursor.1,
            tail_style_id: None,
        }],
        TransactionOptions::with_history(false),
    )?;
    let part = story_part(store.package(), story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    let new_pid = change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            id != cursor.0
                && find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Paragraph)
        })
        .ok_or_else(|| {
            CommandError::InternalError("split paragraph did not yield paragraph id".to_owned())
        })?;
    Ok((new_pid, 0))
}

pub(super) fn insert_clip_paragraph_tracked(
    store: &mut TreePackageStore,
    part_id: &PartId,
    cursor: &mut (NodeId, usize),
    p: &ClipParagraph,
    dest_rpr: &[OoxmlProperty],
    mode_and_new: (PasteMode, bool),
    cfg: &TrackedAuthoringConfig,
) -> Result<bool, CommandError> {
    let (mode, is_new_para) = mode_and_new;
    let mut changed = is_new_para;
    for item in &p.items {
        let ClipInline::Run {
            text,
            rpr,
            link: None,
        } = item
        else {
            return Err(CommandError::Rejected(
                StoreRejection::TrackedChangesUnsupported,
            ));
        };
        if text.is_empty() {
            continue;
        }
        let start = cursor.1;
        let len16 = text.encode_utf16().count();
        let end = start + len16;
        TrackedAuthoringEngine::insert_text(store, part_id, cursor.0, start, text, cfg)?;
        let effective_rpr = merge_rpr_for_mode(rpr, dest_rpr, mode);
        if !effective_rpr.is_empty() {
            TrackedAuthoringEngine::set_run_properties(
                store,
                part_id,
                cursor.0,
                start,
                end,
                effective_rpr,
                cfg,
            )?;
        }
        cursor.1 = end;
        changed = true;
    }
    if mode == PasteMode::KeepSourceFormatting && is_new_para && !p.ppr.is_empty() {
        TrackedAuthoringEngine::set_paragraph_properties(
            store,
            part_id,
            cursor.0,
            p.ppr.clone(),
            cfg,
        )?;
    }
    Ok(changed)
}

pub(super) fn insert_clip_paragraph(
    store: &mut TreePackageStore,
    story: &StoryScope,
    cursor: &mut (NodeId, usize),
    p: &ClipParagraph,
    dest_rpr: &[OoxmlProperty],
    mode_and_new: (PasteMode, bool),
    tracked: Option<&TrackedAuthoringConfig>,
) -> Result<bool, CommandError> {
    let (mode, is_new_para) = mode_and_new;
    if let Some(cfg) = tracked {
        let part_id = story_part_id(store.package(), story)
            .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
        return insert_clip_paragraph_tracked(
            store,
            &part_id,
            cursor,
            p,
            dest_rpr,
            (mode, is_new_para),
            cfg,
        );
    }
    let paste_start = cursor.1;
    let can_wrap_links = !offset_inside_hyperlink(store.package(), story, cursor.0, paste_start);
    let dest_para_was_empty = story_part(store.package(), story)
        .and_then(|part| find_element_in_part(part, cursor.0))
        .is_some_and(|para| project_final_paragraph_text(para).is_empty());
    let is_standalone_inline_img = matches!(
        p.items.as_slice(),
        [ClipInline::Image(img)] if img.props.anchor.is_none()
    );
    let mut ops = Vec::new();
    let mut link_spans: Vec<(usize, usize, ClipLink)> = Vec::new();
    let mut active_link: Option<(usize, usize, ClipLink)> = None;
    let mut changed = is_new_para;

    for item in &p.items {
        let effective_rpr = merge_rpr_for_mode(item_rpr(item), dest_rpr, mode);
        match item {
            ClipInline::Run { text, link, .. } => {
                if text.is_empty() {
                    continue;
                }
                let start = cursor.1;
                let len16 = text.encode_utf16().count();
                let end = start + len16;
                ops.push(TreeDocOp::InsertText {
                    paragraph_id: cursor.0,
                    offset: start,
                    text: text.clone(),
                });
                if !effective_rpr.is_empty() {
                    ops.push(TreeDocOp::SetRunProperties {
                        paragraph_id: cursor.0,
                        start,
                        end,
                        properties: effective_rpr,
                    });
                }
                accumulate_link_span(link.as_ref(), start, end, &mut active_link, &mut link_spans);
                cursor.1 = end;
                changed = true;
            }
            ClipInline::Tab { link, .. } => {
                let start = cursor.1;
                ops.push(TreeDocOp::InsertTab {
                    paragraph_id: cursor.0,
                    offset: start,
                });
                accumulate_link_span(
                    link.as_ref(),
                    start,
                    start + 1,
                    &mut active_link,
                    &mut link_spans,
                );
                cursor.1 = start + 1;
                changed = true;
            }
            ClipInline::Break { link, .. } => {
                let start = cursor.1;
                ops.push(TreeDocOp::InsertHardBreak {
                    paragraph_id: cursor.0,
                    offset: start,
                });
                accumulate_link_span(
                    link.as_ref(),
                    start,
                    start + 1,
                    &mut active_link,
                    &mut link_spans,
                );
                cursor.1 = start + 1;
                changed = true;
            }
            ClipInline::Image(img) => {
                if let Some(prev) = active_link.take() {
                    link_spans.push(prev);
                }
                if !ops.is_empty() {
                    store.transact_story(
                        story.clone(),
                        std::mem::take(&mut ops),
                        TransactionOptions::with_history(false),
                    )?;
                }
                let start = cursor.1;
                let change = store.transact_story(
                    story.clone(),
                    [TreeDocOp::InsertDrawing {
                        paragraph_id: cursor.0,
                        offset: start,
                        width_emu: img.width_emu,
                        height_emu: img.height_emu,
                        content_type: img.content_type.clone(),
                        bytes: img.bytes.clone(),
                        name: img.name.clone(),
                        alt_text: img.alt_text.clone(),
                        anchor: img.props.anchor.clone(),
                    }],
                    TransactionOptions::with_history(false),
                )?;
                let drawing_id = story_part(store.package(), story).and_then(|part| {
                    change.created_nodes.iter().copied().find(|&id| {
                        find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Drawing)
                    })
                });
                if let Some(did) = drawing_id {
                    let post_ops = build_image_post_insert_ops(did, &img.props);
                    if !post_ops.is_empty() {
                        store.transact_story(
                            story.clone(),
                            post_ops,
                            TransactionOptions::with_history(false),
                        )?;
                    }
                }
                cursor.1 = start + 1;
                changed = true;
            }
        }
    }
    if let Some(prev) = active_link.take() {
        link_spans.push(prev);
    }

    if mode == PasteMode::KeepSourceFormatting
        && (is_new_para || (dest_para_was_empty && is_standalone_inline_img))
        && !p.ppr.is_empty()
    {
        ops.push(TreeDocOp::SetParagraphProperties {
            paragraph_id: cursor.0,
            properties: p.ppr.clone(),
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        });
    }

    if can_wrap_links {
        for (s, e, link) in link_spans {
            if s < e {
                ops.push(TreeDocOp::InsertHyperlink {
                    paragraph_id: cursor.0,
                    start: s,
                    end: e,
                    url: link.url,
                    anchor: link.anchor,
                    tooltip: link.tooltip,
                });
            }
        }
    }

    if !ops.is_empty() {
        store.transact_story(story.clone(), ops, TransactionOptions::with_history(false))?;
    }
    Ok(changed)
}

pub(super) fn item_rpr(item: &ClipInline) -> &[OoxmlProperty] {
    match item {
        ClipInline::Run { rpr, .. }
        | ClipInline::Tab { rpr, .. }
        | ClipInline::Break { rpr, .. } => rpr,
        ClipInline::Image(_) => &[],
    }
}

pub(super) fn accumulate_link_span(
    link: Option<&ClipLink>,
    start: usize,
    end: usize,
    active: &mut Option<(usize, usize, ClipLink)>,
    out: &mut Vec<(usize, usize, ClipLink)>,
) {
    match (active.take(), link) {
        (Some((as_, ae, al)), Some(nl)) if &al == nl && ae == start => {
            *active = Some((as_, end, al));
        }
        (Some(prev), Some(nl)) => {
            out.push(prev);
            *active = Some((start, end, nl.clone()));
        }
        (Some(prev), None) => {
            out.push(prev);
        }
        (None, Some(nl)) => {
            *active = Some((start, end, nl.clone()));
        }
        (None, None) => {}
    }
}

pub(super) fn offset_inside_hyperlink(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    para_id: NodeId,
    offset: usize,
) -> bool {
    let Some(part) = story_part(pkg, story) else {
        return false;
    };
    let Some(para) = find_element_in_part(part, para_id) else {
        return false;
    };
    let mut cursor = 0usize;
    range_overlaps_hyperlink(&para.children, offset, offset, &mut cursor, 0)
}

pub(super) fn is_inline_transparent_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Run | NodeKind::RevisionInsert | NodeKind::RevisionMoveTo | NodeKind::FldSimple
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "r" | "ins" | "moveTo" | "smartTag" | "dir" | "bdo" | "customXml"
        ))
}

pub(super) fn inline_elem_utf16_len(elem: &OoxmlElement, depth: usize) -> usize {
    if depth > MAX_INLINE_DEPTH || is_skipped_visible_elem(elem) {
        return 0;
    }
    if elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t")) {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_text)
            .map(|t| t.value.encode_utf16().count())
            .sum();
    }
    if matches!(
        elem.kind,
        NodeKind::Tab
            | NodeKind::HardBreak
            | NodeKind::Drawing
            | NodeKind::EmbeddedObject
            | NodeKind::NoteReference
    ) || elem.is_wml("tab")
        || elem.is_wml("br")
        || elem.is_wml("cr")
        || elem.is_wml("drawing")
        || elem.is_wml("object")
        || elem.is_wml("footnoteReference")
        || elem.is_wml("endnoteReference")
        || elem.is_wml("noBreakHyphen")
        || elem.is_wml("softHyphen")
        || elem.is_wml("sym")
    {
        return 1;
    }
    if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            .map_or(0, |c| {
                c.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .map(|ce| inline_elem_utf16_len(ce, depth + 1))
                    .sum()
            });
    }
    if elem.kind == NodeKind::Hyperlink
        || elem.is_wml("hyperlink")
        || is_inline_transparent_wrapper(elem)
    {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|ce| inline_elem_utf16_len(ce, depth + 1))
            .sum();
    }
    0
}

pub(super) fn range_overlaps_hyperlink(
    children: &[OoxmlNode],
    q_start: usize,
    q_end: usize,
    cursor: &mut usize,
    depth: usize,
) -> bool {
    if depth > MAX_INLINE_DEPTH {
        return false;
    }
    for child in children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if is_skipped_visible_elem(elem) {
            continue;
        }
        let len = inline_elem_utf16_len(elem, depth);
        let c_start = *cursor;
        let c_end = c_start + len;
        if elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink") {
            let overlaps = if q_start == q_end {
                q_start > c_start && q_start < c_end
            } else {
                q_start < c_end && q_end > c_start
            };
            if overlaps {
                return true;
            }
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                let mut inner = c_start;
                if range_overlaps_hyperlink(
                    &content.children,
                    q_start,
                    q_end,
                    &mut inner,
                    depth + 1,
                ) {
                    return true;
                }
            }
        } else if is_inline_transparent_wrapper(elem) {
            let mut inner = c_start;
            if range_overlaps_hyperlink(&elem.children, q_start, q_end, &mut inner, depth + 1) {
                return true;
            }
        }
        *cursor = c_end;
    }
    false
}

pub(super) fn merge_rpr_for_mode(
    src: &[OoxmlProperty],
    dest: &[OoxmlProperty],
    mode: PasteMode,
) -> Vec<OoxmlProperty> {
    match mode {
        PasteMode::KeepTextOnly => dest.to_vec(),
        PasteMode::KeepSourceFormatting => src
            .iter()
            .filter(|p| ACCEPTED_RUN_PROPERTIES.contains(&p.local_name.as_str()))
            .cloned()
            .collect(),
        PasteMode::MergeFormatting => {
            let mut merged: Vec<OoxmlProperty> = dest
                .iter()
                .filter(|p| {
                    !matches!(
                        p.local_name.as_str(),
                        "b" | "bCs" | "i" | "iCs" | "u" | "strike" | "dstrike" | "vertAlign"
                    )
                })
                .cloned()
                .collect();
            for p in src {
                if matches!(
                    p.local_name.as_str(),
                    "b" | "bCs" | "i" | "iCs" | "u" | "strike" | "dstrike" | "vertAlign"
                ) {
                    upsert_prop(&mut merged, p.clone());
                }
            }
            merged
        }
    }
}
