//! Recover logical reading order from tagged PDF. The structure tree orders
//! content; only the interpreter supplies visible text, styles and images.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use hayro_syntax::Pdf;
use hayro_syntax::object::{Dict, MaybeRef, Name, Object, ObjectIdentifier};
use rocx_paint_ir::Rgba8;

use super::collector::ExtractedPage;
use super::structure::{
    DocBlock, DocImage, DocParagraph, DocTable, DocTableCell, DocTableRow, StructuredDocument,
    append_span_to_runs, empty_doc_paragraph,
};
use crate::CancellationToken;
use crate::limits::MAX_PDF_TABLE_GRID;

// Tags are optional. If a tree exceeds these bounds, keep the geometry.
const MAX_STRUCTURE_DEPTH: usize = 48;
pub(super) const MAX_STRUCTURE_NODES: usize = 1_000_000;

enum Item {
    Span(usize),
    Space,
    Image(usize),
}

#[derive(Default)]
pub(crate) struct PageMarks {
    content: BTreeMap<u32, Range<usize>>,
    items: Vec<Item>,
    active: bool,
    invalid: bool,
    covered: usize,
    pub(super) remaining_items: usize,
    pub(super) underlined: Vec<bool>,
}

impl PageMarks {
    // Bound the document-wide index even when an empty tagged form is
    // repeated many times and consumes no glyph or image budget.
    fn reserve_item(&mut self) -> bool {
        self.invalid |= self.remaining_items == 0;
        if self.invalid {
            return false;
        }
        self.remaining_items -= 1;
        true
    }

    pub(super) fn start(&mut self) -> usize {
        // Form XObjects can have independent MCID namespaces.
        self.invalid |= self.active;
        self.active = true;
        self.items.len()
    }

    pub(super) fn span(&mut self, index: usize) {
        if self.active && self.reserve_item() {
            self.covered += 1;
            self.items.push(Item::Span(index));
        }
    }

    pub(super) fn image(&mut self, index: usize) {
        if self.active && self.reserve_item() {
            self.covered += 1;
            self.items.push(Item::Image(index));
        }
    }

    pub(super) fn space(&mut self) {
        if self.active && self.reserve_item() {
            self.items.push(Item::Space);
        }
    }

    pub(super) fn finish(&mut self, id: u32, start: usize) {
        self.active = false;
        // Keep even empty ranges so missing and duplicate /K references
        // can be distinguished from marked decorations.
        if self.reserve_item() {
            self.invalid |= self.content.insert(id, start..self.items.len()).is_some();
        }
    }
}

struct Reader<'a> {
    pdf: &'a Pdf,
    marks: BTreeMap<ObjectIdentifier, (ExtractedPage, PageMarks)>,
    cancel: &'a CancellationToken,
    remaining: usize,
    visited: BTreeSet<ObjectIdentifier>,
    blocks: Vec<DocBlock>,
    paragraph: Option<DocParagraph>,
    table: Option<DocTable>,
    row: Option<DocTableRow>,
    cell: Option<DocTableCell>,
    cell_left: f64,
    cell_right: f64,
}

/// Only commit a fully mapped tree. Unsupported roles, malformed references
/// and partial tagging fall back to the existing geometric reconstruction.
pub(super) fn read_blocks(
    pdf: &Pdf,
    pages: Vec<ExtractedPage>,
    marks: Vec<PageMarks>,
    cancel: &CancellationToken,
) -> Option<Vec<DocBlock>> {
    let catalog = pdf.xref().get::<Dict<'_>>(pdf.xref().root_id())?;
    let root = catalog.get::<Dict<'_>>(b"StructTreeRoot")?;
    let mut by_page = BTreeMap::new();
    for ((page, extracted), mark) in pdf.pages().iter().zip(pages).zip(marks) {
        if mark.invalid
            || mark.active
            || mark.covered != extracted.spans.len() + extracted.images.len()
        {
            return None;
        }
        if by_page
            .insert(page.raw().obj_id()?, (extracted, mark))
            .is_some()
        {
            return None;
        }
    }
    let mut reader = Reader {
        pdf,
        marks: by_page,
        cancel,
        remaining: MAX_STRUCTURE_NODES,
        visited: BTreeSet::new(),
        blocks: Vec::new(),
        paragraph: None,
        table: None,
        row: None,
        cell: None,
        cell_left: f64::INFINITY,
        cell_right: f64::NEG_INFINITY,
    };
    reader.walk(root.get_raw(b"K")?, None, 0)?;
    if reader.blocks.is_empty() || reader.marks.values().any(|(_, m)| !m.content.is_empty()) {
        return None;
    }
    Some(reader.blocks)
}

/// Keep inferred margins, warning diagnostics, paragraph formatting and
/// ruled grids wherever the logical and geometric blocks agree. In particular,
/// empty continuation cells in a vertical merge may have no marked content.
pub(super) fn apply_reading_order(doc: &mut StructuredDocument, mut blocks: Vec<DocBlock>) {
    let mut tables = doc.blocks.iter_mut().filter_map(|block| match block {
        DocBlock::Table(table) => Some(table),
        _ => None,
    });
    for block in &mut blocks {
        if let DocBlock::Table(table) = block
            && let Some(grid) = tables.next()
            && table_text(grid) == table_text(table)
        {
            std::mem::swap(table, grid);
        }
    }
    for (logical, geometric) in blocks.iter_mut().zip(&mut doc.blocks) {
        if let (DocBlock::Paragraph(para), DocBlock::Paragraph(layout)) = (logical, geometric)
            && paragraph_text(para) == paragraph_text(layout)
        {
            layout.heading_level = para.heading_level;
            std::mem::swap(&mut layout.runs, &mut para.runs);
            std::mem::swap(para, layout);
        }
    }
    doc.blocks = blocks;
}

fn paragraph_text(p: &DocParagraph) -> String {
    p.runs.iter().map(|run| run.text.as_str()).collect()
}

fn table_text(table: &DocTable) -> Vec<Vec<String>> {
    table
        .rows
        .iter()
        .flat_map(|row| &row.cells)
        .map(|cell| {
            cell.paragraphs
                .iter()
                .map(paragraph_text)
                .filter(|s| !s.trim().is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|cell| !cell.is_empty())
        .collect()
}

impl Reader<'_> {
    fn walk(
        &mut self,
        kid: MaybeRef<Object<'_>>,
        page: Option<ObjectIdentifier>,
        depth: usize,
    ) -> Option<()> {
        self.remaining = self.remaining.checked_sub(1)?;
        if depth > MAX_STRUCTURE_DEPTH
            || (self.remaining.is_multiple_of(1024) && self.cancel.check().is_err())
        {
            return None;
        }
        // Only indirect children have an independent object identity. A
        // direct /MCR dictionary can share its parent's parsing context.
        let obj = match kid {
            MaybeRef::NotRef(obj) => obj,
            MaybeRef::Ref(reference) => {
                let id = ObjectIdentifier::from(reference);
                if !self.visited.insert(id) {
                    return None;
                }
                self.pdf.xref().get(id)?
            }
        };
        match obj {
            Object::Array(array) => {
                for kid in array.raw_iter() {
                    self.walk(kid, page, depth + 1)?;
                }
                Some(())
            }
            Object::Dict(dict) => {
                let page = dict.get_ref(b"Pg").map(ObjectIdentifier::from).or(page);
                match dict.get::<Name<'_>>(b"Type").as_deref() {
                    Some(b"MCR") if dict.get_ref(b"Stm").is_none() => {
                        self.content(page?, dict.get(b"MCID")?)
                    }
                    Some(b"OBJR") => Some(()),
                    _ => {
                        let role = dict.get::<Name<'_>>(b"S")?;
                        self.begin(&role)?;
                        self.walk(dict.get_raw(b"K")?, page, depth + 1)?;
                        self.end(&role)
                    }
                }
            }
            _ => self.content(page?, u32::try_from(obj).ok()?),
        }
    }

    fn begin(&mut self, role: &[u8]) -> Option<()> {
        match role {
            b"Document" | b"Part" | b"Sect" | b"Div" | b"Link" | b"Span" | b"Figure" | b"THead"
            | b"TBody" | b"TFoot" => {}
            b"Table" if self.table.is_none() && self.paragraph.is_none() => {
                self.table = Some(DocTable {
                    ruled: false,
                    indent_left_pt: 0.0,
                    border_color: Rgba8::BLACK,
                    col_widths_pt: Vec::new(),
                    rows: Vec::new(),
                });
            }
            b"TR" if self.table.is_some() && self.row.is_none() => {
                self.row = Some(DocTableRow { cells: Vec::new() });
            }
            b"TD" | b"TH" if self.row.is_some() && self.cell.is_none() => {
                self.cell = Some(DocTableCell {
                    top_border: None,
                    bottom_border: None,
                    col_span: 1,
                    v_merge: None,
                    paragraphs: Vec::new(),
                });
                self.cell_left = f64::INFINITY;
                self.cell_right = f64::NEG_INFINITY;
            }
            b"P" | [b'H', b'1'..=b'6']
                if self.paragraph.is_none() && (self.table.is_none() || self.cell.is_some()) =>
            {
                let mut paragraph = empty_doc_paragraph();
                paragraph.heading_level = role.get(1).map(|d| d - b'0');
                self.paragraph = Some(paragraph);
            }
            _ => return None,
        }
        Some(())
    }

    fn end(&mut self, role: &[u8]) -> Option<()> {
        match role {
            b"P" | [b'H', b'1'..=b'6'] => {
                let paragraph = self.paragraph.take()?;
                if !paragraph.runs.is_empty() {
                    if let Some(cell) = &mut self.cell {
                        cell.paragraphs.push(paragraph);
                    } else {
                        self.blocks.push(DocBlock::Paragraph(paragraph));
                    }
                }
            }
            b"TD" | b"TH" => {
                let row = self.row.as_mut()?;
                let widths = &mut self.table.as_mut()?.col_widths_pt;
                let col = row.cells.len();
                if col >= super::tables::MAX_PDF_TABLE_COLS {
                    return None;
                }
                let width = (self.cell_right - self.cell_left + 12.0).max(12.0);
                if col == widths.len() {
                    widths.push(width);
                } else {
                    widths[col] = widths[col].max(width);
                }
                row.cells.push(self.cell.take()?);
            }
            b"TR" => {
                let table = self.table.as_mut()?;
                if self.row.as_ref()?.cells.is_empty()
                    || (table.rows.len() + 1) * table.col_widths_pt.len() > MAX_PDF_TABLE_GRID
                {
                    return None;
                }
                table.rows.push(self.row.take()?);
            }
            b"Table" => {
                let table = self.table.take()?;
                if table.rows.is_empty() {
                    return None;
                }
                self.blocks.push(DocBlock::Table(table));
            }
            _ => {}
        }
        Some(())
    }

    fn content(&mut self, id: ObjectIdentifier, mcid: u32) -> Option<()> {
        let (page, marks) = self.marks.get_mut(&id)?;
        let range = marks.content.remove(&mcid)?;
        for item in &marks.items[range] {
            match *item {
                Item::Image(i) => {
                    let img = &mut page.images[i];
                    self.blocks.push(DocBlock::Image(DocImage {
                        width_pt: (img.x1 - img.x0).max(1.0),
                        height_pt: (img.y1 - img.y0).max(1.0),
                        width_px: img.width_px,
                        height_px: img.height_px,
                        png_bytes: std::mem::take(&mut img.png_bytes),
                    }));
                }
                Item::Space => {
                    if let Some(last) = self.paragraph.as_mut()?.runs.last_mut()
                        && !last.text.ends_with(char::is_whitespace)
                    {
                        last.text.push(' ');
                    }
                }
                Item::Span(i) => {
                    let span = &page.spans[i];
                    let paragraph = self.paragraph.as_mut()?;
                    if self.cell.is_some() {
                        self.cell_left = self.cell_left.min(span.x0);
                        self.cell_right = self.cell_right.max(span.x1);
                    }
                    append_span_to_runs(
                        &mut paragraph.runs,
                        span,
                        *marks.underlined.get(i)?,
                        false,
                    );
                    // The geometric fallback annotates terminal hyphens with
                    // a space. Tagged text already has its own space events.
                    if !span.from_actual_text && span.followed_by_space && span.text.ends_with(' ')
                    {
                        paragraph.runs.last_mut()?.text.pop();
                    }
                }
            }
        }
        Some(())
    }
}
