use super::{
    Arc, BTreeMap, BTreeSet, BUNDLED_HYPHENATORS, CompatibilityProfile, DocumentLayout,
    DocumentViewMode, FieldEvalCtx, FieldEvalRuntime, FieldSettlementState, FieldShiftCheck,
    FlowReadEnv, FootnoteNegotiationState, HfLayoutCache, HyphenatorRegistry, InlineToken,
    LayoutError, LayoutOptions, LayoutPassContext, MAX_NOTE_REFLOW_ATTEMPTS, MAX_VIEWPORT_WIDTH_PT,
    MIN_VIEWPORT_WIDTH_PT, MarkupCatalog, MarkupWalkOptions, NodeId, NodeKind, NoteCatalog,
    OoxmlElement, OoxmlNode, OoxmlPackage, PackageMetadata, PageLayout, ParagraphPageInfo, PartId,
    PositionedRunKind, PrewalkedBlock, PrewalkedParagraph, PrewalkedSection, PrewalkedSubDocument,
    ProofChunkSpec, ProofEngine, ResolvedInlinePiece, ResolvedNoteMarks, SectionBreakType,
    SectionSpec, SectionStorySlice, SettledFieldMeta, SettledFieldWalkCtx, StoryBlock, StoryTable,
    StyleCascade, StyleCatalogMeta, TextMeasurer, ThemeCatalog, ToaRegion, TocRegion,
    WalkedParagraph, XmlNamespace, attach_proofing_results, build_hf_catalog,
    collect_blocked_ref_bookmarks_for_mode, collect_custom_mark_note_refs,
    collect_table_cells_with_scope_for_scan, compute_package_byte_size_for_deps, default_page_info,
    detect_toa_regions, detect_toc_regions, effective_p_pr_for_mode, find_wml_child,
    group_blocks_into_sections, read_bibliography_from_package, read_hyphenation_settings,
    read_section_settings, resolve_chapter_prefix, resolve_paragraph_tokens, run_layout_pass,
    scan_document_field_deps, settlement_converged, should_reconcile_fn_after_field_shift,
    walk_paragraph_inlines_for_story, walk_story_blocks_with_package_for_mode,
    walk_table_cell_blocks_with_scope_for_mode, wml_attr,
};

/// Clamps and quantizes an optional canvas viewport width in points to `240..=4096`.
#[must_use]
pub fn quantize_viewport_width_pt(raw: Option<f64>) -> Option<u32> {
    let val = raw?;
    if !val.is_finite() {
        return None;
    }
    Some(
        val.clamp(MIN_VIEWPORT_WIDTH_PT, MAX_VIEWPORT_WIDTH_PT)
            .round() as u32,
    )
}

pub(crate) fn effective_viewport_width_pt(options: &LayoutOptions<'_>) -> Option<u32> {
    if options.view_mode == DocumentViewMode::WebLayout {
        quantize_viewport_width_pt(options.viewport_width_pt)
    } else {
        None
    }
}

pub(crate) const fn is_continuous_stream_mode(mode: DocumentViewMode) -> bool {
    matches!(mode, DocumentViewMode::WebLayout | DocumentViewMode::Draft)
}

pub(crate) fn bundled_hyphenator_registry() -> &'static HyphenatorRegistry {
    BUNDLED_HYPHENATORS.get_or_init(HyphenatorRegistry::with_bundled_packs)
}

/// Performs full multi-pass Word-faithful layout of `pkg` using `measurer` and optional `proof`.
pub fn layout_document_full(
    pkg: &OoxmlPackage,
    measurer: &dyn TextMeasurer,
    proof: Option<&mut ProofEngine>,
    options: &LayoutOptions<'_>,
) -> Result<DocumentLayout, LayoutError> {
    layout_document_internal(pkg, measurer, proof, options).map(|(doc, _)| doc)
}

/// Computes full layout and returns `(DocumentLayout, settled_field_values_by_node_id)` for field updates.
pub fn collect_settled_field_values(
    pkg: &OoxmlPackage,
    measurer: &dyn TextMeasurer,
    options: &LayoutOptions<'_>,
) -> Result<(DocumentLayout, BTreeMap<NodeId, String>), LayoutError> {
    let (layout, meta) = layout_document_internal(pkg, measurer, None, options)?;
    let mut seq_counters: BTreeMap<String, u32> = BTreeMap::new();
    let mut field_runtime = FieldEvalRuntime::default();
    let mut out: BTreeMap<NodeId, String> = BTreeMap::new();
    let mut ctx = SettledFieldWalkCtx {
        options,
        meta: &meta,
        seq_counters: &mut seq_counters,
        field_runtime: &mut field_runtime,
        out: &mut out,
    };

    for sec in &meta.prewalked {
        for blk in &sec.blocks {
            collect_block_settled_fields(blk, &sec.spec, sec.section_index, None, &mut ctx);
        }
    }
    collect_hf_settled_fields(&layout, options, &meta, ctx.out);
    collect_note_settled_fields(options, &meta, ctx.out);
    Ok((layout, out))
}

pub(super) fn collect_para_settled_fields(
    walked: &WalkedParagraph,
    para_id: NodeId,
    page_info: &ParagraphPageInfo,
    ctx: &mut SettledFieldWalkCtx<'_>,
) {
    let mut extra_tc = Vec::new();
    let mut extra_xe = Vec::new();
    let mut extra_seq = Vec::new();
    let mut extra_citations = Vec::new();
    let mut eval_ctx = FieldEvalCtx {
        metadata: &ctx.meta.metadata,
        settlement: &ctx.meta.settlement,
        page_info,
        current_paragraph_id: Some(para_id),
        document_filename: ctx.options.document_filename,
        reference_datetime: ctx.options.reference_datetime,
        field_overrides: &ctx.options.field_overrides,
        style_aliases: &ctx.meta.style_meta.aliases,
        is_pass_two: true,
        seq_counters: ctx.seq_counters,
        extra_tc_entries: &mut extra_tc,
        extra_xe_entries: &mut extra_xe,
        extra_seq_entries: &mut extra_seq,
        table_formula_results: None,
        bibliography: Some(&ctx.meta.bibliography),
        extra_citation_tags: &mut extra_citations,
        user_identity: ctx.options.user_identity,
        user_address: ctx.options.user_address,
        package_byte_size: ctx.meta.package_byte_size,
        current_outline_level: None,
        mail_merge_preview: ctx.options.mail_merge_preview,
        runtime: ctx.field_runtime,
    };
    for piece in resolve_paragraph_tokens(walked, &mut eval_ctx) {
        if let ResolvedInlinePiece::Text {
            node_id,
            text,
            kind: PositionedRunKind::FieldResult,
            ..
        } = piece
        {
            ctx.out.entry(node_id).or_default().push_str(&text);
        }
    }
}

pub(super) fn collect_block_settled_fields(
    blk: &PrewalkedBlock,
    spec: &SectionSpec,
    section_index: usize,
    page_info_override: Option<&ParagraphPageInfo>,
    ctx: &mut SettledFieldWalkCtx<'_>,
) {
    match blk {
        PrewalkedBlock::Paragraph(pre) => {
            let owned_info;
            let page_info = if let Some(ov) = page_info_override {
                ov
            } else {
                owned_info = default_page_info(
                    &ctx.meta.settlement,
                    pre.story.element.id,
                    spec,
                    section_index,
                );
                &owned_info
            };
            collect_para_settled_fields(&pre.walked, pre.story.element.id, page_info, ctx);
        }
        PrewalkedBlock::Table(story_tbl) => {
            collect_table_settled_fields(story_tbl, spec, section_index, page_info_override, ctx);
        }
        PrewalkedBlock::SubDocument(_) => {}
    }
}

pub(super) fn collect_table_settled_fields(
    story_tbl: &StoryTable,
    spec: &SectionSpec,
    section_index: usize,
    page_info_override: Option<&ParagraphPageInfo>,
    ctx: &mut SettledFieldWalkCtx<'_>,
) {
    let mut dummy_comments = Vec::new();
    for (tc, tc_scope) in collect_table_cells_with_scope_for_scan(
        &story_tbl.element,
        &story_tbl.mce_scope,
        ctx.options.markup_mode,
        &ctx.options.markup_filter,
    ) {
        let cell_blocks = walk_table_cell_blocks_with_scope_for_mode(
            &story_tbl.part_id,
            &tc,
            ctx.options.markup_mode,
            &ctx.options.markup_filter,
            &tc_scope,
        );
        let prewalked = prewalk_story_slice_blocks(
            ctx.meta.pkg,
            &story_tbl.part_id,
            &ctx.meta.cascade,
            &cell_blocks,
            (ctx.options, &ctx.meta.markup_catalog, &mut dummy_comments),
        );
        for cb in &prewalked {
            collect_block_settled_fields(cb, spec, section_index, page_info_override, ctx);
        }
    }
}

pub(super) fn collect_hf_settled_fields(
    layout: &DocumentLayout,
    options: &LayoutOptions<'_>,
    meta: &SettledFieldMeta<'_>,
    out: &mut BTreeMap<NodeId, String>,
) {
    let mut visited_parts = BTreeSet::new();
    for page in layout.pages.iter() {
        let sec_idx = page
            .section_index
            .min(meta.section_specs.len().saturating_sub(1));
        let Some(spec) = meta.section_specs.get(sec_idx) else {
            continue;
        };
        let page_info = ParagraphPageInfo {
            page_index: page.page_index,
            display_page_number: page.display_page_number,
            formatted_page_number: page.formatted_page_number.to_string(),
            section_index: page.section_index,
            section_page_count: page.section_page_count,
            page_number_format: spec.pg_num_fmt,
            chapter_prefix: resolve_chapter_prefix(
                spec.pg_num_chap_style,
                spec.pg_num_chap_sep,
                page.page_index,
                &meta.settlement,
                &meta.style_meta.aliases,
            ),
        };
        for hf in page.headers.iter().chain(page.footers.iter()) {
            if !visited_parts.insert(hf.part_id.clone()) {
                continue;
            }
            let Some(parsed) = meta.hf_catalog.parts.get(&hf.part_id) else {
                continue;
            };
            let mut dummy_comments = Vec::new();
            let prewalked = prewalk_story_slice_blocks(
                meta.pkg,
                &hf.part_id,
                &meta.cascade,
                &parsed.flow_blocks,
                (options, &meta.markup_catalog, &mut dummy_comments),
            );
            let mut seq_counters = BTreeMap::new();
            let mut field_runtime = FieldEvalRuntime {
                set_variables: meta.settlement.set_variables.clone(),
                ..Default::default()
            };
            let mut ctx = SettledFieldWalkCtx {
                options,
                meta,
                seq_counters: &mut seq_counters,
                field_runtime: &mut field_runtime,
                out,
            };
            for blk in &prewalked {
                collect_block_settled_fields(
                    blk,
                    spec,
                    page.section_index,
                    Some(&page_info),
                    &mut ctx,
                );
            }
        }
    }
}

pub(super) fn collect_note_settled_fields(
    options: &LayoutOptions<'_>,
    meta: &SettledFieldMeta<'_>,
    out: &mut BTreeMap<NodeId, String>,
) {
    let Some(spec) = meta.section_specs.first() else {
        return;
    };
    let pairs: [(
        Option<&PartId>,
        &BTreeMap<i32, crate::notes::ParsedNoteEntry>,
    ); 2] = [
        (
            meta.note_catalog.footnotes_part.as_ref(),
            &meta.note_catalog.footnotes,
        ),
        (
            meta.note_catalog.endnotes_part.as_ref(),
            &meta.note_catalog.endnotes,
        ),
    ];
    for (part_opt, notes_map) in pairs {
        let Some(part_id) = part_opt else {
            continue;
        };
        let mut seq_counters = BTreeMap::new();
        let mut field_runtime = FieldEvalRuntime {
            set_variables: meta.settlement.set_variables.clone(),
            ..Default::default()
        };
        let mut ctx = SettledFieldWalkCtx {
            options,
            meta,
            seq_counters: &mut seq_counters,
            field_runtime: &mut field_runtime,
            out,
        };
        for note in notes_map.values() {
            let mut dummy_comments = Vec::new();
            let prewalked = prewalk_story_slice_blocks(
                meta.pkg,
                part_id,
                &meta.cascade,
                &note.blocks,
                (options, &meta.markup_catalog, &mut dummy_comments),
            );
            for blk in &prewalked {
                collect_block_settled_fields(blk, spec, 0, None, &mut ctx);
            }
        }
    }
}

pub(super) fn layout_document_internal<'a>(
    pkg: &'a OoxmlPackage,
    measurer: &dyn TextMeasurer,
    proof: Option<&mut ProofEngine>,
    options: &LayoutOptions<'_>,
) -> Result<(DocumentLayout, SettledFieldMeta<'a>), LayoutError> {
    let compat = CompatibilityProfile::from_package(pkg);
    let theme = ThemeCatalog::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    let metadata = PackageMetadata::from_package(pkg);
    let bibliography = read_bibliography_from_package(pkg);
    let (mirror_margins, gutter_at_top) = read_section_settings(pkg);
    let hyphenation = read_hyphenation_settings(pkg);
    let hyphenators = match proof.as_ref() {
        Some(engine) => engine.hyphenators(),
        None => bundled_hyphenator_registry(),
    };
    let markup_catalog = MarkupCatalog::from_package_for_mode(pkg, options.markup_mode);

    let main_part_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part();
    let body = find_body_element(&main_part.root).ok_or_else(|| {
        LayoutError::InvalidDefinition("missing <w:body> element in main document".to_owned())
    })?;

    let (blocks, trailing_sect_pr) = walk_story_blocks_with_package_for_mode(
        pkg,
        &main_part_id,
        body,
        options.markup_mode,
        &options.markup_filter,
    );
    let custom_mark_refs = collect_custom_mark_note_refs(&blocks);
    let sections = group_blocks_into_sections(
        &blocks,
        trailing_sect_pr.as_deref(),
        mirror_margins,
        gutter_at_top,
        &theme,
        options,
    )?;
    let section_specs: Vec<SectionSpec> = sections.iter().map(|s| s.spec.clone()).collect();
    let hf_catalog = build_hf_catalog(pkg, &section_specs, &theme, options)?;
    let note_catalog = NoteCatalog::from_package(pkg, options.markup_mode, &options.markup_filter)?;
    let style_meta = collect_style_catalog_meta(pkg);

    let prewalked = prewalk_paragraphs(
        pkg,
        &main_part_id,
        &cascade,
        &sections,
        options,
        &markup_catalog,
    );
    let toc_regions = collect_story_toc_regions(&prewalked);
    let toa_regions = collect_story_toa_regions(&prewalked);
    let field_deps = scan_document_field_deps(&prewalked, &hf_catalog);
    let package_byte_size = compute_package_byte_size_for_deps(pkg, field_deps);
    let blocked_ref_bookmarks = collect_blocked_ref_bookmarks_for_mode(
        &prewalked,
        options.markup_mode,
        &options.markup_filter,
    );

    let mut hf_cache = HfLayoutCache::default();
    let mut note_marks = ResolvedNoteMarks::default();
    let mut fn_negotiation = FootnoteNegotiationState::default();
    let mut prev_sec_page_counts = BTreeMap::new();
    let mut prev_settlement = FieldSettlementState {
        total_pages: 1,
        blocked_ref_bookmarks,
        ..FieldSettlementState::default()
    };
    let mut final_pages: Vec<Arc<PageLayout>> = Vec::new();
    let mut final_proof_inputs: Vec<(NodeId, Vec<ProofChunkSpec>)> = Vec::new();
    let mut settled_state = prev_settlement.clone();
    let mut prev_hf_sig: Vec<(u64, u64)> = Vec::new();

    let single_pass_exact = !field_deps.has_any_field
        && toc_regions.is_empty()
        && toa_regions.is_empty()
        && hf_catalog.parts.is_empty()
        && note_catalog.footnotes.is_empty()
        && note_catalog.endnotes.is_empty()
        && custom_mark_refs.is_empty();

    for pass_idx in 0..MAX_NOTE_REFLOW_ATTEMPTS {
        let is_pass_two = pass_idx > 0;
        let pass_res = run_layout_pass(
            LayoutPassContext {
                read: FlowReadEnv {
                    pkg,
                    compat: &compat,
                    cascade: &cascade,
                    metadata: &metadata,
                    measurer,
                    options,
                    markup_catalog: &markup_catalog,
                    style_meta: &style_meta,
                    theme: &theme,
                    bibliography: &bibliography,
                    hyphenation,
                    hyphenators,
                    package_byte_size,
                },
                sections: &prewalked,
                section_specs: &section_specs,
                toc_regions: &toc_regions,
                toa_regions: &toa_regions,
                prev_settlement: &prev_settlement,
                prev_sec_page_counts: &prev_sec_page_counts,
                hf_catalog: &hf_catalog,
                hf_cache: &mut hf_cache,
                note_catalog: &note_catalog,
                note_marks: &note_marks,
                fn_negotiation: &fn_negotiation,
                custom_mark_refs: &custom_mark_refs,
                is_pass_two,
            },
            None,
        )?;

        settled_state = pass_res.settlement;
        final_pages = pass_res.pages;
        final_proof_inputs = pass_res.proof_chunks;

        let fields_ok = single_pass_exact
            || (pass_idx > 0 && settlement_converged(&prev_settlement, &settled_state));
        let marks_ok = pass_res.next_note_marks == note_marks;
        let fn_ok = !pass_res.needs_note_reflow;
        let hf_ok = single_pass_exact || (pass_idx > 0 && pass_res.hf_heights_sig == prev_hf_sig);

        if fields_ok && marks_ok && fn_ok && hf_ok {
            break;
        }
        let field_shift = should_reconcile_fn_after_field_shift(
            pass_idx,
            &FieldShiftCheck {
                prev: &prev_settlement,
                curr: &settled_state,
                prev_sec_counts: &prev_sec_page_counts,
                curr_sec_counts: &pass_res.section_page_counts,
                prev_hf_sig: &prev_hf_sig,
                curr_hf_sig: &pass_res.hf_heights_sig,
            },
        );
        prev_settlement = settled_state.clone();
        note_marks = pass_res.next_note_marks;
        fn_negotiation = pass_res.next_fn_negotiation;
        if field_shift {
            fn_negotiation.mark_all_warm_inherited();
        }
        prev_sec_page_counts = pass_res.section_page_counts;
        prev_hf_sig = pass_res.hf_heights_sig;
    }

    if let Some(engine) = proof {
        attach_proofing_results(engine, &final_proof_inputs, &mut final_pages)?;
    }

    let visible_section_count = sections
        .iter()
        .filter(|s| !(s.is_trailing_empty && s.spec.break_type == SectionBreakType::Continuous))
        .count()
        .max(1);
    let doc_layout = DocumentLayout {
        pages: Arc::from(final_pages),
        bookmarks: settled_state.bookmarks.clone(),
        section_count: visible_section_count,
        style_cache_token: cascade.cache_token(),
        compat_mode_class: compat.mode_class(),
        toc_entries: Arc::from(settled_state.toc_entries.clone()),
        caption_entries: Arc::from(settled_state.caption_entries.clone()),
        index_entries: Arc::from(settled_state.index_entries.clone()),
        cited_tags: Arc::from(settled_state.cited_tags.clone()),
        markup_mode: options.markup_mode,
        markup_filter: options.markup_filter.clone(),
        view_mode: options.view_mode,
        viewport_width_pt: effective_viewport_width_pt(options),
        paragraph_composer: options
            .paragraph_composer
            .unwrap_or_else(|| compat.paragraph_composer()),
        page_background: crate::section::parse_page_background(pkg),
        mail_merge_skipped: settled_state.mail_merge_skipped,
        query_index: crate::model::LayoutQueryIndex::default(),
    };
    let meta = SettledFieldMeta {
        pkg,
        cascade,
        metadata,
        bibliography,
        style_meta,
        markup_catalog,
        section_specs,
        prewalked,
        hf_catalog,
        note_catalog,
        settlement: settled_state,
        package_byte_size,
    };
    Ok((doc_layout, meta))
}

pub(crate) fn find_body_element(root: &OoxmlElement) -> Option<&OoxmlElement> {
    if root.kind == NodeKind::Body {
        return Some(root);
    }
    for child in &root.children {
        if let OoxmlNode::Element(el) = child
            && el.kind == NodeKind::Body
        {
            return Some(el);
        }
    }
    None
}

pub(crate) fn prewalk_story_slice_blocks(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    cascade: &StyleCascade,
    blocks: &[StoryBlock],
    markup_ctx: (&LayoutOptions<'_>, &MarkupCatalog, &mut Vec<String>),
) -> Vec<PrewalkedBlock> {
    let (options, markup_catalog, open_comments) = markup_ctx;
    let mode = options.markup_mode;
    let mut blks = Vec::with_capacity(blocks.len());
    for blk in blocks {
        match blk {
            StoryBlock::Paragraph(sp) => {
                let effective_p_pr = effective_p_pr_for_mode(sp.p_pr.as_deref(), mode);
                let style_id = effective_p_pr
                    .and_then(|p| find_wml_child(p, "pStyle"))
                    .and_then(|s| wml_attr(s, "val"));
                let para_style = cascade.resolve_paragraph_for_markup_mode(
                    style_id,
                    sp.p_pr.as_deref(),
                    None,
                    mode,
                );
                let enclosing_block_rev = sp
                    .enclosing_block_rev
                    .as_ref()
                    .map(|(k, a)| (*k, a.as_deref()));
                let walked = walk_paragraph_inlines_for_story(
                    pkg,
                    cascade,
                    &para_style,
                    sp,
                    MarkupWalkOptions {
                        mode,
                        filter: &options.markup_filter,
                        catalog: Some(markup_catalog),
                        enclosing_block_rev,
                        block_allow_del_text: sp.block_allow_del_text,
                    },
                    open_comments,
                );
                let outline_level = extract_outline_level(effective_p_pr);
                blks.push(PrewalkedBlock::Paragraph(Arc::new(PrewalkedParagraph {
                    story: sp.clone(),
                    para_style,
                    walked,
                    outline_level,
                })));
            }
            StoryBlock::Table(tbl) => blks.push(PrewalkedBlock::Table(tbl.clone())),
            StoryBlock::SubDocument {
                node_id,
                rel_id,
                target_path,
            } => {
                let resolved_target = if target_path.is_empty() {
                    resolve_subdoc_target_from_pkg(pkg, part_id, rel_id)
                } else {
                    target_path.clone()
                };
                blks.push(PrewalkedBlock::SubDocument(Arc::new(
                    PrewalkedSubDocument {
                        part_id: part_id.clone(),
                        node_id: *node_id,
                        rel_id: rel_id.clone(),
                        target_path: resolved_target,
                        locked: options.locked_subdoc_rel_ids.contains(rel_id.as_str()),
                    },
                )));
            }
        }
    }
    blks
}

pub(crate) fn resolve_subdoc_target_from_pkg(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    rel_id: &str,
) -> String {
    pkg.relationships()
        .find_by_id(Some(part_id), rel_id)
        .filter(|rel| {
            rel.rel_type == rocx_store::REL_TYPE_SUBDOCUMENT
                && rel.target_mode == rocx_store::TargetMode::External
        })
        .map_or_else(String::new, |rel| rel.raw_target.clone())
}

pub(crate) fn collect_style_catalog_meta(pkg: &OoxmlPackage) -> StyleCatalogMeta {
    let mut aliases = BTreeMap::new();
    let mut outline_levels = BTreeMap::new();
    let styles_part = pkg
        .parts()
        .iter()
        .find(|(id, _)| id.as_str() == "word/styles.xml" || id.as_str().ends_with("/styles.xml"))
        .map(|(_, p)| p);
    let Some(part) = styles_part else {
        return StyleCatalogMeta {
            aliases,
            outline_levels,
        };
    };
    for child in &part.root.children {
        let OoxmlNode::Element(style) = child else {
            continue;
        };
        if style.namespace != XmlNamespace::Wml || style.local_name.as_ref() != "style" {
            continue;
        }
        let Some(style_id) = wml_attr(style, "styleId") else {
            continue;
        };
        aliases.insert(style_id.to_ascii_lowercase(), style_id.to_owned());
        if let Some(name_el) = find_wml_child(style, "name")
            && let Some(name_val) = wml_attr(name_el, "val")
        {
            aliases.insert(name_val.to_ascii_lowercase(), style_id.to_owned());
        }
        if let Some(p_pr) = find_wml_child(style, "pPr")
            && let Some(ol_el) = find_wml_child(p_pr, "outlineLvl")
            && let Some(lvl) = wml_attr(ol_el, "val").and_then(|v| v.parse::<u8>().ok())
            && lvl < 9
        {
            outline_levels.insert(style_id.to_ascii_lowercase(), lvl + 1);
        }
    }
    StyleCatalogMeta {
        aliases,
        outline_levels,
    }
}

pub(super) fn prewalk_paragraphs(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    cascade: &StyleCascade,
    sections: &[SectionStorySlice<'_>],
    options: &LayoutOptions<'_>,
    markup_catalog: &MarkupCatalog,
) -> Vec<PrewalkedSection> {
    let mut out = Vec::with_capacity(sections.len());
    let mut open_comments = Vec::new();
    for (sec_idx, slice) in sections.iter().enumerate() {
        let blks = prewalk_story_slice_blocks(
            pkg,
            part_id,
            cascade,
            slice.blocks,
            (options, markup_catalog, &mut open_comments),
        );
        out.push(PrewalkedSection {
            section_index: sec_idx,
            spec: slice.spec.clone(),
            is_trailing_empty: slice.is_trailing_empty,
            blocks: blks,
        });
    }
    out
}

pub(crate) fn extract_outline_level(p_pr: Option<&OoxmlElement>) -> Option<u8> {
    let ol = find_wml_child(p_pr?, "outlineLvl")?;
    let val = wml_attr(ol, "val")?.parse::<u8>().ok()?;
    if val < 9 { Some(val + 1) } else { None }
}

pub(crate) fn collect_story_toc_regions(sections: &[PrewalkedSection]) -> Vec<(usize, TocRegion)> {
    let mut token_slices: Vec<&[InlineToken]> = Vec::new();
    let mut map_indices: Vec<(usize, usize)> = Vec::new();
    for sec in sections {
        for (b_idx, blk) in sec.blocks.iter().enumerate() {
            if let PrewalkedBlock::Paragraph(p) = blk {
                token_slices.push(&p.walked.tokens);
                map_indices.push((sec.section_index, b_idx));
            }
        }
    }
    let raw = detect_toc_regions(&token_slices);
    let mut per_section = Vec::new();
    for reg in raw {
        if let Some(&(sec_idx, start_p)) = map_indices.get(reg.start_para_idx)
            && let Some(&(end_sec, end_p)) = map_indices.get(reg.end_para_idx)
            && sec_idx == end_sec
        {
            per_section.push((
                sec_idx,
                TocRegion {
                    start_para_idx: start_p,
                    end_para_idx: end_p,
                    spec: reg.spec,
                },
            ));
        }
    }
    per_section
}

pub(crate) fn collect_story_toa_regions(sections: &[PrewalkedSection]) -> Vec<(usize, ToaRegion)> {
    let mut token_slices: Vec<&[InlineToken]> = Vec::new();
    let mut map_indices: Vec<(usize, usize)> = Vec::new();
    for sec in sections {
        for (b_idx, blk) in sec.blocks.iter().enumerate() {
            if let PrewalkedBlock::Paragraph(p) = blk {
                token_slices.push(&p.walked.tokens);
                map_indices.push((sec.section_index, b_idx));
            }
        }
    }
    let raw = detect_toa_regions(&token_slices);
    let mut per_section = Vec::new();
    for reg in raw {
        if let Some(&(sec_idx, start_p)) = map_indices.get(reg.start_para_idx)
            && let Some(&(end_sec, end_p)) = map_indices.get(reg.end_para_idx)
            && sec_idx == end_sec
        {
            per_section.push((
                sec_idx,
                ToaRegion {
                    start_para_idx: start_p,
                    end_para_idx: end_p,
                    spec: reg.spec,
                },
            ));
        }
    }
    per_section
}
