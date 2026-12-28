//! Optional PDF semantic sidecar collected alongside [`crate::PageDisplayList`] emission.
//!
//! Kept outside `painter.rs` so display-list hashing (`DisplayCommand`, `PageDisplayList::content_hash()`)
//! remains completely untouched when semantic metadata is requested.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use rocx_contracts::{MarkupFilter, MarkupViewMode, NodeId, PartId, sanitize_hyperlink_url};
use rocx_layout::{
    DocumentLayout, PageCommentAnchor, ParagraphBox, PositionedRun, PositionedRunKind,
};
use rocx_store::{
    MAX_STYLE_CHAIN_DEPTH, OoxmlElement, OoxmlNode, OoxmlPackage, StyleDefinition, list_styles,
    project_final_paragraph_text, project_paragraph_for_markup_mode,
};
use serde::{Deserialize, Serialize};

const MAX_BLOCK_TREE_CHILDREN: usize = 50_000;

/// Exact UTF-8 text and per-glyph UTF-8 byte ranges for one shaped glyph-run display command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GlyphRunSemantics {
    /// Zero-based index of the matching `DrawGlyphRun` / `DrawGlyphRunStyled` / `DrawGlyphRunVariable` / `StrokeGlyphRun` command in `PageDisplayList::commands`.
    pub command_index: usize,
    /// Logical Unicode string sliced for this run (or empty when synthetic/unmappable).
    pub text: Arc<str>,
    /// Per-glyph UTF-8 byte ranges into `text`, matching visual glyph order.
    pub glyph_byte_ranges: Box<[Range<usize>]>,
    /// Owning canonical `<w:p>` node id when this run belongs to a paragraph.
    pub paragraph_id: Option<NodeId>,
}

/// Logical PDF structure role assigned to a contiguous span of display commands.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PdfBlockRole {
    /// Standard body or cell paragraph (`<P>`).
    Paragraph,
    /// Heading paragraph (`<H1>`..`<H6>`).
    Heading(u8),
    /// Table container (`<Table>`).
    Table,
    /// Table row (`<TR>`).
    TableRow,
    /// Table cell (`<TH>` when `is_header`, otherwise `<TD>`).
    TableCell {
        /// True when the row is a repeated/marked header row (`w:tblHeader`).
        is_header: bool,
    },
    /// Drawing / image / vector figure (`<Figure>`).
    Figure,
    /// Content control / interactive form region (`<Form>`).
    Form,
    /// Non-semantic page furniture: paper, borders, watermarks, headers, footers, squiggles.
    Artifact,
}

/// Tree node bracketing `[start_cmd, end_cmd)` in `PageDisplayList::commands`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfSemanticNode {
    /// Canonical origin of a paragraph, table, row or cell split by pagination.
    #[serde(default)]
    pub source: Option<(PartId, NodeId)>,
    /// Structure tag role for PDF tagging.
    pub role: PdfBlockRole,
    /// Inclusive starting index in `PageDisplayList::commands`.
    pub start_cmd: usize,
    /// Exclusive ending index in `PageDisplayList::commands`.
    pub end_cmd: usize,
    /// Optional alternative description for figures (`wp:docPr/@descr` or `@title`)
    /// and tables (`w:tblCaption` / `w:tblDescription`).
    pub alt_text: Option<Arc<str>>,
    /// Nested child semantic nodes (for tables, rows, cells, and figure textboxes).
    pub children: Vec<PdfSemanticNode>,
}

/// Hyperlink annotation target associated with positioned runs on a page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PdfLinkTarget {
    /// Visual clickable bounding box in page points.
    pub rect: kurbo::Rect,
    /// Sanitized external URI or `#bookmark` anchor string.
    pub target: Arc<str>,
    /// True for internal `#bookmark` destinations; false for external URIs.
    pub is_internal_bookmark: bool,
    /// Range of `PageDisplayList::commands` emitted for the link runs, if any.
    pub cmd_range: Option<Range<usize>>,
}

/// Per-page semantic sidecar emitted alongside [`crate::PageDisplayList`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PagePdfSemantics {
    /// Map from `DrawGlyphRun` / `DrawGlyphRunStyled` / `DrawGlyphRunVariable` / `StrokeGlyphRun` command index to Unicode text metadata.
    pub run_texts: BTreeMap<usize, GlyphRunSemantics>,
    /// Source UTF-16 offsets of text commands, used to tag visual bidi runs in reading order.
    #[serde(default)]
    pub run_offsets: BTreeMap<usize, u32>,
    /// Top-level logical structure tree nodes in page paint order.
    pub blocks: Vec<PdfSemanticNode>,
    /// Clickable external URI and internal `#bookmark` link targets on this page.
    pub links: Vec<PdfLinkTarget>,
    /// Positioned comment anchor points on this page for desktop comment balloons and panes.
    #[serde(default)]
    pub comment_anchors: Vec<PageCommentAnchor>,
    /// Outer margin vertical change-bar rectangles emitted on this page.
    #[serde(default)]
    pub change_bar_rects: Vec<kurbo::Rect>,
}

struct CachedParagraphText {
    text: Arc<str>,
    start_bytes: Vec<usize>,
    end_bytes: Vec<usize>,
    total_utf16: usize,
}

impl CachedParagraphText {
    fn from_str(raw: String) -> Self {
        let total_utf16 = raw.encode_utf16().count();
        let mut start_bytes = Vec::with_capacity(total_utf16 + 1);
        let mut end_bytes = Vec::with_capacity(total_utf16 + 1);
        for (byte_pos, ch) in raw.char_indices() {
            let ch_end = byte_pos + ch.len_utf8();
            start_bytes.push(byte_pos);
            end_bytes.push(byte_pos);
            if ch.len_utf16() == 2 {
                start_bytes.push(byte_pos);
                end_bytes.push(ch_end);
            }
        }
        start_bytes.push(raw.len());
        end_bytes.push(raw.len());
        Self {
            text: Arc::from(raw),
            start_bytes,
            end_bytes,
            total_utf16,
        }
    }

    fn utf16_slice_to_bytes(&self, cluster_utf16: u32, utf16_len: u16) -> Option<(usize, usize)> {
        if self.text.is_empty() || utf16_len == 0 {
            return None;
        }
        let s_u16 = usize::try_from(cluster_utf16).ok()?;
        if s_u16 >= self.total_utf16 {
            return None;
        }
        let e_u16 = s_u16
            .saturating_add(usize::from(utf16_len))
            .min(self.total_utf16);
        let s_b = *self.start_bytes.get(s_u16)?;
        let e_b = (*self.end_bytes.get(e_u16)?).max(s_b);
        (s_b < e_b).then_some((s_b, e_b))
    }
}

struct OpenScope {
    source: Option<(PartId, NodeId)>,
    role: PdfBlockRole,
    start_cmd: usize,
    alt_text: Option<Arc<str>>,
    children: Vec<PdfSemanticNode>,
}

/// Lazily caches `(PartId, NodeId)` lookups and accumulates [`PagePdfSemantics`].
pub(crate) struct SemanticCollector<'a> {
    part_elements: BTreeMap<PartId, BTreeMap<u64, &'a OoxmlElement>>,
    paragraph_cells: BTreeMap<(PartId, NodeId), NodeId>,
    text_cache: BTreeMap<(PartId, u64), CachedParagraphText>,
    toc_headings: BTreeMap<u64, u8>,
    style_headings: BTreeMap<String, Option<u8>>,
    styles_by_id: BTreeMap<String, StyleDefinition>,
    markup_mode: MarkupViewMode,
    markup_filter: MarkupFilter,
    current: PagePdfSemantics,
    scope_stack: Vec<OpenScope>,
    artifact_depth: usize,
}

impl<'a> SemanticCollector<'a> {
    pub(crate) fn new(layout: &DocumentLayout, pkg: &'a OoxmlPackage) -> Self {
        let mut part_elements = BTreeMap::new();
        let mut paragraph_cells = BTreeMap::new();
        for (part_id, part) in pkg.parts() {
            let index = index_part_elements(&part.root);
            for row in index.values().filter(|e| e.is_wml("tr")) {
                for cell in row
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|e| e.is_wml("tc"))
                {
                    for p in cell
                        .children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .filter(|e| e.is_wml("p"))
                    {
                        paragraph_cells.insert((part_id.clone(), p.id), cell.id);
                    }
                }
            }
            part_elements.insert(part_id.clone(), index);
        }

        let mut toc_headings = BTreeMap::new();
        for entry in layout.toc_entries.iter() {
            if entry.level >= 1 {
                toc_headings
                    .entry(entry.target_paragraph_id.0)
                    .or_insert_with(|| entry.level.clamp(1, 6));
            }
        }

        let styles_by_id = list_styles(pkg)
            .into_iter()
            .map(|def| (def.style_id.clone(), def))
            .collect();

        Self {
            part_elements,
            paragraph_cells,
            text_cache: BTreeMap::new(),
            toc_headings,
            style_headings: BTreeMap::new(),
            styles_by_id,
            markup_mode: layout.markup_mode,
            markup_filter: layout.markup_filter.clone(),
            current: PagePdfSemantics::default(),
            scope_stack: Vec::new(),
            artifact_depth: 0,
        }
    }

    pub(crate) fn start_page(&mut self) {
        self.current = PagePdfSemantics::default();
        self.scope_stack.clear();
        self.artifact_depth = 0;
    }

    pub(crate) fn finish_page(&mut self) -> PagePdfSemantics {
        while let Some(open) = self.scope_stack.pop() {
            let end_cmd = open.start_cmd;
            self.push_finished_scope(open, end_cmd);
        }
        self.artifact_depth = 0;
        std::mem::take(&mut self.current)
    }

    pub(crate) fn begin_scope(
        &mut self,
        role: PdfBlockRole,
        start_cmd: usize,
        alt_text: Option<Arc<str>>,
    ) {
        if role == PdfBlockRole::Artifact {
            self.artifact_depth += 1;
            if self.artifact_depth > 1 {
                return;
            }
        } else if self.artifact_depth > 0 {
            return;
        }
        self.scope_stack.push(OpenScope {
            source: None,
            role,
            start_cmd,
            alt_text,
            children: Vec::new(),
        });
    }

    /// Content carried down a vertical merge still belongs to the original
    /// cell, even when its visible fragment starts in a different row.
    pub(crate) fn cell_origin(&self, cell: &rocx_layout::TableCellBox) -> NodeId {
        cell.blocks
            .iter()
            .find_map(|block| match block {
                rocx_layout::BlockBox::Paragraph(p) => self
                    .paragraph_cells
                    .get(&(p.part_id.clone(), p.paragraph_id))
                    .copied(),
                _ => None,
            })
            .unwrap_or(cell.node_id)
    }

    pub(crate) fn begin_block(
        &mut self,
        role: PdfBlockRole,
        start_cmd: usize,
        alt_text: Option<Arc<str>>,
        part: &PartId,
        id: NodeId,
    ) {
        self.begin_scope(role, start_cmd, alt_text);
        if self.artifact_depth == 0
            && id.0 != 0
            && let Some(scope) = self.scope_stack.last_mut()
        {
            scope.source = Some((part.clone(), id));
        }
    }

    pub(crate) fn end_scope(&mut self, role: PdfBlockRole, end_cmd: usize) {
        if role == PdfBlockRole::Artifact {
            if self.artifact_depth == 0 {
                return;
            }
            self.artifact_depth -= 1;
            if self.artifact_depth > 0 {
                return;
            }
        } else if self.artifact_depth > 0 {
            return;
        }
        let Some(open) = self.scope_stack.pop() else {
            return;
        };
        let keep_empty_cell_anchor =
            matches!(open.role, PdfBlockRole::TableCell { .. }) && open.source.is_some();
        if end_cmd <= open.start_cmd && open.children.is_empty() && !keep_empty_cell_anchor {
            return;
        }
        self.push_finished_scope(open, end_cmd);
    }

    fn push_finished_scope(&mut self, open: OpenScope, end_cmd: usize) {
        let node = PdfSemanticNode {
            source: open.source,
            role: open.role,
            start_cmd: open.start_cmd,
            end_cmd,
            alt_text: open.alt_text,
            children: open.children,
        };
        if let Some(parent) = self.scope_stack.last_mut() {
            if parent.children.len() < MAX_BLOCK_TREE_CHILDREN {
                parent.children.push(node);
            }
        } else if self.current.blocks.len() < MAX_BLOCK_TREE_CHILDREN {
            self.current.blocks.push(node);
        }
    }

    pub(crate) fn record_artifact_span(&mut self, start_cmd: usize, end_cmd: usize) {
        if end_cmd <= start_cmd {
            return;
        }
        self.begin_scope(PdfBlockRole::Artifact, start_cmd, None);
        self.end_scope(PdfBlockRole::Artifact, end_cmd);
    }

    pub(crate) fn record_comment_anchors(&mut self, anchors: &[PageCommentAnchor]) {
        self.current.comment_anchors.extend(anchors.iter().cloned());
    }

    pub(crate) fn record_change_bar_rect(&mut self, rect: kurbo::Rect) {
        self.current.change_bar_rects.push(rect);
    }

    pub(crate) fn paragraph_role(&mut self, para: &ParagraphBox) -> PdfBlockRole {
        if let Some(&lvl) = self.toc_headings.get(&para.paragraph_id.0) {
            return PdfBlockRole::Heading(lvl);
        }
        if let Some(elem) = self.find_element(&para.part_id, para.paragraph_id)
            && let Some(lvl) = extract_direct_outline_level(elem)
        {
            return PdfBlockRole::Heading(lvl);
        }
        if let Some(style_id) = para.style_id.as_deref()
            && let Some(lvl) = self.heading_for_style(style_id)
        {
            return PdfBlockRole::Heading(lvl);
        }
        PdfBlockRole::Paragraph
    }

    pub(crate) fn is_table_header_row(&self, part_id: &PartId, row_id: NodeId) -> bool {
        let Some(tr) = self.find_element(part_id, row_id) else {
            return false;
        };
        let Some(tr_pr) = tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("trPr"))
            .map(Arc::as_ref)
        else {
            return false;
        };
        tr_pr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("tblHeader"))
            .any(|el| wml_bool_on(el))
    }

    pub(crate) fn drawing_semantics(
        &self,
        part_id: &PartId,
        drawing_id: NodeId,
    ) -> (PdfBlockRole, Option<Arc<str>>) {
        let Some(elem) = self.find_element(part_id, drawing_id) else {
            return (PdfBlockRole::Figure, None);
        };
        if rocx_store::read_drawing_decorative(elem) {
            (PdfBlockRole::Artifact, None)
        } else {
            (
                PdfBlockRole::Figure,
                extract_drawing_alt_text(elem).map(Arc::from),
            )
        }
    }

    pub(crate) fn record_glyph_run(&mut self, run: &PositionedRun, command_index: usize) {
        let sem = if run.kind == PositionedRunKind::Text && run.synthetic_text().is_none() {
            self.current
                .run_offsets
                .insert(command_index, run.utf16_start);
            self.extract_text_run_semantics(run, command_index)
        } else if let Some(text) = run.synthetic_text().filter(|s| !s.is_empty()) {
            build_synthetic_run_semantics(command_index, text, run.glyphs.len(), run.paragraph_id)
        } else {
            empty_run_semantics(command_index, run.glyphs.len(), Some(run.paragraph_id))
        };
        self.current.run_texts.insert(command_index, sem);
    }

    pub(crate) fn record_single_glyph_from_run(
        &mut self,
        run: &PositionedRun,
        glyph_idx: usize,
        command_index: usize,
    ) {
        let sem = if run.kind == PositionedRunKind::Text && run.synthetic_text().is_none() {
            if let Some(glyph) = run.glyphs.get(glyph_idx) {
                self.current
                    .run_offsets
                    .insert(command_index, glyph.cluster_utf16);
            }
            self.extract_single_glyph_semantics(run, glyph_idx, command_index)
        } else if let Some(text) = run.synthetic_text().filter(|s| !s.is_empty()) {
            let char_ranges: Vec<(usize, usize)> = text
                .char_indices()
                .map(|(i, c)| (i, i + c.len_utf8()))
                .collect();
            if char_ranges.len() == run.glyphs.len()
                && let Some(&(s, e)) = char_ranges.get(glyph_idx)
            {
                let sub = &text[s..e];
                GlyphRunSemantics {
                    command_index,
                    text: Arc::from(sub),
                    glyph_byte_ranges: Box::from([Range {
                        start: 0,
                        end: sub.len(),
                    }]),
                    paragraph_id: (run.paragraph_id.0 != 0).then_some(run.paragraph_id),
                }
            } else if glyph_idx == 0 {
                build_synthetic_run_semantics(command_index, text, 1, run.paragraph_id)
            } else {
                empty_run_semantics(
                    command_index,
                    1,
                    (run.paragraph_id.0 != 0).then_some(run.paragraph_id),
                )
            }
        } else {
            empty_run_semantics(command_index, 1, Some(run.paragraph_id))
        };
        self.current.run_texts.insert(command_index, sem);
    }

    pub(crate) fn record_link_run(
        &mut self,
        run: &PositionedRun,
        is_vertical_flow: bool,
        cmd_start: usize,
        cmd_end: usize,
        line_link_floor: usize,
    ) {
        if run.kind == PositionedRunKind::Hidden || run.width_pt <= 0.0 {
            return;
        }
        let Some(raw_target) = run.hyperlink_target.as_deref() else {
            return;
        };
        let Some((target, is_internal_bookmark)) = validate_link_target(raw_target) else {
            return;
        };

        let Some(rect) = crate::painter::positioned_run_page_rect(run, is_vertical_flow) else {
            return;
        };
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            return;
        }
        let cmd_range = (cmd_end > cmd_start).then_some(cmd_start..cmd_end);

        if self.current.links.len() > line_link_floor
            && let Some(prev) = self.current.links.last_mut()
            && prev.is_internal_bookmark == is_internal_bookmark
            && prev.target.as_ref() == target.as_ref()
            && can_merge_cmd_ranges(&prev.cmd_range, &cmd_range)
        {
            prev.rect = prev.rect.union(rect);
            if let (Some(pr), Some(cr)) = (prev.cmd_range.as_mut(), cmd_range) {
                pr.end = cr.end;
            }
            return;
        }

        self.current.links.push(PdfLinkTarget {
            rect,
            target,
            is_internal_bookmark,
            cmd_range,
        });
    }

    pub(crate) fn link_count(&self) -> usize {
        self.current.links.len()
    }

    fn find_element(&self, part_id: &PartId, node_id: NodeId) -> Option<&'a OoxmlElement> {
        self.part_elements
            .get(part_id)
            .and_then(|map| map.get(&node_id.0).copied())
    }

    fn heading_for_style(&mut self, style_id: &str) -> Option<u8> {
        if let Some(cached) = self.style_headings.get(style_id) {
            return *cached;
        }
        let computed = resolve_style_heading_level(&self.styles_by_id, style_id);
        self.style_headings.insert(style_id.to_owned(), computed);
        computed
    }

    fn ensure_paragraph_text(
        &mut self,
        part_id: &PartId,
        paragraph_id: NodeId,
    ) -> Option<&CachedParagraphText> {
        use std::collections::btree_map::Entry;

        let part_elements = &self.part_elements;
        let text_cache = &mut self.text_cache;
        let mode = self.markup_mode;
        let filter = &self.markup_filter;
        match text_cache.entry((part_id.clone(), paragraph_id.0)) {
            Entry::Occupied(entry) => Some(&*entry.into_mut()),
            Entry::Vacant(slot) => {
                let elem = *part_elements.get(part_id)?.get(&paragraph_id.0)?;
                let text = if matches!(
                    mode,
                    MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup
                ) {
                    project_final_paragraph_text(elem)
                } else {
                    project_paragraph_for_markup_mode(elem, mode, filter).text
                };
                Some(&*slot.insert(CachedParagraphText::from_str(text)))
            }
        }
    }

    fn extract_text_run_semantics(
        &mut self,
        run: &PositionedRun,
        command_index: usize,
    ) -> GlyphRunSemantics {
        let Some(cached) = self.ensure_paragraph_text(&run.part_id, run.paragraph_id) else {
            return empty_run_semantics(command_index, run.glyphs.len(), Some(run.paragraph_id));
        };

        let mut raw_ranges: Vec<Option<(usize, usize)>> = Vec::with_capacity(run.glyphs.len());
        let mut min_b = usize::MAX;
        let mut max_b = 0usize;
        for g in run.glyphs.iter() {
            let mapped = cached.utf16_slice_to_bytes(g.cluster_utf16, g.utf16_len);
            if let Some((s, e)) = mapped {
                min_b = min_b.min(s);
                max_b = max_b.max(e);
            }
            raw_ranges.push(mapped);
        }

        if min_b >= max_b || max_b > cached.text.len() {
            return empty_run_semantics(command_index, run.glyphs.len(), Some(run.paragraph_id));
        }

        // A tab advances layout without emitting a glyph. Include the separator
        // in the following run's ActualText without assigning it to a glyph.
        if cached.text[..min_b].ends_with('\t') {
            min_b -= 1;
        }
        let sliced: Arc<str> = Arc::from(&cached.text[min_b..max_b]);
        let glyph_byte_ranges: Vec<Range<usize>> = raw_ranges
            .into_iter()
            .map(|r| match r {
                Some((s, e)) => (s - min_b)..(e - min_b),
                None => 0..0,
            })
            .collect();

        GlyphRunSemantics {
            command_index,
            text: sliced,
            glyph_byte_ranges: glyph_byte_ranges.into_boxed_slice(),
            paragraph_id: Some(run.paragraph_id),
        }
    }

    fn extract_single_glyph_semantics(
        &mut self,
        run: &PositionedRun,
        glyph_idx: usize,
        command_index: usize,
    ) -> GlyphRunSemantics {
        let Some(g) = run.glyphs.get(glyph_idx) else {
            return empty_run_semantics(command_index, 1, Some(run.paragraph_id));
        };
        let is_dup_cluster = glyph_idx > 0
            && run.glyphs[glyph_idx - 1].cluster_utf16 == g.cluster_utf16
            && run.glyphs[glyph_idx - 1].utf16_len == g.utf16_len;
        if is_dup_cluster {
            return empty_run_semantics(command_index, 1, Some(run.paragraph_id));
        }
        let cluster = g.cluster_utf16;
        let len = g.utf16_len;
        let Some(cached) = self.ensure_paragraph_text(&run.part_id, run.paragraph_id) else {
            return empty_run_semantics(command_index, 1, Some(run.paragraph_id));
        };
        let Some((s, e)) = cached.utf16_slice_to_bytes(cluster, len) else {
            return empty_run_semantics(command_index, 1, Some(run.paragraph_id));
        };
        if s >= e || e > cached.text.len() {
            return empty_run_semantics(command_index, 1, Some(run.paragraph_id));
        }
        let sliced: Arc<str> = Arc::from(&cached.text[s..e]);
        GlyphRunSemantics {
            command_index,
            text: sliced,
            glyph_byte_ranges: Box::from([Range {
                start: 0,
                end: e - s,
            }]),
            paragraph_id: Some(run.paragraph_id),
        }
    }
}

fn build_synthetic_run_semantics(
    command_index: usize,
    text: &str,
    glyph_count: usize,
    paragraph_id: NodeId,
) -> GlyphRunSemantics {
    let para_opt = (paragraph_id.0 != 0).then_some(paragraph_id);
    if glyph_count == 0 || text.is_empty() {
        return empty_run_semantics(command_index, glyph_count, para_opt);
    }
    let char_ranges: Vec<Range<usize>> = text
        .char_indices()
        .map(|(idx, ch)| idx..(idx + ch.len_utf8()))
        .collect();
    let ranges = if char_ranges.len() == glyph_count {
        char_ranges
    } else {
        let mut r = Vec::with_capacity(glyph_count);
        r.push(0..text.len());
        for _ in 1..glyph_count {
            r.push(text.len()..text.len());
        }
        r
    };
    GlyphRunSemantics {
        command_index,
        text: Arc::from(text),
        glyph_byte_ranges: ranges.into_boxed_slice(),
        paragraph_id: para_opt,
    }
}

fn empty_run_semantics(
    command_index: usize,
    glyph_count: usize,
    paragraph_id: Option<NodeId>,
) -> GlyphRunSemantics {
    GlyphRunSemantics {
        command_index,
        text: Arc::from(""),
        glyph_byte_ranges: vec![0..0; glyph_count].into_boxed_slice(),
        paragraph_id,
    }
}

fn index_part_elements(root: &OoxmlElement) -> BTreeMap<u64, &OoxmlElement> {
    let mut map = BTreeMap::new();
    // The parser bounds the part. Keep only semantic targets and one iterator
    // per level, so long runs of unrelated nodes cannot hide later paragraphs.
    let mut stack = Vec::new();
    let mut next = Some(root);
    while let Some(elem) = next {
        if matches!(
            elem.local_name.as_ref(),
            "p" | "tr" | "drawing" | "pict" | "object" | "wsp" | "contentPart" | "pic"
        ) {
            map.insert(elem.id.0, elem);
        }
        if !elem.children.is_empty() {
            stack.push(elem.children.iter());
        }
        next = None;
        while let Some(siblings) = stack.last_mut() {
            if let Some(child) = siblings.find_map(OoxmlNode::as_element) {
                next = Some(child.as_ref());
                break;
            }
            stack.pop();
        }
    }
    map
}

fn extract_direct_outline_level(para: &OoxmlElement) -> Option<u8> {
    let p_pr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))?;
    let ol = p_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("outlineLvl"))?;
    let lvl = ol.wml_attr("val")?.trim().parse::<u8>().ok()?;
    outline_lvl_to_heading(lvl)
}

fn resolve_style_heading_level(
    styles_by_id: &BTreeMap<String, StyleDefinition>,
    style_id: &str,
) -> Option<u8> {
    let mut chain = Vec::new();
    let mut visited = BTreeSet::new();
    let mut current = Some(style_id);
    while let Some(id) = current {
        if chain.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(id) {
            break;
        }
        let def = styles_by_id.get(id).or_else(|| {
            styles_by_id
                .values()
                .find(|candidate| candidate.style_id.eq_ignore_ascii_case(id))
        });
        let Some(def) = def else {
            break;
        };
        chain.push(def);
        current = def.based_on.as_deref();
    }

    for def in &chain {
        if let Some(prop) = def.p_pr.iter().find(|p| p.local_name == "outlineLvl")
            && let Some(val) = prop.attributes.get("val")
            && let Ok(lvl) = val.trim().parse::<u8>()
        {
            return outline_lvl_to_heading(lvl);
        }
    }

    for def in &chain {
        if let Some(lvl) = heading_level_from_style_label(&def.style_id)
            .or_else(|| heading_level_from_style_label(&def.name))
        {
            return Some(lvl);
        }
    }

    heading_level_from_style_label(style_id)
}

fn outline_lvl_to_heading(lvl: u8) -> Option<u8> {
    if lvl >= 9 {
        None
    } else {
        Some((lvl + 1).clamp(1, 6))
    }
}

/// Extracts a `1..=6` heading level from a Word style ID or display name (e.g. `"Heading1"`, `"heading 2"`).
#[must_use]
pub fn heading_level_from_style_label(label: &str) -> Option<u8> {
    let trimmed = label.trim();
    if trimmed.len() <= 7 || !trimmed.as_bytes()[..7].eq_ignore_ascii_case(b"heading") {
        return None;
    }
    let suffix = trimmed[7..].trim();
    if suffix.is_empty() {
        return None;
    }
    let n = suffix.parse::<u8>().ok()?;
    (1..=6).contains(&n).then_some(n)
}

fn wml_bool_on(elem: &OoxmlElement) -> bool {
    let Some(val) = elem.wml_attr("val") else {
        return true;
    };
    let trimmed = val.trim();
    !(trimmed == "0"
        || trimmed.eq_ignore_ascii_case("false")
        || trimmed.eq_ignore_ascii_case("off"))
}

fn extract_drawing_alt_text(root: &OoxmlElement) -> Option<String> {
    for tag in ["docPr", "cNvPr"] {
        if let Some(pr) = find_descendant_local(root, tag) {
            for attr_name in ["descr", "title"] {
                if let Some(val) = pr
                    .attributes
                    .iter()
                    .find(|a| a.local_name.as_ref() == attr_name)
                    .map(|a| a.value.trim())
                    .filter(|s| !s.is_empty())
                {
                    return Some(val.to_owned());
                }
            }
        }
    }
    None
}

fn find_descendant_local<'a>(root: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            return None;
        }
        if el.local_name.as_ref() == local {
            return Some(el);
        }
        for child in el.children.iter().rev() {
            if let Some(child_el) = child.as_element() {
                stack.push(child_el.as_ref());
            }
        }
    }
    None
}

fn validate_link_target(raw: &str) -> Option<(Arc<str>, bool)> {
    let trimmed = raw.trim();
    if let Some(anchor) = trimmed.strip_prefix('#') {
        if anchor.is_empty() {
            return None;
        }
        return Some((Arc::from(trimmed), true));
    }
    sanitize_hyperlink_url(trimmed).map(|safe| (Arc::from(safe), false))
}

fn can_merge_cmd_ranges(prev: &Option<Range<usize>>, next: &Option<Range<usize>>) -> bool {
    match (prev, next) {
        (Some(p), Some(n)) => p.end == n.start,
        _ => false,
    }
}

#[cfg(test)]
mod tests;
