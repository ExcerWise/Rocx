// Rust macros must expand to a whole enum. Keep editing variants first so
// the serialized variant indices remain stable when the other families follow.
macro_rules! define_tree_doc_op {
    ($($remaining:tt)*) => {
        /// Declarative semantic operation admitted by `TreeDocumentStore`.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        pub enum TreeDocOp {
            /// Inserts UTF-8 text at UTF-16 `offset` in `paragraph_id`.
            InsertText {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// UTF-16 insertion offset inside Final projected text.
                offset: usize,
                /// Valid XML 1.0 text to insert.
                text: String,
            },
            /// Deletes the UTF-16 range `[start, end)` in `paragraph_id`.
            DeleteText {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Inclusive UTF-16 start offset.
                start: usize,
                /// Exclusive UTF-16 end offset.
                end: usize,
            },
            /// Inserts a `<w:tab/>` atom at UTF-16 `offset` in `paragraph_id`.
            InsertTab {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// UTF-16 insertion offset.
                offset: usize,
            },
            /// Inserts a `<w:br/>` line break atom at UTF-16 `offset` in `paragraph_id`.
            InsertHardBreak {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// UTF-16 insertion offset.
                offset: usize,
            },
            /// Inserts a `<w:br w:type="page"/>` page break atom at UTF-16 `offset` in `paragraph_id`.
            InsertPageBreak {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// UTF-16 insertion offset.
                offset: usize,
            },
            /// Splits `paragraph_id` at UTF-16 `offset`, cloning `w:pPr` (without `w:sectPr`) onto the new tail.
            SplitParagraph {
                /// Paragraph [`NodeId`] to split.
                paragraph_id: NodeId,
                /// UTF-16 split offset.
                offset: usize,
                /// Optional `w:pStyle` applied to the new trailing paragraph instead of cloning the head's style.
                tail_style_id: Option<String>,
            },
            /// Joins adjacent sibling paragraphs `first_id` and `second_id`.
            JoinParagraphs {
                /// Leading paragraph [`NodeId`].
                first_id: NodeId,
                /// Immediately following sibling paragraph [`NodeId`].
                second_id: NodeId,
            },
            /// Deletes a paragraph, table, or table row block if structural invariants permit.
            DeleteBlock {
                /// Block [`NodeId`] to remove.
                block_id: NodeId,
            },
            /// Atomically moves `<w:body>` child range `[start_index, end_index)` before `target_index`,
            /// preserving all child blocks/tables/bookmarks/comments and never moving or crossing `<w:sectPr>`.
            MoveBodyBlockRange {
                /// Inclusive start child index in `<w:body>`.
                start_index: usize,
                /// Exclusive end child index in `<w:body>` (`start_index < end_index`).
                end_index: usize,
                /// Target insertion child index in `<w:body>` prior to move.
                target_index: usize,
            },
            /// Replaces all block content inside `story_root_id` with plain paragraphs while keeping body `w:sectPr`.
            ReplaceStoryBlocks {
                /// Target story root (`w:body`, `w:hdr`, `w:ftr`, `w:footnote`, etc.).
                story_root_id: NodeId,
                /// Plain-text paragraphs to materialize.
                paragraphs: Vec<String>,
            },
            /// Replaces D8 accepted run formatting properties over `[start, end)` in `paragraph_id`.
            SetRunProperties {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Inclusive UTF-16 start offset.
                start: usize,
                /// Exclusive UTF-16 end offset.
                end: usize,
                /// Desired D8 run property set (`w:rtl`/`w:rStyle` stay preserved if omitted; `w:lang` stays preserved).
                properties: Vec<OoxmlProperty>,
            },
            /// Updates or clears `<w:lang>` (`w:val`, `w:eastAsia`, `w:bidi`) and `<w:noProof/>` over `[start, end)` in `paragraph_id`.
            SetRunLanguage {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Inclusive UTF-16 start offset.
                start: usize,
                /// Exclusive UTF-16 end offset (`start < end`).
                end: usize,
                /// `None` preserves existing `w:lang/@w:val`; `Some(None)` clears; `Some(Some(tag))` sets `w:val`.
                lang: Option<Option<String>>,
                /// `None` preserves existing `w:lang/@w:eastAsia`; `Some(None)` clears; `Some(Some(tag))` sets `w:eastAsia`.
                east_asia: Option<Option<String>>,
                /// `None` preserves existing `w:lang/@w:bidi`; `Some(None)` clears; `Some(Some(tag))` sets `w:bidi`.
                bidi: Option<Option<String>>,
                /// `None` preserves existing `<w:noProof>`; `Some(true)` sets `<w:noProof/>`; `Some(false)` removes `<w:noProof>`.
                no_proof: Option<bool>,
            },
            /// Updates or clears `<w:lang>` (`w:val`, `w:eastAsia`, `w:bidi`) and `<w:noProof/>`
            /// across every non-empty paragraph in the target story in a single tree pass.
            SetDocumentLanguage {
                /// `None` preserves existing `w:lang/@w:val`; `Some(None)` clears; `Some(Some(tag))` sets `w:val`.
                lang: Option<Option<String>>,
                /// `None` preserves existing `w:lang/@w:eastAsia`; `Some(None)` clears; `Some(Some(tag))` sets `w:eastAsia`.
                east_asia: Option<Option<String>>,
                /// `None` preserves existing `w:lang/@w:bidi`; `Some(None)` clears; `Some(Some(tag))` sets `w:bidi`.
                bidi: Option<Option<String>>,
                /// `None` preserves existing `<w:noProof>`; `Some(true)` sets `<w:noProof/>`; `Some(false)` removes `<w:noProof>`.
                no_proof: Option<bool>,
            },
            /// Updates OpenType typography settings, variable font axes, character width scaling,
            /// and/or kerning threshold over UTF-16 range `[start, end)` in `paragraph_id`.
            SetRunTypography {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Inclusive UTF-16 start offset.
                start: usize,
                /// Exclusive UTF-16 end offset (`start < end`).
                end: usize,
                /// Replacement OpenType settings (`None` preserves existing `w14:` typography children).
                opentype: Option<OpenTypeFeatureSettings>,
                /// Replacement variable font axis coordinates (`None` preserves `<rocx:fontVars>`; empty clears).
                variations: Option<Vec<FontVariationCoord>>,
                /// Optional character width scale percentage (`None` preserves `<w:w>`; `Some(None)` clears; `Some(Some(pct))` sets `1..=600`).
                char_scale_pct: Option<Option<u16>>,
                /// Optional kerning minimum threshold in half-points (`None` preserves `<w:kern>`; `Some(None)` clears; `Some(Some(hp))` sets `0..=3276`).
                kerning_min_half_pt: Option<Option<u32>>,
            },
            /// Sets or clears `<w:em>` emphasis mark over UTF-16 range `[start, end)` in `paragraph_id`.
            SetEmphasisMark {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Inclusive UTF-16 start offset.
                start: usize,
                /// Exclusive UTF-16 end offset (`start < end`).
                end: usize,
                /// Emphasis mark variant (`EmphasisMark::None` removes `<w:em>`).
                mark: EmphasisMark,
            },
            /// Inserts or wraps `[start, end)` in `paragraph_id` with a `<w:ruby>` phonetic guide.
            InsertRuby {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Inclusive UTF-16 start offset.
                start: usize,
                /// Exclusive UTF-16 end offset (`start <= end`).
                end: usize,
                /// Phonetic guide specification.
                spec: RubySpec,
            },
            /// Updates an existing `<w:ruby>` phonetic guide identified by `ruby_node_id` in `paragraph_id`.
            UpdateRuby {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Target `<w:ruby>` [`NodeId`].
                ruby_node_id: NodeId,
                /// Replacement phonetic guide specification.
                spec: RubySpec,
            },
            /// Unwraps an existing `<w:ruby>` phonetic guide back to its `<w:rubyBase>` content.
            RemoveRuby {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Target `<w:ruby>` [`NodeId`].
                ruby_node_id: NodeId,
            },
            /// Replaces D8 accepted paragraph formatting properties on `paragraph_id`.
            SetParagraphProperties {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Desired D8 paragraph property set.
                properties: Vec<OoxmlProperty>,
                /// Optional update to `<w:suppressLineNumbers/>` (`None` preserves existing).
                suppress_line_numbers: Option<bool>,
                /// Optional update to `<w:suppressAutoHyphens/>` (`None` preserves existing).
                suppress_auto_hyphens: Option<bool>,
            },
            /// Replaces D8 accepted run properties on the paragraph mark (`w:pPr/w:rPr`) of `paragraph_id`.
            SetParagraphMarkProperties {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Desired D8 run property set for `w:pPr/w:rPr`.
                properties: Vec<OoxmlProperty>,
            },
            /// Clears M16 OpenType (`w14:*`), variable font (`rocx:fontVars`), `w:w`, and `w:kern` from `w:pPr/w:rPr`.
            ClearParagraphMarkTypography {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
            },
            /// Replaces custom tab stops (`w:pPr/w:tabs`) on `paragraph_id`.
            SetParagraphTabStops {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Replacement tab stops.
                stops: Vec<TabStopWrite>,
                /// Optional inherited stop positions to suppress with `w:val="clear"`.
                in_force_positions_twips: Vec<i32>,
            },
            /// Replaces paragraph borders (`w:pPr/w:pBdr`) on `paragraph_id`.
            SetParagraphBorders {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Replacement border edges (empty removes `w:pBdr`).
                edges: Vec<BorderEdgeWrite>,
            },
            /// Applies, updates, or removes a Word OOXML drop cap (`w:pPr/w:framePr`) on `paragraph_id`.
            SetDropCap {
                /// Target body paragraph or drop-cap frame paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Drop cap configuration (`DropCapMode::None` merges the frame back atomically).
                spec: DropCapSpec,
            },
            /// Sets list level (`0..=8`) on an already numbered paragraph (`w:numPr/w:ilvl`).
            SetListLevel {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Target nesting level (`0..=8`).
                level: u8,
            },
            /// Attaches `paragraph_id` to list `num_id` (creating `word/numbering.xml` on demand) or clears list membership.
            SetListNumbering {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Target `w:numId` (`None` removes `w:numPr`).
                num_id: Option<String>,
                /// Target list level (`0..=8`, defaults to `0`).
                level: Option<u8>,
                /// List definition style if `word/numbering.xml` needs a new definition minted.
                list_kind: Option<ListKind>,
            },
            /// Updates page size, orientation, or margins on targeted section properties.
            SetSectionProperties {
                /// Optional page width in twips (`1..=63_360`).
                page_width_twips: Option<i32>,
                /// Optional page height in twips (`1..=63_360`).
                page_height_twips: Option<i32>,
                /// Optional page orientation.
                orientation: Option<PageOrientation>,
                /// Optional top margin in twips (`0..=31_680`).
                margin_top_twips: Option<i32>,
                /// Optional right margin in twips (`0..=31_680`).
                margin_right_twips: Option<i32>,
                /// Optional bottom margin in twips (`0..=31_680`).
                margin_bottom_twips: Option<i32>,
                /// Optional left margin in twips (`0..=31_680`).
                margin_left_twips: Option<i32>,
                /// Optional anchor paragraph limiting update to its governing section.
                anchor_paragraph_id: Option<NodeId>,
            },
            /// Updates extended section layout properties (gutter, RTL gutter, vertical align,
            /// multi-column layout, and page borders) on targeted section properties.
            SetSectionExtendedProperties {
                /// Optional binding gutter width in twips (`0..=31_680`).
                gutter_twips: Option<i32>,
                /// Optional right-to-left gutter toggle (`w:rtlGutter`).
                rtl_gutter: Option<bool>,
                /// Optional vertical alignment (`w:vAlign`).
                vertical_align: Option<SectionVerticalAlign>,
                /// Optional replacement multi-column layout (`w:cols`).
                columns: Option<SectionColumnsSpec>,
                /// Optional replacement page borders (`w:pgBorders`).
                page_borders: Option<Box<PageBordersSpec>>,
                /// Optional anchor paragraph limiting update to its governing section.
                anchor_paragraph_id: Option<NodeId>,
            },
            /// Atomically updates combined page size, orientation, margins, and extended section properties.
            SetSectionPageSetup(Box<SectionPageSetupSpec>),
            /// Sets or removes section line numbering (`w:sectPr/w:lnNumType`).
            SetSectionLineNumbering {
                /// Optional anchor paragraph limiting update to its governing section.
                anchor_paragraph_id: Option<NodeId>,
                /// Replacement line numbering specification (`None` removes `<w:lnNumType>`).
                spec: Option<LineNumberingSpec>,
            },
            /// Mints a section break mark (`w:pPr/w:sectPr`) at `paragraph_id`.
            SetSectionMark {
                /// Target paragraph [`NodeId`] to carry the section mark.
                paragraph_id: NodeId,
                /// Optional break type applied to the following section.
                break_type: Option<SectionBreakType>,
            },
            /// Sets or clears first-section starting page number (`w:sectPr/w:pgNumType/@w:start`).
            SetSectionPageNumberStart {
                /// Starting page number (`1..=10_000`), or `None` to remove `w:start`.
                start: Option<u32>,
            },
            /// Inserts a `rows x cols` table before or after `anchor_block_id`.
            InsertTable {
                /// Reference block (`w:p` or `w:tbl`) determining insertion container and position.
                anchor_block_id: NodeId,
                /// Insert after `anchor_block_id` when `true`, before when `false`.
                insert_after: bool,
                /// Row count (`>= 1`).
                rows: usize,
                /// Column count (`1..=63`).
                cols: usize,
                /// Optional explicit column widths in twips (defaults to equal split of section width).
                column_widths_twips: Option<Vec<i32>>,
                /// Optional table style ID (`w:tblStyle`).
                style_id: Option<String>,
            },
            /// Inserts a row into `table_id` at zero-based `row_index` (`0..=row_count`).
            InsertTableRow {
                /// Target table [`NodeId`].
                table_id: NodeId,
                /// Zero-based insertion row index (`0..=row_count`).
                row_index: usize,
            },
            /// Deletes a table row (`row_id`), repairing vertical merges and refusing the final row (`BlockRequired`).
            DeleteTableRow {
                /// Target table row [`NodeId`].
                row_id: NodeId,
            },
            /// Inserts a grid column into `table_id` at zero-based `col_index` (`0..=col_count`).
            InsertTableColumn {
                /// Target table [`NodeId`].
                table_id: NodeId,
                /// Zero-based insertion column index (`0..=col_count`).
                col_index: usize,
                /// Optional new column width in twips.
                width_twips: Option<i32>,
            },
            /// Deletes grid column `col_index` from `table_id`, refusing the final column (`BlockRequired`).
            DeleteTableColumn {
                /// Target table [`NodeId`].
                table_id: NodeId,
                /// Zero-based column index (`0..col_count`).
                col_index: usize,
            },
            /// Merges a rectangular selection of cells inside `table_id`.
            MergeTableCells {
                /// Target table [`NodeId`].
                table_id: NodeId,
                /// Selected cell [`NodeId`]s forming a contiguous grid rectangle (`CellsNotRectangle` otherwise).
                cell_ids: Vec<NodeId>,
            },
            /// Splits `cell_id` into `rows x cols` sub-cells, refining grid columns/rows cleanly.
            SplitTableCell {
                /// Target table cell [`NodeId`].
                cell_id: NodeId,
                /// Target sub-row count (`>= 1`).
                rows: usize,
                /// Target sub-column count (`>= 1`).
                cols: usize,
            },
            /// Updates `w:tblGrid/w:gridCol` and cell `w:tcW` widths across `table_id`.
            SetTableColumnWidths {
                /// Target table [`NodeId`].
                table_id: NodeId,
                /// Exact replacement column widths in twips (`len == col_count`).
                widths_twips: Vec<i32>,
            },
            /// Sets or clears `<w:trHeight>` on table row `row_id`.
            SetTableRowHeight {
                /// Target table row [`NodeId`].
                row_id: NodeId,
                /// Optional row height in twips (`None` removes `<w:trHeight>`).
                height_twips: Option<i32>,
                /// Optional height rule (`atLeast`, `exact`, `auto`).
                rule: Option<TableRowHeightRule>,
            },
            /// Updates `<w:tblPr>` (style, alignment, width, borders) and leading `w:tblHeader` rows on `table_id`.
            SetTableProperties {
                /// Target table [`NodeId`].
                table_id: NodeId,
                /// Optional update to `w:tblStyle` (`Some(None)` clears, `Some(Some(s))` sets, `None` keeps).
                style_id: Option<Option<String>>,
                /// Optional update to `w:jc` (`Some(None)` clears, `Some(Some(a))` sets, `None` keeps).
                alignment: Option<Option<TableAlignment>>,
                /// Optional update to `w:tblW` in twips (`Some(None)` resets to `auto`, `Some(Some(w))` sets `dxa`).
                width_twips: Option<Option<i32>>,
                /// Optional replacement `w:tblBorders` edges (`Some(vec![])` clears borders).
                borders: Option<Vec<TableBorderWrite>>,
                /// Optional number of leading rows marked `<w:tblHeader/>`.
                header_row_count: Option<usize>,
            },
            /// Replaces `<w:tcBorders>` on one or more table cells.
            SetTableCellBorders {
                /// Target table cell [`NodeId`]s.
                cell_ids: Vec<NodeId>,
                /// Replacement border edges (empty removes `<w:tcBorders>`).
                borders: Vec<TableBorderWrite>,
            },
            /// Sets or clears `<w:shd>` background fill on one or more table cells.
            SetTableCellFill {
                /// Target table cell [`NodeId`]s.
                cell_ids: Vec<NodeId>,
                /// Optional 6-hex RGB color (or `"auto"`); `None` removes `<w:shd>`.
                fill_hex: Option<String>,
            },
            /// Sets or clears `<w:vAlign>` on one or more table cells.
            SetTableCellVerticalAlignment {
                /// Target table cell [`NodeId`]s.
                cell_ids: Vec<NodeId>,
                /// Vertical alignment (`None` removes `<w:vAlign>`).
                alignment: Option<TableCellVerticalAlignment>,
            },
            /// Updates advanced `<w:tblPr>` look flags, auto-fit layout, width unit, indent, margins, spacing,
            /// floating position (`w:tblpPr`), and alt-text caption/description on `table_id`.
            SetTableLookAndOptions {
                /// Target table [`NodeId`].
                table_id: NodeId,
                /// Optional replacement `<w:tblLook>` bitmask and boolean attributes.
                look: Option<TableLookSpec>,
                /// Optional `<w:tblLayout>` mode (`Some(true)` -> `autofit`, `Some(false)` -> `fixed`).
                auto_fit: Option<bool>,
                /// Optional preferred width (`val`, `unit`) written to `<w:tblW>`.
                width: Option<(i32, TableWidthUnit)>,
                /// Optional left table indent in twips (`<w:tblInd w:type="dxa"/>`).
                indent_twips: Option<i32>,
                /// Optional default table cell margins (`<w:tblCellMar>`).
                default_cell_margins: Option<TableCellMarginsSpec>,
                /// Optional default cell spacing in twips (`Some(None)` removes `<w:tblCellSpacing>`).
                cell_spacing_twips: Option<Option<u32>>,
                /// Optional floating table position (`Some(None)` clears `<w:tblpPr>` and `<w:tblOverlap>`).
                floating_position: Option<Option<TableFloatingPositionSpec>>,
                /// Optional `<w:tblCaption>` alt-text title (`Some(None)` removes element).
                caption: Option<Option<String>>,
                /// Optional `<w:tblDescription>` alt-text description (`Some(None)` removes element).
                description: Option<Option<String>>,
            },
            /// Sets or clears `<w:bidiVisual/>` (visual RTL column ordering) on `table_id`.
            SetTableBidiVisual {
                /// Target table [`NodeId`].
                table_id: NodeId,
                /// When `true`, inserts `<w:bidiVisual/>`; when `false`, removes it.
                bidi_visual: bool,
            },
            /// Updates row height, page-break/header flags, row alignment, and cell alignments across `row_ids`.
            SetTableRowProperties {
                /// Target `<w:tr>` [`NodeId`]s.
                row_ids: Vec<NodeId>,
                /// Optional row height (`Some(None)` clears `<w:trHeight>`).
                height_twips: Option<Option<i32>>,
                /// Optional row height rule (`atLeast`, `exact`, `auto`).
                height_rule: Option<TableRowHeightRule>,
                /// Optional `<w:cantSplit/>` flag (`true` prevents row splitting across pages).
                cant_split: Option<bool>,
                /// Optional `<w:tblHeader/>` flag (`true` repeats header row on each page).
                is_header: Option<bool>,
                /// Optional row alignment (`<w:trPr><w:jc>`; `Some(None)` removes).
                row_alignment: Option<Option<TableAlignment>>,
                /// Optional horizontal alignment applied to paragraphs inside each cell of those rows.
                cell_h_align: Option<TableCellHorizontalAlignment>,
                /// Optional vertical alignment applied to each cell of those rows.
                cell_v_align: Option<Option<TableCellVerticalAlignment>>,
            },
            /// Updates column width (`w:tblGrid` + matching `w:tcW`) and cell alignments across `col_index`.
            SetTableColumnProperties {
                /// Target `<w:tbl>` [`NodeId`].
                table_id: NodeId,
                /// Zero-based logical grid column index.
                col_index: usize,
                /// Optional preferred column width (`val`, `unit`).
                width: Option<(i32, TableWidthUnit)>,
                /// Optional horizontal alignment applied to paragraphs inside cells covering `col_index`.
                cell_h_align: Option<TableCellHorizontalAlignment>,
                /// Optional vertical alignment applied to cells covering `col_index`.
                cell_v_align: Option<Option<TableCellVerticalAlignment>>,
            },
            /// Updates cell preferred width, cell margins, text wrap (`w:noWrap`), and H/V alignment on `cell_ids`.
            SetTableCellProperties {
                /// Target `<w:tc>` [`NodeId`]s.
                cell_ids: Vec<NodeId>,
                /// Optional cell preferred width (`val`, `unit`) written to `<w:tcW>`.
                width: Option<(i32, TableWidthUnit)>,
                /// Optional cell margins (`Some(None)` clears `<w:tcMar>` to inherit table defaults).
                margins: Option<Option<TableCellMarginsSpec>>,
                /// Optional text wrapping (`Some(false)` sets `<w:noWrap/>`; `Some(true)` removes `<w:noWrap/>`).
                wrap_text: Option<bool>,
                /// Optional vertical alignment (`Some(None)` clears `<w:vAlign>`).
                v_align: Option<Option<TableCellVerticalAlignment>>,
                /// Optional horizontal alignment applied to paragraphs inside each target cell.
                h_align: Option<TableCellHorizontalAlignment>,
            },
            /// Sorts data rows of `table_id` according to `spec`, pinning leading header rows.
            SortTableRows {
                /// Target `<w:tbl>` [`NodeId`].
                table_id: NodeId,
                /// Multi-key sort specification (`1..=3` keys).
                spec: TableSortSpec,
            },
            /// Converts contiguous sibling `paragraph_ids` into a `<w:tbl>` atomically.
            ConvertTextToTable {
                /// Contiguous sibling paragraph [`NodeId`]s in document order.
                paragraph_ids: Vec<NodeId>,
                /// Delimiter separating columns (or `Paragraph` grouping).
                separator: TextTableSeparator,
                /// Optional explicit column count (`1..=63`).
                column_count: Option<usize>,
            },
            /// Converts `table_id` into `<w:p>` paragraphs separated by `separator` atomically.
            ConvertTableToText {
                /// Target `<w:tbl>` [`NodeId`].
                table_id: NodeId,
                /// Delimiter joining cells within a row (or `Paragraph` for one paragraph per cell).
                separator: TextTableSeparator,
            },
            /// Wraps UTF-16 range `[start, end)` in `paragraph_id` in a non-nested `<w:hyperlink>`.
            InsertHyperlink {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Inclusive UTF-16 start offset.
                start: usize,
                /// Exclusive UTF-16 end offset (`start < end`).
                end: usize,
                /// Optional external hyperlink URL (allowlist-sanitized).
                url: Option<String>,
                /// Optional internal bookmark anchor name (`w:anchor`).
                anchor: Option<String>,
                /// Optional hover tooltip (`w:tooltip`).
                tooltip: Option<String>,
            },
            /// Updates target URL, anchor, and/or tooltip on `hyperlink_id` while preserving `tgtFrame`/`docLocation`/`history`.
            SetHyperlinkTarget {
                /// Target `<w:hyperlink>` [`NodeId`].
                hyperlink_id: NodeId,
                /// Optional external hyperlink URL (allowlist-sanitized).
                url: Option<String>,
                /// Optional internal bookmark anchor name (`w:anchor`).
                anchor: Option<String>,
                /// Optional tooltip update (`None` keeps existing, `Some(None)` clears, `Some(Some(t))` sets).
                tooltip: Option<Option<String>>,
            },
            /// Unwraps `<w:hyperlink>` into its parent while preserving child runs and cleaning orphaned `.rels`.
            RemoveHyperlink {
                /// Target `<w:hyperlink>` [`NodeId`].
                hyperlink_id: NodeId,
            },
            /// Inserts a paired `<w:bookmarkStart>`/`<w:bookmarkEnd>` around UTF-16 `[start, end]` in `paragraph_id`.
            InsertBookmark {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// Inclusive UTF-16 start offset.
                start: usize,
                /// Exclusive UTF-16 end offset (`start <= end`).
                end: usize,
                /// Unique bookmark name (`w:name`).
                name: String,
            },
            /// Deletes the bookmark matching `name` (`w:bookmarkStart` and corresponding `w:bookmarkEnd`).
            DeleteBookmark {
                /// Bookmark name (`w:bookmarkStart/@w:name`).
                name: String,
            },
            /// Inserts a page-numbering complex field (`PAGE`, `NUMPAGES`, `SECTIONPAGES`) at UTF-16 `offset`.
            InsertPageField {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// UTF-16 insertion offset inside `paragraph_id`.
                offset: usize,
                /// Page field kind.
                kind: PageFieldKind,
                /// Optional placeholder result text (defaults to `"1"`).
                placeholder: Option<String>,
            },
            /// Inserts a validated complex field (`begin` / `instrText` / `separate` / result / `end`).
            InsertComplexField {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// UTF-16 insertion offset inside `paragraph_id`.
                offset: usize,
                /// Safe OOXML field instruction string (checked with `is_allowed_field_instruction`).
                instruction: String,
                /// Optional initial displayed result text.
                result: Option<String>,
            },
            /// Updates the displayed result span of complex field `field_start_id` (or `w:fldSimple`).
            SetFieldResult {
                /// `NodeId` of opening `<w:fldChar w:fldCharType="begin"/>` (or its run / `<w:fldSimple>`).
                field_start_id: NodeId,
                /// New displayed result text.
                result: String,
            },
            /// Refreshes safe field results across `target_part` using internal evaluators and `overrides`.
            RefreshFieldResults {
                /// Instruction-keyed overrides (for example `"PAGE" => "4"`, `"NUMPAGES" => "10"`).
                overrides: BTreeMap<String, String>,
            },
            /// Sets or updates a bounded formula field (`=SUM(ABOVE)`, etc.) in table cell `cell_id`.
            SetTableCellFormula {
                /// Target `<w:tc>` [`NodeId`].
                cell_id: NodeId,
                /// Formula instruction beginning with `=` (for example `"=SUM(ABOVE)"`).
                formula: String,
                /// Optional Word numeric picture (for example `"#,##0.00"` or `"$#,##0.00"`).
                number_format: Option<String>,
            },
            /// Re-evaluates all table cell formula fields inside `<w:tbl>` (`table_id`) atomically.
            RefreshTableFormulas {
                /// Target `<w:tbl>` [`NodeId`].
                table_id: NodeId,
            },
            /// Inserts a Table of Contents (`w:sdt` with `docPartGallery="Table of Contents"`).
            InsertToc {
                /// Block [`NodeId`] (`w:p`, `w:tbl`, or block `w:sdt`) used as insertion anchor.
                anchor_block_id: NodeId,
                /// Insert after `anchor_block_id` when `true`, before when `false`.
                insert_after: bool,
                /// Maximum heading outline level included in the TOC instruction (`1..=9`).
                heading_max_level: u8,
                /// TOC rows placed inside `<w:sdtContent>`.
                entries: Vec<TocEntry>,
            },
            /// Inserts a `Caption`-styled paragraph above or below `anchor_paragraph_id`.
            InsertCaption {
                /// Block [`NodeId`] (`w:p`, `w:tbl`, or block `w:sdt`) used as insertion anchor.
                anchor_paragraph_id: NodeId,
                /// Caption sequence label (e.g. `"Figure"`, `"Table"`, `"Equation"`).
                label: String,
                /// Caption description text appended after the sequence number and separator.
                text: String,
                /// Separator string placed between the sequence number and caption text.
                separator: String,
                /// Placement relative to `anchor_paragraph_id` (`Above` or `Below`).
                position: CaptionPosition,
                /// Optional heading outline level (`1..=9`) for a leading `STYLEREF <level> \s` chapter prefix.
                include_chapter_level: Option<u8>,
                /// Optional bookmark name (`w:bookmarkStart/@w:name`) for cross-referencing.
                bookmark_name: Option<String>,
            },
            /// Inserts a Table of Figures (`w:sdt` containing `TOC \h \z \c "<label>"` or `\a "<label>"`).
            InsertTableOfFigures {
                /// Optional block [`NodeId`] after which the Table of Figures SDT is inserted (`None` = body end before `w:sectPr`).
                insert_after_paragraph_id: Option<NodeId>,
                /// Caption label targeted by `\c` or `\a` switch.
                label: String,
                /// Include label and sequence number (`\c`) when `true`, or omit them (`\a`) when `false`.
                include_label_and_number: bool,
                /// Initial entries formatted with `TableOfFigures` paragraph style.
                entries: Vec<TocEntry>,
            },
            /// Replaces the displayed entries inside an existing TOC content control (`toc_id`).
            ReplaceTocResult {
                /// Target TOC `<w:sdt>` [`NodeId`].
                toc_id: NodeId,
                /// Replacement TOC rows.
                entries: Vec<TocEntry>,
            },
            /// Removes an existing TOC content control (`toc_id`).
            RemoveToc {
                /// Target TOC `<w:sdt>` [`NodeId`].
                toc_id: NodeId,
            },
            /// Rewrites displayed page numbers on matching TOC rows keyed by bookmark anchor or title.
            RewriteTocPageNumbers {
                /// Target TOC `<w:sdt>` [`NodeId`].
                toc_id: NodeId,
                /// Map from bookmark anchor (preferred) or entry title to new page number text.
                page_numbers: BTreeMap<String, String>,
            },
            /// Inserts a hidden `TC` (Table of Contents Entry) field at UTF-16 `offset`.
            InsertTcEntry {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// UTF-16 insertion offset inside `paragraph_id`.
                offset: usize,
                /// Entry display text.
                text: String,
                /// TOC outline level (`1..=9`).
                level: u8,
                /// Optional `TC` table identifier (`\f`).
                identifier: Option<String>,
            },
            /// Inserts a hidden `XE` (Index Entry) field at UTF-16 `offset`.
            InsertXeEntry {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// UTF-16 insertion offset inside `paragraph_id`.
                offset: usize,
                /// Structured index entry payload and switches (`\t`, `\r`, `\b`, `\i`).
                spec: IndexEntrySpec,
            },
            /// Inserts an Alphabetical Index (`w:sdt` containing `INDEX` field + `IndexHeading`/`Index1..3` paragraphs).
            InsertIndex {
                /// Optional block [`NodeId`] after which the index SDT is inserted (`None` = body end before `w:sectPr`).
                insert_after_paragraph_id: Option<NodeId>,
                /// Number of columns emitted in `\c "<cols>"` (`1..=4`).
                columns: u8,
                /// Emit `\h "A"` letter heading template when `true`.
                heading_letter: bool,
                /// Emit `\r` run-in subentries switch when `true`.
                run_in: bool,
                /// Optional entry type filter emitted in `\f "<entry_type>"`.
                entry_type: Option<String>,
                /// Optional non-default separator emitted in `\e "<separator>"`.
                separator: Option<String>,
                /// Compiled index paragraphs placed inside `<w:sdtContent>`.
                paragraphs: Vec<CompiledIndexParagraph>,
            },
            /// Replaces the displayed paragraphs inside an existing Alphabetical Index SDT (`index_id`).
            ReplaceIndexResult {
                /// Target Index `<w:sdt>` [`NodeId`].
                index_id: NodeId,
                /// Replacement compiled index paragraphs.
                paragraphs: Vec<CompiledIndexParagraph>,
            },
            /// Removes an existing Alphabetical Index SDT (`index_id`).
            RemoveIndex {
                /// Target Index `<w:sdt>` [`NodeId`].
                index_id: NodeId,
            },
            /// Inserts a Word-standard `CITATION <tag> \l 1033 ...` field at UTF-16 `offset`.
            InsertCitation {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// UTF-16 insertion offset inside `paragraph_id`.
                offset: usize,
                /// Source tag key present in `BibliographyStore`.
                tag: String,
                /// Optional cited page numbers (`\p`).
                pages: Option<String>,
                /// Suppress author (`\n`) when `true`.
                suppress_author: bool,
                /// Suppress year (`\y`) when `true`.
                suppress_year: bool,
                /// Suppress title (`\t`) when `true`.
                suppress_title: bool,
            },
            /// Inserts a Word-standard `BIBLIOGRAPHY` field wrapped in `<w:sdt>` with `Bibliography` paragraph style.
            InsertBibliography {
                /// Optional block [`NodeId`] after which the bibliography SDT is inserted (`None` = body end before `w:sectPr`).
                insert_after_paragraph_id: Option<NodeId>,
                /// Optional section heading title emitted before the `BIBLIOGRAPHY` field.
                title: String,
                /// Formatted bibliography entry paragraphs styled with `Bibliography`.
                entries: Vec<String>,
            },
            /// Replaces the displayed entries inside an existing Bibliography content control (`bibliography_id`).
            ReplaceBibliographyResult {
                /// Target Bibliography `<w:sdt>` [`NodeId`].
                bibliography_id: NodeId,
                /// Replacement formatted bibliography entry strings.
                entries: Vec<String>,
            },
            /// Inserts an OMML equation (`<m:oMath>` or `<m:oMathPara>`) at UTF-16 `offset`.
            InsertEquation {
                /// Target paragraph [`NodeId`].
                paragraph_id: NodeId,
                /// UTF-16 insertion offset inside `paragraph_id`.
                offset: usize,
                /// Equation payload (`OmmlXml`, `LinearText`, or `Latex`).
                equation: EquationInput,
            },
            /// Replaces an existing `<m:oMath>` or `<m:oMathPara>` equation in-place atomically.
            UpdateEquation {
                /// Target `<m:oMath>` or `<m:oMathPara>` [`NodeId`].
                equation_id: NodeId,
                /// Replacement equation payload (`OmmlXml`, `LinearText`, or `Latex`).
                equation: EquationInput,
            },
            /// Removes an OMML `<m:oMath>` or `<m:oMathPara>` node (`equation_id`).
            RemoveEquation {
                /// Target `<m:oMath>` or `<m:oMathPara>` [`NodeId`].
                equation_id: NodeId,
            },
            $($remaining)*
        }
    };
}

pub(super) use define_tree_doc_op;
