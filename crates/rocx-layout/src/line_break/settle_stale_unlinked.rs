use super::{
    Arc, BTreeMap, BTreeSet, BlockBox, CollectedLinkedState, DrawingBox, FlowBuildContext,
    InlineSpacerKind, LayoutError, LayoutPassContext, LinkedChainSlot, LinkedFillCursor,
    MAX_LINKED_TEXTBOX_CHAIN, NodeId, NoteMarkContext, NumberFormat, PageLayout, ParagraphPageInfo,
    PartId, PartTxbxIndex, Rect, SettledDrawingPatch, StoryFragmentOpts, TextboxVAlign,
    build_part_txbx_index, evaluate_linked_source_blocks, fill_single_linked_box,
    find_descendant_local_el, find_direct_local_el, layout_story_blocks_unbounded_with_depth,
    page_has_linked_textbox, parse_textbox_body_layout_props, visit_blocks_for_linked_collect,
    visit_drawing_for_linked_collect, walk_story_blocks_for_mode,
};

pub(super) fn page_info_for_page(page: &PageLayout) -> ParagraphPageInfo {
    ParagraphPageInfo {
        page_index: page.page_index,
        display_page_number: page.display_page_number,
        formatted_page_number: page.formatted_page_number.as_ref().to_owned(),
        section_index: page.section_index,
        section_page_count: page.section_page_count,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    }
}

pub(super) fn blocks_need_drawing_patch(
    blocks: &[BlockBox],
    patches: &BTreeMap<NodeId, &SettledDrawingPatch>,
) -> bool {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                for l in p.lines.iter() {
                    for sp in l.spacers.iter() {
                        if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind
                            && drawing_needs_patch(db, patches)
                        {
                            return true;
                        }
                    }
                }
            }
            BlockBox::Table(t) => {
                for r in t.rows.iter() {
                    for c in r.cells.iter() {
                        if blocks_need_drawing_patch(&c.blocks, patches) {
                            return true;
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    false
}

pub(super) fn drawing_needs_patch(
    db: &DrawingBox,
    patches: &BTreeMap<NodeId, &SettledDrawingPatch>,
) -> bool {
    if let Some(p) = patches.get(&db.node_id)
        && (db.textbox_blocks != p.blocks
            || db.linked_txbx_id != p.linked_txbx_id
            || db.linked_txbx_seq != p.linked_txbx_seq
            || db.has_overflow != p.has_overflow)
    {
        return true;
    }
    blocks_need_drawing_patch(&db.textbox_blocks, patches)
}

pub(super) fn apply_drawing_patch(
    db: &mut DrawingBox,
    patches: &BTreeMap<NodeId, &SettledDrawingPatch>,
) {
    if let Some(p) = patches.get(&db.node_id) {
        db.textbox_blocks = Arc::clone(&p.blocks);
        db.linked_txbx_id = p.linked_txbx_id;
        db.linked_txbx_seq = p.linked_txbx_seq;
        db.has_overflow = p.has_overflow;
    }
    if blocks_need_drawing_patch(&db.textbox_blocks, patches) {
        let mut inner: Vec<BlockBox> = db.textbox_blocks.iter().cloned().collect();
        apply_patches_to_blocks(&mut inner, patches);
        db.textbox_blocks = Arc::from(inner);
    }
}

pub(super) fn apply_patches_to_blocks(
    blocks: &mut [BlockBox],
    patches: &BTreeMap<NodeId, &SettledDrawingPatch>,
) {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p_arc) => {
                let p = Arc::make_mut(p_arc);
                for l in Arc::make_mut(&mut p.lines) {
                    for sp in Arc::make_mut(&mut l.spacers) {
                        if let InlineSpacerKind::InlineDrawing(Some(db_arc)) = &mut sp.kind
                            && drawing_needs_patch(db_arc, patches)
                        {
                            apply_drawing_patch(Arc::make_mut(db_arc), patches);
                        }
                    }
                }
            }
            BlockBox::Table(t_arc) => {
                let t = Arc::make_mut(t_arc);
                for r in Arc::make_mut(&mut t.rows) {
                    for c in Arc::make_mut(&mut r.cells) {
                        let mut inner: Vec<BlockBox> = c.blocks.iter().cloned().collect();
                        apply_patches_to_blocks(&mut inner, patches);
                        c.blocks = Arc::from(inner);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn apply_patches_to_page(
    page_arc: &mut Arc<PageLayout>,
    patches: &BTreeMap<NodeId, &SettledDrawingPatch>,
) {
    let needs_anchor = page_arc.floating_anchors.iter().any(|a| {
        a.drawing
            .as_deref()
            .is_some_and(|d| drawing_needs_patch(d, patches))
    });
    let needs_col = page_arc
        .columns
        .iter()
        .any(|c| blocks_need_drawing_patch(&c.blocks, patches));
    if !needs_anchor && !needs_col {
        return;
    }
    let page = Arc::make_mut(page_arc);
    if needs_anchor {
        for a in Arc::make_mut(&mut page.floating_anchors) {
            if let Some(db_arc) = &mut a.drawing
                && drawing_needs_patch(db_arc, patches)
            {
                apply_drawing_patch(Arc::make_mut(db_arc), patches);
            }
        }
    }
    if needs_col {
        for col in Arc::make_mut(&mut page.columns) {
            let mut blks: Vec<BlockBox> = col.blocks.iter().cloned().collect();
            apply_patches_to_blocks(&mut blks, patches);
            col.blocks = Arc::from(blks);
        }
    }
}

pub(super) fn settle_single_chain(
    pass: &LayoutPassContext<'_>,
    part_id: &PartId,
    chain_id: u32,
    slots: &[LinkedChainSlot],
    part_idx: &PartTxbxIndex<'_>,
    pages: &[Arc<PageLayout>],
    patches_by_page: &mut BTreeMap<(usize, NodeId), SettledDrawingPatch>,
) -> Result<(), LayoutError> {
    let Some(txbx_content) = slots.iter().find_map(|s| {
        part_idx
            .drawings
            .get(&s.node_id)
            .and_then(|d| find_descendant_local_el(d, "wsp"))
            .and_then(|w| find_direct_local_el(w, "txbx"))
            .and_then(|tx| find_direct_local_el(tx, "txbxContent"))
    }) else {
        return Ok(());
    };
    let head_page_info = pages.get(slots[0].page_idx).map_or_else(
        || ParagraphPageInfo {
            page_index: 0,
            display_page_number: 1,
            formatted_page_number: "1".to_owned(),
            section_index: 0,
            section_page_count: 1,
            page_number_format: NumberFormat::Decimal,
            chapter_prefix: None,
        },
        |p| page_info_for_page(p),
    );
    let source = evaluate_linked_source_blocks(pass, part_id, txbx_content, &head_page_info);
    let mut cursor = LinkedFillCursor {
        blk_idx: 0,
        para_utf16_start: None,
    };
    let last_idx = slots.len().saturating_sub(1);
    for (idx, slot) in slots.iter().enumerate() {
        let wsp_opt = part_idx
            .drawings
            .get(&slot.node_id)
            .and_then(|d| find_descendant_local_el(d, "wsp"));
        let page_info = pages
            .get(slot.page_idx)
            .map_or_else(|| head_page_info.clone(), |p| page_info_for_page(p));
        let (blocks, still_more) = fill_single_linked_box(
            pass,
            part_id,
            slot,
            wsp_opt,
            &source,
            &page_info,
            &mut cursor,
        )?;
        patches_by_page.insert(
            (slot.page_idx, slot.node_id),
            SettledDrawingPatch {
                blocks,
                linked_txbx_id: Some(chain_id),
                linked_txbx_seq: Some(slot.seq),
                has_overflow: idx == last_idx && still_more,
            },
        );
    }
    Ok(())
}

pub(super) fn settle_stale_unlinked_box(
    pass: &LayoutPassContext<'_>,
    part_id: &PartId,
    slot: &(usize, PartId, NodeId, Rect),
    part_idx: &PartTxbxIndex<'_>,
    pages: &[Arc<PageLayout>],
    patches_by_page: &mut BTreeMap<(usize, NodeId), SettledDrawingPatch>,
) -> Result<(), LayoutError> {
    let (page_idx, _, node_id, rect) = *slot;
    let wsp_opt = part_idx
        .drawings
        .get(&node_id)
        .and_then(|d| find_descendant_local_el(d, "wsp"));
    let txbx_content = wsp_opt
        .and_then(|w| find_direct_local_el(w, "txbx"))
        .and_then(|tx| find_direct_local_el(tx, "txbxContent"));
    let (blocks, has_overflow) = if let Some(tc) = txbx_content {
        let props = wsp_opt.map_or_else(
            crate::drawing::TextboxBodyProps::default,
            parse_textbox_body_layout_props,
        );
        let inner_w = (rect.width() - props.l_ins - props.r_ins).max(1.0);
        let inner_h = (rect.height() - props.t_ins - props.b_ins).max(0.0);
        let page_info = pages.get(page_idx).map_or_else(
            || ParagraphPageInfo {
                page_index: 0,
                display_page_number: 1,
                formatted_page_number: "1".to_owned(),
                section_index: 0,
                section_page_count: 1,
                page_number_format: NumberFormat::Decimal,
                chapter_prefix: None,
            },
            |p| page_info_for_page(p),
        );
        let (story_blocks, _) = walk_story_blocks_for_mode(
            part_id,
            tc,
            pass.read.options.markup_mode,
            &pass.read.options.markup_filter,
        );
        let mut dummy_proof = Vec::new();
        let mut flow_ctx = FlowBuildContext {
            read: pass.read,
            proof_chunks: &mut dummy_proof,
            comment_spans: None,
        };
        let vert_mode = props.vert.to_layout_mode();
        let inline_budget = if vert_mode.is_vertical_flow() {
            inner_h.max(1.0)
        } else {
            inner_w
        };
        let out = layout_story_blocks_unbounded_with_depth(
            &story_blocks,
            StoryFragmentOpts {
                part_id,
                col_width: inline_budget,
                page_info: &page_info,
                settlement: pass.prev_settlement,
                is_pass_two: pass.is_pass_two,
                note_ctx: NoteMarkContext::default(),
                vertical_mode: vert_mode,
                font_scale: 1.0,
                ln_spc_reduction: 0.0,
            },
            &mut flow_ctx,
            1,
            None,
        )?;
        let mut blocks = out.blocks;
        if vert_mode.is_vertical_flow() {
            let min_x = blocks
                .iter()
                .map(|b| b.rect().x0)
                .fold(f64::INFINITY, f64::min);
            let max_x = blocks
                .iter()
                .map(|b| b.rect().x1)
                .fold(f64::NEG_INFINITY, f64::max);
            let content_w = if min_x.is_finite() && max_x.is_finite() {
                (max_x - min_x).max(0.0)
            } else {
                0.0
            };
            let overflow = content_w > inner_w + 0.01;
            let h_shift = crate::drawing::vertical_textbox_h_shift(
                inner_w,
                content_w,
                vert_mode,
                props.valign,
            );
            let norm_dx = if min_x.is_finite() { -min_x } else { 0.0 };
            crate::section::shift_blocks_xy(
                &mut blocks,
                rect.x0 + props.l_ins + norm_dx + h_shift,
                rect.y0 + props.t_ins,
            );
            (Arc::from(blocks), overflow)
        } else {
            let content_h = out.height_pt;
            let overflow = content_h > inner_h + 0.01;
            let v_shift = match props.valign {
                TextboxVAlign::Top => 0.0,
                TextboxVAlign::Center => ((inner_h - content_h) * 0.5).max(0.0),
                TextboxVAlign::Bottom => (inner_h - content_h).max(0.0),
            };
            crate::section::shift_blocks_xy(
                &mut blocks,
                rect.x0 + props.l_ins,
                rect.y0 + props.t_ins + v_shift,
            );
            (Arc::from(blocks), overflow)
        }
    } else {
        (Arc::from([]), false)
    };
    patches_by_page.insert(
        (page_idx, node_id),
        SettledDrawingPatch {
            blocks,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow,
        },
    );
    Ok(())
}

pub(super) fn settle_linked_textboxes_in_pages(
    pass: &LayoutPassContext<'_>,
    pages: &mut [Arc<PageLayout>],
) -> Result<(), LayoutError> {
    if !pages.iter().any(|p| page_has_linked_textbox(p)) {
        return Ok(());
    }
    let mut part_indices: BTreeMap<PartId, PartTxbxIndex<'_>> = BTreeMap::new();
    let main_id = pass.read.pkg.main_part_id().clone();
    part_indices.insert(
        main_id,
        build_part_txbx_index(&pass.read.pkg.main_part().root),
    );
    for (pid, part) in pass.read.pkg.parts() {
        part_indices
            .entry(pid.clone())
            .or_insert_with(|| build_part_txbx_index(&part.root));
    }

    let mut collected = CollectedLinkedState {
        chains: BTreeMap::new(),
        stale_unlinked: Vec::new(),
        seen: BTreeSet::new(),
    };
    for (p_idx, page) in pages.iter().enumerate() {
        for a in page.floating_anchors.iter() {
            if let Some(db) = &a.drawing {
                visit_drawing_for_linked_collect(db, p_idx, &part_indices, &mut collected);
            }
        }
        for col in page.columns.iter() {
            visit_blocks_for_linked_collect(&col.blocks, p_idx, &part_indices, &mut collected);
        }
    }

    let mut patches: BTreeMap<(usize, NodeId), SettledDrawingPatch> = BTreeMap::new();
    for ((part_id, cid), mut slots) in collected.chains {
        slots.sort_by_key(|s| (s.seq, s.page_idx, s.node_id.0));
        slots.dedup_by_key(|s| (s.page_idx, s.node_id));
        slots.truncate(MAX_LINKED_TEXTBOX_CHAIN);
        if slots.is_empty() {
            continue;
        }
        if let Some(part_idx) = part_indices.get(&part_id) {
            settle_single_chain(pass, &part_id, cid, &slots, part_idx, pages, &mut patches)?;
        }
    }
    for slot in &collected.stale_unlinked {
        if let Some(part_idx) = part_indices.get(&slot.1) {
            settle_stale_unlinked_box(pass, &slot.1, slot, part_idx, pages, &mut patches)?;
        }
    }

    let mut by_page: BTreeMap<usize, BTreeMap<NodeId, &SettledDrawingPatch>> = BTreeMap::new();
    for ((p_idx, nid), patch) in &patches {
        by_page.entry(*p_idx).or_default().insert(*nid, patch);
    }
    for (p_idx, page_patches) in by_page {
        if let Some(page_arc) = pages.get_mut(p_idx) {
            apply_patches_to_page(page_arc, &page_patches);
        }
    }
    Ok(())
}
