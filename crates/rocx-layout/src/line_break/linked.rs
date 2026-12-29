use super::{
    Arc, BTreeMap, BTreeSet, BlockBox, BuildParagraphInput, BuiltParagraphLines, CharGridSpec,
    CollectedLinkedState, CompatibilityRule, DrawingBox, FieldEvalCtx, FieldEvalRuntime,
    FlowBuildContext, InlineSpacerKind, LayoutError, LayoutPassContext, LineBox, LinkedChainSlot,
    LinkedFillCursor, LinkedSourceBlock, LinkedSourcePara, NoteMarkContext, NumberingResolver,
    OoxmlElement, OoxmlNode, PageLayout, ParagraphBox, ParagraphPageInfo, PartId, PartTxbxIndex,
    PrewalkedBlock, Rect, StoryFragmentOpts, TextboxVAlign, VerticalLayoutMode,
    advance_paragraph_marker, build_paragraph_decorations, build_paragraph_lines,
    compute_inter_paragraph_gap, count_fitting_lines, fit_vertical_line_count,
    layout_story_blocks_unbounded_with_depth, parse_textbox_body_layout_props,
    prewalk_story_slice_blocks, resolve_paragraph_tokens_with_citation_positions,
    resolve_sdt_controls_for_fragment, slice_resolved_pieces_from, stack_vertical_frag_lines,
    translate_line_box, walk_story_blocks_for_mode,
};

pub(super) fn drawing_box_has_linked(db: &DrawingBox) -> bool {
    db.linked_txbx_id.is_some() || blocks_have_linked_textbox(&db.textbox_blocks)
}

pub(super) fn blocks_have_linked_textbox(blocks: &[BlockBox]) -> bool {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                if p.lines.iter().any(|l| {
                    l.spacers.iter().any(|sp| match &sp.kind {
                        InlineSpacerKind::InlineDrawing(Some(db)) => drawing_box_has_linked(db),
                        _ => false,
                    })
                }) {
                    return true;
                }
            }
            BlockBox::Table(t) => {
                if t.rows.iter().any(|r| {
                    r.cells
                        .iter()
                        .any(|c| blocks_have_linked_textbox(&c.blocks))
                }) {
                    return true;
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    false
}

pub(super) fn page_has_linked_textbox(page: &PageLayout) -> bool {
    page.floating_anchors
        .iter()
        .any(|a| a.drawing.as_deref().is_some_and(drawing_box_has_linked))
        || page
            .columns
            .iter()
            .any(|c| blocks_have_linked_textbox(&c.blocks))
}

pub(super) fn find_descendant_local_el<'a>(
    root: &'a OoxmlElement,
    local: &str,
) -> Option<&'a OoxmlElement> {
    let mut stack = Vec::new();
    for ch in &root.children {
        if let OoxmlNode::Element(el) = ch {
            stack.push(el.as_ref());
        }
    }
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == local {
            return Some(el);
        }
        for ch in el.children.iter().rev() {
            if let OoxmlNode::Element(cel) = ch {
                stack.push(cel.as_ref());
            }
        }
    }
    None
}

pub(super) fn find_direct_local_el<'a>(
    parent: &'a OoxmlElement,
    local: &str,
) -> Option<&'a OoxmlElement> {
    parent.children.iter().find_map(|n| match n {
        OoxmlNode::Element(el) if el.local_name.as_ref() == local => Some(el.as_ref()),
        _ => None,
    })
}

pub(super) fn parse_attr_u32_local(el: &OoxmlElement, local: &str) -> Option<u32> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .and_then(|a| a.value.trim().parse::<u32>().ok())
}

pub(super) fn build_part_txbx_index(root: &OoxmlElement) -> PartTxbxIndex<'_> {
    let mut drawings = BTreeMap::new();
    let mut follower_by_drawing = BTreeMap::new();
    let mut candidate_heads = Vec::new();
    let mut active_chains = BTreeSet::new();

    let mut stack = vec![root];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "drawing" {
            drawings.insert(el.id, el);
            if let Some(wsp) = find_descendant_local_el(el, "wsp") {
                if let Some(linked) = find_direct_local_el(wsp, "linkedTxbx")
                    && let Some(cid) = parse_attr_u32_local(linked, "id")
                {
                    let seq = parse_attr_u32_local(linked, "seq").unwrap_or(1);
                    active_chains.insert(cid);
                    follower_by_drawing.insert(el.id, (cid, seq));
                } else if let Some(txbx) = find_direct_local_el(wsp, "txbx")
                    && let Some(cid) = parse_attr_u32_local(txbx, "id")
                {
                    candidate_heads.push((el.id, cid));
                }
            }
        }
        for ch in &el.children {
            if let OoxmlNode::Element(cel) = ch {
                stack.push(cel.as_ref());
            }
        }
    }

    let mut head_chain_by_drawing = BTreeMap::new();
    for (did, cid) in candidate_heads {
        if active_chains.contains(&cid) {
            head_chain_by_drawing.insert(did, cid);
        }
    }
    PartTxbxIndex {
        drawings,
        head_chain_by_drawing,
        follower_by_drawing,
    }
}

pub(super) fn visit_drawing_for_linked_collect(
    db: &DrawingBox,
    page_idx: usize,
    part_indices: &BTreeMap<PartId, PartTxbxIndex<'_>>,
    out: &mut CollectedLinkedState,
) {
    let idx_opt = part_indices.get(&db.part_id);
    let auth = idx_opt.and_then(|idx| {
        if let Some(&(cid, seq)) = idx.follower_by_drawing.get(&db.node_id) {
            Some((cid, seq))
        } else {
            idx.head_chain_by_drawing
                .get(&db.node_id)
                .map(|&cid| (cid, 0))
        }
    });
    if let Some((cid, seq)) = auth {
        if out.seen.insert((page_idx, db.node_id)) {
            out.chains
                .entry((db.part_id.clone(), cid))
                .or_default()
                .push(LinkedChainSlot {
                    page_idx,
                    node_id: db.node_id,
                    seq,
                    rect: db.rect,
                });
        }
    } else if db.linked_txbx_id.is_some() && out.seen.insert((page_idx, db.node_id)) {
        out.stale_unlinked
            .push((page_idx, db.part_id.clone(), db.node_id, db.rect));
    }
    visit_blocks_for_linked_collect(&db.textbox_blocks, page_idx, part_indices, out);
}

pub(super) fn visit_blocks_for_linked_collect(
    blocks: &[BlockBox],
    page_idx: usize,
    part_indices: &BTreeMap<PartId, PartTxbxIndex<'_>>,
    out: &mut CollectedLinkedState,
) {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                for l in p.lines.iter() {
                    for sp in l.spacers.iter() {
                        if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                            visit_drawing_for_linked_collect(db, page_idx, part_indices, out);
                        }
                    }
                }
            }
            BlockBox::Table(t) => {
                for r in t.rows.iter() {
                    for c in r.cells.iter() {
                        visit_blocks_for_linked_collect(&c.blocks, page_idx, part_indices, out);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

pub(super) fn evaluate_linked_source_blocks(
    pass: &LayoutPassContext<'_>,
    part_id: &PartId,
    txbx_content: &OoxmlElement,
    page_info: &ParagraphPageInfo,
) -> Vec<LinkedSourceBlock> {
    let (story_blocks, _) = walk_story_blocks_for_mode(
        part_id,
        txbx_content,
        pass.read.options.markup_mode,
        &pass.read.options.markup_filter,
    );
    if story_blocks.is_empty() {
        return Vec::new();
    }
    let mut open_comments = Vec::new();
    let prewalked = prewalk_story_slice_blocks(
        pass.read.pkg,
        part_id,
        pass.read.cascade,
        &story_blocks,
        (
            pass.read.options,
            pass.read.markup_catalog,
            &mut open_comments,
        ),
    );
    let mut numbering =
        NumberingResolver::from_package(pass.read.pkg, pass.read.compat, pass.read.cascade);
    let mut seq_counters: BTreeMap<String, u32> = BTreeMap::new();
    let mut field_runtime = FieldEvalRuntime {
        set_variables: pass.prev_settlement.set_variables.clone(),
        ..Default::default()
    };
    let mut out = Vec::with_capacity(prewalked.len());

    for (blk, raw) in prewalked.into_iter().zip(story_blocks) {
        match blk {
            PrewalkedBlock::Paragraph(pre) => {
                let marker = advance_paragraph_marker(&pre.para_style, &mut numbering);
                let mut extra_tc = Vec::new();
                let mut extra_xe = Vec::new();
                let mut extra_seq = Vec::new();
                let mut extra_citations = Vec::new();
                let mut eval_ctx = FieldEvalCtx {
                    metadata: pass.read.metadata,
                    settlement: pass.prev_settlement,
                    page_info,
                    current_paragraph_id: Some(pre.story.element.id),
                    document_filename: pass.read.options.document_filename,
                    reference_datetime: pass.read.options.reference_datetime,
                    field_overrides: &pass.read.options.field_overrides,
                    style_aliases: &pass.read.style_meta.aliases,
                    is_pass_two: pass.is_pass_two,
                    seq_counters: &mut seq_counters,
                    extra_tc_entries: &mut extra_tc,
                    extra_xe_entries: &mut extra_xe,
                    extra_seq_entries: &mut extra_seq,
                    table_formula_results: None,
                    bibliography: Some(pass.read.bibliography),
                    extra_citation_tags: &mut extra_citations,
                    user_identity: pass.read.options.user_identity,
                    user_address: pass.read.options.user_address,
                    package_byte_size: pass.read.package_byte_size,
                    current_outline_level: pre.outline_level,
                    mail_merge_preview: pass.read.options.mail_merge_preview,
                    runtime: &mut field_runtime,
                };
                let (pieces, citation_positions) =
                    resolve_paragraph_tokens_with_citation_positions(&pre.walked, &mut eval_ctx);
                let extra_ta = std::mem::take(&mut field_runtime.extra_ta_entries);
                let self_stat_words = std::mem::take(&mut field_runtime.self_stat_words);
                let self_stat_chars = std::mem::take(&mut field_runtime.self_stat_chars);
                out.push(LinkedSourceBlock::Paragraph(Box::new(LinkedSourcePara {
                    pre,
                    pieces,
                    marker,
                    tc_entries: extra_tc,
                    xe_entries: extra_xe,
                    seq_entries: extra_seq,
                    ta_entries: extra_ta,
                    self_stat_words,
                    self_stat_chars,
                    citation_positions,
                    drop_cap_body_line_h_pt: None,
                })));
            }
            _ => out.push(LinkedSourceBlock::Other(raw)),
        }
    }
    out
}

pub(super) fn build_linked_para_for_width(
    pass: &LayoutPassContext<'_>,
    src: &LinkedSourcePara,
    cont_utf16_start: Option<u32>,
    inline_budget: f64,
    vert_mode: VerticalLayoutMode,
    page_info: &ParagraphPageInfo,
) -> Result<BuiltParagraphLines, LayoutError> {
    if let Some(cut) = cont_utf16_start {
        let mut cont_pre = (*src.pre).clone();
        cont_pre.para_style.space_before_pt = 0.0;
        cont_pre.para_style.indent_first_line_pt = 0.0;
        cont_pre.para_style.drop_cap = None;
        let cont_pieces = slice_resolved_pieces_from(&src.pieces, cut);
        build_paragraph_lines(BuildParagraphInput {
            pre: &cont_pre,
            pieces: &cont_pieces,
            marker: None,
            tc_entries: Vec::new(),
            xe_entries: Vec::new(),
            seq_entries: Vec::new(),
            ta_entries: Vec::new(),
            self_stat_words: 0,
            self_stat_chars: 0,
            citation_positions: Vec::new(),
            col_width: inline_budget,
            cascade: pass.read.cascade,
            compat: pass.read.compat,
            measurer: pass.read.measurer,
            style_meta: pass.read.style_meta,
            in_table_cell: false,
            grid_pitch_pt: None,
            char_grid: CharGridSpec::default(),
            note_marks: Some(pass.note_marks),
            active_note_id: None,
            read_env: Some(pass.read),
            textbox_depth: 1,
            drop_cap_body_line_h_pt: None,
            page_info: Some(page_info),
            settlement: pass.prev_settlement,
            is_pass_two: pass.is_pass_two,
            no_wrap: false,
            vertical_mode: vert_mode,
            first_line_start_override: None,
            anchor_rel_bounds: None,
        })
    } else {
        build_paragraph_lines(BuildParagraphInput {
            pre: &src.pre,
            pieces: &src.pieces,
            marker: src.marker.as_ref(),
            tc_entries: src.tc_entries.clone(),
            xe_entries: src.xe_entries.clone(),
            seq_entries: src.seq_entries.clone(),
            ta_entries: src.ta_entries.clone(),
            self_stat_words: src.self_stat_words,
            self_stat_chars: src.self_stat_chars,
            citation_positions: src.citation_positions.clone(),
            col_width: inline_budget,
            cascade: pass.read.cascade,
            compat: pass.read.compat,
            measurer: pass.read.measurer,
            style_meta: pass.read.style_meta,
            in_table_cell: false,
            grid_pitch_pt: None,
            char_grid: CharGridSpec::default(),
            note_marks: Some(pass.note_marks),
            active_note_id: None,
            read_env: Some(pass.read),
            textbox_depth: 1,
            drop_cap_body_line_h_pt: src.drop_cap_body_line_h_pt,
            page_info: Some(page_info),
            settlement: pass.prev_settlement,
            is_pass_two: pass.is_pass_two,
            no_wrap: false,
            vertical_mode: vert_mode,
            first_line_start_override: None,
            anchor_rel_bounds: None,
        })
    }
}

pub(super) fn push_empty_linked_para(
    para: &Arc<BuiltParagraphLines>,
    avail_h: f64,
    cur_y: &mut f64,
    gap_ctx: (f64, f64, bool),
    inner_w: f64,
    out: &mut Vec<BlockBox>,
) -> bool {
    let (gap, sb_col, ctx_a) = gap_ctx;
    let h = para.empty_line_height_pt;
    if *cur_y + gap + h > avail_h + 0.5 {
        return false;
    }
    let y0 = *cur_y + gap;
    let rect = Rect::new(0.0, y0, inner_w, y0 + h);
    let sdt_controls = resolve_sdt_controls_for_fragment(
        &para.sdt_controls,
        &[],
        rect,
        para.empty_caret_x_rel,
        y0 + para.empty_baseline_y_pt,
        h,
    );
    out.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: para.part_id.clone(),
        paragraph_id: para.paragraph_id,
        style_id: para.style_id.clone(),
        rect,
        content_rect: rect,
        utf16_len: para.utf16_len,
        is_rtl: para.is_rtl,
        empty_line_height_pt: h,
        empty_baseline_y_pt: y0 + para.empty_baseline_y_pt,
        empty_caret_x_pt: para.empty_caret_x_rel,
        lines: Arc::from(Vec::new()),
        borders: Arc::from(Vec::new()),
        shadings: Arc::from(Vec::new()),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: sb_col,
        space_after_collapsed_pt: para.para_style.space_after_pt,
        contextual_spacing_applied: ctx_a,
        keep_next: para.para_style.keep_next(),
        keep_lines: para.para_style.keep_lines(),
        page_break_before: false,
        redacted: para.para_style.redacted(),
        vertical_mode: para.vertical_mode,
        sdt_controls,
    })));
    *cur_y = y0 + h;
    true
}

pub(super) fn emit_fitting_para_lines(
    para: &BuiltParagraphLines,
    prev_p: Option<&BuiltParagraphLines>,
    take: usize,
    y0: f64,
    inner_w: f64,
    spacing: (f64, bool),
    out: &mut Vec<BlockBox>,
) -> f64 {
    let (sb_col, ctx_a) = spacing;
    let mut frag_lines = Vec::with_capacity(take);
    let mut y = y0;
    for src in &para.lines[..take] {
        let lh = src.rect.height();
        let mut shifted = src.clone();
        translate_line_box(&mut shifted, 0.0, y);
        frag_lines.push(shifted);
        y += lh;
    }
    let content_rect = Rect::new(0.0, y0, inner_w, y);
    let (borders, shadings, outer_rect) =
        build_paragraph_decorations(prev_p, para, content_rect, out.last_mut());
    let is_final = take == para.lines.len();
    let lines_arc: Arc<[LineBox]> = Arc::from(frag_lines);
    let sdt_controls = resolve_sdt_controls_for_fragment(
        &para.sdt_controls,
        &lines_arc,
        content_rect,
        para.empty_caret_x_rel,
        y0 + para.empty_baseline_y_pt,
        para.empty_line_height_pt,
    );
    out.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: para.part_id.clone(),
        paragraph_id: para.paragraph_id,
        style_id: para.style_id.clone(),
        rect: outer_rect,
        content_rect,
        utf16_len: para.utf16_len,
        is_rtl: para.is_rtl,
        empty_line_height_pt: para.empty_line_height_pt,
        empty_baseline_y_pt: y0 + para.empty_baseline_y_pt,
        empty_caret_x_pt: para.empty_caret_x_rel,
        lines: lines_arc,
        borders: Arc::from(borders),
        shadings: Arc::from(shadings),
        proof_spans: Arc::from(Vec::new()),
        proof_squiggles: Arc::from(Vec::new()),
        space_before_collapsed_pt: sb_col,
        space_after_collapsed_pt: if is_final {
            para.para_style.space_after_pt
        } else {
            0.0
        },
        contextual_spacing_applied: ctx_a,
        keep_next: para.para_style.keep_next(),
        keep_lines: para.para_style.keep_lines(),
        page_break_before: false,
        redacted: para.para_style.redacted(),
        vertical_mode: para.vertical_mode,
        sdt_controls,
    })));
    y
}

pub(super) fn fill_single_vertical_linked_box(
    pass: &LayoutPassContext<'_>,
    part_id: &PartId,
    slot: &LinkedChainSlot,
    (props, vert_mode, source): (
        crate::drawing::TextboxBodyProps,
        VerticalLayoutMode,
        &[LinkedSourceBlock],
    ),
    page_info: &ParagraphPageInfo,
    cursor: &mut LinkedFillCursor,
) -> Result<(Arc<[BlockBox]>, bool), LayoutError> {
    let inner_w = (slot.rect.width() - props.l_ins - props.r_ins).max(1.0);
    let inner_h = (slot.rect.height() - props.t_ins - props.b_ins).max(1.0);
    let fixed_spacing = pass
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let stacks_rl = vert_mode.stacks_right_to_left();

    let mut placed: Vec<BlockBox> = Vec::new();
    let mut cur_x = if stacks_rl { inner_w } else { 0.0 };
    let mut used_w = 0.0_f64;
    let mut prev_p: Option<Arc<BuiltParagraphLines>> = None;

    while cursor.blk_idx < source.len() {
        match &source[cursor.blk_idx] {
            LinkedSourceBlock::Paragraph(src) => {
                let built = Arc::new(build_linked_para_for_width(
                    pass,
                    src,
                    cursor.para_utf16_start,
                    inner_h,
                    vert_mode,
                    page_info,
                )?);
                let (gap, sb_col, ctx_a) = if cursor.para_utf16_start.is_some() {
                    (0.0, 0.0, false)
                } else {
                    compute_inter_paragraph_gap(
                        prev_p.as_deref(),
                        &built,
                        placed.is_empty(),
                        fixed_spacing,
                    )
                };
                if built.lines.is_empty() {
                    let empty_w = built.empty_line_height_pt.max(1.0);
                    if !placed.is_empty() && used_w + gap + empty_w > inner_w + 0.5 {
                        break;
                    }
                    let start_x = if stacks_rl { cur_x - gap } else { cur_x + gap };
                    let (x0, x1, next_x) = if stacks_rl {
                        (start_x - empty_w, start_x, start_x - empty_w)
                    } else {
                        (start_x, start_x + empty_w, start_x + empty_w)
                    };
                    let rect = Rect::new(x0, 0.0, x1, inner_h);
                    let caret_y = if vert_mode.flows_bottom_to_top() {
                        inner_h - built.empty_caret_x_rel
                    } else {
                        built.empty_caret_x_rel
                    };
                    placed.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
                        part_id: built.part_id.clone(),
                        paragraph_id: built.paragraph_id,
                        style_id: built.style_id.clone(),
                        rect,
                        content_rect: rect,
                        utf16_len: built.utf16_len,
                        is_rtl: built.is_rtl,
                        empty_line_height_pt: empty_w,
                        empty_baseline_y_pt: caret_y,
                        empty_caret_x_pt: x0 + 0.5 * empty_w,
                        lines: Arc::from(Vec::new()),
                        borders: Arc::from(Vec::new()),
                        shadings: Arc::from(Vec::new()),
                        proof_spans: Arc::from(Vec::new()),
                        proof_squiggles: Arc::from(Vec::new()),
                        space_before_collapsed_pt: sb_col,
                        space_after_collapsed_pt: built.para_style.space_after_pt,
                        contextual_spacing_applied: ctx_a,
                        keep_next: built.para_style.keep_next(),
                        keep_lines: built.para_style.keep_lines(),
                        page_break_before: false,
                        redacted: built.para_style.redacted(),
                        vertical_mode: vert_mode,
                        sdt_controls: Arc::from(Vec::new()),
                    })));
                    cur_x = next_x;
                    used_w += gap + empty_w;
                    prev_p = Some(built);
                    cursor.blk_idx += 1;
                    cursor.para_utf16_start = None;
                    continue;
                }
                let avail_w = (inner_w - used_w - gap).max(0.0);
                let take = fit_vertical_line_count(&built.lines, avail_w, placed.is_empty());
                if take == 0 {
                    break;
                }
                let slice = &built.lines[..take];
                let start_x = if stacks_rl { cur_x - gap } else { cur_x + gap };
                let (frag_lines, content_rect, next_x) =
                    stack_vertical_frag_lines(slice, start_x, 0.0, stacks_rl);
                let is_complete = take == built.lines.len();
                placed.push(BlockBox::Paragraph(Arc::new(ParagraphBox {
                    part_id: built.part_id.clone(),
                    paragraph_id: built.paragraph_id,
                    style_id: built.style_id.clone(),
                    rect: content_rect,
                    content_rect,
                    utf16_len: built.utf16_len,
                    is_rtl: built.is_rtl,
                    empty_line_height_pt: built.empty_line_height_pt,
                    empty_baseline_y_pt: built.empty_caret_x_rel,
                    empty_caret_x_pt: content_rect.x0 + 0.5 * built.empty_line_height_pt,
                    lines: Arc::from(frag_lines),
                    borders: Arc::from(Vec::new()),
                    shadings: Arc::from(Vec::new()),
                    proof_spans: Arc::from(Vec::new()),
                    proof_squiggles: Arc::from(Vec::new()),
                    space_before_collapsed_pt: sb_col,
                    space_after_collapsed_pt: if is_complete {
                        built.para_style.space_after_pt
                    } else {
                        0.0
                    },
                    contextual_spacing_applied: ctx_a,
                    keep_next: built.para_style.keep_next(),
                    keep_lines: built.para_style.keep_lines(),
                    page_break_before: false,
                    redacted: built.para_style.redacted(),
                    vertical_mode: vert_mode,
                    sdt_controls: Arc::from(Vec::new()),
                })));
                cur_x = next_x;
                used_w += gap + content_rect.width();
                prev_p = Some(built.clone());
                if is_complete {
                    cursor.blk_idx += 1;
                    cursor.para_utf16_start = None;
                } else {
                    cursor.para_utf16_start = Some(built.lines[take].utf16_start);
                    break;
                }
            }
            LinkedSourceBlock::Other(raw_blk) => {
                let mut tmp_proof = Vec::new();
                let mut flow_ctx = FlowBuildContext {
                    read: pass.read,
                    proof_chunks: &mut tmp_proof,
                    comment_spans: None,
                };
                let out = layout_story_blocks_unbounded_with_depth(
                    std::slice::from_ref(raw_blk),
                    StoryFragmentOpts {
                        part_id,
                        col_width: inner_h,
                        page_info,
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
                let mut sub_blocks = out.blocks;
                let s_min_x = sub_blocks
                    .iter()
                    .map(|b| b.rect().x0)
                    .fold(f64::INFINITY, f64::min);
                let s_max_x = sub_blocks
                    .iter()
                    .map(|b| b.rect().x1)
                    .fold(f64::NEG_INFINITY, f64::max);
                let sub_w = if s_min_x.is_finite() && s_max_x.is_finite() {
                    (s_max_x - s_min_x).max(0.0)
                } else {
                    0.0
                };
                if !placed.is_empty() && used_w + sub_w > inner_w + 0.5 {
                    break;
                }
                let target_x0 = if stacks_rl { cur_x - sub_w } else { cur_x };
                let dx = if s_min_x.is_finite() {
                    target_x0 - s_min_x
                } else {
                    0.0
                };
                crate::section::shift_blocks_xy(&mut sub_blocks, dx, 0.0);
                placed.extend(sub_blocks);
                cur_x = if stacks_rl {
                    cur_x - sub_w
                } else {
                    cur_x + sub_w
                };
                used_w += sub_w;
                prev_p = None;
                cursor.blk_idx += 1;
                cursor.para_utf16_start = None;
            }
        }
    }

    let overflow_remains = cursor.blk_idx < source.len();
    if !placed.is_empty() {
        let min_x = placed
            .iter()
            .map(|b| b.rect().x0)
            .fold(f64::INFINITY, f64::min);
        let max_x = placed
            .iter()
            .map(|b| b.rect().x1)
            .fold(f64::NEG_INFINITY, f64::max);
        let content_w = if min_x.is_finite() && max_x.is_finite() {
            (max_x - min_x).max(0.0)
        } else {
            0.0
        };
        let h_shift =
            crate::drawing::vertical_textbox_h_shift(inner_w, content_w, vert_mode, props.valign);
        let norm_dx = if min_x.is_finite() { -min_x } else { 0.0 };
        crate::section::shift_blocks_xy(
            &mut placed,
            slot.rect.x0 + props.l_ins + norm_dx + h_shift,
            slot.rect.y0 + props.t_ins,
        );
    }
    Ok((Arc::from(placed), overflow_remains))
}

pub(super) fn fill_single_linked_box(
    pass: &LayoutPassContext<'_>,
    part_id: &PartId,
    slot: &LinkedChainSlot,
    wsp_opt: Option<&OoxmlElement>,
    source: &[LinkedSourceBlock],
    page_info: &ParagraphPageInfo,
    cursor: &mut LinkedFillCursor,
) -> Result<(Arc<[BlockBox]>, bool), LayoutError> {
    let props = wsp_opt.map_or_else(
        crate::drawing::TextboxBodyProps::default,
        parse_textbox_body_layout_props,
    );
    let vert_mode = props.vert.to_layout_mode();
    if vert_mode.is_vertical_flow() {
        return fill_single_vertical_linked_box(
            pass,
            part_id,
            slot,
            (props, vert_mode, source),
            page_info,
            cursor,
        );
    }
    let inner_w = (slot.rect.width() - props.l_ins - props.r_ins).max(1.0);
    let inner_h = (slot.rect.height() - props.t_ins - props.b_ins).max(0.0);
    let fixed_spacing = pass
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);

    let mut placed: Vec<BlockBox> = Vec::new();
    let mut cur_y = 0.0_f64;
    let mut prev_p: Option<Arc<BuiltParagraphLines>> = None;

    while cursor.blk_idx < source.len() {
        match &source[cursor.blk_idx] {
            LinkedSourceBlock::Paragraph(src) => {
                let built = Arc::new(build_linked_para_for_width(
                    pass,
                    src,
                    cursor.para_utf16_start,
                    inner_w,
                    VerticalLayoutMode::Horizontal,
                    page_info,
                )?);
                let (gap, sb_col, ctx_a) = if cursor.para_utf16_start.is_some() {
                    (0.0, 0.0, false)
                } else {
                    compute_inter_paragraph_gap(
                        prev_p.as_deref(),
                        &built,
                        placed.is_empty(),
                        fixed_spacing,
                    )
                };
                if built.lines.is_empty() {
                    if !push_empty_linked_para(
                        &built,
                        inner_h,
                        &mut cur_y,
                        (gap, sb_col, ctx_a),
                        inner_w,
                        &mut placed,
                    ) {
                        break;
                    }
                    prev_p = Some(built);
                    cursor.blk_idx += 1;
                    cursor.para_utf16_start = None;
                    continue;
                }
                let avail = (inner_h - cur_y - gap).max(0.0);
                let take = count_fitting_lines(&built.lines, avail);
                if take == 0 {
                    break;
                }
                cur_y = emit_fitting_para_lines(
                    &built,
                    prev_p.as_deref(),
                    take,
                    cur_y + gap,
                    inner_w,
                    (sb_col, ctx_a),
                    &mut placed,
                );
                let is_complete = take == built.lines.len();
                prev_p = Some(built.clone());
                if is_complete {
                    cursor.blk_idx += 1;
                    cursor.para_utf16_start = None;
                } else {
                    cursor.para_utf16_start = Some(built.lines[take].utf16_start);
                    break;
                }
            }
            LinkedSourceBlock::Other(raw_blk) => {
                let mut tmp_proof = Vec::new();
                let mut flow_ctx = FlowBuildContext {
                    read: pass.read,
                    proof_chunks: &mut tmp_proof,
                    comment_spans: None,
                };
                let out = layout_story_blocks_unbounded_with_depth(
                    std::slice::from_ref(raw_blk),
                    StoryFragmentOpts {
                        part_id,
                        col_width: inner_w,
                        page_info,
                        settlement: pass.prev_settlement,
                        is_pass_two: pass.is_pass_two,
                        note_ctx: NoteMarkContext::default(),
                        vertical_mode: VerticalLayoutMode::Horizontal,
                        font_scale: 1.0,
                        ln_spc_reduction: 0.0,
                    },
                    &mut flow_ctx,
                    1,
                    None,
                )?;
                let mut sub_blocks = out.blocks;
                let sub_h = out.height_pt;
                if cur_y + sub_h > inner_h + 0.5 {
                    break;
                }
                crate::section::shift_blocks_xy(&mut sub_blocks, 0.0, cur_y);
                placed.extend(sub_blocks);
                cur_y += sub_h;
                prev_p = None;
                cursor.blk_idx += 1;
                cursor.para_utf16_start = None;
            }
        }
    }

    let overflow_remains = cursor.blk_idx < source.len();
    if !placed.is_empty() {
        let v_shift = match props.valign {
            TextboxVAlign::Top => 0.0,
            TextboxVAlign::Center => ((inner_h - cur_y) * 0.5).max(0.0),
            TextboxVAlign::Bottom => (inner_h - cur_y).max(0.0),
        };
        crate::section::shift_blocks_xy(
            &mut placed,
            slot.rect.x0 + props.l_ins,
            slot.rect.y0 + props.t_ins + v_shift,
        );
    }
    Ok((Arc::from(placed), overflow_remains))
}
