use super::{
    Arc, AuthorColorIndex, MAX_MCE_DEPTH, MAX_TABLE_CELLS, MAX_TABLE_COLS, MAX_TABLE_ROWS,
    MarkupCatalog, MarkupFilter, MarkupViewMode, MceContext, MceScope, NodeKind, OoxmlElement,
    OoxmlNode, ParsedCell, ParsedRow, ParsedTable, PartId, RawCell, RawRow, RevisionKind,
    RowBuildCtx, RowRevInput, RowRevOutcome, RowStyleTuple, StoryTable, TableLookFlags,
    TablePassServices, TblWidth, UnwrapCtx, UnwrappedElem, XmlNamespace, block_revision_kind,
    collect_raw_rows, effective_tbl_pr_ex_for_mode, effective_tbl_pr_for_mode,
    effective_tc_pr_for_mode, effective_tc_pr_for_mode_arc, effective_tr_pr_for_mode,
    elem_author_opt, find_tbl_grid, find_tbl_pr, find_wml_child, find_wml_child_arc,
    infer_framed_table_float_spec, last_wml_child, parse_cell_spacing_elem, parse_margin_container,
    parse_tbl_p_pr, parse_width_elem, propagate_vmerge_bottom_borders, read_bidi_visual,
    read_grid_skip, read_is_fixed_layout, read_raw_grid_span, read_row_height, read_table_align,
    read_table_cell_spacing, read_table_indent, read_table_width, read_tbl_grid,
    read_tbl_text_attr, read_tr_flag, read_vmerge, resolve_all_cell_borders, resolve_vmerge_groups,
    rev_author_visible, walk_table_cell_blocks_with_scope_for_mode, wml_attr,
};

pub(in super::super) fn parse_table_structure(
    story: &StoryTable,
    depth: usize,
    services: &TablePassServices<'_>,
) -> Option<ParsedTable> {
    let part_id = &story.part_id;
    let tbl = story.element.as_ref();
    let cascade = services.cascade;
    let mode = services.options.markup_mode;
    let filter = &services.options.markup_filter;
    let catalog = services.markup_catalog;

    let raw_tbl_pr = find_tbl_pr(tbl);
    let tbl_pr = effective_tbl_pr_for_mode(raw_tbl_pr, mode);
    let raw_grid = find_tbl_grid(tbl);
    let table_change_bar_author =
        detect_table_change_bar_author(story, raw_tbl_pr, raw_grid, mode, filter, catalog);

    let style_id = tbl_pr
        .and_then(|p| find_wml_child(p, "tblStyle"))
        .and_then(|s| wml_attr(s, "val"))
        .map(str::to_owned);
    let style_chain = cascade.table_style_chain_entries(style_id.as_deref());
    let tbl_look = tbl_pr
        .and_then(|p| find_wml_child(p, "tblLook"))
        .map(TableLookFlags::from_element)
        .unwrap_or_default();

    let tbl_w = read_table_width(tbl_pr, &style_chain);
    let is_fixed_layout = read_is_fixed_layout(tbl_pr, &style_chain);
    let bidi_visual = read_bidi_visual(tbl_pr, &style_chain);
    let align = read_table_align(tbl_pr, &style_chain);
    let indent_pt = read_table_indent(tbl_pr, &style_chain, depth);
    let cell_spacing_pt = read_table_cell_spacing(tbl_pr, &style_chain);
    let caption = read_tbl_text_attr(tbl_pr, "tblCaption");
    let description = read_tbl_text_attr(tbl_pr, "tblDescription");
    let base_margins = super::super::cell_style::resolve_table_margins(tbl_pr, &style_chain);
    let table_shd = super::super::cell_style::resolve_table_shading(tbl_pr, &style_chain, cascade);
    let table_borders =
        super::super::cell_style::resolve_table_base_borders(tbl_pr, &style_chain, cascade.theme());

    let raw_grid_cols = read_tbl_grid(raw_grid, mode);
    let has_explicit_grid = !raw_grid_cols.is_empty();
    let raw_rows = collect_raw_rows(story, mode, filter, catalog);
    if raw_rows.is_empty() {
        return None;
    }
    let float_spec = tbl_pr.and_then(parse_tbl_p_pr).or_else(|| {
        if depth == 0 {
            infer_framed_table_float_spec(&raw_rows, mode)
        } else {
            None
        }
    });

    let col_count = if has_explicit_grid {
        raw_grid_cols.len().min(MAX_TABLE_COLS)
    } else {
        derive_max_col_count(&raw_rows, mode).clamp(1, MAX_TABLE_COLS)
    };
    let mut grid_cols_pt = raw_grid_cols;
    grid_cols_pt.truncate(col_count);

    let mut rows = build_parsed_rows(
        part_id,
        &raw_rows,
        col_count,
        &RowBuildCtx {
            tbl_look,
            base_margins,
            table_cell_spacing_pt: cell_spacing_pt,
            table_shd,
            table_borders: &table_borders,
            style_chain: &style_chain,
            cascade,
            mode,
            filter,
            catalog,
        },
    );
    let slot_map = resolve_vmerge_groups(&mut rows, col_count);
    resolve_all_cell_borders(
        &mut rows,
        &slot_map,
        col_count,
        &style_chain,
        cascade.theme(),
    );
    propagate_vmerge_bottom_borders(&mut rows);

    Some(ParsedTable {
        node_id: tbl.id,
        part_id: part_id.clone(),
        table_style_id: style_id,
        tbl_w,
        is_fixed_layout,
        bidi_visual,
        align,
        indent_pt,
        cell_spacing_pt,
        caption,
        description,
        float_spec,
        col_count,
        grid_cols_pt,
        table_borders,
        rows,
        slot_map,
        table_change_bar_author,
        use_single_border_for_contiguous_cells: services
            .compat
            .applies(crate::compat::CompatibilityRule::UseSingleBorderForContiguousCells),
    })
}

pub(super) fn detect_pr_change_author(
    container: Option<&OoxmlElement>,
    change_local: &str,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    catalog: &MarkupCatalog,
) -> Option<AuthorColorIndex> {
    if !matches!(
        mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) || !filter.show_formatting
    {
        return None;
    }
    let chg = container.and_then(|c| last_wml_child(c, change_local))?;
    rev_author_visible(chg, filter)
        .then(|| catalog.color_for_author(elem_author_opt(chg).unwrap_or("")))
}

pub(super) fn detect_table_change_bar_author(
    story: &StoryTable,
    raw_tbl_pr: Option<&OoxmlElement>,
    raw_grid: Option<&OoxmlElement>,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    catalog: &MarkupCatalog,
) -> Option<AuthorColorIndex> {
    if !matches!(
        mode,
        MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
    ) {
        return None;
    }
    if let Some((_, author_opt)) = &story.enclosing_block_rev
        && filter.show_insertions_deletions
        && author_opt
            .as_deref()
            .is_none_or(|a| filter.is_author_visible(a))
    {
        return Some(catalog.color_for_author(author_opt.as_deref().unwrap_or("")));
    }
    detect_pr_change_author(raw_tbl_pr, "tblPrChange", mode, filter, catalog)
        .or_else(|| detect_pr_change_author(raw_grid, "tblGridChange", mode, filter, catalog))
}

pub(crate) fn collect_table_cells_with_scope_for_scan(
    tbl: &OoxmlElement,
    tbl_scope: &MceScope,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> Vec<(Arc<OoxmlElement>, MceScope)> {
    let mut row_ctx = UnwrapCtx {
        target_kind: NodeKind::TableRow,
        target_local: "tr",
        mode,
        filter,
        out: Vec::new(),
        hidden_simple_del_authors: Vec::new(),
    };
    unwrap_wml_elements(&tbl.children, &mut row_ctx, 0, None, false, tbl_scope);
    let mut out = Vec::new();
    for wrapped_tr in row_ctx.out.into_iter().take(MAX_TABLE_ROWS) {
        let tr = wrapped_tr.elem;
        let tr_pr = find_wml_child_arc(&tr, "trPr");
        if !is_row_marker_visible_for_scan(tr_pr.as_deref(), mode, filter) {
            continue;
        }
        let mut cell_ctx = UnwrapCtx {
            target_kind: NodeKind::TableCell,
            target_local: "tc",
            mode,
            filter,
            out: Vec::new(),
            hidden_simple_del_authors: Vec::new(),
        };
        unwrap_wml_elements(
            &tr.children,
            &mut cell_ctx,
            0,
            None,
            false,
            &wrapped_tr.mce_scope,
        );
        let rem = MAX_TABLE_CELLS.saturating_sub(out.len());
        out.extend(
            cell_ctx
                .out
                .into_iter()
                .take(rem)
                .map(|c| (c.elem, c.mce_scope)),
        );
        if out.len() >= MAX_TABLE_CELLS {
            break;
        }
    }
    out
}

pub(super) fn is_row_marker_visible_for_scan(
    tr_pr: Option<&OoxmlElement>,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
) -> bool {
    let tr_del = tr_pr.and_then(|p| find_wml_child(p, "del"));
    let tr_ins = tr_pr.and_then(|p| find_wml_child(p, "ins"));
    match mode {
        MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => tr_del.is_none(),
        MarkupViewMode::Original => tr_ins.is_none(),
        MarkupViewMode::AllMarkup => {
            tr_del.is_none_or(|d| filter.show_insertions_deletions && rev_author_visible(d, filter))
        }
    }
}

pub(super) fn resolve_row_revision_state(inp: RowRevInput<'_>) -> RowRevOutcome {
    let tr_del = inp.tr_pr.and_then(|p| find_wml_child(p, "del"));
    let tr_ins = inp.tr_pr.and_then(|p| find_wml_child(p, "ins"));
    let mut outcome = match inp.mode {
        MarkupViewMode::NoMarkup => {
            if tr_del.is_some() {
                return RowRevOutcome::Skip {
                    hidden_simple_del_author: None,
                };
            }
            RowRevOutcome::Keep {
                row_rev: None,
                allow_del_text: false,
                change_bar_author: None,
            }
        }
        MarkupViewMode::Original => {
            if tr_ins.is_some() {
                return RowRevOutcome::Skip {
                    hidden_simple_del_author: None,
                };
            }
            RowRevOutcome::Keep {
                row_rev: None,
                allow_del_text: inp.wrapper_allow_del || inp.story_allow_del || tr_del.is_some(),
                change_bar_author: None,
            }
        }
        MarkupViewMode::SimpleMarkup => {
            if let Some(del_el) = tr_del {
                let hidden_author = (inp.filter.show_insertions_deletions
                    && rev_author_visible(del_el, inp.filter))
                .then(|| elem_author_opt(del_el).map(str::to_owned));
                return RowRevOutcome::Skip {
                    hidden_simple_del_author: hidden_author,
                };
            }
            resolve_simple_kept_row(tr_ins, &inp)
        }
        MarkupViewMode::AllMarkup => match resolve_all_markup_row(tr_del, tr_ins, &inp) {
            Some(keep) => keep,
            None => {
                return RowRevOutcome::Skip {
                    hidden_simple_del_author: None,
                };
            }
        },
    };
    let fmt_cb =
        detect_pr_change_author(inp.tr_pr, "trPrChange", inp.mode, inp.filter, inp.catalog)
            .or_else(|| {
                detect_pr_change_author(
                    inp.tbl_pr_ex,
                    "tblPrExChange",
                    inp.mode,
                    inp.filter,
                    inp.catalog,
                )
            });
    if let (
        RowRevOutcome::Keep {
            change_bar_author, ..
        },
        Some(c),
    ) = (&mut outcome, fmt_cb)
    {
        change_bar_author.get_or_insert(c);
    }
    outcome
}

pub(super) fn resolve_simple_kept_row(
    tr_ins: Option<&OoxmlElement>,
    inp: &RowRevInput<'_>,
) -> RowRevOutcome {
    let mut cb = inp
        .wrapper_rev
        .as_ref()
        .or(inp.story_rev)
        .map(|(_, a)| inp.catalog.color_for_author(a.as_deref().unwrap_or("")));
    if let Some(ins_el) = tr_ins
        && inp.filter.show_insertions_deletions
        && rev_author_visible(ins_el, inp.filter)
    {
        cb.get_or_insert_with(|| {
            inp.catalog
                .color_for_author(elem_author_opt(ins_el).unwrap_or(""))
        });
    }
    RowRevOutcome::Keep {
        row_rev: inp.wrapper_rev.clone().or_else(|| inp.story_rev.cloned()),
        allow_del_text: false,
        change_bar_author: cb,
    }
}

pub(super) fn resolve_all_markup_row(
    tr_del: Option<&OoxmlElement>,
    tr_ins: Option<&OoxmlElement>,
    inp: &RowRevInput<'_>,
) -> Option<RowRevOutcome> {
    if let Some(del_el) = tr_del {
        if !inp.filter.show_insertions_deletions || !rev_author_visible(del_el, inp.filter) {
            return None;
        }
        let author = elem_author_opt(del_el).map(str::to_owned);
        let color = inp
            .catalog
            .color_for_author(author.as_deref().unwrap_or(""));
        return Some(RowRevOutcome::Keep {
            row_rev: Some((RevisionKind::TableRowDelete, author)),
            allow_del_text: true,
            change_bar_author: Some(color),
        });
    }
    if let Some(ins_el) = tr_ins
        && inp.filter.show_insertions_deletions
        && rev_author_visible(ins_el, inp.filter)
    {
        let author = elem_author_opt(ins_el).map(str::to_owned);
        let color = inp
            .catalog
            .color_for_author(author.as_deref().unwrap_or(""));
        return Some(RowRevOutcome::Keep {
            row_rev: Some((RevisionKind::TableRowInsert, author)),
            allow_del_text: inp.wrapper_allow_del || inp.story_allow_del,
            change_bar_author: Some(color),
        });
    }
    let row_rev = inp.wrapper_rev.clone().or_else(|| inp.story_rev.cloned());
    let cb = row_rev
        .as_ref()
        .map(|(_, a)| inp.catalog.color_for_author(a.as_deref().unwrap_or("")));
    Some(RowRevOutcome::Keep {
        row_rev,
        allow_del_text: inp.wrapper_allow_del || inp.story_allow_del,
        change_bar_author: cb,
    })
}

pub(super) fn unwrap_wml_elements(
    nodes: &[OoxmlNode],
    ctx: &mut UnwrapCtx<'_>,
    depth: usize,
    cur_rev: Option<&(RevisionKind, Option<String>)>,
    allow_del_text: bool,
    scope: &MceScope,
) {
    if depth > MAX_MCE_DEPTH {
        return;
    }
    let mce = MceContext::standard();
    let logical = mce.logical_children(nodes, scope, depth, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        let Some(el) = item.node.as_element() else {
            continue;
        };
        let el_scope = item.scope.push_element(el);
        if el.kind == ctx.target_kind || el.is_wml(ctx.target_local) {
            ctx.out.push(UnwrappedElem {
                elem: Arc::clone(el),
                mce_scope: el_scope.into_owned(),
                enclosing_rev: cur_rev.cloned(),
                allow_del_text,
            });
            continue;
        }
        if let Some(rev_kind) = block_revision_kind(el) {
            unwrap_revision_wrapper(
                el,
                rev_kind,
                ctx,
                depth,
                cur_rev,
                allow_del_text,
                el_scope.as_ref(),
            );
            continue;
        }
        if el.kind == NodeKind::ContentControl {
            if let Some(content) = find_wml_child_arc(el, "sdtContent") {
                let c_scope = el_scope.push_element(&content);
                unwrap_wml_elements(
                    &content.children,
                    ctx,
                    depth + 1,
                    cur_rev,
                    allow_del_text,
                    c_scope.as_ref(),
                );
            }
        } else if el.namespace == XmlNamespace::Wml
            && matches!(
                el.local_name.as_ref(),
                "customXml" | "smartTag" | "sdtContent"
            )
        {
            unwrap_wml_elements(
                &el.children,
                ctx,
                depth + 1,
                cur_rev,
                allow_del_text,
                el_scope.as_ref(),
            );
        }
    }
}

pub(super) fn unwrap_revision_wrapper(
    el: &OoxmlElement,
    rev_kind: RevisionKind,
    ctx: &mut UnwrapCtx<'_>,
    depth: usize,
    cur_rev: Option<&(RevisionKind, Option<String>)>,
    allow_del_text: bool,
    scope: &MceScope,
) {
    let is_ins_like = matches!(rev_kind, RevisionKind::Insertion | RevisionKind::MoveTo);
    match ctx.mode {
        MarkupViewMode::NoMarkup => {
            if is_ins_like {
                unwrap_wml_elements(&el.children, ctx, depth + 1, None, false, scope);
            }
        }
        MarkupViewMode::Original => {
            if !is_ins_like {
                unwrap_wml_elements(&el.children, ctx, depth + 1, None, true, scope);
            }
        }
        MarkupViewMode::SimpleMarkup => {
            let visible =
                ctx.filter.show_insertions_deletions && rev_author_visible(el, ctx.filter);
            if is_ins_like {
                let next_rev = if visible {
                    Some((rev_kind, elem_author_opt(el).map(str::to_owned)))
                } else {
                    cur_rev.cloned()
                };
                unwrap_wml_elements(
                    &el.children,
                    ctx,
                    depth + 1,
                    next_rev.as_ref(),
                    false,
                    scope,
                );
            } else if visible {
                ctx.hidden_simple_del_authors
                    .push((ctx.out.len(), elem_author_opt(el).map(str::to_owned)));
            }
        }
        MarkupViewMode::AllMarkup => {
            let visible =
                ctx.filter.show_insertions_deletions && rev_author_visible(el, ctx.filter);
            if is_ins_like {
                let next_rev = if visible {
                    Some((rev_kind, elem_author_opt(el).map(str::to_owned)))
                } else {
                    cur_rev.cloned()
                };
                unwrap_wml_elements(
                    &el.children,
                    ctx,
                    depth + 1,
                    next_rev.as_ref(),
                    allow_del_text,
                    scope,
                );
            } else if visible {
                let next_rev = (rev_kind, elem_author_opt(el).map(str::to_owned));
                unwrap_wml_elements(&el.children, ctx, depth + 1, Some(&next_rev), true, scope);
            }
        }
    }
}

pub(super) fn derive_max_col_count(raw_rows: &[RawRow], mode: MarkupViewMode) -> usize {
    let mut max_cols = 1usize;
    for row in raw_rows {
        let tr_pr = effective_tr_pr_for_mode(row.tr_pr.as_deref(), mode);
        let before = read_grid_skip(tr_pr, "gridBefore");
        let after = read_grid_skip(tr_pr, "gridAfter");
        let mut sum = before;
        for tc in &row.cells {
            let tc_pr = effective_tc_pr_for_mode(find_wml_child(&tc.elem, "tcPr"), mode);
            sum = sum.saturating_add(read_raw_grid_span(tc_pr));
        }
        max_cols = max_cols.max(sum.saturating_add(after));
    }
    max_cols
}

pub(super) fn build_parsed_rows(
    part_id: &PartId,
    raw_rows: &[RawRow],
    col_count: usize,
    ctx: &RowBuildCtx<'_>,
) -> Vec<ParsedRow> {
    let row_count = raw_rows.len();
    let mut parsed_rows = Vec::with_capacity(row_count);
    for (r_idx, raw) in raw_rows.iter().enumerate() {
        let tr_pr = effective_tr_pr_for_mode(raw.tr_pr.as_deref(), ctx.mode);
        let tbl_pr_ex = effective_tbl_pr_ex_for_mode(raw.tbl_pr_ex.as_deref(), ctx.mode);
        let is_tbl_header = read_tr_flag(tr_pr, "tblHeader");
        let cant_split = read_tr_flag(tr_pr, "cantSplit");
        let height_spec = read_row_height(tr_pr);
        let grid_before = read_grid_skip(tr_pr, "gridBefore").min(col_count);
        let grid_after = read_grid_skip(tr_pr, "gridAfter").min(col_count);
        let w_before = tr_pr
            .and_then(|p| find_wml_child(p, "wBefore"))
            .map_or(TblWidth::Auto, parse_width_elem);
        let w_after = tr_pr
            .and_then(|p| find_wml_child(p, "wAfter"))
            .map_or(TblWidth::Auto, parse_width_elem);
        let row_ex_spacing = tbl_pr_ex
            .and_then(|ex| find_wml_child(ex, "tblCellSpacing"))
            .and_then(parse_cell_spacing_elem);
        let row_spacing = tr_pr
            .and_then(|p| find_wml_child(p, "tblCellSpacing"))
            .and_then(parse_cell_spacing_elem);
        let cell_spacing_pt = row_spacing
            .or(row_ex_spacing)
            .unwrap_or(ctx.table_cell_spacing_pt);
        let row_ex_borders = tbl_pr_ex.and_then(|ex| {
            super::super::cell_style::resolve_tbl_pr_ex_borders(
                ex,
                ctx.table_borders,
                ctx.cascade.theme(),
            )
        });
        let row_ex_margins = tbl_pr_ex
            .and_then(|ex| find_wml_child(ex, "tblCellMar"))
            .map(parse_margin_container);
        let row_ex_shd = tbl_pr_ex
            .and_then(|ex| find_wml_child(ex, "shd"))
            .map(|s| super::super::cell_style::resolve_shd_elem_full(s, ctx.cascade.theme()))
            .unwrap_or((None, None));

        let mut col_cursor = grid_before;
        let mut cells = Vec::with_capacity(raw.cells.len());
        for raw_tc in &raw.cells {
            let rem = col_count.saturating_sub(col_cursor);
            if rem == 0 {
                break;
            }
            let cell = build_parsed_cell(
                part_id,
                raw_tc,
                raw,
                (r_idx, row_count, col_cursor, col_count, rem),
                (tr_pr, row_ex_margins, row_ex_shd),
                ctx,
            );
            col_cursor += cell.grid_span;
            cells.push(cell);
        }
        raise_row_top_margins(&mut cells);
        parsed_rows.push(ParsedRow {
            node_id: raw.elem.id,
            is_tbl_header,
            cant_split,
            height_spec,
            cell_spacing_pt,
            grid_before,
            grid_after,
            w_before,
            w_after,
            row_ex_borders,
            cells,
            change_bar_author: raw.change_bar_author,
        });
    }
    parsed_rows
}

pub(super) fn build_parsed_cell(
    part_id: &PartId,
    raw_tc: &RawCell,
    raw_row: &RawRow,
    pos: (usize, usize, usize, usize, usize),
    row_style: RowStyleTuple<'_>,
    ctx: &RowBuildCtx<'_>,
) -> ParsedCell {
    let (r_idx, row_count, col_cursor, col_count, rem) = pos;
    let (tr_pr, row_ex_margins, row_ex_shd) = row_style;
    let raw_tc_pr_arc = find_wml_child_arc(&raw_tc.elem, "tcPr");
    let tc_pr_arc = effective_tc_pr_for_mode_arc(raw_tc_pr_arc.as_ref(), ctx.mode);
    let tc_pr = tc_pr_arc.as_deref();
    let grid_span = read_raw_grid_span(tc_pr).clamp(1, rem);
    let regions = super::super::cell_style::active_table_conditions(
        super::super::cell_style::ConditionInput {
            look: ctx.tbl_look,
            row_index: r_idx,
            row_count,
            col_start: col_cursor,
            grid_span,
            col_count,
            tr_pr,
            tc_pr,
        },
    );
    let margins = super::super::cell_style::resolve_cell_margins(
        ctx.base_margins,
        row_ex_margins,
        tc_pr,
        &regions,
        ctx.style_chain,
    );
    let (shading, shading_pattern) = super::super::cell_style::resolve_cell_shading_full(
        ctx.table_shd,
        row_ex_shd,
        tc_pr,
        &regions,
        ctx.style_chain,
        ctx.cascade.theme(),
    );
    let v_align = super::super::cell_style::resolve_cell_valign(tc_pr, &regions, ctx.style_chain);
    let text_direction =
        super::super::cell_style::resolve_cell_text_direction(tc_pr, &regions, ctx.style_chain);
    let no_wrap = tc_pr.is_some_and(|p| find_wml_child(p, "noWrap").is_some());
    let fit_text =
        super::super::cell_style::resolve_cell_flag(tc_pr, "tcFitText", &regions, ctx.style_chain);
    let hide_mark =
        super::super::cell_style::resolve_cell_flag(tc_pr, "hideMark", &regions, ctx.style_chain);
    let borders = super::super::borders::CellBorderBox::default();
    let preferred_w = tc_pr
        .and_then(|p| find_wml_child(p, "tcW"))
        .map_or(TblWidth::Auto, parse_width_elem);
    let raw_blocks = walk_table_cell_blocks_with_scope_for_mode(
        part_id,
        &raw_tc.elem,
        ctx.mode,
        ctx.filter,
        &raw_tc.mce_scope,
    );
    let enclosing_rev = raw_tc
        .enclosing_rev
        .clone()
        .or_else(|| raw_row.row_rev.clone());
    let allow_del_text = raw_tc.allow_del_text || raw_row.allow_del_text;
    let mut cell_cb = detect_pr_change_author(
        raw_tc_pr_arc.as_deref(),
        "tcPrChange",
        ctx.mode,
        ctx.filter,
        ctx.catalog,
    );
    if cell_cb.is_none()
        && matches!(
            ctx.mode,
            MarkupViewMode::AllMarkup | MarkupViewMode::SimpleMarkup
        )
        && let Some((_, auth)) = &raw_tc.enclosing_rev
    {
        cell_cb = Some(ctx.catalog.color_for_author(auth.as_deref().unwrap_or("")));
    }

    let vmerge_kind = raw_tc.vmerge_override.unwrap_or_else(|| read_vmerge(tc_pr));

    ParsedCell {
        node_id: raw_tc.elem.id,
        tc_pr: tc_pr_arc,
        col_start: col_cursor,
        grid_span,
        row_span: 1,
        vmerge_end_row: r_idx,
        is_vmerge_continue: false,
        vmerge_anchor: None,
        preferred_w,
        regions,
        margins,
        shading,
        shading_pattern,
        v_align,
        text_direction,
        no_wrap,
        fit_text,
        hide_mark,
        borders,
        raw_blocks,
        enclosing_rev,
        allow_del_text,
        change_bar_author: cell_cb,
        cell_rev_decoration: raw_tc.cell_rev_decoration,
        vmerge_kind,
    }
}

pub(super) fn raise_row_top_margins(cells: &mut [ParsedCell]) {
    let mut max_top = 0.0_f64;
    for c in cells.iter() {
        max_top = max_top.max(c.margins.top);
    }
    for c in cells.iter_mut() {
        if c.margins.top < max_top {
            c.margins.top = max_top;
        }
    }
}
