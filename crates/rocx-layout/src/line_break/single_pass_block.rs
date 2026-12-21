use super::{
    ActiveColumnPage, Arc, BTreeMap, BuildParagraphInput, BuildPassBlockState, BuiltParagraphLines,
    CachedTocStyleOverride, CharGridSpec, CompatibilityProfile, FieldEvalCtx, FieldEvalRuntime,
    FieldSettlementState, FrameAnchorEntry, HfFloatingTableEntry, HfFramePageGeom, LayoutError,
    LayoutPassContext, LayoutPassResult, NodeId, NumberingResolver, PaginationCursor,
    ParagraphPageInfo, PendingSectionItem, PositionedRunKind, PreparedTable, PrewalkedBlock,
    PrewalkedParagraph, PrewalkedSection, ProofChunkSpec, ResolvedInlinePiece, ResolvedListItem,
    ResolvedParagraphStyle, ResolvedTabStop, SectionSpec, StoryParagraph, SynthTocRowArgs,
    TabStopAlignment, TabStopLeader, TablePassServices, ToaRegion, TocRegion, VerticalLayoutMode,
    WalkedParagraph, build_paragraph_lines, build_synthesized_toa_paragraphs,
    build_synthesized_toc_paragraphs, drop_cap_ref_body_line_h, format_number_or_picture,
    has_right_tab_stop, paginate_and_settle, paginate_frame_pr_group, paginate_table_across_pages,
    prepare_table_for_pass, resolve_paragraph_tokens_with_citation_positions,
};

pub(super) fn place_hf_floating_table(
    table: &PreparedTable,
    geom: HfFramePageGeom,
    col_width: f64,
    flow_cursor_y: f64,
    fixed_spacing: bool,
    compat: &CompatibilityProfile,
    settlement: &mut FieldSettlementState,
) -> Result<Vec<HfFloatingTableEntry>, LayoutError> {
    if !table.is_floating() {
        return Ok(Vec::new());
    }
    let mut spec = SectionSpec::single_col_for_fragment(col_width);
    spec.width_pt = geom.page_width_pt;
    spec.height_pt = geom.page_height_pt;
    spec.margin_left_pt = geom.eff_left_pt;
    spec.margin_right_pt = geom.eff_right_pt;
    spec.margin_top_pt = geom.margin_top_pt;
    spec.margin_bottom_pt = geom.margin_bottom_pt;
    let mut ap = ActiveColumnPage::new_virtual(spec.clone());
    ap.display_page_number = geom.display_page_number;
    ap.cursor_y = flow_cursor_y;
    let mut tbl_pages = vec![ap];
    let mut tbl_sec_page = 0usize;
    let mut tbl_page_num = geom.display_page_number;
    paginate_table_across_pages(
        &mut tbl_pages,
        PaginationCursor {
            sec_spec: &spec,
            sec_idx: 0,
            sec_page_idx: &mut tbl_sec_page,
            page_num_counter: &mut tbl_page_num,
            fixed_spacing,
            collect_tc: false,
            oracle: None,
            virtual_unbounded: true,
        },
        table,
        compat,
        settlement,
    )?;
    let v_anchor_is_text = table.is_float_vert_anchor_text();
    let mut out = Vec::new();
    for page in tbl_pages {
        for block in page.col_blocks.into_iter().flatten() {
            out.push(HfFloatingTableEntry {
                block,
                v_anchor_is_text,
            });
        }
    }
    Ok(out)
}

pub(super) fn hf_frame_group_end(items: &[PendingSectionItem], start: usize) -> Option<usize> {
    let PendingSectionItem::Paragraph { para: first_p, .. } = &items[start] else {
        return None;
    };
    if first_p.para_style.drop_cap.is_some() {
        return None;
    }
    let fp = first_p.para_style.frame_pr()?;
    let mut end = start + 1;
    while end < items.len() {
        if let PendingSectionItem::Paragraph { para: np, .. } = &items[end]
            && np.para_style.drop_cap.is_none()
            && !np.para_style.page_break_before()
            && np.para_style.frame_pr() == Some(fp)
        {
            end += 1;
        } else {
            break;
        }
    }
    Some(end)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn place_hf_frame_group(
    group: &[PendingSectionItem],
    geom: HfFramePageGeom,
    col_width: f64,
    flow_cursor_y: f64,
    fixed_spacing: bool,
    compat: &CompatibilityProfile,
    settlement: &mut FieldSettlementState,
    out: &mut Vec<FrameAnchorEntry>,
) -> Result<(), LayoutError> {
    let PendingSectionItem::Paragraph { para: first_p, .. } = &group[0] else {
        return Ok(());
    };
    let Some(fp) = first_p.para_style.frame_pr() else {
        return Ok(());
    };
    let mut spec = SectionSpec::single_col_for_fragment(col_width);
    spec.width_pt = geom.page_width_pt;
    spec.height_pt = geom.page_height_pt;
    spec.margin_left_pt = geom.eff_left_pt;
    spec.margin_right_pt = geom.eff_right_pt;
    spec.margin_top_pt = geom.margin_top_pt;
    spec.margin_bottom_pt = geom.margin_bottom_pt;
    let mut ap = ActiveColumnPage::new_virtual(spec.clone());
    ap.display_page_number = geom.display_page_number;
    ap.cursor_y = flow_cursor_y;
    let mut frame_pages = vec![ap];
    let mut frame_sec_page = 0usize;
    let mut frame_page_num = geom.display_page_number;
    paginate_frame_pr_group(
        &mut frame_pages,
        PaginationCursor {
            sec_spec: &spec,
            sec_idx: 0,
            sec_page_idx: &mut frame_sec_page,
            page_num_counter: &mut frame_page_num,
            fixed_spacing,
            collect_tc: false,
            oracle: None,
            virtual_unbounded: true,
        },
        group,
        fp,
        compat,
        settlement,
    )?;
    for page in frame_pages {
        for placement in page.floating_anchors {
            out.push(FrameAnchorEntry {
                v_anchor: fp.v_anchor,
                placement,
            });
        }
    }
    Ok(())
}

pub(super) fn build_single_pass_block(
    pass: &LayoutPassContext<'_>,
    sec: &PrewalkedSection,
    sec_col_width: f64,
    blk: &PrewalkedBlock,
    next_blk: Option<&PrewalkedBlock>,
    state: &mut BuildPassBlockState<'_>,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<(), LayoutError> {
    if let Some(h) = hooks.as_deref_mut()
        && !matches!(
            state.built_items.last(),
            Some(PendingSectionItem::Paragraph { para: prev_p, .. })
                if prev_p.para_style.has_spec_vanish_mark()
        )
        && let Some(reused) = h.try_reuse_built_item(crate::incremental::BuiltItemQueryArgs {
            section_index: sec.section_index,
            col_width: sec_col_width,
            grid_pitch_pt: sec.spec.grid_pitch_pt,
            blk,
            numbering: state.numbering,
            seq_counters: state.seq_counters,
            field_runtime: state.field_runtime,
            pass,
        })
    {
        if let Some(num_snap) = reused.post_numbering {
            state.numbering.restore(num_snap);
        }
        if let Some(seq_map) = reused.post_seq_counters {
            *state.seq_counters = seq_map;
        }
        if let Some(rt) = reused.post_field_runtime {
            *state.field_runtime = rt;
        }
        state.proof_chunks.extend(reused.proof_chunks);
        state.built_items.push(reused.item);
        return Ok(());
    }

    let pre_num_snap = hooks.as_ref().map(|_| state.numbering.snapshot());
    let pre_seq_snap = hooks.as_ref().map(|_| state.seq_counters.clone());
    let pre_rt_snap = hooks.as_ref().map(|_| state.field_runtime.clone());
    let chunks_start = state.proof_chunks.len();

    let built_item = match blk {
        PrewalkedBlock::Paragraph(pre) => {
            let marker = advance_paragraph_marker(&pre.para_style, state.numbering);
            let page_info = default_page_info(
                pass.prev_settlement,
                pre.story.element.id,
                &sec.spec,
                sec.section_index,
            );
            let mut extra_tc = Vec::new();
            let mut extra_xe = Vec::new();
            let mut extra_seq = Vec::new();
            let mut extra_citations = Vec::new();
            let mut eval_ctx = FieldEvalCtx {
                metadata: pass.read.metadata,
                settlement: pass.prev_settlement,
                page_info: &page_info,
                current_paragraph_id: Some(pre.story.element.id),
                document_filename: pass.read.options.document_filename,
                reference_datetime: pass.read.options.reference_datetime,
                field_overrides: &pass.read.options.field_overrides,
                style_aliases: &pass.read.style_meta.aliases,
                is_pass_two: pass.is_pass_two,
                seq_counters: state.seq_counters,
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
                runtime: state.field_runtime,
            };
            let (pieces, citation_positions) =
                resolve_paragraph_tokens_with_citation_positions(&pre.walked, &mut eval_ctx);
            let extra_ta = std::mem::take(&mut state.field_runtime.extra_ta_entries);
            let self_stat_words = std::mem::take(&mut state.field_runtime.self_stat_words);
            let self_stat_chars = std::mem::take(&mut state.field_runtime.self_stat_chars);
            let drop_cap_body_line_h_pt = drop_cap_ref_body_line_h(
                &pre.para_style,
                next_blk,
                pass.read.measurer,
                sec.spec.grid_pitch_pt,
            );
            let eff_v_mode = if pre.para_style.has_explicit_text_direction() {
                pre.para_style.text_direction().to_layout_mode()
            } else {
                sec.spec.text_direction.to_layout_mode()
            };
            let para_col_width = if eff_v_mode.is_vertical_flow() {
                sec.spec.content_height_pt()
            } else {
                pre.para_style
                    .frame_pr()
                    .and_then(|fp| fp.width_pt)
                    .map_or(sec_col_width, |w| w.clamp(18.0, 2000.0))
            };
            let first_line_start_override = match state.built_items.last() {
                Some(PendingSectionItem::Paragraph { para: prev_p, .. })
                    if prev_p.para_style.has_spec_vanish_mark()
                        && !prev_p.vertical_mode.is_vertical_flow()
                        && !eff_v_mode.is_vertical_flow()
                        && pre.para_style.drop_cap.is_none() =>
                {
                    prev_p.lines.last().and_then(|l| {
                        (!l.ended_by_manual_break
                            && !l.ended_by_page_break
                            && l.rect.x1 + 2.0 < para_col_width)
                            .then_some(l.rect.x1)
                    })
                }
                _ => None,
            };
            let built = Arc::new(build_paragraph_lines(BuildParagraphInput {
                pre,
                pieces: &pieces,
                marker: marker.as_ref(),
                tc_entries: extra_tc,
                xe_entries: extra_xe,
                seq_entries: extra_seq,
                ta_entries: extra_ta,
                self_stat_words,
                self_stat_chars,
                citation_positions,
                col_width: para_col_width,
                cascade: pass.read.cascade,
                compat: pass.read.compat,
                measurer: pass.read.measurer,
                style_meta: pass.read.style_meta,
                in_table_cell: false,
                grid_pitch_pt: sec.spec.grid_pitch_pt,
                char_grid: sec.spec.char_grid_spec(),
                note_marks: Some(pass.note_marks),
                active_note_id: None,
                read_env: Some(pass.read),
                textbox_depth: 0,
                drop_cap_body_line_h_pt,
                page_info: Some(&page_info),
                settlement: pass.prev_settlement,
                is_pass_two: pass.is_pass_two,
                no_wrap: false,
                vertical_mode: eff_v_mode,
                first_line_start_override,
                anchor_rel_bounds: Some(sec.spec.page_and_margin_rects()),
            })?);
            state
                .proof_chunks
                .push((pre.story.element.id, built.proof_chunks.clone()));
            state
                .proof_chunks
                .extend(built.tbx_proof_chunks.iter().cloned());
            Some(PendingSectionItem::Paragraph {
                section_index: sec.section_index,
                para: built,
            })
        }
        PrewalkedBlock::Table(story_tbl) => {
            let mut services = TablePassServices {
                pkg: pass.read.pkg,
                compat: pass.read.compat,
                cascade: pass.read.cascade,
                metadata: pass.read.metadata,
                measurer: pass.read.measurer,
                options: pass.read.options,
                markup_catalog: pass.read.markup_catalog,
                style_meta: pass.read.style_meta,
                theme: pass.read.theme,
                bibliography: pass.read.bibliography,
                hyphenation: pass.read.hyphenation,
                hyphenators: pass.read.hyphenators,
                package_byte_size: pass.read.package_byte_size,
                prev_settlement: pass.prev_settlement,
                note_marks: Some(pass.note_marks),
                active_note_id: None,
                is_pass_two: pass.is_pass_two,
                section_index: sec.section_index,
                section_spec: &sec.spec,
                numbering: state.numbering,
                seq_counters: state.seq_counters,
                field_runtime: state.field_runtime,
                proof_chunks: state.proof_chunks,
            };
            prepare_table_for_pass(story_tbl, sec_col_width, 0, &mut services)?.map(|prepared| {
                PendingSectionItem::Table {
                    section_index: sec.section_index,
                    table: Arc::new(prepared),
                }
            })
        }
        PrewalkedBlock::SubDocument(subdoc) => Some(PendingSectionItem::SubDocument {
            section_index: sec.section_index,
            subdoc: Arc::clone(subdoc),
        }),
    };

    if let Some(item) = built_item {
        if let (Some(h), Some(p_num), Some(p_seq), Some(p_rt)) =
            (hooks, pre_num_snap, pre_seq_snap, pre_rt_snap)
        {
            h.record_built_item(crate::incremental::BuiltItemRecordArgs {
                section_index: sec.section_index,
                col_width: sec_col_width,
                grid_pitch_pt: sec.spec.grid_pitch_pt,
                block: blk,
                pre_numbering: p_num,
                pre_seq: p_seq,
                pre_field_runtime: p_rt,
                item: &item,
                added_proof_chunks: &state.proof_chunks[chunks_start..],
                post_numbering: state.numbering,
                post_seq: state.seq_counters,
                post_field_runtime: state.field_runtime,
                pass,
            });
        }
        state.built_items.push(item);
    }
    Ok(())
}

pub(crate) fn run_layout_pass(
    mut pass: LayoutPassContext<'_>,
    mut hooks: Option<&mut crate::incremental::IncrementalRunHooks<'_>>,
) -> Result<LayoutPassResult, LayoutError> {
    let mut numbering =
        NumberingResolver::from_package(pass.read.pkg, pass.read.compat, pass.read.cascade);
    let mut seq_counters: BTreeMap<String, u32> = BTreeMap::new();
    let mut field_runtime = FieldEvalRuntime::default();
    let mut built_items: Vec<PendingSectionItem> = Vec::new();
    let mut proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)> = Vec::new();

    for sec in pass.sections {
        let sec_col_width = sec.spec.columns.first().map_or(468.0, |c| c.width_pt);
        let sec_tocs: Vec<&TocRegion> = pass
            .toc_regions
            .iter()
            .filter(|(s, _)| *s == sec.section_index)
            .map(|(_, r)| r)
            .collect();
        let sec_toas: Vec<&ToaRegion> = pass
            .toa_regions
            .iter()
            .filter(|(s, _)| *s == sec.section_index)
            .map(|(_, r)| r)
            .collect();

        let mut b_idx = 0usize;
        while b_idx < sec.blocks.len() {
            if let Some(toc_reg) = sec_tocs.iter().find(|r| r.start_para_idx == b_idx) {
                let region_end = toc_reg.end_para_idx.min(sec.blocks.len().saturating_sub(1));
                let mut preserve_cached = false;
                if let Some(PrewalkedBlock::Paragraph(anchor_para)) = sec.blocks.get(b_idx)
                    && pass.is_pass_two
                {
                    let cached_styles = collect_cached_toc_style_overrides(
                        &sec.blocks[toc_reg.start_para_idx..=region_end],
                    );
                    let synths = build_synthesized_toc_paragraphs(
                        anchor_para,
                        &cached_styles,
                        &toc_reg.spec,
                        sec_col_width,
                        sec.spec.grid_pitch_pt,
                        &pass,
                    )?;
                    if synths.is_empty()
                        && field_region_has_cached_text(
                            &sec.blocks[toc_reg.start_para_idx..=region_end],
                        )
                    {
                        preserve_cached = true;
                    } else {
                        for s in synths {
                            let s_arc = Arc::new(s);
                            if let Some(h) = hooks.as_deref_mut() {
                                h.record_toc_synth_item(crate::incremental::TocSynthRecordArgs {
                                    section_index: sec.section_index,
                                    col_width: sec_col_width,
                                    grid_pitch_pt: sec.spec.grid_pitch_pt,
                                    anchor_para,
                                    cached_styles: &cached_styles,
                                    toc_spec: &toc_reg.spec,
                                    pass: &pass,
                                    built: &s_arc,
                                });
                            }
                            built_items.push(PendingSectionItem::Paragraph {
                                section_index: sec.section_index,
                                para: s_arc,
                            });
                        }
                    }
                }
                if !preserve_cached {
                    b_idx = toc_reg.end_para_idx + 1;
                    continue;
                }
            }
            if let Some(toa_reg) = sec_toas.iter().find(|r| r.start_para_idx == b_idx) {
                let region_end = toa_reg.end_para_idx.min(sec.blocks.len().saturating_sub(1));
                let mut preserve_cached = false;
                if let Some(PrewalkedBlock::Paragraph(anchor_para)) = sec.blocks.get(b_idx)
                    && pass.is_pass_two
                {
                    let cached_styles = collect_cached_toc_style_overrides(
                        &sec.blocks[toa_reg.start_para_idx..=region_end],
                    );
                    let synths = build_synthesized_toa_paragraphs(
                        anchor_para,
                        &cached_styles,
                        &toa_reg.spec,
                        sec_col_width,
                        sec.spec.grid_pitch_pt,
                        &pass,
                    )?;
                    if synths.is_empty()
                        && field_region_has_cached_text(
                            &sec.blocks[toa_reg.start_para_idx..=region_end],
                        )
                    {
                        preserve_cached = true;
                    } else {
                        for s in synths {
                            let s_arc = Arc::new(s);
                            if let Some(h) = hooks.as_deref_mut() {
                                h.record_toa_synth_item(crate::incremental::ToaSynthRecordArgs {
                                    section_index: sec.section_index,
                                    col_width: sec_col_width,
                                    grid_pitch_pt: sec.spec.grid_pitch_pt,
                                    anchor_para,
                                    cached_styles: &cached_styles,
                                    toa_spec: &toa_reg.spec,
                                    pass: &pass,
                                    built: &s_arc,
                                });
                            }
                            built_items.push(PendingSectionItem::Paragraph {
                                section_index: sec.section_index,
                                para: s_arc,
                            });
                        }
                    }
                }
                if !preserve_cached {
                    b_idx = toa_reg.end_para_idx + 1;
                    continue;
                }
            }

            if let Some(blk) = sec.blocks.get(b_idx) {
                let mut state = BuildPassBlockState {
                    numbering: &mut numbering,
                    seq_counters: &mut seq_counters,
                    field_runtime: &mut field_runtime,
                    built_items: &mut built_items,
                    proof_chunks: &mut proof_chunks,
                };
                build_single_pass_block(
                    &pass,
                    sec,
                    sec_col_width,
                    blk,
                    sec.blocks.get(b_idx + 1),
                    &mut state,
                    hooks.as_deref_mut(),
                )?;
            }
            b_idx += 1;
        }
    }

    paginate_and_settle(
        &mut pass,
        built_items,
        seq_counters,
        field_runtime,
        proof_chunks,
        hooks,
    )
}

pub(crate) fn default_page_info(
    prev_settlement: &FieldSettlementState,
    para_id: NodeId,
    spec: &SectionSpec,
    section_index: usize,
) -> ParagraphPageInfo {
    prev_settlement
        .paragraph_pages
        .get(&para_id)
        .cloned()
        .unwrap_or_else(|| ParagraphPageInfo {
            page_index: 0,
            display_page_number: spec.pg_num_start.unwrap_or(1),
            formatted_page_number: format_number_or_picture(
                spec.pg_num_start.unwrap_or(1),
                spec.pg_num_fmt,
                None,
            ),
            section_index,
            section_page_count: 1,
            page_number_format: spec.pg_num_fmt,
            chapter_prefix: None,
        })
}

pub(crate) fn advance_paragraph_marker(
    para_style: &ResolvedParagraphStyle,
    numbering: &mut NumberingResolver,
) -> Option<ResolvedListItem> {
    let num_id = para_style.num_id.as_deref()?;
    let ilvl = para_style.ilvl.unwrap_or(0);
    numbering.advance_with_inherited(num_id, ilvl, &para_style.default_run_style)
}

pub(super) fn collect_cached_toc_style_overrides(
    region_blocks: &[PrewalkedBlock],
) -> BTreeMap<String, CachedTocStyleOverride> {
    let mut out: BTreeMap<String, CachedTocStyleOverride> = BTreeMap::new();
    for blk in region_blocks {
        if let PrewalkedBlock::Paragraph(p) = blk
            && let Some(ref sid) = p.para_style.style_id
        {
            let key = sid.to_ascii_lowercase();
            let tabs =
                (!p.para_style.tab_stops.is_empty()).then(|| Arc::clone(&p.para_style.tab_stops));
            out.entry(key)
                .and_modify(|existing| {
                    if existing.tab_stops.is_none() && tabs.is_some() {
                        existing.tab_stops = tabs.clone();
                    }
                })
                .or_insert_with(|| CachedTocStyleOverride {
                    tab_stops: tabs,
                    default_run_style: p.para_style.mark_run_style().clone(),
                });
        }
    }
    out
}

/// Strips a case-insensitive caption label, optional chapter/sequence number, and separator
/// prefix from `text` when synthesizing or updating Table of Figures (`\a`) entries.
#[must_use]
pub fn strip_caption_label_and_number(text: &str, label: &str) -> String {
    let trimmed = text.trim();
    let label_trimmed = label.trim();
    if label_trimmed.is_empty() || trimmed.len() < label_trimmed.len() {
        return trimmed.to_owned();
    }
    let Some(prefix) = trimmed.get(..label_trimmed.len()) else {
        return trimmed.to_owned();
    };
    if !prefix.eq_ignore_ascii_case(label_trimmed) {
        return trimmed.to_owned();
    }
    let mut rest = trimmed[label_trimmed.len()..].trim_start();
    let bytes = rest.as_bytes();
    let mut idx = 0usize;
    let mut saw_digit = false;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b.is_ascii_digit() {
            saw_digit = true;
            idx += 1;
        } else if saw_digit
            && matches!(b, b'-' | b'.')
            && bytes.get(idx + 1).is_some_and(u8::is_ascii_digit)
        {
            idx += 1;
        } else {
            break;
        }
    }
    if saw_digit {
        rest = &rest[idx..];
        rest = rest
            .trim_start()
            .trim_start_matches([':', '.', '-', '–', '—'])
            .trim_start();
    }
    if rest.is_empty() {
        trimmed.to_owned()
    } else {
        rest.to_owned()
    }
}

pub(super) fn build_synthesized_toc_row(
    args: SynthTocRowArgs<'_>,
) -> Result<BuiltParagraphLines, LayoutError> {
    let style_lookup = args
        .pass
        .read
        .style_meta
        .aliases
        .get(&args.style_id.to_ascii_lowercase())
        .map(String::as_str);
    let mut p_style = args
        .pass
        .read
        .cascade
        .resolve_paragraph(style_lookup, None, None);

    if let Some(cached) = args.cached_styles.get(&args.style_id.to_ascii_lowercase()) {
        if let Some(ref cached_stops) = cached.tab_stops {
            p_style.tab_stops = Arc::clone(cached_stops);
        }
        p_style.default_run_style = cached.default_run_style.clone();
    }

    let max_right = (args.col_width - p_style.indent_right_pt).max(72.0);
    let mut stops = p_style.tab_stops.to_vec();
    for stop in &mut stops {
        if stop.alignment == TabStopAlignment::Right {
            stop.position_pt = stop.position_pt.min(max_right);
        }
    }
    if !args.omit_pg && !has_right_tab_stop(&stops) {
        stops.push(ResolvedTabStop {
            position_pt: max_right,
            alignment: TabStopAlignment::Right,
            leader: TabStopLeader::Dot,
        });
    }
    let number_prefix = args.number_prefix.filter(|s| !s.is_empty());
    if number_prefix.is_some() {
        let has_leading_left = stops.iter().any(|s| {
            matches!(s.alignment, TabStopAlignment::Left | TabStopAlignment::Num)
                && s.position_pt < max_right - 1.0
        });
        if !has_leading_left {
            let pos = if p_style.indent_hanging_pt > 0.0 {
                p_style.indent_left_pt
            } else {
                (p_style.indent_left_pt + 24.0)
                    .min((max_right - 24.0).max(p_style.indent_left_pt + 6.0))
            };
            stops.push(ResolvedTabStop {
                position_pt: pos,
                alignment: TabStopAlignment::Left,
                leader: TabStopLeader::None,
            });
        }
    } else if !args.omit_pg {
        stops.retain(|s| {
            matches!(
                s.alignment,
                TabStopAlignment::Right | TabStopAlignment::Bar | TabStopAlignment::Clear
            )
        });
    }
    stops.sort_by(|a, b| a.position_pt.total_cmp(&b.position_pt));
    p_style.tab_stops = Arc::from(stops);

    let link = if args.hyperlinked {
        args.bookmark.map(|bm| Arc::from(format!("#{bm}")))
    } else {
        None
    };
    let mut pieces = Vec::with_capacity(5);
    if let Some(num) = number_prefix {
        pieces.push(ResolvedInlinePiece::Text {
            node_id: args.anchor.story.element.id,
            text: num.to_owned(),
            utf16_start: 0,
            utf16_len: 0,
            style: p_style.default_run_style.clone(),
            hyperlink: link.clone(),
            kind: PositionedRunKind::FieldResult,
            no_proof: true,
            revision_decoration: None,
        });
        pieces.push(ResolvedInlinePiece::Tab {
            node_id: args.anchor.story.element.id,
            utf16_start: 0,
            utf16_len: 0,
            style: p_style.default_run_style.clone(),
            hyperlink: link.clone(),
            positional: None,
            revision_decoration: None,
        });
    }
    pieces.push(ResolvedInlinePiece::Text {
        node_id: args.anchor.story.element.id,
        text: args.title,
        utf16_start: 0,
        utf16_len: 0,
        style: p_style.default_run_style.clone(),
        hyperlink: link.clone(),
        kind: PositionedRunKind::FieldResult,
        no_proof: true,
        revision_decoration: None,
    });
    if !args.omit_pg {
        match args.entry_separator {
            None | Some("\t") => {
                pieces.push(ResolvedInlinePiece::Tab {
                    node_id: args.anchor.story.element.id,
                    utf16_start: 0,
                    utf16_len: 0,
                    style: p_style.default_run_style.clone(),
                    hyperlink: link.clone(),
                    positional: None,
                    revision_decoration: None,
                });
            }
            Some("") => {}
            Some(sep) => {
                pieces.push(ResolvedInlinePiece::Text {
                    node_id: args.anchor.story.element.id,
                    text: sep.to_owned(),
                    utf16_start: 0,
                    utf16_len: 0,
                    style: p_style.default_run_style.clone(),
                    hyperlink: link.clone(),
                    kind: PositionedRunKind::FieldResult,
                    no_proof: true,
                    revision_decoration: None,
                });
            }
        }
        let mut pg_style = p_style.default_run_style.clone();
        if args.page_bold {
            pg_style.set_bold(true);
        }
        if args.page_italic {
            pg_style.set_italic(true);
        }
        pieces.push(ResolvedInlinePiece::Text {
            node_id: args.anchor.story.element.id,
            text: args.page_number.to_owned(),
            utf16_start: 0,
            utf16_len: 0,
            style: pg_style,
            hyperlink: link,
            kind: PositionedRunKind::FieldResult,
            no_proof: true,
            revision_decoration: None,
        });
    }

    let synth_pre = PrewalkedParagraph {
        story: StoryParagraph {
            part_id: args.anchor.story.part_id.clone(),
            element: Arc::clone(&args.anchor.story.element),
            p_pr: None,
            sect_pr: None,
            enclosing_sdts: Vec::new(),
            enclosing_block_rev: None,
            block_allow_del_text: false,
            leading_block_bookmarks: Vec::new(),
            trailing_block_bookmark_ends: Vec::new(),
            mce_scope: args.anchor.story.mce_scope.clone(),
        },
        para_style: p_style,
        walked: WalkedParagraph::default(),
        outline_level: None,
    };
    let mut built = build_paragraph_lines(BuildParagraphInput {
        pre: &synth_pre,
        pieces: &pieces,
        marker: None,
        tc_entries: Vec::new(),
        xe_entries: Vec::new(),
        seq_entries: Vec::new(),
        ta_entries: Vec::new(),
        self_stat_words: 0,
        self_stat_chars: 0,
        citation_positions: Vec::new(),
        col_width: args.col_width,
        cascade: args.pass.read.cascade,
        compat: args.pass.read.compat,
        measurer: args.pass.read.measurer,
        style_meta: args.pass.read.style_meta,
        in_table_cell: false,
        grid_pitch_pt: args.grid_pitch_pt,
        char_grid: CharGridSpec::default(),
        note_marks: Some(args.pass.note_marks),
        active_note_id: None,
        read_env: Some(args.pass.read),
        textbox_depth: 0,
        drop_cap_body_line_h_pt: None,
        page_info: None,
        settlement: args.pass.prev_settlement,
        is_pass_two: args.pass.is_pass_two,
        no_wrap: false,
        vertical_mode: VerticalLayoutMode::Horizontal,
        first_line_start_override: None,
        anchor_rel_bounds: None,
    })?;
    built.is_toc_synthesized = true;
    Ok(built)
}

pub(super) fn field_region_has_cached_text(blocks: &[PrewalkedBlock]) -> bool {
    use crate::walker::{FldCharKind, InlineToken};

    let mut depth = 0usize;
    let mut seen_outer_sep = false;
    for blk in blocks {
        let PrewalkedBlock::Paragraph(p) = blk else {
            continue;
        };
        for tok in &p.walked.tokens {
            match tok {
                InlineToken::FldSimple { cached_tokens, .. } if depth == 0 => {
                    if cached_tokens.iter().any(|ct| {
                        matches!(ct, InlineToken::Text { text, .. } if !text.trim().is_empty())
                    }) {
                        return true;
                    }
                }
                InlineToken::FldChar {
                    kind: FldCharKind::Begin,
                    ..
                } => {
                    depth += 1;
                }
                InlineToken::FldChar {
                    kind: FldCharKind::Separate,
                    ..
                } if depth == 1 => {
                    seen_outer_sep = true;
                }
                InlineToken::FldChar {
                    kind: FldCharKind::End,
                    ..
                } => {
                    depth = depth.saturating_sub(1);
                }
                InlineToken::Text { text, .. } if seen_outer_sep && !text.trim().is_empty() => {
                    return true;
                }
                _ => {}
            }
        }
    }
    false
}
