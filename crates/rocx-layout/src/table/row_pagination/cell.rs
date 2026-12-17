use super::{
    Arc, AuthorColorIndex, BTreeMap, BuildParagraphInput, BuiltParagraphLines, CellBuildFlags,
    CellBuiltBlock, CellRawItem, CellRawParagraph, CompatibilityRule, FieldEvalCtx, LayoutError,
    MAX_PARAGRAPH_SPACING_PT, MAX_TABLE_DEPTH, MarkupWalkOptions, NodeId, NoteMarkContext,
    ParsedRow, ParsedTable, PreparedTable, PrewalkedParagraph, Rect, ResolvedInlinePiece,
    RowHeightSpec, StoryBlock, StoryParagraph, TablePassServices, advance_paragraph_marker,
    build_col_xs, build_paragraph_lines, compute_inter_paragraph_gap, count_leading_header_rows,
    default_page_info, effective_p_pr_for_mode, extract_outline_level, find_wml_child,
    measure_cell_blocks_height, measure_pieces_min_max_width, parse_table_structure,
    resolve_paragraph_tokens_with_citation_positions, solve_column_widths, solve_row_heights,
    walk_paragraph_inlines_for_story, wml_attr,
};

pub(crate) fn prepare_table_for_pass(
    story: &super::super::StoryTable,
    available_width: f64,
    depth: usize,
    services: &mut TablePassServices<'_>,
) -> Result<Option<PreparedTable>, LayoutError> {
    if depth >= MAX_TABLE_DEPTH {
        return Ok(None);
    }
    let Some(parsed) = parse_table_structure(story, depth, services) else {
        return Ok(None);
    };

    let formula_results = evaluate_table_formula_results(&story.element);
    let raw_items = pre_evaluate_cell_items(&parsed, &formula_results, services);
    let cell_min_max = measure_all_cells_min_max(&parsed, &raw_items, depth, services)?;
    let (col_widths_pt, table_x0_offset_pt) =
        solve_column_widths(&parsed, &cell_min_max, available_width, services.compat);
    let table_width_pt: f64 = col_widths_pt.iter().sum();

    let cell_blocks = build_all_cell_blocks(&parsed, raw_items, &col_widths_pt, depth, services)?;
    let cell_content_heights = compute_cell_content_heights(&parsed, &cell_blocks, services);
    let row_heights_pt = solve_row_heights(&parsed, &cell_content_heights);

    let header_count = count_leading_header_rows(&parsed.rows);
    let header_height_pt: f64 = row_heights_pt.iter().take(header_count).sum();

    Ok(Some(PreparedTable {
        parsed,
        col_widths_pt,
        table_width_pt,
        table_x0_offset_pt,
        row_heights_pt,
        cell_blocks,
        cell_content_heights,
        header_count,
        header_height_pt,
        allow_space_of_same_style_in_table: services
            .compat
            .applies(CompatibilityRule::AllowSpaceOfSameStyleInTable),
    }))
}

pub(super) fn evaluate_table_formula_results(
    table_elem: &rocx_store::OoxmlElement,
) -> BTreeMap<NodeId, String> {
    let grid = rocx_store::extract_table_formula_grid(table_elem);
    let mut results = BTreeMap::new();
    if grid.num_rows == 0 || grid.num_cols == 0 {
        return results;
    }
    for tr_node in &table_elem.children {
        let Some(tr) = tr_node
            .as_element()
            .filter(|e| e.kind == rocx_store::NodeKind::TableRow)
        else {
            continue;
        };
        for tc_node in &tr.children {
            let Some(tc) = tc_node
                .as_element()
                .filter(|e| e.kind == rocx_store::NodeKind::TableCell)
            else {
                continue;
            };
            let Some((row, col)) = grid.cell_position(tc.id) else {
                continue;
            };
            for (field_id, instr) in rocx_store::collect_formula_fields_in_cell(tc) {
                if rocx_store::is_allowed_formula_instruction(&instr) {
                    let val =
                        rocx_store::evaluate_table_cell_formula(&grid, row, col, &instr, None);
                    results.insert(field_id, val);
                }
            }
        }
    }
    results
}

pub(super) fn pre_evaluate_cell_items(
    parsed: &ParsedTable,
    formula_results: &BTreeMap<NodeId, String>,
    services: &mut TablePassServices<'_>,
) -> Vec<Vec<Vec<CellRawItem>>> {
    let mut all_rows = Vec::with_capacity(parsed.rows.len());
    for row in &parsed.rows {
        let mut row_cells = Vec::with_capacity(row.cells.len());
        for cell in &row.cells {
            if cell.is_vmerge_continue {
                row_cells.push(Vec::new());
                continue;
            }
            let mut items = Vec::with_capacity(cell.raw_blocks.len());
            let mut open_comments = Vec::new();
            for blk in &cell.raw_blocks {
                match blk {
                    StoryBlock::Paragraph(sp) => {
                        items.push(resolve_cell_paragraph(
                            parsed,
                            cell,
                            sp,
                            formula_results,
                            services,
                            &mut open_comments,
                        ));
                    }
                    StoryBlock::Table(nested) => {
                        let mut nt = nested.clone();
                        if nt.enclosing_block_rev.is_none() {
                            nt.enclosing_block_rev.clone_from(&cell.enclosing_rev);
                        }
                        nt.block_allow_del_text |= cell.allow_del_text;
                        items.push(CellRawItem::NestedTable(nt));
                    }
                    StoryBlock::SubDocument { .. } => {}
                }
            }
            row_cells.push(items);
        }
        all_rows.push(row_cells);
    }
    all_rows
}

pub(super) fn resolve_cell_paragraph(
    parsed: &ParsedTable,
    cell: &super::super::grid::ParsedCell,
    sp: &StoryParagraph,
    formula_results: &BTreeMap<NodeId, String>,
    services: &mut TablePassServices<'_>,
    open_comments: &mut Vec<String>,
) -> CellRawItem {
    let mode = services.options.markup_mode;
    let effective_p_pr = effective_p_pr_for_mode(sp.p_pr.as_deref(), mode);
    let style_id = effective_p_pr
        .and_then(|p| find_wml_child(p, "pStyle"))
        .and_then(|s| wml_attr(s, "val"));
    let para_style = services.cascade.resolve_paragraph_with_regions_for_mode(
        style_id,
        sp.p_pr.as_deref(),
        parsed.table_style_id.as_deref(),
        Some(&cell.regions),
        mode,
    );
    let enclosing_block_rev = sp
        .enclosing_block_rev
        .as_ref()
        .or(cell.enclosing_rev.as_ref())
        .map(|(k, a)| (*k, a.as_deref()));
    let block_allow_del_text = sp.block_allow_del_text || cell.allow_del_text;
    let walked = walk_paragraph_inlines_for_story(
        services.pkg,
        services.cascade,
        &para_style,
        sp,
        MarkupWalkOptions {
            mode,
            filter: &services.options.markup_filter,
            catalog: Some(services.markup_catalog),
            enclosing_block_rev,
            block_allow_del_text,
        },
        open_comments,
    );
    let outline_level = extract_outline_level(effective_p_pr);
    let pre = PrewalkedParagraph {
        story: sp.clone(),
        para_style,
        walked,
        outline_level,
    };
    let marker = advance_paragraph_marker(&pre.para_style, services.numbering);
    let page_info = default_page_info(
        services.prev_settlement,
        pre.story.element.id,
        services.section_spec,
        services.section_index,
    );
    let mut extra_tc = Vec::new();
    let mut extra_xe = Vec::new();
    let mut extra_seq = Vec::new();
    let mut extra_citations = Vec::new();
    let outline_level = pre.outline_level;
    let mut eval_ctx = FieldEvalCtx {
        metadata: services.metadata,
        settlement: services.prev_settlement,
        page_info: &page_info,
        current_paragraph_id: Some(pre.story.element.id),
        document_filename: services.options.document_filename,
        reference_datetime: services.options.reference_datetime,
        field_overrides: &services.options.field_overrides,
        style_aliases: &services.style_meta.aliases,
        is_pass_two: services.is_pass_two,
        seq_counters: services.seq_counters,
        extra_tc_entries: &mut extra_tc,
        extra_xe_entries: &mut extra_xe,
        extra_seq_entries: &mut extra_seq,
        table_formula_results: (!formula_results.is_empty()).then_some(formula_results),
        bibliography: Some(services.bibliography),
        extra_citation_tags: &mut extra_citations,
        user_identity: services.options.user_identity,
        user_address: services.options.user_address,
        package_byte_size: services.package_byte_size,
        current_outline_level: outline_level,
        mail_merge_preview: services.options.mail_merge_preview,
        runtime: services.field_runtime,
    };
    let (pieces, citation_positions) =
        resolve_paragraph_tokens_with_citation_positions(&pre.walked, &mut eval_ctx);
    let extra_ta = std::mem::take(&mut services.field_runtime.extra_ta_entries);
    let self_stat_words = std::mem::take(&mut services.field_runtime.self_stat_words);
    let self_stat_chars = std::mem::take(&mut services.field_runtime.self_stat_chars);
    CellRawItem::Paragraph(Box::new(CellRawParagraph {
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
    }))
}

pub(super) fn measure_all_cells_min_max(
    parsed: &ParsedTable,
    raw_items: &[Vec<Vec<CellRawItem>>],
    depth: usize,
    services: &TablePassServices<'_>,
) -> Result<Vec<Vec<(f64, f64)>>, LayoutError> {
    let mut out = Vec::with_capacity(parsed.rows.len());
    for (r_idx, row) in parsed.rows.iter().enumerate() {
        let mut row_mm = Vec::with_capacity(row.cells.len());
        for (c_idx, cell) in row.cells.iter().enumerate() {
            if cell.is_vmerge_continue {
                row_mm.push((0.0, 0.0));
                continue;
            }
            let pad_h = cell.margins.left + cell.margins.right + 2.0 * row.cell_spacing_pt;
            let mut cell_min = 0.0_f64;
            let mut cell_max = 0.0_f64;
            let is_vert_cell = cell.text_direction.is_vertical_flow();
            let vert_wrap_h = match row.height_spec {
                RowHeightSpec::Exact(h) | RowHeightSpec::AtLeast(h) if !cell.no_wrap => {
                    (h - 2.0 * row.cell_spacing_pt - cell.margins.top - cell.margins.bottom)
                        .max(12.0)
                }
                _ => f64::INFINITY,
            };
            let mut band_vert_min = 0.0_f64;
            let mut band_vert_max = 0.0_f64;
            for item in &raw_items[r_idx][c_idx] {
                match item {
                    CellRawItem::Paragraph(raw) => {
                        let is_vert_para = if raw.pre.para_style.has_explicit_text_direction() {
                            raw.pre.para_style.text_direction().is_vertical_flow()
                        } else {
                            is_vert_cell
                        };
                        let (pmin, pmax) = measure_pieces_min_max_width(
                            &raw.pieces,
                            &raw.pre.para_style,
                            raw.marker.as_ref(),
                            services.cascade.default_tab_stop_pt(),
                            services.compat,
                            services.measurer,
                            NoteMarkContext {
                                note_marks: services.note_marks,
                                active_note_id: services.active_note_id,
                            },
                        )?;
                        if is_vert_para {
                            let rs = raw.pre.para_style.mark_run_style();
                            let fam = rs.font_family.as_deref().unwrap_or("Calibri");
                            let sz = f64::from(rs.font_size_pt.max(1.0));
                            let (a, d, g) =
                                services.measurer.font_line_metrics(fam, sz, rs.is_bold());
                            let line_t = (a + d + g).max(sz);
                            let est_lines = if vert_wrap_h.is_finite() {
                                (pmax / vert_wrap_h).ceil().max(1.0)
                            } else {
                                1.0
                            };
                            band_vert_min += line_t;
                            band_vert_max += est_lines * line_t;
                        } else {
                            cell_min = cell_min.max(band_vert_min);
                            cell_max = cell_max.max(band_vert_max);
                            band_vert_min = 0.0;
                            band_vert_max = 0.0;
                            cell_min = cell_min.max(if cell.no_wrap { pmax } else { pmin });
                            cell_max = cell_max.max(pmax);
                        }
                    }
                    CellRawItem::NestedTable(_) => {
                        cell_min = cell_min.max(band_vert_min);
                        cell_max = cell_max.max(band_vert_max);
                        band_vert_min = 0.0;
                        band_vert_max = 0.0;
                        if depth + 1 < MAX_TABLE_DEPTH {
                            cell_min = cell_min.max(12.0);
                            cell_max = cell_max.max(72.0);
                        }
                    }
                }
            }
            cell_min = cell_min.max(band_vert_min);
            cell_max = cell_max.max(band_vert_max);
            row_mm.push(((cell_min + pad_h).max(1.0), (cell_max + pad_h).max(1.0)));
        }
        out.push(row_mm);
    }
    Ok(out)
}

pub(super) fn resolve_row_w_offsets(
    parsed: &ParsedTable,
    row: &ParsedRow,
    table_width_pt: f64,
) -> (f64, f64) {
    let mut wb = if row.grid_before == 0 {
        super::super::grid::resolve_width_against(row.w_before, table_width_pt).unwrap_or(0.0)
    } else {
        0.0
    };
    let mut wa = if row.grid_after == 0 {
        super::super::grid::resolve_width_against(row.w_after, table_width_pt).unwrap_or(0.0)
    } else {
        0.0
    };
    let max_off = (table_width_pt - parsed.col_count.max(1) as f64).max(0.0);
    if wb + wa > max_off && wb + wa > 0.0 {
        let s = max_off / (wb + wa);
        wb *= s;
        wa *= s;
    }
    (wb, wa)
}

pub(super) fn row_has_x_offset(parsed: &ParsedTable, row: &ParsedRow, table_width_pt: f64) -> bool {
    let (wb, wa) = resolve_row_w_offsets(parsed, row, table_width_pt);
    wb > 0.0 || wa > 0.0
}

pub(super) fn effective_row_col_widths(
    parsed: &ParsedTable,
    col_widths_pt: &[f64],
    table_width_pt: f64,
    row: &ParsedRow,
) -> Vec<f64> {
    let (wb, wa) = resolve_row_w_offsets(parsed, row, table_width_pt);
    if wb <= 0.0 && wa <= 0.0 {
        return col_widths_pt.to_vec();
    }
    let avail = (table_width_pt - wb - wa).max(parsed.col_count.max(1) as f64);
    let scale = avail / table_width_pt.max(1.0);
    col_widths_pt
        .iter()
        .map(|&w| (w * scale).max(1.0))
        .collect()
}

pub(super) fn row_col_xs_and_bounds(
    table_x0: f64,
    table: &PreparedTable,
    r_idx: usize,
) -> (Vec<f64>, f64, f64) {
    let parsed = &table.parsed;
    let row = &parsed.rows[r_idx];
    let (wb, wa) = resolve_row_w_offsets(parsed, row, table.table_width_pt);
    let widths = effective_row_col_widths(parsed, &table.col_widths_pt, table.table_width_pt, row);
    let row_origin = if parsed.bidi_visual {
        table_x0 + wa
    } else {
        table_x0 + wb
    };
    let xs = build_col_xs(row_origin, &widths, parsed.bidi_visual);
    let has_skip = row.grid_before > 0 || row.grid_after > 0;
    let (rx0, rx1) = if has_skip {
        let start_c = row.grid_before.min(parsed.col_count);
        let end_c = parsed.col_count.saturating_sub(row.grid_after).max(start_c);
        super::super::ordered_pair(xs[start_c], xs[end_c])
    } else {
        (row_origin, row_origin + widths.iter().sum::<f64>())
    };
    (xs, rx0, rx1)
}

pub(super) fn build_all_cell_blocks(
    parsed: &ParsedTable,
    raw_items: Vec<Vec<Vec<CellRawItem>>>,
    col_widths_pt: &[f64],
    depth: usize,
    services: &mut TablePassServices<'_>,
) -> Result<Vec<Vec<Vec<CellBuiltBlock>>>, LayoutError> {
    let table_w: f64 = col_widths_pt.iter().sum();
    let mut all_rows = Vec::with_capacity(parsed.rows.len());
    for (r_idx, row_items) in raw_items.into_iter().enumerate() {
        let row = &parsed.rows[r_idx];
        let row_widths = effective_row_col_widths(parsed, col_widths_pt, table_w, row);
        let mut row_built = Vec::with_capacity(row_items.len());
        let mut empty_cell_cb: Option<AuthorColorIndex> = None;
        for (c_idx, cell_items) in row_items.into_iter().enumerate() {
            let cell = &row.cells[c_idx];
            if cell.is_vmerge_continue {
                empty_cell_cb = empty_cell_cb.or(cell.change_bar_author);
                row_built.push(Vec::new());
                continue;
            }
            let cell_w: f64 = row_widths[cell.col_start..cell.col_start + cell.grid_span]
                .iter()
                .sum();
            let inner_w =
                (cell_w - 2.0 * row.cell_spacing_pt - cell.margins.left - cell.margins.right)
                    .max(1.0);
            let vert_budget = match row.height_spec {
                RowHeightSpec::Exact(h) if !cell.no_wrap => {
                    (h - 2.0 * row.cell_spacing_pt - cell.margins.top - cell.margins.bottom)
                        .max(12.0)
                }
                _ => services.section_spec.content_height_pt().max(12.0),
            };
            let mut built_list = build_single_cell_blocks(
                cell_items,
                inner_w,
                CellBuildFlags {
                    no_wrap: cell.no_wrap,
                    fit_text: cell.fit_text,
                    depth,
                    text_direction: cell.text_direction,
                    vert_budget,
                },
                services,
            )?;
            let effective_cb = cell
                .change_bar_author
                .or(row.change_bar_author)
                .or(parsed.table_change_bar_author);
            if let Some(cb_color) = effective_cb {
                apply_change_bar_to_cell_blocks(&mut built_list, cb_color);
            }
            if cell.change_bar_author.is_some() && !cell_blocks_have_any_line(&built_list) {
                empty_cell_cb = empty_cell_cb.or(cell.change_bar_author);
            }
            row_built.push(built_list);
        }
        if let Some(cb_color) = empty_cell_cb {
            for cell_blks in &mut row_built {
                apply_change_bar_to_cell_blocks(cell_blks, cb_color);
            }
        }
        all_rows.push(row_built);
    }
    Ok(all_rows)
}

pub(super) fn max_line_fit_ratio(built: &BuiltParagraphLines, inner_w: f64) -> f64 {
    let indent_margin = (built.para_style.indent_left_pt.max(0.0)
        + built.para_style.indent_right_pt.max(0.0))
    .min((inner_w - 1.0).max(0.0));
    let avail_w = (inner_w - indent_margin).max(1.0);
    let mut max_ratio = 1.0_f64;
    for line in &built.lines {
        let min_x = line
            .runs
            .iter()
            .map(|r| r.x_pt)
            .chain(line.spacers.iter().map(|s| s.x_pt))
            .fold(f64::INFINITY, f64::min);
        let max_x = line
            .runs
            .iter()
            .map(|r| r.x_pt + r.width_pt)
            .chain(line.spacers.iter().map(|s| s.x_pt + s.width_pt))
            .fold(f64::NEG_INFINITY, f64::max);
        if min_x.is_finite() && max_x.is_finite() && max_x > min_x {
            max_ratio = max_ratio.max((max_x - min_x) / avail_w);
        }
    }
    max_ratio
}

pub(super) fn scale_pieces_horizontally(
    pieces: &[ResolvedInlinePiece],
    scale: f64,
) -> Vec<ResolvedInlinePiece> {
    pieces
        .iter()
        .map(|p| match p {
            ResolvedInlinePiece::Text {
                node_id,
                text,
                utf16_start,
                utf16_len,
                style,
                hyperlink,
                kind,
                no_proof,
                revision_decoration,
            } => {
                let mut scaled_style = style.clone();
                scaled_style.horizontal_scale_pct =
                    ((f64::from(style.horizontal_scale_pct) * scale).floor() as u16).clamp(1, 600);
                scaled_style.letter_spacing_pt *= scale as f32;
                ResolvedInlinePiece::Text {
                    node_id: *node_id,
                    text: text.clone(),
                    utf16_start: *utf16_start,
                    utf16_len: *utf16_len,
                    style: scaled_style,
                    hyperlink: hyperlink.clone(),
                    kind: *kind,
                    no_proof: *no_proof,
                    revision_decoration: *revision_decoration,
                }
            }
            other => other.clone(),
        })
        .collect()
}

pub(super) fn clamp_fitted_lines_to_width(built: &mut BuiltParagraphLines, inner_w: f64) {
    let indent_margin = (built.para_style.indent_left_pt.max(0.0)
        + built.para_style.indent_right_pt.max(0.0))
    .min((inner_w - 1.0).max(0.0));
    let avail_w = (inner_w - indent_margin).max(1.0);
    for line in &mut built.lines {
        let min_x = line
            .runs
            .iter()
            .map(|r| r.x_pt)
            .chain(line.spacers.iter().map(|s| s.x_pt))
            .fold(f64::INFINITY, f64::min);
        let max_x = line
            .runs
            .iter()
            .map(|r| r.x_pt + r.width_pt)
            .chain(line.spacers.iter().map(|s| s.x_pt + s.width_pt))
            .fold(f64::NEG_INFINITY, f64::max);
        if !min_x.is_finite() || !max_x.is_finite() || max_x - min_x <= avail_w + 0.05 {
            continue;
        }
        let s = avail_w / (max_x - min_x);
        let mut runs_vec = line.runs.to_vec();
        for run in &mut runs_vec {
            run.x_pt = min_x + (run.x_pt - min_x) * s;
            run.width_pt *= s;
            let mut glyphs_vec = run.glyphs.to_vec();
            for g in &mut glyphs_vec {
                let gx = min_x + (f64::from(g.x_pt) - min_x) * s;
                g.x_pt = gx as f32;
                g.advance_pt *= s as f32;
            }
            run.glyphs = Arc::from(glyphs_vec);
        }
        line.runs = Arc::from(runs_vec);
        let mut spacers_vec = line.spacers.to_vec();
        for sp in &mut spacers_vec {
            sp.x_pt = min_x + (sp.x_pt - min_x) * s;
            sp.width_pt *= s;
        }
        line.spacers = Arc::from(spacers_vec);
        line.rect = Rect::new(min_x, line.rect.y0, min_x + avail_w, line.rect.y1);
    }
}

pub(super) fn build_single_cell_blocks(
    cell_items: Vec<CellRawItem>,
    inner_w: f64,
    flags: CellBuildFlags,
    services: &mut TablePassServices<'_>,
) -> Result<Vec<CellBuiltBlock>, LayoutError> {
    let mut built_list = Vec::with_capacity(cell_items.len());
    for item in cell_items {
        match item {
            CellRawItem::Paragraph(raw) => {
                let read_env = crate::line_break::FlowReadEnv {
                    pkg: services.pkg,
                    compat: services.compat,
                    cascade: services.cascade,
                    metadata: services.metadata,
                    measurer: services.measurer,
                    options: services.options,
                    markup_catalog: services.markup_catalog,
                    style_meta: services.style_meta,
                    theme: services.theme,
                    bibliography: services.bibliography,
                    hyphenation: services.hyphenation,
                    hyphenators: services.hyphenators,
                    package_byte_size: services.package_byte_size,
                };
                let cell_page_info = default_page_info(
                    services.prev_settlement,
                    raw.pre.story.element.id,
                    services.section_spec,
                    services.section_index,
                );
                let para_v_mode = if raw.pre.para_style.has_explicit_text_direction() {
                    raw.pre.para_style.text_direction().to_layout_mode()
                } else {
                    flags.text_direction.to_layout_mode()
                };
                let para_col_w = if para_v_mode.is_vertical_flow() {
                    flags.vert_budget
                } else {
                    inner_w
                };
                let mut built = build_paragraph_lines(BuildParagraphInput {
                    pre: &raw.pre,
                    pieces: &raw.pieces,
                    marker: raw.marker.as_ref(),
                    tc_entries: raw.tc_entries.clone(),
                    xe_entries: raw.xe_entries.clone(),
                    seq_entries: raw.seq_entries.clone(),
                    ta_entries: raw.ta_entries.clone(),
                    self_stat_words: raw.self_stat_words,
                    self_stat_chars: raw.self_stat_chars,
                    citation_positions: raw.citation_positions.clone(),
                    col_width: para_col_w,
                    cascade: services.cascade,
                    compat: services.compat,
                    measurer: services.measurer,
                    style_meta: services.style_meta,
                    in_table_cell: true,
                    grid_pitch_pt: services.section_spec.grid_pitch_pt,
                    char_grid: services.section_spec.char_grid_spec(),
                    note_marks: services.note_marks,
                    active_note_id: services.active_note_id,
                    read_env: Some(read_env),
                    textbox_depth: 0,
                    drop_cap_body_line_h_pt: None,
                    page_info: Some(&cell_page_info),
                    settlement: services.prev_settlement,
                    is_pass_two: services.is_pass_two,
                    no_wrap: flags.no_wrap || flags.fit_text,
                    vertical_mode: para_v_mode,
                    first_line_start_override: None,
                    anchor_rel_bounds: Some(services.section_spec.page_and_margin_rects()),
                })?;
                if flags.fit_text && !para_v_mode.is_vertical_flow() {
                    let ratio = max_line_fit_ratio(&built, inner_w);
                    if ratio > 1.0 + 1e-4 {
                        let scaled_pieces = scale_pieces_horizontally(&raw.pieces, 1.0 / ratio);
                        built = build_paragraph_lines(BuildParagraphInput {
                            pre: &raw.pre,
                            pieces: &scaled_pieces,
                            marker: raw.marker.as_ref(),
                            tc_entries: raw.tc_entries,
                            xe_entries: raw.xe_entries,
                            seq_entries: raw.seq_entries,
                            ta_entries: raw.ta_entries,
                            self_stat_words: raw.self_stat_words,
                            self_stat_chars: raw.self_stat_chars,
                            citation_positions: raw.citation_positions,
                            col_width: inner_w,
                            cascade: services.cascade,
                            compat: services.compat,
                            measurer: services.measurer,
                            style_meta: services.style_meta,
                            in_table_cell: true,
                            grid_pitch_pt: services.section_spec.grid_pitch_pt,
                            char_grid: services.section_spec.char_grid_spec(),
                            note_marks: services.note_marks,
                            active_note_id: services.active_note_id,
                            read_env: Some(read_env),
                            textbox_depth: 0,
                            drop_cap_body_line_h_pt: None,
                            page_info: Some(&cell_page_info),
                            settlement: services.prev_settlement,
                            is_pass_two: services.is_pass_two,
                            no_wrap: true,
                            vertical_mode: para_v_mode,
                            first_line_start_override: None,
                            anchor_rel_bounds: Some(services.section_spec.page_and_margin_rects()),
                        })?;
                        clamp_fitted_lines_to_width(&mut built, inner_w);
                    }
                }
                services
                    .proof_chunks
                    .push((raw.pre.story.element.id, built.proof_chunks.clone()));
                services
                    .proof_chunks
                    .extend(built.tbx_proof_chunks.iter().cloned());
                built_list.push(CellBuiltBlock::Paragraph(Box::new(built)));
            }
            CellRawItem::NestedTable(nested_tbl) => {
                if let Some(prep) =
                    prepare_table_for_pass(&nested_tbl, inner_w, flags.depth + 1, services)?
                {
                    built_list.push(CellBuiltBlock::NestedTable(Box::new(prep)));
                }
            }
        }
    }
    Ok(built_list)
}

pub(super) fn apply_change_bar_to_cell_blocks(
    blocks: &mut [CellBuiltBlock],
    color: AuthorColorIndex,
) {
    for blk in blocks {
        match blk {
            CellBuiltBlock::Paragraph(p) => {
                for line in &mut p.lines {
                    if !line.has_change_bar {
                        line.has_change_bar = true;
                        line.change_bar_author_color = Some(color);
                    }
                }
            }
            CellBuiltBlock::NestedTable(nt) => {
                for row_cells in &mut nt.cell_blocks {
                    for cell_blks in row_cells {
                        apply_change_bar_to_cell_blocks(cell_blks, color);
                    }
                }
            }
        }
    }
}

pub(super) fn cell_blocks_have_any_line(blocks: &[CellBuiltBlock]) -> bool {
    blocks.iter().any(|blk| match blk {
        CellBuiltBlock::Paragraph(p) => !p.lines.is_empty(),
        CellBuiltBlock::NestedTable(nt) => nt
            .cell_blocks
            .iter()
            .any(|row| row.iter().any(|c| cell_blocks_have_any_line(c))),
    })
}

pub(super) fn compute_cell_content_heights(
    parsed: &ParsedTable,
    cell_blocks: &[Vec<Vec<CellBuiltBlock>>],
    services: &TablePassServices<'_>,
) -> Vec<Vec<f64>> {
    let fixed_spacing = services
        .compat
        .applies(CompatibilityRule::FixedParagraphSpacing);
    let allow_same_style = services
        .compat
        .applies(CompatibilityRule::AllowSpaceOfSameStyleInTable);
    let mut heights = Vec::with_capacity(cell_blocks.len());
    for (r_idx, row_cells) in cell_blocks.iter().enumerate() {
        let mut rh = Vec::with_capacity(row_cells.len());
        for (c_idx, blocks) in row_cells.iter().enumerate() {
            let hide_mark = parsed
                .rows
                .get(r_idx)
                .and_then(|r| r.cells.get(c_idx))
                .is_some_and(|c| c.hide_mark);
            rh.push(measure_cell_blocks_height(
                blocks,
                fixed_spacing,
                allow_same_style,
                hide_mark,
            ));
        }
        heights.push(rh);
    }
    heights
}

pub(super) fn cell_para_gap(
    prev_para: Option<&BuiltParagraphLines>,
    curr: &BuiltParagraphLines,
    suppress_before: bool,
    fixed_spacing: bool,
    allow_same_style_space: bool,
) -> (f64, f64, bool) {
    if let Some(prev_p) = prev_para {
        if allow_same_style_space {
            let prev_after = prev_p
                .para_style
                .space_after_pt
                .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
            let curr_before = curr
                .para_style
                .space_before_pt
                .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
            let gap = if fixed_spacing {
                prev_after + curr_before
            } else {
                prev_after.max(curr_before)
            };
            return (gap, curr_before, false);
        }
        return compute_inter_paragraph_gap(Some(prev_p), curr, false, fixed_spacing);
    }
    if suppress_before {
        return (0.0, 0.0, false);
    }
    let before = curr
        .para_style
        .space_before_pt
        .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
    (before, before, false)
}

pub(super) fn is_empty_cell_para(p: &BuiltParagraphLines) -> bool {
    p.lines.is_empty() && p.utf16_len == 0
}

pub(super) fn cell_has_only_empty_paras(blocks: &[CellBuiltBlock]) -> bool {
    blocks
        .iter()
        .all(|b| matches!(b, CellBuiltBlock::Paragraph(p) if is_empty_cell_para(p)))
}
