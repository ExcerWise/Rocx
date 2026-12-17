use super::{
    A11yBlockNode, A11yDocumentSnapshot, A11yImageSummary, A11yLinkSummary, A11yListItem,
    A11ySubtreeSink, A11yTableRow, AccessKitNodeId, Action, Bounds, Node, Pixels, Role,
    union_bounds_opt,
};

pub(super) struct A11yTreeEmitter<'a, S: A11ySubtreeSink> {
    pub(super) snapshot: &'a A11yDocumentSnapshot,
    pub(super) scale: f64,
    pub(super) sink: &'a mut S,
    pub(super) next_seq: usize,
    pub(super) text_run_ids: Vec<Option<AccessKitNodeId>>,
}

impl<S: A11ySubtreeSink> A11yTreeEmitter<'_, S> {
    pub(super) fn alloc_id(&mut self, tag: &'static str) -> AccessKitNodeId {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.sink.synthetic_node_id((tag, seq))
    }

    pub(super) fn set_node_bounds(&self, node: &mut Node, bounds: Option<Bounds<Pixels>>) {
        let Some(b) = bounds else {
            return;
        };
        node.set_bounds(accesskit::Rect {
            x0: f64::from(f32::from(b.origin.x)) * self.scale,
            y0: f64::from(f32::from(b.origin.y)) * self.scale,
            x1: f64::from(f32::from(b.origin.x + b.size.width)) * self.scale,
            y1: f64::from(f32::from(b.origin.y + b.size.height)) * self.scale,
        });
    }

    pub(super) fn emit_block_list(&mut self, blocks: &[A11yBlockNode]) -> Vec<AccessKitNodeId> {
        let mut ids = Vec::with_capacity(blocks.len());
        for block in blocks {
            let id = match block {
                A11yBlockNode::Heading { level, run_index } => {
                    self.emit_heading(*level, *run_index)
                }
                A11yBlockNode::List { items } => self.emit_list(items),
                A11yBlockNode::Table {
                    row_count,
                    col_count,
                    rows,
                } => self.emit_table(*row_count, *col_count, rows),
                A11yBlockNode::Paragraph {
                    run_index,
                    links,
                    images,
                } => self.emit_paragraph(*run_index, links, images),
            };
            ids.push(id);
        }
        ids
    }

    pub(super) fn emit_text_run(&mut self, run_index: usize) -> Option<AccessKitNodeId> {
        if let Some(existing) = self.text_run_ids.get(run_index).copied().flatten() {
            return Some(existing);
        }
        let run = self.snapshot.runs.get(run_index)?;
        let id = self.sink.synthetic_node_id(("text_run", run_index));
        let mut node = Node::new(Role::TextRun);
        node.set_value(run.utf8_text.clone());
        node.set_character_lengths(run.character_lengths.clone());
        self.set_node_bounds(&mut node, run.bounds_px);
        if self.sink.push_child(id, node) {
            if let Some(slot) = self.text_run_ids.get_mut(run_index) {
                *slot = Some(id);
            }
            Some(id)
        } else {
            None
        }
    }

    pub(super) fn emit_heading(&mut self, level: u8, run_index: usize) -> AccessKitNodeId {
        let mut children = Vec::new();
        if let Some(run_id) = self.emit_text_run(run_index) {
            children.push(run_id);
        }
        let id = self.alloc_id("heading");
        let mut node = Node::new(Role::Heading);
        node.set_level(usize::from(level.clamp(1, 6)));
        let bounds = self.snapshot.runs.get(run_index).and_then(|r| r.bounds_px);
        self.set_node_bounds(&mut node, bounds);
        node.set_children(children);
        self.sink.push_child(id, node);
        id
    }

    pub(super) fn emit_list(&mut self, items: &[A11yListItem]) -> AccessKitNodeId {
        let mut item_ids = Vec::with_capacity(items.len());
        let mut list_bounds: Option<Bounds<Pixels>> = None;
        for item in items {
            let mut children = Vec::new();
            if let Some(run_id) = self.emit_text_run(item.run_index) {
                children.push(run_id);
            }
            let item_id = self.alloc_id("list_item");
            let mut item_node = Node::new(Role::ListItem);
            self.set_node_bounds(&mut item_node, item.bounds_px);
            list_bounds = union_bounds_opt(list_bounds, item.bounds_px);
            item_node.set_children(children);
            self.sink.push_child(item_id, item_node);
            item_ids.push(item_id);
        }
        let list_id = self.alloc_id("list");
        let mut list_node = Node::new(Role::List);
        self.set_node_bounds(&mut list_node, list_bounds);
        list_node.set_children(item_ids);
        self.sink.push_child(list_id, list_node);
        list_id
    }

    pub(super) fn emit_table(
        &mut self,
        row_count: usize,
        col_count: usize,
        rows: &[A11yTableRow],
    ) -> AccessKitNodeId {
        let mut row_ids = Vec::with_capacity(rows.len());
        let mut table_bounds: Option<Bounds<Pixels>> = None;
        for row in rows {
            let mut cell_ids = Vec::with_capacity(row.cells.len());
            for cell in &row.cells {
                let cell_children = self.emit_block_list(&cell.blocks);
                let cell_id = self.alloc_id("table_cell");
                let mut cell_node = Node::new(Role::Cell);
                cell_node.set_row_index(cell.row_index);
                cell_node.set_column_index(cell.col_index);
                if cell.row_span > 1 {
                    cell_node.set_row_span(cell.row_span);
                }
                if cell.col_span > 1 {
                    cell_node.set_column_span(cell.col_span);
                }
                self.set_node_bounds(&mut cell_node, cell.bounds_px);
                cell_node.set_children(cell_children);
                self.sink.push_child(cell_id, cell_node);
                cell_ids.push(cell_id);
            }
            let row_id = self.alloc_id("table_row");
            let mut row_node = Node::new(Role::Row);
            row_node.set_row_index(row.row_index);
            self.set_node_bounds(&mut row_node, row.bounds_px);
            table_bounds = union_bounds_opt(table_bounds, row.bounds_px);
            row_node.set_children(cell_ids);
            self.sink.push_child(row_id, row_node);
            row_ids.push(row_id);
        }
        let table_id = self.alloc_id("table");
        let mut table_node = Node::new(Role::Table);
        table_node.set_row_count(row_count);
        table_node.set_column_count(col_count);
        self.set_node_bounds(&mut table_node, table_bounds);
        table_node.set_children(row_ids);
        self.sink.push_child(table_id, table_node);
        table_id
    }

    pub(super) fn emit_paragraph(
        &mut self,
        run_index: usize,
        links: &[A11yLinkSummary],
        images: &[A11yImageSummary],
    ) -> AccessKitNodeId {
        let mut children = Vec::new();
        if let Some(run_id) = self.emit_text_run(run_index) {
            children.push(run_id);
        }
        for link in links {
            let link_id = self.alloc_id("link");
            let mut link_node = Node::new(Role::Link);
            link_node.set_label(link.label.clone());
            link_node.set_url(link.url.clone());
            link_node.add_action(Action::Click);
            self.set_node_bounds(&mut link_node, link.bounds_px);
            self.sink.push_child(link_id, link_node);
            children.push(link_id);
        }
        for img in images {
            if img.decorative {
                continue;
            }
            let img_id = self.alloc_id("image");
            let mut img_node = Node::new(Role::Image);
            img_node.set_label(img.alt_text.clone());
            self.set_node_bounds(&mut img_node, img.bounds_px);
            self.sink.push_child(img_id, img_node);
            children.push(img_id);
        }
        let para_id = self.alloc_id("paragraph");
        let mut para_node = Node::new(Role::Paragraph);
        let bounds = self.snapshot.runs.get(run_index).and_then(|r| r.bounds_px);
        self.set_node_bounds(&mut para_node, bounds);
        para_node.set_children(children);
        self.sink.push_child(para_id, para_node);
        para_id
    }
}
