//! MS Word table grid solver, horizontal/vertical cell merging, conditional table
//! style resolution, weighted border conflict precedence, and multi-page row pagination.

use std::collections::BTreeMap;

use rocx_contracts::{HyphenationSettings, NodeId};
use rocx_fonts::TextMeasurer;
use rocx_proof::HyphenatorRegistry;
use rocx_store::OoxmlPackage;

use crate::cascade::StyleCascade;
use crate::compat::CompatibilityProfile;
use crate::fields::{FieldSettlementState, PackageMetadata};
use crate::line_break::{LayoutOptions, ProofChunkSpec, SectionSpec, StyleCatalogMeta};
use crate::notes::ResolvedNoteMarks;
use crate::numbering::NumberingResolver;
use crate::theme::ThemeCatalog;
use crate::walker::{MarkupCatalog, ParaCommentSpan, StoryTable};

const MAX_TABLE_COLS: usize = 63;
const MAX_TABLE_ROWS: usize = 16_384;
const MAX_TABLE_CELLS: usize = 65_536;
const MIN_COLUMN_PT: f64 = 1.0;

pub(super) fn ordered_pair(a: f64, b: f64) -> (f64, f64) {
    if a <= b { (a, b) } else { (b, a) }
}

/// Shared pass-level services threaded from `line_break::run_layout_pass` into table preparation.
pub(crate) struct TablePassServices<'a> {
    pub(crate) pkg: &'a OoxmlPackage,
    pub(crate) compat: &'a CompatibilityProfile,
    pub(crate) cascade: &'a StyleCascade,
    pub(crate) metadata: &'a PackageMetadata,
    pub(crate) measurer: &'a dyn TextMeasurer,
    pub(crate) options: &'a LayoutOptions<'a>,
    pub(crate) markup_catalog: &'a MarkupCatalog,
    pub(crate) style_meta: &'a StyleCatalogMeta,
    pub(crate) theme: &'a ThemeCatalog,
    pub(crate) bibliography: &'a rocx_store::BibliographyStore,
    pub(crate) hyphenation: HyphenationSettings,
    pub(crate) hyphenators: &'a HyphenatorRegistry,
    pub(crate) package_byte_size: Option<u64>,
    pub(crate) prev_settlement: &'a FieldSettlementState,
    pub(crate) note_marks: Option<&'a ResolvedNoteMarks>,
    pub(crate) active_note_id: Option<(bool, i32)>,
    pub(crate) is_pass_two: bool,
    pub(crate) section_index: usize,
    pub(crate) section_spec: &'a SectionSpec,
    pub(crate) numbering: &'a mut NumberingResolver,
    pub(crate) seq_counters: &'a mut BTreeMap<String, u32>,
    pub(crate) field_runtime: &'a mut crate::fields::FieldEvalRuntime,
    pub(crate) proof_chunks: &'a mut Vec<(NodeId, Vec<ProofChunkSpec>)>,
}

pub(crate) use grid::collect_table_cells_with_scope_for_scan;
pub(crate) use row_pagination::{
    PreparedTable, paginate_table_across_pages, prepare_table_for_pass,
};

mod grid {
    use std::sync::Arc;

    use rocx_contracts::{
        AuthorColorIndex, MarkupFilter, MarkupViewMode, NodeId, PartId, RevisionDecoration,
        RevisionKind, Twips,
    };
    use rocx_store::{
        MAX_MCE_DEPTH, MceContext, MceScope, NodeKind, OoxmlElement, OoxmlNode, TableStyleRegion,
        XmlNamespace, project_table_cell_for_markup_mode,
    };

    use super::{
        MAX_TABLE_CELLS, MAX_TABLE_COLS, MAX_TABLE_ROWS, MIN_COLUMN_PT, TablePassServices,
    };
    use crate::cascade::{
        PartialMarginsPt, StyleCascade, TableLookFlags, effective_p_pr_for_mode,
        effective_tbl_grid_for_mode, effective_tbl_pr_ex_for_mode, effective_tbl_pr_for_mode,
        effective_tc_pr_for_mode, effective_tc_pr_for_mode_arc, effective_tr_pr_for_mode,
        last_wml_child, on_off_str, parse_margin_container, parse_twips_measure,
    };
    use crate::limits::MAX_PARAGRAPH_SPACING_PT;
    use crate::line_break::{attr_twips_f64, find_wml_child, wml_attr};
    use crate::theme::RgbColor;
    use crate::walker::{
        MarkupCatalog, StoryBlock, StoryTable, block_revision_kind, elem_author_opt,
        rev_author_visible, walk_table_cell_blocks_with_scope_for_mode,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum TableAlign {
        Left,
        Center,
        Right,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(super) enum TblWidth {
        Auto,
        Dxa(f64),
        Pct(f64),
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(super) struct CellMargins {
        pub(super) top: f64,
        pub(super) left: f64,
        pub(super) bottom: f64,
        pub(super) right: f64,
    }

    impl Default for CellMargins {
        fn default() -> Self {
            Self {
                top: 0.0,
                left: 0.5,
                bottom: 0.0,
                right: 0.5,
            }
        }
    }

    impl CellMargins {
        pub(super) fn apply_partial(&mut self, p: PartialMarginsPt) {
            if let Some(v) = p.top {
                self.top = v;
            }
            if let Some(v) = p.left {
                self.left = v;
            }
            if let Some(v) = p.bottom {
                self.bottom = v;
            }
            if let Some(v) = p.right {
                self.right = v;
            }
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum VMergeKind {
        Restart,
        Continue,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(super) enum RowHeightSpec {
        Auto,
        AtLeast(f64),
        Exact(f64),
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum CellVAlign {
        Top,
        Center,
        Bottom,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum FloatHorzAnchor {
        Text,
        Margin,
        Page,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum FloatVertAnchor {
        Text,
        Margin,
        Page,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum FloatXSpec {
        Left,
        Center,
        Right,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum FloatYSpec {
        Inline,
        Top,
        Center,
        Bottom,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    pub(super) struct TableFloatSpec {
        pub(super) horz_anchor: FloatHorzAnchor,
        pub(super) vert_anchor: FloatVertAnchor,
        pub(super) x_spec: Option<FloatXSpec>,
        pub(super) x_pt: f64,
        pub(super) y_spec: Option<FloatYSpec>,
        pub(super) y_pt: f64,
        pub(super) left_from_text_pt: f64,
        pub(super) right_from_text_pt: f64,
        pub(super) top_from_text_pt: f64,
        pub(super) bottom_from_text_pt: f64,
        pub(super) overlap_never: bool,
    }

    #[derive(Debug, Clone)]
    pub(super) struct ParsedCell {
        pub(super) node_id: NodeId,
        pub(super) tc_pr: Option<Arc<OoxmlElement>>,
        pub(super) col_start: usize,
        pub(super) grid_span: usize,
        pub(super) row_span: usize,
        pub(super) vmerge_end_row: usize,
        pub(super) is_vmerge_continue: bool,
        pub(super) vmerge_anchor: Option<(usize, usize)>,
        pub(super) preferred_w: TblWidth,
        pub(super) regions: Vec<TableStyleRegion>,
        pub(super) margins: CellMargins,
        pub(super) shading: Option<RgbColor>,
        pub(super) shading_pattern: Option<crate::model::ShadingPatternSpec>,
        pub(super) v_align: CellVAlign,
        pub(super) text_direction: rocx_fonts::TextDirection,
        pub(super) no_wrap: bool,
        pub(super) fit_text: bool,
        pub(super) hide_mark: bool,
        pub(super) borders: super::borders::CellBorderBox,
        pub(super) raw_blocks: Vec<StoryBlock>,
        pub(super) enclosing_rev: Option<(RevisionKind, Option<String>)>,
        pub(super) allow_del_text: bool,
        pub(super) change_bar_author: Option<AuthorColorIndex>,
        pub(super) cell_rev_decoration: Option<RevisionDecoration>,
        pub(super) vmerge_kind: Option<VMergeKind>,
    }

    #[derive(Debug, Clone)]
    pub(super) struct ParsedRow {
        pub(super) node_id: NodeId,
        pub(super) is_tbl_header: bool,
        pub(super) cant_split: bool,
        pub(super) height_spec: RowHeightSpec,
        pub(super) cell_spacing_pt: f64,
        pub(super) grid_before: usize,
        pub(super) grid_after: usize,
        pub(super) w_before: TblWidth,
        pub(super) w_after: TblWidth,
        pub(super) row_ex_borders: Option<super::borders::TableBorderBox>,
        pub(super) cells: Vec<ParsedCell>,
        pub(super) change_bar_author: Option<AuthorColorIndex>,
    }

    #[derive(Debug, Clone)]
    pub(super) struct ParsedTable {
        pub(super) node_id: NodeId,
        pub(super) part_id: PartId,
        pub(super) table_style_id: Option<String>,
        pub(super) tbl_w: TblWidth,
        pub(super) is_fixed_layout: bool,
        pub(super) bidi_visual: bool,
        pub(super) align: TableAlign,
        pub(super) indent_pt: f64,
        pub(super) cell_spacing_pt: f64,
        pub(super) caption: Option<Arc<str>>,
        pub(super) description: Option<Arc<str>>,
        pub(super) float_spec: Option<TableFloatSpec>,
        pub(super) col_count: usize,
        pub(super) grid_cols_pt: Vec<f64>,
        pub(super) table_borders: super::borders::TableBorderBox,
        pub(super) rows: Vec<ParsedRow>,
        pub(super) slot_map: Vec<Vec<Option<(usize, usize)>>>,
        pub(super) table_change_bar_author: Option<AuthorColorIndex>,
        pub(super) use_single_border_for_contiguous_cells: bool,
    }

    pub(super) fn parse_table_structure(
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
        let base_margins = super::cell_style::resolve_table_margins(tbl_pr, &style_chain);
        let table_shd = super::cell_style::resolve_table_shading(tbl_pr, &style_chain, cascade);
        let table_borders =
            super::cell_style::resolve_table_base_borders(tbl_pr, &style_chain, cascade.theme());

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

    struct RowBuildCtx<'a> {
        tbl_look: TableLookFlags,
        base_margins: CellMargins,
        table_cell_spacing_pt: f64,
        table_shd: (Option<RgbColor>, Option<crate::model::ShadingPatternSpec>),
        table_borders: &'a super::borders::TableBorderBox,
        style_chain: &'a [(
            &'a rocx_store::StyleDefinition,
            &'a crate::cascade::StyleTableMargins,
        )],
        cascade: &'a StyleCascade,
        mode: MarkupViewMode,
        filter: &'a MarkupFilter,
        catalog: &'a MarkupCatalog,
    }

    struct RawCell {
        elem: Arc<OoxmlElement>,
        mce_scope: MceScope,
        enclosing_rev: Option<(RevisionKind, Option<String>)>,
        allow_del_text: bool,
        cell_rev_decoration: Option<RevisionDecoration>,
        vmerge_override: Option<Option<VMergeKind>>,
    }

    struct RawRow {
        elem: Arc<OoxmlElement>,
        tr_pr: Option<Arc<OoxmlElement>>,
        tbl_pr_ex: Option<Arc<OoxmlElement>>,
        cells: Vec<RawCell>,
        row_rev: Option<(RevisionKind, Option<String>)>,
        allow_del_text: bool,
        change_bar_author: Option<AuthorColorIndex>,
    }

    struct UnwrappedElem {
        elem: Arc<OoxmlElement>,
        mce_scope: MceScope,
        enclosing_rev: Option<(RevisionKind, Option<String>)>,
        allow_del_text: bool,
    }

    struct UnwrapCtx<'a> {
        target_kind: NodeKind,
        target_local: &'a str,
        mode: MarkupViewMode,
        filter: &'a MarkupFilter,
        out: Vec<UnwrappedElem>,
        hidden_simple_del_authors: Vec<(usize, Option<String>)>,
    }

    fn detect_pr_change_author(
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

    fn detect_table_change_bar_author(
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

    fn is_row_marker_visible_for_scan(
        tr_pr: Option<&OoxmlElement>,
        mode: MarkupViewMode,
        filter: &MarkupFilter,
    ) -> bool {
        let tr_del = tr_pr.and_then(|p| find_wml_child(p, "del"));
        let tr_ins = tr_pr.and_then(|p| find_wml_child(p, "ins"));
        match mode {
            MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => tr_del.is_none(),
            MarkupViewMode::Original => tr_ins.is_none(),
            MarkupViewMode::AllMarkup => tr_del
                .is_none_or(|d| filter.show_insertions_deletions && rev_author_visible(d, filter)),
        }
    }

    struct RowRevInput<'a> {
        tr_pr: Option<&'a OoxmlElement>,
        tbl_pr_ex: Option<&'a OoxmlElement>,
        wrapper_rev: Option<(RevisionKind, Option<String>)>,
        wrapper_allow_del: bool,
        story_rev: Option<&'a (RevisionKind, Option<String>)>,
        story_allow_del: bool,
        mode: MarkupViewMode,
        filter: &'a MarkupFilter,
        catalog: &'a MarkupCatalog,
    }

    enum RowRevOutcome {
        Keep {
            row_rev: Option<(RevisionKind, Option<String>)>,
            allow_del_text: bool,
            change_bar_author: Option<AuthorColorIndex>,
        },
        Skip {
            hidden_simple_del_author: Option<Option<String>>,
        },
    }

    fn resolve_row_revision_state(inp: RowRevInput<'_>) -> RowRevOutcome {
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
                    allow_del_text: inp.wrapper_allow_del
                        || inp.story_allow_del
                        || tr_del.is_some(),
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

    fn resolve_simple_kept_row(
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

    fn resolve_all_markup_row(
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

    fn collect_raw_rows(
        story: &StoryTable,
        mode: MarkupViewMode,
        filter: &MarkupFilter,
        catalog: &MarkupCatalog,
    ) -> Vec<RawRow> {
        let mut row_ctx = UnwrapCtx {
            target_kind: NodeKind::TableRow,
            target_local: "tr",
            mode,
            filter,
            out: Vec::new(),
            hidden_simple_del_authors: Vec::new(),
        };
        unwrap_wml_elements(
            &story.element.children,
            &mut row_ctx,
            0,
            None,
            false,
            &story.mce_scope,
        );

        let mut hidden_del_markers: Vec<(usize, Option<String>)> = Vec::new();
        let mut hidden_cursor = 0usize;
        let mut out = Vec::new();
        let mut total_cells = 0usize;

        for (raw_idx, wrapped_tr) in row_ctx.out.into_iter().take(MAX_TABLE_ROWS).enumerate() {
            while let Some((h_pos, h_auth)) = row_ctx.hidden_simple_del_authors.get(hidden_cursor)
                && *h_pos <= raw_idx
            {
                hidden_del_markers.push((out.len(), h_auth.clone()));
                hidden_cursor += 1;
            }
            let tr = wrapped_tr.elem;
            let tr_pr = find_wml_child_arc(&tr, "trPr");
            let tbl_pr_ex = find_wml_child_arc(&tr, "tblPrEx");

            let (row_rev, allow_del_text, mut change_bar_author) =
                match resolve_row_revision_state(RowRevInput {
                    tr_pr: tr_pr.as_deref(),
                    tbl_pr_ex: tbl_pr_ex.as_deref(),
                    wrapper_rev: wrapped_tr.enclosing_rev,
                    wrapper_allow_del: wrapped_tr.allow_del_text,
                    story_rev: story.enclosing_block_rev.as_ref(),
                    story_allow_del: story.block_allow_del_text,
                    mode,
                    filter,
                    catalog,
                }) {
                    RowRevOutcome::Keep {
                        row_rev,
                        allow_del_text,
                        change_bar_author,
                    } => (row_rev, allow_del_text, change_bar_author),
                    RowRevOutcome::Skip {
                        hidden_simple_del_author,
                    } => {
                        if let Some(auth) = hidden_simple_del_author {
                            hidden_del_markers.push((out.len(), auth));
                        }
                        continue;
                    }
                };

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
                row_rev.as_ref(),
                allow_del_text,
                &wrapped_tr.mce_scope,
            );
            total_cells = total_cells.saturating_add(cell_ctx.out.len());
            if total_cells > MAX_TABLE_CELLS {
                break;
            }
            if let Some((_, auth)) = cell_ctx.hidden_simple_del_authors.first() {
                change_bar_author
                    .get_or_insert_with(|| catalog.color_for_author(auth.as_deref().unwrap_or("")));
            }
            let mut cells = Vec::with_capacity(cell_ctx.out.len());
            for c in cell_ctx.out {
                let raw_tc_pr = find_wml_child_arc(&c.elem, "tcPr");
                let proj = project_table_cell_for_markup_mode(raw_tc_pr.as_deref(), mode, filter);
                if let Some(cb_auth) = proj.change_bar_author.as_deref() {
                    change_bar_author.get_or_insert_with(|| catalog.color_for_author(cb_auth));
                }
                if !proj.include_cell {
                    continue;
                }
                let cell_rev_decoration = proj.revision_kind.map(|kind| RevisionDecoration {
                    kind,
                    author_color: catalog
                        .color_for_author(proj.revision_author.as_deref().unwrap_or("")),
                });
                let enclosing_rev = if matches!(
                    proj.revision_kind,
                    Some(RevisionKind::TableCellInsert | RevisionKind::TableCellDelete)
                ) {
                    proj.revision_kind.map(|k| (k, proj.revision_author.clone())).or(c.enclosing_rev)
                } else {
                    c.enclosing_rev
                };
                let vmerge_override = proj.use_vmerge_orig.then(|| {
                    proj.vmerge_orig.as_deref().map(|val| match val {
                        "restart" | "rest" => VMergeKind::Restart,
                        _ => VMergeKind::Continue,
                    })
                });
                cells.push(RawCell {
                    elem: c.elem,
                    mce_scope: c.mce_scope,
                    enclosing_rev,
                    allow_del_text: c.allow_del_text || proj.allow_del_text,
                    cell_rev_decoration,
                    vmerge_override,
                });
            }
            out.push(RawRow {
                elem: tr,
                tr_pr,
                tbl_pr_ex,
                cells,
                row_rev,
                allow_del_text,
                change_bar_author,
            });
        }
        while let Some((_, h_auth)) = row_ctx.hidden_simple_del_authors.get(hidden_cursor) {
            hidden_del_markers.push((out.len(), h_auth.clone()));
            hidden_cursor += 1;
        }
        if !out.is_empty() {
            for (pos, auth) in hidden_del_markers {
                let target_idx = pos.min(out.len() - 1);
                out[target_idx]
                    .change_bar_author
                    .get_or_insert_with(|| catalog.color_for_author(auth.as_deref().unwrap_or("")));
            }
        }
        out
    }

    fn unwrap_wml_elements(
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

    fn unwrap_revision_wrapper(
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

    fn derive_max_col_count(raw_rows: &[RawRow], mode: MarkupViewMode) -> usize {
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

    fn build_parsed_rows(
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
            let row_ex_borders = tbl_pr_ex
                .and_then(|ex| {
                    super::cell_style::resolve_tbl_pr_ex_borders(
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
                .map(|s| super::cell_style::resolve_shd_elem_full(s, ctx.cascade.theme()))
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

    type RowStyleTuple<'a> = (
        Option<&'a OoxmlElement>,
        Option<PartialMarginsPt>,
        (Option<RgbColor>, Option<crate::model::ShadingPatternSpec>),
    );

    fn build_parsed_cell(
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
        let regions =
            super::cell_style::active_table_conditions(super::cell_style::ConditionInput {
                look: ctx.tbl_look,
                row_index: r_idx,
                row_count,
                col_start: col_cursor,
                grid_span,
                col_count,
                tr_pr,
                tc_pr,
            });
        let margins = super::cell_style::resolve_cell_margins(
            ctx.base_margins,
            row_ex_margins,
            tc_pr,
            &regions,
            ctx.style_chain,
        );
        let (shading, shading_pattern) = super::cell_style::resolve_cell_shading_full(
            ctx.table_shd,
            row_ex_shd,
            tc_pr,
            &regions,
            ctx.style_chain,
            ctx.cascade.theme(),
        );
        let v_align = super::cell_style::resolve_cell_valign(tc_pr, &regions, ctx.style_chain);
        let text_direction =
            super::cell_style::resolve_cell_text_direction(tc_pr, &regions, ctx.style_chain);
        let no_wrap = tc_pr.is_some_and(|p| find_wml_child(p, "noWrap").is_some());
        let fit_text =
            super::cell_style::resolve_cell_flag(tc_pr, "tcFitText", &regions, ctx.style_chain);
        let hide_mark =
            super::cell_style::resolve_cell_flag(tc_pr, "hideMark", &regions, ctx.style_chain);
        let borders = super::borders::CellBorderBox::default();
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

        let vmerge_kind = raw_tc
            .vmerge_override
            .unwrap_or_else(|| read_vmerge(tc_pr));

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

    fn raise_row_top_margins(cells: &mut [ParsedCell]) {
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

    pub(super) fn resolve_vmerge_groups(
        rows: &mut [ParsedRow],
        col_count: usize,
    ) -> Vec<Vec<Option<(usize, usize)>>> {
        let mut slot_map: Vec<Vec<Option<(usize, usize)>>> =
            vec![vec![None; col_count]; rows.len()];

        for r in 0..rows.len() {
            for ci in 0..rows[r].cells.len() {
                let col_start = rows[r].cells[ci].col_start;
                let grid_span = rows[r].cells[ci].grid_span;
                let vm = rows[r].cells[ci].vmerge_kind;

                let mut merged_anchor: Option<(usize, usize)> = None;
                if vm == Some(VMergeKind::Continue)
                    && r > 0
                    && let Some((ar, ac)) = slot_map[r - 1].get(col_start).copied().flatten()
                {
                    let anchor = &rows[ar].cells[ac];
                    if anchor.col_start == col_start && anchor.grid_span == grid_span {
                        merged_anchor = Some((ar, ac));
                    }
                }

                if let Some((ar, ac)) = merged_anchor {
                    rows[r].cells[ci].is_vmerge_continue = true;
                    rows[r].cells[ci].vmerge_anchor = Some((ar, ac));
                    rows[ar].cells[ac].vmerge_end_row = r;
                    rows[ar].cells[ac].row_span = r - ar + 1;
                    for slot in slot_map[r].iter_mut().skip(col_start).take(grid_span) {
                        *slot = Some((ar, ac));
                    }
                } else {
                    for slot in slot_map[r].iter_mut().skip(col_start).take(grid_span) {
                        *slot = Some((r, ci));
                    }
                }
            }
        }

        slot_map
    }

    fn resolve_all_cell_borders(
        rows: &mut [ParsedRow],
        slot_map: &[Vec<Option<(usize, usize)>>],
        col_count: usize,
        style_chain: &[(
            &rocx_store::StyleDefinition,
            &crate::cascade::StyleTableMargins,
        )],
        theme: &crate::theme::ThemeCatalog,
    ) {
        let row_count = rows.len();
        for r_idx in 0..row_count {
            let cell_count = rows[r_idx].cells.len();
            for c_idx in 0..cell_count {
                let tc_pr = rows[r_idx].cells[c_idx].tc_pr.clone();
                let regions = rows[r_idx].cells[c_idx].regions.clone();
                let col_start = rows[r_idx].cells[c_idx].col_start;
                let grid_span = rows[r_idx].cells[c_idx].grid_span;
                let vmerge_end_row = rows[r_idx].cells[c_idx].vmerge_end_row;
                let mut bounds_by_reg = Vec::with_capacity(regions.len());
                for &reg in &regions {
                    let bounds = compute_region_bounds(
                        rows,
                        slot_map,
                        col_count,
                        (r_idx, vmerge_end_row, col_start, grid_span),
                        reg,
                    );
                    bounds_by_reg.push((reg, bounds));
                }
                let resolved = super::cell_style::resolve_cell_border_box(
                    tc_pr.as_deref(),
                    &bounds_by_reg,
                    style_chain,
                    theme,
                );
                rows[r_idx].cells[c_idx].borders = resolved;
            }
        }
    }

    fn compute_region_bounds(
        rows: &[ParsedRow],
        slot_map: &[Vec<Option<(usize, usize)>>],
        col_count: usize,
        span: (usize, usize, usize, usize),
        reg: rocx_store::TableStyleRegion,
    ) -> super::cell_style::RegionBoundaryFlags {
        let (r_idx, end_r, col_start, grid_span) = span;
        let col_end = col_start + grid_span;
        let top_outer = r_idx == 0
            || !(col_start..col_end).all(|c| slot_has_region(rows, slot_map, r_idx - 1, c, reg));
        let bottom_outer = end_r + 1 >= rows.len()
            || !(col_start..col_end).all(|c| slot_has_region(rows, slot_map, end_r + 1, c, reg));
        let left_outer = col_start == 0
            || !(r_idx..=end_r).all(|r| slot_has_region(rows, slot_map, r, col_start - 1, reg));
        let right_outer = col_end >= col_count
            || !(r_idx..=end_r).all(|r| slot_has_region(rows, slot_map, r, col_end, reg));
        super::cell_style::RegionBoundaryFlags {
            top_outer,
            bottom_outer,
            left_outer,
            right_outer,
        }
    }

    fn slot_has_region(
        rows: &[ParsedRow],
        slot_map: &[Vec<Option<(usize, usize)>>],
        r: usize,
        c: usize,
        reg: rocx_store::TableStyleRegion,
    ) -> bool {
        let Some((ar, ac)) = slot_map
            .get(r)
            .and_then(|row| row.get(c))
            .copied()
            .flatten()
        else {
            return false;
        };
        rows[ar].cells[ac].regions.contains(&reg)
    }

    fn propagate_vmerge_bottom_borders(rows: &mut [ParsedRow]) {
        // Propagate explicit bottom border from final vMerge continue cell onto anchor's bottom.
        for r in 0..rows.len() {
            for ci in 0..rows[r].cells.len() {
                if rows[r].cells[ci].is_vmerge_continue {
                    continue;
                }
                let end_r = rows[r].cells[ci].vmerge_end_row;
                if end_r > r {
                    let col_start = rows[r].cells[ci].col_start;
                    let tail_bottom = rows[end_r]
                        .cells
                        .iter()
                        .find(|c| c.col_start == col_start && c.vmerge_anchor == Some((r, ci)))
                        .map(|c| c.borders.bottom.clone());
                    if let Some(bot) = tail_bottom
                        && let Some(tail_owner) = bot.owner()
                        && rows[r].cells[ci]
                            .borders
                            .bottom
                            .owner()
                            .is_none_or(|ao| tail_owner >= ao)
                    {
                        rows[r].cells[ci].borders.bottom = bot;
                    }
                }
            }
        }
    }

    pub(super) fn solve_column_widths(
        parsed: &ParsedTable,
        cell_min_max: &[Vec<(f64, f64)>],
        container_width: f64,
        compat: &crate::compat::CompatibilityProfile,
    ) -> (Vec<f64>, f64) {
        let col_count = parsed.col_count.max(1);
        let avail_after_indent = match parsed.align {
            TableAlign::Left => {
                (container_width - parsed.indent_pt.max(0.0)).max(MIN_COLUMN_PT * col_count as f64)
            }
            TableAlign::Center | TableAlign::Right => container_width,
        };
        let target_w = match parsed.tbl_w {
            TblWidth::Dxa(pt) if pt > 0.0 => Some(pt),
            TblWidth::Pct(frac) if frac > 0.0 => Some(container_width * frac),
            _ => None,
        };

        let mut base_widths = Vec::with_capacity(col_count);
        for c in 0..col_count {
            let gw = parsed.grid_cols_pt.get(c).copied().unwrap_or(0.0);
            base_widths.push(gw);
        }

        let autofit_first_fixed = compat.applies(
            crate::compat::CompatibilityRule::AutofitToFirstFixedWidthCell,
        );
        let do_not_autofit_constrained = compat.applies(
            crate::compat::CompatibilityRule::DoNotAutofitConstrainedTables,
        );
        let pref_cols = collect_preferred_column_widths(
            parsed,
            target_w.unwrap_or(container_width),
            &base_widths,
            autofit_first_fixed,
        );

        let widths = if parsed.is_fixed_layout {
            solve_fixed_widths(&base_widths, &pref_cols, target_w, avail_after_indent)
        } else {
            solve_autofit_widths(
                parsed,
                cell_min_max,
                &base_widths,
                &pref_cols,
                target_w,
                avail_after_indent,
                (autofit_first_fixed, do_not_autofit_constrained),
            )
        };

        let total_w: f64 = widths.iter().sum();
        let x0_offset = match (parsed.bidi_visual, parsed.align) {
            (false, TableAlign::Left) => parsed.indent_pt,
            (true, TableAlign::Left) => container_width - total_w - parsed.indent_pt,
            (_, TableAlign::Center) => (container_width - total_w) * 0.5,
            (false, TableAlign::Right) => container_width - total_w,
            (true, TableAlign::Right) => 0.0,
        };
        (widths, x0_offset)
    }

    pub(super) fn resolve_width_against(w: TblWidth, basis_w: f64) -> Option<f64> {
        match w {
            TblWidth::Dxa(pt) if pt > 0.0 => Some(pt),
            TblWidth::Pct(frac) if frac > 0.0 => Some(basis_w * frac),
            _ => None,
        }
    }

    fn cell_preferred_width_pt(cell: &ParsedCell, basis_w: f64) -> Option<f64> {
        resolve_width_against(cell.preferred_w, basis_w)
    }

    fn deduce_single_unknown_spans(spanned: &[(usize, usize, f64)], prefs: &mut [Option<f64>]) {
        for _ in 0..prefs.len() {
            let mut round_updates: Vec<Option<f64>> = vec![None; prefs.len()];
            for &(start, end, span_w) in spanned {
                let mut unknown_col = None;
                let mut unknown_count = 0usize;
                let mut known_sum = 0.0;
                for (c, pref) in prefs.iter().enumerate().take(end).skip(start) {
                    match pref {
                        Some(v) => known_sum += *v,
                        None => {
                            unknown_col = Some(c);
                            unknown_count += 1;
                        }
                    }
                }
                if unknown_count == 1
                    && let Some(u) = unknown_col
                    && span_w > known_sum + 0.5
                {
                    let rem = (span_w - known_sum).max(MIN_COLUMN_PT);
                    let cur: f64 = round_updates[u].unwrap_or(0.0);
                    round_updates[u] = Some(cur.max(rem));
                }
            }
            let mut changed = false;
            for (c, upd) in round_updates.into_iter().enumerate() {
                if let Some(v) = upd {
                    prefs[c] = Some(v);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn resolve_spanned_preferred_widths(
        parsed: &ParsedTable,
        basis_w: f64,
        grid_cols: &[f64],
        prefs: &mut [Option<f64>],
    ) {
        let mut spanned: Vec<(usize, usize, f64)> = Vec::new();
        for row in &parsed.rows {
            if row.grid_before > 0
                && let Some(wb) = resolve_width_against(row.w_before, basis_w)
            {
                let end = row.grid_before.min(prefs.len());
                if end > 0 {
                    spanned.push((0, end, wb));
                }
            }
            if row.grid_after > 0
                && let Some(wa) = resolve_width_against(row.w_after, basis_w)
            {
                let start = prefs.len().saturating_sub(row.grid_after);
                if start < prefs.len() {
                    spanned.push((start, prefs.len(), wa));
                }
            }
            for cell in &row.cells {
                if cell.is_vmerge_continue || cell.grid_span <= 1 {
                    continue;
                }
                let end = (cell.col_start + cell.grid_span).min(prefs.len());
                if end > cell.col_start + 1
                    && let Some(span_w) = cell_preferred_width_pt(cell, basis_w)
                {
                    spanned.push((cell.col_start, end, span_w));
                }
            }
        }
        if spanned.is_empty() {
            return;
        }
        spanned.sort_by_key(|&(s, e, _)| (e - s, s));
        deduce_single_unknown_spans(&spanned, prefs);
        if !prefs.iter().any(Option::is_none) {
            return;
        }
        for &(start, end, span_w) in &spanned {
            let unknowns: Vec<usize> = (start..end).filter(|&c| prefs[c].is_none()).collect();
            if unknowns.is_empty() {
                continue;
            }
            let known_sum: f64 = (start..end).filter_map(|c| prefs[c]).sum();
            let rem = span_w - known_sum;
            if rem <= 0.5 {
                continue;
            }
            let grid_sum: f64 = unknowns
                .iter()
                .map(|&c| grid_cols.get(c).copied().unwrap_or(0.0).max(0.0))
                .sum();
            for &u in &unknowns {
                let share = if grid_sum > 0.001 {
                    rem * (grid_cols.get(u).copied().unwrap_or(0.0).max(0.0) / grid_sum)
                } else {
                    rem / unknowns.len() as f64
                };
                prefs[u] = Some(share.max(MIN_COLUMN_PT));
            }
        }
    }

    fn collect_preferred_column_widths(
        parsed: &ParsedTable,
        basis_w: f64,
        grid_cols: &[f64],
        autofit_first_fixed: bool,
    ) -> Vec<Option<f64>> {
        let mut prefs = vec![None; parsed.col_count];
        for row in &parsed.rows {
            for cell in &row.cells {
                if cell.is_vmerge_continue || cell.grid_span != 1 {
                    continue;
                }
                if let Some(val) = cell_preferred_width_pt(cell, basis_w) {
                    if autofit_first_fixed && matches!(cell.preferred_w, TblWidth::Dxa(_)) {
                        if prefs[cell.col_start].is_none() {
                            prefs[cell.col_start] = Some(val);
                        }
                    } else {
                        let cur: f64 = prefs[cell.col_start].unwrap_or(0.0);
                        prefs[cell.col_start] = Some(cur.max(val));
                    }
                }
            }
        }
        if prefs.iter().any(Option::is_none) {
            resolve_spanned_preferred_widths(parsed, basis_w, grid_cols, &mut prefs);
        }
        prefs
    }

    fn solve_fixed_widths(
        grid_cols: &[f64],
        pref_cols: &[Option<f64>],
        target_w: Option<f64>,
        fallback_total: f64,
    ) -> Vec<f64> {
        let n = grid_cols.len().max(1);
        let mut widths = Vec::with_capacity(n);
        let fallback_col = (target_w.unwrap_or(fallback_total) / n as f64).max(MIN_COLUMN_PT);
        for c in 0..n {
            let w = if grid_cols[c] > 0.0 {
                grid_cols[c]
            } else {
                pref_cols[c].unwrap_or(fallback_col)
            };
            widths.push(w.max(MIN_COLUMN_PT));
        }
        if let Some(tw) = target_w {
            let sum: f64 = widths.iter().sum();
            let grid_missing = grid_cols.iter().any(|&w| w <= 0.0);
            if sum > 0.0 && (grid_missing || (sum - tw).abs() > 0.5) {
                let scale = tw / sum;
                for w in &mut widths {
                    *w = (*w * scale).max(MIN_COLUMN_PT);
                }
            }
        }
        widths
    }

    fn solve_autofit_widths(
        parsed: &ParsedTable,
        cell_min_max: &[Vec<(f64, f64)>],
        grid_cols: &[f64],
        pref_cols: &[Option<f64>],
        target_w: Option<f64>,
        avail_w: f64,
        compat_flags: (bool, bool),
    ) -> Vec<f64> {
        let (autofit_first_fixed, do_not_autofit_constrained) = compat_flags;
        let n = parsed.col_count.max(1);
        let mut mins = vec![MIN_COLUMN_PT; n];
        let mut maxs = vec![MIN_COLUMN_PT; n];
        let mut spans: Vec<(usize, usize, f64, f64)> = Vec::new();

        for (r_idx, row) in parsed.rows.iter().enumerate() {
            for (c_idx, cell) in row.cells.iter().enumerate() {
                if cell.is_vmerge_continue {
                    continue;
                }
                let (c_min, c_max) = cell_min_max
                    .get(r_idx)
                    .and_then(|rv| rv.get(c_idx))
                    .copied()
                    .unwrap_or((MIN_COLUMN_PT, MIN_COLUMN_PT));
                if cell.grid_span == 1 {
                    mins[cell.col_start] = mins[cell.col_start].max(c_min);
                    maxs[cell.col_start] = maxs[cell.col_start].max(c_max);
                } else {
                    spans.push((cell.col_start, cell.grid_span, c_min, c_max));
                }
            }
        }

        for (start, span, s_min, s_max) in spans {
            let end = (start + span).min(n);
            distribute_span_deficit(
                &mut mins[start..end],
                &pref_cols[start..end],
                &grid_cols[start..end],
                s_min,
            );
            distribute_span_deficit(
                &mut maxs[start..end],
                &pref_cols[start..end],
                &grid_cols[start..end],
                s_max,
            );
        }

        let mut desired = Vec::with_capacity(n);
        let mut sized_by_content = Vec::with_capacity(n);
        for c in 0..n {
            maxs[c] = maxs[c].max(mins[c]);
            if let Some(pw) = pref_cols[c] {
                if do_not_autofit_constrained {
                    mins[c] = mins[c].max(pw);
                }
                desired.push(pw.max(mins[c]));
                sized_by_content.push(autofit_first_fixed);
            } else {
                let fallback_grid = if target_w.is_none() && maxs[c] <= MIN_COLUMN_PT + 1.0 {
                    grid_cols[c].max(mins[c])
                } else {
                    maxs[c]
                };
                desired.push(fallback_grid.max(mins[c]));
                sized_by_content.push(true);
            }
        }

        let sum_min: f64 = mins.iter().sum();
        let sum_des: f64 = desired.iter().sum();
        let grid_sum: f64 = grid_cols.iter().copied().filter(|&w| w > 0.0).sum();
        let max_min_cap = avail_w.max(grid_sum).max(target_w.unwrap_or(0.0));
        let capped_min = if do_not_autofit_constrained {
            sum_min
        } else {
            sum_min.min(max_min_cap)
        };
        let effective_target = match target_w {
            Some(tw) => tw.max(capped_min),
            None => sum_des.min(avail_w).max(capped_min),
        };

        if sum_des <= effective_target + 0.01 {
            if target_w.is_some() {
                let extra = effective_target - sum_des;
                expand_widths(&mut desired, &sized_by_content, extra);
            }
            return desired;
        }

        // Need to compress desired widths toward mins to reach effective_target.
        if sum_min >= effective_target {
            if !do_not_autofit_constrained
                && sum_min > max_min_cap
                && max_min_cap > n as f64 * MIN_COLUMN_PT
            {
                let scale = max_min_cap / sum_min;
                return mins
                    .iter()
                    .map(|m| (m * scale).max(MIN_COLUMN_PT))
                    .collect();
            }
            return mins;
        }

        let need = sum_des - effective_target;
        let total_slack: f64 = desired
            .iter()
            .zip(mins.iter())
            .map(|(d, m)| (d - m).max(0.0))
            .sum();
        if total_slack > 0.001 {
            let ratio = (need / total_slack).min(1.0);
            for c in 0..n {
                let slack = (desired[c] - mins[c]).max(0.0);
                desired[c] -= slack * ratio;
            }
        }
        desired
    }

    fn distribute_span_deficit(
        slice: &mut [f64],
        pref: &[Option<f64>],
        grid: &[f64],
        needed: f64,
    ) {
        if slice.is_empty() {
            return;
        }
        let cur: f64 = slice.iter().sum();
        if needed <= cur {
            return;
        }
        let mut deficit = needed - cur;
        let mut targets = Vec::with_capacity(slice.len());
        let mut headroom = Vec::with_capacity(slice.len());
        for i in 0..slice.len() {
            let target_c = pref[i].unwrap_or(grid[i]).max(slice[i]);
            headroom.push((target_c - slice[i]).max(0.0));
            targets.push(target_c);
        }
        let total_headroom: f64 = headroom.iter().sum();
        if total_headroom > 0.001 {
            let fill = deficit.min(total_headroom);
            for (w, &h) in slice.iter_mut().zip(headroom.iter()) {
                *w += fill * (h / total_headroom);
            }
            deficit -= fill;
        }
        if deficit > 0.001 {
            let target_sum: f64 = targets.iter().sum();
            if target_sum > 0.001 {
                for (w, &t) in slice.iter_mut().zip(targets.iter()) {
                    *w += deficit * (t / target_sum);
                }
            } else {
                let extra = deficit / slice.len() as f64;
                for w in slice.iter_mut() {
                    *w += extra;
                }
            }
        }
    }

    fn expand_widths(desired: &mut [f64], sized_by_content: &[bool], extra: f64) {
        if extra <= 0.001 || desired.is_empty() {
            return;
        }
        let content_sum: f64 = desired
            .iter()
            .zip(sized_by_content.iter())
            .filter(|&(_, &c)| c)
            .map(|(w, _)| *w)
            .sum();
        if content_sum > 0.001 {
            for (w, &is_content) in desired.iter_mut().zip(sized_by_content.iter()) {
                if is_content {
                    *w += extra * (*w / content_sum);
                }
            }
            return;
        }
        let total: f64 = desired.iter().sum();
        if total > 0.001 {
            for w in desired.iter_mut() {
                *w += extra * (*w / total);
            }
        }
    }

    fn find_tbl_pr(tbl: &OoxmlElement) -> Option<&OoxmlElement> {
        tbl.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::TableProperties || e.is_wml("tblPr"))
            .map(Arc::as_ref)
    }

    fn find_tbl_grid(tbl: &OoxmlElement) -> Option<&OoxmlElement> {
        tbl.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::TableGrid || e.is_wml("tblGrid"))
            .map(Arc::as_ref)
    }

    fn find_wml_child_arc(elem: &OoxmlElement, local: &str) -> Option<Arc<OoxmlElement>> {
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml(local))
            .cloned()
    }

    fn read_tbl_grid(raw_grid: Option<&OoxmlElement>, mode: MarkupViewMode) -> Vec<f64> {
        let Some(grid) = effective_tbl_grid_for_mode(raw_grid, mode) else {
            return Vec::new();
        };
        grid.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("gridCol"))
            .map(|col| {
                attr_twips_f64(col, "w")
                    .filter(|&w| w > 0.0)
                    .unwrap_or(120.0)
            })
            .collect()
    }

    fn read_raw_grid_span(tc_pr: Option<&OoxmlElement>) -> usize {
        tc_pr
            .and_then(|p| find_wml_child(p, "gridSpan"))
            .and_then(|g| wml_attr(g, "val"))
            .and_then(|v| v.trim().parse::<i64>().ok())
            .map_or(1, |n| usize::try_from(n.clamp(1, 1024)).unwrap_or(1))
    }

    fn read_grid_skip(tr_pr: Option<&OoxmlElement>, name: &str) -> usize {
        tr_pr
            .and_then(|p| find_wml_child(p, name))
            .and_then(|g| wml_attr(g, "val"))
            .and_then(|v| v.trim().parse::<i64>().ok())
            .map_or(0, |n| usize::try_from(n.clamp(0, 1024)).unwrap_or(0))
    }

    fn read_vmerge(tc_pr: Option<&OoxmlElement>) -> Option<VMergeKind> {
        let vm = find_wml_child(tc_pr?, "vMerge")?;
        match wml_attr(vm, "val") {
            Some("restart") => Some(VMergeKind::Restart),
            _ => Some(VMergeKind::Continue),
        }
    }

    fn read_tr_flag(tr_pr: Option<&OoxmlElement>, name: &str) -> bool {
        tr_pr
            .and_then(|p| find_wml_child(p, name))
            .is_some_and(|el| wml_attr(el, "val").is_none_or(on_off_str))
    }

    fn read_row_height(tr_pr: Option<&OoxmlElement>) -> RowHeightSpec {
        let Some(th) = tr_pr.and_then(|p| find_wml_child(p, "trHeight")) else {
            return RowHeightSpec::Auto;
        };
        let Some(val_pt) = attr_twips_f64(th, "val").filter(|&v| v > 0.0) else {
            return RowHeightSpec::Auto;
        };
        let clamped = val_pt.min(MAX_PARAGRAPH_SPACING_PT);
        match wml_attr(th, "hRule") {
            Some("exact") => RowHeightSpec::Exact(clamped),
            Some("auto") => RowHeightSpec::Auto,
            _ => RowHeightSpec::AtLeast(clamped),
        }
    }

    fn parse_pct_width(raw: &str) -> TblWidth {
        let frac = if let Some(pct_s) = raw.trim().strip_suffix('%') {
            pct_s.trim().parse::<f64>().ok().map(|p| p / 100.0)
        } else {
            raw.trim().parse::<f64>().ok().map(|p| p / 5000.0)
        };
        match frac.filter(|f| f.is_finite() && *f > 0.0) {
            Some(f) => TblWidth::Pct(f.clamp(0.0, 5.0)),
            None => TblWidth::Auto,
        }
    }

    fn parse_width_elem(el: &OoxmlElement) -> TblWidth {
        let ty = wml_attr(el, "type").unwrap_or("dxa");
        let raw = wml_attr(el, "w").unwrap_or("");
        parse_width_attrs(ty, raw)
    }

    fn read_table_width(
        tbl_pr: Option<&OoxmlElement>,
        style_chain: &[(
            &rocx_store::StyleDefinition,
            &crate::cascade::StyleTableMargins,
        )],
    ) -> TblWidth {
        if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "tblW")) {
            return parse_width_elem(el);
        }
        let mut from_style = TblWidth::Auto;
        for (def, _) in style_chain {
            for prop in &def.tbl_pr {
                if prop.local_name == "tblW" {
                    let ty = prop
                        .attributes
                        .get("type")
                        .map(String::as_str)
                        .unwrap_or("dxa");
                    let raw = prop.attributes.get("w").map(String::as_str).unwrap_or("");
                    from_style = parse_width_attrs(ty, raw);
                }
            }
        }
        from_style
    }

    fn parse_width_attrs(ty: &str, raw: &str) -> TblWidth {
        match ty {
            "nil" | "auto" => TblWidth::Auto,
            "pct" => parse_pct_width(raw),
            _ => parse_twips_measure(raw)
                .filter(|&tw| tw > 0)
                .map_or(TblWidth::Auto, |tw| {
                    TblWidth::Dxa(Twips(tw).to_points().value().min(MAX_PARAGRAPH_SPACING_PT))
                }),
        }
    }

    fn read_is_fixed_layout(
        tbl_pr: Option<&OoxmlElement>,
        style_chain: &[(
            &rocx_store::StyleDefinition,
            &crate::cascade::StyleTableMargins,
        )],
    ) -> bool {
        if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "tblLayout")) {
            return wml_attr(el, "type") == Some("fixed");
        }
        let mut fixed = false;
        for (def, _) in style_chain {
            for prop in &def.tbl_pr {
                if prop.local_name == "tblLayout" {
                    fixed = prop.attributes.get("type").map(String::as_str) == Some("fixed");
                }
            }
        }
        fixed
    }

    fn read_bidi_visual(
        tbl_pr: Option<&OoxmlElement>,
        style_chain: &[(
            &rocx_store::StyleDefinition,
            &crate::cascade::StyleTableMargins,
        )],
    ) -> bool {
        let mut bidi = false;
        for (def, _) in style_chain {
            for prop in &def.tbl_pr {
                if prop.local_name == "bidiVisual" {
                    bidi = prop
                        .attributes
                        .get("val")
                        .map(String::as_str)
                        .is_none_or(on_off_str);
                }
            }
        }
        if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "bidiVisual")) {
            return wml_attr(el, "val").is_none_or(on_off_str);
        }
        bidi
    }

    fn parse_cell_spacing_attrs(ty: &str, raw: &str) -> Option<f64> {
        match ty {
            "nil" | "auto" | "pct" => Some(0.0),
            _ => parse_twips_measure(raw).map(|tw| {
                Twips(tw.max(0))
                    .to_points()
                    .value()
                    .clamp(0.0, MAX_PARAGRAPH_SPACING_PT)
            }),
        }
    }

    fn parse_cell_spacing_elem(el: &OoxmlElement) -> Option<f64> {
        let ty = wml_attr(el, "type").unwrap_or("dxa");
        let raw = wml_attr(el, "w").unwrap_or("0");
        parse_cell_spacing_attrs(ty, raw)
    }

    fn read_table_cell_spacing(
        tbl_pr: Option<&OoxmlElement>,
        style_chain: &[(
            &rocx_store::StyleDefinition,
            &crate::cascade::StyleTableMargins,
        )],
    ) -> f64 {
        let mut spacing = 0.0_f64;
        for (def, _) in style_chain {
            for prop in &def.tbl_pr {
                if prop.local_name == "tblCellSpacing" {
                    let ty = prop
                        .attributes
                        .get("type")
                        .map(String::as_str)
                        .unwrap_or("dxa");
                    let raw = prop
                        .attributes
                        .get("w")
                        .map(String::as_str)
                        .unwrap_or("0");
                    if let Some(sp) = parse_cell_spacing_attrs(ty, raw) {
                        spacing = sp;
                    }
                }
            }
        }
        if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "tblCellSpacing"))
            && let Some(sp) = parse_cell_spacing_elem(el)
        {
            return sp;
        }
        spacing
    }

    fn read_tbl_text_attr(tbl_pr: Option<&OoxmlElement>, local: &str) -> Option<Arc<str>> {
        let el = tbl_pr.and_then(|p| find_wml_child(p, local))?;
        let val = wml_attr(el, "val")?.trim();
        (!val.is_empty()).then(|| Arc::from(val))
    }

    fn read_table_align(
        tbl_pr: Option<&OoxmlElement>,
        style_chain: &[(
            &rocx_store::StyleDefinition,
            &crate::cascade::StyleTableMargins,
        )],
    ) -> TableAlign {
        if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "jc")) {
            return match wml_attr(el, "val") {
                Some("center") => TableAlign::Center,
                Some("right" | "end") => TableAlign::Right,
                _ => TableAlign::Left,
            };
        }
        let mut align = TableAlign::Left;
        for (def, _) in style_chain {
            for prop in &def.tbl_pr {
                if prop.local_name == "jc" {
                    align = match prop.attributes.get("val").map(String::as_str) {
                        Some("center") => TableAlign::Center,
                        Some("right" | "end") => TableAlign::Right,
                        _ => TableAlign::Left,
                    };
                }
            }
        }
        align
    }

    fn read_table_indent(
        tbl_pr: Option<&OoxmlElement>,
        style_chain: &[(
            &rocx_store::StyleDefinition,
            &crate::cascade::StyleTableMargins,
        )],
        depth: usize,
    ) -> f64 {
        let mut ind = 0.0_f64;
        for (def, _) in style_chain {
            for prop in &def.tbl_pr {
                if prop.local_name == "tblInd"
                    && let Some(raw) = prop.attributes.get("w")
                    && let Some(tw) = parse_twips_measure(raw)
                {
                    ind = Twips(tw).to_points().value();
                }
            }
        }
        if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "tblInd")) {
            let ty = wml_attr(el, "type").unwrap_or("dxa");
            match ty {
                "nil" | "auto" => {}
                "dxa" => {
                    if let Some(raw) = wml_attr(el, "w")
                        && let Some(tw) = parse_twips_measure(raw)
                    {
                        ind = Twips(tw)
                            .to_points()
                            .value()
                            .clamp(-MAX_PARAGRAPH_SPACING_PT, MAX_PARAGRAPH_SPACING_PT);
                    }
                }
                _ => {
                    if let TblWidth::Dxa(pt) = parse_width_elem(el) {
                        ind = pt;
                    }
                }
            }
        }
        if depth > 0 { ind.max(0.0) } else { ind }
    }

    fn parse_tbl_p_pr(tbl_pr: &OoxmlElement) -> Option<TableFloatSpec> {
        let fp = find_wml_child(tbl_pr, "tblpPr")?;
        let horz_anchor = match wml_attr(fp, "horzAnchor") {
            Some("page") => FloatHorzAnchor::Page,
            Some("margin") => FloatHorzAnchor::Margin,
            _ => FloatHorzAnchor::Text,
        };
        let vert_anchor = match wml_attr(fp, "vertAnchor") {
            Some("page") => FloatVertAnchor::Page,
            Some("text") => FloatVertAnchor::Text,
            _ => FloatVertAnchor::Margin,
        };
        let x_spec = match wml_attr(fp, "tblpXSpec") {
            Some("left" | "inside") => Some(FloatXSpec::Left),
            Some("center") => Some(FloatXSpec::Center),
            Some("right" | "outside") => Some(FloatXSpec::Right),
            _ => None,
        };
        let y_spec = match wml_attr(fp, "tblpYSpec") {
            Some("inline") => Some(FloatYSpec::Inline),
            Some("top" | "inside") => Some(FloatYSpec::Top),
            Some("center") => Some(FloatYSpec::Center),
            Some("bottom" | "outside") => Some(FloatYSpec::Bottom),
            _ => None,
        };
        let x_pt = attr_twips_f64(fp, "tblpX").unwrap_or(0.0);
        let y_pt = attr_twips_f64(fp, "tblpY").unwrap_or(0.0);
        let nonneg_pad = |name| {
            attr_twips_f64(fp, name)
                .filter(|v| *v > 0.0)
                .unwrap_or(0.0)
        };
        let overlap_never = find_wml_child(tbl_pr, "tblOverlap")
            .and_then(|el| wml_attr(el, "val"))
            .is_some_and(|v| matches!(v.trim(), "never" | "0" | "false"));
        Some(TableFloatSpec {
            horz_anchor,
            vert_anchor,
            x_spec,
            x_pt,
            y_spec,
            y_pt,
            left_from_text_pt: nonneg_pad("leftFromText"),
            right_from_text_pt: nonneg_pad("rightFromText"),
            top_from_text_pt: nonneg_pad("topFromText"),
            bottom_from_text_pt: nonneg_pad("bottomFromText"),
            overlap_never,
        })
    }

    fn first_cell_frame_pr(cell: &RawCell, mode: MarkupViewMode) -> Option<&OoxmlElement> {
        let p = cell
            .elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph || e.is_wml("p"))?;
        let p_pr = effective_p_pr_for_mode(find_wml_child(p, "pPr"), mode)?;
        find_wml_child(p_pr, "framePr")
    }

    fn has_frame_position_attrs(fp: &OoxmlElement) -> bool {
        wml_attr(fp, "x").is_some()
            || wml_attr(fp, "xAlign").is_some()
            || wml_attr(fp, "y").is_some()
            || wml_attr(fp, "yAlign").is_some()
    }

    /// Promotes legacy framed tables (where Word places identical positioning `<w:framePr>` on cell
    /// paragraphs rather than modern `<w:tblpPr>`) to a table-level [`TableFloatSpec`].
    fn infer_framed_table_float_spec(
        raw_rows: &[RawRow],
        mode: MarkupViewMode,
    ) -> Option<TableFloatSpec> {
        let first_row = raw_rows.first()?;
        let fp = first_cell_frame_pr(first_row.cells.first()?, mode)?;
        if !has_frame_position_attrs(fp) {
            return None;
        }
        // Require the second cell (if any) to also carry `<w:framePr>` so a standalone framed
        // paragraph inside an ordinary table does not float the entire table.
        if let Some(second_cell) = first_row.cells.get(1)
            && first_cell_frame_pr(second_cell, mode).is_none()
        {
            return None;
        }

        let horz_anchor = match wml_attr(fp, "hAnchor") {
            Some("page") => FloatHorzAnchor::Page,
            Some("margin") => FloatHorzAnchor::Margin,
            _ => FloatHorzAnchor::Text,
        };
        let vert_anchor = match wml_attr(fp, "vAnchor") {
            Some("page") => FloatVertAnchor::Page,
            Some("margin") => FloatVertAnchor::Margin,
            _ => FloatVertAnchor::Text,
        };
        let x_spec = match wml_attr(fp, "xAlign") {
            Some("left" | "inside") => Some(FloatXSpec::Left),
            Some("center") => Some(FloatXSpec::Center),
            Some("right" | "outside") => Some(FloatXSpec::Right),
            _ => None,
        };
        let y_spec = match wml_attr(fp, "yAlign") {
            Some("inline") => Some(FloatYSpec::Inline),
            Some("top" | "inside") => Some(FloatYSpec::Top),
            Some("center") => Some(FloatYSpec::Center),
            Some("bottom" | "outside") => Some(FloatYSpec::Bottom),
            _ => None,
        };
        let x_pt = attr_twips_f64(fp, "x").unwrap_or(0.0);
        let y_pt = attr_twips_f64(fp, "y").unwrap_or(0.0);
        let h_pad = attr_twips_f64(fp, "hSpace")
            .filter(|v| *v > 0.0)
            .unwrap_or(0.0);
        let v_pad = attr_twips_f64(fp, "vSpace")
            .filter(|v| *v > 0.0)
            .unwrap_or(0.0);
        Some(TableFloatSpec {
            horz_anchor,
            vert_anchor,
            x_spec,
            x_pt,
            y_spec,
            y_pt,
            left_from_text_pt: h_pad,
            right_from_text_pt: h_pad,
            top_from_text_pt: v_pad,
            bottom_from_text_pt: v_pad,
            overlap_never: false,
        })
    }
}

mod cell_style {
    use std::collections::{BTreeMap, BTreeSet};

    use rocx_store::{OoxmlElement, StyleDefinition, TableBorderWrite, TableStyleRegion};

    use super::borders::{BorderOwner, CellBorderBox, TableBorderBox};
    use super::grid::{CellMargins, CellVAlign};
    use crate::cascade::{
        PartialMarginsPt, StyleCascade, StyleTableMargins, TABLE_CONDITION_PRECEDENCE,
        TableLookFlags, on_off_str, parse_margin_container, read_cnf_style_into,
        resolve_shading_full,
    };
    use crate::line_break::{find_wml_child, wml_attr};
    use crate::model::ShadingPatternSpec;
    use crate::theme::{RgbColor, ThemeCatalog};

    pub(super) struct ConditionInput<'a> {
        pub(super) look: TableLookFlags,
        pub(super) row_index: usize,
        pub(super) row_count: usize,
        pub(super) col_start: usize,
        pub(super) grid_span: usize,
        pub(super) col_count: usize,
        pub(super) tr_pr: Option<&'a OoxmlElement>,
        pub(super) tc_pr: Option<&'a OoxmlElement>,
    }

    pub(super) fn active_table_conditions(input: ConditionInput<'_>) -> Vec<TableStyleRegion> {
        let mut active = BTreeSet::new();
        active.insert(TableStyleRegion::WholeTable as u8);
        if let Some(cnf) = input.tr_pr.and_then(|c| find_wml_child(c, "cnfStyle")) {
            read_cnf_style_into(cnf, &mut active, false);
        }
        if let Some(cnf) = input.tc_pr.and_then(|c| find_wml_child(c, "cnfStyle")) {
            read_cnf_style_into(cnf, &mut active, false);
        }

        let is_first_row = has_reg(&active, TableStyleRegion::FirstRow)
            || (input.look.first_row && input.row_index == 0);
        let is_last_row = has_reg(&active, TableStyleRegion::LastRow)
            || (input.look.last_row && input.row_index + 1 == input.row_count);
        let is_first_col = has_reg(&active, TableStyleRegion::FirstCol)
            || (input.look.first_col && input.col_start == 0);
        let is_last_col = has_reg(&active, TableStyleRegion::LastCol)
            || (input.look.last_col && input.col_start + input.grid_span >= input.col_count);

        let stated_v = has_reg(&active, TableStyleRegion::Band1Vert)
            || has_reg(&active, TableStyleRegion::Band2Vert);
        if !stated_v && !input.look.no_v_band && !is_first_col && !is_last_col {
            let band = input
                .col_start
                .saturating_sub(usize::from(input.look.first_col));
            active.insert(if band.is_multiple_of(2) {
                TableStyleRegion::Band1Vert as u8
            } else {
                TableStyleRegion::Band2Vert as u8
            });
        }
        let stated_h = has_reg(&active, TableStyleRegion::Band1Horz)
            || has_reg(&active, TableStyleRegion::Band2Horz);
        if !stated_h && !input.look.no_h_band && !is_first_row && !is_last_row {
            let band = input
                .row_index
                .saturating_sub(usize::from(input.look.first_row));
            active.insert(if band.is_multiple_of(2) {
                TableStyleRegion::Band1Horz as u8
            } else {
                TableStyleRegion::Band2Horz as u8
            });
        }

        if is_first_col {
            active.insert(TableStyleRegion::FirstCol as u8);
        }
        if is_last_col {
            active.insert(TableStyleRegion::LastCol as u8);
        }
        if is_first_row {
            active.insert(TableStyleRegion::FirstRow as u8);
        }
        if is_last_row {
            active.insert(TableStyleRegion::LastRow as u8);
        }
        if is_first_row && is_first_col {
            active.insert(TableStyleRegion::NwCell as u8);
        }
        if is_first_row && is_last_col {
            active.insert(TableStyleRegion::NeCell as u8);
        }
        if is_last_row && is_first_col {
            active.insert(TableStyleRegion::SwCell as u8);
        }
        if is_last_row && is_last_col {
            active.insert(TableStyleRegion::SeCell as u8);
        }

        TABLE_CONDITION_PRECEDENCE
            .iter()
            .copied()
            .filter(|r| active.contains(&(*r as u8)))
            .collect()
    }

    fn has_reg(set: &BTreeSet<u8>, reg: TableStyleRegion) -> bool {
        set.contains(&(reg as u8))
    }

    pub(super) fn resolve_table_margins(
        tbl_pr: Option<&OoxmlElement>,
        style_chain: &[(&StyleDefinition, &StyleTableMargins)],
    ) -> CellMargins {
        let mut mar = CellMargins::default();
        for (_, sm) in style_chain {
            mar.apply_partial(sm.tbl_cell_mar);
        }
        if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "tblCellMar")) {
            mar.apply_partial(parse_margin_container(el));
        }
        mar
    }

    pub(super) fn resolve_cell_margins(
        table_mar: CellMargins,
        row_ex_mar: Option<PartialMarginsPt>,
        tc_pr: Option<&OoxmlElement>,
        regions: &[TableStyleRegion],
        style_chain: &[(&StyleDefinition, &StyleTableMargins)],
    ) -> CellMargins {
        let mut mar = table_mar;
        for (_, sm) in style_chain {
            mar.apply_partial(sm.tc_mar);
        }
        for &reg in regions {
            for (_, sm) in style_chain {
                for (c_reg, c_mar) in &sm.cond_tc_mar {
                    if *c_reg == reg {
                        mar.apply_partial(*c_mar);
                    }
                }
            }
        }
        if let Some(ex) = row_ex_mar {
            mar.apply_partial(ex);
        }
        if let Some(el) = tc_pr.and_then(|p| find_wml_child(p, "tcMar")) {
            mar.apply_partial(parse_margin_container(el));
        }
        mar
    }

    pub(super) fn resolve_table_shading(
        tbl_pr: Option<&OoxmlElement>,
        style_chain: &[(&StyleDefinition, &StyleTableMargins)],
        cascade: &StyleCascade,
    ) -> (Option<RgbColor>, Option<ShadingPatternSpec>) {
        let mut shd = (None, None);
        for (def, _) in style_chain {
            for prop in &def.tbl_pr {
                if prop.local_name == "shd" {
                    shd = resolve_shading_full(&prop.attributes, Some(cascade.theme()));
                }
            }
        }
        if let Some(el) = tbl_pr.and_then(|p| find_wml_child(p, "shd")) {
            shd = resolve_shd_elem_full(el, cascade.theme());
        }
        shd
    }

    pub(super) fn resolve_cell_shading_full(
        table_shd: (Option<RgbColor>, Option<ShadingPatternSpec>),
        row_ex_shd: (Option<RgbColor>, Option<ShadingPatternSpec>),
        tc_pr: Option<&OoxmlElement>,
        regions: &[TableStyleRegion],
        style_chain: &[(&StyleDefinition, &StyleTableMargins)],
        theme: &ThemeCatalog,
    ) -> (Option<RgbColor>, Option<ShadingPatternSpec>) {
        let mut shd = table_shd;
        for (def, _) in style_chain {
            for prop in &def.tc_pr {
                if prop.local_name == "shd" {
                    shd = resolve_shading_full(&prop.attributes, Some(theme));
                }
            }
        }
        for &reg in regions {
            for (def, _) in style_chain {
                for cond in &def.tbl_style_pr {
                    if cond.region == reg {
                        for prop in &cond.tc_pr {
                            if prop.local_name == "shd" {
                                shd = resolve_shading_full(&prop.attributes, Some(theme));
                            }
                        }
                    }
                }
            }
        }
        if row_ex_shd.0.is_some() || row_ex_shd.1.is_some() {
            shd = row_ex_shd;
        }
        if let Some(el) = tc_pr.and_then(|p| find_wml_child(p, "shd")) {
            shd = resolve_shd_elem_full(el, theme);
        }
        shd
    }

    pub(super) fn resolve_shd_elem_full(
        shd: &OoxmlElement,
        theme: &ThemeCatalog,
    ) -> (Option<RgbColor>, Option<ShadingPatternSpec>) {
        let mut attrs = BTreeMap::new();
        for a in &shd.attributes {
            attrs.insert(
                a.local_name.as_ref().to_owned(),
                a.value.as_ref().to_owned(),
            );
        }
        resolve_shading_full(&attrs, Some(theme))
    }

    pub(super) fn resolve_cell_valign(
        tc_pr: Option<&OoxmlElement>,
        regions: &[TableStyleRegion],
        style_chain: &[(&StyleDefinition, &StyleTableMargins)],
    ) -> CellVAlign {
        let mut align = CellVAlign::Top;
        for (def, _) in style_chain {
            for prop in &def.tc_pr {
                if prop.local_name == "vAlign" {
                    align = parse_valign_str(prop.attributes.get("val").map(String::as_str));
                }
            }
        }
        for &reg in regions {
            for (def, _) in style_chain {
                for cond in &def.tbl_style_pr {
                    if cond.region == reg {
                        for prop in &cond.tc_pr {
                            if prop.local_name == "vAlign" {
                                align = parse_valign_str(
                                    prop.attributes.get("val").map(String::as_str),
                                );
                            }
                        }
                    }
                }
            }
        }
        if let Some(va) = tc_pr.and_then(|p| find_wml_child(p, "vAlign")) {
            align = parse_valign_str(wml_attr(va, "val"));
        }
        align
    }

    pub(super) fn resolve_cell_text_direction(
        tc_pr: Option<&OoxmlElement>,
        regions: &[TableStyleRegion],
        style_chain: &[(&StyleDefinition, &StyleTableMargins)],
    ) -> rocx_fonts::TextDirection {
        let mut dir = rocx_fonts::TextDirection::LrTb;
        for (def, _) in style_chain {
            for prop in &def.tc_pr {
                if prop.local_name == "textDirection"
                    && let Some(parsed) = prop
                        .attributes
                        .get("val")
                        .and_then(|s| rocx_fonts::TextDirection::parse_wml(s))
                {
                    dir = parsed;
                }
            }
        }
        for &reg in regions {
            for (def, _) in style_chain {
                for cond in &def.tbl_style_pr {
                    if cond.region == reg {
                        for prop in &cond.tc_pr {
                            if prop.local_name == "textDirection"
                                && let Some(parsed) = prop
                                    .attributes
                                    .get("val")
                                    .and_then(|s| rocx_fonts::TextDirection::parse_wml(s))
                            {
                                dir = parsed;
                            }
                        }
                    }
                }
            }
        }
        if let Some(parsed) = tc_pr
            .and_then(|p| find_wml_child(p, "textDirection"))
            .and_then(|el| wml_attr(el, "val"))
            .and_then(rocx_fonts::TextDirection::parse_wml)
        {
            dir = parsed;
        }
        dir
    }

    fn parse_valign_str(raw: Option<&str>) -> CellVAlign {
        match raw {
            Some("center") => CellVAlign::Center,
            Some("bottom") => CellVAlign::Bottom,
            _ => CellVAlign::Top,
        }
    }

    fn find_flag_prop(props: &[rocx_store::OoxmlProperty], local_name: &str) -> Option<bool> {
        props
            .iter()
            .rev()
            .find(|p| p.local_name == local_name)
            .map(|p| {
                p.attributes
                    .get("val")
                    .map(String::as_str)
                    .is_none_or(on_off_str)
            })
    }

    pub(super) fn resolve_cell_flag(
        tc_pr: Option<&OoxmlElement>,
        local_name: &str,
        regions: &[TableStyleRegion],
        style_chain: &[(&StyleDefinition, &StyleTableMargins)],
    ) -> bool {
        if let Some(el) = tc_pr.and_then(|p| find_wml_child(p, local_name)) {
            return wml_attr(el, "val").is_none_or(on_off_str);
        }
        let mut flag = false;
        for (def, _) in style_chain {
            if let Some(v) = find_flag_prop(&def.tc_pr, local_name) {
                flag = v;
            }
        }
        for &reg in regions {
            for (def, _) in style_chain {
                for cond in def.tbl_style_pr.iter().filter(|c| c.region == reg) {
                    if let Some(v) = find_flag_prop(&cond.tc_pr, local_name) {
                        flag = v;
                    }
                }
            }
        }
        flag
    }

    #[derive(Clone, Copy)]
    pub(super) struct RegionBoundaryFlags {
        pub(super) top_outer: bool,
        pub(super) bottom_outer: bool,
        pub(super) left_outer: bool,
        pub(super) right_outer: bool,
    }

    pub(super) fn resolve_table_base_borders(
        tbl_pr: Option<&OoxmlElement>,
        style_chain: &[(&StyleDefinition, &StyleTableMargins)],
        theme: &ThemeCatalog,
    ) -> TableBorderBox {
        let mut box_b = TableBorderBox::default();
        for (def, _) in style_chain {
            box_b.apply_writes(&def.tbl_borders, BorderOwner::StyleDefault, theme);
            for cond in &def.tbl_style_pr {
                if cond.region == TableStyleRegion::WholeTable {
                    box_b.apply_writes(&cond.tbl_borders, BorderOwner::StyleDefault, theme);
                }
            }
        }
        if let Some(bdr) = tbl_pr.and_then(|p| find_wml_child(p, "tblBorders")) {
            box_b.apply_element(bdr, BorderOwner::TableDefault, theme);
        }
        box_b
    }

    pub(super) fn resolve_tbl_pr_ex_borders(
        tbl_pr_ex: &OoxmlElement,
        base: &TableBorderBox,
        theme: &ThemeCatalog,
    ) -> Option<TableBorderBox> {
        let bdr = find_wml_child(tbl_pr_ex, "tblBorders")?;
        let mut out = base.clone();
        out.apply_element(bdr, BorderOwner::RowEx, theme);
        Some(out)
    }

    pub(super) fn resolve_cell_border_box(
        tc_pr: Option<&OoxmlElement>,
        regions_with_bounds: &[(TableStyleRegion, RegionBoundaryFlags)],
        style_chain: &[(&StyleDefinition, &StyleTableMargins)],
        theme: &ThemeCatalog,
    ) -> CellBorderBox {
        let mut out = CellBorderBox::default();
        for (def, _) in style_chain {
            out.apply_writes(&def.tc_borders, BorderOwner::StyleDefault, theme);
            for cond in &def.tbl_style_pr {
                if cond.region == TableStyleRegion::WholeTable {
                    out.apply_writes(&cond.tc_borders, BorderOwner::StyleDefault, theme);
                }
            }
        }
        for &(reg, bounds) in regions_with_bounds {
            if reg == TableStyleRegion::WholeTable {
                continue;
            }
            for (def, _) in style_chain {
                for cond in &def.tbl_style_pr {
                    if cond.region == reg {
                        apply_cond_tbl_borders(
                            &mut out,
                            &cond.tbl_borders,
                            bounds,
                            BorderOwner::StyleConditional,
                            theme,
                        );
                        out.apply_writes(&cond.tc_borders, BorderOwner::StyleConditional, theme);
                    }
                }
            }
        }
        if let Some(bdr) = tc_pr.and_then(|p| find_wml_child(p, "tcBorders")) {
            out.apply_element(bdr, BorderOwner::Cell, theme);
        }
        out
    }

    fn apply_cond_tbl_borders(
        out: &mut CellBorderBox,
        writes: &[TableBorderWrite],
        bounds: RegionBoundaryFlags,
        owner: BorderOwner,
        theme: &ThemeCatalog,
    ) {
        if writes.is_empty() {
            return;
        }
        let mut tb = TableBorderBox::default();
        tb.apply_writes(writes, owner, theme);
        let top = if bounds.top_outer {
            &tb.top
        } else {
            &tb.inside_h
        };
        if !top.is_omitted() {
            out.top = top.clone();
        }
        let bottom = if bounds.bottom_outer {
            &tb.bottom
        } else {
            &tb.inside_h
        };
        if !bottom.is_omitted() {
            out.bottom = bottom.clone();
        }
        let left = if bounds.left_outer {
            &tb.left
        } else {
            &tb.inside_v
        };
        if !left.is_omitted() {
            out.left = left.clone();
        }
        let right = if bounds.right_outer {
            &tb.right
        } else {
            &tb.inside_v
        };
        if !right.is_omitted() {
            out.right = right.clone();
        }
    }
}

mod borders {
    use std::sync::Arc;

    use kurbo::Rect;
    use rocx_store::{OoxmlElement, TableBorderEdge, TableBorderWrite, XmlNamespace};

    use super::grid::ParsedTable;
    use crate::limits::{MAX_BORDER_WIDTH_PT, MAX_TABLE_DEPTH};
    use crate::line_break::wml_attr;
    use crate::model::{BorderBox, BorderEdgeKind};
    use crate::theme::{RgbColor, ThemeCatalog};

    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub(super) enum BorderOwner {
        StyleDefault = 0,
        TableDefault = 1,
        StyleConditional = 2,
        RowEx = 3,
        Cell = 4,
    }

    #[derive(Debug, Clone, PartialEq)]
    pub(super) struct BorderSpec {
        pub(super) style_val: Arc<str>,
        pub(super) width_pt: f64,
        pub(super) width_eighths: u32,
        pub(super) color: RgbColor,
        pub(super) shadow: bool,
        pub(super) owner: BorderOwner,
    }

    #[derive(Debug, Clone, PartialEq, Default)]
    pub(super) enum ThreeStateBorder {
        #[default]
        Omitted,
        None(BorderOwner),
        Edge(BorderSpec),
    }

    impl ThreeStateBorder {
        pub(super) const fn is_omitted(&self) -> bool {
            matches!(self, Self::Omitted)
        }

        pub(super) const fn owner(&self) -> Option<BorderOwner> {
            match self {
                Self::Omitted => None,
                Self::None(o) => Some(*o),
                Self::Edge(s) => Some(s.owner),
            }
        }

        pub(super) fn from_write(
            w: &TableBorderWrite,
            owner: BorderOwner,
            theme: &ThemeCatalog,
        ) -> Self {
            if matches!(w.val.as_str(), "nil" | "none") {
                return Self::None(owner);
            }
            let eighths = w.size_eighths_pt.unwrap_or(4).clamp(1, 96);
            let width_pt = (f64::from(eighths) / 8.0).clamp(0.5, MAX_BORDER_WIDTH_PT);
            let color = w
                .theme_color
                .as_deref()
                .and_then(|tc| {
                    theme.resolve_color_with_modifiers(
                        tc,
                        w.theme_tint.as_deref(),
                        w.theme_shade.as_deref(),
                    )
                })
                .or_else(|| w.color.as_deref().and_then(RgbColor::from_hex))
                .unwrap_or(RgbColor::new(0, 0, 0));
            Self::Edge(BorderSpec {
                style_val: Arc::from(w.val.as_str()),
                width_pt,
                width_eighths: eighths,
                color,
                shadow: w.shadow.unwrap_or(false),
                owner,
            })
        }

        pub(super) fn from_element(
            el: &OoxmlElement,
            owner: BorderOwner,
            theme: &ThemeCatalog,
        ) -> Self {
            let Some(val) = wml_attr(el, "val") else {
                return Self::Omitted;
            };
            if matches!(val, "nil" | "none") {
                return Self::None(owner);
            }
            let eighths = wml_attr(el, "sz")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .unwrap_or(4)
                .clamp(1, 96);
            let width_pt = (f64::from(eighths) / 8.0).clamp(0.5, MAX_BORDER_WIDTH_PT);
            let color = wml_attr(el, "themeColor")
                .and_then(|tc| {
                    theme.resolve_color_with_modifiers(
                        tc,
                        wml_attr(el, "themeTint"),
                        wml_attr(el, "themeShade"),
                    )
                })
                .or_else(|| wml_attr(el, "color").and_then(RgbColor::from_hex))
                .unwrap_or(RgbColor::new(0, 0, 0));
            let shadow =
                wml_attr(el, "shadow").is_some_and(|v| !matches!(v, "0" | "false" | "off"));
            Self::Edge(BorderSpec {
                style_val: Arc::from(val),
                width_pt,
                width_eighths: eighths,
                color,
                shadow,
                owner,
            })
        }
    }

    #[derive(Debug, Clone, Default)]
    pub(super) struct TableBorderBox {
        pub(super) top: ThreeStateBorder,
        pub(super) left: ThreeStateBorder,
        pub(super) bottom: ThreeStateBorder,
        pub(super) right: ThreeStateBorder,
        pub(super) inside_h: ThreeStateBorder,
        pub(super) inside_v: ThreeStateBorder,
    }

    impl TableBorderBox {
        pub(super) fn apply_writes(
            &mut self,
            writes: &[TableBorderWrite],
            owner: BorderOwner,
            theme: &ThemeCatalog,
        ) {
            for w in writes {
                let b = ThreeStateBorder::from_write(w, owner, theme);
                self.set_edge(w.edge, b);
            }
        }

        pub(super) fn apply_element(
            &mut self,
            container: &OoxmlElement,
            owner: BorderOwner,
            theme: &ThemeCatalog,
        ) {
            for node in &container.children {
                let Some(ce) = node.as_element() else {
                    continue;
                };
                if ce.namespace != XmlNamespace::Wml {
                    continue;
                }
                if let Some(edge) = parse_border_edge_name(ce.local_name.as_ref()) {
                    let b = ThreeStateBorder::from_element(ce, owner, theme);
                    self.set_edge(edge, b);
                }
            }
        }

        fn set_edge(&mut self, edge: TableBorderEdge, val: ThreeStateBorder) {
            if val.is_omitted() {
                return;
            }
            match edge {
                TableBorderEdge::Top => self.top = val,
                TableBorderEdge::Left => self.left = val,
                TableBorderEdge::Bottom => self.bottom = val,
                TableBorderEdge::Right => self.right = val,
                TableBorderEdge::InsideH => self.inside_h = val,
                TableBorderEdge::InsideV => self.inside_v = val,
                TableBorderEdge::Tl2Br | TableBorderEdge::Tr2Bl => {}
            }
        }
    }

    #[derive(Debug, Clone, Default)]
    pub(super) struct CellBorderBox {
        pub(super) top: ThreeStateBorder,
        pub(super) left: ThreeStateBorder,
        pub(super) bottom: ThreeStateBorder,
        pub(super) right: ThreeStateBorder,
        pub(super) inside_h: Option<ThreeStateBorder>,
        pub(super) inside_v: Option<ThreeStateBorder>,
        pub(super) tl2br: ThreeStateBorder,
        pub(super) tr2bl: ThreeStateBorder,
    }

    impl CellBorderBox {
        pub(super) fn apply_writes(
            &mut self,
            writes: &[TableBorderWrite],
            owner: BorderOwner,
            theme: &ThemeCatalog,
        ) {
            for w in writes {
                let b = ThreeStateBorder::from_write(w, owner, theme);
                self.set_edge(w.edge, b);
            }
        }

        pub(super) fn apply_element(
            &mut self,
            container: &OoxmlElement,
            owner: BorderOwner,
            theme: &ThemeCatalog,
        ) {
            for node in &container.children {
                let Some(ce) = node.as_element() else {
                    continue;
                };
                if ce.namespace != XmlNamespace::Wml {
                    continue;
                }
                if let Some(edge) = parse_border_edge_name(ce.local_name.as_ref()) {
                    let b = ThreeStateBorder::from_element(ce, owner, theme);
                    self.set_edge(edge, b);
                }
            }
        }

        fn set_edge(&mut self, edge: TableBorderEdge, val: ThreeStateBorder) {
            if val.is_omitted() {
                return;
            }
            match edge {
                TableBorderEdge::Top => self.top = val,
                TableBorderEdge::Left => self.left = val,
                TableBorderEdge::Bottom => self.bottom = val,
                TableBorderEdge::Right => self.right = val,
                TableBorderEdge::InsideH => self.inside_h = Some(val),
                TableBorderEdge::InsideV => self.inside_v = Some(val),
                TableBorderEdge::Tl2Br => self.tl2br = val,
                TableBorderEdge::Tr2Bl => self.tr2bl = val,
            }
        }
    }

    fn parse_border_edge_name(local: &str) -> Option<TableBorderEdge> {
        match local {
            "top" => Some(TableBorderEdge::Top),
            "left" | "start" => Some(TableBorderEdge::Left),
            "bottom" => Some(TableBorderEdge::Bottom),
            "right" | "end" => Some(TableBorderEdge::Right),
            "insideH" => Some(TableBorderEdge::InsideH),
            "insideV" => Some(TableBorderEdge::InsideV),
            "tl2br" => Some(TableBorderEdge::Tl2Br),
            "tr2bl" => Some(TableBorderEdge::Tr2Bl),
            _ => None,
        }
    }

    pub(super) fn style_weight(style: &str) -> u8 {
        match style {
            "nil" | "none" => 0,
            "dotted" => 1,
            "dashed" | "dashSmallGap" | "dotDash" | "dotDotDash" => 2,
            "thick" | "thinThickSmallGap" | "thickThinSmallGap" | "thinThickMediumGap"
            | "thickThinMediumGap" | "thinThickLargeGap" | "thickThinLargeGap" => 4,
            "double"
            | "thinThickThinSmallGap"
            | "thinThickThinMediumGap"
            | "thinThickThinLargeGap" => 5,
            "triple" => 6,
            _ => 3, // single and remaining named solid styles
        }
    }

    fn color_luminance_key(c: RgbColor) -> (u16, u16, u8) {
        let r = u16::from(c.r);
        let g = u16::from(c.g);
        let b = u16::from(c.b);
        (r + b + 2 * g, b + 2 * g, c.g)
    }

    pub(super) fn resolve_border_conflict(
        first: &ThreeStateBorder,
        second: &ThreeStateBorder,
        use_single_border: bool,
    ) -> Option<BorderSpec> {
        let _ = MAX_TABLE_DEPTH;
        if use_single_border {
            return match (first, second) {
                (ThreeStateBorder::Edge(a), ThreeStateBorder::Omitted)
                | (ThreeStateBorder::Omitted, ThreeStateBorder::Edge(a))
                | (ThreeStateBorder::None(_), ThreeStateBorder::Edge(a)) => Some(a.clone()),
                (ThreeStateBorder::Edge(_), ThreeStateBorder::Edge(b)) => Some(b.clone()),
                _ => None,
            };
        }
        match (first, second) {
            (ThreeStateBorder::Omitted, ThreeStateBorder::Edge(b))
            | (ThreeStateBorder::Edge(b), ThreeStateBorder::Omitted)
            | (ThreeStateBorder::None(_), ThreeStateBorder::Edge(b))
            | (ThreeStateBorder::Edge(b), ThreeStateBorder::None(_)) => Some(b.clone()),
            (ThreeStateBorder::Edge(a), ThreeStateBorder::Edge(b)) => {
                Some(pick_winning_edge(a, b).clone())
            }
            _ => None,
        }
    }

    fn pick_winning_edge<'a>(a: &'a BorderSpec, b: &'a BorderSpec) -> &'a BorderSpec {
        if a.width_eighths != b.width_eighths {
            return if a.width_eighths > b.width_eighths {
                a
            } else {
                b
            };
        }
        let sa = style_weight(&a.style_val);
        let sb = style_weight(&b.style_val);
        if sa != sb {
            return if sa > sb { a } else { b };
        }
        let ca = color_luminance_key(a.color);
        let cb = color_luminance_key(b.color);
        if ca != cb {
            return if ca < cb { a } else { b };
        }
        if a.owner != b.owner {
            return if a.owner > b.owner { a } else { b };
        }
        a
    }

    #[derive(Debug, Clone, Copy)]
    pub(super) struct FragRowSlice {
        pub(super) src_row_idx: usize,
        pub(super) y0: f64,
        pub(super) y1: f64,
    }

    #[derive(Debug, Clone, Copy)]
    pub(super) struct BorderRunEdges {
        pub(super) top_interior: bool,
        pub(super) bottom_interior: bool,
        pub(super) outer_sides_interior: bool,
    }

    pub(super) fn emit_fragment_borders(
        parsed: &ParsedTable,
        col_xs: &[f64],
        frag_rows: &[FragRowSlice],
        edges: BorderRunEdges,
    ) -> Vec<BorderBox> {
        if frag_rows.is_empty() || col_xs.len() < 2 {
            return Vec::new();
        }
        let mut out = Vec::new();
        let col_count = parsed.col_count;

        // Horizontal grid boundaries (0..=frag_rows.len()).
        for b_idx in 0..=frag_rows.len() {
            let y = if b_idx == 0 {
                frag_rows[0].y0
            } else {
                frag_rows[b_idx - 1].y1
            };
            let mut run_start_col = 0usize;
            let mut active_spec: Option<BorderSpec> = None;

            for c in 0..col_count {
                let spec = resolve_horizontal_cell_border(parsed, frag_rows, b_idx, c, edges);
                if same_border_visual(active_spec.as_ref(), spec.as_ref()) {
                    continue;
                }
                if let Some(prev) = active_spec.take() {
                    let (bx0, bx1) = super::ordered_pair(col_xs[run_start_col], col_xs[c]);
                    push_horiz_border(&mut out, &prev, bx0, bx1, y);
                }
                run_start_col = c;
                active_spec = spec;
            }
            if let Some(prev) = active_spec {
                let (bx0, bx1) = super::ordered_pair(col_xs[run_start_col], col_xs[col_count]);
                push_horiz_border(&mut out, &prev, bx0, bx1, y);
            }
        }

        // Vertical grid boundaries (0..=col_count).
        for (c, &x) in col_xs.iter().enumerate().take(col_count + 1) {
            let mut run_start_r = 0usize;
            let mut active_spec: Option<BorderSpec> = None;

            for (fr_idx, fr) in frag_rows.iter().enumerate() {
                let spec = resolve_vertical_cell_border(
                    parsed,
                    fr.src_row_idx,
                    c,
                    edges.outer_sides_interior,
                );
                if same_border_visual(active_spec.as_ref(), spec.as_ref()) {
                    continue;
                }
                if let Some(prev) = active_spec.take() {
                    push_vert_border(
                        &mut out,
                        &prev,
                        x,
                        frag_rows[run_start_r].y0,
                        frag_rows[fr_idx - 1].y1,
                    );
                }
                run_start_r = fr_idx;
                active_spec = spec;
            }
            if let Some(prev) = active_spec {
                push_vert_border(
                    &mut out,
                    &prev,
                    x,
                    frag_rows[run_start_r].y0,
                    frag_rows[frag_rows.len() - 1].y1,
                );
            }
        }

        out
    }

    fn resolve_horizontal_cell_border(
        parsed: &ParsedTable,
        frag_rows: &[FragRowSlice],
        boundary_idx: usize,
        col: usize,
        edges: BorderRunEdges,
    ) -> Option<BorderSpec> {
        if boundary_idx == 0 {
            let r0 = frag_rows[0].src_row_idx;
            let (ar, ac) = parsed.slot_map[r0][col]?;
            let cell = &parsed.rows[ar].cells[ac];
            let eff = effective_side(
                cell,
                &parsed.rows[r0],
                &parsed.table_borders,
                Side::Top,
                edges.top_interior,
            );
            return match eff {
                ThreeStateBorder::Edge(spec) => Some(spec),
                _ => None,
            };
        }
        if boundary_idx == frag_rows.len() {
            let r_last = frag_rows[frag_rows.len() - 1].src_row_idx;
            let (ar, ac) = parsed.slot_map[r_last][col]?;
            let cell = &parsed.rows[ar].cells[ac];
            let eff = effective_side(
                cell,
                &parsed.rows[r_last],
                &parsed.table_borders,
                Side::Bottom,
                edges.bottom_interior,
            );
            return match eff {
                ThreeStateBorder::Edge(spec) => Some(spec),
                _ => None,
            };
        }

        let r_above = frag_rows[boundary_idx - 1].src_row_idx;
        let r_below = frag_rows[boundary_idx].src_row_idx;
        let slot_a = parsed.slot_map[r_above][col];
        let slot_b = parsed.slot_map[r_below][col];
        if slot_a.is_some() && slot_a == slot_b {
            return None;
        }
        let cand_a = slot_a.map_or(ThreeStateBorder::Omitted, |(ar, ac)| {
            effective_side(
                &parsed.rows[ar].cells[ac],
                &parsed.rows[r_above],
                &parsed.table_borders,
                Side::Bottom,
                true,
            )
        });
        let cand_b = slot_b.map_or(ThreeStateBorder::Omitted, |(ar, ac)| {
            effective_side(
                &parsed.rows[ar].cells[ac],
                &parsed.rows[r_below],
                &parsed.table_borders,
                Side::Top,
                true,
            )
        });
        resolve_border_conflict(
            &cand_a,
            &cand_b,
            parsed.use_single_border_for_contiguous_cells,
        )
    }

    fn resolve_vertical_cell_border(
        parsed: &ParsedTable,
        row_idx: usize,
        boundary_col: usize,
        outer_sides_interior: bool,
    ) -> Option<BorderSpec> {
        let col_count = parsed.col_count;
        if boundary_col == 0 {
            let (ar, ac) = parsed.slot_map[row_idx][0]?;
            let eff = effective_side(
                &parsed.rows[ar].cells[ac],
                &parsed.rows[row_idx],
                &parsed.table_borders,
                Side::Left,
                outer_sides_interior,
            );
            return match eff {
                ThreeStateBorder::Edge(spec) => Some(spec),
                _ => None,
            };
        }
        if boundary_col == col_count {
            let (ar, ac) = parsed.slot_map[row_idx][col_count - 1]?;
            let eff = effective_side(
                &parsed.rows[ar].cells[ac],
                &parsed.rows[row_idx],
                &parsed.table_borders,
                Side::Right,
                outer_sides_interior,
            );
            return match eff {
                ThreeStateBorder::Edge(spec) => Some(spec),
                _ => None,
            };
        }

        let slot_l = parsed.slot_map[row_idx][boundary_col - 1];
        let slot_r = parsed.slot_map[row_idx][boundary_col];
        if slot_l.is_some() && slot_l == slot_r {
            return None;
        }
        let cand_l = slot_l.map_or(ThreeStateBorder::Omitted, |(ar, ac)| {
            effective_side(
                &parsed.rows[ar].cells[ac],
                &parsed.rows[row_idx],
                &parsed.table_borders,
                Side::Right,
                true,
            )
        });
        let cand_r = slot_r.map_or(ThreeStateBorder::Omitted, |(ar, ac)| {
            effective_side(
                &parsed.rows[ar].cells[ac],
                &parsed.rows[row_idx],
                &parsed.table_borders,
                Side::Left,
                true,
            )
        });
        resolve_border_conflict(
            &cand_l,
            &cand_r,
            parsed.use_single_border_for_contiguous_cells,
        )
    }

    #[derive(Clone, Copy)]
    enum Side {
        Top,
        Left,
        Bottom,
        Right,
    }

    fn effective_side(
        cell: &super::grid::ParsedCell,
        row: &super::grid::ParsedRow,
        table_borders: &TableBorderBox,
        side: Side,
        interior: bool,
    ) -> ThreeStateBorder {
        let cell_b = match side {
            Side::Top => &cell.borders.top,
            Side::Left => &cell.borders.left,
            Side::Bottom => &cell.borders.bottom,
            Side::Right => &cell.borders.right,
        };
        let cell_cand = if !cell_b.is_omitted() {
            cell_b.clone()
        } else if interior {
            match side {
                Side::Top | Side::Bottom => cell
                    .borders
                    .inside_h
                    .as_ref()
                    .filter(|b| !b.is_omitted())
                    .cloned()
                    .unwrap_or(ThreeStateBorder::Omitted),
                Side::Left | Side::Right => cell
                    .borders
                    .inside_v
                    .as_ref()
                    .filter(|b| !b.is_omitted())
                    .cloned()
                    .unwrap_or(ThreeStateBorder::Omitted),
            }
        } else {
            ThreeStateBorder::Omitted
        };

        let tbl_b = row.row_ex_borders.as_ref().unwrap_or(table_borders);
        let tbl_cand = match (side, interior) {
            (Side::Top | Side::Bottom, true) => tbl_b.inside_h.clone(),
            (Side::Left | Side::Right, true) => tbl_b.inside_v.clone(),
            (Side::Top, false) => tbl_b.top.clone(),
            (Side::Left, false) => tbl_b.left.clone(),
            (Side::Bottom, false) => tbl_b.bottom.clone(),
            (Side::Right, false) => tbl_b.right.clone(),
        };

        match (cell_cand.owner(), tbl_cand.owner()) {
            (None, None) => ThreeStateBorder::Omitted,
            (Some(_), None) => cell_cand,
            (None, Some(_)) => tbl_cand,
            (Some(co), Some(to)) => {
                if co >= to {
                    cell_cand
                } else {
                    tbl_cand
                }
            }
        }
    }

    pub(super) fn cell_horiz_border_pad_pt(
        parsed: &super::grid::ParsedTable,
        r_idx: usize,
        c_idx: usize,
    ) -> f64 {
        let cell = &parsed.rows[r_idx].cells[c_idx];
        let end_r = cell.vmerge_end_row.min(parsed.rows.len().saturating_sub(1));
        let top_w = match effective_side(
            cell,
            &parsed.rows[r_idx],
            &parsed.table_borders,
            Side::Top,
            r_idx > 0,
        ) {
            ThreeStateBorder::Edge(spec) => spec.width_pt,
            _ => 0.0,
        };
        let bot_w = match effective_side(
            cell,
            &parsed.rows[end_r],
            &parsed.table_borders,
            Side::Bottom,
            end_r + 1 < parsed.rows.len(),
        ) {
            ThreeStateBorder::Edge(spec) => spec.width_pt,
            _ => 0.0,
        };
        0.5 * top_w + 0.5 * bot_w
    }

    fn same_border_visual(a: Option<&BorderSpec>, b: Option<&BorderSpec>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(x), Some(y)) => {
                x.style_val == y.style_val
                    && (x.width_pt - y.width_pt).abs() < 1e-6
                    && x.color == y.color
                    && x.shadow == y.shadow
            }
            _ => false,
        }
    }

    fn push_horiz_border(out: &mut Vec<BorderBox>, spec: &BorderSpec, x0: f64, x1: f64, y: f64) {
        if x1 <= x0 {
            return;
        }
        let half = spec.width_pt * 0.5;
        out.push(BorderBox {
            edge: BorderEdgeKind::TableCell,
            rect: Rect::new(x0, y - half, x1, y + half),
            style_val: Arc::clone(&spec.style_val),
            width_pt: spec.width_pt,
            color: spec.color,
            shadow: spec.shadow,
        });
    }

    fn push_vert_border(out: &mut Vec<BorderBox>, spec: &BorderSpec, x: f64, y0: f64, y1: f64) {
        if y1 <= y0 {
            return;
        }
        let half = spec.width_pt * 0.5;
        out.push(BorderBox {
            edge: BorderEdgeKind::TableCell,
            rect: Rect::new(x - half, y0, x + half, y1),
            style_val: Arc::clone(&spec.style_val),
            width_pt: spec.width_pt,
            color: spec.color,
            shadow: spec.shadow,
        });
    }

    pub(super) fn push_diagonal_borders(
        out: &mut Vec<BorderBox>,
        borders: &CellBorderBox,
        crect: Rect,
    ) {
        if crect.width() <= 0.0 || crect.height() <= 0.0 {
            return;
        }
        if let ThreeStateBorder::Edge(spec) = &borders.tl2br {
            out.push(BorderBox {
                edge: BorderEdgeKind::TableCellTl2Br,
                rect: crect,
                style_val: Arc::clone(&spec.style_val),
                width_pt: spec.width_pt,
                color: spec.color,
                shadow: spec.shadow,
            });
        }
        if let ThreeStateBorder::Edge(spec) = &borders.tr2bl {
            out.push(BorderBox {
                edge: BorderEdgeKind::TableCellTr2Bl,
                rect: crect,
                style_val: Arc::clone(&spec.style_val),
                width_pt: spec.width_pt,
                color: spec.color,
                shadow: spec.shadow,
            });
        }
    }

    fn effective_separated_side(
        cell: &super::grid::ParsedCell,
        row: &super::grid::ParsedRow,
        table_borders: &TableBorderBox,
        side: Side,
        has_table_perimeter: bool,
    ) -> ThreeStateBorder {
        let cell_b = match side {
            Side::Top => &cell.borders.top,
            Side::Left => &cell.borders.left,
            Side::Bottom => &cell.borders.bottom,
            Side::Right => &cell.borders.right,
        };
        if !cell_b.is_omitted() {
            return cell_b.clone();
        }
        let cell_in = match side {
            Side::Top | Side::Bottom => cell.borders.inside_h.as_ref(),
            Side::Left | Side::Right => cell.borders.inside_v.as_ref(),
        };
        if let Some(b) = cell_in.filter(|b| !b.is_omitted()) {
            return b.clone();
        }
        let tbl_b = row.row_ex_borders.as_ref().unwrap_or(table_borders);
        let inside = match side {
            Side::Top | Side::Bottom => &tbl_b.inside_h,
            Side::Left | Side::Right => &tbl_b.inside_v,
        };
        if !inside.is_omitted() {
            return inside.clone();
        }
        if !has_table_perimeter {
            return match side {
                Side::Top => tbl_b.top.clone(),
                Side::Left => tbl_b.left.clone(),
                Side::Bottom => tbl_b.bottom.clone(),
                Side::Right => tbl_b.right.clone(),
            };
        }
        ThreeStateBorder::Omitted
    }

    pub(super) fn push_separated_cell_borders(
        out: &mut Vec<BorderBox>,
        parsed: &ParsedTable,
        r_idx: usize,
        end_r: usize,
        cell: &super::grid::ParsedCell,
        crect: Rect,
    ) {
        if crect.width() <= 0.0 || crect.height() <= 0.0 {
            return;
        }
        let row_top = &parsed.rows[r_idx];
        let row_bot = &parsed.rows[end_r];
        let has_perim = parsed.cell_spacing_pt > 0.0;
        if let ThreeStateBorder::Edge(spec) =
            effective_separated_side(cell, row_top, &parsed.table_borders, Side::Top, has_perim)
        {
            push_horiz_border(out, &spec, crect.x0, crect.x1, crect.y0);
        }
        if let ThreeStateBorder::Edge(spec) = effective_separated_side(
            cell,
            row_bot,
            &parsed.table_borders,
            Side::Bottom,
            has_perim,
        ) {
            push_horiz_border(out, &spec, crect.x0, crect.x1, crect.y1);
        }
        let (vis_left_side, vis_right_side) = if parsed.bidi_visual {
            (Side::Right, Side::Left)
        } else {
            (Side::Left, Side::Right)
        };
        if let ThreeStateBorder::Edge(spec) = effective_separated_side(
            cell,
            row_top,
            &parsed.table_borders,
            vis_left_side,
            has_perim,
        ) {
            push_vert_border(out, &spec, crect.x0, crect.y0, crect.y1);
        }
        if let ThreeStateBorder::Edge(spec) = effective_separated_side(
            cell,
            row_top,
            &parsed.table_borders,
            vis_right_side,
            has_perim,
        ) {
            push_vert_border(out, &spec, crect.x1, crect.y0, crect.y1);
        }
    }

    pub(super) fn emit_table_perimeter_borders(
        out: &mut Vec<BorderBox>,
        parsed: &ParsedTable,
        table_rect: Rect,
    ) {
        let tb = &parsed.table_borders;
        if let ThreeStateBorder::Edge(spec) = &tb.top {
            push_horiz_border(out, spec, table_rect.x0, table_rect.x1, table_rect.y0);
        }
        if let ThreeStateBorder::Edge(spec) = &tb.bottom {
            push_horiz_border(out, spec, table_rect.x0, table_rect.x1, table_rect.y1);
        }
        let (vis_left, vis_right) = if parsed.bidi_visual {
            (&tb.right, &tb.left)
        } else {
            (&tb.left, &tb.right)
        };
        if let ThreeStateBorder::Edge(spec) = vis_left {
            push_vert_border(out, spec, table_rect.x0, table_rect.y0, table_rect.y1);
        }
        if let ThreeStateBorder::Edge(spec) = vis_right {
            push_vert_border(out, spec, table_rect.x1, table_rect.y0, table_rect.y1);
        }
    }
}

mod row_pagination {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Arc;

    use kurbo::Rect;
    use rocx_contracts::{AuthorColorIndex, NodeId, PartId};

    use super::borders::{
        BorderRunEdges, FragRowSlice, emit_fragment_borders, emit_table_perimeter_borders,
        push_diagonal_borders, push_separated_cell_borders,
    };
    use super::grid::{
        CellVAlign, FloatHorzAnchor, FloatVertAnchor, FloatXSpec, FloatYSpec, ParsedRow,
        ParsedTable, RowHeightSpec, TableAlign, TableFloatSpec, parse_table_structure,
        solve_column_widths,
    };
    use super::{ParaCommentSpan, TablePassServices};
    use crate::LayoutError;
    use crate::cascade::effective_p_pr_for_mode;
    use crate::compat::{CompatibilityProfile, CompatibilityRule};
    use crate::drawing::{DrawingWrapKind, DrawingWrapPaddingPt, DrawingWrapText, WrapObstacle};
    use crate::fields::{
        FieldEvalCtx, FieldSettlementState, ResolvedInlinePiece,
        resolve_paragraph_tokens_with_citation_positions,
    };
    use crate::limits::{MAX_PARAGRAPH_SPACING_PT, MAX_TABLE_DEPTH};
    use crate::line_break::{
        ActiveColumnPage, BuildParagraphInput, BuiltParagraphLines, NoteMarkContext,
        PaginationCursor, ParagraphBorderSuppression, PrewalkedParagraph,
        advance_column_or_page_cursor, advance_paragraph_marker, at_column_top,
        border_group_matches, build_paragraph_decorations_with_suppression,
        build_paragraph_lines, compute_inter_paragraph_gap, count_fitting_lines,
        default_page_info, extract_outline_level, find_wml_child, measure_pieces_min_max_width,
        next_para_continues_border_group, para_bottom_border_pad_pt, para_top_border_pad_pt,
        record_settled_para_metadata, translate_line_box, wml_attr,
    };
    use crate::model::{
        BlockBox, BorderBox, ParagraphBox, ShadingBox, ShadingKind, TableBox, TableCellBox,
        TableRowBox,
    };
    use crate::numbering::ResolvedListItem;
    use crate::walker::{
        MarkupWalkOptions, StoryBlock, StoryParagraph, walk_paragraph_inlines_for_story,
    };

    #[derive(Debug, Clone)]
    struct CellRawParagraph {
        pre: PrewalkedParagraph,
        pieces: Vec<ResolvedInlinePiece>,
        marker: Option<ResolvedListItem>,
        tc_entries: Vec<(String, u8, Option<String>)>,
        xe_entries: Vec<crate::fields::CollectedXeField>,
        seq_entries: Vec<(String, u32)>,
        ta_entries: Vec<crate::fields::CollectedTaField>,
        self_stat_words: u64,
        self_stat_chars: u64,
        citation_positions: Vec<(usize, String)>,
    }

    #[derive(Debug, Clone)]
    enum CellRawItem {
        Paragraph(Box<CellRawParagraph>),
        NestedTable(super::StoryTable),
    }

    #[derive(Debug, Clone)]
    pub(crate) enum CellBuiltBlock {
        Paragraph(Box<BuiltParagraphLines>),
        NestedTable(Box<PreparedTable>),
    }

    #[derive(Debug, Clone)]
    pub(crate) struct PreparedTable {
        parsed: ParsedTable,
        col_widths_pt: Vec<f64>,
        table_width_pt: f64,
        table_x0_offset_pt: f64,
        row_heights_pt: Vec<f64>,
        cell_blocks: Vec<Vec<Vec<CellBuiltBlock>>>,
        cell_content_heights: Vec<Vec<f64>>,
        header_count: usize,
        header_height_pt: f64,
        allow_space_of_same_style_in_table: bool,
    }

    impl PreparedTable {
        pub(crate) fn total_height_pt(&self) -> f64 {
            self.row_heights_pt.iter().sum()
        }

        pub(crate) fn first_row_height_pt(&self) -> f64 {
            self.row_heights_pt.first().copied().unwrap_or(14.0)
        }

        pub(crate) const fn node_id(&self) -> super::NodeId {
            self.parsed.node_id
        }

        pub(crate) const fn is_floating(&self) -> bool {
            self.parsed.float_spec.is_some()
        }

        pub(crate) fn is_float_vert_anchor_text(&self) -> bool {
            self.parsed
                .float_spec
                .is_some_and(|fp| fp.vert_anchor == FloatVertAnchor::Text)
        }

        pub(crate) fn collect_comment_spans(
            &self,
            out: &mut BTreeMap<(PartId, NodeId), Vec<ParaCommentSpan>>,
        ) {
            for row in &self.cell_blocks {
                for cell in row {
                    for blk in cell {
                        match blk {
                            CellBuiltBlock::Paragraph(p) => {
                                p.collect_comment_spans(out);
                            }
                            CellBuiltBlock::NestedTable(nt) => {
                                nt.collect_comment_spans(out);
                            }
                        }
                    }
                }
            }
        }

        pub(crate) fn count_body_words_and_chars(&self) -> (u64, u64) {
            let mut words = 0u64;
            let mut chars = 0u64;
            for row in &self.cell_blocks {
                for cell in row {
                    for blk in cell {
                        match blk {
                            CellBuiltBlock::Paragraph(p) => {
                                let (w, c) = p.body_words_and_chars();
                                words = words.saturating_add(w);
                                chars = chars.saturating_add(c);
                            }
                            CellBuiltBlock::NestedTable(nt) => {
                                let (w, c) = nt.count_body_words_and_chars();
                                words = words.saturating_add(w);
                                chars = chars.saturating_add(c);
                            }
                        }
                    }
                }
            }
            (words, chars)
        }

        pub(crate) fn collect_citation_tags(&self, out: &mut Vec<String>) {
            for row in &self.cell_blocks {
                for cell in row {
                    for blk in cell {
                        match blk {
                            CellBuiltBlock::Paragraph(p) => {
                                for tag in &p.citation_tags {
                                    if !out.iter().any(|existing| existing == tag) {
                                        out.push(tag.clone());
                                    }
                                }
                            }
                            CellBuiltBlock::NestedTable(nt) => nt.collect_citation_tags(out),
                        }
                    }
                }
            }
        }

        pub(crate) fn has_bookmark_markers(&self) -> bool {
            self.cell_blocks.iter().any(|row| {
                row.iter().any(|cell| {
                    cell.iter().any(|blk| match blk {
                        CellBuiltBlock::Paragraph(p) => {
                            !p.bookmark_starts.is_empty()
                                || !p.bookmark_ends.is_empty()
                                || !p.bookmarks.is_empty()
                        }
                        CellBuiltBlock::NestedTable(nt) => nt.has_bookmark_markers(),
                    })
                })
            })
        }
    }

    pub(crate) fn prepare_table_for_pass(
        story: &super::StoryTable,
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

        let cell_blocks =
            build_all_cell_blocks(&parsed, raw_items, &col_widths_pt, depth, services)?;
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

    fn evaluate_table_formula_results(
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

    fn pre_evaluate_cell_items(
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

    fn resolve_cell_paragraph(
        parsed: &ParsedTable,
        cell: &super::grid::ParsedCell,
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

    fn measure_all_cells_min_max(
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
                    RowHeightSpec::Exact(h) | RowHeightSpec::AtLeast(h) if !cell.no_wrap => (h
                        - 2.0 * row.cell_spacing_pt
                        - cell.margins.top
                        - cell.margins.bottom)
                        .max(12.0),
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

    fn resolve_row_w_offsets(
        parsed: &ParsedTable,
        row: &ParsedRow,
        table_width_pt: f64,
    ) -> (f64, f64) {
        let mut wb = if row.grid_before == 0 {
            super::grid::resolve_width_against(row.w_before, table_width_pt).unwrap_or(0.0)
        } else {
            0.0
        };
        let mut wa = if row.grid_after == 0 {
            super::grid::resolve_width_against(row.w_after, table_width_pt).unwrap_or(0.0)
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

    fn row_has_x_offset(parsed: &ParsedTable, row: &ParsedRow, table_width_pt: f64) -> bool {
        let (wb, wa) = resolve_row_w_offsets(parsed, row, table_width_pt);
        wb > 0.0 || wa > 0.0
    }

    fn effective_row_col_widths(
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
        col_widths_pt.iter().map(|&w| (w * scale).max(1.0)).collect()
    }

    fn row_col_xs_and_bounds(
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
            super::ordered_pair(xs[start_c], xs[end_c])
        } else {
            (row_origin, row_origin + widths.iter().sum::<f64>())
        };
        (xs, rx0, rx1)
    }

    fn build_all_cell_blocks(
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
                let inner_w = (cell_w
                    - 2.0 * row.cell_spacing_pt
                    - cell.margins.left
                    - cell.margins.right)
                    .max(1.0);
                let vert_budget = match row.height_spec {
                    RowHeightSpec::Exact(h) if !cell.no_wrap => (h
                        - 2.0 * row.cell_spacing_pt
                        - cell.margins.top
                        - cell.margins.bottom)
                        .max(12.0),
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

    #[derive(Clone, Copy)]
    struct CellBuildFlags {
        no_wrap: bool,
        fit_text: bool,
        depth: usize,
        text_direction: rocx_fonts::TextDirection,
        vert_budget: f64,
    }

    fn max_line_fit_ratio(built: &BuiltParagraphLines, inner_w: f64) -> f64 {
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

    fn scale_pieces_horizontally(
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
                        ((f64::from(style.horizontal_scale_pct) * scale).floor() as u16)
                            .clamp(1, 600);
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

    fn clamp_fitted_lines_to_width(built: &mut BuiltParagraphLines, inner_w: f64) {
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
            line.rect = Rect::new(
                min_x,
                line.rect.y0,
                min_x + avail_w,
                line.rect.y1,
            );
        }
    }

    fn build_single_cell_blocks(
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

    fn apply_change_bar_to_cell_blocks(blocks: &mut [CellBuiltBlock], color: AuthorColorIndex) {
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

    fn cell_blocks_have_any_line(blocks: &[CellBuiltBlock]) -> bool {
        blocks.iter().any(|blk| match blk {
            CellBuiltBlock::Paragraph(p) => !p.lines.is_empty(),
            CellBuiltBlock::NestedTable(nt) => nt
                .cell_blocks
                .iter()
                .any(|row| row.iter().any(|c| cell_blocks_have_any_line(c))),
        })
    }

    fn compute_cell_content_heights(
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

    fn cell_para_gap(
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

    fn is_empty_cell_para(p: &BuiltParagraphLines) -> bool {
        p.lines.is_empty() && p.utf16_len == 0
    }

    fn cell_has_only_empty_paras(blocks: &[CellBuiltBlock]) -> bool {
        blocks
            .iter()
            .all(|b| matches!(b, CellBuiltBlock::Paragraph(p) if is_empty_cell_para(p)))
    }

    fn is_suppressed_hide_mark_para(
        blocks: &[CellBuiltBlock],
        idx: usize,
        p: &BuiltParagraphLines,
        hide_mark: bool,
    ) -> bool {
        hide_mark
            && is_empty_cell_para(p)
            && (idx + 1 == blocks.len() || cell_has_only_empty_paras(blocks))
    }

    fn vertical_para_height_pt(p: &BuiltParagraphLines) -> f64 {
        if p.lines.is_empty() {
            p.empty_line_height_pt
        } else {
            p.lines
                .iter()
                .map(|l| l.rect.height())
                .fold(0.0_f64, f64::max)
        }
    }

    fn measure_cell_blocks_height(
        blocks: &[CellBuiltBlock],
        fixed_spacing: bool,
        allow_same_style_space: bool,
        hide_mark: bool,
    ) -> f64 {
        if hide_mark && cell_has_only_empty_paras(blocks) {
            return 0.0;
        }
        let mut y = 0.0_f64;
        let mut prev_para: Option<&BuiltParagraphLines> = None;
        let mut idx = 0usize;
        while idx < blocks.len() {
            match &blocks[idx] {
                CellBuiltBlock::Paragraph(p) if p.vertical_mode.is_vertical_flow() => {
                    if let Some(pr) = prev_para {
                        y += pr
                            .para_style
                            .space_after_pt
                            .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
                    }
                    let mut band_h = 0.0_f64;
                    let mut last_vert: Option<&BuiltParagraphLines> = None;
                    while idx < blocks.len()
                        && let CellBuiltBlock::Paragraph(vp) = &blocks[idx]
                        && vp.vertical_mode.is_vertical_flow()
                    {
                        if !is_suppressed_hide_mark_para(blocks, idx, vp, hide_mark) {
                            band_h = band_h.max(vertical_para_height_pt(vp));
                            last_vert = Some(vp);
                        }
                        idx += 1;
                    }
                    y += band_h;
                    prev_para = last_vert;
                }
                CellBuiltBlock::Paragraph(p) => {
                    if is_suppressed_hide_mark_para(blocks, idx, p, hide_mark) {
                        idx += 1;
                        continue;
                    }
                    let (gap, _, _) = cell_para_gap(
                        prev_para,
                        p,
                        false,
                        fixed_spacing,
                        allow_same_style_space,
                    );
                    let prev_same = prev_para.is_some_and(|pr| border_group_matches(pr, p));
                    let next_para = blocks.get(idx + 1).and_then(|n| match n {
                        CellBuiltBlock::Paragraph(np)
                            if !np.vertical_mode.is_vertical_flow() =>
                        {
                            Some(np.as_ref())
                        }
                        _ => None,
                    });
                    let next_same = next_para_continues_border_group(p, next_para);
                    let pad_t = para_top_border_pad_pt(p, prev_same);
                    let pad_b = para_bottom_border_pad_pt(p, next_same);
                    y += gap + pad_t + paragraph_natural_height(p) + pad_b;
                    prev_para = Some(p);
                    idx += 1;
                }
                CellBuiltBlock::NestedTable(tbl) => {
                    if let Some(pr) = prev_para {
                        y += pr.para_style.space_after_pt;
                    }
                    y += tbl.total_height_pt();
                    prev_para = None;
                    idx += 1;
                }
            }
        }
        if let Some(pr) = prev_para
            && !pr.vertical_mode.is_vertical_flow()
        {
            y += pr
                .para_style
                .space_after_pt
                .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
        }
        y
    }

    fn paragraph_natural_height(p: &BuiltParagraphLines) -> f64 {
        if p.lines.is_empty() {
            p.empty_line_height_pt
        } else {
            p.lines.iter().map(|l| l.rect.height()).sum()
        }
    }

    fn solve_row_heights(parsed: &ParsedTable, cell_content_heights: &[Vec<f64>]) -> Vec<f64> {
        let row_count = parsed.rows.len();
        let mut row_heights = vec![0.0_f64; row_count];

        for (r_idx, row) in parsed.rows.iter().enumerate() {
            let mut max_single = 0.0_f64;
            for (c_idx, cell) in row.cells.iter().enumerate() {
                if cell.is_vmerge_continue || cell.row_span > 1 {
                    continue;
                }
                let ch = cell_content_heights[r_idx][c_idx];
                let border_pad = super::borders::cell_horiz_border_pad_pt(parsed, r_idx, c_idx);
                let spacing_pad = 2.0 * row.cell_spacing_pt;
                let total = cell.margins.top + ch + cell.margins.bottom + border_pad + spacing_pad;
                max_single = max_single.max(total);
            }
            row_heights[r_idx] = match row.height_spec {
                RowHeightSpec::Exact(h) => h.max(1.0),
                RowHeightSpec::AtLeast(h) => max_single.max(h),
                RowHeightSpec::Auto => max_single,
            };
        }

        // Collect vertical merges and sort by ending row so final merged row reserves overflow.
        let mut merges: Vec<(usize, usize, usize, f64)> = Vec::new();
        for (r_idx, row) in parsed.rows.iter().enumerate() {
            for (c_idx, cell) in row.cells.iter().enumerate() {
                if !cell.is_vmerge_continue && cell.row_span >= 2 {
                    let border_pad = super::borders::cell_horiz_border_pad_pt(parsed, r_idx, c_idx);
                    let spacing_pad = row.cell_spacing_pt
                        + parsed
                            .rows
                            .get(cell.vmerge_end_row)
                            .map_or(row.cell_spacing_pt, |er| er.cell_spacing_pt);
                    let needed = cell.margins.top
                        + cell_content_heights[r_idx][c_idx]
                        + cell.margins.bottom
                        + border_pad
                        + spacing_pad;
                    merges.push((r_idx, cell.vmerge_end_row, c_idx, needed));
                }
            }
        }
        merges.sort_by_key(|m| (m.1, m.0));

        for (start_r, end_r, _, needed) in merges {
            let current_sum: f64 = row_heights[start_r..=end_r].iter().sum();
            if needed > current_sum {
                let deficit = needed - current_sum;
                let target_r = (start_r..=end_r)
                    .rev()
                    .find(|&k| !matches!(parsed.rows[k].height_spec, RowHeightSpec::Exact(_)))
                    .unwrap_or(end_r);
                if !matches!(parsed.rows[target_r].height_spec, RowHeightSpec::Exact(_)) {
                    row_heights[target_r] += deficit;
                }
            }
        }

        row_heights
    }

    fn count_leading_header_rows(rows: &[ParsedRow]) -> usize {
        let mut count = 0usize;
        for r in rows {
            if r.is_tbl_header {
                count += 1;
            } else {
                break;
            }
        }
        if count >= rows.len() { 0 } else { count }
    }

    pub(crate) fn paginate_table_across_pages(
        pages: &mut Vec<ActiveColumnPage>,
        mut cursor: PaginationCursor<'_>,
        table: &PreparedTable,
        compat: &CompatibilityProfile,
        settlement: &mut FieldSettlementState,
    ) -> Result<(), LayoutError> {
        if table.parsed.rows.is_empty() {
            return Ok(());
        }

        // Advance past previous paragraph's spaceAfter before placing an inline table
        // or a text-anchored/inline floating table. Page/margin-anchored floats do not
        // interrupt body paragraph spacing unless they actually advance cursor_y.
        if let Some(ap) = pages.last_mut() {
            let needs_flow_advance = table.parsed.float_spec.is_none_or(|fp| {
                fp.vert_anchor == FloatVertAnchor::Text
                    || fp.y_spec == Some(FloatYSpec::Inline)
            });
            if needs_flow_advance {
                ap.sync_for_horizontal_flow();
                let ignore_space_for_wrap = table.parsed.float_spec.is_none()
                    && !ap.wrap_obstacles.is_empty()
                    && compat.applies(CompatibilityRule::LayoutRawTableWidth);
                if !ignore_space_for_wrap
                    && !at_column_top(Some(ap))
                    && let Some(prev_p) = ap.last_para_in_col.as_deref()
                {
                    ap.cursor_y += prev_p.para_style.space_after_pt;
                }
                ap.last_para_in_col = None;
                ap.continued_border_para = None;
            }
        }

        // Handle floating table (`w:tblpPr`) + `DoNotBreakWrappedTables` + wrap obstacles.
        if let Some(fp) = table.parsed.float_spec {
            let usable_page_h = {
                let ap = pages.last().expect("active page");
                (ap.spec.height_pt - ap.spec.margin_bottom_pt - ap.col_top_pt()).max(18.0)
            };
            let total_h = table.total_height_pt();
            let keep_whole = compat.applies(CompatibilityRule::DoNotBreakWrappedTables)
                && total_h <= usable_page_h + 0.5;
            if keep_whole {
                let fits_here = if cursor.virtual_unbounded {
                    true
                } else {
                    let ap = pages.last().expect("active page");
                    let col_bottom = ap.spec.height_pt - ap.spec.margin_bottom_pt;
                    let x0 = compute_float_x(ap, fp, table.table_width_pt);
                    let start_y = avoid_float_overlap_y(
                        ap,
                        fp,
                        x0,
                        compute_float_y(ap, fp, total_h),
                        table.table_width_pt,
                        total_h,
                    );
                    start_y + total_h <= col_bottom + 0.5
                };
                if !fits_here && !at_column_top(pages.last()) {
                    advance_column_or_page_cursor(pages, &mut cursor)?;
                }
                let ap = pages.last_mut().expect("active page");
                let x0 = compute_float_x(ap, fp, table.table_width_pt);
                let raw_y0 = compute_float_y(ap, fp, total_h);
                let y0 = avoid_float_overlap_y(
                    ap,
                    fp,
                    x0,
                    raw_y0,
                    table.table_width_pt,
                    total_h,
                );
                emit_whole_table_on_page(
                    ap,
                    table,
                    x0,
                    y0,
                    cursor.fixed_spacing,
                    cursor.collect_tc,
                    settlement,
                );
                let rect = Rect::new(x0, y0, x0 + table.table_width_pt, y0 + total_h);
                if register_float_table_obstacle_and_cursor(ap, fp, rect) {
                    ap.last_para_in_col = None;
                    ap.continued_border_para = None;
                }
                return Ok(());
            }
            return paginate_table_fragments(pages, &mut cursor, table, Some(fp), compat, settlement);
        }

        paginate_table_fragments(pages, &mut cursor, table, None, compat, settlement)
    }

    fn compute_float_x(ap: &ActiveColumnPage, fp: TableFloatSpec, table_w: f64) -> f64 {
        let col = &ap.spec.columns[ap.cur_col_idx];
        let (ax0, ax1) = match fp.horz_anchor {
            FloatHorzAnchor::Page => (0.0, ap.spec.width_pt),
            FloatHorzAnchor::Margin => (
                ap.spec.margin_left_pt,
                (ap.spec.width_pt - ap.spec.margin_right_pt).max(ap.spec.margin_left_pt),
            ),
            FloatHorzAnchor::Text => {
                let cx0 = ap.spec.margin_left_pt + col.x_offset_pt;
                (cx0, cx0 + col.width_pt)
            }
        };
        match fp.x_spec {
            Some(FloatXSpec::Left) => ax0,
            Some(FloatXSpec::Center) => ax0 + ((ax1 - ax0) - table_w) * 0.5,
            Some(FloatXSpec::Right) => ax1 - table_w,
            None => ax0 + fp.x_pt,
        }
    }

    fn compute_float_y(ap: &ActiveColumnPage, fp: TableFloatSpec, table_h: f64) -> f64 {
        let (ay0, ay1) = match fp.vert_anchor {
            FloatVertAnchor::Page => (0.0, ap.spec.height_pt),
            FloatVertAnchor::Margin => (
                ap.spec.margin_top_pt,
                (ap.spec.height_pt - ap.spec.margin_bottom_pt).max(ap.spec.margin_top_pt),
            ),
            FloatVertAnchor::Text => (ap.cursor_y, ap.spec.height_pt - ap.spec.margin_bottom_pt),
        };
        match fp.y_spec {
            Some(FloatYSpec::Inline) => ap.cursor_y,
            Some(FloatYSpec::Top) => ay0,
            Some(FloatYSpec::Center) => ay0 + ((ay1 - ay0) - table_h) * 0.5,
            Some(FloatYSpec::Bottom) => ay1 - table_h,
            None => {
                let y = ay0 + fp.y_pt;
                match fp.vert_anchor {
                    FloatVertAnchor::Page | FloatVertAnchor::Margin => {
                        y.clamp(0.0, (ap.spec.height_pt - 12.0).max(0.0))
                    }
                    FloatVertAnchor::Text => y.max(0.0),
                }
            }
        }
    }

    fn avoid_float_overlap_y(
        ap: &ActiveColumnPage,
        fp: TableFloatSpec,
        x0: f64,
        mut y0: f64,
        table_w: f64,
        est_h: f64,
    ) -> f64 {
        if !fp.overlap_never {
            return y0;
        }
        let fx0 = x0 - fp.left_from_text_pt;
        let fx1 = x0 + table_w + fp.right_from_text_pt;
        for _ in 0..ap.wrap_obstacles.len().max(1) {
            let fy0 = y0 - fp.top_from_text_pt;
            let fy1 = y0 + est_h + fp.bottom_from_text_pt;
            let mut pushed = false;
            for obs in &ap.wrap_obstacles {
                if obs.wrap_kind == DrawingWrapKind::None {
                    continue;
                }
                if fx1 > obs.outer_rect.x0 + 0.5
                    && fx0 < obs.outer_rect.x1 - 0.5
                    && fy1 > obs.outer_rect.y0 + 0.5
                    && fy0 < obs.outer_rect.y1 - 0.5
                {
                    let next_y = obs.outer_rect.y1 + fp.top_from_text_pt;
                    if next_y > y0 + 0.1 {
                        y0 = next_y;
                        pushed = true;
                    }
                }
            }
            if !pushed {
                break;
            }
        }
        y0
    }

    fn register_float_table_obstacle_and_cursor(
        ap: &mut ActiveColumnPage,
        fp: TableFloatSpec,
        rect: Rect,
    ) -> bool {
        let obs_rect = Rect::new(
            rect.x0 - fp.left_from_text_pt,
            rect.y0 - fp.top_from_text_pt,
            rect.x1 + fp.right_from_text_pt,
            rect.y1 + fp.bottom_from_text_pt,
        );
        ap.wrap_obstacles.push(WrapObstacle {
            outer_rect: obs_rect,
            wrap_kind: DrawingWrapKind::Square,
            wrap_text: DrawingWrapText::BothSides,
            dist: DrawingWrapPaddingPt {
                left: fp.left_from_text_pt,
                top: fp.top_from_text_pt,
                right: fp.right_from_text_pt,
                bottom: fp.bottom_from_text_pt,
            },
            polygon_pt: Arc::from([]),
        });
        let col = &ap.spec.columns[ap.cur_col_idx];
        let col_x0 = ap.spec.margin_left_pt + col.x_offset_pt;
        let col_x1 = col_x0 + col.width_pt;
        let side_room = (obs_rect.x0 - col_x0).max(col_x1 - obs_rect.x1);
        let prev_y = ap.cursor_y;
        if fp.y_spec == Some(FloatYSpec::Inline) || side_room < 36.0 {
            ap.cursor_y = ap.cursor_y.max(rect.y1 + fp.bottom_from_text_pt);
        }
        ap.cursor_y > prev_y + 1e-6
    }

    fn emit_whole_table_on_page(
        ap: &mut ActiveColumnPage,
        table: &PreparedTable,
        x0: f64,
        y0: f64,
        fixed_spacing: bool,
        collect_tc: bool,
        settlement: &mut FieldSettlementState,
    ) {
        let slices: Vec<RowFragBuild> = (0..table.parsed.rows.len())
            .map(|r| RowFragBuild {
                src_row_idx: r,
                is_repeated_header: false,
                is_row_continuation: false,
                height_pt: table.row_heights_pt[r],
                cell_slices: None,
            })
            .collect();
        let table_box = materialize_table_box(
            ap,
            table,
            &slices,
            MaterializePos {
                x0,
                y0,
                fixed_spacing,
                allow_same_style_space: table.allow_space_of_same_style_in_table,
                collect_tc,
            },
            None,
            settlement,
        );
        ap.col_blocks[ap.cur_col_idx].push(BlockBox::Table(Arc::new(table_box)));
    }

    #[derive(Clone)]
    enum CellBlockCursor {
        Line(usize),
        NestedTable {
            row_idx: usize,
            active_row: Option<Box<RowSplitCursor>>,
        },
    }

    impl Default for CellBlockCursor {
        fn default() -> Self {
            Self::Line(0)
        }
    }

    fn cursor_is_start(cur: &(usize, CellBlockCursor)) -> bool {
        cur.0 == 0 && matches!(cur.1, CellBlockCursor::Line(0))
    }

    #[derive(Clone)]
    struct RowSplitCursor {
        row_idx: usize,
        // Per-cell (block_idx, block_cursor)
        cursors: Vec<(usize, CellBlockCursor)>,
        has_emitted_first_frag: bool,
    }

    struct RowFragBuild {
        src_row_idx: usize,
        is_repeated_header: bool,
        is_row_continuation: bool,
        height_pt: f64,
        // When Some, holds per-cell sliced blocks for a split row.
        cell_slices: Option<Vec<SlicedCellContent>>,
    }

    struct SlicedCellContent {
        blocks: Vec<CellBuiltBlock>,
        top_margin_pt: f64,
        content_height_pt: f64,
    }

    /// Computes the `(x0, y0)` origin for an inline table, wrapping beside active
    /// floating obstacles when a clear horizontal segment fits `table.table_width_pt`,
    /// or advancing vertically past blocking obstacles when no segment fits.
    fn inline_table_origin_for_obstacles(
        ap: &ActiveColumnPage,
        table: &PreparedTable,
        band_h: f64,
        col_top_initial: bool,
        virtual_unbounded: bool,
        compat: &CompatibilityProfile,
    ) -> (f64, f64) {
        let col = &ap.spec.columns[ap.cur_col_idx];
        let col_x0 = ap.spec.margin_left_pt + col.x_offset_pt;
        let col_x1 = col_x0 + col.width_pt;
        let default_x0 = col_x0 + table.table_x0_offset_pt;
        let mut y = ap.cursor_y;
        let col_bottom = ap.spec.height_pt - ap.spec.margin_bottom_pt;
        if virtual_unbounded || ap.wrap_obstacles.is_empty() || y >= col_bottom {
            return (default_x0, y);
        }
        let band_h = band_h.max(1.0);
        for _ in 0..=ap.wrap_obstacles.len().max(1) {
            let band_y1 = (y + band_h).min(col_bottom);
            if band_y1 <= y + 1e-4 {
                break;
            }
            let segs = crate::drawing::available_segments_for_band(
                col_x0,
                col_x1,
                y,
                band_y1,
                &ap.wrap_obstacles,
                compat,
            );
            let narrowed = segs.len() != 1 || segs[0].0 > col_x0 + 0.5 || segs[0].1 < col_x1 - 0.5;
            if !narrowed {
                return (default_x0, y);
            }
            let block_wrap_squeeze = compat
                .applies(CompatibilityRule::DoNotAutofitConstrainedTables)
                && (table.parsed.tbl_w != super::grid::TblWidth::Auto
                    || table.parsed.rows.iter().any(|r| {
                        r.cells
                            .iter()
                            .any(|c| c.preferred_w != super::grid::TblWidth::Auto)
                    }));
            if !block_wrap_squeeze
                && let Some((seg_x0, seg_x1)) = segs
                    .iter()
                    .copied()
                    .filter(|(s0, s1)| (s1 - s0) >= table.table_width_pt - 0.5)
                    .max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)))
            {
                let seg_w = seg_x1 - seg_x0;
                let x0 = match (table.parsed.bidi_visual, table.parsed.align) {
                    (false, TableAlign::Left) => seg_x0 + table.parsed.indent_pt.max(0.0),
                    (true, TableAlign::Left) => {
                        seg_x1 - table.table_width_pt - table.parsed.indent_pt.max(0.0)
                    }
                    (_, TableAlign::Center) => seg_x0 + (seg_w - table.table_width_pt) * 0.5,
                    (false, TableAlign::Right) => seg_x1 - table.table_width_pt,
                    (true, TableAlign::Right) => seg_x0,
                };
                return (x0, y);
            }
            let Some(next_y) = crate::drawing::next_obstacle_clear_y(y, band_y1, &ap.wrap_obstacles)
            else {
                break;
            };
            if next_y <= y + 1e-4 {
                break;
            }
            if col_top_initial && next_y + band_h > col_bottom + 0.5 {
                return (default_x0, ap.cursor_y);
            }
            y = next_y;
        }
        (default_x0, y)
    }

    fn paginate_table_fragments(
        pages: &mut Vec<ActiveColumnPage>,
        cursor: &mut PaginationCursor<'_>,
        table: &PreparedTable,
        float_spec: Option<TableFloatSpec>,
        compat: &CompatibilityProfile,
        settlement: &mut FieldSettlementState,
    ) -> Result<(), LayoutError> {
        let total_rows = table.parsed.rows.len();
        let mut row_idx = 0usize;
        let mut active_split: Option<RowSplitCursor> = None;
        let mut vmerge_carries: VMergeCarryMap = BTreeMap::new();
        let mut placed_any_table_frag = false;

        let usable_h = {
            let ap = pages.last().expect("active page");
            (ap.spec.height_pt - ap.spec.margin_bottom_pt - ap.col_top_pt()).max(18.0)
        };
        let repeat_headers = !cursor.virtual_unbounded
            && table.header_count > 0
            && table.header_height_pt < usable_h - 1.0;

        while row_idx < total_rows {
            let mut frag_rows: Vec<RowFragBuild> = Vec::new();
            let col_top_initial = at_column_top(pages.last());
            let (page_x0, mut cur_y) = {
                let ap = pages.last().expect("active page");
                if let Some(fp) = float_spec {
                    let fx0 = compute_float_x(ap, fp, table.table_width_pt);
                    let fy0 = if !placed_any_table_frag {
                        let raw_y0 = compute_float_y(ap, fp, table.total_height_pt());
                        avoid_float_overlap_y(
                            ap,
                            fp,
                            fx0,
                            raw_y0,
                            table.table_width_pt,
                            table.row_heights_pt.get(row_idx).copied().unwrap_or(14.0),
                        )
                    } else {
                        ap.col_top_pt()
                    };
                    (fx0, fy0)
                } else {
                    let row_h = table
                        .row_heights_pt
                        .get(row_idx)
                        .copied()
                        .unwrap_or(14.0)
                        .max(1.0);
                    let inline_band_h = if active_split.is_some()
                        || (!table.parsed.rows[row_idx].cant_split
                            && can_row_split_across_pages(table, row_idx))
                    {
                        min_row_slice_height(table, row_idx, cursor.fixed_spacing)
                            .min(row_h)
                            .max(1.0)
                    } else {
                        row_h
                    };
                    inline_table_origin_for_obstacles(
                        ap,
                        table,
                        inline_band_h,
                        col_top_initial,
                        cursor.virtual_unbounded,
                        compat,
                    )
                }
            };
            let frag_y0 = cur_y;
            let col_bottom = if cursor.virtual_unbounded {
                f64::INFINITY
            } else {
                let ap = pages.last().expect("active page");
                ap.spec.height_pt - ap.spec.margin_bottom_pt
            };

            let emit_headers_now =
                placed_any_table_frag && repeat_headers && row_idx >= table.header_count;
            if emit_headers_now {
                let first_body_min = min_row_slice_height(table, row_idx, cursor.fixed_spacing);
                if !col_top_initial
                    && cur_y + table.header_height_pt + first_body_min > col_bottom + 0.5
                {
                    advance_column_or_page_cursor(pages, cursor)?;
                    continue;
                }
                for (h_idx, &hh) in table
                    .row_heights_pt
                    .iter()
                    .enumerate()
                    .take(table.header_count)
                {
                    frag_rows.push(RowFragBuild {
                        src_row_idx: h_idx,
                        is_repeated_header: true,
                        is_row_continuation: false,
                        height_pt: hh,
                        cell_slices: None,
                    });
                    cur_y += hh;
                }
            }

            let mut placed_body_on_this_page = false;
            let mut split_for_row_obstacle = false;
            let rows_apart = float_spec.is_none()
                && !cursor.virtual_unbounded
                && compat.applies(CompatibilityRule::LayoutTableRowsApart);
            while row_idx < total_rows {
                let avail_h = (col_bottom - cur_y).max(0.0);
                let fresh_band = col_top_initial && !placed_body_on_this_page;

                if rows_apart
                    && placed_body_on_this_page
                    && active_split.is_none()
                    && row_blocked_by_obstacle(
                        pages.last().expect("active page"),
                        (page_x0, page_x0 + table.table_width_pt),
                        (cur_y, table.row_heights_pt[row_idx], avail_h),
                        compat,
                    )
                {
                    split_for_row_obstacle = true;
                    break;
                }

                if let Some(mut split_cur) = active_split.take() {
                    let RowSliceResult {
                        sliced_cells: sliced,
                        next_cursors: next_cur,
                        frag_h,
                    } = slice_row_for_height(
                        table,
                        &split_cur,
                        avail_h,
                        fresh_band,
                        CellSpacingOpts {
                            fixed_spacing: cursor.fixed_spacing,
                            allow_same_style_space: table.allow_space_of_same_style_in_table,
                        },
                    );
                    if frag_h <= 0.0 && !fresh_band {
                        active_split = Some(split_cur);
                        break;
                    }
                    let used_h = if fresh_band { frag_h.max(1.0) } else { frag_h };
                    frag_rows.push(RowFragBuild {
                        src_row_idx: split_cur.row_idx,
                        is_repeated_header: false,
                        is_row_continuation: split_cur.has_emitted_first_frag,
                        height_pt: used_h,
                        cell_slices: Some(sliced),
                    });
                    placed_body_on_this_page = true;
                    if let Some(nc) = next_cur {
                        split_cur.cursors = nc;
                        split_cur.has_emitted_first_frag = true;
                        active_split = Some(split_cur);
                        break;
                    }
                    cur_y += used_h;
                    row_idx += 1;
                    continue;
                }

                let row_h = table.row_heights_pt[row_idx];
                if cursor.virtual_unbounded || row_h <= avail_h + 0.5 {
                    frag_rows.push(RowFragBuild {
                        src_row_idx: row_idx,
                        is_repeated_header: false,
                        is_row_continuation: false,
                        height_pt: row_h,
                        cell_slices: None,
                    });
                    cur_y += row_h;
                    placed_body_on_this_page = true;
                    row_idx += 1;
                    continue;
                }

                // Row does not fit whole on this page.
                let row = &table.parsed.rows[row_idx];
                if !fresh_band
                    && (row.cant_split
                        || avail_h < min_row_slice_height(table, row_idx, cursor.fixed_spacing))
                {
                    break;
                }

                // Either !cant_split with some room, OR oversized cant_split on fresh_band!
                let init_cur = RowSplitCursor {
                    row_idx,
                    cursors: vec![(0, CellBlockCursor::Line(0)); row.cells.len()],
                    has_emitted_first_frag: false,
                };
                if can_row_split_across_pages(table, row_idx) {
                    let RowSliceResult {
                        sliced_cells: sliced,
                        next_cursors: next_cur,
                        frag_h,
                    } = slice_row_for_height(
                        table,
                        &init_cur,
                        avail_h,
                        fresh_band,
                        CellSpacingOpts {
                            fixed_spacing: cursor.fixed_spacing,
                            allow_same_style_space: table.allow_space_of_same_style_in_table,
                        },
                    );
                    if frag_h > 0.0 || fresh_band {
                        frag_rows.push(RowFragBuild {
                            src_row_idx: row_idx,
                            is_repeated_header: false,
                            is_row_continuation: false,
                            height_pt: frag_h.max(1.0),
                            cell_slices: Some(sliced),
                        });
                        placed_body_on_this_page = true;
                        if let Some(nc) = next_cur {
                            active_split = Some(RowSplitCursor {
                                row_idx,
                                cursors: nc,
                                has_emitted_first_frag: true,
                            });
                            break;
                        }
                        cur_y += frag_h.max(1.0);
                        row_idx += 1;
                        continue;
                    }
                }

                if fresh_band {
                    // Unsplittable single row taller than page: place it whole to guarantee progress.
                    frag_rows.push(RowFragBuild {
                        src_row_idx: row_idx,
                        is_repeated_header: false,
                        is_row_continuation: false,
                        height_pt: row_h,
                        cell_slices: None,
                    });
                    placed_body_on_this_page = true;
                    row_idx += 1;
                }
                break;
            }

            if placed_body_on_this_page {
                let ap = pages.last_mut().expect("active page");
                let table_box = materialize_table_box(
                    ap,
                    table,
                    &frag_rows,
                    MaterializePos {
                        x0: page_x0,
                        y0: frag_y0,
                        fixed_spacing: cursor.fixed_spacing,
                        allow_same_style_space: table.allow_space_of_same_style_in_table,
                        collect_tc: cursor.collect_tc,
                    },
                    Some(&mut vmerge_carries),
                    settlement,
                );
                let rect = table_box.rect;
                ap.col_blocks[ap.cur_col_idx].push(BlockBox::Table(Arc::new(table_box)));
                if let Some(fp) = float_spec {
                    if register_float_table_obstacle_and_cursor(ap, fp, rect) {
                        ap.last_para_in_col = None;
                        ap.continued_border_para = None;
                    }
                } else {
                    ap.cursor_y = rect.y1;
                    ap.last_para_in_col = None;
                    ap.continued_border_para = None;
                }
                placed_any_table_frag = true;
            }

            if (row_idx < total_rows || active_split.is_some()) && !split_for_row_obstacle {
                advance_column_or_page_cursor(pages, cursor)?;
            }
        }
        Ok(())
    }

    fn row_blocked_by_obstacle(
        ap: &ActiveColumnPage,
        x_span: (f64, f64),
        y_row: (f64, f64, f64),
        compat: &CompatibilityProfile,
    ) -> bool {
        let (cur_y, row_h, avail_h) = y_row;
        if ap.wrap_obstacles.is_empty() || row_h > avail_h + 0.5 {
            return false;
        }
        let col = &ap.spec.columns[ap.cur_col_idx];
        let col_x0 = ap.spec.margin_left_pt + col.x_offset_pt;
        let col_x1 = col_x0 + col.width_pt;
        let segs = crate::drawing::available_segments_for_band(
            col_x0,
            col_x1,
            cur_y,
            (cur_y + row_h).max(cur_y + 1.0),
            &ap.wrap_obstacles,
            compat,
        );
        !segs
            .iter()
            .any(|&(s0, s1)| s0 <= x_span.0 + 0.5 && s1 >= x_span.1 - 0.5)
    }

    fn min_row_slice_height(table: &PreparedTable, row_idx: usize, fixed_spacing: bool) -> f64 {
        let row = &table.parsed.rows[row_idx];
        let mut min_h = 0.0_f64;
        for (c_idx, cell) in row.cells.iter().enumerate() {
            if cell.is_vmerge_continue || cell.row_span > 1 {
                continue;
            }
            let first_blk_h = table.cell_blocks[row_idx][c_idx]
                .first()
                .map_or(0.0, |b| match b {
                    CellBuiltBlock::Paragraph(p) => {
                        let before = p
                            .para_style
                            .space_before_pt
                            .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
                        before
                            + p.lines
                                .first()
                                .map_or(p.empty_line_height_pt, |l| l.rect.height())
                    }
                    CellBuiltBlock::NestedTable(nt) => {
                        if !nt.parsed.rows.is_empty() && can_row_split_across_pages(nt, 0) {
                            min_row_slice_height(nt, 0, fixed_spacing)
                        } else {
                            nt.row_heights_pt.first().copied().unwrap_or(12.0)
                        }
                    }
                });
            let _ = fixed_spacing;
            min_h = min_h.max(cell.margins.top + first_blk_h);
        }
        min_h.max(12.0)
    }

    const MAX_NESTED_SPLIT_DEPTH: usize = 8;

    fn can_row_split_across_pages(table: &PreparedTable, row_idx: usize) -> bool {
        can_row_split_across_pages_depth(table, row_idx, 0)
    }

    fn can_row_split_across_pages_depth(
        table: &PreparedTable,
        row_idx: usize,
        depth: usize,
    ) -> bool {
        if depth > MAX_NESTED_SPLIT_DEPTH {
            return false;
        }
        let row = &table.parsed.rows[row_idx];
        if matches!(row.height_spec, RowHeightSpec::Exact(_)) {
            return false;
        }
        for (c_idx, cell) in row.cells.iter().enumerate() {
            if cell.is_vmerge_continue || cell.row_span > 1 {
                continue;
            }
            let blocks = &table.cell_blocks[row_idx][c_idx];
            if blocks.len() > 1 {
                return true;
            }
            match blocks.first() {
                Some(CellBuiltBlock::Paragraph(p)) if p.lines.len() > 1 => return true,
                Some(CellBuiltBlock::NestedTable(nt))
                    if nt.parsed.rows.len() > 1
                        || (nt.parsed.rows.len() == 1
                            && can_row_split_across_pages_depth(nt, 0, depth + 1)) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    #[derive(Clone, Copy)]
    struct CellSpacingOpts {
        fixed_spacing: bool,
        allow_same_style_space: bool,
    }

    struct RowSliceResult {
        sliced_cells: Vec<SlicedCellContent>,
        next_cursors: Option<Vec<(usize, CellBlockCursor)>>,
        frag_h: f64,
    }

    fn slice_row_for_height(
        table: &PreparedTable,
        split_cur: &RowSplitCursor,
        avail_h: f64,
        force_progress: bool,
        spacing: CellSpacingOpts,
    ) -> RowSliceResult {
        slice_row_for_height_depth(table, split_cur, avail_h, force_progress, spacing, 0)
    }

    fn slice_row_for_height_depth(
        table: &PreparedTable,
        split_cur: &RowSplitCursor,
        avail_h: f64,
        force_progress: bool,
        spacing: CellSpacingOpts,
        depth: usize,
    ) -> RowSliceResult {
        let r = split_cur.row_idx;
        let row = &table.parsed.rows[r];
        let mut sliced_cells = Vec::with_capacity(row.cells.len());
        let mut next_cursors = Vec::with_capacity(row.cells.len());
        let mut any_remaining = false;
        let mut any_placed = false;
        let mut max_frag_h = 0.0_f64;

        for (c_idx, cell) in row.cells.iter().enumerate() {
            if cell.is_vmerge_continue || cell.row_span > 1 {
                sliced_cells.push(SlicedCellContent {
                    blocks: Vec::new(),
                    top_margin_pt: 0.0,
                    content_height_pt: 0.0,
                });
                next_cursors.push((0, CellBlockCursor::Line(0)));
                continue;
            }
            let top_mar = if split_cur.has_emitted_first_frag {
                0.0
            } else {
                cell.margins.top
            };
            let blocks = &table.cell_blocks[r][c_idx];
            let start_cur = split_cur
                .cursors
                .get(c_idx)
                .cloned()
                .unwrap_or((0, CellBlockCursor::Line(0)));
            let avail_inner = (avail_h - top_mar).max(0.0);

            let (taken, (nb, ncur), content_h) = take_cell_blocks_within_depth(
                blocks,
                start_cur,
                avail_inner,
                force_progress,
                spacing,
                depth,
            );
            if nb < blocks.len() {
                any_remaining = true;
            }
            if !taken.is_empty() || blocks.is_empty() {
                any_placed = true;
            }
            let bot_mar = if nb >= blocks.len() {
                cell.margins.bottom
            } else {
                0.0
            };
            if !taken.is_empty() || blocks.is_empty() {
                max_frag_h = max_frag_h.max(top_mar + content_h + bot_mar);
            }
            sliced_cells.push(SlicedCellContent {
                blocks: taken,
                top_margin_pt: top_mar,
                content_height_pt: content_h,
            });
            next_cursors.push((nb, ncur));
        }

        if !any_placed && any_remaining && !force_progress {
            return RowSliceResult {
                sliced_cells: Vec::new(),
                next_cursors: Some(split_cur.cursors.clone()),
                frag_h: 0.0,
            };
        }

        let next_cursors = any_remaining.then_some(next_cursors);
        RowSliceResult {
            sliced_cells,
            next_cursors,
            frag_h: max_frag_h,
        }
    }

    struct TakenNestedRow {
        src_row_idx: usize,
        height_pt: f64,
        cell_slices: Option<Vec<SlicedCellContent>>,
        finished_row: bool,
    }

    struct NestedSliceResult {
        fragment: Option<PreparedTable>,
        next_cursor: Option<CellBlockCursor>,
        used_h: f64,
    }

    fn slice_nested_table_within(
        nt: &PreparedTable,
        start: (usize, Option<&RowSplitCursor>),
        avail_h: f64,
        force_progress: bool,
        spacing: CellSpacingOpts,
        depth: usize,
    ) -> NestedSliceResult {
        let (start_row, active_row) = start;
        if start_row == 0 && active_row.is_none() && nt.total_height_pt() <= avail_h + 0.5 {
            return NestedSliceResult {
                fragment: Some(nt.clone()),
                next_cursor: None,
                used_h: nt.total_height_pt(),
            };
        }

        let total_rows = nt.parsed.rows.len();
        let mut taken_rows: Vec<TakenNestedRow> = Vec::new();
        let mut used_h = 0.0_f64;
        let mut r_idx = start_row;
        let mut next_cursor: Option<CellBlockCursor> = None;

        if let Some(rc) = active_row {
            let force_this = force_progress;
            let res = slice_row_for_height_depth(
                nt,
                rc,
                avail_h,
                force_this,
                spacing,
                depth + 1,
            );
            if res.frag_h <= 0.0 && !force_this {
                return NestedSliceResult {
                    fragment: None,
                    next_cursor: Some(CellBlockCursor::NestedTable {
                        row_idx: rc.row_idx,
                        active_row: Some(Box::new(rc.clone())),
                    }),
                    used_h: 0.0,
                };
            }
            let h = if force_this {
                res.frag_h.max(1.0)
            } else {
                res.frag_h
            };
            used_h += h;
            let finished_row = res.next_cursors.is_none();
            taken_rows.push(TakenNestedRow {
                src_row_idx: rc.row_idx,
                height_pt: h,
                cell_slices: Some(res.sliced_cells),
                finished_row,
            });
            if let Some(nc) = res.next_cursors {
                next_cursor = Some(CellBlockCursor::NestedTable {
                    row_idx: rc.row_idx,
                    active_row: Some(Box::new(RowSplitCursor {
                        row_idx: rc.row_idx,
                        cursors: nc,
                        has_emitted_first_frag: true,
                    })),
                });
                return build_nested_slice_result(nt, taken_rows, next_cursor, used_h);
            }
            r_idx = rc.row_idx + 1;
        }

        while r_idx < total_rows {
            let rem = (avail_h - used_h).max(0.0);
            let force_this = force_progress && taken_rows.is_empty();
            let row_h = nt.row_heights_pt[r_idx];
            if row_h <= rem + 0.5 {
                taken_rows.push(TakenNestedRow {
                    src_row_idx: r_idx,
                    height_pt: row_h,
                    cell_slices: None,
                    finished_row: true,
                });
                used_h += row_h;
                r_idx += 1;
                continue;
            }
            let row = &nt.parsed.rows[r_idx];
            let can_try_split = (force_this
                || (!row.cant_split
                    && rem >= min_row_slice_height(nt, r_idx, spacing.fixed_spacing)))
                && depth < MAX_NESTED_SPLIT_DEPTH
                && can_row_split_across_pages_depth(nt, r_idx, depth + 1);
            if can_try_split {
                let init_cur = RowSplitCursor {
                    row_idx: r_idx,
                    cursors: vec![(0, CellBlockCursor::Line(0)); row.cells.len()],
                    has_emitted_first_frag: false,
                };
                let res = slice_row_for_height_depth(
                    nt,
                    &init_cur,
                    rem,
                    force_this,
                    spacing,
                    depth + 1,
                );
                if res.frag_h > 0.0 || force_this {
                    let h = if force_this {
                        res.frag_h.max(1.0)
                    } else {
                        res.frag_h
                    };
                    used_h += h;
                    let finished_row = res.next_cursors.is_none();
                    taken_rows.push(TakenNestedRow {
                        src_row_idx: r_idx,
                        height_pt: h,
                        cell_slices: Some(res.sliced_cells),
                        finished_row,
                    });
                    if let Some(nc) = res.next_cursors {
                        next_cursor = Some(CellBlockCursor::NestedTable {
                            row_idx: r_idx,
                            active_row: Some(Box::new(RowSplitCursor {
                                row_idx: r_idx,
                                cursors: nc,
                                has_emitted_first_frag: true,
                            })),
                        });
                        break;
                    }
                    r_idx += 1;
                    continue;
                }
            }
            if force_this {
                taken_rows.push(TakenNestedRow {
                    src_row_idx: r_idx,
                    height_pt: row_h,
                    cell_slices: None,
                    finished_row: true,
                });
                used_h += row_h;
                r_idx += 1;
            }
            if r_idx < total_rows {
                next_cursor = Some(CellBlockCursor::NestedTable {
                    row_idx: r_idx,
                    active_row: None,
                });
            }
            break;
        }

        build_nested_slice_result(nt, taken_rows, next_cursor, used_h)
    }

    fn build_nested_slice_result(
        nt: &PreparedTable,
        taken_rows: Vec<TakenNestedRow>,
        next_cursor: Option<CellBlockCursor>,
        used_h: f64,
    ) -> NestedSliceResult {
        if taken_rows.is_empty() {
            return NestedSliceResult {
                fragment: None,
                next_cursor,
                used_h: 0.0,
            };
        }
        let mut frag_parsed_rows = Vec::with_capacity(taken_rows.len());
        let mut row_heights_pt = Vec::with_capacity(taken_rows.len());
        let mut cell_blocks = Vec::with_capacity(taken_rows.len());
        let mut cell_content_heights = Vec::with_capacity(taken_rows.len());

        for (out_r, tr) in taken_rows.into_iter().enumerate() {
            let mut pr = nt.parsed.rows[tr.src_row_idx].clone();
            row_heights_pt.push(tr.height_pt);
            if let Some(sliced) = tr.cell_slices {
                pr.height_spec = RowHeightSpec::Auto;
                let mut row_blks = Vec::with_capacity(sliced.len());
                let mut row_ch = Vec::with_capacity(sliced.len());
                for (c_idx, sc) in sliced.into_iter().enumerate() {
                    if let Some(cell) = pr.cells.get_mut(c_idx) {
                        cell.margins.top = sc.top_margin_pt;
                        if !tr.finished_row {
                            cell.margins.bottom = 0.0;
                            cell.v_align = CellVAlign::Top;
                        }
                    }
                    row_blks.push(sc.blocks);
                    row_ch.push(sc.content_height_pt);
                }
                cell_blocks.push(row_blks);
                cell_content_heights.push(row_ch);
            } else {
                cell_blocks.push(nt.cell_blocks[tr.src_row_idx].clone());
                cell_content_heights.push(nt.cell_content_heights[tr.src_row_idx].clone());
            }
            for cell in &mut pr.cells {
                cell.is_vmerge_continue = false;
                cell.vmerge_anchor = None;
                cell.row_span = 1;
                cell.vmerge_end_row = out_r;
            }
            frag_parsed_rows.push(pr);
        }

        let slot_map =
            super::grid::resolve_vmerge_groups(&mut frag_parsed_rows, nt.parsed.col_count);
        let mut parsed = nt.parsed.clone();
        parsed.rows = frag_parsed_rows;
        parsed.slot_map = slot_map;

        NestedSliceResult {
            fragment: Some(PreparedTable {
                parsed,
                col_widths_pt: nt.col_widths_pt.clone(),
                table_width_pt: nt.table_width_pt,
                table_x0_offset_pt: nt.table_x0_offset_pt,
                row_heights_pt,
                cell_blocks,
                cell_content_heights,
                header_count: 0,
                header_height_pt: 0.0,
                allow_space_of_same_style_in_table: nt.allow_space_of_same_style_in_table,
            }),
            next_cursor,
            used_h,
        }
    }

    fn take_cell_blocks_within(
        blocks: &[CellBuiltBlock],
        start: (usize, CellBlockCursor),
        avail_inner: f64,
        force_progress: bool,
        spacing: CellSpacingOpts,
    ) -> (Vec<CellBuiltBlock>, (usize, CellBlockCursor), f64) {
        take_cell_blocks_within_depth(blocks, start, avail_inner, force_progress, spacing, 0)
    }

    fn take_vertical_band_within<'a>(
        blocks: &'a [CellBuiltBlock],
        band_start: usize,
        l_idx: usize,
        ctx: (f64, bool, Option<&'a BuiltParagraphLines>),
        out: &mut Vec<CellBuiltBlock>,
    ) -> Option<(usize, f64, &'a BuiltParagraphLines)> {
        let (rem_avail, allow_overflow_empty, prev_para) = ctx;
        let gap = prev_para.map_or(0.0, |pr| {
            pr.para_style
                .space_after_pt
                .clamp(0.0, MAX_PARAGRAPH_SPACING_PT)
        });
        let mut band_end = band_start;
        let mut band_h = 0.0_f64;
        let mut last_vert: Option<&BuiltParagraphLines> = None;
        while band_end < blocks.len()
            && let CellBuiltBlock::Paragraph(vp) = &blocks[band_end]
            && vp.vertical_mode.is_vertical_flow()
        {
            let h = if band_end == band_start && l_idx > 0 {
                if l_idx >= vp.lines.len() {
                    0.0
                } else {
                    vp.lines[l_idx..]
                        .iter()
                        .map(|l| l.rect.height())
                        .fold(0.0_f64, f64::max)
                }
            } else {
                vertical_para_height_pt(vp)
            };
            band_h = band_h.max(h);
            last_vert = Some(vp.as_ref());
            band_end += 1;
        }
        if gap + band_h > rem_avail + 0.5 && !allow_overflow_empty {
            return None;
        }
        for (idx, blk) in blocks[band_start..band_end].iter().enumerate() {
            if let CellBuiltBlock::Paragraph(vp) = blk {
                if idx == 0 && l_idx > 0 {
                    let mut frag_p = (**vp).clone();
                    frag_p.lines = vp.lines.get(l_idx..).unwrap_or(&[]).to_vec();
                    out.push(CellBuiltBlock::Paragraph(Box::new(frag_p)));
                } else {
                    out.push(blk.clone());
                }
            }
        }
        last_vert.map(|lv| (band_end, gap + band_h, lv))
    }

    fn take_cell_blocks_within_depth(
        blocks: &[CellBuiltBlock],
        start: (usize, CellBlockCursor),
        avail_inner: f64,
        force_progress: bool,
        spacing: CellSpacingOpts,
        depth: usize,
    ) -> (Vec<CellBuiltBlock>, (usize, CellBlockCursor), f64) {
        let mut out = Vec::new();
        let mut b_idx = start.0;
        let mut cur = start.1;
        let mut cur_y = 0.0_f64;
        let mut prev_para: Option<&BuiltParagraphLines> = None;

        while b_idx < blocks.len() {
            match &blocks[b_idx] {
                CellBuiltBlock::Paragraph(p) if p.vertical_mode.is_vertical_flow() => {
                    let l_idx = match cur {
                        CellBlockCursor::Line(l) => l,
                        CellBlockCursor::NestedTable { .. } => 0,
                    };
                    let rem_avail = (avail_inner - cur_y).max(0.0);
                    let allow_overflow = force_progress && out.is_empty();
                    let Some((band_end, used_h, last_vert)) = take_vertical_band_within(
                        blocks,
                        b_idx,
                        l_idx,
                        (rem_avail, allow_overflow, prev_para),
                        &mut out,
                    ) else {
                        break;
                    };
                    cur_y += used_h;
                    prev_para = Some(last_vert);
                    b_idx = band_end;
                    cur = CellBlockCursor::Line(0);
                }
                CellBuiltBlock::Paragraph(p) => {
                    let mut l_idx = match cur {
                        CellBlockCursor::Line(l) => l,
                        CellBlockCursor::NestedTable { .. } => 0,
                    };
                    let is_first = l_idx == 0;
                    let (gap, _, _) = if is_first {
                        let suppress_before = out.is_empty() && b_idx > 0;
                        cell_para_gap(
                            prev_para,
                            p,
                            suppress_before,
                            spacing.fixed_spacing,
                            spacing.allow_same_style_space,
                        )
                    } else {
                        (0.0, 0.0, false)
                    };
                    let suppress_top = !is_first || prev_para.is_some_and(|pr| border_group_matches(pr, p));
                    let pad_t = para_top_border_pad_pt(p, suppress_top);
                    let next_para = blocks.get(b_idx + 1).and_then(|n| match n {
                        CellBuiltBlock::Paragraph(np)
                            if !np.vertical_mode.is_vertical_flow() =>
                        {
                            Some(np.as_ref())
                        }
                        _ => None,
                    });
                    let suppress_bottom_at_end = next_para_continues_border_group(p, next_para);
                    let final_pad_b = para_bottom_border_pad_pt(p, suppress_bottom_at_end);
                    let trailing_after = if b_idx + 1 == blocks.len() {
                        p.para_style
                            .space_after_pt
                            .clamp(0.0, MAX_PARAGRAPH_SPACING_PT)
                    } else {
                        0.0
                    };
                    let rem = (avail_inner - cur_y - gap - pad_t).max(0.0);
                    if p.lines.is_empty() {
                        let eh = p.empty_line_height_pt;
                        if cur_y + gap + pad_t + eh + final_pad_b + trailing_after > avail_inner + 0.5
                            && !(force_progress && out.is_empty())
                        {
                            break;
                        }
                        out.push(CellBuiltBlock::Paragraph(p.clone()));
                        cur_y += gap + pad_t + eh + final_pad_b + trailing_after;
                        prev_para = Some(p);
                        b_idx += 1;
                        cur = CellBlockCursor::Line(0);
                        continue;
                    }
                    let rem_len = p.lines.len() - l_idx;
                    let mut fitting = count_fitting_lines(&p.lines[l_idx..], rem);
                    if fitting == rem_len && (final_pad_b + trailing_after) > 0.0 {
                        let rem_h: f64 = p.lines[l_idx..].iter().map(|l| l.rect.height()).sum();
                        if rem_h + final_pad_b + trailing_after > rem + 0.5 {
                            fitting = fitting.saturating_sub(1);
                        }
                    }
                    let take = if fitting > 0 {
                        fitting
                    } else if force_progress && out.is_empty() {
                        1
                    } else {
                        break;
                    };
                    let mut frag_p = (**p).clone();
                    frag_p.lines = p.lines[l_idx..l_idx + take].to_vec();
                    let frag_h: f64 = frag_p.lines.iter().map(|l| l.rect.height()).sum();
                    let pad_b = if l_idx + take >= p.lines.len() {
                        final_pad_b + trailing_after
                    } else {
                        0.0
                    };
                    out.push(CellBuiltBlock::Paragraph(Box::new(frag_p)));
                    cur_y += gap + pad_t + frag_h + pad_b;
                    prev_para = Some(p);
                    l_idx += take;
                    if l_idx >= p.lines.len() {
                        b_idx += 1;
                        cur = CellBlockCursor::Line(0);
                    } else {
                        cur = CellBlockCursor::Line(l_idx);
                        break;
                    }
                }
                CellBuiltBlock::NestedTable(nt) => {
                    let gap = prev_para.map_or(0.0, |pr| pr.para_style.space_after_pt);
                    let (nt_row, nt_active) = match &cur {
                        CellBlockCursor::NestedTable {
                            row_idx,
                            active_row,
                        } => (*row_idx, active_row.as_deref()),
                        CellBlockCursor::Line(_) => (0, None),
                    };
                    let rem = (avail_inner - cur_y - gap).max(0.0);
                    let sliced = slice_nested_table_within(
                        nt,
                        (nt_row, nt_active),
                        rem,
                        force_progress && out.is_empty(),
                        spacing,
                        depth,
                    );
                    if let Some(frag_tbl) = sliced.fragment {
                        out.push(CellBuiltBlock::NestedTable(Box::new(frag_tbl)));
                        cur_y += gap + sliced.used_h;
                        prev_para = None;
                    }
                    if let Some(next_nt_cur) = sliced.next_cursor {
                        cur = next_nt_cur;
                        break;
                    }
                    b_idx += 1;
                    cur = CellBlockCursor::Line(0);
                }
            }
        }
        (out, (b_idx, cur), cur_y)
    }

    #[derive(Clone, Copy)]
    struct MaterializePos {
        x0: f64,
        y0: f64,
        fixed_spacing: bool,
        allow_same_style_space: bool,
        collect_tc: bool,
    }

    struct MaterializeCellCtx<'a> {
        ap: &'a ActiveColumnPage,
        table: &'a PreparedTable,
        frag_rows: &'a [RowFragBuild],
        row_y0s: &'a [f64],
        col_xs: &'a [f64],
        row_col_xs: &'a [Vec<f64>],
        pos: MaterializePos,
    }

    type VMergeCarryMap = BTreeMap<(usize, usize), (usize, CellBlockCursor)>;

    struct MaterializeMutState<'a> {
        resumed_anchors: BTreeSet<(usize, usize)>,
        vmerge_carries: Option<&'a mut VMergeCarryMap>,
        shadings: Vec<ShadingBox>,
        extra_borders: Vec<BorderBox>,
        settlement: &'a mut FieldSettlementState,
    }

    fn row_xs_for_frag<'a>(
        col_xs: &'a [f64],
        row_col_xs: &'a [Vec<f64>],
        fr_idx: usize,
    ) -> &'a [f64] {
        row_col_xs.get(fr_idx).map_or(col_xs, Vec::as_slice)
    }

    fn contiguous_border_run_end(
        parsed: &ParsedTable,
        frag_rows: &[RowFragBuild],
        col_xs: &[f64],
        row_col_xs: &[Vec<f64>],
        start: usize,
    ) -> usize {
        let run_xs = row_xs_for_frag(col_xs, row_col_xs, start);
        let mut end = start + 1;
        while end < frag_rows.len() {
            let next_row = &parsed.rows[frag_rows[end].src_row_idx];
            if next_row.cell_spacing_pt > 0.0
                || row_xs_for_frag(col_xs, row_col_xs, end) != run_xs
            {
                break;
            }
            end += 1;
        }
        end
    }

    fn emit_fragment_border_runs(
        parsed: &ParsedTable,
        table_rect: Rect,
        col_xs: &[f64],
        row_col_xs: &[Vec<f64>],
        border_slices: &[FragRowSlice],
        frag_rows: &[RowFragBuild],
    ) -> Vec<BorderBox> {
        let mut borders = Vec::new();
        let has_perim = parsed.cell_spacing_pt > 0.0;
        if has_perim {
            emit_table_perimeter_borders(&mut borders, parsed, table_rect);
        }
        let mut idx = 0usize;
        while idx < frag_rows.len() {
            if parsed.rows[frag_rows[idx].src_row_idx].cell_spacing_pt > 0.0 {
                idx += 1;
                continue;
            }
            let end = contiguous_border_run_end(parsed, frag_rows, col_xs, row_col_xs, idx);
            let run_xs = row_xs_for_frag(col_xs, row_col_xs, idx);
            borders.extend(emit_fragment_borders(
                parsed,
                run_xs,
                &border_slices[idx..end],
                BorderRunEdges {
                    top_interior: idx > 0 || has_perim,
                    bottom_interior: end < frag_rows.len() || has_perim,
                    outer_sides_interior: has_perim,
                },
            ));
            idx = end;
        }
        borders
    }

    fn compute_separated_cell_rect(
        x_span: (f64, f64),
        y_span: (f64, f64),
        spacing: (f64, f64, f64),
    ) -> Rect {
        let (raw_cx0, raw_cx1) = x_span;
        let (row_y0, span_y1) = y_span;
        let (sp_x, sp_top, sp_bot) = spacing;
        let cx0 = (raw_cx0 + sp_x).min(raw_cx1 - 0.5);
        let cx1 = (raw_cx1 - sp_x).max(cx0 + 1.0);
        let cy0 = (row_y0 + sp_top).min(span_y1 - 0.5);
        let cy1 = (span_y1 - sp_bot).max(cy0 + 1.0);
        Rect::new(cx0, cy0, cx1, cy1)
    }

    fn materialize_table_box(
        ap: &ActiveColumnPage,
        table: &PreparedTable,
        frag_rows: &[RowFragBuild],
        pos: MaterializePos,
        vmerge_carries: Option<&mut VMergeCarryMap>,
        settlement: &mut FieldSettlementState,
    ) -> TableBox {
        let table_x0 = pos.x0;
        let table_y0 = pos.y0;
        let col_xs = build_col_xs(table_x0, &table.col_widths_pt, table.parsed.bidi_visual);
        let any_row_x_offset = table
            .parsed
            .rows
            .iter()
            .any(|r| row_has_x_offset(&table.parsed, r, table.table_width_pt));
        let mut row_boxes = Vec::with_capacity(frag_rows.len());
        let mut border_slices = Vec::with_capacity(frag_rows.len());
        let mut row_col_xs = Vec::with_capacity(if any_row_x_offset {
            frag_rows.len()
        } else {
            0
        });
        let mut row_x_bounds = Vec::with_capacity(frag_rows.len());

        let mut row_y0s = Vec::with_capacity(frag_rows.len());
        let mut y_cursor = table_y0;
        for fr in frag_rows {
            row_y0s.push(y_cursor);
            border_slices.push(FragRowSlice {
                src_row_idx: fr.src_row_idx,
                y0: y_cursor,
                y1: y_cursor + fr.height_pt,
            });
            if any_row_x_offset {
                let (rxs, rx0, rx1) = row_col_xs_and_bounds(table_x0, table, fr.src_row_idx);
                row_col_xs.push(rxs);
                row_x_bounds.push((rx0, rx1));
            } else {
                let r = &table.parsed.rows[fr.src_row_idx];
                if r.grid_before > 0 || r.grid_after > 0 {
                    let start_c = r.grid_before.min(table.parsed.col_count);
                    let end_c = table
                        .parsed
                        .col_count
                        .saturating_sub(r.grid_after)
                        .max(start_c);
                    row_x_bounds.push(super::ordered_pair(col_xs[start_c], col_xs[end_c]));
                } else {
                    row_x_bounds.push((table_x0, table_x0 + table.table_width_pt));
                }
            }
            y_cursor += fr.height_pt;
        }

        let ctx = MaterializeCellCtx {
            ap,
            table,
            frag_rows,
            row_y0s: &row_y0s,
            col_xs: &col_xs,
            row_col_xs: &row_col_xs,
            pos,
        };
        let mut mstate = MaterializeMutState {
            resumed_anchors: BTreeSet::new(),
            vmerge_carries,
            shadings: Vec::new(),
            extra_borders: Vec::new(),
            settlement,
        };

        for (fr_idx, fr) in frag_rows.iter().enumerate() {
            let row_y0 = row_y0s[fr_idx];
            let row_y1 = row_y0 + fr.height_pt;
            let src_row = &table.parsed.rows[fr.src_row_idx];
            let mut cell_boxes = Vec::new();

            for c_idx in 0..src_row.cells.len() {
                if let Some(cb) = materialize_single_cell(&ctx, fr_idx, c_idx, &mut mstate) {
                    cell_boxes.push(cb);
                }
            }

            let (rx0, rx1) = row_x_bounds[fr_idx];
            row_boxes.push(TableRowBox {
                node_id: src_row.node_id,
                rect: Rect::new(rx0, row_y0, rx1, row_y1),
                is_repeated_header: fr.is_repeated_header,
                cells: Arc::from(cell_boxes),
            });
        }

        let table_rect = Rect::new(
            table_x0,
            table_y0,
            table_x0 + table.table_width_pt,
            y_cursor,
        );
        let mut borders = emit_fragment_border_runs(
            &table.parsed,
            table_rect,
            &col_xs,
            &row_col_xs,
            &border_slices,
            frag_rows,
        );
        borders.append(&mut mstate.extra_borders);
        TableBox {
            node_id: table.parsed.node_id,
            part_id: table.parsed.part_id.clone(),
            rect: table_rect,
            rows: Arc::from(row_boxes),
            borders: Arc::from(borders),
            shadings: Arc::from(mstate.shadings),
            caption: table.parsed.caption.clone(),
            description: table.parsed.description.clone(),
        }
    }

    fn frag_row_col_xs<'a>(ctx: &'a MaterializeCellCtx<'a>, fr_idx: usize) -> &'a [f64] {
        ctx.row_col_xs
            .get(fr_idx)
            .map_or(ctx.col_xs, Vec::as_slice)
    }

    fn frag_end_src_row(
        frag_rows: &[RowFragBuild],
        fr_idx: usize,
        vmerge_end_row: usize,
        is_repeated_header: bool,
    ) -> usize {
        if is_repeated_header {
            return frag_rows[fr_idx].src_row_idx;
        }
        let mut last = frag_rows[fr_idx].src_row_idx;
        for fr in &frag_rows[fr_idx + 1..] {
            if fr.is_repeated_header || fr.src_row_idx > vmerge_end_row {
                break;
            }
            last = fr.src_row_idx;
        }
        last
    }

    fn materialize_single_cell(
        ctx: &MaterializeCellCtx<'_>,
        fr_idx: usize,
        c_idx: usize,
        mstate: &mut MaterializeMutState<'_>,
    ) -> Option<TableCellBox> {
        let fr = &ctx.frag_rows[fr_idx];
        let row_y0 = ctx.row_y0s[fr_idx];
        let row_y1 = row_y0 + fr.height_pt;
        let src_row = &ctx.table.parsed.rows[fr.src_row_idx];
        let cell = &src_row.cells[c_idx];

        if cell.is_vmerge_continue {
            return materialize_vmerge_continue_cell(ctx, fr_idx, cell, mstate);
        }

        let rxs = frag_row_col_xs(ctx, fr_idx);
        let (raw_cx0, raw_cx1) = super::ordered_pair(
            rxs[cell.col_start],
            rxs[cell.col_start + cell.grid_span],
        );
        let (span_rows, span_y1, ends_group) = if fr.is_repeated_header {
            (1, row_y1, true)
        } else {
            compute_cell_span_in_fragment(ctx.frag_rows, ctx.row_y0s, fr_idx, cell.vmerge_end_row)
        };
        let end_r = frag_end_src_row(
            ctx.frag_rows,
            fr_idx,
            cell.vmerge_end_row,
            fr.is_repeated_header,
        );
        let sp_x = src_row.cell_spacing_pt;
        let sp_top = if fr.is_row_continuation {
            0.0
        } else {
            src_row.cell_spacing_pt
        };
        let sp_bot = if ends_group {
            ctx.table.parsed.rows[end_r].cell_spacing_pt
        } else {
            0.0
        };
        let crect = compute_separated_cell_rect(
            (raw_cx0, raw_cx1),
            (row_y0, span_y1),
            (sp_x, sp_top, sp_bot),
        );
        let (cx0, cy0, cx1, cy1) = (crect.x0, crect.y0, crect.x1, crect.y1);
        if let Some(shd) = cell.shading {
            mstate.shadings.push(ShadingBox {
                rect: crect,
                color: shd,
                kind: ShadingKind::TableCell,
                pattern: cell.shading_pattern,
            });
        }
        push_diagonal_borders(&mut mstate.extra_borders, &cell.borders, crect);
        if src_row.cell_spacing_pt > 0.0 {
            push_separated_cell_borders(
                &mut mstate.extra_borders,
                &ctx.table.parsed,
                fr.src_row_idx,
                end_r,
                cell,
                crect,
            );
        }

        let mut owned_blocks: Option<Vec<CellBuiltBlock>> = None;
        let (blocks_slice, top_mar, content_h, effective_valign): (
            &[CellBuiltBlock],
            f64,
            f64,
            CellVAlign,
        ) = if !fr.is_repeated_header
            && cell.row_span > 1
            && let Some(carries) = mstate.vmerge_carries.as_deref_mut()
        {
            resolve_vmerge_anchor_cell_content(
                ctx,
                fr_idx,
                c_idx,
                (span_y1, ends_group),
                carries,
                &mut owned_blocks,
            )
        } else if let Some(sliced_vec) = &fr.cell_slices {
            let sc = &sliced_vec[c_idx];
            (
                &sc.blocks,
                sc.top_margin_pt,
                sc.content_height_pt,
                cell.v_align,
            )
        } else {
            (
                &ctx.table.cell_blocks[fr.src_row_idx][c_idx],
                cell.margins.top,
                ctx.table.cell_content_heights[fr.src_row_idx][c_idx],
                cell.v_align,
            )
        };

        let cell_box_h = cy1 - cy0;
        let avail_interior = (cell_box_h - top_mar - cell.margins.bottom).max(0.0);
        let extra_y = (avail_interior - content_h).max(0.0);
        let valign_dy = if cell.text_direction.is_vertical_flow() {
            top_mar
        } else {
            match effective_valign {
                CellVAlign::Top => top_mar,
                CellVAlign::Center => top_mar + extra_y * 0.5,
                CellVAlign::Bottom => top_mar + extra_y,
            }
        };
        let (vis_mar_l, vis_mar_r) = if ctx.table.parsed.bidi_visual {
            (cell.margins.right, cell.margins.left)
        } else {
            (cell.margins.left, cell.margins.right)
        };
        let content_x0 = cx0 + vis_mar_l;
        let content_x1 = (cx1 - vis_mar_r).max(content_x0 + 1.0);
        let content_y0 = cy0 + valign_dy;

        let laid_blocks = layout_cell_blocks(
            ctx.ap,
            blocks_slice,
            CellBoxOrigin {
                x0: content_x0,
                x1: content_x1,
                cell_x0: cx0,
                cell_x1: cx1,
                y0: content_y0,
                max_y1: (cy1 - cell.margins.bottom).max(content_y0),
            },
            CellLayoutFlags {
                fixed_spacing: ctx.pos.fixed_spacing,
                allow_same_style_space: ctx.pos.allow_same_style_space,
                collect_tc: ctx.pos.collect_tc,
                record_settlement: !fr.is_repeated_header,
                clip_exact: matches!(src_row.height_spec, RowHeightSpec::Exact(_)),
                suppress_leading_before: fr.is_row_continuation,
                hide_mark: cell.hide_mark,
                text_direction: cell.text_direction,
                v_align: effective_valign,
            },
            mstate.settlement,
        );

        Some(TableCellBox {
            node_id: cell.node_id,
            col_index: cell.col_start,
            grid_span: cell.grid_span,
            row_span: span_rows,
            rect: crect,
            blocks: Arc::from(laid_blocks),
            text_direction: cell.text_direction,
            revision_decoration: cell.cell_rev_decoration,
        })
    }

    fn resolve_vmerge_anchor_cell_content<'a>(
        ctx: &MaterializeCellCtx<'a>,
        fr_idx: usize,
        c_idx: usize,
        span_info: (f64, bool),
        carries: &mut VMergeCarryMap,
        owned_blocks: &'a mut Option<Vec<CellBuiltBlock>>,
    ) -> (&'a [CellBuiltBlock], f64, f64, CellVAlign) {
        let fr = &ctx.frag_rows[fr_idx];
        let row_y0 = ctx.row_y0s[fr_idx];
        let (span_y1, ends_group) = span_info;
        let cell = &ctx.table.parsed.rows[fr.src_row_idx].cells[c_idx];
        let full_blocks = &ctx.table.cell_blocks[fr.src_row_idx][c_idx];
        if ends_group && !fr.is_row_continuation {
            return (
                full_blocks.as_slice(),
                cell.margins.top,
                ctx.table.cell_content_heights[fr.src_row_idx][c_idx],
                cell.v_align,
            );
        }
        let top_mar = if fr.is_row_continuation {
            0.0
        } else {
            cell.margins.top
        };
        let start_cur = if fr.is_row_continuation {
            carries
                .remove(&(fr.src_row_idx, c_idx))
                .unwrap_or((full_blocks.len(), CellBlockCursor::Line(0)))
        } else {
            (0, CellBlockCursor::Line(0))
        };
        let avail_inner = if ends_group {
            1e9
        } else {
            (span_y1 - row_y0 - top_mar).max(0.0)
        };
        let (taken, next_cur, taken_h) = take_cell_blocks_within(
            full_blocks,
            start_cur.clone(),
            avail_inner,
            ends_group,
            CellSpacingOpts {
                fixed_spacing: ctx.pos.fixed_spacing,
                allow_same_style_space: ctx.pos.allow_same_style_space,
            },
        );
        if !ends_group {
            carries.insert((fr.src_row_idx, c_idx), next_cur);
        }
        let valign = if ends_group && cursor_is_start(&start_cur) {
            cell.v_align
        } else {
            CellVAlign::Top
        };
        let slice_ref = owned_blocks.insert(taken);
        (slice_ref.as_slice(), top_mar, taken_h, valign)
    }

    fn materialize_vmerge_continue_cell(
        ctx: &MaterializeCellCtx<'_>,
        fr_idx: usize,
        cell: &super::grid::ParsedCell,
        mstate: &mut MaterializeMutState<'_>,
    ) -> Option<TableCellBox> {
        let fr = &ctx.frag_rows[fr_idx];
        if fr.is_repeated_header {
            return None;
        }
        let anchor = cell.vmerge_anchor?;
        let anchor_in_frag = ctx
            .frag_rows
            .iter()
            .any(|x| x.src_row_idx == anchor.0 && !x.is_repeated_header);
        if anchor_in_frag || !mstate.resumed_anchors.insert(anchor) {
            return None;
        }
        let anchor_cell = &ctx.table.parsed.rows[anchor.0].cells[anchor.1];
        let row_y0 = ctx.row_y0s[fr_idx];
        let (span_rows, span_y1, ends_group) = compute_cell_span_in_fragment(
            ctx.frag_rows,
            ctx.row_y0s,
            fr_idx,
            anchor_cell.vmerge_end_row,
        );
        let rxs = frag_row_col_xs(ctx, fr_idx);
        let (raw_cx0, raw_cx1) = super::ordered_pair(
            rxs[cell.col_start],
            rxs[cell.col_start + cell.grid_span],
        );
        let end_r = frag_end_src_row(
            ctx.frag_rows,
            fr_idx,
            anchor_cell.vmerge_end_row,
            fr.is_repeated_header,
        );
        let src_row = &ctx.table.parsed.rows[fr.src_row_idx];
        let sp_x = src_row.cell_spacing_pt;
        let sp_top = if fr.is_row_continuation {
            0.0
        } else {
            src_row.cell_spacing_pt
        };
        let sp_bot = if ends_group {
            ctx.table.parsed.rows[end_r].cell_spacing_pt
        } else {
            0.0
        };
        let crect = compute_separated_cell_rect(
            (raw_cx0, raw_cx1),
            (row_y0, span_y1),
            (sp_x, sp_top, sp_bot),
        );
        let (cx0, cy0, cx1, cy1) = (crect.x0, crect.y0, crect.x1, crect.y1);
        if let Some(shd) = cell.shading.or(anchor_cell.shading) {
            mstate.shadings.push(ShadingBox {
                rect: crect,
                color: shd,
                kind: ShadingKind::TableCell,
                pattern: cell.shading.map_or(anchor_cell.shading_pattern, |_| cell.shading_pattern),
            });
        }
        push_diagonal_borders(&mut mstate.extra_borders, &anchor_cell.borders, crect);
        if src_row.cell_spacing_pt > 0.0 {
            push_separated_cell_borders(
                &mut mstate.extra_borders,
                &ctx.table.parsed,
                fr.src_row_idx,
                end_r,
                anchor_cell,
                crect,
            );
        }
        let laid_blocks = take_and_layout_carried_vmerge(
            ctx,
            anchor,
            anchor_cell,
            (cx0, cx1, cy0, cy1),
            ends_group,
            mstate,
        );
        Some(TableCellBox {
            node_id: cell.node_id,
            col_index: cell.col_start,
            grid_span: cell.grid_span,
            row_span: span_rows,
            rect: crect,
            blocks: Arc::from(laid_blocks),
            text_direction: anchor_cell.text_direction,
            revision_decoration: cell.cell_rev_decoration,
        })
    }

    fn take_and_layout_carried_vmerge(
        ctx: &MaterializeCellCtx<'_>,
        anchor: (usize, usize),
        anchor_cell: &super::grid::ParsedCell,
        bounds: (f64, f64, f64, f64),
        ends_group: bool,
        mstate: &mut MaterializeMutState<'_>,
    ) -> Vec<BlockBox> {
        let Some(carries) = mstate.vmerge_carries.as_deref_mut() else {
            return Vec::new();
        };
        let Some(sc) = carries.remove(&anchor) else {
            return Vec::new();
        };
        let (cx0, cx1, row_y0, span_y1) = bounds;
        let full_blocks = &ctx.table.cell_blocks[anchor.0][anchor.1];
        let starts_at_top = cursor_is_start(&sc);
        let top_mar = if starts_at_top {
            anchor_cell.margins.top
        } else {
            0.0
        };
        let avail_inner = if ends_group {
            1e9
        } else {
            (span_y1 - row_y0 - top_mar).max(0.0)
        };
        let (taken, next_cur, taken_h) = take_cell_blocks_within(
            full_blocks,
            sc,
            avail_inner,
            ends_group,
            CellSpacingOpts {
                fixed_spacing: ctx.pos.fixed_spacing,
                allow_same_style_space: ctx.pos.allow_same_style_space,
            },
        );
        if !ends_group {
            carries.insert(anchor, next_cur);
        }
        let (vis_mar_l, vis_mar_r) = if ctx.table.parsed.bidi_visual {
            (anchor_cell.margins.right, anchor_cell.margins.left)
        } else {
            (anchor_cell.margins.left, anchor_cell.margins.right)
        };
        let content_x0 = cx0 + vis_mar_l;
        let content_x1 = (cx1 - vis_mar_r).max(content_x0 + 1.0);
        let avail_interior = (span_y1 - row_y0 - top_mar - anchor_cell.margins.bottom).max(0.0);
        let extra_y = (avail_interior - taken_h).max(0.0);
        let valign_dy = if ends_group && !anchor_cell.text_direction.is_vertical_flow() {
            match anchor_cell.v_align {
                CellVAlign::Top => top_mar,
                CellVAlign::Center => top_mar + extra_y * 0.5,
                CellVAlign::Bottom => top_mar + extra_y,
            }
        } else {
            top_mar
        };
        layout_cell_blocks(
            ctx.ap,
            &taken,
            CellBoxOrigin {
                x0: content_x0,
                x1: content_x1,
                cell_x0: cx0,
                cell_x1: cx1,
                y0: row_y0 + valign_dy,
                max_y1: (span_y1 - anchor_cell.margins.bottom).max(row_y0 + valign_dy),
            },
            CellLayoutFlags {
                fixed_spacing: ctx.pos.fixed_spacing,
                allow_same_style_space: ctx.pos.allow_same_style_space,
                collect_tc: ctx.pos.collect_tc,
                record_settlement: true,
                clip_exact: false,
                suppress_leading_before: !starts_at_top,
                hide_mark: anchor_cell.hide_mark,
                text_direction: anchor_cell.text_direction,
                v_align: anchor_cell.v_align,
            },
            mstate.settlement,
        )
    }

    #[derive(Clone, Copy)]
    struct CellBoxOrigin {
        x0: f64,
        x1: f64,
        cell_x0: f64,
        cell_x1: f64,
        y0: f64,
        max_y1: f64,
    }

    /// Word positions nested floating tables (`<w:tblpPr>`) relative to the enclosing cell outer box.
    fn compute_nested_float_x(
        cell_x0: f64,
        cell_x1: f64,
        fp: TableFloatSpec,
        table_w: f64,
    ) -> f64 {
        match fp.x_spec {
            Some(FloatXSpec::Left) => cell_x0,
            Some(FloatXSpec::Center) => cell_x0 + ((cell_x1 - cell_x0) - table_w) * 0.5,
            Some(FloatXSpec::Right) => cell_x1 - table_w,
            None => cell_x0 + fp.x_pt,
        }
    }

    #[derive(Clone, Copy)]
    struct CellLayoutFlags {
        fixed_spacing: bool,
        allow_same_style_space: bool,
        collect_tc: bool,
        record_settlement: bool,
        clip_exact: bool,
        suppress_leading_before: bool,
        hide_mark: bool,
        text_direction: rocx_fonts::TextDirection,
        v_align: CellVAlign,
    }

    fn vertical_para_thickness(p: &BuiltParagraphLines) -> f64 {
        if p.lines.is_empty() {
            p.empty_line_height_pt.max(1.0)
        } else {
            p.lines.iter().map(|l| l.rect.width().max(1.0)).sum()
        }
    }

    fn vertical_inline_align_factor(
        mode: rocx_fonts::VerticalLayoutMode,
        align: crate::cascade::ParagraphAlignment,
    ) -> f64 {
        use crate::cascade::ParagraphAlignment;
        let is_btt = mode.flows_bottom_to_top();
        match (is_btt, align) {
            (_, ParagraphAlignment::Center | ParagraphAlignment::Distribute) => 0.5,
            (true, ParagraphAlignment::Right) => 0.0,
            (true, _) => 1.0,
            (false, ParagraphAlignment::Right) => 1.0,
            (false, _) => 0.0,
        }
    }

    fn layout_vertical_cell_blocks(
        ap: &ActiveColumnPage,
        blocks: &[CellBuiltBlock],
        origin: CellBoxOrigin,
        flags: CellLayoutFlags,
        settlement: &mut FieldSettlementState,
    ) -> Vec<BlockBox> {
        let mut out: Vec<BlockBox> = Vec::with_capacity(blocks.len());
        let cell_inner_h = (origin.max_y1 - origin.y0).max(1.0);
        let stacks_rl = flags.text_direction.stacks_right_to_left();
        let mut content_w = 0.0_f64;
        let mut prev_p: Option<&BuiltParagraphLines> = None;
        for (idx, blk) in blocks.iter().enumerate() {
            if let CellBuiltBlock::Paragraph(p) = blk {
                if is_suppressed_hide_mark_para(blocks, idx, p, flags.hide_mark) {
                    continue;
                }
                let (gap, _, _) = cell_para_gap(
                    prev_p,
                    p,
                    idx == 0 && flags.suppress_leading_before,
                    flags.fixed_spacing,
                    flags.allow_same_style_space,
                );
                content_w += gap + vertical_para_thickness(p);
                prev_p = Some(p);
            }
        }
        let avail_w = (origin.x1 - origin.x0).max(0.0);
        let extra_x = (avail_w - content_w).max(0.0);
        let mut cur_x = if stacks_rl {
            match flags.v_align {
                CellVAlign::Top => origin.x1,
                CellVAlign::Center => origin.x1 - extra_x * 0.5,
                CellVAlign::Bottom => (origin.x0 + content_w).min(origin.x1),
            }
        } else {
            match flags.v_align {
                CellVAlign::Top => origin.x0,
                CellVAlign::Center => origin.x0 + extra_x * 0.5,
                CellVAlign::Bottom => (origin.x1 - content_w).max(origin.x0),
            }
        };
        let mut prev_para: Option<&BuiltParagraphLines> = None;
        for (idx, blk) in blocks.iter().enumerate() {
            let CellBuiltBlock::Paragraph(p) = blk else {
                continue;
            };
            let suppress_empty_mark = is_suppressed_hide_mark_para(blocks, idx, p, flags.hide_mark);
            let (gap, sb_col, ctx_applied) = if suppress_empty_mark {
                (0.0, 0.0, false)
            } else {
                cell_para_gap(
                    prev_para,
                    p,
                    idx == 0 && flags.suppress_leading_before,
                    flags.fixed_spacing,
                    flags.allow_same_style_space,
                )
            };
            let start_x = if stacks_rl { cur_x - gap } else { cur_x + gap };
            let v_mode = if p.vertical_mode.is_vertical_flow() {
                p.vertical_mode
            } else {
                flags.text_direction.to_layout_mode()
            };
            let factor = vertical_inline_align_factor(v_mode, p.para_style.alignment);
            let dy = origin.y0 + factor * (cell_inner_h - p.inline_budget_pt);
            let (para_box, next_x) = if p.lines.is_empty() {
                let w = if suppress_empty_mark {
                    0.0
                } else {
                    p.empty_line_height_pt.max(1.0)
                };
                let (x0, x1) = if stacks_rl {
                    (start_x - w, start_x)
                } else {
                    (start_x, start_x + w)
                };
                let r = Rect::new(x0, origin.y0, x1, origin.y0 + cell_inner_h);
                let pb = ParagraphBox {
                    part_id: p.part_id.clone(),
                    paragraph_id: p.paragraph_id,
                    style_id: p.style_id.clone(),
                    rect: r,
                    content_rect: r,
                    utf16_len: p.utf16_len,
                    is_rtl: p.is_rtl,
                    empty_line_height_pt: p.empty_line_height_pt,
                    empty_baseline_y_pt: origin.y0 + factor * cell_inner_h,
                    empty_caret_x_pt: x0 + 0.5 * w,
                    lines: Arc::from(Vec::new()),
                    borders: Arc::from(Vec::new()),
                    shadings: Arc::from(Vec::new()),
                    proof_spans: Arc::from(Vec::new()),
                    proof_squiggles: Arc::from(Vec::new()),
                    space_before_collapsed_pt: sb_col,
                    space_after_collapsed_pt: p.para_style.space_after_pt,
                    contextual_spacing_applied: ctx_applied,
                    keep_next: p.para_style.keep_next(),
                    keep_lines: p.para_style.keep_lines(),
                    page_break_before: p.para_style.page_break_before(),
                    vertical_mode: v_mode,
                    sdt_controls: Arc::from(Vec::new()),
                };
                (pb, if stacks_rl { x0 } else { x1 })
            } else {
                let mut x_cursor = start_x;
                let mut shifted_lines = Vec::with_capacity(p.lines.len());
                for src in &p.lines {
                    let lw = src.rect.width().max(1.0);
                    let lx0 = if stacks_rl { x_cursor - lw } else { x_cursor };
                    let mut l = src.clone();
                    crate::section::shift_line_contents_xy(&mut l, lx0, dy, false);
                    shifted_lines.push(l);
                    x_cursor = if stacks_rl {
                        x_cursor - lw
                    } else {
                        x_cursor + lw
                    };
                }
                let r = Rect::new(
                    start_x.min(x_cursor),
                    origin.y0,
                    start_x.max(x_cursor),
                    origin.y0 + cell_inner_h,
                );
                let pb = ParagraphBox {
                    part_id: p.part_id.clone(),
                    paragraph_id: p.paragraph_id,
                    style_id: p.style_id.clone(),
                    rect: r,
                    content_rect: r,
                    utf16_len: p.utf16_len,
                    is_rtl: p.is_rtl,
                    empty_line_height_pt: p.empty_line_height_pt,
                    empty_baseline_y_pt: origin.y0 + factor * cell_inner_h,
                    empty_caret_x_pt: r.x0 + 0.5 * r.width(),
                    lines: Arc::from(shifted_lines),
                    borders: Arc::from(Vec::new()),
                    shadings: Arc::from(Vec::new()),
                    proof_spans: Arc::from(Vec::new()),
                    proof_squiggles: Arc::from(Vec::new()),
                    space_before_collapsed_pt: sb_col,
                    space_after_collapsed_pt: p.para_style.space_after_pt,
                    contextual_spacing_applied: ctx_applied,
                    keep_next: p.para_style.keep_next(),
                    keep_lines: p.para_style.keep_lines(),
                    page_break_before: p.para_style.page_break_before(),
                    vertical_mode: v_mode,
                    sdt_controls: Arc::from(Vec::new()),
                };
                (pb, x_cursor)
            };
            out.push(BlockBox::Paragraph(Arc::new(para_box)));
            if flags.record_settlement && !settlement.paragraph_pages.contains_key(&p.paragraph_id) {
                record_settled_para_metadata(Some(ap), p, flags.collect_tc, settlement);
            }
            cur_x = next_x;
            if !suppress_empty_mark {
                prev_para = Some(p);
            }
        }
        out
    }

    fn materialize_cell_nested_table(
        ap: &ActiveColumnPage,
        nt: &PreparedTable,
        origin: CellBoxOrigin,
        cur_y: f64,
        flags: CellLayoutFlags,
        settlement: &mut FieldSettlementState,
    ) -> TableBox {
        let nested_x0 = match nt.parsed.float_spec {
            Some(fp) => {
                compute_nested_float_x(origin.cell_x0, origin.cell_x1, fp, nt.table_width_pt)
            }
            None => origin.x0 + nt.table_x0_offset_pt,
        };
        let slices: Vec<RowFragBuild> = (0..nt.parsed.rows.len())
            .map(|r| RowFragBuild {
                src_row_idx: r,
                is_repeated_header: false,
                is_row_continuation: false,
                height_pt: nt.row_heights_pt[r],
                cell_slices: None,
            })
            .collect();
        materialize_table_box(
            ap,
            nt,
            &slices,
            MaterializePos {
                x0: nested_x0,
                y0: cur_y,
                fixed_spacing: flags.fixed_spacing,
                allow_same_style_space: nt.allow_space_of_same_style_in_table,
                collect_tc: flags.collect_tc,
            },
            None,
            settlement,
        )
    }

    fn effective_band_text_direction(
        first_p: &BuiltParagraphLines,
        fallback: rocx_fonts::TextDirection,
    ) -> rocx_fonts::TextDirection {
        if first_p.para_style.has_explicit_text_direction() {
            first_p.para_style.text_direction()
        } else {
            fallback
        }
    }

    fn cell_is_pure_vertical(blocks: &[CellBuiltBlock], flags: CellLayoutFlags) -> bool {
        flags.text_direction.is_vertical_flow()
            && !blocks.is_empty()
            && blocks
                .iter()
                .all(|b| matches!(b, CellBuiltBlock::Paragraph(p) if p.vertical_mode.is_vertical_flow()))
    }

    fn layout_cell_blocks(
        ap: &ActiveColumnPage,
        blocks: &[CellBuiltBlock],
        origin: CellBoxOrigin,
        flags: CellLayoutFlags,
        settlement: &mut FieldSettlementState,
    ) -> Vec<BlockBox> {
        if cell_is_pure_vertical(blocks, flags) {
            return layout_vertical_cell_blocks(ap, blocks, origin, flags, settlement);
        }
        let mut out: Vec<BlockBox> = Vec::with_capacity(blocks.len());
        let mut cur_y = origin.y0;
        let mut prev_para: Option<&BuiltParagraphLines> = None;
        let mut idx = 0usize;

        while idx < blocks.len() {
            match &blocks[idx] {
                CellBuiltBlock::Paragraph(first_p) if first_p.vertical_mode.is_vertical_flow() => {
                    if let Some(pr) = prev_para {
                        cur_y += pr
                            .para_style
                            .space_after_pt
                            .clamp(0.0, MAX_PARAGRAPH_SPACING_PT);
                    }
                    let band_start = idx;
                    let mut band_h = 0.0_f64;
                    let mut last_v: Option<&BuiltParagraphLines> = None;
                    while idx < blocks.len()
                        && let CellBuiltBlock::Paragraph(vp) = &blocks[idx]
                        && vp.vertical_mode.is_vertical_flow()
                    {
                        if !is_suppressed_hide_mark_para(blocks, idx, vp, flags.hide_mark) {
                            band_h = band_h.max(vertical_para_height_pt(vp));
                            last_v = Some(vp);
                        }
                        idx += 1;
                    }
                    let band_h = band_h.max(1.0);
                    let mut band_flags = flags;
                    band_flags.text_direction =
                        effective_band_text_direction(first_p, flags.text_direction);
                    if !flags.text_direction.is_vertical_flow() {
                        band_flags.v_align = CellVAlign::Top;
                    }
                    let band_origin = CellBoxOrigin {
                        y0: cur_y,
                        max_y1: cur_y + band_h,
                        ..origin
                    };
                    if !flags.clip_exact || cur_y < origin.max_y1 {
                        out.extend(layout_vertical_cell_blocks(
                            ap,
                            &blocks[band_start..idx],
                            band_origin,
                            band_flags,
                            settlement,
                        ));
                    }
                    cur_y += band_h;
                    prev_para = last_v;
                }
                CellBuiltBlock::Paragraph(p) => {
                    let suppress_empty_mark =
                        is_suppressed_hide_mark_para(blocks, idx, p, flags.hide_mark);
                    let (gap, space_before_col, ctx_applied) = if suppress_empty_mark {
                        (0.0, 0.0, false)
                    } else {
                        cell_para_gap(
                            prev_para,
                            p,
                            idx == 0 && flags.suppress_leading_before,
                            flags.fixed_spacing,
                            flags.allow_same_style_space,
                        )
                    };
                    let prev_same = prev_para.is_some_and(|pr| border_group_matches(pr, p));
                    let next_para = blocks.get(idx + 1).and_then(|n| match n {
                        CellBuiltBlock::Paragraph(np)
                            if !np.vertical_mode.is_vertical_flow() =>
                        {
                            Some(np.as_ref())
                        }
                        _ => None,
                    });
                    let suppress_bottom = next_para_continues_border_group(p, next_para);
                    let pad_t = if suppress_empty_mark {
                        0.0
                    } else {
                        para_top_border_pad_pt(p, prev_same)
                    };
                    let frag_y0 = cur_y + gap + pad_t;
                    let para_box = materialize_cell_paragraph(
                        p,
                        prev_para,
                        out.last_mut(),
                        CellParaPos {
                            x0: origin.x0,
                            x1: origin.x1,
                            y0: frag_y0,
                            space_before_col,
                            ctx_applied,
                            suppress_empty_mark,
                            suppression: ParagraphBorderSuppression {
                                suppress_top: prev_same,
                                suppress_bottom,
                                allow_between: prev_same,
                                suppress_contextual_collapse: flags.allow_same_style_space,
                                ..ParagraphBorderSuppression::default()
                            },
                        },
                    );
                    let next_y = para_box.rect.y1;
                    let emitted = !flags.clip_exact || frag_y0 < origin.max_y1;
                    if emitted {
                        out.push(BlockBox::Paragraph(Arc::new(para_box)));
                        if flags.record_settlement
                            && !settlement.paragraph_pages.contains_key(&p.paragraph_id)
                        {
                            record_settled_para_metadata(Some(ap), p, flags.collect_tc, settlement);
                        }
                    }
                    cur_y = next_y;
                    if !suppress_empty_mark {
                        prev_para = Some(p);
                    }
                    idx += 1;
                }
                CellBuiltBlock::NestedTable(nt) => {
                    if let Some(pr) = prev_para {
                        cur_y += pr.para_style.space_after_pt;
                    }
                    let nested_box =
                        materialize_cell_nested_table(ap, nt, origin, cur_y, flags, settlement);
                    cur_y = nested_box.rect.y1;
                    prev_para = None;
                    out.push(BlockBox::Table(Arc::new(nested_box)));
                    idx += 1;
                }
            }
        }
        out
    }

    struct CellParaPos {
        x0: f64,
        x1: f64,
        y0: f64,
        space_before_col: f64,
        ctx_applied: bool,
        suppress_empty_mark: bool,
        suppression: ParagraphBorderSuppression,
    }

    fn materialize_cell_paragraph(
        p: &BuiltParagraphLines,
        prev_para: Option<&BuiltParagraphLines>,
        prev_block: Option<&mut BlockBox>,
        pos: CellParaPos,
    ) -> ParagraphBox {
        if p.lines.is_empty() {
            let eff_h = if pos.suppress_empty_mark {
                0.0
            } else {
                p.empty_line_height_pt
            };
            let content_rect = Rect::new(pos.x0, pos.y0, pos.x1, pos.y0 + eff_h);
            let (borders, shadings, outer_rect) = if pos.suppress_empty_mark {
                (Vec::new(), Vec::new(), content_rect)
            } else {
                build_paragraph_decorations_with_suppression(
                    prev_para,
                    p,
                    content_rect,
                    prev_block,
                    pos.suppression,
                )
            };
            let sdt_controls = crate::line_break::resolve_sdt_controls_for_fragment(
                &p.sdt_controls,
                &[],
                content_rect,
                pos.x0 + p.empty_caret_x_rel,
                pos.y0 + p.empty_baseline_y_pt,
                p.empty_line_height_pt,
            );
            return ParagraphBox {
                part_id: p.part_id.clone(),
                paragraph_id: p.paragraph_id,
                style_id: p.style_id.clone(),
                rect: outer_rect,
                content_rect,
                utf16_len: p.utf16_len,
                is_rtl: p.is_rtl,
                empty_line_height_pt: p.empty_line_height_pt,
                empty_baseline_y_pt: pos.y0 + p.empty_baseline_y_pt,
                empty_caret_x_pt: pos.x0 + p.empty_caret_x_rel,
                lines: Arc::from(Vec::new()),
                borders: Arc::from(borders),
                shadings: Arc::from(shadings),
                proof_spans: Arc::from(Vec::new()),
                proof_squiggles: Arc::from(Vec::new()),
                space_before_collapsed_pt: pos.space_before_col,
                space_after_collapsed_pt: if pos.suppress_empty_mark {
                    0.0
                } else {
                    p.para_style.space_after_pt
                },
                contextual_spacing_applied: pos.ctx_applied,
                keep_next: p.para_style.keep_next(),
                keep_lines: p.para_style.keep_lines(),
                page_break_before: p.para_style.page_break_before(),
                vertical_mode: p.vertical_mode,
                sdt_controls,
            };
        }

        let mut shifted_lines = Vec::with_capacity(p.lines.len());
        let mut cur_y = pos.y0;
        for src in &p.lines {
            let lh = src.rect.height();
            let mut l = src.clone();
            translate_line_box(&mut l, pos.x0, cur_y);
            shifted_lines.push(l);
            cur_y += lh;
        }
        let content_rect = Rect::new(pos.x0, pos.y0, pos.x1, cur_y);
        let (borders, shadings, outer_rect) = build_paragraph_decorations_with_suppression(
            prev_para,
            p,
            content_rect,
            prev_block,
            pos.suppression,
        );
        let lines_arc: Arc<[crate::model::LineBox]> = Arc::from(shifted_lines);
        let sdt_controls = crate::line_break::resolve_sdt_controls_for_fragment(
            &p.sdt_controls,
            &lines_arc,
            content_rect,
            pos.x0 + p.empty_caret_x_rel,
            pos.y0 + p.empty_baseline_y_pt,
            p.empty_line_height_pt,
        );
        ParagraphBox {
            part_id: p.part_id.clone(),
            paragraph_id: p.paragraph_id,
            style_id: p.style_id.clone(),
            rect: outer_rect,
            content_rect,
            utf16_len: p.utf16_len,
            is_rtl: p.is_rtl,
            empty_line_height_pt: p.empty_line_height_pt,
            empty_baseline_y_pt: pos.y0 + p.empty_baseline_y_pt,
            empty_caret_x_pt: pos.x0 + p.empty_caret_x_rel,
            lines: lines_arc,
            borders: Arc::from(borders),
            shadings: Arc::from(shadings),
            proof_spans: Arc::from(Vec::new()),
            proof_squiggles: Arc::from(Vec::new()),
            space_before_collapsed_pt: pos.space_before_col,
            space_after_collapsed_pt: p.para_style.space_after_pt,
            contextual_spacing_applied: pos.ctx_applied,
            keep_next: p.para_style.keep_next(),
            keep_lines: p.para_style.keep_lines(),
            page_break_before: p.para_style.page_break_before(),
            vertical_mode: p.vertical_mode,
            sdt_controls,
        }
    }

    fn compute_cell_span_in_fragment(
        frag_rows: &[RowFragBuild],
        row_y0s: &[f64],
        start_frag_idx: usize,
        vmerge_end_row: usize,
    ) -> (usize, f64, bool) {
        let start_hdr = frag_rows[start_frag_idx].is_repeated_header;
        let mut span = 1usize;
        let mut last_src = frag_rows[start_frag_idx].src_row_idx;
        let mut end_y1 = row_y0s[start_frag_idx] + frag_rows[start_frag_idx].height_pt;
        for idx in (start_frag_idx + 1)..frag_rows.len() {
            if frag_rows[idx].is_repeated_header != start_hdr {
                break;
            }
            if frag_rows[idx].src_row_idx <= vmerge_end_row {
                span += 1;
                last_src = frag_rows[idx].src_row_idx;
                end_y1 = row_y0s[idx] + frag_rows[idx].height_pt;
            } else {
                break;
            }
        }
        (span, end_y1, last_src >= vmerge_end_row)
    }

    fn build_col_xs(table_x0: f64, col_widths: &[f64], bidi_visual: bool) -> Vec<f64> {
        let mut xs = Vec::with_capacity(col_widths.len() + 1);
        if bidi_visual {
            let mut x = table_x0 + col_widths.iter().sum::<f64>();
            xs.push(x);
            for &w in col_widths {
                x -= w;
                xs.push(x);
            }
        } else {
            let mut x = table_x0;
            xs.push(x);
            for &w in col_widths {
                x += w;
                xs.push(x);
            }
        }
        xs
    }
}

#[cfg(test)]
mod tests {
    use rocx_store::WML_NS;

    use crate::line_break::{LayoutOptions, layout_document_full};
    use crate::model::{BlockBox, TableBox};
    use crate::tests::{build_test_pkg, bundled_measurer};

    fn collect_tables(doc: &crate::DocumentLayout) -> Vec<(usize, &TableBox)> {
        let mut out = Vec::new();
        for (p_idx, page) in doc.pages.iter().enumerate() {
            for col in page.columns.iter() {
                for blk in col.blocks.iter() {
                    if let BlockBox::Table(t) = blk {
                        out.push((p_idx, t.as_ref()));
                    }
                }
            }
        }
        out
    }

    fn layout_wml(doc_body: &str, extra_styles: &str, compat_xml: &str) -> crate::DocumentLayout {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>{doc_body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style>{extra_styles}</w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{compat_xml}</w:settings>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout")
    }

    #[test]
    fn spans_vmerge_valign_borders_shading_and_bidi_visual_layout() {
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="5000" w:type="pct"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:bidiVisual/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="12" w:color="112233"/>
                        <w:bottom w:val="double" w:sz="6" w:color="445566"/>
                        <w:insideH w:val="single" w:sz="4" w:color="999999"/>
                        <w:insideV w:val="single" w:sz="4" w:color="999999"/>
                    </w:tblBorders>
                    <w:tblCellMar>
                        <w:top w:w="100" w:type="dxa"/>
                        <w:left w:w="120" w:type="dxa"/>
                    </w:tblCellMar>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:trHeight w:val="720" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vAlign w:val="center"/><w:shd w:val="clear" w:fill="EEEEEE"/></w:tcPr><w:p><w:r><w:t>Span2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/><w:vAlign w:val="bottom"/><w:tcBorders><w:left w:val="nil"/></w:tcBorders></w:tcPr><w:p><w:r><w:t>TopMerge</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="400" w:hRule="atLeast"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:t>OrphanContinue</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2400" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Mid</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p><w:r><w:t/></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 1);
        let t = tables[0].1;
        assert_eq!(t.rows.len(), 2);
        assert_eq!(t.rows[0].cells.len(), 2);
        assert_eq!(t.rows[0].cells[0].grid_span, 2);
        assert_eq!(t.rows[0].cells[1].row_span, 2);
        assert!(t.rows[0].cells[0].rect.x0 > t.rows[0].cells[1].rect.x0);
        assert!(t.rows[0].cells[0].rect.x0 < t.rows[0].cells[0].rect.x1);
        assert!(t.rows[0].cells[1].rect.x0 < t.rows[0].cells[1].rect.x1);
        assert!((t.rows[0].rect.height() - 36.0).abs() < 0.2);
        assert!(!t.borders.is_empty());
        assert!(!t.shadings.is_empty());
    }

    #[test]
    fn bidi_visual_reverses_columns_applies_rtl_indent_and_respects_val_zero() {
        let rtl_tbl = r#"
            <w:tbl>
                <w:tblPr>
                    <w:bidiVisual/>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblInd w:w="-400" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="4" w:color="000000"/>
                        <w:bottom w:val="single" w:sz="4" w:color="000000"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="4000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:shd w:val="clear" w:fill="DDDDDD"/></w:tcPr><w:p><w:r><w:t>FirstLogical</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>SecondLogical</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(rtl_tbl, "", "");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 1);
        let t = tables[0].1;
        // Letter width = 612pt, 1in margins => content x = 72..540; tblW = 300pt; tblInd = -20pt => right edge at 560, left edge at 260.
        assert!((t.rect.x1 - 560.0).abs() < 0.2, "got rect {:?}", t.rect);
        assert!((t.rect.x0 - 260.0).abs() < 0.2, "got rect {:?}", t.rect);
        let c0 = &t.rows[0].cells[0];
        let c1 = &t.rows[0].cells[1];
        assert!((c0.rect.x0 - 460.0).abs() < 0.2 && (c0.rect.x1 - 560.0).abs() < 0.2);
        assert!((c1.rect.x0 - 260.0).abs() < 0.2 && (c1.rect.x1 - 460.0).abs() < 0.2);
        assert!(
            t.borders
                .iter()
                .all(|b| b.rect.x0 <= b.rect.x1 && b.rect.y0 <= b.rect.y1)
        );
        assert!(t.shadings.iter().all(|s| s.rect.x0 < s.rect.x1));

        let off_tbl = r#"
            <w:tbl>
                <w:tblPr>
                    <w:bidiVisual w:val="0"/>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="4000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>LeftLogical</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>RightLogical</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let off_layout = layout_wml(off_tbl, "", "");
        let off_tables = collect_tables(&off_layout);
        let t_off = off_tables[0].1;
        assert!((t_off.rect.x0 - 72.0).abs() < 0.2);
        assert!(t_off.rows[0].cells[0].rect.x0 < t_off.rows[0].cells[1].rect.x0);
    }

    #[test]
    fn autofit_spanning_nowrap_header_respects_narrow_column_preferred_width() {
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="8926" w:type="dxa"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="876"/><w:gridCol w:w="8050"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="8926" w:type="dxa"/><w:gridSpan w:val="2"/><w:noWrap/></w:tcPr>
                        <w:p><w:r><w:t>Very wide spanning table header title inside a two column table</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="876" w:type="dxa"/><w:noWrap/></w:tcPr><w:p><w:r><w:t>AP1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="8050" w:type="dxa"/><w:noWrap/></w:tcPr><w:p><w:r><w:t>33 000 Kč měsíčně</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 1);
        let row1 = &tables[0].1.rows[1];
        let col0_w = row1.cells[0].rect.width();
        let col1_w = row1.cells[1].rect.width();
        assert!(
            (col0_w - 43.8).abs() < 1.0,
            "narrow col 0 should stay near 876 dxa (43.8pt), got {col0_w}pt (col1={col1_w}pt)"
        );
    }

    #[test]
    fn legacy_frame_pr_table_floats_to_page_anchor_coordinates() {
        let framed_tbl = r#"
            <w:tbl>
                <w:tblPr><w:tblW w:w="8000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="5000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr>
                        <w:p><w:pPr><w:framePr w:w="8000" w:wrap="none" w:vAnchor="page" w:hAnchor="page" w:x="504" w:y="2880"/></w:pPr><w:r><w:t>Left</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="5000" w:type="dxa"/></w:tcPr>
                        <w:p><w:pPr><w:framePr w:w="8000" w:wrap="none" w:vAnchor="page" w:hAnchor="page" w:x="504" w:y="2880"/></w:pPr><w:r><w:t>Right</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(framed_tbl, "", "");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 1);
        let t = tables[0].1;
        // x=504 dxa => 25.2pt from page left, y=2880 dxa => 144.0pt from page top
        assert!((t.rect.x0 - 25.2).abs() < 0.2, "got x0={}", t.rect.x0);
        assert!((t.rect.y0 - 144.0).abs() < 0.2, "got y0={}", t.rect.y0);

        let partial_frame = r#"
            <w:tbl>
                <w:tblPr><w:tblW w:w="8000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="5000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:p><w:pPr><w:framePr w:hAnchor="page" w:x="504" w:y="2880"/></w:pPr><w:r><w:t>OnlyOne</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Unframed</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let unframed_layout = layout_wml(partial_frame, "", "");
        let unframed_tables = collect_tables(&unframed_layout);
        assert!(
            (unframed_tables[0].1.rect.x0 - 72.0).abs() < 0.2,
            "partial framePr must not float table away from margin 72pt"
        );
    }

    #[test]
    fn repeating_header_cant_split_and_oversized_row_paginate_safely() {
        let mut rows = String::from(
            r#"<w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:p><w:r><w:t>HeaderCol</w:t></w:r></w:p></w:tc></w:tr>"#,
        );
        for idx in 0..45 {
            rows.push_str(&format!(
                r#"<w:tr><w:trPr><w:cantSplit/><w:trHeight w:val="500" w:hRule="atLeast"/></w:trPr><w:tc><w:p><w:r><w:t>Row {idx}</w:t></w:r></w:p></w:tc></w:tr>"#
            ));
        }
        let body = format!(
            r#"<w:tbl><w:tblPr><w:tblLayout w:type="autofit"/></w:tblPr><w:tblGrid><w:gridCol w:w="5000"/></w:tblGrid>{rows}</w:tbl>"#
        );
        let layout = layout_wml(&body, "", "");
        let tables = collect_tables(&layout);
        assert!(tables.len() >= 2, "expected table to span pages");
        let page1_tbl = tables
            .iter()
            .find(|(p, _)| *p == 1)
            .expect("page 1 table")
            .1;
        assert!(page1_tbl.rows[0].is_repeated_header);

        let mut giant_paras = String::new();
        for i in 0..70 {
            giant_paras.push_str(&format!("<w:p><w:r><w:t>Giant line {i}</w:t></w:r></w:p>"));
        }
        let giant_body = format!(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="6000"/></w:tblGrid><w:tr><w:trPr><w:cantSplit/></w:trPr><w:tc>{giant_paras}</w:tc></w:tr></w:tbl>"#
        );
        let giant_layout = layout_wml(&giant_body, "", "");
        assert!(giant_layout.pages.len() >= 2);
    }

    #[test]
    fn nested_floating_conditional_and_empty_tables_behave_safely() {
        let style = r#"
            <w:style w:type="table" w:styleId="GridAccent">
                <w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr><w:tcPr><w:shd w:val="clear" w:fill="DDEEFF"/></w:tcPr></w:tblStylePr>
                <w:tblStylePr w:type="lastRow"><w:tcPr><w:shd w:val="clear" w:fill="CCCCCC"/></w:tcPr></w:tblStylePr>
                <w:tblStylePr w:type="band1Horz"><w:tcPr><w:shd w:val="clear" w:fill="F5F5F5"/></w:tcPr></w:tblStylePr>
            </w:style>"#;
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblStyle w:val="GridAccent"/>
                    <w:tblLook w:val="04A0" w:firstRow="1" w:lastRow="1" w:noHBand="0"/>
                    <w:tblpPr w:horzAnchor="margin" w:vertAnchor="text" w:tblpXSpec="right" w:leftFromText="144" w:rightFromText="144"/>
                    <w:tblW w:w="4000" w:type="dxa"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>
                <w:tr><w:tc>
                    <w:tbl><w:tblGrid><w:gridCol w:w="1500"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Nested</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                    <w:p><w:r><w:t>AfterNested</w:t></w:r></w:p>
                </w:tc></w:tr>
                <w:tr><w:tc><w:p><w:r><w:t>Last</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>
            <w:tbl/>
            <w:tbl><w:tr/></w:tbl>
            <w:p><w:r><w:t>Flow around floating table</w:t></w:r></w:p>"#;
        let layout = layout_wml(body, style, "");
        let tables = collect_tables(&layout);
        assert!(!tables.is_empty());
        let first_tbl = tables[0].1;
        assert!(
            first_tbl.rows[0].cells[0]
                .blocks
                .iter()
                .any(|b| matches!(b, BlockBox::Table(_)))
        );
    }

    #[test]
    fn splittable_row_carried_vmerge_autofit_and_float_anchors_paginate_cleanly() {
        let mut tall_paras = String::new();
        for i in 0..70 {
            tall_paras.push_str(&format!("<w:p><w:r><w:t>Split line {i}</w:t></w:r></w:p>"));
        }
        let body = format!(
            r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblLayout w:type="autofit"/>
                    <w:tblpPr w:horzAnchor="page" w:vertAnchor="page" w:tblpXSpec="center" w:tblpYSpec="top"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:tblHeader/></w:trPr>
                    <w:tc><w:p><w:r><w:t>Col A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Col B</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr>{tall_paras}</w:tc>
                    <w:tc><w:p><w:r><w:t>Side 1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>Side 2</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#
        );
        let layout = layout_wml(&body, "", "");
        assert!(layout.pages.len() >= 2);
        let tables = collect_tables(&layout);
        assert!(tables.len() >= 2);
    }

    #[test]
    fn table_formula_layout_and_command_refresh_round_trip() {
        use crate::fields::{FieldKind, parse_field_instruction};

        assert_eq!(
            parse_field_instruction(r#"=SUM(ABOVE) \# "$#,##0.00""#),
            FieldKind::Formula {
                expr: "=SUM(ABOVE)".to_owned(),
                number_format: Some("$#,##0.00".to_owned()),
            }
        );

        let body = r#"
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>25</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>15</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:fldSimple w:instr="=SUM(ABOVE)"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> =SUM(ABOVE) \# "$#,##0.00" </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                        <w:r><w:t>stale</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                    </w:p></w:tc>
                    <w:tc><w:p><w:fldSimple w:instr="=AVERAGE(LEFT)"><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:p><w:r><w:t>25</w:t></w:r></w:p>
            <w:p><w:r><w:t>$25.00</w:t></w:r></w:p>"#;
        let layout = layout_wml(body, "", "");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 1);
        let tbl = tables[0].1;

        let cell_glyphs = |r: usize, c: usize| -> Vec<u32> {
            tbl.rows[r].cells[c]
                .blocks
                .iter()
                .filter_map(|b| match b {
                    BlockBox::Paragraph(p) => Some(p),
                    _ => None,
                })
                .flat_map(|p| p.lines.iter())
                .flat_map(|l| l.runs.iter())
                .flat_map(|run| run.glyphs.iter().map(|g| g.glyph_id))
                .collect()
        };
        let para_glyphs = |para_idx: usize| -> Vec<u32> {
            let paras: Vec<_> = layout.pages[0].columns[0]
                .blocks
                .iter()
                .filter_map(|b| match b {
                    BlockBox::Paragraph(p) => Some(p),
                    _ => None,
                })
                .collect();
            paras[para_idx].lines[0].runs[0]
                .glyphs
                .iter()
                .map(|g| g.glyph_id)
                .collect()
        };

        assert_eq!(cell_glyphs(1, 1), para_glyphs(0));
        assert_eq!(cell_glyphs(2, 0), para_glyphs(1));
        assert_eq!(cell_glyphs(2, 1), para_glyphs(0));
    }

    #[test]
    fn no_wrap_cell_keeps_text_on_single_line_unlike_wrapped_cell() {
        let body = r#"<w:tbl>
                <w:tblPr><w:tblLayout w:type="fixed"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="900"/><w:gridCol w:w="900"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="900" w:type="dxa"/><w:noWrap/></w:tcPr>
                        <w:p><w:r><w:t>Long single line cell text</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="900" w:type="dxa"/></w:tcPr>
                        <w:p><w:r><w:t>Long single line cell text</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 1);
        let tbl = tables[0].1;
        let line_count = |c: usize| -> usize {
            tbl.rows[0].cells[c]
                .blocks
                .iter()
                .filter_map(|b| match b {
                    BlockBox::Paragraph(p) => Some(p.lines.len()),
                    _ => None,
                })
                .sum()
        };
        assert_eq!(line_count(0), 1, "noWrap cell must not soft-wrap");
        assert!(line_count(1) > 1, "normal narrow cell must soft-wrap");
    }

    #[test]
    fn no_wrap_cell_rtl_and_centered_stay_within_cell_bounds() {
        let body = r#"<w:tbl>
                <w:tblPr><w:tblLayout w:type="fixed"/><w:tblW w:w="4000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="2000" w:type="dxa"/><w:noWrap/></w:tcPr>
                        <w:p><w:pPr><w:bidi/></w:pPr><w:r><w:t>RTL</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="2000" w:type="dxa"/><w:noWrap/></w:tcPr>
                        <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>MID</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 1);
        let tbl = tables[0].1;
        for c_idx in [0usize, 1] {
            let cell = &tbl.rows[0].cells[c_idx];
            let p = match &cell.blocks[0] {
                BlockBox::Paragraph(p) => p,
                other => panic!("expected paragraph in cell {c_idx}, got {other:?}"),
            };
            assert_eq!(p.lines.len(), 1);
            for run in p.lines[0].runs.iter() {
                assert!(
                    run.x_pt >= cell.rect.x0 - 0.5 && run.x_pt + run.width_pt <= cell.rect.x1 + 0.5,
                    "cell {c_idx} run [{}, {}] escaped cell bounds [{}, {}]",
                    run.x_pt,
                    run.x_pt + run.width_pt,
                    cell.rect.x0,
                    cell.rect.x1
                );
            }
        }
    }

    #[test]
    fn nested_table_inside_single_outer_row_splits_across_pages() {
        let mut inner_rows = String::new();
        for idx in 0..55 {
            inner_rows.push_str(&format!(
                r#"<w:tr><w:tc><w:p><w:r><w:t>InnerRow {idx}</w:t></w:r></w:p></w:tc></w:tr>"#
            ));
        }
        let body = format!(
            r#"<w:tbl>
                <w:tblGrid><w:gridCol w:w="7000"/></w:tblGrid>
                <w:tr><w:tc>
                    <w:tbl><w:tblGrid><w:gridCol w:w="6500"/></w:tblGrid>{inner_rows}</w:tbl>
                    <w:p/>
                </w:tc></w:tr>
            </w:tbl>"#
        );
        let layout = layout_wml(&body, "", "");
        assert!(
            layout.pages.len() >= 2,
            "multi-row nested table in 1-row outer table must split across pages"
        );
        let tables = collect_tables(&layout);
        let total_inner_rows: usize = tables
            .iter()
            .flat_map(|(_, tbl)| tbl.rows.iter())
            .flat_map(|row| row.cells.iter())
            .flat_map(|cell| cell.blocks.iter())
            .filter_map(|blk| match blk {
                BlockBox::Table(nt) => Some(nt.rows.len()),
                _ => None,
            })
            .sum();
        assert_eq!(total_inner_rows, 55, "every nested row must be preserved");
    }

    #[test]
    fn deeply_nested_single_row_table_with_tall_paragraphs_splits_across_pages() {
        let mut deep_paras = String::new();
        for idx in 0..90 {
            deep_paras.push_str(&format!("<w:p><w:r><w:t>DeepLine {idx}</w:t></w:r></w:p>"));
        }
        let body = format!(
            r#"<w:tbl>
                <w:tblGrid><w:gridCol w:w="7000"/></w:tblGrid>
                <w:tr><w:tc>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="6500"/></w:tblGrid>
                        <w:tr><w:tc>{deep_paras}</w:tc></w:tr>
                    </w:tbl>
                    <w:p/>
                </w:tc></w:tr>
            </w:tbl>"#
        );
        let layout = layout_wml(&body, "", "");
        assert!(
            layout.pages.len() >= 2,
            "2-level single-row nested table with 90 paragraphs must split across pages"
        );
        fn count_nested_lines(blks: &[BlockBox]) -> usize {
            blks.iter()
                .map(|b| match b {
                    BlockBox::Paragraph(p) => p.lines.len(),
                    BlockBox::Table(t) => t
                        .rows
                        .iter()
                        .flat_map(|r| r.cells.iter())
                        .map(|c| count_nested_lines(&c.blocks))
                        .sum(),
                    BlockBox::SubDocument(_) => 0,
                })
                .sum()
        }
        let total_lines: usize = layout
            .pages
            .iter()
            .flat_map(|p| p.columns.iter())
            .map(|c| count_nested_lines(&c.blocks))
            .sum();
        assert_eq!(total_lines, 90, "all 90 lines must survive nested row splits");
    }

    #[test]
    fn centered_and_right_tables_wider_than_column_overflow_symmetrically() {
        // 12240 dxa = 612pt, margins 2120 dxa = 106pt left/right => col_w = 400pt (x in [106, 506]).
        // Fixed 9600 dxa = 480pt table centered => offset = -40pt (x0 = 66pt), right => -80pt (x0 = 26pt).
        let make_doc = |jc: &str| {
            format!(
                r#"<w:document xmlns:w="{WML_NS}"><w:body>
                    <w:tbl>
                        <w:tblPr>
                            <w:tblW w:w="9600" w:type="dxa"/>
                            <w:jc w:val="{jc}"/>
                            <w:tblLayout w:type="fixed"/>
                        </w:tblPr>
                        <w:tblGrid><w:gridCol w:w="9600"/></w:tblGrid>
                        <w:tr><w:tc><w:p><w:r><w:t>Wide</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="2120" w:bottom="1440" w:left="2120"/></w:sectPr>
                </w:body></w:document>"#
            )
        };
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let measurer = bundled_measurer();

        let center_pkg = build_test_pkg(&make_doc("center"), &styles, &settings, None, None);
        let center_layout =
            layout_document_full(&center_pkg, &measurer, None, &LayoutOptions::default())
                .expect("center wide table");
        let center_tables = collect_tables(&center_layout);
        assert!(
            (center_tables[0].1.rect.x0 - 66.0).abs() < 0.2,
            "centered 480pt table in [106, 506] should start at x0=66pt, got {}",
            center_tables[0].1.rect.x0
        );

        let right_pkg = build_test_pkg(&make_doc("right"), &styles, &settings, None, None);
        let right_layout =
            layout_document_full(&right_pkg, &measurer, None, &LayoutOptions::default())
                .expect("right wide table");
        let right_tables = collect_tables(&right_layout);
        assert!(
            (right_tables[0].1.rect.x0 - 26.0).abs() < 0.2,
            "right-aligned 480pt table in [106, 506] should start at x0=26pt, got {}",
            right_tables[0].1.rect.x0
        );
    }

    #[test]
    fn inline_table_wraps_beside_floating_square_obstacle() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"
                xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                <w:body>
                    <w:p><w:r><w:drawing>
                        <wp:anchor distT="0" distB="0" distL="0" distR="114300" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                            <wp:simplePos x="0" y="0"/>
                            <wp:positionH relativeFrom="page"><wp:posOffset>-13970</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="page"><wp:posOffset>0</wp:posOffset></wp:positionV>
                            <wp:extent cx="1595755" cy="9144000"/>
                            <wp:effectExtent l="38100" t="0" r="118745" b="0"/>
                            <wp:wrapSquare wrapText="bothSides"/>
                            <a:graphic>
                                <a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                    <wps:wsp><wps:spPr><a:prstGeom prst="rect"/></wps:spPr></wps:wsp>
                                </a:graphicData>
                            </a:graphic>
                        </wp:anchor>
                    </w:drawing></w:r></w:p>
                    <w:tbl>
                        <w:tblPr>
                            <w:tblW w:w="7109" w:type="dxa"/>
                            <w:jc w:val="center"/>
                            <w:tblLayout w:type="fixed"/>
                        </w:tblPr>
                        <w:tblGrid><w:gridCol w:w="7109"/></w:tblGrid>
                        <w:tr><w:tc><w:p><w:r><w:t>Delegate</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 1);
        // Obstacle outer_rect.x1 = -1.10 + 125.65 + 9.35 + 9.00 = 142.90pt; col_x1 = 576pt.
        // Centered 355.45pt table in [142.90, 576.0] => x0 ≈ 181.725pt.
        let got_x0 = tables[0].1.rect.x0;
        assert!(
            (got_x0 - 181.7).abs() < 0.5,
            "centered inline table should wrap inside [142.9, 576.0] at x0≈181.7pt, got {got_x0}"
        );
    }

    #[test]
    fn autofit_table_preserves_unbreakable_column_minimums_past_column_width() {
        let underscores = "_".repeat(500);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblPr>
                        <w:tblW w:w="11199" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/><w:gridCol w:w="4500"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>SuperlongunbreakablewordColumnOneTokenWidth</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>SuperlongunbreakablewordColumnTwoTokenWidth</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>SuperlongunbreakablewordColumnThreeTokenWidth</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:tbl>
                    <w:tblPr>
                        <w:tblW w:w="10476" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="10476"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>{underscores}</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 2);
        let expanded_w = tables[0].1.rect.width();
        assert!(
            (600.0..=680.0).contains(&expanded_w),
            "autofit table with expanded tblGrid=675pt should exceed 523.3pt up to tblGrid cap, got {expanded_w}"
        );
        let fill_line_w = tables[1].1.rect.width();
        assert!(
            fill_line_w <= 525.0,
            "autofit fill-in underscore table must stay capped at tblGrid/avail_w (<= 525pt), got {fill_line_w}"
        );
    }

    #[test]
    fn nested_floating_tables_align_to_enclosing_cell_regardless_of_horz_anchor() {
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="9000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="6000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="3000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>LeftCol</w:t></w:r></w:p></w:tc>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="6000" w:type="dxa"/></w:tcPr>
                        <w:tbl>
                            <w:tblPr><w:tblpPr w:horzAnchor="page" w:vertAnchor="text" w:tblpX="1000" w:tblpY="0"/><w:tblW w:w="2000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                            <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Num</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                        <w:p><w:r><w:t>Gap1</w:t></w:r></w:p>
                        <w:tbl>
                            <w:tblPr><w:tblpPr w:horzAnchor="text" w:vertAnchor="text" w:tblpXSpec="center" w:tblpY="0"/><w:tblW w:w="2000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                            <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Center</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                        <w:p><w:r><w:t>Gap2</w:t></w:r></w:p>
                        <w:tbl>
                            <w:tblPr><w:tblpPr w:horzAnchor="margin" w:vertAnchor="text" w:tblpXSpec="right" w:tblpY="0"/><w:tblW w:w="2000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                            <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Right</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                        <w:p><w:r><w:t>Gap3</w:t></w:r></w:p>
                        <w:tbl>
                            <w:tblPr><w:tblpPr w:horzAnchor="text" w:vertAnchor="text" w:tblpXSpec="left" w:tblpY="0"/><w:tblW w:w="2000" w:type="dxa"/><w:tblLayout w:type="fixed"/></w:tblPr>
                            <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:tcPr><w:tcW w:w="2000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Left</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 1);
        let cell = &tables[0].1.rows[0].cells[1];
        let cell_x0 = cell.rect.x0;
        let cell_x1 = cell.rect.x1;
        let nested: Vec<_> = cell
            .blocks
            .iter()
            .filter_map(|b| match b {
                BlockBox::Table(t) => Some(t.as_ref()),
                BlockBox::Paragraph(_) | BlockBox::SubDocument(_) => None,
            })
            .collect();
        assert_eq!(nested.len(), 4);
        assert!((nested[0].rect.x0 - (cell_x0 + 50.0)).abs() < 0.2);
        assert!((nested[1].rect.x0 - (cell_x0 + ((cell_x1 - cell_x0) - 100.0) * 0.5)).abs() < 0.2);
        assert!((nested[2].rect.x1 - cell_x1).abs() < 0.2);
        assert!((nested[3].rect.x0 - cell_x0).abs() < 0.2);
    }

    #[test]
    fn autofit_deduces_and_distributes_spanned_tc_w_columns() {
        // 1) 1-unknown deduction matching 5-column form where cols 1 & 2 never appear unspanned.
        let body_deduce = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="10689" w:type="dxa"/>
                    <w:tblLayout w:type="autofit"/>
                </w:tblPr>
                <w:tblGrid>
                    <w:gridCol w:w="1446"/>
                    <w:gridCol w:w="2210"/>
                    <w:gridCol w:w="1644"/>
                    <w:gridCol w:w="2129"/>
                    <w:gridCol w:w="3260"/>
                </w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1446" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Col0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="3854" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Span12</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="2129" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Col3</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="3260" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Col4</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="3656" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Long header text spanning col0 and col1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="3773" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Header23</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="3260" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>S</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout_deduce = layout_wml(body_deduce, "", "");
        let tables_deduce = collect_tables(&layout_deduce);
        assert_eq!(tables_deduce.len(), 1);
        let row0 = &tables_deduce[0].1.rows[0];
        let expected_row0 = [72.3, 192.7, 106.45, 163.0];
        for (i, (cell, exp)) in row0.cells.iter().zip(expected_row0).enumerate() {
            let w = cell.rect.width();
            assert!(
                (w - exp).abs() < 0.5,
                "row0 cell[{i}] width expected {exp}, got {w}"
            );
        }
        let span01_w = tables_deduce[0].1.rows[1].cells[0].rect.width();
        assert!(
            (span01_w - 182.8).abs() < 0.5,
            "row1 spanned cell [0..2] expected 182.8pt, got {span01_w}"
        );

        // 2) Multi-unknown spanned distribution: gridCol 3:1 ratio + equal split fallback when gridCols absent,
        //    plus edges (tcW < known_sum, w:type="auto").
        let body_multi = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="5000" w:type="dxa"/>
                    <w:tblLayout w:type="autofit"/>
                </w:tblPr>
                <w:tblGrid>
                    <w:gridCol w:w="1000"/>
                    <w:gridCol w:w="3000"/>
                    <w:gridCol w:w="1000"/>
                </w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Span12</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:p/>
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="5000" w:type="dxa"/>
                    <w:tblLayout w:type="autofit"/>
                </w:tblPr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>X</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A2</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="0" w:type="auto"/></w:tcPr><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout_multi = layout_wml(body_multi, "", "");
        let tables_multi = collect_tables(&layout_multi);
        assert_eq!(tables_multi.len(), 2);
        let row1_grid = &tables_multi[0].1.rows[1];
        assert!((row1_grid.cells[0].rect.width() - 50.0).abs() < 0.5);
        assert!((row1_grid.cells[1].rect.width() - 150.0).abs() < 0.5);
        assert!((row1_grid.cells[2].rect.width() - 50.0).abs() < 0.5);
        let row1_nogrid = &tables_multi[1].1.rows[1];
        assert!((row1_nogrid.cells[0].rect.width() - 50.0).abs() < 0.5);
        assert!((row1_nogrid.cells[1].rect.width() - 100.0).abs() < 0.5);
        assert!((row1_nogrid.cells[2].rect.width() - 100.0).abs() < 0.5);
    }

    #[test]
    fn floating_table_preserves_space_after_and_bordered_rows_include_horiz_border_pad() {
        // 1) Text-anchored floating table advances past preceding paragraph's space_after (10pt).
        let text_float_doc = |after_twips: u32| -> String {
            format!(
                r#"<w:p><w:pPr><w:spacing w:after="{after_twips}"/></w:pPr><w:r><w:t>Lead</w:t></w:r></w:p>
                <w:tbl>
                    <w:tblPr>
                        <w:tblpPr w:vertAnchor="text" w:horzAnchor="margin" w:tblpY="100"/>
                        <w:tblW w:w="2000" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:pPr><w:spacing w:before="0" w:after="0"/></w:pPr><w:r><w:t>Follow</w:t></w:r></w:p>"#
            )
        };
        let l0 = layout_wml(&text_float_doc(0), "", "");
        let l200 = layout_wml(&text_float_doc(200), "", "");
        let t0 = collect_tables(&l0)[0].1.rect.y0;
        let t200 = collect_tables(&l200)[0].1.rect.y0;
        assert!(
            (t200 - t0 - 10.0).abs() < 0.25,
            "text-anchored floating table must shift by 10pt spaceAfter: t0={t0}, t200={t200}"
        );
        let BlockBox::Paragraph(f0) = l0.pages[0].columns[0].blocks.last().expect("follow0") else {
            panic!("expected trailing paragraph");
        };
        let BlockBox::Paragraph(f200) = l200.pages[0].columns[0].blocks.last().expect("follow200") else {
            panic!("expected trailing paragraph");
        };
        assert!(
            (f200.rect.y0 - f0.rect.y0 - 10.0).abs() < 0.25,
            "paragraph following text-anchored float must preserve 10pt spaceAfter delta: f0={}, f200={}",
            f0.rect.y0,
            f200.rect.y0
        );

        // 2) Narrow page-anchored floating table (side_room >= 36pt) leaves preceding spaceAfter intact for following paragraph.
        let page_float_doc = |after_twips: u32| -> String {
            format!(
                r#"<w:p><w:pPr><w:spacing w:after="{after_twips}"/></w:pPr><w:r><w:t>Lead</w:t></w:r></w:p>
                <w:tbl>
                    <w:tblPr>
                        <w:tblpPr w:vertAnchor="page" w:horzAnchor="page" w:tblpX="5000" w:tblpY="1000"/>
                        <w:tblW w:w="1200" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="1200"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Side</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:pPr><w:spacing w:before="0" w:after="0"/></w:pPr><w:r><w:t>Follow</w:t></w:r></w:p>"#
            )
        };
        let p0 = layout_wml(&page_float_doc(0), "", "");
        let p200 = layout_wml(&page_float_doc(200), "", "");
        let BlockBox::Paragraph(pf0) = p0.pages[0].columns[0].blocks.last().expect("pf0") else {
            panic!("expected trailing paragraph");
        };
        let BlockBox::Paragraph(pf200) = p200.pages[0].columns[0].blocks.last().expect("pf200") else {
            panic!("expected trailing paragraph");
        };
        assert!(
            (pf200.rect.y0 - pf0.rect.y0 - 10.0).abs() < 0.25,
            "narrow page-anchored float must preserve preceding 10pt spaceAfter for following para: pf0={}, pf200={}",
            pf0.rect.y0,
            pf200.rect.y0
        );

        // 3) Auto-height bordered rows include collapsed 0.5*top + 0.5*bottom border width (0.5pt for sz="4").
        let border_doc = |with_borders: bool| -> String {
            let bdr = if with_borders {
                r#"<w:tblBorders><w:top w:val="single" w:sz="4"/><w:bottom w:val="single" w:sz="4"/><w:insideH w:val="single" w:sz="4"/></w:tblBorders>"#
            } else {
                ""
            };
            format!(
                r#"<w:tbl>
                    <w:tblPr><w:tblW w:w="2000" w:type="dxa"/>{bdr}</w:tblPr>
                    <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                    <w:tr><w:tc><w:p/></w:tc></w:tr>
                    <w:tr><w:tc><w:p/></w:tc></w:tr>
                </w:tbl>"#
            )
        };
        let nb = collect_tables(&layout_wml(&border_doc(false), "", ""))[0]
            .1
            .rect
            .height();
        let wb = collect_tables(&layout_wml(&border_doc(true), "", ""))[0]
            .1
            .rect
            .height();
        assert!(
            ((wb - nb) - 1.0).abs() < 0.05,
            "two 0.5pt-bordered auto rows must add 1.0pt over borderless ({nb} vs {wb})"
        );
    }

    #[test]
    fn cell_paragraphs_honor_leading_space_before_and_trailing_space_after() {
        // 1) Single-paragraph cell: before=120 (6pt) + after=120 (6pt) adds 12pt to row height
        //    and shifts paragraph line 6pt down.
        let single_doc = |before_twips: u32, after_twips: u32| -> String {
            format!(
                r#"<w:tbl>
                    <w:tblPr><w:tblW w:w="3000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid>
                    <w:tr><w:tc><w:p>
                        <w:pPr><w:spacing w:before="{before_twips}" w:after="{after_twips}"/></w:pPr>
                        <w:r><w:t>Cell</w:t></w:r>
                    </w:p></w:tc></w:tr>
                </w:tbl>"#
            )
        };
        let t0 = collect_tables(&layout_wml(&single_doc(0, 0), "", ""))[0]
            .1
            .clone();
        let t12 = collect_tables(&layout_wml(&single_doc(120, 120), "", ""))[0]
            .1
            .clone();
        let h0 = t0.rect.height();
        let h12 = t12.rect.height();
        assert!(
            ((h12 - h0) - 12.0).abs() < 0.25,
            "before=6pt + after=6pt must add 12pt to single-para cell row height: h0={h0}, h12={h12}"
        );
        let BlockBox::Paragraph(p0) = &t0.rows[0].cells[0].blocks[0] else {
            panic!("expected p0");
        };
        let BlockBox::Paragraph(p12) = &t12.rows[0].cells[0].blocks[0] else {
            panic!("expected p12");
        };
        assert!(
            ((p12.rect.y0 - p0.rect.y0) - 6.0).abs() < 0.25,
            "before=120 must shift first paragraph line 6pt down inside cell: p0={}, p12={}",
            p0.rect.y0,
            p12.rect.y0
        );

        // 2) Multi-paragraph cell: P1(before=100=5pt, after=120=6pt), P2(before=80=4pt, after=140=7pt)
        //    total spacing = 5 + max(6, 4) + 7 = 18pt.
        let multi_doc = |with_spacing: bool| -> String {
            let (p1s, p2s) = if with_spacing {
                (r#"w:before="100" w:after="120""#, r#"w:before="80" w:after="140""#)
            } else {
                (r#"w:before="0" w:after="0""#, r#"w:before="0" w:after="0""#)
            };
            format!(
                r#"<w:tbl>
                    <w:tblPr><w:tblW w:w="3000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="3000"/></w:tblGrid>
                    <w:tr><w:tc>
                        <w:p><w:pPr><w:spacing {p1s}/></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
                        <w:p><w:pPr><w:spacing {p2s}/></w:pPr><w:r><w:t>P2</w:t></w:r></w:p>
                    </w:tc></w:tr>
                </w:tbl>"#
            )
        };
        let mh0 = collect_tables(&layout_wml(&multi_doc(false), "", ""))[0]
            .1
            .rect
            .height();
        let mh18 = collect_tables(&layout_wml(&multi_doc(true), "", ""))[0]
            .1
            .rect
            .height();
        assert!(
            ((mh18 - mh0) - 18.0).abs() < 0.25,
            "multi-para cell must collapse P1.after/P2.before and keep P1.before+P2.after (18pt): {mh0} vs {mh18}"
        );

        // 3) Nested table followed by trailing paragraph honors both before and after spacing.
        let nested_doc = |before_twips: u32, after_twips: u32| -> String {
            format!(
                r#"<w:tbl>
                    <w:tblPr><w:tblW w:w="4000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>
                    <w:tr><w:tc>
                        <w:tbl>
                            <w:tblPr><w:tblW w:w="2000" w:type="dxa"/></w:tblPr>
                            <w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid>
                            <w:tr><w:tc><w:p><w:pPr><w:spacing w:before="0" w:after="0"/></w:pPr><w:r><w:t>N</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                        <w:p><w:pPr><w:spacing w:before="{before_twips}" w:after="{after_twips}"/></w:pPr><w:r><w:t>Tail</w:t></w:r></w:p>
                    </w:tc></w:tr>
                </w:tbl>"#
            )
        };
        let nt0 = collect_tables(&layout_wml(&nested_doc(0, 0), "", ""))[0]
            .1
            .rect
            .height();
        let nt16 = collect_tables(&layout_wml(&nested_doc(160, 160), "", ""))[0]
            .1
            .rect
            .height();
        assert!(
            ((nt16 - nt0) - 16.0).abs() < 0.25,
            "paragraph after nested table must honor before+after spacing (16pt): {nt0} vs {nt16}"
        );
    }

    #[test]
    fn inline_table_clears_blocking_wrap_obstacle_while_narrow_table_wraps_beside() {
        let wp_ns = rocx_store::WP_NS;
        let a_ns = rocx_store::DRAWINGML_NS;
        let anchor_xml = |wrap_tag: &str, cx_emu: i64, cy_emu: i64| -> String {
            format!(
                r#"<w:p><w:r><w:drawing>
                    <wp:anchor xmlns:wp="{wp_ns}" allowOverlap="1" behindDoc="0" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="{cx_emu}" cy="{cy_emu}"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        {wrap_tag}
                        <wp:docPr id="1" name="Rect"/>
                        <a:graphic xmlns:a="{a_ns}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/2006/picture"/></a:graphic>
                    </wp:anchor>
                </w:drawing></w:r></w:p>"#
            )
        };

        // 1) Wide obstacle (cx=400pt = 5_080_000 EMU, cy=60pt = 762_000 EMU) with wrapTopAndBottom:
        //    full-width inline table (9000 dxa = 450pt) does not fit beside it and must advance below y1.
        let blocking_body = format!(
            r#"{}
            <w:tbl>
                <w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>FullWidthTable</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#,
            anchor_xml(r#"<wp:wrapTopAndBottom distT="0" distB="0"/>"#, 5_080_000, 762_000)
        );
        let blk_layout = layout_wml(&blocking_body, "", "");
        let obs_bottom = blk_layout.pages[0].floating_anchors[0].rect.y1;
        let tbl_top = collect_tables(&blk_layout)[0].1.rect.y0;
        assert!(
            tbl_top >= obs_bottom - 0.5,
            "inline table ({tbl_top}) must clear blocking wrap obstacle bottom ({obs_bottom})"
        );

        // 2) Narrow inline table (2400 dxa = 120pt) beside left-aligned wrapSquare (cx=200pt = 2_540_000 EMU):
        //    fits in the remaining ~250pt right segment and stays on the same line band rather than dropping below.
        let side_body = format!(
            r#"{}
            <w:tbl>
                <w:tblPr><w:tblW w:w="2400" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>SideTable</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#,
            anchor_xml(
                r#"<wp:wrapSquare wrapText="bothSides" distT="0" distB="0" distL="0" distR="0"/>"#,
                2_540_000,
                762_000
            )
        );
        let side_layout = layout_wml(&side_body, "", "");
        let side_obs = &side_layout.pages[0].floating_anchors[0].rect;
        let side_tbl = &collect_tables(&side_layout)[0].1.rect;
        assert!(
            side_tbl.y0 < side_obs.y1 - 10.0 && side_tbl.x0 >= side_obs.x1 - 0.5,
            "narrow table ({side_tbl:?}) must wrap beside obstacle ({side_obs:?})"
        );
    }

    #[test]
    fn splittable_table_with_footer_wrap_obstacle_and_full_page_obstacle_do_not_spin_blank_pages() {
        use rocx_store::{CONTENT_TYPE_FOOTER, REL_TYPE_FOOTER};

        use crate::tests::{ExtraTestPart, build_test_pkg_extra};

        let wp_ns = rocx_store::WP_NS;
        let a_ns = rocx_store::DRAWINGML_NS;
        let anchor_block = |wrap_tag: &str, cx_emu: i64, cy_emu: i64| -> String {
            format!(
                r#"<w:drawing>
                    <wp:anchor xmlns:wp="{wp_ns}" allowOverlap="1" behindDoc="1" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="{cx_emu}" cy="{cy_emu}"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        {wrap_tag}
                        <wp:docPr id="1" name="Obs"/>
                        <a:graphic xmlns:a="{a_ns}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"/></a:graphic>
                    </wp:anchor>
                </w:drawing>"#
            )
        };

        let footer_xml = format!(
            r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r>{}</w:r><w:r><w:t>Footer</w:t></w:r></w:p></w:ftr>"#,
            anchor_block(
                r#"<wp:wrapTight wrapText="bothSides" distT="0" distB="0" distL="0" distR="0"><wp:wrapPolygon edited="0"><wp:start x="0" y="0"/><wp:lineTo x="0" y="21600"/><wp:lineTo x="21600" y="21600"/><wp:lineTo x="21600" y="0"/><wp:lineTo x="0" y="0"/></wp:wrapPolygon></wp:wrapTight>"#,
                5_080_000,
                762_000,
            )
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let footer_part = ExtraTestPart {
            part_path: "word/footer1.xml",
            content_type: CONTENT_TYPE_FOOTER,
            rel_id: "rIdF1",
            rel_type: REL_TYPE_FOOTER,
            target: "footer1.xml",
            xml: &footer_xml,
        };

        // 1) Splittable 60-paragraph row taller than a page with a footer wrapTight anchor below col_bottom:
        //    must paginate compactly (<= 4 pages) instead of pushing continuation slices past col_bottom.
        let mut cell_paras = String::new();
        for i in 1..=60 {
            cell_paras.push_str(&format!(
                "<w:p><w:r><w:t>Policy Clause {i} with enough text to occupy its own line in the cell.</w:t></w:r></w:p>"
            ));
        }
        let split_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:tbl>
                    <w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>
                    <w:tr><w:tc>{cell_paras}</w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:footerReference w:type="default" r:id="rIdF1"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:footer="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let split_pkg = build_test_pkg_extra(
            &split_doc,
            &styles,
            &settings,
            None,
            None,
            std::slice::from_ref(&footer_part),
        );
        let split_layout = layout_document_full(
            &split_pkg,
            &bundled_measurer(),
            None,
            &LayoutOptions::default(),
        )
        .expect("split layout");
        assert!(
            split_layout.pages.len() <= 4,
            "splittable table with footer obstacle should stay compact (<= 4 pages), got {}",
            split_layout.pages.len()
        );
        for (p_idx, tbl) in collect_tables(&split_layout) {
            let page = &split_layout.pages[p_idx];
            let col_bottom = page.content_rect.y1;
            assert!(
                tbl.rect.y0 < col_bottom,
                "table fragment on page {p_idx} started off-page at y0={} (col_bottom={col_bottom})",
                tbl.rect.y0
            );
        }

        // 2) Full-page blocking wrapTopAndBottom obstacle on a fresh page followed by an inline table:
        //    must stay inside col_bottom on page 0 and not spin blank pages.
        let full_obs_body = format!(
            r#"<w:p><w:r>{}</w:r></w:p>
            <w:tbl>
                <w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>InBounds</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#,
            anchor_block(
                r#"<wp:wrapTopAndBottom distT="0" distB="0"/>"#,
                5_080_000,
                9_000_000
            )
        );
        let full_obs_layout = layout_wml(&full_obs_body, "", "");
        assert_eq!(full_obs_layout.pages.len(), 2);
        let full_tbl = collect_tables(&full_obs_layout)[0];
        let col_bottom_tbl = full_obs_layout.pages[full_tbl.0].content_rect.y1;
        assert_eq!(full_tbl.0, 1);
        assert!(
            full_tbl.1.rect.y0 < col_bottom_tbl,
            "table ({}) must land in-bounds on page 2 (col_bottom={col_bottom_tbl})",
            full_tbl.1.rect.y0
        );

        // 3) Unsplittable (cantSplit) row near bottom of page 1 with a footer wrapTight obstacle:
        //    moves cleanly to page 2 top margin (2 pages total).
        let mut spacer_paras = String::new();
        for i in 1..=43 {
            spacer_paras.push_str(&format!("<w:p><w:r><w:t>Spacer {i}</w:t></w:r></w:p>"));
        }
        let cant_split_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                {spacer_paras}
                <w:tbl>
                    <w:tblPr><w:tblW w:w="9000" w:type="dxa"/></w:tblPr>
                    <w:tblGrid><w:gridCol w:w="9000"/></w:tblGrid>
                    <w:tr><w:trPr><w:cantSplit/><w:trHeight w:val="2880" w:hRule="atLeast"/></w:trPr><w:tc><w:p><w:r><w:t>KeepTogetherRow</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:footerReference w:type="default" r:id="rIdF1"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:footer="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let cant_pkg = build_test_pkg_extra(
            &cant_split_doc,
            &styles,
            &settings,
            None,
            None,
            std::slice::from_ref(&footer_part),
        );
        let cant_layout = layout_document_full(
            &cant_pkg,
            &bundled_measurer(),
            None,
            &LayoutOptions::default(),
        )
        .expect("cantSplit layout");
        assert_eq!(
            cant_layout.pages.len(),
            2,
            "cantSplit row near bottom should move cleanly to page 2"
        );
        let cant_tables = collect_tables(&cant_layout);
        assert_eq!(cant_tables.len(), 1);
        assert_eq!(cant_tables[0].0, 1);
        assert!(cant_tables[0].1.rect.y0 < 100.0);
    }

    #[test]
    fn compat_table_rules_borders_spacing_autofit_and_obstacles() {
        // 1) useSingleBorderforContiguousCells: trailing cell's border (or none) overrides leading cell.
        let border_body = r#"
            <w:tbl>
                <w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="3000" w:type="dxa"/><w:tcBorders><w:right w:val="single" w:sz="48" w:color="FF0000"/></w:tcBorders></w:tcPr>
                        <w:p><w:r><w:t>Left</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr><w:tcW w:w="3000" w:type="dxa"/><w:tcBorders><w:left w:val="single" w:sz="4" w:color="0000FF"/></w:tcBorders></w:tcPr>
                        <w:p><w:r><w:t>Right</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>
        "#;
        let l_bdr_def = layout_wml(border_body, "", "");
        let t_bdr_def = collect_tables(&l_bdr_def)[0].1;
        let mid_def = t_bdr_def.borders.first().expect("def middle border");
        assert_eq!(mid_def.color, crate::RgbColor::new(0xFF, 0x00, 0x00));

        let l_bdr_single = layout_wml(
            border_body,
            "",
            "<w:compat><w:useSingleBorderforContiguousCells/></w:compat>",
        );
        let t_bdr_single = collect_tables(&l_bdr_single)[0].1;
        let mid_single = t_bdr_single.borders.first().expect("single middle border");
        assert_eq!(mid_single.color, crate::RgbColor::new(0x00, 0x00, 0xFF));

        // 2) allowSpaceOfSameStyleInTable: keeps spaceBefore/spaceAfter between same-style contextualSpacing cell paragraphs.
        let ctx_styles = r#"
            <w:style w:type="paragraph" w:styleId="CtxCell">
                <w:pPr><w:spacing w:before="200" w:after="200"/><w:contextualSpacing/></w:pPr>
            </w:style>
        "#;
        let ctx_body = r#"
            <w:tbl>
                <w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="6000"/></w:tblGrid>
                <w:tr><w:tc>
                    <w:p><w:pPr><w:pStyle w:val="CtxCell"/></w:pPr><w:r><w:t>P1</w:t></w:r></w:p>
                    <w:p><w:pPr><w:pStyle w:val="CtxCell"/></w:pPr><w:r><w:t>P2</w:t></w:r></w:p>
                </w:tc></w:tr>
            </w:tbl>
        "#;
        let l_ctx_def = layout_wml(ctx_body, ctx_styles, "");
        let l_ctx_allow = layout_wml(
            ctx_body,
            ctx_styles,
            "<w:compat><w:allowSpaceOfSameStyleInTable/></w:compat>",
        );
        let t_ctx_def = collect_tables(&l_ctx_def)[0].1;
        let t_ctx_allow = collect_tables(&l_ctx_allow)[0].1;
        assert!(t_ctx_allow.rect.height() > t_ctx_def.rect.height() + 5.0);

        // 3) autofitToFirstFixedWidthCell vs doNotAutofitConstrainedTables:
        let autofit_body = r#"
            <w:tbl>
                <w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="1440"/><w:gridCol w:w="1440"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="1440" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="1440" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Wider second row</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:tcW w:w="4000" w:type="dxa"/></w:tcPr><w:p><w:r><w:t>Wider second col</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
        "#;
        let l_af_first = layout_wml(
            autofit_body,
            "",
            "<w:compat><w:autofitToFirstFixedWidthCell/></w:compat>",
        );
        let t_af_first = collect_tables(&l_af_first)[0].1;
        assert!((t_af_first.rect.width() - 300.0).abs() < 1.0);

        let l_no_af = layout_wml(
            autofit_body,
            "",
            "<w:compat><w:doNotAutofitConstrainedTables/></w:compat>",
        );
        let t_no_af = collect_tables(&l_no_af)[0].1;
        assert!(t_no_af.rect.width() >= 399.0);

        // 4) doNotAutofitConstrainedTables + layoutRawTableWidth + layoutTableRowsApart with wrapSquare obstacle.
        let wp_ns = rocx_store::WP_NS;
        let a_ns = rocx_store::DRAWINGML_NS;
        let wrap_obs = format!(
            r#"<w:p>
                <w:pPr><w:spacing w:after="720"/></w:pPr>
                <w:r><w:drawing>
                    <wp:anchor xmlns:wp="{wp_ns}" allowOverlap="1" behindDoc="0" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>457200</wp:posOffset></wp:positionV>
                        <wp:extent cx="1828800" cy="914400"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        <wp:wrapSquare wrapText="bothSides" distT="0" distB="0" distL="0" distR="0"/>
                        <wp:docPr id="1" name="Obs"/>
                        <a:graphic xmlns:a="{a_ns}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"/></a:graphic>
                    </wp:anchor>
                </w:drawing></w:r>
                <w:r><w:t>Lead para</w:t></w:r>
            </w:p>
            <w:tbl>
                <w:tblPr><w:tblW w:w="3600" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3600"/></w:tblGrid>
                <w:tr><w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>Row 0</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:trPr><w:trHeight w:val="600" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>Row 1</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#
        );
        let l_raw = layout_wml(&wrap_obs, "", "<w:compat><w:layoutRawTableWidth/></w:compat>");
        let l_def_obs = layout_wml(&wrap_obs, "", "");
        let t_raw = collect_tables(&l_raw)[0].1;
        let t_def_obs = collect_tables(&l_def_obs)[0].1;
        assert!(t_raw.rect.y0 < t_def_obs.rect.y0 - 10.0);

        let l_no_squeeze = layout_wml(
            &wrap_obs,
            "",
            "<w:compat><w:doNotAutofitConstrainedTables/><w:layoutRawTableWidth/></w:compat>",
        );
        let t_no_squeeze = collect_tables(&l_no_squeeze)[0].1;
        // doNotAutofitConstrainedTables refuses to squeeze beside obstacle and clears below it.
        assert!((t_no_squeeze.rect.x0 - 72.0).abs() < 1.0);
        assert!(t_no_squeeze.rect.y0 >= 180.0);

        // layoutTableRowsApart: row 0 fits above a mid-column obstacle while row 1 clears below it as a separate fragment.
        let apart_obs = format!(
            r#"<w:p>
                <w:r><w:drawing>
                    <wp:anchor xmlns:wp="{wp_ns}" allowOverlap="1" behindDoc="0" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>508000</wp:posOffset></wp:positionV>
                        <wp:extent cx="5000000" cy="600000"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        <wp:wrapSquare wrapText="bothSides" distT="0" distB="0" distL="0" distR="0"/>
                        <wp:docPr id="2" name="MidObs"/>
                        <a:graphic xmlns:a="{a_ns}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"/></a:graphic>
                    </wp:anchor>
                </w:drawing></w:r>
                <w:r><w:t>Lead</w:t></w:r>
            </w:p>
            <w:tbl>
                <w:tblPr><w:tblW w:w="3600" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="3600"/></w:tblGrid>
                <w:tr><w:trPr><w:trHeight w:val="400" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>Row 0 above</w:t></w:r></w:p></w:tc></w:tr>
                <w:tr><w:trPr><w:trHeight w:val="400" w:hRule="exact"/></w:trPr><w:tc><w:p><w:r><w:t>Row 1 below</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#
        );
        let l_apart = layout_wml(&apart_obs, "", "<w:compat><w:layoutTableRowsApart/></w:compat>");
        let apart_tbls = collect_tables(&l_apart);
        assert_eq!(apart_tbls.len(), 2, "layoutTableRowsApart splits rows around mid-table obstacle on same page");
        assert_eq!(apart_tbls[0].0, 0);
        assert_eq!(apart_tbls[1].0, 0);
        assert!(apart_tbls[1].1.rect.y0 > apart_tbls[0].1.rect.y1 + 20.0);
    }

    #[test]
    fn bidi_visual_grid_span_hit_test_selection_and_border_margin_swapping() {
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:bidiVisual/>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:gridSpan w:val="2"/>
                            <w:tcBorders>
                                <w:left w:val="single" w:sz="16" w:color="FF0000"/>
                            </w:tcBorders>
                            <w:tcMar>
                                <w:left w:w="400" w:type="dxa"/>
                                <w:right w:w="40" w:type="dxa"/>
                            </w:tcMar>
                        </w:tcPr>
                        <w:p><w:r><w:t>SpanRight</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:end w:val="single" w:sz="12" w:color="0000FF"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>LeftCol</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let t = collect_tables(&layout)[0].1;
        let c0 = &t.rows[0].cells[0];
        let c1 = &t.rows[0].cells[1];
        assert_eq!(c0.grid_span, 2);
        assert!(c0.rect.x0 > c1.rect.x0 && (c0.rect.x0 - c1.rect.x1).abs() < 0.2);

        // `left` (leading edge) is drawn at visual RIGHT of cell 0 (`c0.rect.x1`);
        // `end` (trailing edge) is drawn at visual LEFT of cell 1 (`c1.rect.x0`).
        let red_b = t
            .borders
            .iter()
            .find(|b| b.color == crate::theme::RgbColor::new(0xFF, 0x00, 0x00))
            .expect("red leading border");
        assert!((((red_b.rect.x0 + red_b.rect.x1) * 0.5) - c0.rect.x1).abs() < 0.5);
        let blue_b = t
            .borders
            .iter()
            .find(|b| b.color == crate::theme::RgbColor::new(0x00, 0x00, 0xFF))
            .expect("blue trailing border");
        assert!((((blue_b.rect.x0 + blue_b.rect.x1) * 0.5) - c1.rect.x0).abs() < 0.5);

        // In bidiVisual, `tcMar/left` (20pt) pads the visual RIGHT edge and `tcMar/right` (2pt) pads visual LEFT.
        let BlockBox::Paragraph(p0) = &c0.blocks[0] else {
            panic!("expected p0");
        };
        assert!((p0.content_rect.x0 - (c0.rect.x0 + 2.0)).abs() < 0.5);
        assert!((p0.content_rect.x1 - (c0.rect.x1 - 20.0)).abs() < 0.5);

        // Hit-testing lands inside the logical cell matching visual coordinates, and selection order stays logical.
        let hit_right = crate::query::hit_test(
            &layout,
            0,
            kurbo::Point::new(c0.rect.x0 + 10.0, c0.rect.y0 + 6.0),
            crate::query::HitTestScope::Body,
        )
        .expect("hit span cell");
        assert_eq!(hit_right.position.paragraph_id, p0.paragraph_id);

        let BlockBox::Paragraph(p1) = &c1.blocks[0] else {
            panic!("expected p1");
        };
        let hit_left = crate::query::hit_test(
            &layout,
            0,
            kurbo::Point::new(c1.rect.x0 + 10.0, c1.rect.y0 + 6.0),
            crate::query::HitTestScope::Body,
        )
        .expect("hit left cell");
        assert_eq!(hit_left.position.paragraph_id, p1.paragraph_id);

        let sel = crate::query::selection_rects(
            &layout,
            &crate::query::CaretPosition {
                part_id: p0.part_id.clone(),
                paragraph_id: p0.paragraph_id,
                utf16_offset: 0,
            },
            &crate::query::CaretPosition {
                part_id: p1.part_id.clone(),
                paragraph_id: p1.paragraph_id,
                utf16_offset: 4,
            },
        );
        assert!(sel.len() >= 2);
    }

    #[test]
    fn diagonal_cell_borders_resolve_across_direct_conditional_and_vmerge() {
        let styles = r#"
            <w:style w:type="table" w:styleId="DiagTbl">
                <w:name w:val="DiagTbl"/>
                <w:tblStylePr w:type="firstRow">
                    <w:tcPr>
                        <w:tcBorders>
                            <w:tl2br w:val="dashed" w:sz="8" w:color="112233"/>
                            <w:tr2bl w:val="dotted" w:sz="6" w:color="445566"/>
                        </w:tcBorders>
                    </w:tcPr>
                </w:tblStylePr>
            </w:style>"#;
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblStyle w:val="DiagTbl"/>
                    <w:tblLook w:val="0020" w:firstRow="1"/>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:tr2bl w:val="nil"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>Cond</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:vMerge w:val="restart"/>
                            <w:tcBorders>
                                <w:tl2br w:val="double" w:sz="12" w:color="AA0000"/>
                                <w:tr2bl w:val="single" w:sz="8" w:color="00AA00"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>MergedDiag</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>Row1</w:t></w:r></w:p></w:tc>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, styles, "");
        let t = collect_tables(&layout)[0].1;
        let c00_rect = t.rows[0].cells[0].rect;
        let c01_rect = t.rows[0].cells[1].rect;

        // Cell (0,0) gets conditional tl2br (dashed), while tr2bl was suppressed by `nil`.
        let c00_tl2br = t
            .borders
            .iter()
            .find(|b| {
                b.edge == crate::model::BorderEdgeKind::TableCellTl2Br
                    && (b.rect.x0 - c00_rect.x0).abs() < 0.2
            })
            .expect("conditional tl2br");
        assert_eq!(c00_tl2br.style_val.as_ref(), "dashed");
        assert!(!t.borders.iter().any(|b| {
            b.edge == crate::model::BorderEdgeKind::TableCellTr2Bl
                && (b.rect.x0 - c00_rect.x0).abs() < 0.2
        }));

        // Merged cell (0,1) emits both tl2br and tr2bl spanning full merged cell rect.
        let c01_tl2br = t
            .borders
            .iter()
            .find(|b| {
                b.edge == crate::model::BorderEdgeKind::TableCellTl2Br
                    && (b.rect.x0 - c01_rect.x0).abs() < 0.2
            })
            .expect("merged tl2br");
        assert_eq!(c01_tl2br.style_val.as_ref(), "double");
        assert!((c01_tl2br.rect.height() - c01_rect.height()).abs() < 0.2);
        assert!(t.borders.iter().any(|b| {
            b.edge == crate::model::BorderEdgeKind::TableCellTr2Bl
                && (b.rect.x0 - c01_rect.x0).abs() < 0.2
                && b.style_val.as_ref() == "single"
        }));
    }

    #[test]
    fn tbl_cell_spacing_separates_cell_boxes_borders_and_row_override() {
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblCellSpacing w:w="80" w:type="dxa"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="8" w:color="111111"/>
                        <w:left w:val="single" w:sz="8" w:color="111111"/>
                        <w:bottom w:val="single" w:sz="8" w:color="111111"/>
                        <w:right w:val="single" w:sz="8" w:color="111111"/>
                        <w:insideH w:val="single" w:sz="4" w:color="888888"/>
                        <w:insideV w:val="single" w:sz="4" w:color="888888"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:shd w:val="clear" w:fill="EEEEEE"/></w:tcPr><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>C</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>D</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:tblCellSpacing w:w="0" w:type="nil"/></w:trPr>
                    <w:tc><w:p><w:r><w:t>E</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>F</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let t = collect_tables(&layout)[0].1;
        // 80 dxa = 4pt per side => 4pt outer inset, 8pt gap between adjacent cells.
        let r0c0 = t.rows[0].cells[0].rect;
        let r0c1 = t.rows[0].cells[1].rect;
        let r1c0 = t.rows[1].cells[0].rect;
        assert!((r0c0.x0 - (t.rect.x0 + 4.0)).abs() < 0.2);
        assert!((r0c1.x0 - r0c0.x1 - 8.0).abs() < 0.2);
        assert!((r1c0.y0 - r0c0.y1 - 8.0).abs() < 0.2);

        // Shading matches inset separated cell rect.
        assert!((t.shadings[0].rect.x0 - r0c0.x0).abs() < 0.2);
        assert!((t.shadings[0].rect.width() - r0c0.width()).abs() < 0.2);

        // Outer table perimeter border sits on t.rect.
        assert!(t.borders.iter().any(|b| {
            b.color == crate::theme::RgbColor::new(0x11, 0x11, 0x11)
                && (b.rect.x0 - t.rect.x0).abs() < 0.5
                && (b.rect.x1 - t.rect.x1).abs() < 0.5
        }));

        // Row 2 overrides tblCellSpacing to nil (0pt).
        let r2c0 = t.rows[2].cells[0].rect;
        let r2c1 = t.rows[2].cells[1].rect;
        assert!((r2c0.x0 - t.rect.x0).abs() < 0.2);
        assert!((r2c1.x0 - r2c0.x1).abs() < 0.2);
    }

    #[test]
    fn tc_fit_text_scales_long_content_into_narrow_cell_width() {
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="2400" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="1200"/><w:gridCol w:w="1200"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tcPr>
                            <w:tcFitText/>
                            <w:tcMar><w:left w:w="100" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tcMar>
                        </w:tcPr>
                        <w:p><w:r><w:t>SupercalifragilisticexpialidociousLongLabel</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:tcFitText w:val="0"/>
                            <w:tcMar><w:left w:w="100" w:type="dxa"/><w:right w:w="100" w:type="dxa"/></w:tcMar>
                        </w:tcPr>
                        <w:p><w:r><w:t>SupercalifragilisticexpialidociousLongLabel</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let t = collect_tables(&layout)[0].1;
        let BlockBox::Paragraph(p_fit) = &t.rows[0].cells[0].blocks[0] else {
            panic!("p_fit");
        };
        let BlockBox::Paragraph(p_wrap) = &t.rows[0].cells[1].blocks[0] else {
            panic!("p_wrap");
        };
        // Cell width = 60pt, left+right margins = 10pt => inner_w = 50pt.
        assert_eq!(p_fit.lines.len(), 1, "tcFitText keeps text on a single line");
        assert!(p_fit.lines[0].rect.width() <= 50.2);
        let run_w: f64 = p_fit.lines[0].runs.iter().map(|r| r.width_pt).sum();
        assert!(run_w <= 50.2, "fitted run width {run_w} must fit in 50pt inner_w");
        assert!(p_wrap.lines.len() > 1, "tcFitText w:val=0 wraps normally");
    }

    #[test]
    fn hide_mark_collapses_empty_end_of_cell_mark_height() {
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="4000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblCellMar><w:top w:w="0" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/></w:tblCellMar>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="2000"/><w:gridCol w:w="2000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:hideMark/></w:tcPr><w:p><w:pPr><w:rPr><w:sz w:val="48"/></w:rPr></w:pPr></w:p></w:tc>
                    <w:tc><w:tcPr><w:hideMark/></w:tcPr><w:p><w:pPr><w:rPr><w:sz w:val="48"/></w:rPr></w:pPr></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:hideMark/></w:tcPr><w:p><w:pPr><w:rPr><w:sz w:val="48"/></w:rPr></w:pPr></w:p></w:tc>
                    <w:tc><w:p><w:r><w:rPr><w:sz w:val="16"/></w:rPr><w:t>Small</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:p><w:pPr><w:rPr><w:sz w:val="48"/></w:rPr></w:pPr></w:p></w:tc>
                    <w:tc><w:p><w:r><w:rPr><w:sz w:val="16"/></w:rPr><w:t>Small</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let t = collect_tables(&layout)[0].1;
        // Row 0: all cells empty with hideMark and 0 margins => collapses completely.
        assert!(t.rows[0].rect.height() < 0.5, "got row0 h={}", t.rows[0].rect.height());
        // Row 1: 24pt empty cell has hideMark, so 8pt text cell determines row height.
        // Row 2: 24pt empty cell has NO hideMark, so row 2 is taller than row 1.
        assert!(
            t.rows[2].rect.height() > t.rows[1].rect.height() + 8.0,
            "row1={} vs row2={}",
            t.rows[1].rect.height(),
            t.rows[2].rect.height()
        );
    }

    #[test]
    fn row_w_before_and_w_after_offset_row_bounds_horizontally() {
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:p><w:r><w:t>Full0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Full1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr>
                        <w:wBefore w:w="720" w:type="dxa"/>
                        <w:wAfter w:w="360" w:type="dxa"/>
                    </w:trPr>
                    <w:tc><w:tcPr><w:tcBorders><w:left w:val="single" w:sz="4" w:color="AA0000"/></w:tcBorders></w:tcPr><w:p><w:r><w:t>Shift0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>Shift1</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let t = collect_tables(&layout)[0].1;
        // 720 dxa = 36pt, 360 dxa = 18pt.
        assert!((t.rows[0].rect.x0 - t.rect.x0).abs() < 0.2);
        assert!((t.rows[1].rect.x0 - (t.rect.x0 + 36.0)).abs() < 0.2);
        assert!((t.rows[1].rect.x1 - (t.rect.x1 - 18.0)).abs() < 0.2);
        assert!((t.rows[1].cells[0].rect.x0 - (t.rect.x0 + 36.0)).abs() < 0.2);
        assert!((t.rows[1].cells[1].rect.x1 - (t.rect.x1 - 18.0)).abs() < 0.2);
        let red_b = t
            .borders
            .iter()
            .find(|b| b.color == crate::theme::RgbColor::new(0xAA, 0x00, 0x00))
            .expect("shifted row border");
        assert!((((red_b.rect.x0 + red_b.rect.x1) * 0.5) - (t.rect.x0 + 36.0)).abs() < 0.5);
    }

    #[test]
    fn paragraph_cnf_style_applies_conditional_tbl_style_pr_formatting() {
        let styles = r#"
            <w:style w:type="table" w:styleId="CnfParaTbl">
                <w:name w:val="CnfParaTbl"/>
                <w:tblStylePr w:type="firstRow">
                    <w:pPr><w:jc w:val="center"/></w:pPr>
                    <w:rPr><w:b/><w:color w:val="AA1122"/></w:rPr>
                </w:tblStylePr>
                <w:tblStylePr w:type="lastCol">
                    <w:pPr><w:jc w:val="right"/></w:pPr>
                    <w:rPr><w:i/><w:color w:val="1122AA"/></w:rPr>
                </w:tblStylePr>
            </w:style>"#;
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblStyle w:val="CnfParaTbl"/>
                    <w:tblLook w:val="0000" w:noHBand="1" w:noVBand="1"/>
                    <w:tblW w:w="6000" w:type="dxa"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="6000"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:p>
                            <w:pPr><w:cnfStyle w:firstRow="1"/></w:pPr>
                            <w:r><w:t>HeaderP</w:t></w:r>
                        </w:p>
                        <w:p>
                            <w:pPr><w:cnfStyle w:val="000100000000"/></w:pPr>
                            <w:r><w:t>LastColP</w:t></w:r>
                        </w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, styles, "");
        let t = collect_tables(&layout)[0].1;
        let BlockBox::Paragraph(p0) = &t.rows[0].cells[0].blocks[0] else {
            panic!("p0");
        };
        let BlockBox::Paragraph(p1) = &t.rows[0].cells[0].blocks[1] else {
            panic!("p1");
        };
        let r0 = &p0.lines[0].runs[0];
        let r1 = &p1.lines[0].runs[0];
        assert_eq!(r0.color, crate::theme::RgbColor::new(0xAA, 0x11, 0x22));
        assert_eq!(r1.color, crate::theme::RgbColor::new(0x11, 0x22, 0xAA));
        // Centered p0 sits away from left margin, right-aligned p1 ends near right edge.
        assert!(r0.x_pt > p0.content_rect.x0 + 50.0);
        assert!((r1.x_pt + r1.width_pt - p1.content_rect.x1).abs() < 2.0);
    }

    #[test]
    fn tbl_caption_and_description_forwarded_to_table_box() {
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="4000" w:type="dxa"/>
                    <w:tblCaption w:val="Quarterly Revenue"/>
                    <w:tblDescription w:val="Breakdown by product line and region"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="4000"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let t = collect_tables(&layout)[0].1;
        assert_eq!(t.caption.as_deref(), Some("Quarterly Revenue"));
        assert_eq!(
            t.description.as_deref(),
            Some("Breakdown by product line and region")
        );
    }

    #[test]
    fn mixed_grid_before_w_before_and_page_split_preserve_conflict_resolution_and_top_border() {
        let split_body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="16" w:color="00AA00"/>
                        <w:bottom w:val="single" w:sz="16" w:color="00AA00"/>
                        <w:insideH w:val="single" w:sz="4" w:color="888888"/>
                        <w:insideV w:val="single" w:sz="4" w:color="888888"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:wBefore w:w="720" w:type="dxa"/><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:p><w:r><w:t>R0C0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:p><w:r><w:t>R1C0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:right w:val="single" w:sz="4" w:color="FF0000"/>
                                <w:bottom w:val="single" w:sz="4" w:color="FF0000"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>R2C0</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:left w:val="single" w:sz="24" w:color="0000FF"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>R2C1</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:top w:val="single" w:sz="24" w:color="0000FF"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>R3C0</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc><w:p><w:r><w:t>R3C1</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(split_body, "", "");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 2, "expected table split across two pages");
        let t2 = tables[1].1;
        let green = crate::theme::RgbColor::new(0x00, 0xAA, 0x00);
        let gray = crate::theme::RgbColor::new(0x88, 0x88, 0x88);
        let red = crate::theme::RgbColor::new(0xFF, 0x00, 0x00);
        let blue = crate::theme::RgbColor::new(0x00, 0x00, 0xFF);

        // Fragment 2 top boundary must use table outer top border, not insideH.
        let top_edges: Vec<_> = t2
            .borders
            .iter()
            .filter(|b| {
                let yc = (b.rect.y0 + b.rect.y1) * 0.5;
                b.rect.width() > b.rect.height() && (yc - t2.rect.y0).abs() < 0.2
            })
            .collect();
        assert!(!top_edges.is_empty());
        assert!(top_edges.iter().all(|b| b.color == green));
        assert!(!top_edges.iter().any(|b| b.color == gray));

        // Shared horizontal & vertical cell borders resolve conflicts without duplicate losing edges.
        let seam_y = t2.rows[0].rect.y1;
        let seam_x = t2.rows[0].cells[0].rect.x1;
        let col0_x1 = t2.rows[0].cells[0].rect.x1;
        let horiz_at_seam: Vec<_> = t2
            .borders
            .iter()
            .filter(|b| {
                let yc = (b.rect.y0 + b.rect.y1) * 0.5;
                b.rect.width() > b.rect.height()
                    && (yc - seam_y).abs() < 0.2
                    && b.rect.x0 < col0_x1 - 1.0
            })
            .collect();
        assert_eq!(horiz_at_seam.len(), 1);
        assert_eq!(horiz_at_seam[0].color, blue);

        let vert_at_r2: Vec<_> = t2
            .borders
            .iter()
            .filter(|b| {
                let xc = (b.rect.x0 + b.rect.x1) * 0.5;
                b.rect.height() > b.rect.width()
                    && (xc - seam_x).abs() < 0.2
                    && b.rect.y0 <= t2.rows[0].rect.y0 + 2.0
            })
            .collect();
        assert_eq!(vert_at_r2.len(), 1);
        assert_eq!(vert_at_r2[0].color, blue);
        assert!(!t2.borders.iter().any(|b| b.color == red));

        // GridBefore-only tables must also retain conflict resolution without duplicate borders.
        let grid_before_body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:gridBefore w:val="1"/></w:trPr>
                    <w:tc>
                        <w:tcPr><w:tcBorders><w:bottom w:val="single" w:sz="4" w:color="FF0000"/></w:tcBorders></w:tcPr>
                        <w:p><w:r><w:t>Skip0</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
                <w:tr>
                    <w:tc>
                        <w:tcPr><w:tcBorders><w:right w:val="single" w:sz="4" w:color="FF0000"/></w:tcBorders></w:tcPr>
                        <w:p><w:r><w:t>Row1C0</w:t></w:r></w:p>
                    </w:tc>
                    <w:tc>
                        <w:tcPr>
                            <w:tcBorders>
                                <w:top w:val="single" w:sz="24" w:color="0000FF"/>
                                <w:left w:val="single" w:sz="24" w:color="0000FF"/>
                            </w:tcBorders>
                        </w:tcPr>
                        <w:p><w:r><w:t>Row1C1</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#;
        let gb_layout = layout_wml(grid_before_body, "", "");
        let gb_tbl = collect_tables(&gb_layout)[0].1;
        assert!(!gb_tbl.borders.iter().any(|b| b.color == red));
        assert_eq!(gb_tbl.borders.iter().filter(|b| b.color == blue).count(), 2);
    }

    #[test]
    fn split_vmerge_continue_cell_aligns_top_with_siblings_under_tbl_cell_spacing() {
        let body = r#"
            <w:tbl>
                <w:tblPr>
                    <w:tblW w:w="6000" w:type="dxa"/>
                    <w:tblLayout w:type="fixed"/>
                    <w:tblCellSpacing w:w="80" w:type="dxa"/>
                    <w:tblBorders>
                        <w:top w:val="single" w:sz="8" w:color="111111"/>
                        <w:bottom w:val="single" w:sz="8" w:color="111111"/>
                        <w:insideH w:val="single" w:sz="4" w:color="777777"/>
                        <w:insideV w:val="single" w:sz="4" w:color="777777"/>
                    </w:tblBorders>
                </w:tblPr>
                <w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>M0</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>S0</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>S1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>S2</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="4500" w:hRule="exact"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>S3</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#;
        let layout = layout_wml(body, "", "");
        let tables = collect_tables(&layout);
        assert_eq!(tables.len(), 2, "expected vMerge table to split across two pages");
        let t2 = tables[1].1;
        let cont_cell = &t2.rows[0].cells[0];
        let sibling_cell = &t2.rows[0].cells[1];
        assert!(
            (cont_cell.rect.y0 - sibling_cell.rect.y0).abs() < 0.05,
            "continued vMerge cell y0={} should align with sibling y0={}",
            cont_cell.rect.y0,
            sibling_cell.rect.y0
        );
        assert!(
            (cont_cell.rect.y0 - (t2.rect.y0 + 4.0)).abs() < 0.2,
            "expected 4pt tblCellSpacing top inset on fragment top: cell y0={} vs table y0={}",
            cont_cell.rect.y0,
            t2.rect.y0
        );
    }
}
