use super::{
    ActiveColumnPage, Arc, BTreeMap, BTreeSet, BlockBox, BuildParagraphInput, CharGridSpec,
    CompatibilityRule, DocumentFieldDeps, FieldEvalCtx, FieldEvalRuntime, FieldSettlementState,
    FlowBuildContext, FlowReadEnv, HeaderFooterCatalog, HfFramePageGeom, HfUnboundedStoryResult,
    InlineToken, LayoutError, LayoutOptions, LineSpacingRule, MAX_TABLE_DEPTH, MarkupFilter,
    MarkupViewMode, NodeId, NodeKind, NoteMarkContext, NumberFormat, NumberingResolver,
    OoxmlElement, OoxmlNode, OoxmlPackage, PackageMetadata, PaginationCursor, ParagraphPageInfo,
    ParagraphProofRun, PartId, PendingSectionItem, PrewalkedBlock, PrewalkedSection,
    ResolvedInlinePiece, ResolvedParagraphStyle, SectionSpec, StoryBlock, StoryFragmentOpts,
    StoryTable, TablePassServices, TextDirection, UnboundedStoryResult, VerticalLayoutMode,
    WalkedParagraph, advance_paragraph_marker, build_paragraph_lines,
    collect_ref_targets_from_tokens, collect_style_catalog_meta,
    collect_table_cells_with_scope_for_scan, compute_blocked_ref_bookmarks,
    drop_cap_ref_body_line_h, hf_frame_group_end, paginate_subdocument_item,
    paginate_table_across_pages, place_hf_floating_table, place_hf_frame_group,
    place_paragraph_across_pages, prepare_table_for_pass, prewalk_story_slice_blocks,
    proof_chunk_from_piece, read_bibliography_from_package, resolve_paragraph_tokens,
    resolve_paragraph_tokens_with_citation_positions, scan_paragraph_bookmarks_and_refs_for_mode,
    walk_table_cell_blocks_with_scope_for_mode,
};

pub(super) fn contains_ascii_ci(haystack: &str, needle_upper: &str) -> bool {
    let hb = haystack.as_bytes();
    let nb = needle_upper.as_bytes();
    if nb.is_empty() || hb.len() < nb.len() {
        return false;
    }
    hb.windows(nb.len()).any(|w| w.eq_ignore_ascii_case(nb))
}

pub(super) fn scan_element_field_deps(root: &OoxmlElement, deps: &mut DocumentFieldDeps) {
    let mut stack = vec![root];
    while let Some(el) = stack.pop() {
        if deps.has_filesize && deps.has_word_char_stats && deps.has_toa {
            return;
        }
        let mut instr_buf: Option<String> = None;
        if matches!(el.kind, NodeKind::FldSimple) {
            deps.has_any_field = true;
            if let Some(instr) = el.wml_attr("instr") {
                instr_buf = Some(instr.to_owned());
            }
        } else if matches!(el.kind, NodeKind::InstrText) || el.is_wml("delInstrText") {
            deps.has_any_field = true;
            let mut s = String::new();
            for ch in &el.children {
                if let OoxmlNode::Text(t) = ch {
                    s.push_str(&t.value);
                }
            }
            if !s.is_empty() {
                instr_buf = Some(s);
            }
        } else if matches!(el.kind, NodeKind::FldChar) {
            deps.has_any_field = true;
        }
        if let Some(txt) = instr_buf {
            deps.has_filesize |= contains_ascii_ci(&txt, "FILESIZE");
            deps.has_word_char_stats |=
                contains_ascii_ci(&txt, "NUMWORDS") || contains_ascii_ci(&txt, "NUMCHARS");
            deps.has_toa |= contains_ascii_ci(&txt, "TOA");
        }
        for ch in &el.children {
            if let OoxmlNode::Element(sub) = ch {
                stack.push(sub);
            }
        }
    }
}

pub(super) fn scan_paragraph_instr_tokens(tokens: &[InlineToken], deps: &mut DocumentFieldDeps) {
    let mut active_instr = String::new();
    for tok in tokens {
        match tok {
            InlineToken::FldSimple { instr, .. } => {
                deps.has_any_field = true;
                deps.has_filesize |= contains_ascii_ci(instr, "FILESIZE");
                deps.has_word_char_stats |=
                    contains_ascii_ci(instr, "NUMWORDS") || contains_ascii_ci(instr, "NUMCHARS");
                deps.has_toa |= contains_ascii_ci(instr, "TOA");
            }
            InlineToken::InstrText { text, .. } => {
                deps.has_any_field = true;
                active_instr.push_str(text);
            }
            InlineToken::FldChar {
                kind: crate::walker::FldCharKind::Separate | crate::walker::FldCharKind::End,
                ..
            } => {
                deps.has_any_field = true;
                if !active_instr.is_empty() {
                    deps.has_filesize |= contains_ascii_ci(&active_instr, "FILESIZE");
                    deps.has_word_char_stats |= contains_ascii_ci(&active_instr, "NUMWORDS")
                        || contains_ascii_ci(&active_instr, "NUMCHARS");
                    deps.has_toa |= contains_ascii_ci(&active_instr, "TOA");
                    active_instr.clear();
                }
            }
            InlineToken::FldChar { .. } => {
                deps.has_any_field = true;
            }
            _ => {}
        }
    }
}

pub(crate) fn scan_document_field_deps(
    sections: &[PrewalkedSection],
    hf_catalog: &HeaderFooterCatalog,
) -> DocumentFieldDeps {
    let mut deps = DocumentFieldDeps::default();
    for sec in sections {
        for blk in &sec.blocks {
            match blk {
                PrewalkedBlock::Paragraph(p) => {
                    scan_paragraph_instr_tokens(&p.walked.tokens, &mut deps);
                    scan_element_field_deps(&p.story.element, &mut deps);
                }
                PrewalkedBlock::Table(t) => scan_element_field_deps(&t.element, &mut deps),
                PrewalkedBlock::SubDocument(_) => deps.has_any_field = true,
            }
            if deps.has_filesize && deps.has_word_char_stats && deps.has_toa {
                return deps;
            }
        }
    }
    for part in hf_catalog.parts.values() {
        for blk in &part.flow_blocks {
            match blk {
                StoryBlock::Paragraph(p) => scan_element_field_deps(&p.element, &mut deps),
                StoryBlock::Table(t) => scan_element_field_deps(&t.element, &mut deps),
                StoryBlock::SubDocument { .. } => {}
            }
            if deps.has_filesize && deps.has_word_char_stats && deps.has_toa {
                return deps;
            }
        }
    }
    deps
}

pub(crate) fn compute_package_byte_size_for_deps(
    pkg: &OoxmlPackage,
    deps: DocumentFieldDeps,
) -> Option<u64> {
    if deps.has_filesize {
        pkg.to_bytes().ok().map(|b| b.len() as u64)
    } else {
        None
    }
}

/// reachability to cycles, or `REF` chain depths exceeding `MAX_FIELD_EXPANSION_DEPTH`.
pub(crate) fn collect_blocked_ref_bookmarks_for_mode(
    sections: &[PrewalkedSection],
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> BTreeSet<String> {
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for sec in sections {
        for blk in &sec.blocks {
            match blk {
                PrewalkedBlock::Paragraph(p) => {
                    if !p.walked.bookmark_spans.is_empty() {
                        let mut targets = BTreeSet::new();
                        collect_ref_targets_from_tokens(&p.walked.tokens, &mut targets);
                        for (bm_name, _, _) in &p.walked.bookmark_spans {
                            edges
                                .entry(bm_name.clone())
                                .or_default()
                                .extend(targets.iter().cloned());
                        }
                    }
                }
                PrewalkedBlock::Table(tbl) => {
                    collect_table_bookmark_ref_edges(tbl, 0, mode, filter, &mut edges);
                }
                PrewalkedBlock::SubDocument(_) => {}
            }
        }
    }
    compute_blocked_ref_bookmarks(&edges)
}

pub(super) fn collect_table_bookmark_ref_edges(
    tbl: &StoryTable,
    depth: usize,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    edges: &mut BTreeMap<String, BTreeSet<String>>,
) {
    if depth >= MAX_TABLE_DEPTH {
        return;
    }
    for (cell, cell_scope) in
        collect_table_cells_with_scope_for_scan(&tbl.element, &tbl.mce_scope, mode, filter)
    {
        for blk in walk_table_cell_blocks_with_scope_for_mode(
            &tbl.part_id,
            &cell,
            mode,
            filter,
            &cell_scope,
        ) {
            match blk {
                StoryBlock::Paragraph(sp) => {
                    let (bms, targets) =
                        scan_paragraph_bookmarks_and_refs_for_mode(&sp.element, mode, filter);
                    for bm_name in bms {
                        edges
                            .entry(bm_name)
                            .or_default()
                            .extend(targets.iter().cloned());
                    }
                }
                StoryBlock::Table(nested) => {
                    collect_table_bookmark_ref_edges(&nested, depth + 1, mode, filter, edges);
                }
                StoryBlock::SubDocument { .. } => {}
            }
        }
    }
}

/// Resolves inline field tokens in `walked` and produces proof runs whose `hash_paragraph_runs`
/// digest matches [`layout_document_full`].
#[must_use]
pub fn extract_paragraph_proof_runs(
    pkg: &OoxmlPackage,
    walked: &WalkedParagraph,
    paragraph_id: NodeId,
    options: &LayoutOptions<'_>,
) -> Vec<ParagraphProofRun> {
    let metadata = PackageMetadata::from_package(pkg);
    let style_meta = collect_style_catalog_meta(pkg);
    let bibliography = read_bibliography_from_package(pkg);
    let settlement = FieldSettlementState::default();
    let page_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: "1".to_owned(),
        section_index: 0,
        section_page_count: 1,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let mut seq_counters = BTreeMap::new();
    let mut field_runtime = FieldEvalRuntime::default();
    let mut extra_tc = Vec::new();
    let mut extra_xe = Vec::new();
    let mut extra_seq = Vec::new();
    let mut extra_citations = Vec::new();
    let mut eval_ctx = FieldEvalCtx {
        metadata: &metadata,
        settlement: &settlement,
        page_info: &page_info,
        current_paragraph_id: Some(paragraph_id),
        document_filename: options.document_filename,
        reference_datetime: options.reference_datetime,
        field_overrides: &options.field_overrides,
        style_aliases: &style_meta.aliases,
        is_pass_two: true,
        seq_counters: &mut seq_counters,
        extra_tc_entries: &mut extra_tc,
        extra_xe_entries: &mut extra_xe,
        extra_seq_entries: &mut extra_seq,
        table_formula_results: None,
        bibliography: Some(&bibliography),
        extra_citation_tags: &mut extra_citations,
        user_identity: options.user_identity,
        user_address: options.user_address,
        package_byte_size: None,
        current_outline_level: None,
        mail_merge_preview: options.mail_merge_preview,
        runtime: &mut field_runtime,
    };
    resolve_paragraph_tokens(walked, &mut eval_ctx)
        .iter()
        .filter_map(proof_chunk_from_piece)
        .map(|chunk| ParagraphProofRun {
            text: chunk.text,
            lang: chunk.lang.as_deref().map(str::to_owned),
            no_proof: chunk.no_proof,
            utf16_start: chunk.logical_utf16_start,
            utf16_len: chunk.logical_utf16_len,
        })
        .collect()
}

pub(crate) fn build_pending_items_for_blocks(
    blocks: &[StoryBlock],
    section_index: usize,
    opts: StoryFragmentOpts<'_>,
    env: &mut FlowBuildContext<'_>,
) -> Result<Vec<PendingSectionItem>, LayoutError> {
    build_pending_items_with_depth(blocks, section_index, opts, env, 0)
}

pub(super) fn build_pending_items_with_depth(
    blocks: &[StoryBlock],
    section_index: usize,
    opts: StoryFragmentOpts<'_>,
    env: &mut FlowBuildContext<'_>,
    textbox_depth: usize,
) -> Result<Vec<PendingSectionItem>, LayoutError> {
    if blocks.is_empty() {
        return Ok(Vec::new());
    }
    let mut open_comments = Vec::new();
    let prewalked = prewalk_story_slice_blocks(
        env.read.pkg,
        opts.part_id,
        env.read.cascade,
        blocks,
        (
            env.read.options,
            env.read.markup_catalog,
            &mut open_comments,
        ),
    );
    let mut numbering =
        NumberingResolver::from_package(env.read.pkg, env.read.compat, env.read.cascade);
    let mut seq_counters: BTreeMap<String, u32> = BTreeMap::new();
    let mut field_runtime = FieldEvalRuntime {
        set_variables: opts.settlement.set_variables.clone(),
        ..Default::default()
    };
    let mut items = Vec::with_capacity(prewalked.len());
    let sec_spec = SectionSpec::single_col_for_fragment(opts.col_width);
    let container_v_mode = opts.vertical_mode;

    for (blk_idx, blk) in prewalked.iter().enumerate() {
        match blk {
            PrewalkedBlock::Paragraph(pre) => {
                let marker = advance_paragraph_marker(&pre.para_style, &mut numbering);
                let mut extra_tc = Vec::new();
                let mut extra_xe = Vec::new();
                let mut extra_seq = Vec::new();
                let mut extra_citations = Vec::new();
                let mut eval_ctx = FieldEvalCtx {
                    metadata: env.read.metadata,
                    settlement: opts.settlement,
                    page_info: opts.page_info,
                    current_paragraph_id: Some(pre.story.element.id),
                    document_filename: env.read.options.document_filename,
                    reference_datetime: env.read.options.reference_datetime,
                    field_overrides: &env.read.options.field_overrides,
                    style_aliases: &env.read.style_meta.aliases,
                    is_pass_two: opts.is_pass_two,
                    seq_counters: &mut seq_counters,
                    extra_tc_entries: &mut extra_tc,
                    extra_xe_entries: &mut extra_xe,
                    extra_seq_entries: &mut extra_seq,
                    table_formula_results: None,
                    bibliography: Some(env.read.bibliography),
                    extra_citation_tags: &mut extra_citations,
                    user_identity: env.read.options.user_identity,
                    user_address: env.read.options.user_address,
                    package_byte_size: env.read.package_byte_size,
                    current_outline_level: pre.outline_level,
                    mail_merge_preview: env.read.options.mail_merge_preview,
                    runtime: &mut field_runtime,
                };
                let (mut pieces, citation_positions) =
                    resolve_paragraph_tokens_with_citation_positions(&pre.walked, &mut eval_ctx);
                let extra_ta = std::mem::take(&mut field_runtime.extra_ta_entries);
                let self_stat_words = std::mem::take(&mut field_runtime.self_stat_words);
                let self_stat_chars = std::mem::take(&mut field_runtime.self_stat_chars);
                let scaled_pre;
                let eff_pre =
                    if (opts.font_scale - 1.0).abs() > 1e-4 || opts.ln_spc_reduction.abs() > 1e-4 {
                        let mut p = (**pre).clone();
                        scale_para_for_autofit(
                            &mut p.para_style,
                            opts.font_scale,
                            opts.ln_spc_reduction,
                        );
                        scale_pieces_font_size(&mut pieces, opts.font_scale);
                        scaled_pre = p;
                        &scaled_pre
                    } else {
                        pre.as_ref()
                    };
                let drop_cap_body_line_h_pt = drop_cap_ref_body_line_h(
                    &eff_pre.para_style,
                    prewalked.get(blk_idx + 1),
                    env.read.measurer,
                    None,
                );
                let built = build_paragraph_lines(BuildParagraphInput {
                    pre: eff_pre,
                    pieces: &pieces,
                    marker: marker.as_ref(),
                    tc_entries: extra_tc,
                    xe_entries: extra_xe,
                    seq_entries: extra_seq,
                    ta_entries: extra_ta,
                    self_stat_words,
                    self_stat_chars,
                    citation_positions,
                    col_width: opts.col_width,
                    cascade: env.read.cascade,
                    compat: env.read.compat,
                    measurer: env.read.measurer,
                    style_meta: env.read.style_meta,
                    in_table_cell: false,
                    grid_pitch_pt: None,
                    char_grid: CharGridSpec::default(),
                    note_marks: opts.note_ctx.note_marks,
                    active_note_id: opts.note_ctx.active_note_id,
                    read_env: Some(env.read),
                    page_info: Some(opts.page_info),
                    settlement: opts.settlement,
                    is_pass_two: opts.is_pass_two,
                    no_wrap: false,
                    vertical_mode: container_v_mode,
                    textbox_depth,
                    drop_cap_body_line_h_pt,
                    first_line_start_override: None,
                    anchor_rel_bounds: None,
                })?;
                env.proof_chunks
                    .push((pre.story.element.id, built.proof_chunks.clone()));
                env.proof_chunks
                    .extend(built.tbx_proof_chunks.iter().cloned());
                if let Some(map) = env.comment_spans.as_deref_mut() {
                    built.collect_comment_spans(map);
                }
                items.push(PendingSectionItem::Paragraph {
                    section_index,
                    para: Arc::new(built),
                });
            }
            PrewalkedBlock::Table(story_tbl) => {
                let mut services = TablePassServices {
                    pkg: env.read.pkg,
                    compat: env.read.compat,
                    cascade: env.read.cascade,
                    metadata: env.read.metadata,
                    measurer: env.read.measurer,
                    options: env.read.options,
                    markup_catalog: env.read.markup_catalog,
                    style_meta: env.read.style_meta,
                    theme: env.read.theme,
                    bibliography: env.read.bibliography,
                    hyphenation: env.read.hyphenation,
                    hyphenators: env.read.hyphenators,
                    package_byte_size: env.read.package_byte_size,
                    prev_settlement: opts.settlement,
                    note_marks: opts.note_ctx.note_marks,
                    active_note_id: opts.note_ctx.active_note_id,
                    is_pass_two: opts.is_pass_two,
                    section_index,
                    section_spec: &sec_spec,
                    numbering: &mut numbering,
                    seq_counters: &mut seq_counters,
                    field_runtime: &mut field_runtime,
                    proof_chunks: env.proof_chunks,
                };
                if let Some(prepared) =
                    prepare_table_for_pass(story_tbl, opts.col_width, 0, &mut services)?
                {
                    if let Some(map) = env.comment_spans.as_deref_mut() {
                        prepared.collect_comment_spans(map);
                    }
                    items.push(PendingSectionItem::Table {
                        section_index,
                        table: Arc::new(prepared),
                    });
                }
            }
            PrewalkedBlock::SubDocument(subdoc) => {
                items.push(PendingSectionItem::SubDocument {
                    section_index,
                    subdoc: Arc::clone(subdoc),
                });
            }
        }
    }
    Ok(items)
}

pub(super) fn scale_para_for_autofit(
    para: &mut ResolvedParagraphStyle,
    font_scale: f32,
    ln_spc_reduction: f32,
) {
    let fs = font_scale.clamp(0.05, 2.0);
    let sp_mult = (1.0 - f64::from(ln_spc_reduction)).clamp(0.05, 1.0);
    para.default_run_style.font_size_pt =
        (para.default_run_style.font_size_pt * fs).clamp(1.0, 400.0);
    para.space_before_pt *= f64::from(fs);
    para.space_after_pt *= f64::from(fs);
    match para.line_spacing.rule {
        LineSpacingRule::Auto => {
            para.line_spacing.value = (para.line_spacing.value * sp_mult).max(24.0);
        }
        LineSpacingRule::Exact | LineSpacingRule::AtLeast => {
            para.line_spacing.value = (para.line_spacing.value * f64::from(fs) * sp_mult).max(1.0);
        }
    }
}

pub(super) fn scale_pieces_font_size(pieces: &mut [ResolvedInlinePiece], font_scale: f32) {
    let fs = font_scale.clamp(0.05, 2.0);
    for piece in pieces {
        let style = match piece {
            ResolvedInlinePiece::Text { style, .. }
            | ResolvedInlinePiece::Hidden { style, .. }
            | ResolvedInlinePiece::Tab { style, .. }
            | ResolvedInlinePiece::Break { style, .. }
            | ResolvedInlinePiece::SoftHyphen { style, .. }
            | ResolvedInlinePiece::Drawing { style, .. }
            | ResolvedInlinePiece::Math { style, .. }
            | ResolvedInlinePiece::AttachmentCard { style, .. }
            | ResolvedInlinePiece::Ruby { style, .. }
            | ResolvedInlinePiece::NoteReference { style, .. }
            | ResolvedInlinePiece::NoteSeparator { style, .. }
            | ResolvedInlinePiece::BidiControl { style, .. }
            | ResolvedInlinePiece::Barcode { style, .. } => style,
        };
        style.font_size_pt = (style.font_size_pt * fs).clamp(1.0, 400.0);
    }
}

/// Evaluates and lays out header/footer story blocks, preserving `w:framePr` and floating-table anchors.
pub(crate) fn layout_story_blocks_unbounded_with_frames(
    blocks: &[StoryBlock],
    opts: StoryFragmentOpts<'_>,
    env: &mut FlowBuildContext<'_>,
    frame_geom: HfFramePageGeom,
) -> Result<HfUnboundedStoryResult, LayoutError> {
    let out = layout_story_blocks_unbounded_with_depth(blocks, opts, env, 0, Some(frame_geom))?;
    Ok(HfUnboundedStoryResult {
        blocks: out.blocks,
        height_pt: out.height_pt,
        frame_anchors: out.frame_anchors,
        float_tables: out.float_tables,
    })
}

/// Lays out `<w:txbxContent>` blocks for floating shapes anchored in headers or footers.
pub(crate) fn layout_hf_textbox_content(
    txbx_content: &OoxmlElement,
    part_id: &PartId,
    params: crate::drawing::TextboxLayoutParams,
    page_info: &ParagraphPageInfo,
    settlement: &FieldSettlementState,
    is_pass_two: bool,
    read: FlowReadEnv<'_>,
) -> Vec<BlockBox> {
    let (story_blocks, _) = crate::walker::walk_story_blocks_for_mode(
        part_id,
        txbx_content,
        read.options.markup_mode,
        &read.options.markup_filter,
    );
    let mut local_proof = Vec::new();
    let mut flow_ctx = FlowBuildContext {
        read,
        proof_chunks: &mut local_proof,
        comment_spans: None,
    };
    layout_story_blocks_unbounded_with_depth(
        &story_blocks,
        StoryFragmentOpts {
            part_id,
            col_width: params.inner_w,
            page_info,
            settlement,
            is_pass_two,
            note_ctx: NoteMarkContext::default(),
            vertical_mode: params.vert_mode,
            font_scale: params.font_scale,
            ln_spc_reduction: params.ln_spc_reduction,
        },
        &mut flow_ctx,
        params.next_depth,
        None,
    )
    .map_or_else(|_| Vec::new(), |out| out.blocks)
}

pub(super) fn layout_story_blocks_unbounded_with_depth(
    blocks: &[StoryBlock],
    opts: StoryFragmentOpts<'_>,
    env: &mut FlowBuildContext<'_>,
    textbox_depth: usize,
    frame_geom: Option<HfFramePageGeom>,
) -> Result<UnboundedStoryResult, LayoutError> {
    if blocks.is_empty() {
        return Ok(UnboundedStoryResult {
            blocks: Vec::new(),
            height_pt: 0.0,
            cited_tags: Vec::new(),
            frame_anchors: Vec::new(),
            float_tables: Vec::new(),
        });
    }
    let col_width = opts.col_width;
    let container_v_mode = opts.vertical_mode;
    let items = build_pending_items_with_depth(blocks, 0, opts, env, textbox_depth)?;
    let mut sec_spec = SectionSpec::single_col_for_fragment(col_width);
    if container_v_mode.is_vertical_flow() {
        sec_spec.text_direction = match container_v_mode {
            VerticalLayoutMode::VerticalUax50Rl | VerticalLayoutMode::StackedUprightRl => {
                TextDirection::TbRl
            }
            VerticalLayoutMode::VerticalRotatedCwRl => TextDirection::TbRlV,
            VerticalLayoutMode::VerticalRotatedCcwLr => TextDirection::BtLr,
            _ => TextDirection::TbLrV,
        };
        sec_spec.width_pt = 100_000.0;
        sec_spec.height_pt = col_width.max(18.0);
        if let Some(col0) = sec_spec.columns.first_mut() {
            col0.width_pt = 100_000.0;
        }
    } else {
        sec_spec.height_pt = 100_000.0;
    }
    let fixed_spacing = env
        .read
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let mut v_pages = vec![ActiveColumnPage::new_virtual(sec_spec.clone())];
    let mut dummy_sec_page = 0usize;
    let mut dummy_page_num = 1u32;
    let mut local_settlement = FieldSettlementState::default();
    let mut frame_anchors = Vec::new();
    let mut float_tables = Vec::new();
    let mut idx = 0usize;
    while idx < items.len() {
        if let Some(geom) = frame_geom
            && let Some(group_end) = hf_frame_group_end(&items, idx)
        {
            let flow_cursor_y = v_pages.last().map_or(0.0, |ap| ap.cursor_y);
            place_hf_frame_group(
                &items[idx..group_end],
                geom,
                col_width,
                flow_cursor_y,
                fixed_spacing,
                env.read.compat,
                &mut local_settlement,
                &mut frame_anchors,
            )?;
            idx = group_end;
            continue;
        }
        match &items[idx] {
            PendingSectionItem::Paragraph { para: p, .. } => {
                let next_p = items.get(idx + 1).and_then(|n| match n {
                    PendingSectionItem::Paragraph { para, .. } => Some(para.as_ref()),
                    PendingSectionItem::Table { .. } | PendingSectionItem::SubDocument { .. } => {
                        None
                    }
                });
                place_paragraph_across_pages(
                    &mut v_pages,
                    PaginationCursor {
                        sec_spec: &sec_spec,
                        sec_idx: 0,
                        sec_page_idx: &mut dummy_sec_page,
                        page_num_counter: &mut dummy_page_num,
                        fixed_spacing,
                        collect_tc: false,
                        oracle: None,
                        virtual_unbounded: true,
                    },
                    p,
                    next_p,
                    false,
                    &mut local_settlement,
                )?;
            }
            PendingSectionItem::Table { table, .. } => {
                if let Some(geom) = frame_geom
                    && table.is_floating()
                {
                    let flow_cursor_y = v_pages.last().map_or(0.0, |ap| ap.cursor_y);
                    float_tables.extend(place_hf_floating_table(
                        table,
                        geom,
                        col_width,
                        flow_cursor_y,
                        fixed_spacing,
                        env.read.compat,
                        &mut local_settlement,
                    )?);
                    idx += 1;
                    continue;
                }
                if let Some(ap) = v_pages.last_mut() {
                    ap.drop_cap_pair_active = false;
                    if let Some(clear_y) = ap.drop_cap_min_clear_y.take() {
                        ap.cursor_y = ap.cursor_y.max(clear_y);
                    }
                }
                paginate_table_across_pages(
                    &mut v_pages,
                    PaginationCursor {
                        sec_spec: &sec_spec,
                        sec_idx: 0,
                        sec_page_idx: &mut dummy_sec_page,
                        page_num_counter: &mut dummy_page_num,
                        fixed_spacing,
                        collect_tc: false,
                        oracle: None,
                        virtual_unbounded: true,
                    },
                    table,
                    env.read.compat,
                    &mut local_settlement,
                )?;
            }
            PendingSectionItem::SubDocument { subdoc, .. } => {
                paginate_subdocument_item(
                    &mut v_pages,
                    PaginationCursor {
                        sec_spec: &sec_spec,
                        sec_idx: 0,
                        sec_page_idx: &mut dummy_sec_page,
                        page_num_counter: &mut dummy_page_num,
                        fixed_spacing,
                        collect_tc: false,
                        oracle: None,
                        virtual_unbounded: true,
                    },
                    subdoc,
                    env.read.compat,
                )?;
            }
        }
        idx += 1;
    }
    let mut blks = v_pages
        .into_iter()
        .next()
        .map(|mut ap| std::mem::take(&mut ap.col_blocks[0]))
        .unwrap_or_default();
    if container_v_mode.is_vertical_flow() && container_v_mode.stacks_right_to_left() {
        let min_x = blks
            .iter()
            .map(|b| b.rect().x0)
            .fold(f64::INFINITY, f64::min);
        if min_x.is_finite() {
            crate::section::shift_blocks_xy(&mut blks, -min_x, 0.0);
        }
    }
    let total_h = blks.iter().map(|b| b.rect().y1).fold(0.0_f64, f64::max);
    Ok(UnboundedStoryResult {
        blocks: blks,
        height_pt: total_h,
        cited_tags: local_settlement.cited_tags,
        frame_anchors,
        float_tables,
    })
}
