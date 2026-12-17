use super::{
    A11yBlockNode, A11yImageSummary, A11yLinkSummary, A11yListItem, A11yTableCell, A11yTableRow,
    A11yTextRunSummary, AnchorPlacement, BTreeMap, BTreeSet, BlockBox, Bounds, DocumentLayout,
    EditorSession, InlineSpacerKind, NodeId, OoxmlElement, PageLayout, ParagraphBox, Pixels,
    PositionedRunKind, ProjectionViewport, StyleDefinition, TableBox, element_contains_node_id,
    extract_direct_outline_level, extract_drawing_alt_or_name, extract_run_link_text,
    find_element_in_part, list_styles, paragraph_list_group_key, point, px,
    read_drawing_decorative, resolve_style_heading_level, size, union_bounds_opt,
};

pub(super) struct SnapshotCollector<'a> {
    pub(super) session: &'a EditorSession,
    pub(super) viewport: ProjectionViewport<'a>,
    pub(super) toc_headings: BTreeMap<NodeId, u8>,
    pub(super) styles_by_id: BTreeMap<String, StyleDefinition>,
    pub(super) runs: Vec<A11yTextRunSummary>,
}

impl<'a> SnapshotCollector<'a> {
    pub(super) fn new(
        session: &'a EditorSession,
        layout: &DocumentLayout,
        viewport: ProjectionViewport<'a>,
    ) -> Self {
        let mut toc_headings = BTreeMap::new();
        for entry in layout.toc_entries.iter() {
            if entry.tc_identifier.is_none() && (1..=9).contains(&entry.level) {
                toc_headings
                    .entry(entry.target_paragraph_id)
                    .or_insert_with(|| entry.level.clamp(1, 6));
            }
        }
        let styles_by_id = list_styles(session.package())
            .into_iter()
            .map(|def| (def.style_id.clone(), def))
            .collect();
        Self {
            session,
            viewport,
            toc_headings,
            styles_by_id,
            runs: Vec::new(),
        }
    }

    pub(super) fn map_rect(&self, page_index: usize, rect: kurbo::Rect) -> Option<Bounds<Pixels>> {
        let geom = self.viewport.geometry?;
        let page = geom.page_screen_rect(page_index)?;
        let x0 = self.viewport.origin_px.0 + page.screen_x_px + rect.x0 * geom.zoom;
        let y0 = self.viewport.origin_px.1
            + page.screen_y_px
            + (rect.y0 - page.visible_y_min_pt) * geom.zoom;
        let w = (rect.width() * geom.zoom).max(1.0);
        let h = (rect.height() * geom.zoom).max(1.0);
        Some(Bounds {
            origin: point(px(x0 as f32), px(y0 as f32)),
            size: size(px(w as f32), px(h as f32)),
        })
    }

    pub(super) fn heading_level(&self, para: &ParagraphBox, elem: &OoxmlElement) -> Option<u8> {
        if let Some(&lvl) = self.toc_headings.get(&para.paragraph_id) {
            return Some(lvl);
        }
        if let Some(lvl) = extract_direct_outline_level(elem) {
            return Some(lvl);
        }
        para.style_id
            .as_deref()
            .and_then(|sid| resolve_style_heading_level(&self.styles_by_id, sid))
    }

    pub(super) fn collect_page(&mut self, page: &PageLayout) -> Vec<A11yBlockNode> {
        let mut out = Vec::new();
        for hf in page.headers.iter() {
            out.extend(self.collect_blocks(page, &hf.blocks));
        }
        for col in page.columns.iter() {
            out.extend(self.collect_blocks(page, &col.blocks));
        }
        out.extend(self.collect_blocks(page, &page.footnotes));
        out.extend(self.collect_blocks(page, &page.endnotes));
        for hf in page.footers.iter() {
            out.extend(self.collect_blocks(page, &hf.blocks));
        }
        out
    }

    pub(super) fn collect_blocks(
        &mut self,
        page: &PageLayout,
        blocks: &[BlockBox],
    ) -> Vec<A11yBlockNode> {
        let mut nodes = Vec::new();
        let mut active_list_key: Option<String> = None;
        for block in blocks {
            match block {
                BlockBox::Paragraph(para) => {
                    self.push_paragraph_block(page, para, &mut active_list_key, &mut nodes);
                }
                BlockBox::Table(table) => {
                    active_list_key = None;
                    nodes.push(self.collect_table(page, table));
                }
                BlockBox::SubDocument(_) => {
                    active_list_key = None;
                }
            }
        }
        nodes
    }

    pub(super) fn push_paragraph_block(
        &mut self,
        page: &PageLayout,
        para: &ParagraphBox,
        active_list_key: &mut Option<String>,
        nodes: &mut Vec<A11yBlockNode>,
    ) {
        let Some(part) = self.session.package().part(&para.part_id) else {
            return;
        };
        let Some(elem) = find_element_in_part(part, para.paragraph_id) else {
            return;
        };
        let utf8_text = self.session.project_paragraph_text(elem);
        let character_lengths: Vec<u8> = utf8_text.chars().map(|ch| ch.len_utf8() as u8).collect();
        let bounds_px = self.map_rect(page.page_index, para.rect);
        let run_index = self.runs.len();
        self.runs.push(A11yTextRunSummary {
            page_index: page.page_index,
            paragraph_id: para.paragraph_id,
            part_id: para.part_id.clone(),
            utf8_text: utf8_text.clone(),
            utf16_len: para.utf16_len,
            character_lengths,
            bounds_px,
        });

        if let Some(level) = self.heading_level(para, elem) {
            *active_list_key = None;
            nodes.push(A11yBlockNode::Heading { level, run_index });
            return;
        }
        if let Some(list_key) = paragraph_list_group_key(para, elem) {
            let item = A11yListItem {
                run_index,
                bounds_px,
            };
            if active_list_key.as_deref() == Some(list_key.as_str())
                && let Some(A11yBlockNode::List { items }) = nodes.last_mut()
            {
                items.push(item);
            } else {
                *active_list_key = Some(list_key);
                nodes.push(A11yBlockNode::List { items: vec![item] });
            }
            return;
        }
        *active_list_key = None;
        let links = self.collect_paragraph_links(page.page_index, para, &utf8_text);
        let images = self.collect_paragraph_images(page, para, elem);
        nodes.push(A11yBlockNode::Paragraph {
            run_index,
            links,
            images,
        });
    }

    pub(super) fn collect_table(&mut self, page: &PageLayout, table: &TableBox) -> A11yBlockNode {
        let mut rows = Vec::with_capacity(table.rows.len());
        let mut max_cols = 0usize;
        for (row_index, row) in table.rows.iter().enumerate() {
            let mut cells = Vec::with_capacity(row.cells.len());
            for cell in row.cells.iter() {
                let col_span = cell.grid_span.max(1);
                let row_span = cell.row_span.max(1);
                max_cols = max_cols.max(cell.col_index.saturating_add(col_span));
                let blocks = self.collect_blocks(page, &cell.blocks);
                cells.push(A11yTableCell {
                    row_index,
                    col_index: cell.col_index,
                    row_span,
                    col_span,
                    bounds_px: self.map_rect(page.page_index, cell.rect),
                    blocks,
                });
            }
            rows.push(A11yTableRow {
                row_index,
                bounds_px: self.map_rect(page.page_index, row.rect),
                cells,
            });
        }
        A11yBlockNode::Table {
            row_count: rows.len(),
            col_count: max_cols,
            rows,
        }
    }

    pub(super) fn collect_paragraph_links(
        &self,
        page_index: usize,
        para: &ParagraphBox,
        utf8_text: &str,
    ) -> Vec<A11yLinkSummary> {
        let mut links: Vec<A11yLinkSummary> = Vec::new();
        for line in para.lines.iter() {
            for run in line.runs.iter() {
                if run.kind == PositionedRunKind::Hidden || run.width_pt <= 0.0 {
                    continue;
                }
                let Some(url) = run.hyperlink_target.as_deref().map(String::as_str) else {
                    continue;
                };
                let label = extract_run_link_text(run, utf8_text);
                let run_rect = kurbo::Rect::new(
                    run.x_pt,
                    run.baseline_y_pt - run.ascent_pt,
                    run.x_pt + run.width_pt,
                    run.baseline_y_pt + run.descent_pt,
                );
                let bounds_px = self.map_rect(page_index, run_rect);
                if let Some(prev) = links.last_mut()
                    && prev.url == url
                {
                    prev.label.push_str(&label);
                    prev.bounds_px = union_bounds_opt(prev.bounds_px, bounds_px);
                } else {
                    links.push(A11yLinkSummary {
                        label: if label.is_empty() {
                            url.to_owned()
                        } else {
                            label
                        },
                        url: url.to_owned(),
                        bounds_px,
                    });
                }
            }
        }
        links
    }

    pub(super) fn collect_paragraph_images(
        &self,
        page: &PageLayout,
        para: &ParagraphBox,
        para_elem: &OoxmlElement,
    ) -> Vec<A11yImageSummary> {
        let Some(part) = self.session.package().part(&para.part_id) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen_drawings = BTreeSet::new();

        for line in para.lines.iter() {
            for spacer in line.spacers.iter() {
                if let InlineSpacerKind::InlineDrawing(Some(drawing)) = &spacer.kind {
                    seen_drawings.insert(drawing.node_id);
                    if let Some(img) = self.project_drawing_image(
                        part,
                        drawing.node_id,
                        page.page_index,
                        drawing.rect,
                    ) {
                        out.push(img);
                    }
                }
            }
        }

        for anchor in page.floating_anchors.iter() {
            let Some(img) = self.project_anchor_if_owned(
                part,
                para,
                para_elem,
                page.page_index,
                anchor,
                &seen_drawings,
            ) else {
                continue;
            };
            out.push(img);
        }
        out
    }

    pub(super) fn project_anchor_if_owned(
        &self,
        part: &rocx_store::OoxmlPart,
        para: &ParagraphBox,
        para_elem: &OoxmlElement,
        page_index: usize,
        anchor: &AnchorPlacement,
        seen_drawings: &BTreeSet<NodeId>,
    ) -> Option<A11yImageSummary> {
        let drawing = anchor.drawing.as_ref()?;
        if drawing.part_id != para.part_id
            || seen_drawings.contains(&drawing.node_id)
            || !element_contains_node_id(para_elem, drawing.node_id)
        {
            return None;
        }
        self.project_drawing_image(part, drawing.node_id, page_index, anchor.rect)
    }

    pub(super) fn project_drawing_image(
        &self,
        part: &rocx_store::OoxmlPart,
        drawing_id: NodeId,
        page_index: usize,
        rect: kurbo::Rect,
    ) -> Option<A11yImageSummary> {
        let elem = find_element_in_part(part, drawing_id)?;
        if read_drawing_decorative(elem) {
            return None;
        }
        let alt_text = extract_drawing_alt_or_name(elem).unwrap_or_default();
        Some(A11yImageSummary {
            alt_text,
            decorative: false,
            bounds_px: self.map_rect(page_index, rect),
        })
    }
}
