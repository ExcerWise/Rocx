#![forbid(unsafe_code)]

//! Bounded rich clipboard codecs (Word HTML, OOXML fragment, PNG image, plain text).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use quick_xml::XmlVersion;
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use rocx_contracts::{
    MarkupFilter, MarkupViewMode, NodeId, PartId, ResourceLimits, sanitize_hyperlink_url,
};
use rocx_layout::CaretPosition;
use rocx_paint_ir::images::decode_raster_image;
use rocx_review::{TrackedAuthoringConfig, TrackedAuthoringEngine};
use rocx_store::ops::{MAX_PAGE_SIZE_TWIPS, find_element_in_part};
use rocx_store::xml::{RawXmlElement, RawXmlNode, read_xml_bounded};
use rocx_store::{
    ACCEPTED_RUN_PROPERTIES, EmbeddedObjectKind, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, OoxmlProperty, RELS_NS, SelectionMark, StoreRejection, StoryScope,
    TableCellVerticalAlignment, TargetMode, TransactionOptions, TreeDocOp, TreePackageStore,
    WML_NS, XmlNamespace, escape_xml, escape_xml_attr, is_valid_xml_text,
    project_final_paragraph_text, read_document_protection, read_embedded_object_summary,
    resolve_internal_target,
};
use serde::{Deserialize, Serialize};

use crate::commands::formatting::{
    extract_paragraph_d8, extract_run_d8_props_at_offset, extract_run_elem_d8_props,
    selected_paragraphs,
};
use crate::commands::{check_selection_editable, collect_story_paragraphs, story_part};
use crate::error::CommandError;
use crate::limits::{
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_HTML_DEPTH, MAX_CLIPBOARD_IMAGE_BYTES, MAX_CLIPBOARD_NODES,
};
use crate::markup_map::ParagraphOffsetMap;
use crate::selection::{DocumentSelection, OrderedSelection};
use crate::session::{
    EditorSession, TrackedDeleteView, delete_non_collapsed_in_store, is_skipped_visible_elem,
    run_has_vanish,
};

const PKG_NS: &str = "http://schemas.microsoft.com/office/2006/xmlPackage";
const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_HYPERLINK_SUFFIX: &str = "/hyperlink";
const REL_IMAGE_SUFFIX: &str = "/image";
const MAX_INLINE_DEPTH: usize = 32;
const MAX_BLOCK_WALK_DEPTH: usize = 256;
const MAX_TABLE_COLS: usize = 63;
const MAX_TABLE_ROWS: usize = 1000;
const EMU_PER_PX: i64 = 9525;
const MAX_PASTED_IMAGE_WIDTH_EMU: i64 = 5_943_600; // 6.5 inches
const MAX_PASTED_IMAGE_HEIGHT_EMU: i64 = 8_229_600; // 9.0 inches
const MAX_DRAWING_EXTENT_EMU: i64 = 27_273_042_316_900;

/// Multi-representation clipboard payload produced on copy/cut and accepted on paste.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardPayload {
    /// Normalized plain-text representation (`\n` line endings).
    pub plain_text: Option<String>,
    /// Sanitized Word HTML fragment wrapped with `<!--StartFragment-->...<!--EndFragment-->`.
    pub word_html: Option<String>,
    /// Canonical OOXML XML fragment (`<pkg:package>` or `<w:document>`).
    pub ooxml_fragment: Option<String>,
    /// Validated PNG image bytes when copying a raster drawing.
    pub png_bytes: Option<Vec<u8>>,
}

/// Paste fidelity mode requested by the user or shortcut.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PasteMode {
    /// Preserve source fonts, sizes, colors, emphasis, links, tables, and images.
    #[default]
    KeepSourceFormatting,
    /// Preserve semantic emphasis, links, tables, and images while adopting destination font/size/color.
    MergeFormatting,
    /// Strip all formatting, links, tables, and images and insert plain text using caret formatting.
    KeepTextOnly,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ClipDocument {
    blocks: Vec<ClipBlock>,
}

impl ClipDocument {
    pub(crate) fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

#[derive(Debug, Clone)]
enum ClipBlock {
    Paragraph(ClipParagraph),
    Table(ClipTable),
}

#[derive(Debug, Clone, Default)]
struct ClipParagraph {
    ppr: Vec<OoxmlProperty>,
    items: Vec<ClipInline>,
}

#[derive(Debug, Clone)]
enum ClipInline {
    Run {
        text: String,
        rpr: Vec<OoxmlProperty>,
        link: Option<ClipLink>,
    },
    Tab {
        rpr: Vec<OoxmlProperty>,
        link: Option<ClipLink>,
    },
    Break {
        rpr: Vec<OoxmlProperty>,
        link: Option<ClipLink>,
    },
    Image(ClipImage),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ClipLink {
    url: Option<String>,
    anchor: Option<String>,
    tooltip: Option<String>,
}

#[derive(Debug, Clone)]
struct ClipImage {
    bytes: Vec<u8>,
    content_type: String,
    width_emu: i64,
    height_emu: i64,
    name: String,
    alt_text: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct ClipTable {
    column_widths_twips: Vec<i32>,
    rows: Vec<Vec<ClipCell>>,
}

#[derive(Debug, Clone, Default)]
struct ClipCell {
    colspan: usize,
    rowspan: usize,
    fill_hex: Option<String>,
    v_align: Option<TableCellVerticalAlignment>,
    paragraphs: Vec<ClipParagraph>,
}

/// Exports the active selection (text range, table cell range, or selected drawing) into [`ClipboardPayload`].
pub fn export_selection_to_clipboard(
    session: &EditorSession,
) -> Result<ClipboardPayload, CommandError> {
    let sel = session.selection();
    if sel.is_collapsed() && sel.selected_drawing().is_none() {
        return Ok(ClipboardPayload::default());
    }
    let story = sel.story();
    let Some(part) = story_part(session.package(), story) else {
        return Err(CommandError::BadRequest(format!(
            "missing story part for `{story:?}`"
        )));
    };
    let part_id = story_part_id(session.package(), story).ok_or_else(|| {
        CommandError::BadRequest(format!("missing story part id for `{story:?}`"))
    })?;

    if let Some(drawing_id) = sel.selected_drawing()
        && sel.is_caret_collapsed()
    {
        return export_selected_drawing(session.package(), &part_id, part, drawing_id);
    }

    if !sel.table_cells().is_empty() {
        let clip_doc =
            export_table_cells_selection(session.package(), &part_id, part, sel.table_cells())?;
        return build_payload_from_clip_doc(&clip_doc, None);
    }

    let ordered = session.ordered_selection();
    let clip_doc = export_range_selection(session, &part_id, part, story, &ordered)?;
    build_payload_from_clip_doc(&clip_doc, None)
}

/// Validates, sanitizes, and pastes `payload` into the active selection in one atomic undo entry.
pub fn import_clipboard_payload(
    session: &mut EditorSession,
    payload: &ClipboardPayload,
    mode: PasteMode,
) -> Result<(), CommandError> {
    let _ = import_clipboard_payload_changed(session, payload, mode)?;
    Ok(())
}

/// Validates, sanitizes, and pastes `payload`, returning whether the package was mutated.
pub(crate) fn import_clipboard_payload_changed(
    session: &mut EditorSession,
    payload: &ClipboardPayload,
    mode: PasteMode,
) -> Result<bool, CommandError> {
    enforce_payload_pre_bounds(payload)?;
    ensure_paste_editable(session)?;
    let doc = parse_payload_by_priority(payload, mode, session.resource_limits())?;
    if doc.blocks.is_empty() {
        return Ok(false);
    }
    materialize_clip_document(session, &doc, mode)
}

fn story_part_id(pkg: &OoxmlPackage, scope: &StoryScope) -> Option<PartId> {
    match scope {
        StoryScope::Body => Some(pkg.main_part_id().clone()),
        StoryScope::HeaderFooter { rel_id } => {
            let rel = pkg
                .relationships()
                .find_by_id(Some(pkg.main_part_id()), rel_id)?;
            resolve_internal_target(Some(pkg.main_part_id()), &rel.raw_target).ok()
        }
        StoryScope::NotesPart { note_kind } => {
            let name = match note_kind {
                rocx_store::NoteKind::Footnote => "word/footnotes.xml",
                rocx_store::NoteKind::Endnote => "word/endnotes.xml",
            };
            PartId::new(name).ok()
        }
        StoryScope::Comments => PartId::new("word/comments.xml").ok(),
    }
}

fn export_selected_drawing(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    part: &OoxmlPart,
    drawing_id: NodeId,
) -> Result<ClipboardPayload, CommandError> {
    let drawing = find_element_in_part(part, drawing_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    if let Some(img) = extract_drawing_image(pkg, part_id, drawing)? {
        let png_override = (img.content_type == "image/png").then(|| img.bytes.clone());
        let clip_doc = ClipDocument {
            blocks: vec![ClipBlock::Paragraph(ClipParagraph {
                ppr: Vec::new(),
                items: vec![ClipInline::Image(img)],
            })],
        };
        let mut payload = build_payload_from_clip_doc(&clip_doc, png_override)?;
        if payload.plain_text.as_deref().is_some_and(str::is_empty) {
            payload.plain_text = None;
        }
        return Ok(payload);
    }
    if let Some(summary) = read_embedded_object_summary(pkg, part_id, drawing, None) {
        let link = summary.online_url.as_deref().map(|u| ClipLink {
            url: Some(u.to_owned()),
            anchor: None,
            tooltip: None,
        });
        let text = match summary.kind {
            EmbeddedObjectKind::OnlineMedia => summary.label,
            _ => format!("{} ({})", summary.label, summary.kind_badge),
        };
        let clip_doc = ClipDocument {
            blocks: vec![ClipBlock::Paragraph(ClipParagraph {
                ppr: Vec::new(),
                items: vec![ClipInline::Run {
                    text,
                    rpr: Vec::new(),
                    link,
                }],
            })],
        };
        return build_payload_from_clip_doc(&clip_doc, None);
    }
    Err(CommandError::BadRequest(
        "selected drawing has no valid embedded raster image".to_owned(),
    ))
}

fn export_table_cells_selection(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    part: &OoxmlPart,
    selected_cells: &[NodeId],
) -> Result<ClipDocument, CommandError> {
    let cell_set: BTreeSet<NodeId> = selected_cells.iter().copied().collect();
    let Some(table) = find_first_table_with_cells(&part.root, &cell_set, 0) else {
        return Ok(ClipDocument::default());
    };
    let mut widths = extract_table_grid_widths(table);
    let mut rows = Vec::new();
    let mut min_col = usize::MAX;
    let mut max_col = 0usize;
    let mut raw_rows: Vec<(usize, Vec<(usize, &OoxmlElement)>)> = Vec::new();
    let mut cell_spans: BTreeMap<NodeId, usize> = BTreeMap::new();

    for (r_idx, child) in table.children.iter().enumerate() {
        let Some(tr) = child.as_element().filter(|e| e.kind == NodeKind::TableRow) else {
            continue;
        };
        let mut grid_c = 0usize;
        let mut selected_in_row = Vec::new();
        for tc_node in &tr.children {
            let Some(tc) = tc_node
                .as_element()
                .filter(|e| e.kind == NodeKind::TableCell)
            else {
                continue;
            };
            let span = extract_tc_grid_span(tc);
            if cell_set.contains(&tc.id) {
                min_col = min_col.min(grid_c);
                max_col = max_col.max(grid_c + span.saturating_sub(1));
                cell_spans.insert(tc.id, span);
                selected_in_row.push((grid_c, tc.as_ref()));
            }
            grid_c = grid_c.saturating_add(span);
        }
        if !selected_in_row.is_empty() {
            raw_rows.push((r_idx, selected_in_row));
        }
    }

    if raw_rows.is_empty() {
        return Ok(ClipDocument::default());
    }
    if min_col <= max_col && max_col < widths.len() {
        widths = widths[min_col..=max_col].to_vec();
    }

    for (_, row_cells) in raw_rows {
        let mut cells_out = Vec::new();
        for (_, tc) in row_cells {
            let span = cell_spans.get(&tc.id).copied().unwrap_or(1);
            cells_out.push(extract_clip_cell(pkg, part_id, tc, span)?);
        }
        rows.push(cells_out);
    }

    Ok(ClipDocument {
        blocks: vec![ClipBlock::Table(ClipTable {
            column_widths_twips: widths,
            rows,
        })],
    })
}

fn find_first_table_with_cells<'a>(
    elem: &'a OoxmlElement,
    cells: &BTreeSet<NodeId>,
    depth: usize,
) -> Option<&'a OoxmlElement> {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return None;
    }
    if elem.kind == NodeKind::Table && elem_contains_any(elem, cells, 0) {
        return Some(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_first_table_with_cells(ce, cells, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn elem_contains_any(elem: &OoxmlElement, ids: &BTreeSet<NodeId>, depth: usize) -> bool {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return false;
    }
    if ids.contains(&elem.id) {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| elem_contains_any(c, ids, depth + 1))
}

pub(crate) fn export_range_selection(
    session: &EditorSession,
    part_id: &PartId,
    part: &OoxmlPart,
    story: &StoryScope,
    ordered: &OrderedSelection,
) -> Result<ClipDocument, CommandError> {
    let pids = selected_paragraphs(session, story, ordered)?;
    if pids.is_empty() {
        return Ok(ClipDocument::default());
    }
    let mode = session.markup_mode();
    let filter = session.markup_filter();
    let mut ranges: BTreeMap<NodeId, Vec<(usize, usize)>> = BTreeMap::new();
    for (idx, &pid) in pids.iter().enumerate() {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let map = ParagraphOffsetMap::build_in_part(part, para, mode, filter);
        let s_proj = if idx == 0 {
            usize::try_from(ordered.start.utf16_offset).unwrap_or(0)
        } else {
            0
        };
        let e_proj = if idx + 1 == pids.len() {
            usize::try_from(ordered.end.utf16_offset)
                .unwrap_or(map.total_proj())
                .min(map.total_proj())
        } else {
            map.total_proj()
        };
        ranges.insert(pid, map.proj_to_final_ranges(s_proj, e_proj));
    }

    let mut blocks = Vec::new();
    let mut ctx = RangeExportCtx {
        pkg: session.package(),
        part_id,
        ranges: &ranges,
        blocks: &mut blocks,
    };
    collect_blocks_in_container(&part.root, 0, &mut ctx)?;
    Ok(ClipDocument { blocks })
}

struct RangeExportCtx<'a> {
    pkg: &'a OoxmlPackage,
    part_id: &'a PartId,
    ranges: &'a BTreeMap<NodeId, Vec<(usize, usize)>>,
    blocks: &'a mut Vec<ClipBlock>,
}

fn collect_blocks_in_container(
    elem: &OoxmlElement,
    depth: usize,
    ctx: &mut RangeExportCtx<'_>,
) -> Result<(), CommandError> {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return Ok(());
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if matches!(
            ce.kind,
            NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
        ) || ce.is_wml("sectPr")
        {
            continue;
        }
        if ce.kind == NodeKind::Paragraph {
            if let Some(sel_ranges) = ctx.ranges.get(&ce.id) {
                let p = extract_clip_paragraph_slice(ctx.pkg, ctx.part_id, ce, sel_ranges)?;
                ctx.blocks.push(ClipBlock::Paragraph(p));
            }
            continue;
        }
        if ce.kind == NodeKind::Table {
            if !subtree_touches_selected_paras(ce, ctx.ranges, 0) {
                continue;
            }
            if single_cell_contains_all_selected(ce, ctx.ranges) {
                collect_blocks_in_container(ce, depth + 1, ctx)?;
            } else {
                let tbl = export_partial_or_full_table(ctx.pkg, ctx.part_id, ce, ctx.ranges)?;
                if !tbl.rows.is_empty() {
                    ctx.blocks.push(ClipBlock::Table(tbl));
                }
            }
            continue;
        }
        if ce.kind == NodeKind::ContentControl {
            if let Some(content) = ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                collect_blocks_in_container(content, depth + 1, ctx)?;
            }
            continue;
        }
        collect_blocks_in_container(ce, depth + 1, ctx)?;
    }
    Ok(())
}

fn subtree_touches_selected_paras(
    elem: &OoxmlElement,
    ranges: &BTreeMap<NodeId, Vec<(usize, usize)>>,
    depth: usize,
) -> bool {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return false;
    }
    if elem.kind == NodeKind::Paragraph {
        return ranges.contains_key(&elem.id);
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| subtree_touches_selected_paras(c, ranges, depth + 1))
}

fn single_cell_contains_all_selected(
    table: &OoxmlElement,
    ranges: &BTreeMap<NodeId, Vec<(usize, usize)>>,
) -> bool {
    for child in &table.children {
        let Some(tr) = child.as_element().filter(|e| e.kind == NodeKind::TableRow) else {
            continue;
        };
        for tc_node in &tr.children {
            let Some(tc) = tc_node
                .as_element()
                .filter(|e| e.kind == NodeKind::TableCell)
            else {
                continue;
            };
            let count = count_selected_paras_in(tc, ranges, 0);
            if count == ranges.len() && count > 0 {
                return true;
            }
            if count > 0 {
                return false;
            }
        }
    }
    false
}

fn count_selected_paras_in(
    elem: &OoxmlElement,
    ranges: &BTreeMap<NodeId, Vec<(usize, usize)>>,
    depth: usize,
) -> usize {
    if depth > MAX_BLOCK_WALK_DEPTH {
        return 0;
    }
    if elem.kind == NodeKind::Paragraph {
        return usize::from(ranges.contains_key(&elem.id));
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(|c| count_selected_paras_in(c, ranges, depth + 1))
        .sum()
}

fn export_partial_or_full_table(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    table: &OoxmlElement,
    ranges: &BTreeMap<NodeId, Vec<(usize, usize)>>,
) -> Result<ClipTable, CommandError> {
    let widths = extract_table_grid_widths(table);
    let mut rows = Vec::new();
    for child in &table.children {
        let Some(tr) = child.as_element().filter(|e| e.kind == NodeKind::TableRow) else {
            continue;
        };
        if !subtree_touches_selected_paras(tr, ranges, 0) {
            continue;
        }
        let mut row_cells = Vec::new();
        for tc_node in &tr.children {
            let Some(tc) = tc_node
                .as_element()
                .filter(|e| e.kind == NodeKind::TableCell)
            else {
                continue;
            };
            let span = extract_tc_grid_span(tc);
            row_cells.push(extract_clip_cell(pkg, part_id, tc, span)?);
        }
        rows.push(row_cells);
    }
    Ok(ClipTable {
        column_widths_twips: widths,
        rows,
    })
}

fn extract_table_grid_widths(table: &OoxmlElement) -> Vec<i32> {
    let Some(grid) = table.children.iter().find_map(|c| {
        c.as_element()
            .filter(|e| e.kind == NodeKind::TableGrid || e.is_wml("tblGrid"))
    }) else {
        return Vec::new();
    };
    grid.children
        .iter()
        .filter_map(|c| c.as_element().filter(|e| e.is_wml("gridCol")))
        .filter_map(|e| e.wml_attr("w").and_then(|v| v.parse::<i32>().ok()))
        .collect()
}

fn extract_tc_grid_span(tc: &OoxmlElement) -> usize {
    tc.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("tcPr")))
        .and_then(|pr| {
            pr.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("gridSpan")))
                .and_then(|gs| gs.wml_attr("val"))
                .and_then(|v| v.parse::<usize>().ok())
        })
        .unwrap_or(1)
        .clamp(1, MAX_TABLE_COLS)
}

fn extract_clip_cell(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    tc: &OoxmlElement,
    colspan: usize,
) -> Result<ClipCell, CommandError> {
    let mut fill_hex = None;
    let mut v_align = None;
    if let Some(pr) = tc
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("tcPr")))
    {
        fill_hex = pr
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("shd")))
            .and_then(|shd| shd.wml_attr("fill"))
            .and_then(normalize_hex_color);
        v_align = pr
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("vAlign")))
            .and_then(|va| va.wml_attr("val"))
            .and_then(|v| match v {
                "top" => Some(TableCellVerticalAlignment::Top),
                "center" => Some(TableCellVerticalAlignment::Center),
                "bottom" => Some(TableCellVerticalAlignment::Bottom),
                _ => None,
            });
    }

    let mut paragraphs = Vec::new();
    for child in &tc.children {
        if let Some(p) = child.as_element().filter(|e| e.kind == NodeKind::Paragraph) {
            paragraphs.push(extract_clip_paragraph_slice(
                pkg,
                part_id,
                p,
                &[(0usize, usize::MAX)],
            )?);
        }
    }
    if paragraphs.is_empty() {
        paragraphs.push(ClipParagraph::default());
    }

    Ok(ClipCell {
        colspan,
        rowspan: 1,
        fill_hex,
        v_align,
        paragraphs,
    })
}

fn extract_clip_paragraph_slice(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    para: &OoxmlElement,
    sel_ranges: &[(usize, usize)],
) -> Result<ClipParagraph, CommandError> {
    let ppr = extract_paragraph_d8(para);
    let mut items = Vec::new();
    let mut cursor_u16 = 0usize;
    let mut ctx = InlineSliceCtx {
        pkg,
        part_id,
        sel_ranges,
        cursor_u16: &mut cursor_u16,
        items: &mut items,
    };
    walk_inline_slice(&para.children, 0, None, &[], false, &mut ctx)?;
    Ok(ClipParagraph { ppr, items })
}

struct InlineSliceCtx<'a> {
    pkg: &'a OoxmlPackage,
    part_id: &'a PartId,
    sel_ranges: &'a [(usize, usize)],
    cursor_u16: &'a mut usize,
    items: &'a mut Vec<ClipInline>,
}

fn range_contains_span(ranges: &[(usize, usize)], start: usize, end: usize) -> bool {
    ranges.iter().any(|&(rs, re)| start >= rs && end <= re)
}

fn walk_inline_slice(
    nodes: &[OoxmlNode],
    depth: usize,
    link: Option<&ClipLink>,
    rpr: &[OoxmlProperty],
    vanished: bool,
    ctx: &mut InlineSliceCtx<'_>,
) -> Result<(), CommandError> {
    if depth > MAX_INLINE_DEPTH {
        return Ok(());
    }
    for node in nodes {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_skipped_visible_elem(elem) || elem.is_wml("txbxContent") {
            continue;
        }
        if elem.kind == NodeKind::Hyperlink {
            let next_link = resolve_hyperlink_from_elem(ctx.pkg, ctx.part_id, elem);
            walk_inline_slice(
                &elem.children,
                depth + 1,
                next_link.as_ref().or(link),
                rpr,
                vanished,
                ctx,
            )?;
            continue;
        }
        if elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r")) {
            let run_props = extract_run_elem_d8_props(elem);
            let next_vanish = vanished || run_has_vanish(elem);
            walk_inline_slice(
                &elem.children,
                depth + 1,
                link,
                &run_props,
                next_vanish,
                ctx,
            )?;
            continue;
        }
        if elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t")) {
            push_sliced_text(elem, link, rpr, vanished, ctx);
            continue;
        }
        if elem.kind == NodeKind::Tab || elem.is_wml("tab") {
            let pos = *ctx.cursor_u16;
            *ctx.cursor_u16 += 1;
            if !vanished && range_contains_span(ctx.sel_ranges, pos, pos + 1) {
                ctx.items.push(ClipInline::Tab {
                    rpr: rpr.to_vec(),
                    link: link.cloned(),
                });
            }
            continue;
        }
        if elem.kind == NodeKind::HardBreak || elem.is_wml("br") || elem.is_wml("cr") {
            let pos = *ctx.cursor_u16;
            *ctx.cursor_u16 += 1;
            if !vanished && range_contains_span(ctx.sel_ranges, pos, pos + 1) {
                ctx.items.push(ClipInline::Break {
                    rpr: rpr.to_vec(),
                    link: link.cloned(),
                });
            }
            continue;
        }
        if elem.kind == NodeKind::Drawing || elem.is_wml("drawing") {
            let pos = *ctx.cursor_u16;
            *ctx.cursor_u16 += 1;
            if !vanished
                && range_contains_span(ctx.sel_ranges, pos, pos + 1)
                && let Some(img) = extract_drawing_image(ctx.pkg, ctx.part_id, elem)?
            {
                ctx.items.push(ClipInline::Image(img));
            }
            continue;
        }
        if is_unit_placeholder(elem) {
            *ctx.cursor_u16 += 1;
            continue;
        }
        if elem.kind == NodeKind::ContentControl {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                walk_inline_slice(&content.children, depth + 1, link, rpr, vanished, ctx)?;
            }
            continue;
        }
        walk_inline_slice(&elem.children, depth + 1, link, rpr, vanished, ctx)?;
    }
    Ok(())
}

fn is_unit_placeholder(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::NoteReference
        || elem.kind == NodeKind::EmbeddedObject
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "footnoteReference"
                    | "endnoteReference"
                    | "noBreakHyphen"
                    | "softHyphen"
                    | "sym"
                    | "object"
            ))
}

fn push_sliced_text(
    elem: &OoxmlElement,
    link: Option<&ClipLink>,
    rpr: &[OoxmlProperty],
    vanished: bool,
    ctx: &mut InlineSliceCtx<'_>,
) {
    let mut chunk = String::new();
    for t in elem.children.iter().filter_map(OoxmlNode::as_text) {
        for ch in t.value.chars() {
            let s = *ctx.cursor_u16;
            let len16 = ch.len_utf16();
            *ctx.cursor_u16 = s + len16;
            if !vanished && range_contains_span(ctx.sel_ranges, s, s + len16) {
                chunk.push(ch);
            } else if !chunk.is_empty() {
                ctx.items.push(ClipInline::Run {
                    text: std::mem::take(&mut chunk),
                    rpr: rpr.to_vec(),
                    link: link.cloned(),
                });
            }
        }
    }
    if !chunk.is_empty() {
        ctx.items.push(ClipInline::Run {
            text: chunk,
            rpr: rpr.to_vec(),
            link: link.cloned(),
        });
    }
}

fn resolve_hyperlink_from_elem(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    elem: &OoxmlElement,
) -> Option<ClipLink> {
    let url = elem
        .attr(&XmlNamespace::Rels, "id")
        .and_then(|rid| pkg.relationships().find_by_id(Some(part_id), rid))
        .filter(|rel| rel.target_mode == TargetMode::External)
        .and_then(|rel| sanitize_hyperlink_url(&rel.raw_target));
    let anchor = elem
        .wml_attr("anchor")
        .filter(|a| !a.is_empty() && is_valid_xml_text(a))
        .map(ToOwned::to_owned);
    let tooltip = elem
        .wml_attr("tooltip")
        .filter(|t| is_valid_xml_text(t))
        .map(ToOwned::to_owned);
    if url.is_none() && anchor.is_none() {
        return None;
    }
    Some(ClipLink {
        url,
        anchor,
        tooltip,
    })
}

fn extract_drawing_image(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing: &OoxmlElement,
) -> Result<Option<ClipImage>, CommandError> {
    let Some(blip_rid) = find_blip_embed_rid(drawing, 0) else {
        return Ok(None);
    };
    let Some(rel) = pkg.relationships().find_by_id(Some(part_id), &blip_rid) else {
        return Ok(None);
    };
    if rel.target_mode != TargetMode::Internal {
        return Ok(None);
    }
    let Ok(target_part) = resolve_internal_target(Some(part_id), &rel.raw_target) else {
        return Ok(None);
    };
    let Some(raw) = pkg.raw_part(&target_part) else {
        return Ok(None);
    };
    if raw.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard image exceeds {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    let Some(content_type) = detect_raster_mime(raw) else {
        return Ok(None);
    };
    if decode_raster_image(raw).is_err() {
        return Ok(None);
    }
    let (width_emu, height_emu, name, alt_text) = extract_drawing_geometry_and_meta(drawing);
    Ok(Some(ClipImage {
        bytes: raw.to_vec(),
        content_type: content_type.to_owned(),
        width_emu,
        height_emu,
        name,
        alt_text,
    }))
}

fn find_blip_embed_rid(elem: &OoxmlElement, depth: usize) -> Option<String> {
    if depth > 16 {
        return None;
    }
    if elem.local_name.as_ref() == "blip"
        && let Some(rid) = elem.attr(&XmlNamespace::Rels, "embed")
    {
        return Some(rid.to_owned());
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find_map(|c| find_blip_embed_rid(c, depth + 1))
}

fn extract_drawing_geometry_and_meta(drawing: &OoxmlElement) -> (i64, i64, String, Option<String>) {
    let mut width = 914_400_i64;
    let mut height = 914_400_i64;
    let mut name = "Picture".to_owned();
    let mut alt_text = None;
    walk_drawing_meta(
        drawing,
        0,
        &mut width,
        &mut height,
        &mut name,
        &mut alt_text,
    );
    (width.max(9_525), height.max(9_525), name, alt_text)
}

fn walk_drawing_meta(
    elem: &OoxmlElement,
    depth: usize,
    width: &mut i64,
    height: &mut i64,
    name: &mut String,
    alt_text: &mut Option<String>,
) {
    if depth > 12 {
        return;
    }
    if elem.local_name.as_ref() == "extent" {
        if let Some(cx) = elem
            .attr(&XmlNamespace::None, "cx")
            .and_then(|v| v.parse::<i64>().ok())
        {
            *width = cx;
        }
        if let Some(cy) = elem
            .attr(&XmlNamespace::None, "cy")
            .and_then(|v| v.parse::<i64>().ok())
        {
            *height = cy;
        }
    } else if elem.local_name.as_ref() == "docPr" {
        if let Some(n) = elem.attr(&XmlNamespace::None, "name")
            && !n.is_empty()
            && is_valid_xml_text(n)
        {
            n.clone_into(name);
        }
        if let Some(d) = elem.attr(&XmlNamespace::None, "descr")
            && !d.is_empty()
            && is_valid_xml_text(d)
        {
            *alt_text = Some(d.to_owned());
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            walk_drawing_meta(ce, depth + 1, width, height, name, alt_text);
        }
    }
}

fn detect_raster_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(&[0xFF, 0x0A])
        || bytes.starts_with(&[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ])
    {
        Some("image/jxl")
    } else {
        None
    }
}

fn build_payload_from_clip_doc(
    doc: &ClipDocument,
    png_bytes: Option<Vec<u8>>,
) -> Result<ClipboardPayload, CommandError> {
    let plain_text = render_plain_text(doc)?;
    let word_html = render_word_html(doc)?;
    let ooxml_fragment = render_ooxml_fragment(doc)?;
    Ok(ClipboardPayload {
        plain_text: Some(plain_text),
        word_html: Some(word_html),
        ooxml_fragment: Some(ooxml_fragment),
        png_bytes,
    })
}

fn push_bounded_str(dst: &mut String, chunk: &str) -> Result<(), CommandError> {
    if dst.len().saturating_add(chunk.len()) > MAX_CLIPBOARD_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    dst.push_str(chunk);
    Ok(())
}

fn render_plain_text(doc: &ClipDocument) -> Result<String, CommandError> {
    let mut out = String::new();
    for (idx, block) in doc.blocks.iter().enumerate() {
        if idx > 0 {
            push_bounded_str(&mut out, "\n")?;
        }
        match block {
            ClipBlock::Paragraph(p) => append_para_plain(p, &mut out)?,
            ClipBlock::Table(tbl) => {
                for (r_idx, row) in tbl.rows.iter().enumerate() {
                    if r_idx > 0 {
                        push_bounded_str(&mut out, "\n")?;
                    }
                    for (c_idx, cell) in row.iter().enumerate() {
                        if c_idx > 0 {
                            push_bounded_str(&mut out, "\t")?;
                        }
                        for (p_idx, p) in cell.paragraphs.iter().enumerate() {
                            if p_idx > 0 {
                                push_bounded_str(&mut out, " ")?;
                            }
                            append_para_plain(p, &mut out)?;
                        }
                    }
                }
            }
        }
    }
    Ok(out)
}

fn append_para_plain(p: &ClipParagraph, out: &mut String) -> Result<(), CommandError> {
    for item in &p.items {
        match item {
            ClipInline::Run { text, .. } => push_bounded_str(out, text)?,
            ClipInline::Tab { .. } => push_bounded_str(out, "\t")?,
            ClipInline::Break { .. } => push_bounded_str(out, "\n")?,
            ClipInline::Image(_) => {}
        }
    }
    Ok(())
}

fn render_word_html(doc: &ClipDocument) -> Result<String, CommandError> {
    let mut out = String::from(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"></head><body><!--StartFragment-->",
    );
    for block in &doc.blocks {
        match block {
            ClipBlock::Paragraph(p) => render_html_para(p, &mut out)?,
            ClipBlock::Table(tbl) => render_html_table(tbl, &mut out)?,
        }
    }
    push_bounded_str(&mut out, "<!--EndFragment--></body></html>")?;
    Ok(out)
}

fn render_html_para(p: &ClipParagraph, out: &mut String) -> Result<(), CommandError> {
    let mut style = String::new();
    for prop in &p.ppr {
        if prop.local_name == "jc"
            && let Some(val) = prop.attributes.get("val")
        {
            let align = match val.as_str() {
                "center" => "center",
                "right" | "end" => "right",
                "both" | "distribute" => "justify",
                _ => "left",
            };
            let _ = write!(style, "text-align:{align};");
        } else if prop.local_name == "shd"
            && let Some(fill) = prop
                .attributes
                .get("fill")
                .and_then(|f| normalize_hex_color(f))
        {
            let _ = write!(style, "background-color:#{fill};");
        }
    }
    if style.is_empty() {
        push_bounded_str(out, "<p>")?;
    } else {
        push_bounded_str(out, "<p style=\"")?;
        push_bounded_str(out, &style)?;
        push_bounded_str(out, "\">")?;
    }

    for item in &p.items {
        render_html_inline(item, out)?;
    }
    push_bounded_str(out, "</p>")
}

fn render_html_inline(item: &ClipInline, out: &mut String) -> Result<(), CommandError> {
    match item {
        ClipInline::Run { text, rpr, link } => render_html_linked_run(
            link.as_ref(),
            rpr,
            |dst| push_bounded_str(dst, &escape_html_text(text)?),
            out,
        ),
        ClipInline::Tab { rpr, link } => {
            render_html_linked_run(link.as_ref(), rpr, |dst| push_bounded_str(dst, "&#9;"), out)
        }
        ClipInline::Break { rpr, link } => render_html_linked_run(
            link.as_ref(),
            rpr,
            |dst| push_bounded_str(dst, "<br/>"),
            out,
        ),
        ClipInline::Image(img) => {
            let est_b64 = img.bytes.len().div_ceil(3).saturating_mul(4);
            if out.len().saturating_add(est_b64) > MAX_CLIPBOARD_BYTES {
                return Err(CommandError::PayloadTooLarge(format!(
                    "clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
                )));
            }
            let b64 = BASE64_STANDARD.encode(&img.bytes);
            let px_w = (img.width_emu / EMU_PER_PX).max(1);
            let px_h = (img.height_emu / EMU_PER_PX).max(1);
            let alt = escape_html_attr(img.alt_text.as_deref().unwrap_or(&img.name))?;
            let tag = format!(
                "<img src=\"data:{};base64,{}\" width=\"{}\" height=\"{}\" alt=\"{}\"/>",
                img.content_type, b64, px_w, px_h, alt
            );
            push_bounded_str(out, &tag)
        }
    }
}

fn render_html_linked_run<F>(
    link: Option<&ClipLink>,
    rpr: &[OoxmlProperty],
    write_inner: F,
    out: &mut String,
) -> Result<(), CommandError>
where
    F: FnOnce(&mut String) -> Result<(), CommandError>,
{
    let safe_url = link
        .and_then(|l| l.url.as_deref())
        .and_then(sanitize_hyperlink_url);
    if let Some(url) = &safe_url {
        push_bounded_str(out, "<a href=\"")?;
        push_bounded_str(out, &escape_html_attr(url)?)?;
        push_bounded_str(out, "\">")?;
    }
    let style = rpr_to_inline_css(rpr);
    let has_span = !style.is_empty();
    if has_span {
        push_bounded_str(out, "<span style=\"")?;
        push_bounded_str(out, &style)?;
        push_bounded_str(out, "\">")?;
    }
    write_inner(out)?;
    if has_span {
        push_bounded_str(out, "</span>")?;
    }
    if safe_url.is_some() {
        push_bounded_str(out, "</a>")?;
    }
    Ok(())
}

fn rpr_to_inline_css(rpr: &[OoxmlProperty]) -> String {
    let mut style = String::new();
    for p in rpr {
        match p.local_name.as_str() {
            "b" if is_toggle_on(p) => style.push_str("font-weight:bold;"),
            "i" if is_toggle_on(p) => style.push_str("font-style:italic;"),
            "u" if p.attributes.get("val").map(String::as_str) != Some("none") => {
                style.push_str("text-decoration:underline;");
            }
            "strike" | "dstrike" if is_toggle_on(p) => {
                style.push_str("text-decoration:line-through;")
            }
            "color" => {
                if let Some(c) = p.attributes.get("val").and_then(|v| normalize_hex_color(v)) {
                    let _ = write!(style, "color:#{c};");
                }
            }
            "highlight" => {
                if let Some(val) = p.attributes.get("val")
                    && let Some(hex) = highlight_name_to_hex(val)
                {
                    let _ = write!(style, "background-color:#{hex};");
                }
            }
            "sz" => {
                if let Some(hp) = p.attributes.get("val").and_then(|v| v.parse::<u32>().ok()) {
                    let whole = hp / 2;
                    let half = (hp % 2) * 5;
                    let _ = write!(style, "font-size:{whole}.{half}pt;");
                }
            }
            "rFonts" => {
                if let Some(fam) = p
                    .attributes
                    .get("ascii")
                    .or_else(|| p.attributes.get("hAnsi"))
                    .and_then(|f| sanitize_css_font_family(f))
                {
                    let _ = write!(style, "font-family:'{fam}';");
                }
            }
            "vertAlign" => {
                if let Some(v) = p.attributes.get("val") {
                    if v == "superscript" {
                        style.push_str("vertical-align:super;");
                    } else if v == "subscript" {
                        style.push_str("vertical-align:sub;");
                    }
                }
            }
            _ => {}
        }
    }
    style
}

fn render_html_table(tbl: &ClipTable, out: &mut String) -> Result<(), CommandError> {
    push_bounded_str(out, "<table><tbody>")?;
    for row in &tbl.rows {
        push_bounded_str(out, "<tr>")?;
        for cell in row {
            push_bounded_str(out, "<td")?;
            if cell.colspan > 1 {
                let _ = write!(out, " colspan=\"{}\"", cell.colspan);
            }
            if cell.rowspan > 1 {
                let _ = write!(out, " rowspan=\"{}\"", cell.rowspan);
            }
            if let Some(hex) = cell.fill_hex.as_deref().and_then(normalize_hex_color) {
                let _ = write!(out, " style=\"background-color:#{hex};\"");
            }
            push_bounded_str(out, ">")?;
            for p in &cell.paragraphs {
                render_html_para(p, out)?;
            }
            push_bounded_str(out, "</td>")?;
        }
        push_bounded_str(out, "</tr>")?;
    }
    push_bounded_str(out, "</tbody></table>")
}

struct OoxmlExportRels {
    rels_xml: String,
    media_parts_xml: String,
    next_rid: usize,
    next_img: usize,
}

impl OoxmlExportRels {
    fn new() -> Self {
        Self {
            rels_xml: String::new(),
            media_parts_xml: String::new(),
            next_rid: 1,
            next_img: 1,
        }
    }

    fn alloc_hyperlink(&mut self, url: &str) -> Result<String, CommandError> {
        let rid = format!("rId{}", self.next_rid);
        self.next_rid += 1;
        let escaped = escape_html_attr(url)?;
        let _ = write!(
            self.rels_xml,
            "<Relationship Id=\"{rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"{escaped}\" TargetMode=\"External\"/>"
        );
        Ok(rid)
    }

    fn alloc_image(
        &mut self,
        img: &ClipImage,
        current_body_len: usize,
    ) -> Result<String, CommandError> {
        let rid = format!("rId{}", self.next_rid);
        self.next_rid += 1;
        let idx = self.next_img;
        self.next_img += 1;
        let ext = match img.content_type.as_str() {
            "image/jpeg" => "jpeg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            "image/jxl" => "jxl",
            _ => "png",
        };
        let target = format!("media/image{idx}.{ext}");
        let rel_entry = format!(
            "<Relationship Id=\"{rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" Target=\"{target}\"/>"
        );
        let est_b64 = img.bytes.len().div_ceil(3).saturating_mul(4);
        let est_part = 96 + target.len() + img.content_type.len() + est_b64;
        let projected = current_body_len
            .saturating_add(self.rels_xml.len())
            .saturating_add(rel_entry.len())
            .saturating_add(self.media_parts_xml.len())
            .saturating_add(est_part);
        if projected > MAX_CLIPBOARD_BYTES {
            return Err(CommandError::PayloadTooLarge(format!(
                "clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
            )));
        }
        self.rels_xml.push_str(&rel_entry);
        let b64 = BASE64_STANDARD.encode(&img.bytes);
        let _ = write!(
            self.media_parts_xml,
            "<pkg:part pkg:name=\"/word/{target}\" pkg:contentType=\"{}\"><pkg:binaryData>{b64}</pkg:binaryData></pkg:part>",
            img.content_type
        );
        Ok(rid)
    }
}

fn render_ooxml_fragment(doc: &ClipDocument) -> Result<String, CommandError> {
    let mut body = String::new();
    let mut rels = OoxmlExportRels::new();
    for block in &doc.blocks {
        match block {
            ClipBlock::Paragraph(p) => render_wml_para(p, &mut rels, &mut body)?,
            ClipBlock::Table(tbl) => render_wml_table(tbl, &mut rels, &mut body)?,
        }
    }

    let mut out = String::with_capacity(
        body.len()
            .saturating_add(rels.rels_xml.len())
            .saturating_add(rels.media_parts_xml.len())
            .saturating_add(512),
    );
    let _ = write!(
        out,
        "<pkg:package xmlns:pkg=\"{PKG_NS}\"><pkg:part pkg:name=\"/word/document.xml\" pkg:contentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"><pkg:xmlData><w:document xmlns:w=\"{WML_NS}\" xmlns:r=\"{R_NS}\"><w:body>"
    );
    push_bounded_str(&mut out, &body)?;
    push_bounded_str(&mut out, "</w:body></w:document></pkg:xmlData></pkg:part>")?;
    if !rels.rels_xml.is_empty() {
        push_bounded_str(
            &mut out,
            "<pkg:part pkg:name=\"/word/_rels/document.xml.rels\" pkg:contentType=\"application/vnd.openxmlformats-package.relationships+xml\"><pkg:xmlData><Relationships xmlns=\"",
        )?;
        push_bounded_str(&mut out, RELS_NS)?;
        push_bounded_str(&mut out, "\">")?;
        push_bounded_str(&mut out, &rels.rels_xml)?;
        push_bounded_str(&mut out, "</Relationships></pkg:xmlData></pkg:part>")?;
    }
    push_bounded_str(&mut out, &rels.media_parts_xml)?;
    push_bounded_str(&mut out, "</pkg:package>")?;
    Ok(out)
}

fn render_wml_para(
    p: &ClipParagraph,
    rels: &mut OoxmlExportRels,
    out: &mut String,
) -> Result<(), CommandError> {
    push_bounded_str(out, "<w:p>")?;
    if !p.ppr.is_empty() {
        push_bounded_str(out, "<w:pPr>")?;
        for prop in &p.ppr {
            render_wml_prop(prop, out)?;
        }
        push_bounded_str(out, "</w:pPr>")?;
    }

    for item in &p.items {
        render_wml_inline(item, rels, out)?;
    }
    push_bounded_str(out, "</w:p>")
}

fn render_wml_prop(prop: &OoxmlProperty, out: &mut String) -> Result<(), CommandError> {
    push_bounded_str(out, "<w:")?;
    push_bounded_str(out, &prop.local_name)?;
    for (k, v) in &prop.attributes {
        let escaped = escape_html_attr(v)?;
        let _ = write!(out, " w:{k}=\"{escaped}\"");
    }
    push_bounded_str(out, "/>")
}

fn render_wml_inline(
    item: &ClipInline,
    rels: &mut OoxmlExportRels,
    out: &mut String,
) -> Result<(), CommandError> {
    match item {
        ClipInline::Run { text, rpr, link } => {
            render_wml_in_optional_link(link.as_ref(), rels, out, |dst| {
                push_bounded_str(dst, "<w:r>")?;
                render_wml_rpr(rpr, dst)?;
                push_bounded_str(dst, "<w:t xml:space=\"preserve\">")?;
                push_bounded_str(dst, &escape_html_text(text)?)?;
                push_bounded_str(dst, "</w:t></w:r>")
            })
        }
        ClipInline::Tab { rpr, link } => {
            render_wml_in_optional_link(link.as_ref(), rels, out, |dst| {
                push_bounded_str(dst, "<w:r>")?;
                render_wml_rpr(rpr, dst)?;
                push_bounded_str(dst, "<w:tab/></w:r>")
            })
        }
        ClipInline::Break { rpr, link } => {
            render_wml_in_optional_link(link.as_ref(), rels, out, |dst| {
                push_bounded_str(dst, "<w:r>")?;
                render_wml_rpr(rpr, dst)?;
                push_bounded_str(dst, "<w:br/></w:r>")
            })
        }
        ClipInline::Image(img) => {
            let rid = rels.alloc_image(img, out.len())?;
            let name_attr = escape_html_attr(&img.name)?;
            let descr_attr = match img.alt_text.as_deref() {
                Some(d) => format!(" descr=\"{}\"", escape_html_attr(d)?),
                None => String::new(),
            };
            let xml = format!(
                "<w:r><w:drawing><wp:inline xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\"><wp:extent cx=\"{}\" cy=\"{}\"/><wp:docPr id=\"1\" name=\"{name_attr}\"{descr_attr}/><a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"1\" name=\"{name_attr}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{rid}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>",
                img.width_emu, img.height_emu, img.width_emu, img.height_emu
            );
            push_bounded_str(out, &xml)
        }
    }
}

fn render_wml_rpr(rpr: &[OoxmlProperty], out: &mut String) -> Result<(), CommandError> {
    if rpr.is_empty() {
        return Ok(());
    }
    push_bounded_str(out, "<w:rPr>")?;
    for p in rpr {
        render_wml_prop(p, out)?;
    }
    push_bounded_str(out, "</w:rPr>")
}

fn render_wml_in_optional_link<F>(
    link: Option<&ClipLink>,
    rels: &mut OoxmlExportRels,
    out: &mut String,
    write_run: F,
) -> Result<(), CommandError>
where
    F: FnOnce(&mut String) -> Result<(), CommandError>,
{
    let open = if let Some(l) = link {
        let mut attrs = String::new();
        if let Some(safe) = l.url.as_deref().and_then(sanitize_hyperlink_url) {
            let rid = rels.alloc_hyperlink(&safe)?;
            let _ = write!(attrs, " r:id=\"{rid}\"");
        }
        if let Some(a) = &l.anchor {
            let _ = write!(attrs, " w:anchor=\"{}\"", escape_html_attr(a)?);
        }
        if let Some(t) = &l.tooltip {
            let _ = write!(attrs, " w:tooltip=\"{}\"", escape_html_attr(t)?);
        }
        if attrs.is_empty() {
            false
        } else {
            push_bounded_str(out, "<w:hyperlink")?;
            push_bounded_str(out, &attrs)?;
            push_bounded_str(out, ">")?;
            true
        }
    } else {
        false
    };
    write_run(out)?;
    if open {
        push_bounded_str(out, "</w:hyperlink>")?;
    }
    Ok(())
}

fn render_wml_table(
    tbl: &ClipTable,
    rels: &mut OoxmlExportRels,
    out: &mut String,
) -> Result<(), CommandError> {
    push_bounded_str(out, "<w:tbl><w:tblGrid>")?;
    for w in &tbl.column_widths_twips {
        let _ = write!(out, "<w:gridCol w:w=\"{w}\"/>");
    }
    push_bounded_str(out, "</w:tblGrid>")?;
    for row in &tbl.rows {
        push_bounded_str(out, "<w:tr>")?;
        for cell in row {
            push_bounded_str(out, "<w:tc><w:tcPr>")?;
            if cell.colspan > 1 {
                let _ = write!(out, "<w:gridSpan w:val=\"{}\"/>", cell.colspan);
            }
            if let Some(fill) = cell.fill_hex.as_deref().and_then(normalize_hex_color) {
                let _ = write!(
                    out,
                    "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{fill}\"/>"
                );
            }
            if let Some(va) = cell.v_align {
                let s = match va {
                    TableCellVerticalAlignment::Top => "top",
                    TableCellVerticalAlignment::Center => "center",
                    TableCellVerticalAlignment::Bottom => "bottom",
                };
                let _ = write!(out, "<w:vAlign w:val=\"{s}\"/>");
            }
            push_bounded_str(out, "</w:tcPr>")?;
            for p in &cell.paragraphs {
                render_wml_para(p, rels, out)?;
            }
            push_bounded_str(out, "</w:tc>")?;
        }
        push_bounded_str(out, "</w:tr>")?;
    }
    push_bounded_str(out, "</w:tbl>")
}

fn enforce_payload_pre_bounds(payload: &ClipboardPayload) -> Result<(), CommandError> {
    if let Some(s) = &payload.plain_text
        && s.len() > MAX_CLIPBOARD_BYTES
    {
        return Err(CommandError::PayloadTooLarge(format!(
            "plainText clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    if let Some(s) = &payload.word_html
        && s.len() > MAX_CLIPBOARD_BYTES
    {
        return Err(CommandError::PayloadTooLarge(format!(
            "wordHtml clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    if let Some(s) = &payload.ooxml_fragment
        && s.len() > MAX_CLIPBOARD_BYTES
    {
        return Err(CommandError::PayloadTooLarge(format!(
            "ooxmlFragment clipboard payload exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    if let Some(b) = &payload.png_bytes
        && b.len() > MAX_CLIPBOARD_IMAGE_BYTES
    {
        return Err(CommandError::PayloadTooLarge(format!(
            "pngBytes clipboard payload exceeds {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    Ok(())
}

fn ensure_paste_editable(session: &EditorSession) -> Result<(), CommandError> {
    let prot = read_document_protection(session.package());
    if prot.enforced
        && matches!(
            prot.edit,
            rocx_store::DocumentProtectionEdit::ReadOnly
                | rocx_store::DocumentProtectionEdit::Comments
        )
    {
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }
    if let Some(key) = check_selection_editable(session) {
        if key == "disabledReason.contentLocked" {
            return Err(CommandError::Rejected(StoreRejection::ContentControlLocked));
        }
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }
    Ok(())
}

fn parse_payload_by_priority(
    payload: &ClipboardPayload,
    mode: PasteMode,
    limits: &ResourceLimits,
) -> Result<ClipDocument, CommandError> {
    if mode == PasteMode::KeepTextOnly
        && let Some(plain) = payload.plain_text.as_deref()
        && !plain.is_empty()
    {
        return Ok(parse_plain_text(plain));
    }

    if let Some(xml) = payload.ooxml_fragment.as_deref()
        && !xml.trim().is_empty()
    {
        return parse_ooxml_fragment(xml, limits);
    }
    if let Some(html) = payload.word_html.as_deref()
        && !html.trim().is_empty()
    {
        return parse_word_html(html);
    }
    if let Some(png) = payload.png_bytes.as_deref()
        && !png.is_empty()
    {
        return parse_png_bytes(png);
    }
    if let Some(plain) = payload.plain_text.as_deref()
        && !plain.is_empty()
    {
        return Ok(parse_plain_text(plain));
    }
    Ok(ClipDocument::default())
}

// ---------- 1. Bounded OOXML Fragment Parser ----------

#[derive(Default)]
struct FragmentRels {
    links: BTreeMap<String, String>,
    image_targets: BTreeMap<String, String>,
    media: BTreeMap<String, (Vec<u8>, String)>,
}

fn parse_ooxml_fragment(
    xml: &str,
    base_limits: &ResourceLimits,
) -> Result<ClipDocument, CommandError> {
    let mut limits = *base_limits;
    limits.max_part_bytes = limits.max_part_bytes.min(MAX_CLIPBOARD_BYTES);
    limits.max_xml_nodes = limits.max_xml_nodes.min(MAX_CLIPBOARD_NODES);
    limits.max_xml_depth = limits.max_xml_depth.min(MAX_CLIPBOARD_HTML_DEPTH);

    let root = read_xml_bounded(xml.as_bytes(), &limits)
        .map_err(|e| CommandError::BadRequest(format!("invalid OOXML clipboard fragment: {e}")))?;

    let mut rels = FragmentRels::default();
    let mut blocks = Vec::new();

    if root.local_name.as_ref() == "package" {
        parse_xml_package_parts(&root, &mut rels, &mut blocks)?;
    } else if root.local_name.as_ref() == "document" {
        for child in &root.children {
            if let RawXmlNode::Element(body) = child
                && body.local_name.as_ref() == "body"
            {
                parse_raw_wml_blocks(&body.children, &rels, &mut blocks, 0)?;
            }
        }
    } else if root.local_name.as_ref() == "body" {
        parse_raw_wml_blocks(&root.children, &rels, &mut blocks, 0)?;
    } else if root.local_name.as_ref() == "p" {
        blocks.push(ClipBlock::Paragraph(parse_raw_wml_para(&root, &rels, 0)?));
    } else if root.local_name.as_ref() == "tbl" {
        blocks.push(ClipBlock::Table(parse_raw_wml_table(&root, &rels, 0)?));
    } else {
        return Err(CommandError::BadRequest(format!(
            "unsupported OOXML fragment root `<{}>`",
            root.local_name
        )));
    }

    Ok(ClipDocument { blocks })
}

fn parse_xml_package_parts(
    pkg_elem: &RawXmlElement,
    rels: &mut FragmentRels,
    blocks: &mut Vec<ClipBlock>,
) -> Result<(), CommandError> {
    let mut total_media = 0usize;
    let mut doc_elem: Option<&RawXmlElement> = None;

    for child in &pkg_elem.children {
        let RawXmlNode::Element(part) = child else {
            continue;
        };
        if part.local_name.as_ref() != "part" {
            continue;
        }
        let Some(name) = raw_attr(part, "name") else {
            continue;
        };
        if name == "/word/_rels/document.xml.rels" {
            collect_pkg_rels(part, rels);
        } else if name.starts_with("/word/media/") {
            collect_pkg_media(part, name, rels, &mut total_media)?;
        } else if name == "/word/document.xml" {
            doc_elem = find_pkg_xml_child(part, "document");
        }
    }

    if let Some(doc) = doc_elem {
        for child in &doc.children {
            if let RawXmlNode::Element(body) = child
                && body.local_name.as_ref() == "body"
            {
                parse_raw_wml_blocks(&body.children, rels, blocks, 0)?;
            }
        }
    }
    Ok(())
}

fn find_pkg_xml_child<'a>(part: &'a RawXmlElement, local: &str) -> Option<&'a RawXmlElement> {
    part.children.iter().find_map(|c| match c {
        RawXmlNode::Element(xd) if xd.local_name.as_ref() == "xmlData" => {
            xd.children.iter().find_map(|inner| match inner {
                RawXmlNode::Element(el) if el.local_name.as_ref() == local => Some(el),
                _ => None,
            })
        }
        _ => None,
    })
}

fn collect_pkg_rels(part: &RawXmlElement, rels: &mut FragmentRels) {
    let Some(root) = find_pkg_xml_child(part, "Relationships") else {
        return;
    };
    for child in &root.children {
        let RawXmlNode::Element(rel) = child else {
            continue;
        };
        if rel.local_name.as_ref() != "Relationship" {
            continue;
        }
        let Some(id) = raw_attr(rel, "Id") else {
            continue;
        };
        let Some(rel_type) = raw_attr(rel, "Type") else {
            continue;
        };
        let Some(target) = raw_attr(rel, "Target") else {
            continue;
        };
        let mode = raw_attr(rel, "TargetMode");
        if rel_type.ends_with(REL_HYPERLINK_SUFFIX) && mode == Some("External") {
            if let Some(clean) = sanitize_hyperlink_url(target) {
                rels.links.insert(id.to_owned(), clean);
            }
        } else if rel_type.ends_with(REL_IMAGE_SUFFIX) && mode != Some("External") {
            let norm = target.trim_start_matches('/');
            let full = if norm.starts_with("word/") {
                format!("/{norm}")
            } else {
                format!("/word/{norm}")
            };
            rels.image_targets.insert(id.to_owned(), full);
        }
    }
}

fn collect_pkg_media(
    part: &RawXmlElement,
    name: &str,
    rels: &mut FragmentRels,
    total_media: &mut usize,
) -> Result<(), CommandError> {
    let Some(bin_node) = part.children.iter().find_map(|c| match c {
        RawXmlNode::Element(e) if e.local_name.as_ref() == "binaryData" => Some(e),
        _ => None,
    }) else {
        return Ok(());
    };
    let mut b64 = String::new();
    for c in &bin_node.children {
        if let RawXmlNode::Text(t) = c {
            b64.push_str(t.trim());
        }
    }
    let remaining = MAX_CLIPBOARD_IMAGE_BYTES.saturating_sub(*total_media);
    let bytes = decode_bounded_base64(&b64, remaining)?;
    *total_media = total_media.saturating_add(bytes.len());
    if *total_media > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard embedded images exceed {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    let Some(mime) = detect_raster_mime(&bytes) else {
        return Ok(());
    };
    if decode_raster_image(&bytes).is_ok() {
        rels.media.insert(name.to_owned(), (bytes, mime.to_owned()));
    }
    Ok(())
}

fn parse_raw_wml_blocks(
    nodes: &[RawXmlNode],
    rels: &FragmentRels,
    blocks: &mut Vec<ClipBlock>,
    depth: usize,
) -> Result<(), CommandError> {
    if depth > 16 {
        return Err(CommandError::PayloadTooLarge(
            "OOXML fragment nesting too deep".to_owned(),
        ));
    }
    for node in nodes {
        let RawXmlNode::Element(el) = node else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        match el.local_name.as_ref() {
            "p" => blocks.push(ClipBlock::Paragraph(parse_raw_wml_para(
                el,
                rels,
                depth + 1,
            )?)),
            "tbl" => blocks.push(ClipBlock::Table(parse_raw_wml_table(el, rels, depth + 1)?)),
            "sdt" => {
                if let Some(RawXmlNode::Element(content)) = el.children.iter().find(|c| {
                    matches!(c, RawXmlNode::Element(e) if e.local_name.as_ref() == "sdtContent")
                }) {
                    parse_raw_wml_blocks(&content.children, rels, blocks, depth + 1)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn parse_raw_wml_para(
    p: &RawXmlElement,
    rels: &FragmentRels,
    depth: usize,
) -> Result<ClipParagraph, CommandError> {
    if depth > 32 {
        return Err(CommandError::PayloadTooLarge(
            "OOXML paragraph nesting too deep".to_owned(),
        ));
    }
    let mut ppr = Vec::new();
    let mut items = Vec::new();
    for child in &p.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        match el.local_name.as_ref() {
            "pPr" => ppr = extract_raw_ppr(el),
            "r" => parse_raw_wml_run(el, None, rels, &mut items)?,
            "hyperlink" => {
                let link = resolve_raw_hyperlink(el, rels);
                for inner in &el.children {
                    if let RawXmlNode::Element(re) = inner
                        && re.namespace == XmlNamespace::Wml
                        && re.local_name.as_ref() == "r"
                    {
                        parse_raw_wml_run(re, link.clone(), rels, &mut items)?;
                    }
                }
            }
            "ins" => {
                for inner in &el.children {
                    if let RawXmlNode::Element(re) = inner
                        && re.namespace == XmlNamespace::Wml
                        && re.local_name.as_ref() == "r"
                    {
                        parse_raw_wml_run(re, None, rels, &mut items)?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(ClipParagraph { ppr, items })
}

fn parse_raw_wml_run(
    r: &RawXmlElement,
    link: Option<ClipLink>,
    rels: &FragmentRels,
    items: &mut Vec<ClipInline>,
) -> Result<(), CommandError> {
    let mut rpr = Vec::new();
    for child in &r.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        match el.local_name.as_ref() {
            "rPr" => rpr = extract_raw_rpr(el),
            "t" => {
                let mut text = String::new();
                for tchild in &el.children {
                    if let RawXmlNode::Text(t) = tchild
                        && is_valid_xml_text(t)
                    {
                        text.push_str(&t.replace(['\r', '\n'], ""));
                    }
                }
                if !text.is_empty() {
                    items.push(ClipInline::Run {
                        text,
                        rpr: rpr.clone(),
                        link: link.clone(),
                    });
                }
            }
            "tab" => items.push(ClipInline::Tab {
                rpr: rpr.clone(),
                link: link.clone(),
            }),
            "br" | "cr" => items.push(ClipInline::Break {
                rpr: rpr.clone(),
                link: link.clone(),
            }),
            "drawing" => {
                if let Some(img) = extract_raw_drawing(el, rels)? {
                    items.push(ClipInline::Image(img));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn extract_raw_ppr(ppr: &RawXmlElement) -> Vec<OoxmlProperty> {
    let mut out = Vec::new();
    for child in &ppr.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        if rocx_store::ACCEPTED_PARAGRAPH_PROPERTIES.contains(&el.local_name.as_ref()) {
            upsert_prop(&mut out, raw_elem_to_ooxml_prop(el));
        }
    }
    out
}

fn extract_raw_rpr(rpr: &RawXmlElement) -> Vec<OoxmlProperty> {
    let mut out = Vec::new();
    for child in &rpr.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        if ACCEPTED_RUN_PROPERTIES.contains(&el.local_name.as_ref()) {
            upsert_prop(&mut out, raw_elem_to_ooxml_prop(el));
        }
    }
    out
}

fn raw_elem_to_ooxml_prop(el: &RawXmlElement) -> OoxmlProperty {
    let attrs = el
        .attributes
        .iter()
        .filter(|a| a.namespace == XmlNamespace::Wml || a.namespace == XmlNamespace::None)
        .filter(|a| is_valid_xml_text(&a.value))
        .map(|a| (a.local_name.as_ref(), a.value.as_ref()));
    OoxmlProperty::with_attrs(el.local_name.as_ref(), attrs)
}

fn resolve_raw_hyperlink(el: &RawXmlElement, rels: &FragmentRels) -> Option<ClipLink> {
    let url = el
        .attributes
        .iter()
        .find(|a| a.namespace == XmlNamespace::Rels && a.local_name.as_ref() == "id")
        .and_then(|a| rels.links.get(a.value.as_ref()).cloned());
    let anchor = raw_wml_attr(el, "anchor")
        .filter(|a| !a.is_empty() && is_valid_xml_text(a))
        .map(ToOwned::to_owned);
    let tooltip = raw_wml_attr(el, "tooltip")
        .filter(|t| is_valid_xml_text(t))
        .map(ToOwned::to_owned);
    if url.is_none() && anchor.is_none() {
        return None;
    }
    Some(ClipLink {
        url,
        anchor,
        tooltip,
    })
}

fn extract_raw_drawing(
    el: &RawXmlElement,
    rels: &FragmentRels,
) -> Result<Option<ClipImage>, CommandError> {
    let Some(rid) = find_raw_blip_embed(el, 0) else {
        return Ok(None);
    };
    let Some(target) = rels.image_targets.get(&rid) else {
        return Ok(None);
    };
    let Some((bytes, mime)) = rels.media.get(target) else {
        return Ok(None);
    };
    let (mut w, mut h, mut name, mut alt) = (914_400_i64, 914_400_i64, "Picture".to_owned(), None);
    walk_raw_drawing_meta(el, 0, &mut w, &mut h, &mut name, &mut alt);
    Ok(Some(ClipImage {
        bytes: bytes.clone(),
        content_type: mime.clone(),
        width_emu: w.clamp(9_525, MAX_DRAWING_EXTENT_EMU),
        height_emu: h.clamp(9_525, MAX_DRAWING_EXTENT_EMU),
        name,
        alt_text: alt,
    }))
}

fn find_raw_blip_embed(el: &RawXmlElement, depth: usize) -> Option<String> {
    if depth > 16 {
        return None;
    }
    if el.local_name.as_ref() == "blip"
        && let Some(a) = el
            .attributes
            .iter()
            .find(|a| a.namespace == XmlNamespace::Rels && a.local_name.as_ref() == "embed")
    {
        return Some(a.value.to_string());
    }
    el.children.iter().find_map(|c| match c {
        RawXmlNode::Element(ce) => find_raw_blip_embed(ce, depth + 1),
        _ => None,
    })
}

fn walk_raw_drawing_meta(
    el: &RawXmlElement,
    depth: usize,
    width: &mut i64,
    height: &mut i64,
    name: &mut String,
    alt: &mut Option<String>,
) {
    if depth > 12 {
        return;
    }
    if el.local_name.as_ref() == "extent" {
        if let Some(cx) = raw_attr(el, "cx").and_then(|v| v.parse::<i64>().ok()) {
            *width = cx;
        }
        if let Some(cy) = raw_attr(el, "cy").and_then(|v| v.parse::<i64>().ok()) {
            *height = cy;
        }
    } else if el.local_name.as_ref() == "docPr" {
        if let Some(n) = raw_attr(el, "name").filter(|s| !s.is_empty() && is_valid_xml_text(s)) {
            n.clone_into(name);
        }
        if let Some(d) = raw_attr(el, "descr").filter(|s| !s.is_empty() && is_valid_xml_text(s)) {
            *alt = Some(d.to_owned());
        }
    }
    for c in &el.children {
        if let RawXmlNode::Element(ce) = c {
            walk_raw_drawing_meta(ce, depth + 1, width, height, name, alt);
        }
    }
}

fn parse_raw_wml_table(
    tbl: &RawXmlElement,
    rels: &FragmentRels,
    depth: usize,
) -> Result<ClipTable, CommandError> {
    let mut column_widths_twips = Vec::new();
    let mut rows = Vec::new();
    for child in &tbl.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        if el.local_name.as_ref() == "tblGrid" {
            for gc in &el.children {
                if let RawXmlNode::Element(gce) = gc
                    && gce.local_name.as_ref() == "gridCol"
                    && let Some(w) = raw_wml_attr(gce, "w").and_then(|s| s.parse::<i32>().ok())
                {
                    column_widths_twips.push(w);
                }
            }
        } else if el.local_name.as_ref() == "tr" && rows.len() < MAX_TABLE_ROWS {
            let mut cells = Vec::new();
            for tc_node in &el.children {
                if let RawXmlNode::Element(tc) = tc_node
                    && tc.namespace == XmlNamespace::Wml
                    && tc.local_name.as_ref() == "tc"
                    && cells.len() < MAX_TABLE_COLS
                {
                    cells.push(parse_raw_wml_cell(tc, rels, depth + 1)?);
                }
            }
            if !cells.is_empty() {
                rows.push(cells);
            }
        }
    }
    Ok(ClipTable {
        column_widths_twips,
        rows,
    })
}

fn parse_raw_wml_cell(
    tc: &RawXmlElement,
    rels: &FragmentRels,
    depth: usize,
) -> Result<ClipCell, CommandError> {
    let mut cell = ClipCell {
        colspan: 1,
        rowspan: 1,
        ..Default::default()
    };
    for child in &tc.children {
        let RawXmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        if el.local_name.as_ref() == "tcPr" {
            for pr in &el.children {
                let RawXmlNode::Element(pre) = pr else {
                    continue;
                };
                if pre.local_name.as_ref() == "gridSpan"
                    && let Some(gs) = raw_wml_attr(pre, "val").and_then(|v| v.parse::<usize>().ok())
                {
                    cell.colspan = gs.clamp(1, MAX_TABLE_COLS);
                } else if pre.local_name.as_ref() == "shd" {
                    cell.fill_hex = raw_wml_attr(pre, "fill").and_then(normalize_hex_color);
                } else if pre.local_name.as_ref() == "vAlign" {
                    cell.v_align = raw_wml_attr(pre, "val").and_then(|v| match v {
                        "top" => Some(TableCellVerticalAlignment::Top),
                        "center" => Some(TableCellVerticalAlignment::Center),
                        "bottom" => Some(TableCellVerticalAlignment::Bottom),
                        _ => None,
                    });
                }
            }
        } else if el.local_name.as_ref() == "p" {
            cell.paragraphs
                .push(parse_raw_wml_para(el, rels, depth + 1)?);
        }
    }
    if cell.paragraphs.is_empty() {
        cell.paragraphs.push(ClipParagraph::default());
    }
    Ok(cell)
}

fn raw_attr<'a>(el: &'a RawXmlElement, name: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == name)
        .map(|a| a.value.as_ref())
}

fn raw_wml_attr<'a>(el: &'a RawXmlElement, name: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| {
            a.local_name.as_ref() == name
                && (a.namespace == XmlNamespace::Wml || a.namespace == XmlNamespace::None)
        })
        .map(|a| a.value.as_ref())
}

// ---------- 2. Bounded Tolerant Word HTML Parser ----------

#[derive(Clone)]
struct HtmlStyleFrame {
    tag: String,
    rpr: Vec<OoxmlProperty>,
    link: Option<ClipLink>,
    ignored: bool,
}

struct HtmlTableBuilder {
    rows: Vec<Vec<ClipCell>>,
    in_row: bool,
    current_cell: Option<ClipCell>,
}

struct HtmlParseState {
    stack: Vec<HtmlStyleFrame>,
    node_count: usize,
    total_image_bytes: usize,
    blocks: Vec<ClipBlock>,
    active_para: Option<ClipParagraph>,
    active_table: Option<HtmlTableBuilder>,
    table_depth: usize,
}

impl HtmlParseState {
    fn is_ignored(&self) -> bool {
        self.stack.iter().any(|f| f.ignored)
    }

    fn effective_rpr(&self) -> Vec<OoxmlProperty> {
        let mut by_name: BTreeMap<String, OoxmlProperty> = BTreeMap::new();
        for frame in &self.stack {
            for prop in &frame.rpr {
                by_name.insert(prop.local_name.clone(), prop.clone());
            }
        }
        by_name.into_values().collect()
    }

    fn effective_link(&self) -> Option<ClipLink> {
        self.stack.iter().rev().find_map(|f| f.link.clone())
    }

    fn flush_active_para(&mut self, force_even_empty: bool) {
        let Some(p) = self.active_para.take() else {
            return;
        };
        if !force_even_empty && p.items.is_empty() {
            return;
        }
        if let Some(tbl) = &mut self.active_table
            && let Some(cell) = &mut tbl.current_cell
        {
            cell.paragraphs.push(p);
        } else if self.active_table.is_none() {
            self.blocks.push(ClipBlock::Paragraph(p));
        }
    }

    fn ensure_para_mut(&mut self) -> &mut ClipParagraph {
        self.active_para.get_or_insert_with(ClipParagraph::default)
    }

    fn push_inline(&mut self, item: ClipInline) {
        self.ensure_para_mut().items.push(item);
    }
}

fn parse_word_html(html: &str) -> Result<ClipDocument, CommandError> {
    reject_suspicious_doctype_or_entity(html)?;
    let fragment = extract_cf_html_fragment(html);

    let mut reader = Reader::from_str(fragment);
    reader.config_mut().check_end_names = false;
    reader.config_mut().allow_unmatched_ends = true;

    let mut state = HtmlParseState {
        stack: Vec::new(),
        node_count: 0,
        total_image_bytes: 0,
        blocks: Vec::new(),
        active_para: None,
        active_table: None,
        table_depth: 0,
    };

    loop {
        let event = reader
            .read_event()
            .map_err(|e| CommandError::BadRequest(format!("malformed clipboard HTML: {e}")))?;
        match event {
            Event::Eof => break,
            Event::DocType(d) => validate_html_doctype_str(d.as_ref())?,
            Event::Start(e) => handle_html_start(&e, false, &mut state)?,
            Event::Empty(e) => handle_html_start(&e, true, &mut state)?,
            Event::End(e) => handle_html_end(e.name().as_ref(), &mut state),
            Event::Text(t) => {
                if !state.is_ignored() {
                    let text = t.xml10_content();
                    handle_html_text(&text, &mut state);
                }
            }
            Event::CData(c) => {
                if !state.is_ignored() {
                    handle_html_text(c.as_ref(), &mut state);
                }
            }
            Event::GeneralRef(r) => {
                if !state.is_ignored() {
                    let resolved = resolve_html_entity(r.as_ref())?;
                    handle_html_text(&resolved, &mut state);
                }
            }
            Event::Comment(_) | Event::Decl(_) | Event::PI(_) => {}
        }
    }

    state.flush_active_para(false);
    finish_html_table(&mut state);
    Ok(ClipDocument {
        blocks: state.blocks,
    })
}

fn reject_suspicious_doctype_or_entity(html: &str) -> Result<(), CommandError> {
    let prefix_end = html.floor_char_boundary(html.len().min(4096));
    let lower = html[..prefix_end].to_ascii_lowercase();
    if lower.contains("<!entity")
        || (lower.contains("<!doctype") && (lower.contains('[') || lower.contains("system ")))
    {
        return Err(CommandError::BadRequest(
            "blocked DTD/ENTITY declaration in clipboard HTML".to_owned(),
        ));
    }
    Ok(())
}

fn validate_html_doctype_str(text: &str) -> Result<(), CommandError> {
    let lower = text.to_ascii_lowercase();
    if lower.contains('[')
        || lower.contains("<!entity")
        || lower.contains("system")
        || lower.contains("element")
        || lower.contains("attlist")
        || lower.contains("notation")
    {
        return Err(CommandError::BadRequest(
            "blocked unsafe DOCTYPE subset in clipboard HTML".to_owned(),
        ));
    }
    Ok(())
}

fn extract_cf_html_fragment(html: &str) -> &str {
    const START: &str = "<!--StartFragment-->";
    const END: &str = "<!--EndFragment-->";
    if let Some(s) = html.find(START)
        && let Some(rel_e) = html[s + START.len()..].find(END)
    {
        return &html[s + START.len()..s + START.len() + rel_e];
    }
    html
}

fn is_void_html_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_ignored_html_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script"
            | "style"
            | "iframe"
            | "frame"
            | "frameset"
            | "object"
            | "embed"
            | "applet"
            | "noscript"
            | "template"
            | "head"
            | "title"
            | "svg"
            | "math"
            | "textarea"
            | "select"
            | "option"
    )
}

fn handle_html_start(
    e: &quick_xml::events::BytesStart<'_>,
    empty_tag: bool,
    state: &mut HtmlParseState,
) -> Result<(), CommandError> {
    state.node_count += 1;
    if state.node_count > MAX_CLIPBOARD_NODES {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard HTML node count exceeds {MAX_CLIPBOARD_NODES}"
        )));
    }

    let tag = e.name().as_ref().to_ascii_lowercase();
    let is_void = empty_tag || is_void_html_tag(&tag);
    if !is_void && state.stack.len() >= MAX_CLIPBOARD_HTML_DEPTH {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard HTML nesting exceeds {MAX_CLIPBOARD_HTML_DEPTH}"
        )));
    }

    let ignored = state.is_ignored() || is_ignored_html_tag(&tag);
    if ignored {
        if !is_void {
            state.stack.push(HtmlStyleFrame {
                tag,
                rpr: Vec::new(),
                link: None,
                ignored: true,
            });
        }
        return Ok(());
    }

    let frame = build_html_frame(&tag, e, state)?;
    if tag == "br" {
        let rpr = state.effective_rpr();
        let link = state.effective_link();
        state.push_inline(ClipInline::Break { rpr, link });
    } else if tag == "img" {
        if let Some(img) = parse_html_img(e, &mut state.total_image_bytes)? {
            state.push_inline(ClipInline::Image(img));
        }
    } else if matches!(
        tag.as_str(),
        "p" | "div" | "li" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
    ) {
        state.flush_active_para(false);
        let ppr = extract_html_block_ppr(&tag, e);
        state.active_para = Some(ClipParagraph {
            ppr,
            items: Vec::new(),
        });
    } else if tag == "table" {
        if !is_void {
            state.table_depth += 1;
            if state.table_depth == 1 && state.active_table.is_none() {
                state.flush_active_para(false);
                state.active_table = Some(HtmlTableBuilder {
                    rows: Vec::new(),
                    in_row: false,
                    current_cell: None,
                });
            }
        }
    } else if tag == "tr" {
        if state.table_depth == 1 {
            start_html_table_row(state);
        }
    } else if (tag == "td" || tag == "th") && state.table_depth == 1 {
        start_html_table_cell(e, state);
    }

    if !is_void {
        state.stack.push(frame);
    }
    Ok(())
}

fn handle_html_end(raw_name: &str, state: &mut HtmlParseState) {
    let tag = raw_name.to_ascii_lowercase();
    if let Some(pos) = state.stack.iter().rposition(|f| f.tag == tag) {
        let popped: Vec<_> = state.stack.drain(pos..).collect();
        for f in popped.into_iter().rev() {
            if f.ignored {
                continue;
            }
            if matches!(
                f.tag.as_str(),
                "p" | "div" | "li" | "blockquote" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
            ) {
                state.flush_active_para(true);
            } else if f.tag == "td" || f.tag == "th" {
                if state.table_depth == 1 {
                    finish_html_table_cell(state);
                }
            } else if f.tag == "tr" {
                if state.table_depth == 1 {
                    finish_html_table_row(state);
                }
            } else if f.tag == "table" {
                if state.table_depth == 1 {
                    finish_html_table(state);
                }
                state.table_depth = state.table_depth.saturating_sub(1);
            }
        }
    }
}

fn build_html_frame(
    tag: &str,
    e: &quick_xml::events::BytesStart<'_>,
    _state: &mut HtmlParseState,
) -> Result<HtmlStyleFrame, CommandError> {
    let mut rpr = tag_default_rpr(tag);
    let mut link = None;
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_ascii_lowercase();
        if key.starts_with("on") || matches!(key.as_str(), "srcdoc" | "formaction") {
            continue;
        }
        let val = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .unwrap_or_default();
        if key == "style" {
            parse_inline_css_into_rpr(&val, &mut rpr);
        } else if key == "href" && tag == "a" {
            if let Some(safe) = sanitize_hyperlink_url(&val) {
                link = Some(ClipLink {
                    url: Some(safe),
                    anchor: None,
                    tooltip: None,
                });
            }
        } else if tag == "font" && key == "face" {
            if let Some(fam) = sanitize_css_font_family(&val) {
                upsert_prop(
                    &mut rpr,
                    OoxmlProperty::with_attrs(
                        "rFonts",
                        [("ascii", fam.as_str()), ("hAnsi", fam.as_str())],
                    ),
                );
            }
        } else if tag == "font"
            && key == "color"
            && let Some(hex) = parse_css_color(&val)
        {
            upsert_prop(&mut rpr, OoxmlProperty::val("color", hex));
        }
    }
    Ok(HtmlStyleFrame {
        tag: tag.to_owned(),
        rpr,
        link,
        ignored: false,
    })
}

fn tag_default_rpr(tag: &str) -> Vec<OoxmlProperty> {
    match tag {
        "b" | "strong" => vec![OoxmlProperty::flag("b")],
        "i" | "em" => vec![OoxmlProperty::flag("i")],
        "u" | "ins" => vec![OoxmlProperty::val("u", "single")],
        "s" | "del" | "strike" => vec![OoxmlProperty::flag("strike")],
        "sup" => vec![OoxmlProperty::val("vertAlign", "superscript")],
        "sub" => vec![OoxmlProperty::val("vertAlign", "subscript")],
        "h1" => vec![OoxmlProperty::flag("b"), OoxmlProperty::val("sz", "32")],
        "h2" => vec![OoxmlProperty::flag("b"), OoxmlProperty::val("sz", "26")],
        "h3" => vec![OoxmlProperty::flag("b"), OoxmlProperty::val("sz", "24")],
        "th" => vec![OoxmlProperty::flag("b")],
        _ => Vec::new(),
    }
}

fn extract_html_block_ppr(tag: &str, e: &quick_xml::events::BytesStart<'_>) -> Vec<OoxmlProperty> {
    let mut ppr = Vec::new();
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_ascii_lowercase();
        if key == "align" {
            let val = attr
                .normalized_value(XmlVersion::Implicit1_0)
                .unwrap_or_default()
                .to_ascii_lowercase();
            if let Some(jc) = map_css_align(&val) {
                upsert_prop(&mut ppr, OoxmlProperty::val("jc", jc));
            }
        } else if key == "style" {
            let val = attr
                .normalized_value(XmlVersion::Implicit1_0)
                .unwrap_or_default();
            for (k, v) in parse_css_decls(&val) {
                if k == "text-align"
                    && let Some(jc) = map_css_align(&v.to_ascii_lowercase())
                {
                    upsert_prop(&mut ppr, OoxmlProperty::val("jc", jc));
                } else if (k == "background-color" || k == "background")
                    && let Some(hex) = parse_css_color(&v)
                {
                    upsert_prop(
                        &mut ppr,
                        OoxmlProperty::with_attrs(
                            "shd",
                            [("val", "clear"), ("color", "auto"), ("fill", hex.as_str())],
                        ),
                    );
                }
            }
        }
    }
    let _ = tag;
    ppr
}

fn parse_html_img(
    e: &quick_xml::events::BytesStart<'_>,
    total_image_bytes: &mut usize,
) -> Result<Option<ClipImage>, CommandError> {
    let mut src: Option<String> = None;
    let mut alt: Option<String> = None;
    let mut px_w: Option<i64> = None;
    let mut px_h: Option<i64> = None;

    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_ascii_lowercase();
        if key.starts_with("on") {
            continue;
        }
        let val = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .unwrap_or_default();
        match key.as_str() {
            "src" => src = Some(val.into_owned()),
            "alt" if is_valid_xml_text(&val) && !val.is_empty() => alt = Some(val.into_owned()),
            "width" => px_w = val.trim().trim_end_matches("px").parse::<i64>().ok(),
            "height" => px_h = val.trim().trim_end_matches("px").parse::<i64>().ok(),
            _ => {}
        }
    }

    let Some(raw_src) = src else {
        return Ok(None);
    };
    let trimmed = raw_src.trim();
    let Some((mime, b64)) = parse_allowed_data_image_uri(trimmed) else {
        // Strictly block http://, https://, file://, \\UNC, javascript:, data:image/svg+xml, etc.
        return Ok(None);
    };
    let remaining = MAX_CLIPBOARD_IMAGE_BYTES.saturating_sub(*total_image_bytes);
    let bytes = match decode_bounded_base64(b64, remaining) {
        Ok(b) => b,
        Err(CommandError::BadRequest(_)) => return Ok(None),
        Err(err) => return Err(err),
    };
    *total_image_bytes = total_image_bytes.saturating_add(bytes.len());
    if *total_image_bytes > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "clipboard HTML images exceed {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    let Ok(decoded) = decode_raster_image(&bytes) else {
        return Ok(None);
    };
    if detect_raster_mime(&bytes) != Some(mime) {
        return Ok(None);
    }
    let (width_emu, height_emu) = scale_image_dims(
        px_w.unwrap_or(i64::from(decoded.width_px)),
        px_h.unwrap_or(i64::from(decoded.height_px)),
    );
    Ok(Some(ClipImage {
        bytes,
        content_type: mime.to_owned(),
        width_emu,
        height_emu,
        name: "Pasted Image".to_owned(),
        alt_text: alt,
    }))
}

fn parse_allowed_data_image_uri(uri: &str) -> Option<(&'static str, &str)> {
    let scheme = uri.get(..5)?;
    if !scheme.eq_ignore_ascii_case("data:") {
        return None;
    }
    let rest = uri[5..].trim_start();
    let (header, data) = rest.split_once(',')?;
    let mut parts = header.split(';');
    let mime_raw = parts.next()?.trim().to_ascii_lowercase();
    let mime = match mime_raw.as_str() {
        "image/png" => "image/png",
        "image/jpeg" => "image/jpeg",
        "image/gif" => "image/gif",
        "image/webp" => "image/webp",
        "image/jxl" => "image/jxl",
        _ => return None,
    };
    let has_base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    has_base64.then_some((mime, data))
}

fn handle_html_text(text: &str, state: &mut HtmlParseState) {
    if state
        .active_table
        .as_ref()
        .is_some_and(|t| t.current_cell.is_none())
    {
        return;
    }
    let clean: Cow<'_, str> =
        if text.bytes().all(|b| b >= 0x20 && b != 0x7F) && is_valid_xml_text(text) {
            Cow::Borrowed(text)
        } else {
            let mut buf = String::with_capacity(text.len());
            let mut char_buf = [0u8; 4];
            for c in text.chars() {
                if c != '\r' && c != '\n' && is_valid_xml_text(c.encode_utf8(&mut char_buf)) {
                    buf.push(c);
                }
            }
            Cow::Owned(buf)
        };
    if clean.is_empty() {
        return;
    }
    if state.active_para.is_none() && clean.chars().all(char::is_whitespace) {
        return;
    }
    let rpr = state.effective_rpr();
    let link = state.effective_link();
    for (idx, chunk) in clean.split('\t').enumerate() {
        if idx > 0 {
            state.push_inline(ClipInline::Tab {
                rpr: rpr.clone(),
                link: link.clone(),
            });
        }
        if !chunk.is_empty() {
            state.push_inline(ClipInline::Run {
                text: chunk.to_owned(),
                rpr: rpr.clone(),
                link: link.clone(),
            });
        }
    }
}

fn start_html_table_row(state: &mut HtmlParseState) {
    let Some(tbl) = &mut state.active_table else {
        return;
    };
    if tbl.rows.len() < MAX_TABLE_ROWS && !tbl.in_row {
        tbl.rows.push(Vec::new());
        tbl.in_row = true;
    }
}

fn start_html_table_cell(e: &quick_xml::events::BytesStart<'_>, state: &mut HtmlParseState) {
    state.flush_active_para(false);
    let Some(tbl) = &mut state.active_table else {
        return;
    };
    if !tbl.in_row {
        if tbl.rows.len() >= MAX_TABLE_ROWS {
            return;
        }
        tbl.rows.push(Vec::new());
        tbl.in_row = true;
    }
    let mut cell = ClipCell {
        colspan: 1,
        rowspan: 1,
        ..Default::default()
    };
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_ascii_lowercase();
        let val = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .unwrap_or_default();
        if key == "colspan"
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cell.colspan = n.clamp(1, MAX_TABLE_COLS);
        } else if key == "rowspan"
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cell.rowspan = n.clamp(1, MAX_TABLE_ROWS);
        } else if key == "style" {
            for (ck, cv) in parse_css_decls(&val) {
                if (ck == "background-color" || ck == "background")
                    && let Some(hex) = parse_css_color(&cv)
                {
                    cell.fill_hex = Some(hex);
                } else if ck == "vertical-align" {
                    cell.v_align = match cv.to_ascii_lowercase().as_str() {
                        "top" => Some(TableCellVerticalAlignment::Top),
                        "middle" | "center" => Some(TableCellVerticalAlignment::Center),
                        "bottom" => Some(TableCellVerticalAlignment::Bottom),
                        _ => None,
                    };
                }
            }
        }
    }
    tbl.current_cell = Some(cell);
}

fn finish_html_table_cell(state: &mut HtmlParseState) {
    state.flush_active_para(false);
    let Some(tbl) = &mut state.active_table else {
        return;
    };
    let Some(mut cell) = tbl.current_cell.take() else {
        return;
    };
    if cell.paragraphs.is_empty() {
        cell.paragraphs.push(ClipParagraph::default());
    }
    if let Some(row) = tbl.rows.last_mut()
        && row.len() < MAX_TABLE_COLS
    {
        row.push(cell);
    }
}

fn finish_html_table_row(state: &mut HtmlParseState) {
    finish_html_table_cell(state);
    if let Some(tbl) = &mut state.active_table {
        tbl.in_row = false;
    }
}

fn finish_html_table(state: &mut HtmlParseState) {
    finish_html_table_row(state);
    let Some(tbl) = state.active_table.take() else {
        return;
    };
    if !tbl.rows.is_empty() {
        state.blocks.push(ClipBlock::Table(ClipTable {
            column_widths_twips: Vec::new(),
            rows: tbl.rows,
        }));
    }
}

fn resolve_html_entity(name: &str) -> Result<String, CommandError> {
    if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
        let code = u32::from_str_radix(hex, 16)
            .map_err(|_| CommandError::BadRequest("invalid HTML numeric entity".to_owned()))?;
        return char::from_u32(code)
            .map(|c| c.to_string())
            .ok_or_else(|| CommandError::BadRequest("invalid HTML codepoint".to_owned()));
    }
    if let Some(dec) = name.strip_prefix('#') {
        let code = dec
            .parse::<u32>()
            .map_err(|_| CommandError::BadRequest("invalid HTML numeric entity".to_owned()))?;
        return char::from_u32(code)
            .map(|c| c.to_string())
            .ok_or_else(|| CommandError::BadRequest("invalid HTML codepoint".to_owned()));
    }
    let ch = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" => "'",
        "nbsp" => "\u{00A0}",
        "ndash" => "\u{2013}",
        "mdash" => "\u{2014}",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201C}",
        "rdquo" => "\u{201D}",
        "hellip" => "\u{2026}",
        "copy" => "\u{00A9}",
        "reg" => "\u{00AE}",
        "trade" => "\u{2122}",
        _ => {
            return Err(CommandError::BadRequest(format!(
                "blocked custom HTML entity `&{name};`"
            )));
        }
    };
    Ok(ch.to_owned())
}

// ---------- 3. PNG & Plain Text Parsers ----------

fn parse_png_bytes(bytes: &[u8]) -> Result<ClipDocument, CommandError> {
    if bytes.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "PNG clipboard payload exceeds {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    let decoded = decode_raster_image(bytes)
        .map_err(|e| CommandError::BadRequest(format!("invalid clipboard raster image: {e}")))?;
    let mime = detect_raster_mime(bytes).unwrap_or("image/png");
    let (width_emu, height_emu) =
        scale_image_dims(i64::from(decoded.width_px), i64::from(decoded.height_px));
    Ok(ClipDocument {
        blocks: vec![ClipBlock::Paragraph(ClipParagraph {
            ppr: Vec::new(),
            items: vec![ClipInline::Image(ClipImage {
                bytes: bytes.to_vec(),
                content_type: mime.to_owned(),
                width_emu,
                height_emu,
                name: "Pasted Image".to_owned(),
                alt_text: None,
            })],
        })],
    })
}

fn parse_plain_text(text: &str) -> ClipDocument {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = Vec::new();
    for line in normalized.split('\n') {
        let mut items = Vec::new();
        for (idx, chunk) in line.split('\t').enumerate() {
            if idx > 0 {
                items.push(ClipInline::Tab {
                    rpr: Vec::new(),
                    link: None,
                });
            }
            let safe: String = chunk
                .chars()
                .filter(|c| {
                    let mut buf = [0u8; 4];
                    is_valid_xml_text(c.encode_utf8(&mut buf))
                })
                .collect();
            if !safe.is_empty() {
                items.push(ClipInline::Run {
                    text: safe,
                    rpr: Vec::new(),
                    link: None,
                });
            }
        }
        blocks.push(ClipBlock::Paragraph(ClipParagraph {
            ppr: Vec::new(),
            items,
        }));
    }
    ClipDocument { blocks }
}

// ---------- 4. CSS / Property Sanitizers ----------

fn parse_css_decls(style: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for decl in style.split(';') {
        let Some((k, v)) = decl.split_once(':') else {
            continue;
        };
        let key = k.trim().to_ascii_lowercase();
        let val = v.trim();
        let val_lower = val.to_ascii_lowercase();
        if val_lower.contains("url(")
            || val_lower.contains("expression(")
            || val_lower.contains("@import")
        {
            continue;
        }
        if !key.is_empty() && !val.is_empty() {
            out.push((key, val.to_owned()));
        }
    }
    out
}

fn parse_inline_css_into_rpr(style: &str, rpr: &mut Vec<OoxmlProperty>) {
    for (k, v) in parse_css_decls(style) {
        let low = v.to_ascii_lowercase();
        match k.as_str() {
            "font-weight" if low == "bold" || low.parse::<u32>().is_ok_and(|n| n >= 600) => {
                upsert_prop(rpr, OoxmlProperty::flag("b"));
            }
            "font-style" if low == "italic" || low == "oblique" => {
                upsert_prop(rpr, OoxmlProperty::flag("i"));
            }
            "text-decoration" | "text-decoration-line" => {
                if low.contains("underline") {
                    upsert_prop(rpr, OoxmlProperty::val("u", "single"));
                }
                if low.contains("line-through") {
                    upsert_prop(rpr, OoxmlProperty::flag("strike"));
                }
            }
            "vertical-align" if low == "super" => {
                upsert_prop(rpr, OoxmlProperty::val("vertAlign", "superscript"));
            }
            "vertical-align" if low == "sub" => {
                upsert_prop(rpr, OoxmlProperty::val("vertAlign", "subscript"));
            }
            "color" => {
                if let Some(hex) = parse_css_color(&v) {
                    upsert_prop(rpr, OoxmlProperty::val("color", hex));
                }
            }
            "font-size" => {
                if let Some(hp) = parse_css_font_size_half_pt(&low) {
                    upsert_prop(rpr, OoxmlProperty::val("sz", hp.to_string()));
                }
            }
            "font-family" => {
                if let Some(fam) = sanitize_css_font_family(&v) {
                    upsert_prop(
                        rpr,
                        OoxmlProperty::with_attrs(
                            "rFonts",
                            [("ascii", fam.as_str()), ("hAnsi", fam.as_str())],
                        ),
                    );
                }
            }
            _ => {}
        }
    }
}

fn map_css_align(val: &str) -> Option<&'static str> {
    match val.trim() {
        "left" | "start" => Some("left"),
        "center" => Some("center"),
        "right" | "end" => Some("right"),
        "justify" => Some("both"),
        _ => None,
    }
}

fn sanitize_css_font_family(raw: &str) -> Option<String> {
    let first = raw.split(',').next()?.trim();
    let unquoted = first.trim_matches(|c| c == '\'' || c == '"').trim();
    if unquoted.is_empty() || unquoted.len() > 64 {
        return None;
    }
    if unquoted
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.'))
    {
        Some(unquoted.to_owned())
    } else {
        None
    }
}

fn parse_css_font_size_half_pt(val: &str) -> Option<u32> {
    if let Some(pt_str) = val.strip_suffix("pt") {
        let pt: f64 = pt_str.trim().parse().ok()?;
        if pt.is_finite() && (1.0..=1638.0).contains(&pt) {
            return Some((pt * 2.0).round() as u32);
        }
    } else if let Some(px_str) = val.strip_suffix("px") {
        let px: f64 = px_str.trim().parse().ok()?;
        let pt = px * 0.75;
        if pt.is_finite() && (1.0..=1638.0).contains(&pt) {
            return Some((pt * 2.0).round() as u32);
        }
    }
    None
}

fn parse_css_color(raw: &str) -> Option<String> {
    let s = raw.trim();
    if let Some(hex) = s.strip_prefix('#') {
        return normalize_hex_color(hex);
    }
    if let Some(inner) = s
        .strip_prefix("rgb(")
        .or_else(|| s.strip_prefix("RGB("))
        .and_then(|r| r.strip_suffix(')'))
    {
        let mut parts = inner.split(',');
        let r: u8 = parts.next()?.trim().parse().ok()?;
        let g: u8 = parts.next()?.trim().parse().ok()?;
        let b: u8 = parts.next()?.trim().parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        return Some(format!("{r:02X}{g:02X}{b:02X}"));
    }
    None
}

fn normalize_hex_color(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.len() == 6 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(s.to_ascii_uppercase());
    }
    if s.len() == 3 && s.chars().all(|c| c.is_ascii_hexdigit()) {
        let b = s.as_bytes();
        return Some(
            format!(
                "{0}{0}{1}{1}{2}{2}",
                b[0] as char, b[1] as char, b[2] as char
            )
            .to_ascii_uppercase(),
        );
    }
    None
}

fn highlight_name_to_hex(name: &str) -> Option<&'static str> {
    match name {
        "yellow" => Some("FFFF00"),
        "green" => Some("00FF00"),
        "cyan" => Some("00FFFF"),
        "magenta" => Some("FF00FF"),
        "blue" => Some("0000FF"),
        "red" => Some("FF0000"),
        "darkBlue" => Some("000080"),
        "darkCyan" => Some("008080"),
        "darkGreen" => Some("008000"),
        "darkMagenta" => Some("800080"),
        "darkRed" => Some("800000"),
        "darkYellow" => Some("808000"),
        "darkGray" => Some("808080"),
        "lightGray" => Some("C0C0C0"),
        "black" => Some("000000"),
        _ => None,
    }
}

fn scale_image_dims(w_px: i64, h_px: i64) -> (i64, i64) {
    let mut w = w_px.max(1).saturating_mul(EMU_PER_PX);
    let mut h = h_px.max(1).saturating_mul(EMU_PER_PX);
    if w > MAX_PASTED_IMAGE_WIDTH_EMU {
        let ratio = (h as f64) / (w as f64);
        w = MAX_PASTED_IMAGE_WIDTH_EMU;
        h = ((w as f64) * ratio).round() as i64;
    }
    if h > MAX_PASTED_IMAGE_HEIGHT_EMU {
        let ratio = (w as f64) / (h as f64);
        h = MAX_PASTED_IMAGE_HEIGHT_EMU;
        w = ((h as f64) * ratio).round() as i64;
    }
    (
        w.clamp(9_525, MAX_PASTED_IMAGE_WIDTH_EMU),
        h.clamp(9_525, MAX_PASTED_IMAGE_HEIGHT_EMU),
    )
}

pub(crate) fn decode_bounded_base64_labeled(
    input: &str,
    max_bytes: usize,
    label: &str,
) -> Result<Vec<u8>, CommandError> {
    let max_encoded = max_bytes.div_ceil(3).saturating_mul(4);
    let mut non_ws = 0usize;
    for b in input.bytes() {
        if !b.is_ascii_whitespace() {
            non_ws += 1;
            if non_ws > max_encoded {
                return Err(CommandError::PayloadTooLarge(format!(
                    "{label} exceeds {max_bytes} bytes"
                )));
            }
        }
    }
    let mut compact = Vec::with_capacity(non_ws);
    for b in input.bytes() {
        if !b.is_ascii_whitespace() {
            compact.push(b);
        }
    }
    let decoded = BASE64_STANDARD
        .decode(&compact)
        .map_err(|_| CommandError::BadRequest(format!("invalid {label} data")))?;
    if decoded.len() > max_bytes {
        return Err(CommandError::PayloadTooLarge(format!(
            "decoded {label} exceeds {max_bytes} bytes"
        )));
    }
    Ok(decoded)
}

fn decode_bounded_base64(input: &str, max_bytes: usize) -> Result<Vec<u8>, CommandError> {
    decode_bounded_base64_labeled(input, max_bytes, "clipboard base64 image")
}

fn upsert_prop(list: &mut Vec<OoxmlProperty>, prop: OoxmlProperty) {
    if let Some(existing) = list.iter_mut().find(|p| p.local_name == prop.local_name) {
        *existing = prop;
    } else {
        list.push(prop);
    }
}

fn is_toggle_on(prop: &OoxmlProperty) -> bool {
    prop.attributes
        .get("val")
        .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
}

fn escape_html_text(s: &str) -> Result<Cow<'_, str>, CommandError> {
    escape_xml(s).map_err(|e| CommandError::BadRequest(format!("invalid clipboard text: {e}")))
}

fn escape_html_attr(s: &str) -> Result<Cow<'_, str>, CommandError> {
    escape_xml_attr(s)
        .map_err(|e| CommandError::BadRequest(format!("invalid clipboard attribute: {e}")))
}

// ---------- 5. Atomic Single-Undo Materializer ----------

fn doc_is_tracked_compatible(doc: &ClipDocument) -> bool {
    doc.blocks.iter().all(|blk| match blk {
        ClipBlock::Paragraph(p) => p
            .items
            .iter()
            .all(|item| matches!(item, ClipInline::Run { link: None, .. })),
        ClipBlock::Table(_) => false,
    })
}

fn materialize_clip_document(
    session: &mut EditorSession,
    doc: &ClipDocument,
    mode: PasteMode,
) -> Result<bool, CommandError> {
    let effective_doc = if mode == PasteMode::KeepTextOnly {
        flatten_doc_to_plain(doc)?
    } else {
        doc.clone()
    };

    session.run_protected_op("import_clipboard_payload", |session| {
        if session.ime().active().is_some() {
            let _ = session.commit_ime_composition(None)?;
        }
        let story = session.selection().story().clone();
        let sel = session.selection().clone();
        let ordered = session.ordered_selection();
        let dest_rpr = snapshot_dest_run_props(session, &story);
        let tracked = session.tracked_authoring_config_opt();
        if tracked.is_some()
            && (sel.selected_drawing().is_some() || !doc_is_tracked_compatible(&effective_doc))
        {
            return Err(CommandError::Rejected(
                StoreRejection::TrackedChangesUnsupported,
            ));
        }
        let markup_mode = session.markup_mode();
        let markup_filter = session.markup_filter().clone();
        let selection_before = Some(session.final_selection_mark());

        let (changed, cursor_para, cursor_final_off) =
            session.with_atomic_package_undo(story.clone(), selection_before, |store| {
                let res = materialize_inner(
                    store,
                    &story,
                    &sel,
                    &ordered,
                    &effective_doc,
                    &dest_rpr,
                    MaterializeConfig {
                        paste_mode: mode,
                        markup_mode,
                        markup_filter: &markup_filter,
                        tracked: tracked.as_ref(),
                    },
                )?;
                let mark = SelectionMark {
                    paragraph_id: res.1,
                    start: res.2,
                    end: res.2,
                };
                Ok((res, Some(mark)))
            })?;
        let proj_off = session.final_to_projected_offset(&story, cursor_para, cursor_final_off);
        let next_sel = DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id: ordered.start.part_id,
                paragraph_id: cursor_para,
                utf16_offset: proj_off,
            },
        );
        session.set_selection(next_sel)?;
        Ok(changed)
    })
}

fn flatten_doc_to_plain(doc: &ClipDocument) -> Result<ClipDocument, CommandError> {
    let plain = render_plain_text(doc)?;
    Ok(parse_plain_text(&plain))
}

fn snapshot_dest_run_props(session: &EditorSession, story: &StoryScope) -> Vec<OoxmlProperty> {
    if let Some(pending) = session.pending_run_props() {
        return pending.to_vec();
    }
    let ordered = session.ordered_selection();
    let final_off = session.projected_to_final_caret(
        story,
        ordered.start.paragraph_id,
        usize::try_from(ordered.start.utf16_offset).unwrap_or(0),
    );
    let Some(part) = story_part(session.package(), story) else {
        return Vec::new();
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return Vec::new();
    };
    extract_run_d8_props_at_offset(para, final_off)
}

#[derive(Clone, Copy)]
struct MaterializeConfig<'a> {
    paste_mode: PasteMode,
    markup_mode: MarkupViewMode,
    markup_filter: &'a MarkupFilter,
    tracked: Option<&'a TrackedAuthoringConfig>,
}

pub(crate) fn insert_clip_blocks_at(
    store: &mut TreePackageStore,
    story: &StoryScope,
    mut cursor: (NodeId, usize),
    doc: &ClipDocument,
    dest_rpr: &[OoxmlProperty],
    paste_mode: PasteMode,
    tracked: Option<&TrackedAuthoringConfig>,
) -> Result<(NodeId, usize), CommandError> {
    let part_id = story_part_id(store.package(), story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    let total_blocks = doc.blocks.len();
    for (idx, block) in doc.blocks.iter().enumerate() {
        match block {
            ClipBlock::Paragraph(p) => {
                if idx > 0 {
                    let prev_was_para = matches!(doc.blocks[idx - 1], ClipBlock::Paragraph(_));
                    if prev_was_para {
                        cursor = split_para_at_cursor(store, story, &part_id, cursor, tracked)?;
                    }
                }
                let _ = insert_clip_paragraph(
                    store,
                    story,
                    &mut cursor,
                    p,
                    dest_rpr,
                    (paste_mode, idx > 0),
                    tracked,
                )?;
            }
            ClipBlock::Table(tbl) => {
                let has_more = idx + 1 < total_blocks;
                cursor =
                    insert_clip_table(store, story, cursor, tbl, dest_rpr, paste_mode, has_more)?;
            }
        }
    }
    Ok(cursor)
}

fn materialize_inner(
    store: &mut TreePackageStore,
    story: &StoryScope,
    sel: &DocumentSelection,
    ordered: &OrderedSelection,
    doc: &ClipDocument,
    dest_rpr: &[OoxmlProperty],
    cfg: MaterializeConfig<'_>,
) -> Result<(bool, NodeId, usize), CommandError> {
    let rev_before = store.revision();
    let initial_cursor = delete_selection_for_paste(store, story, sel, ordered, cfg)?;
    let cursor = insert_clip_blocks_at(
        store,
        story,
        initial_cursor,
        doc,
        dest_rpr,
        cfg.paste_mode,
        cfg.tracked,
    )?;

    Ok((store.revision() != rev_before, cursor.0, cursor.1))
}

fn delete_selection_for_paste(
    store: &mut TreePackageStore,
    story: &StoryScope,
    sel: &DocumentSelection,
    ordered: &OrderedSelection,
    cfg: MaterializeConfig<'_>,
) -> Result<(NodeId, usize), CommandError> {
    if let Some(drawing_id) = sel.selected_drawing()
        && sel.is_caret_collapsed()
    {
        if cfg.tracked.is_some() {
            return Err(CommandError::Rejected(
                StoreRejection::TrackedChangesUnsupported,
            ));
        }
        store.transact_story(
            story.clone(),
            [TreeDocOp::DeleteDrawing { drawing_id }],
            TransactionOptions::with_history(false),
        )?;
        let off = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
        return Ok((ordered.start.paragraph_id, off));
    }

    if !sel.table_cells().is_empty() {
        if let Some(auth_cfg) = cfg.tracked {
            clear_table_cells_tracked_in_store(store, story, sel.table_cells(), auth_cfg)?;
        } else {
            clear_table_cells_contents_in_store(store, story, sel.table_cells())?;
        }
        return Ok((ordered.start.paragraph_id, 0));
    }

    if !sel.is_caret_collapsed() {
        return delete_non_collapsed_in_store(
            store,
            story,
            ordered,
            TrackedDeleteView {
                mode: cfg.markup_mode,
                filter: cfg.markup_filter,
                tracked: cfg.tracked,
            },
        );
    }

    let proj_off = usize::try_from(ordered.start.utf16_offset).unwrap_or(0);
    let final_off = story_part(store.package(), story)
        .and_then(|part| {
            find_element_in_part(part, ordered.start.paragraph_id).map(|para| (part, para))
        })
        .map_or(proj_off, |(part, para)| {
            ParagraphOffsetMap::build_in_part(part, para, cfg.markup_mode, cfg.markup_filter)
                .proj_to_final_insert(proj_off)
        });
    Ok((ordered.start.paragraph_id, final_off))
}

fn collect_clear_table_cell_spans(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    cell_ids: &[NodeId],
) -> Vec<(NodeId, usize)> {
    let Some(part) = story_part(pkg, story) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen_paras = BTreeSet::new();
    for &cid in cell_ids {
        let Some(tc) = find_element_in_part(part, cid) else {
            continue;
        };
        for child in &tc.children {
            if let Some(p) = child.as_element().filter(|e| e.kind == NodeKind::Paragraph)
                && seen_paras.insert(p.id)
            {
                let len16 = project_final_paragraph_text(p).encode_utf16().count();
                if len16 > 0 {
                    out.push((p.id, len16));
                }
            }
        }
    }
    out
}

fn build_clear_table_cells_ops(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    cell_ids: &[NodeId],
) -> Vec<TreeDocOp> {
    collect_clear_table_cell_spans(pkg, story, cell_ids)
        .into_iter()
        .map(|(paragraph_id, len16)| TreeDocOp::DeleteText {
            paragraph_id,
            start: 0,
            end: len16,
        })
        .collect()
}

fn clear_table_cells_tracked_in_store(
    store: &mut TreePackageStore,
    story: &StoryScope,
    cell_ids: &[NodeId],
    cfg: &TrackedAuthoringConfig,
) -> Result<(), CommandError> {
    let Some(part_id) = story_part_id(store.package(), story) else {
        return Ok(());
    };
    let spans = collect_clear_table_cell_spans(store.package(), story, cell_ids);
    for (pid, len16) in spans {
        TrackedAuthoringEngine::delete_range(store, &part_id, pid, 0, len16, cfg)?;
    }
    Ok(())
}

fn clear_table_cells_contents_in_store(
    store: &mut TreePackageStore,
    story: &StoryScope,
    cell_ids: &[NodeId],
) -> Result<(), CommandError> {
    let ops = build_clear_table_cells_ops(store.package(), story, cell_ids);
    if !ops.is_empty() {
        store.transact_story(story.clone(), ops, TransactionOptions::with_history(false))?;
    }
    Ok(())
}

pub(crate) fn clear_table_cells_contents(
    session: &mut EditorSession,
    story: &StoryScope,
    cell_ids: &[NodeId],
) -> Result<(), CommandError> {
    if let Some(cfg) = session.tracked_authoring_config_opt() {
        let sel_mark = Some(session.final_selection_mark());
        session.with_atomic_package_undo(story.clone(), sel_mark, |store| {
            clear_table_cells_tracked_in_store(store, story, cell_ids, &cfg)?;
            Ok(((), sel_mark))
        })?;
        return Ok(());
    }
    let ops = build_clear_table_cells_ops(session.package(), story, cell_ids);
    if !ops.is_empty() {
        session.transact_story(story.clone(), ops, TransactionOptions::interactive())?;
    }
    Ok(())
}

fn split_para_at_cursor(
    store: &mut TreePackageStore,
    story: &StoryScope,
    part_id: &PartId,
    cursor: (NodeId, usize),
    tracked: Option<&TrackedAuthoringConfig>,
) -> Result<(NodeId, usize), CommandError> {
    if let Some(cfg) = tracked {
        TrackedAuthoringEngine::split_paragraph(store, part_id, cursor.0, cursor.1, cfg)?;
        let part = story_part(store.package(), story)
            .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
        let paras = collect_story_paragraphs(part);
        let new_pid = paras
            .iter()
            .position(|&id| id == cursor.0)
            .and_then(|pos| paras.get(pos + 1).copied())
            .ok_or_else(|| {
                CommandError::InternalError("tracked split paragraph missing tail".to_owned())
            })?;
        return Ok((new_pid, 0));
    }
    let change = store.transact_story(
        story.clone(),
        [TreeDocOp::SplitParagraph {
            paragraph_id: cursor.0,
            offset: cursor.1,
            tail_style_id: None,
        }],
        TransactionOptions::with_history(false),
    )?;
    let part = story_part(store.package(), story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    let new_pid = change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            id != cursor.0
                && find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Paragraph)
        })
        .ok_or_else(|| {
            CommandError::InternalError("split paragraph did not yield paragraph id".to_owned())
        })?;
    Ok((new_pid, 0))
}

fn insert_clip_paragraph_tracked(
    store: &mut TreePackageStore,
    part_id: &PartId,
    cursor: &mut (NodeId, usize),
    p: &ClipParagraph,
    dest_rpr: &[OoxmlProperty],
    mode_and_new: (PasteMode, bool),
    cfg: &TrackedAuthoringConfig,
) -> Result<bool, CommandError> {
    let (mode, is_new_para) = mode_and_new;
    let mut changed = is_new_para;
    for item in &p.items {
        let ClipInline::Run {
            text,
            rpr,
            link: None,
        } = item
        else {
            return Err(CommandError::Rejected(
                StoreRejection::TrackedChangesUnsupported,
            ));
        };
        if text.is_empty() {
            continue;
        }
        let start = cursor.1;
        let len16 = text.encode_utf16().count();
        let end = start + len16;
        TrackedAuthoringEngine::insert_text(store, part_id, cursor.0, start, text, cfg)?;
        let effective_rpr = merge_rpr_for_mode(rpr, dest_rpr, mode);
        if !effective_rpr.is_empty() {
            TrackedAuthoringEngine::set_run_properties(
                store,
                part_id,
                cursor.0,
                start,
                end,
                effective_rpr,
                cfg,
            )?;
        }
        cursor.1 = end;
        changed = true;
    }
    if mode == PasteMode::KeepSourceFormatting && is_new_para && !p.ppr.is_empty() {
        TrackedAuthoringEngine::set_paragraph_properties(
            store,
            part_id,
            cursor.0,
            p.ppr.clone(),
            cfg,
        )?;
    }
    Ok(changed)
}

fn insert_clip_paragraph(
    store: &mut TreePackageStore,
    story: &StoryScope,
    cursor: &mut (NodeId, usize),
    p: &ClipParagraph,
    dest_rpr: &[OoxmlProperty],
    mode_and_new: (PasteMode, bool),
    tracked: Option<&TrackedAuthoringConfig>,
) -> Result<bool, CommandError> {
    let (mode, is_new_para) = mode_and_new;
    if let Some(cfg) = tracked {
        let part_id = story_part_id(store.package(), story)
            .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
        return insert_clip_paragraph_tracked(
            store,
            &part_id,
            cursor,
            p,
            dest_rpr,
            (mode, is_new_para),
            cfg,
        );
    }
    let paste_start = cursor.1;
    let can_wrap_links = !offset_inside_hyperlink(store.package(), story, cursor.0, paste_start);
    let mut ops = Vec::new();
    let mut link_spans: Vec<(usize, usize, ClipLink)> = Vec::new();
    let mut active_link: Option<(usize, usize, ClipLink)> = None;
    let mut changed = is_new_para;

    for item in &p.items {
        let effective_rpr = merge_rpr_for_mode(item_rpr(item), dest_rpr, mode);
        match item {
            ClipInline::Run { text, link, .. } => {
                if text.is_empty() {
                    continue;
                }
                let start = cursor.1;
                let len16 = text.encode_utf16().count();
                let end = start + len16;
                ops.push(TreeDocOp::InsertText {
                    paragraph_id: cursor.0,
                    offset: start,
                    text: text.clone(),
                });
                if !effective_rpr.is_empty() {
                    ops.push(TreeDocOp::SetRunProperties {
                        paragraph_id: cursor.0,
                        start,
                        end,
                        properties: effective_rpr,
                    });
                }
                accumulate_link_span(link.as_ref(), start, end, &mut active_link, &mut link_spans);
                cursor.1 = end;
                changed = true;
            }
            ClipInline::Tab { link, .. } => {
                let start = cursor.1;
                ops.push(TreeDocOp::InsertTab {
                    paragraph_id: cursor.0,
                    offset: start,
                });
                accumulate_link_span(
                    link.as_ref(),
                    start,
                    start + 1,
                    &mut active_link,
                    &mut link_spans,
                );
                cursor.1 = start + 1;
                changed = true;
            }
            ClipInline::Break { link, .. } => {
                let start = cursor.1;
                ops.push(TreeDocOp::InsertHardBreak {
                    paragraph_id: cursor.0,
                    offset: start,
                });
                accumulate_link_span(
                    link.as_ref(),
                    start,
                    start + 1,
                    &mut active_link,
                    &mut link_spans,
                );
                cursor.1 = start + 1;
                changed = true;
            }
            ClipInline::Image(img) => {
                if let Some(prev) = active_link.take() {
                    link_spans.push(prev);
                }
                if !ops.is_empty() {
                    store.transact_story(
                        story.clone(),
                        std::mem::take(&mut ops),
                        TransactionOptions::with_history(false),
                    )?;
                }
                let start = cursor.1;
                store.transact_story(
                    story.clone(),
                    [TreeDocOp::InsertDrawing {
                        paragraph_id: cursor.0,
                        offset: start,
                        width_emu: img.width_emu,
                        height_emu: img.height_emu,
                        content_type: img.content_type.clone(),
                        bytes: img.bytes.clone(),
                        name: img.name.clone(),
                        alt_text: img.alt_text.clone(),
                        anchor: None,
                    }],
                    TransactionOptions::with_history(false),
                )?;
                cursor.1 = start + 1;
                changed = true;
            }
        }
    }
    if let Some(prev) = active_link.take() {
        link_spans.push(prev);
    }

    if mode == PasteMode::KeepSourceFormatting && is_new_para && !p.ppr.is_empty() {
        ops.push(TreeDocOp::SetParagraphProperties {
            paragraph_id: cursor.0,
            properties: p.ppr.clone(),
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        });
    }

    if can_wrap_links {
        for (s, e, link) in link_spans {
            if s < e {
                ops.push(TreeDocOp::InsertHyperlink {
                    paragraph_id: cursor.0,
                    start: s,
                    end: e,
                    url: link.url,
                    anchor: link.anchor,
                    tooltip: link.tooltip,
                });
            }
        }
    }

    if !ops.is_empty() {
        store.transact_story(story.clone(), ops, TransactionOptions::with_history(false))?;
    }
    Ok(changed)
}

fn item_rpr(item: &ClipInline) -> &[OoxmlProperty] {
    match item {
        ClipInline::Run { rpr, .. }
        | ClipInline::Tab { rpr, .. }
        | ClipInline::Break { rpr, .. } => rpr,
        ClipInline::Image(_) => &[],
    }
}

fn accumulate_link_span(
    link: Option<&ClipLink>,
    start: usize,
    end: usize,
    active: &mut Option<(usize, usize, ClipLink)>,
    out: &mut Vec<(usize, usize, ClipLink)>,
) {
    match (active.take(), link) {
        (Some((as_, ae, al)), Some(nl)) if &al == nl && ae == start => {
            *active = Some((as_, end, al));
        }
        (Some(prev), Some(nl)) => {
            out.push(prev);
            *active = Some((start, end, nl.clone()));
        }
        (Some(prev), None) => {
            out.push(prev);
        }
        (None, Some(nl)) => {
            *active = Some((start, end, nl.clone()));
        }
        (None, None) => {}
    }
}

fn offset_inside_hyperlink(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    para_id: NodeId,
    offset: usize,
) -> bool {
    let Some(part) = story_part(pkg, story) else {
        return false;
    };
    let Some(para) = find_element_in_part(part, para_id) else {
        return false;
    };
    let mut cursor = 0usize;
    range_overlaps_hyperlink(&para.children, offset, offset, &mut cursor, 0)
}

fn is_inline_transparent_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Run | NodeKind::RevisionInsert | NodeKind::RevisionMoveTo | NodeKind::FldSimple
    ) || (elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "r" | "ins" | "moveTo" | "smartTag" | "dir" | "bdo" | "customXml"
        ))
}

fn inline_elem_utf16_len(elem: &OoxmlElement, depth: usize) -> usize {
    if depth > MAX_INLINE_DEPTH || is_skipped_visible_elem(elem) {
        return 0;
    }
    if elem.kind == NodeKind::Text || (elem.kind == NodeKind::Generic && elem.is_wml("t")) {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_text)
            .map(|t| t.value.encode_utf16().count())
            .sum();
    }
    if matches!(
        elem.kind,
        NodeKind::Tab
            | NodeKind::HardBreak
            | NodeKind::Drawing
            | NodeKind::EmbeddedObject
            | NodeKind::NoteReference
    ) || elem.is_wml("tab")
        || elem.is_wml("br")
        || elem.is_wml("cr")
        || elem.is_wml("drawing")
        || elem.is_wml("object")
        || elem.is_wml("footnoteReference")
        || elem.is_wml("endnoteReference")
        || elem.is_wml("noBreakHyphen")
        || elem.is_wml("softHyphen")
        || elem.is_wml("sym")
    {
        return 1;
    }
    if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            .map_or(0, |c| {
                c.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .map(|ce| inline_elem_utf16_len(ce, depth + 1))
                    .sum()
            });
    }
    if elem.kind == NodeKind::Hyperlink
        || elem.is_wml("hyperlink")
        || is_inline_transparent_wrapper(elem)
    {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|ce| inline_elem_utf16_len(ce, depth + 1))
            .sum();
    }
    0
}

fn range_overlaps_hyperlink(
    children: &[OoxmlNode],
    q_start: usize,
    q_end: usize,
    cursor: &mut usize,
    depth: usize,
) -> bool {
    if depth > MAX_INLINE_DEPTH {
        return false;
    }
    for child in children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if is_skipped_visible_elem(elem) {
            continue;
        }
        let len = inline_elem_utf16_len(elem, depth);
        let c_start = *cursor;
        let c_end = c_start + len;
        if elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink") {
            let overlaps = if q_start == q_end {
                q_start > c_start && q_start < c_end
            } else {
                q_start < c_end && q_end > c_start
            };
            if overlaps {
                return true;
            }
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                let mut inner = c_start;
                if range_overlaps_hyperlink(
                    &content.children,
                    q_start,
                    q_end,
                    &mut inner,
                    depth + 1,
                ) {
                    return true;
                }
            }
        } else if is_inline_transparent_wrapper(elem) {
            let mut inner = c_start;
            if range_overlaps_hyperlink(&elem.children, q_start, q_end, &mut inner, depth + 1) {
                return true;
            }
        }
        *cursor = c_end;
    }
    false
}

fn merge_rpr_for_mode(
    src: &[OoxmlProperty],
    dest: &[OoxmlProperty],
    mode: PasteMode,
) -> Vec<OoxmlProperty> {
    match mode {
        PasteMode::KeepTextOnly => dest.to_vec(),
        PasteMode::KeepSourceFormatting => src
            .iter()
            .filter(|p| ACCEPTED_RUN_PROPERTIES.contains(&p.local_name.as_str()))
            .cloned()
            .collect(),
        PasteMode::MergeFormatting => {
            let mut merged: Vec<OoxmlProperty> = dest
                .iter()
                .filter(|p| {
                    !matches!(
                        p.local_name.as_str(),
                        "b" | "bCs" | "i" | "iCs" | "u" | "strike" | "dstrike" | "vertAlign"
                    )
                })
                .cloned()
                .collect();
            for p in src {
                if matches!(
                    p.local_name.as_str(),
                    "b" | "bCs" | "i" | "iCs" | "u" | "strike" | "dstrike" | "vertAlign"
                ) {
                    upsert_prop(&mut merged, p.clone());
                }
            }
            merged
        }
    }
}

fn insert_clip_table(
    store: &mut TreePackageStore,
    story: &StoryScope,
    cursor: (NodeId, usize),
    tbl: &ClipTable,
    dest_rpr: &[OoxmlProperty],
    mode: PasteMode,
    need_trailing_para: bool,
) -> Result<(NodeId, usize), CommandError> {
    if tbl.rows.is_empty() {
        return Ok(cursor);
    }
    let grid = compute_html_grid_layout(tbl);
    let cols = grid.cols.clamp(1, MAX_TABLE_COLS);
    let rows = grid.rows.clamp(1, MAX_TABLE_ROWS);
    let widths = (tbl.column_widths_twips.len() == cols
        && tbl
            .column_widths_twips
            .iter()
            .all(|&w| (1..=MAX_PAGE_SIZE_TWIPS).contains(&w)))
    .then(|| tbl.column_widths_twips.clone());

    let trailing_para = split_trailing_if_needed(store, story, cursor, need_trailing_para)?;

    let change = store.transact_story(
        story.clone(),
        [TreeDocOp::InsertTable {
            anchor_block_id: cursor.0,
            insert_after: true,
            rows,
            cols,
            column_widths_twips: widths,
            style_id: None,
        }],
        TransactionOptions::with_history(false),
    )?;

    let tbl_id = find_created_table_id(store.package(), story, &change.created_nodes)?;
    let cell_grid = collect_table_cell_grid(store.package(), story, tbl_id)?;
    populate_table_grid(store, story, tbl_id, &cell_grid, &grid, dest_rpr, mode)?;

    if let Some(next_pid) = trailing_para {
        Ok((next_pid, 0))
    } else {
        Ok(resolve_post_table_cursor(
            store.package(),
            story,
            tbl_id,
            &cell_grid,
            &grid,
            cursor,
        ))
    }
}

fn resolve_post_table_cursor(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    tbl_id: NodeId,
    cell_grid: &[Vec<(NodeId, NodeId)>],
    layout: &GridLayout,
    fallback: (NodeId, usize),
) -> (NodeId, usize) {
    let Some(part) = story_part(pkg, story) else {
        return fallback;
    };
    let Some(tbl) = find_element_in_part(part, tbl_id) else {
        return fallback;
    };
    let target_row = layout.rows.saturating_sub(1);
    let target_col = layout.cols.saturating_sub(1);
    let anchor_cell_id = layout
        .placements
        .iter()
        .find(|p| {
            target_row >= p.row
                && target_row < p.row + p.cell.rowspan
                && target_col >= p.col
                && target_col < p.col + p.cell.colspan
        })
        .or_else(|| {
            layout
                .placements
                .iter()
                .filter(|p| target_row >= p.row && target_row < p.row + p.cell.rowspan)
                .max_by_key(|p| p.col + p.cell.colspan)
        })
        .and_then(|p| cell_grid.get(p.row).and_then(|r| r.get(p.col)))
        .map(|&(cid, _)| cid);

    let target_cell = anchor_cell_id
        .and_then(|cid| find_cell_in_table(tbl, cid))
        .or_else(|| find_last_non_continue_cell_in_table(tbl));
    if let Some(tc) = target_cell
        && let Some(p) = tc
            .children
            .iter()
            .rev()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Paragraph)
    {
        let len16 = project_final_paragraph_text(p).encode_utf16().count();
        return (p.id, len16);
    }
    fallback
}

fn find_cell_in_table(tbl: &OoxmlElement, cell_id: NodeId) -> Option<&OoxmlElement> {
    for tr in tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
    {
        for tc in tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableCell)
        {
            if tc.id == cell_id {
                return Some(tc);
            }
        }
    }
    None
}

fn is_vmerge_continue_cell(tc: &OoxmlElement) -> bool {
    tc.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .and_then(|pr| {
            pr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("vMerge"))
        })
        .is_some_and(|vm| vm.wml_attr("val") != Some("restart"))
}

fn find_last_non_continue_cell_in_table(tbl: &OoxmlElement) -> Option<&OoxmlElement> {
    for tr in tbl
        .children
        .iter()
        .rev()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
    {
        for tc in tr
            .children
            .iter()
            .rev()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableCell)
        {
            if !is_vmerge_continue_cell(tc) {
                return Some(tc);
            }
        }
    }
    None
}

struct TablePlacement {
    row: usize,
    col: usize,
    cell: ClipCell,
}

struct GridLayout {
    rows: usize,
    cols: usize,
    placements: Vec<TablePlacement>,
}

fn compute_html_grid_layout(tbl: &ClipTable) -> GridLayout {
    let mut occupied: Vec<Vec<bool>> = Vec::new();
    let mut max_cols = 1usize;
    let mut placements = Vec::new();

    for (r_idx, src_row) in tbl.rows.iter().enumerate() {
        if r_idx >= MAX_TABLE_ROWS {
            break;
        }
        if occupied.len() <= r_idx {
            occupied.resize(r_idx + 1, Vec::new());
        }
        let mut c_cursor = 0usize;
        for src_cell in src_row {
            while c_cursor < occupied[r_idx].len() && occupied[r_idx][c_cursor] {
                c_cursor += 1;
            }
            if c_cursor >= MAX_TABLE_COLS {
                break;
            }
            let cspan = src_cell
                .colspan
                .min(MAX_TABLE_COLS.saturating_sub(c_cursor))
                .max(1);
            let rspan = src_cell
                .rowspan
                .min(MAX_TABLE_ROWS.saturating_sub(r_idx))
                .max(1);
            if occupied.len() < r_idx + rspan {
                occupied.resize(r_idx + rspan, Vec::new());
            }
            for row_occ in &mut occupied[r_idx..r_idx + rspan] {
                if row_occ.len() < c_cursor + cspan {
                    row_occ.resize(c_cursor + cspan, false);
                }
                for slot in &mut row_occ[c_cursor..c_cursor + cspan] {
                    *slot = true;
                }
            }
            max_cols = max_cols.max(c_cursor + cspan);
            placements.push(TablePlacement {
                row: r_idx,
                col: c_cursor,
                cell: ClipCell {
                    colspan: cspan,
                    rowspan: rspan,
                    fill_hex: src_cell.fill_hex.clone(),
                    v_align: src_cell.v_align,
                    paragraphs: src_cell.paragraphs.clone(),
                },
            });
            c_cursor += cspan;
        }
    }

    GridLayout {
        rows: occupied.len().max(tbl.rows.len()).min(MAX_TABLE_ROWS),
        cols: max_cols.clamp(1, MAX_TABLE_COLS),
        placements,
    }
}

fn split_trailing_if_needed(
    store: &mut TreePackageStore,
    story: &StoryScope,
    cursor: (NodeId, usize),
    need_trailing_para: bool,
) -> Result<Option<NodeId>, CommandError> {
    let part = story_part(store.package(), story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    let cur_len = find_element_in_part(part, cursor.0).map_or(0, |p| {
        project_final_paragraph_text(p).encode_utf16().count()
    });
    let part_id = story_part_id(store.package(), story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    if cursor.1 < cur_len || need_trailing_para {
        let (next_pid, _) = split_para_at_cursor(store, story, &part_id, cursor, None)?;
        return Ok(Some(next_pid));
    }
    Ok(None)
}

fn find_created_table_id(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    created: &[NodeId],
) -> Result<NodeId, CommandError> {
    let part = story_part(pkg, story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    created
        .iter()
        .copied()
        .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Table))
        .ok_or_else(|| CommandError::InternalError("inserted table id not found".to_owned()))
}

fn collect_table_cell_grid(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    tbl_id: NodeId,
) -> Result<Vec<Vec<(NodeId, NodeId)>>, CommandError> {
    let part = story_part(pkg, story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    let tbl = find_element_in_part(part, tbl_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    let mut rows = Vec::new();
    for tr_node in &tbl.children {
        let Some(tr) = tr_node
            .as_element()
            .filter(|e| e.kind == NodeKind::TableRow)
        else {
            continue;
        };
        let mut row = Vec::new();
        for tc_node in &tr.children {
            let Some(tc) = tc_node
                .as_element()
                .filter(|e| e.kind == NodeKind::TableCell)
            else {
                continue;
            };
            let first_p = tc
                .children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.kind == NodeKind::Paragraph))
                .map(|p| p.id)
                .ok_or_else(|| {
                    CommandError::InternalError("table cell missing paragraph".to_owned())
                })?;
            row.push((tc.id, first_p));
        }
        rows.push(row);
    }
    Ok(rows)
}

fn populate_table_grid(
    store: &mut TreePackageStore,
    story: &StoryScope,
    tbl_id: NodeId,
    cell_grid: &[Vec<(NodeId, NodeId)>],
    layout: &GridLayout,
    dest_rpr: &[OoxmlProperty],
    mode: PasteMode,
) -> Result<(), CommandError> {
    let part_id = story_part_id(store.package(), story)
        .ok_or_else(|| CommandError::BadRequest("missing story part".to_owned()))?;
    for p_info in &layout.placements {
        let Some(&(cell_id, first_pid)) = cell_grid.get(p_info.row).and_then(|r| r.get(p_info.col))
        else {
            continue;
        };
        let mut cell_cursor = (first_pid, 0usize);
        for (idx, cp) in p_info.cell.paragraphs.iter().enumerate() {
            if idx > 0 {
                cell_cursor = split_para_at_cursor(store, story, &part_id, cell_cursor, None)?;
            }
            let _ = insert_clip_paragraph(
                store,
                story,
                &mut cell_cursor,
                cp,
                dest_rpr,
                (mode, idx > 0),
                None,
            )?;
        }

        let mut cell_ops = Vec::new();
        if let Some(fill) = &p_info.cell.fill_hex {
            cell_ops.push(TreeDocOp::SetTableCellFill {
                cell_ids: vec![cell_id],
                fill_hex: Some(fill.clone()),
            });
        }
        if let Some(va) = p_info.cell.v_align {
            cell_ops.push(TreeDocOp::SetTableCellVerticalAlignment {
                cell_ids: vec![cell_id],
                alignment: Some(va),
            });
        }
        if !cell_ops.is_empty() {
            store.transact_story(
                story.clone(),
                cell_ops,
                TransactionOptions::with_history(false),
            )?;
        }
    }

    for p_info in &layout.placements {
        if p_info.cell.colspan <= 1 && p_info.cell.rowspan <= 1 {
            continue;
        }
        let mut merge_ids = Vec::new();
        for rr in p_info.row..p_info.row + p_info.cell.rowspan {
            for cc in p_info.col..p_info.col + p_info.cell.colspan {
                if let Some(&(cid, _)) = cell_grid.get(rr).and_then(|r| r.get(cc)) {
                    merge_ids.push(cid);
                }
            }
        }
        if merge_ids.len() > 1 {
            store.transact_story(
                story.clone(),
                [TreeDocOp::MergeTableCells {
                    table_id: tbl_id,
                    cell_ids: merge_ids,
                }],
                TransactionOptions::with_history(false),
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rocx_layout::CaretPosition;
    use rocx_store::{
        OoxmlPackage, OoxmlProperty, StoryScope, TransactionOptions, TreeDocOp,
        project_final_paragraph_text,
    };

    use super::{
        ClipboardPayload, PasteMode, export_selection_to_clipboard, import_clipboard_payload,
    };
    use crate::error::CommandError;
    use crate::limits::{MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_HTML_DEPTH, MAX_CLIPBOARD_NODES};
    use crate::selection::DocumentSelection;
    use crate::session::{EditorSession, SessionConfig};

    const TINY_PNG_BYTES: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn blank_session() -> EditorSession {
        EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
            .expect("blank session")
    }

    fn body_para_ids(session: &EditorSession) -> Vec<rocx_contracts::NodeId> {
        session.store().body().index().paragraphs().to_vec()
    }

    fn body_para_text(session: &EditorSession, idx: usize) -> String {
        let part = session.package().main_part();
        let pid = body_para_ids(session)[idx];
        let elem = rocx_store::ops::find_element_in_part(part, pid).expect("paragraph");
        project_final_paragraph_text(elem)
    }

    fn assert_hostile_html_sanitized() {
        let tiny_b64 =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, TINY_PNG_BYTES);
        let hostile_html = format!(
            "<html><body><!--StartFragment-->\
             <p onclick=\"alert(1)\"><b>SafeBold</b><i>SafeItalic</i>\
             <script>stealCookies()</script>\
             <iframe src=\"https://evil.test\"></iframe>\
             <a href=\"javascript:alert(1)\">BadLink</a>\
             <a href=\"https://good.example/path\">GoodLink</a>\
             <img src=\"https://evil.example/a.png\">\
             <img src=\"http://evil.example/b.png\">\
             <img src=\"file:///etc/passwd\">\
             <img src=\"\\\\fileserver\\share\\x.png\">\
             <img src=\"data:image/png;base64,{tiny_b64}\"></p>\
             <!--EndFragment--></body></html>"
        );
        let mut html_dst = blank_session();
        import_clipboard_payload(
            &mut html_dst,
            &ClipboardPayload {
                word_html: Some(hostile_html),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste sanitized html");

        let p0_html = &html_dst.package().main_part();
        let text = body_para_text(&html_dst, 0);
        assert!(text.contains("SafeBold"));
        assert!(text.contains("SafeItalic"));
        assert!(text.contains("BadLink"));
        assert!(text.contains("GoodLink"));
        assert!(!text.contains("stealCookies"));
        assert!(!text.contains("alert(1)"));
        let xml = String::from_utf8(rocx_store::serialize_ooxml_part(p0_html).expect("serialize"))
            .expect("utf8");
        assert!(!xml.contains("javascript:"));
        assert!(!xml.contains("evil.example"));
        assert!(!xml.contains("fileserver"));
        let media_parts: Vec<_> = html_dst
            .package()
            .raw_parts()
            .keys()
            .filter(|id| id.as_str().starts_with("word/media/"))
            .collect();
        assert_eq!(media_parts.len(), 1);
        assert_eq!(html_dst.store().body().index().drawings().len(), 1);
        let rels: Vec<_> = html_dst
            .package()
            .relationships()
            .for_owner(Some(html_dst.package().main_part_id()))
            .iter()
            .filter(|r| r.target_mode == rocx_store::TargetMode::External)
            .collect();
        assert_eq!(rels.len(), 1);
        assert_eq!(rels[0].raw_target, "https://good.example/path");
    }

    #[test]
    fn ooxml_and_word_html_copy_paste_preserves_formatting_and_strips_hostile_html() {
        let mut src = blank_session();
        let p0 = body_para_ids(&src)[0];
        let main_part_id = src.package().main_part_id().clone();
        src.transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "BoldItalic Link".to_owned(),
                },
                TreeDocOp::SetRunProperties {
                    paragraph_id: p0,
                    start: 0,
                    end: 4,
                    properties: vec![OoxmlProperty::flag("b")],
                },
                TreeDocOp::SetRunProperties {
                    paragraph_id: p0,
                    start: 4,
                    end: 10,
                    properties: vec![OoxmlProperty::flag("i")],
                },
                TreeDocOp::InsertHyperlink {
                    paragraph_id: p0,
                    start: 11,
                    end: 15,
                    url: Some("https://example.org/docs".to_owned()),
                    anchor: None,
                    tooltip: None,
                },
                TreeDocOp::InsertTable {
                    anchor_block_id: p0,
                    insert_after: true,
                    rows: 1,
                    cols: 2,
                    column_widths_twips: None,
                    style_id: None,
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("populate source doc");

        let tbl_paras = body_para_ids(&src);
        let cell0_p = tbl_paras[1];
        let cell1_p = tbl_paras[2];
        src.transact_story(
            StoryScope::Body,
            vec![
                TreeDocOp::InsertText {
                    paragraph_id: cell0_p,
                    offset: 0,
                    text: "A1".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: cell1_p,
                    offset: 0,
                    text: "B1".to_owned(),
                },
            ],
            TransactionOptions::interactive(),
        )
        .expect("fill cells");

        src.set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: main_part_id,
                    paragraph_id: cell1_p,
                    utf16_offset: 2,
                },
            )
            .expect("selection"),
        )
        .expect("set multi-block selection");
        let payload = export_selection_to_clipboard(&src).expect("export clipboard");
        assert!(
            payload
                .plain_text
                .as_deref()
                .unwrap_or("")
                .contains("BoldItalic Link")
        );
        let html = payload.word_html.as_deref().expect("word_html");
        assert!(html.contains("<!--StartFragment-->"));
        assert!(html.contains("<!--EndFragment-->"));
        assert!(html.contains("https://example.org/docs"));
        assert!(html.contains("<table"));
        let ooxml = payload.ooxml_fragment.as_deref().expect("ooxml_fragment");
        assert!(ooxml.contains("<w:b/>"));
        assert!(ooxml.contains("<w:i/>"));
        assert!(ooxml.contains("<w:tbl"));
        assert!(ooxml.contains("https://example.org/docs"));

        let mut dst = blank_session();
        import_clipboard_payload(&mut dst, &payload, PasteMode::KeepSourceFormatting)
            .expect("paste ooxml");
        assert!(body_para_text(&dst, 0).contains("BoldItalic Link"));
        assert!(!dst.store().body().index().tables().is_empty());

        assert_hostile_html_sanitized();

        let mut img_dst = blank_session();
        import_clipboard_payload(
            &mut img_dst,
            &ClipboardPayload {
                png_bytes: Some(TINY_PNG_BYTES.to_vec()),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste raw png");
        assert_eq!(img_dst.store().body().index().drawings().len(), 1);
    }

    #[test]
    fn table_cell_selection_copy_merged_html_table_and_mid_para_paste_work() {
        let mut session = blank_session();
        let p0 = body_para_ids(&session)[0];
        session
            .transact_story(
                StoryScope::Body,
                vec![TreeDocOp::InsertTable {
                    anchor_block_id: p0,
                    insert_after: true,
                    rows: 1,
                    cols: 2,
                    column_widths_twips: None,
                    style_id: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert table");
        let tbl_id = session.store().body().index().tables()[0];
        let part = session.package().main_part();
        let tbl = rocx_store::ops::find_element_in_part(part, tbl_id).expect("table");
        let mut tc_ids = Vec::new();
        for child in &tbl.children {
            if let Some(tr) = child.as_element() {
                for tc in &tr.children {
                    if let Some(tce) = tc
                        .as_element()
                        .filter(|e| e.kind == rocx_store::NodeKind::TableCell)
                    {
                        tc_ids.push(tce.id);
                    }
                }
            }
        }
        let paras = body_para_ids(&session);
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: paras[1],
                        offset: 0,
                        text: "Left".to_owned(),
                    },
                    TreeDocOp::InsertText {
                        paragraph_id: paras[2],
                        offset: 0,
                        text: "Right".to_owned(),
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("fill cells");
        session.selection_mut_direct().set_table_cells(tc_ids);
        let clip = export_selection_to_clipboard(&session).expect("export cells");
        assert_eq!(clip.plain_text.as_deref(), Some("Left\tRight"));

        let mut merged_dst = blank_session();
        let merged_html = "<!--StartFragment--><table><tr><td colspan=\"2\" style=\"background-color:#AABBCC;\">Merged</td></tr><tr><td>X</td><td>Y</td></tr></table><!--EndFragment-->".to_owned();
        import_clipboard_payload(
            &mut merged_dst,
            &ClipboardPayload {
                word_html: Some(merged_html),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste merged html table");
        let xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(merged_dst.package().main_part()).expect("serialize"),
        )
        .expect("utf8");
        assert!(xml.contains("gridSpan"));
        assert!(xml.contains("AABBCC"));

        let mut mid = blank_session();
        let mp0 = body_para_ids(&mid)[0];
        let part_id = mid.package().main_part_id().clone();
        mid.transact_story(
            StoryScope::Body,
            vec![TreeDocOp::InsertText {
                paragraph_id: mp0,
                offset: 0,
                text: "HelloWorld".to_owned(),
            }],
            TransactionOptions::interactive(),
        )
        .expect("insert HelloWorld");
        mid.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: mp0,
                utf16_offset: 5,
            },
        ))
        .expect("mid caret");
        import_clipboard_payload(
            &mut mid,
            &ClipboardPayload {
                plain_text: Some("A\nB".to_owned()),
                ..Default::default()
            },
            PasteMode::KeepTextOnly,
        )
        .expect("mid-para multiline paste");
        assert_eq!(body_para_text(&mid, 0), "HelloA");
        assert_eq!(body_para_text(&mid, 1), "BWorld");
    }

    #[test]
    fn clipboard_blocks_html_bombs_xxe_fragments_and_oversized_payloads() {
        let mut session = blank_session();

        // 1. Deeply nested HTML bomb (> MAX_CLIPBOARD_HTML_DEPTH = 64).
        let open = "<div>".repeat(MAX_CLIPBOARD_HTML_DEPTH + 5);
        let close = "</div>".repeat(MAX_CLIPBOARD_HTML_DEPTH + 5);
        let deep_html = format!("<!--StartFragment-->{open}boom{close}<!--EndFragment-->");
        let err = import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(deep_html),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            CommandError::PayloadTooLarge(_) | CommandError::BadRequest(_)
        ));

        // 2. Excess HTML node bomb (> MAX_CLIPBOARD_NODES = 50_000).
        let many_nodes = "<span>x</span>".repeat(MAX_CLIPBOARD_NODES + 5);
        let err = import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(many_nodes),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            CommandError::PayloadTooLarge(_) | CommandError::BadRequest(_)
        ));

        // 3. DTD / XXE OOXML fragment and HTML entity bomb.
        let xxe_ooxml = r#"<?xml version="1.0"?>
            <!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body><w:p><w:r><w:t>&xxe;</w:t></w:r></w:p></w:body>
            </w:document>"#;
        let err = import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                ooxml_fragment: Some(xxe_ooxml.to_owned()),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            CommandError::BadRequest(_) | CommandError::Rejected(_) | CommandError::Engine(_)
        ));

        let entity_html = "<!DOCTYPE html [<!ENTITY a 'aaaaaaaa'>]><p>&a;</p>";
        let err = import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(entity_html.to_owned()),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            CommandError::BadRequest(_) | CommandError::PayloadTooLarge(_)
        ));

        // 4. Oversized payload (> MAX_CLIPBOARD_BYTES).
        let huge = "a".repeat(MAX_CLIPBOARD_BYTES + 1);
        let err = import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                plain_text: Some(huge),
                ..Default::default()
            },
            PasteMode::KeepTextOnly,
        )
        .unwrap_err();
        assert!(matches!(err, CommandError::PayloadTooLarge(_)));
    }

    #[test]
    fn paste_modes_respect_source_merge_and_keep_text_only() {
        let mut session = blank_session();
        let p0 = body_para_ids(&session)[0];
        let main_part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Dest".to_owned(),
                    },
                    TreeDocOp::SetRunProperties {
                        paragraph_id: p0,
                        start: 0,
                        end: 4,
                        properties: vec![
                            OoxmlProperty::with_attrs(
                                "rFonts",
                                [("ascii", "Georgia"), ("hAnsi", "Georgia")],
                            ),
                            OoxmlProperty::val("sz", "28"),
                        ],
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("setup dest");
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: main_part_id,
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
            ))
            .expect("caret at end");

        let payload = ClipboardPayload {
            plain_text: Some("Src".to_owned()),
            word_html: Some(
                "<!--StartFragment--><p><span style=\"font-family: Impact; font-size: 20pt; font-weight: bold;\">Src</span></p><!--EndFragment-->".to_owned(),
            ),
            ..Default::default()
        };

        import_clipboard_payload(&mut session, &payload, PasteMode::KeepTextOnly)
            .expect("paste keep text only");
        assert_eq!(body_para_text(&session, 0), "DestSrc");
        let xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
        )
        .expect("utf8");
        assert!(!xml.contains("Impact"));

        assert!(session.undo().is_some());
        import_clipboard_payload(&mut session, &payload, PasteMode::MergeFormatting)
            .expect("paste merge formatting");
        let xml_merge = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
        )
        .expect("utf8");
        assert!(xml_merge.contains("Georgia"));
        assert!(!xml_merge.contains("Impact"));
        assert!(xml_merge.contains("<w:b/>") || xml_merge.contains("<w:b "));
    }

    #[test]
    fn single_image_copy_exports_png_and_paste_embeds_media_and_single_undo() {
        let mut session = blank_session();
        let p0 = body_para_ids(&session)[0];
        let change = session
            .transact_story(
                StoryScope::Body,
                vec![TreeDocOp::InsertDrawing {
                    paragraph_id: p0,
                    offset: 0,
                    width_emu: 914_400,
                    height_emu: 914_400,
                    content_type: "image/png".to_owned(),
                    bytes: TINY_PNG_BYTES.to_vec(),
                    name: "Pic1".to_owned(),
                    alt_text: Some("Pixel".to_owned()),
                    anchor: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert png");
        let drawing_id = *change
            .created_nodes
            .iter()
            .find(|&&id| {
                rocx_store::ops::find_element_in_part(session.package().main_part(), id)
                    .is_some_and(|e| e.kind == rocx_store::NodeKind::Drawing)
            })
            .expect("drawing id");
        session
            .selection_mut_direct()
            .set_selected_drawing(Some(drawing_id));
        let exported = export_selection_to_clipboard(&session).expect("export drawing");
        assert_eq!(exported.png_bytes.as_deref(), Some(TINY_PNG_BYTES));

        let mut dst = blank_session();
        import_clipboard_payload(
            &mut dst,
            &ClipboardPayload {
                plain_text: Some("Line1\r\nLine2😀".to_owned()),
                ..Default::default()
            },
            PasteMode::KeepTextOnly,
        )
        .expect("multiline paste");
        assert_eq!(body_para_text(&dst, 0), "Line1");
        assert_eq!(body_para_text(&dst, 1), "Line2😀");
        assert!(
            dst.undo().is_some(),
            "single undo step must undo multi-paragraph paste"
        );
        assert_eq!(body_para_ids(&dst).len(), 1);
        assert_eq!(body_para_text(&dst, 0), "");
    }

    fn assert_single_undo_image_paste() {
        let tiny_b64 =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, TINY_PNG_BYTES);
        let mut img_session = blank_session();
        let html_img = format!(
            "<!--StartFragment--><p>Hello <img src=\"data:image/png;base64,{tiny_b64}\"/> World</p><!--EndFragment-->"
        );
        import_clipboard_payload(
            &mut img_session,
            &ClipboardPayload {
                word_html: Some(html_img),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste text+image+text");
        assert_eq!(img_session.store().body().index().drawings().len(), 1);
        assert_eq!(body_para_text(&img_session, 0), "Hello \u{FFFC} World");
        assert!(img_session.undo().is_some());
        assert!(!img_session.snapshot().can_undo);
        assert_eq!(body_para_text(&img_session, 0), "");
        assert_eq!(img_session.store().body().index().drawings().len(), 0);
        assert!(
            !img_session
                .package()
                .raw_parts()
                .keys()
                .any(|k| k.as_str().starts_with("word/media/"))
        );
        assert!(img_session.redo().is_some());
        assert_eq!(body_para_text(&img_session, 0), "Hello \u{FFFC} World");
    }

    fn assert_single_undo_multipara_link_paste() {
        let mut link_session = blank_session();
        let html_links = "<!--StartFragment--><p>See <a href=\"https://example.org\">link</a></p><p>Next</p><!--EndFragment-->".to_owned();
        import_clipboard_payload(
            &mut link_session,
            &ClipboardPayload {
                word_html: Some(html_links),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste multi-para+link");
        assert_eq!(body_para_ids(&link_session).len(), 2);
        assert_eq!(body_para_text(&link_session, 0), "See link");
        assert_eq!(body_para_text(&link_session, 1), "Next");
        assert!(link_session.undo().is_some());
        assert!(!link_session.snapshot().can_undo);
        assert_eq!(body_para_ids(&link_session).len(), 1);
        assert_eq!(body_para_text(&link_session, 0), "");
    }

    fn assert_direct_import_error_rollback() {
        let mut locked = blank_session();
        let p0 = body_para_ids(&locked)[0];
        let part_id = locked.package().main_part_id().clone();
        locked
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertContentControl {
                    anchor_id: p0,
                    range: None,
                    kind: rocx_store::ContentControlKind::RichText,
                    alias: None,
                    tag: Some("locked".to_owned()),
                    lock: Some(rocx_store::ContentControlLock::ContentLocked),
                    placeholder: None,
                    tab_index: None,
                    required: false,
                    validation: None,
                    insert_after: true,
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert locked sdt");
        let sdt_p = *body_para_ids(&locked).last().expect("sdt para");
        locked
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: sdt_p,
                    utf16_offset: 0,
                },
            ))
            .expect("select inside locked sdt");
        locked.lifecycle_mut().dirty = false;
        let rev_before = locked.store().revision();
        let sel_before = locked.selection().clone();
        let err = import_clipboard_payload(
            &mut locked,
            &ClipboardPayload {
                plain_text: Some("ShouldFail".to_owned()),
                ..Default::default()
            },
            PasteMode::KeepTextOnly,
        )
        .unwrap_err();
        assert!(matches!(err, CommandError::Rejected(_)));
        assert_eq!(locked.store().revision(), rev_before);
        assert!(!locked.lifecycle().dirty);
        assert_eq!(locked.selection(), &sel_before);
    }

    fn assert_mid_materialization_error_rollback() {
        let mut mid_fail = blank_session();
        mid_fail.lifecycle_mut().dirty = false;
        let rev0 = mid_fail.store().revision();
        let sel0 = mid_fail.selection().clone();
        let bad_doc = super::ClipDocument {
            blocks: vec![
                super::ClipBlock::Paragraph(super::ClipParagraph {
                    ppr: Vec::new(),
                    items: vec![
                        super::ClipInline::Run {
                            text: "OK".to_owned(),
                            rpr: Vec::new(),
                            link: None,
                        },
                        super::ClipInline::Image(super::ClipImage {
                            bytes: TINY_PNG_BYTES.to_vec(),
                            content_type: "image/png".to_owned(),
                            width_emu: 914_400,
                            height_emu: 914_400,
                            name: "Tmp".to_owned(),
                            alt_text: None,
                        }),
                    ],
                }),
                super::ClipBlock::Paragraph(super::ClipParagraph {
                    ppr: Vec::new(),
                    items: vec![super::ClipInline::Run {
                        text: "\u{0000}".to_owned(),
                        rpr: Vec::new(),
                        link: None,
                    }],
                }),
            ],
        };
        assert!(
            super::materialize_clip_document(
                &mut mid_fail,
                &bad_doc,
                PasteMode::KeepSourceFormatting
            )
            .is_err()
        );
        assert_eq!(mid_fail.store().revision(), rev0);
        assert!(!mid_fail.lifecycle().dirty);
        assert_eq!(mid_fail.selection(), &sel0);
        assert!(!mid_fail.snapshot().can_undo);
        assert_eq!(mid_fail.store().body().index().drawings().len(), 0);
        assert_eq!(mid_fail.snapshot().word_count, 0);
        assert!(
            !mid_fail
                .package()
                .raw_parts()
                .keys()
                .any(|k| k.as_str().starts_with("word/media/"))
        );
    }

    #[test]
    fn single_undo_reverts_rich_image_and_multipara_link_pastes_and_direct_errors_roll_back() {
        assert_single_undo_image_paste();
        assert_single_undo_multipara_link_paste();
        assert_direct_import_error_rollback();
        assert_mid_materialization_error_rollback();
    }

    #[test]
    fn merged_table_paste_leaves_surviving_caret_for_insert_text() {
        let mut session = blank_session();
        let html = "<!--StartFragment--><table><tr><td>A</td><td>B</td></tr><tr><td colspan=\"2\">C</td></tr></table><!--EndFragment-->".to_owned();
        import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(html),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste merged table");

        session
            .execute_command(crate::commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": "!" }),
            ))
            .expect("insert text after merged table paste must use surviving cell paragraph");

        let focus_pid = session.selection().focus().paragraph_id;
        let p = rocx_store::ops::find_element_in_part(session.package().main_part(), focus_pid)
            .expect("surviving paragraph");
        assert_eq!(project_final_paragraph_text(p), "C!");
    }

    #[test]
    fn hyperlink_paste_allows_unlinked_offsets_and_avoids_nested_links() {
        let mut session = blank_session();
        let p0 = body_para_ids(&session)[0];
        let part_id = session.package().main_part_id().clone();
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Existing and tail".to_owned(),
                    },
                    TreeDocOp::InsertHyperlink {
                        paragraph_id: p0,
                        start: 0,
                        end: 8,
                        url: Some("https://first.example".to_owned()),
                        anchor: None,
                        tooltip: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("setup existing hyperlink");

        // 1. Paste hyperlink at unlinked offset 17 (end of "Existing and tail") -> BOTH links exist!
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 17,
                },
            ))
            .expect("unlinked caret");
        import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(
                    "<!--StartFragment--><p> <a href=\"https://example.org\">Link</a></p><!--EndFragment-->".to_owned(),
                ),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste link at unlinked offset");
        let xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
        )
        .expect("utf8");
        assert_eq!(xml.matches("<w:hyperlink").count(), 2);
        let ext_rels: Vec<_> = session
            .package()
            .relationships()
            .for_owner(Some(&part_id))
            .iter()
            .filter(|r| r.target_mode == rocx_store::TargetMode::External)
            .collect();
        assert_eq!(ext_rels.len(), 2);

        // 2. Paste hyperlink INSIDE existing hyperlink [0..8) at offset 4 -> avoids nested <w:hyperlink>.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
            ))
            .expect("inside existing hyperlink");
        import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(
                    "<!--StartFragment--><p><a href=\"https://nested.example\">Inner</a></p><!--EndFragment-->".to_owned(),
                ),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("paste inside existing hyperlink without nesting error");
        assert!(body_para_text(&session, 0).contains("ExisInnerting"));
        let xml2 = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
        )
        .expect("utf8");
        assert_eq!(xml2.matches("<w:hyperlink").count(), 2);
    }

    #[test]
    fn html_nested_tables_case_insensitive_and_corrupt_data_img_and_ooxml_edge_cases() {
        let tiny_b64 =
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, TINY_PNG_BYTES);

        // 1. Nested <table>...</table> does not close outer table early; DATA: case-insensitive;
        //    corrupt base64 <img> stripped cleanly; extreme height clamped.
        let mut session = blank_session();
        let html = format!(
            "<!--StartFragment--><table><tr><td>Outer<table><tr><td>Inner</td></tr></table>Tail</td></tr></table>\
             <p><img src=\"DATA:IMAGE/PNG;base64,{tiny_b64}\" width=\"10\" height=\"999999999\"/>\
             <img src=\"data:image/png;base64,!!!corrupt!!!\"/>KeepText</p><!--EndFragment-->"
        );
        import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(html),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("nested table + case-insensitive data + corrupt img stripped");
        assert_eq!(session.store().body().index().tables().len(), 1);
        assert_eq!(session.store().body().index().drawings().len(), 1);
        let xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize"),
        )
        .expect("utf8");
        assert!(xml.contains("Outer"));
        assert!(xml.contains("Inner"));
        assert!(xml.contains("Tail"));
        assert!(xml.contains("KeepText"));

        // 2. OOXML fragment with duplicate <w:b/> in <w:rPr> and invalid <w:gridCol w:w="0"/> falls back cleanly.
        let mut ooxml_session = blank_session();
        let ooxml = format!(
            r#"<w:document xmlns:w="{}"><w:body>
              <w:p><w:r><w:rPr><w:b/><w:b/></w:rPr><w:t>DupBold</w:t></w:r></w:p>
              <w:tbl><w:tblGrid><w:gridCol w:w="0"/><w:gridCol w:w="999999"/></w:tblGrid>
                <w:tr><w:tc><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C2</w:t></w:r></w:p></w:tc></w:tr>
              </w:tbl>
            </w:body></w:document>"#,
            rocx_store::WML_NS
        );
        import_clipboard_payload(
            &mut ooxml_session,
            &ClipboardPayload {
                ooxml_fragment: Some(ooxml),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("dedup props and invalid gridCol fallback succeed");
        assert_eq!(body_para_text(&ooxml_session, 0), "DupBold");
        assert_eq!(ooxml_session.store().body().index().tables().len(), 1);

        // 3. Multi-byte UTF-8 crossing byte 4096 in HTML prefix scan works cleanly.
        let prefix = "é".repeat(2100); // 4200 bytes; byte 4096 lies inside a 2-byte UTF-8 sequence.
        let mut utf8_session = blank_session();
        import_clipboard_payload(
            &mut utf8_session,
            &ClipboardPayload {
                word_html: Some(format!("<p>{prefix}</p>")),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("multibyte boundary prefix scan");
        assert_eq!(body_para_text(&utf8_session, 0), prefix);
    }

    #[test]
    fn html_table_colspan_63_with_trailing_cells_and_excess_rows_do_not_underflow() {
        let mut session = blank_session();
        let html =
            "<table><tr><td colspan=\"63\">First</td><td>Second</td><td>Third</td></tr></table>";
        import_clipboard_payload(
            &mut session,
            &ClipboardPayload {
                word_html: Some(html.to_owned()),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("colspan=63 + trailing cells must not panic or underflow");
        assert_eq!(session.store().body().index().tables().len(), 1);

        let mut many_rows = super::ClipTable::default();
        for _ in 0..(super::MAX_TABLE_ROWS + 5) {
            many_rows.rows.push(vec![super::ClipCell {
                colspan: 1,
                rowspan: 1,
                ..Default::default()
            }]);
        }
        let grid = super::compute_html_grid_layout(&many_rows);
        assert_eq!(grid.rows, super::MAX_TABLE_ROWS);
        assert_eq!(grid.placements.len(), super::MAX_TABLE_ROWS);
    }

    #[test]
    fn original_mode_copy_and_cut_never_leak_hidden_insertions() {
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{}"><w:body><w:p>
              <w:r><w:t xml:space="preserve">Hello </w:t></w:r>
              <w:ins w:id="1" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:t xml:space="preserve">NEW </w:t></w:r></w:ins>
              <w:r><w:t>world</w:t></w:r>
            </w:p><w:sectPr/></w:body></w:document>"#,
            rocx_store::WML_NS
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            (
                "word/styles.xml".to_owned(),
                format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS).as_bytes(),
            ),
            (
                "word/settings.xml".to_owned(),
                format!(
                    r#"<w:settings xmlns:w="{}"><w:trackRevisions/></w:settings>"#,
                    rocx_store::WML_NS
                )
                .as_bytes(),
            ),
        ])
        .expect("zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .expect("pkg");
        let mut session = EditorSession::from_package(
            pkg,
            None,
            SessionConfig {
                markup_mode: rocx_contracts::MarkupViewMode::Original,
                ..SessionConfig::default()
            },
        )
        .expect("session");
        let p0 = body_para_ids(&session)[0];
        let part_id = session.package().main_part_id().clone();
        let para =
            rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
        assert_eq!(session.project_paragraph_text(para), "Hello world");

        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 11,
                    },
                )
                .expect("selection"),
            )
            .expect("set selection");

        // 1. Copy in Original mode must export only "Hello world" (never hidden "NEW ").
        let copied = export_selection_to_clipboard(&session).expect("copy in Original");
        assert_eq!(copied.plain_text.as_deref(), Some("Hello world"));
        assert!(
            !copied.word_html.as_deref().unwrap_or("").contains("NEW"),
            "wordHtml leaked hidden insertion: {:?}",
            copied.word_html
        );
        assert!(
            !copied
                .ooxml_fragment
                .as_deref()
                .unwrap_or("")
                .contains("NEW"),
            "ooxmlFragment leaked hidden insertion: {:?}",
            copied.ooxml_fragment
        );

        // 2. Cut in Original mode exports "Hello world" and preserves hidden <w:ins>"NEW "</w:ins>.
        let cut_outcome = session
            .execute_command(crate::commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.cut").unwrap(),
                serde_json::json!({}),
            ))
            .expect("cut in Original");
        assert_eq!(cut_outcome.data["plainText"].as_str(), Some("Hello world"));
        assert!(
            !cut_outcome.data["wordHtml"]
                .as_str()
                .unwrap_or("")
                .contains("NEW")
        );
        assert_eq!(body_para_text(&session, 0), "NEW ");
    }

    #[test]
    fn decode_bounded_base64_and_empty_or_collapsed_clipboard_edge_cases() {
        let ok = super::decode_bounded_base64_labeled("SGVs\n bG8=\r\n", 16, "test")
            .expect("valid base64");
        assert_eq!(ok, b"Hello");

        assert!(matches!(
            super::decode_bounded_base64_labeled("!!!not-base64!!!", 64, "test"),
            Err(CommandError::BadRequest(_))
        ));
        assert!(matches!(
            super::decode_bounded_base64_labeled("QUJDREVGRw==", 3, "test"),
            Err(CommandError::PayloadTooLarge(_))
        ));

        let mut session = blank_session();
        let pid = body_para_ids(&session)[0];
        let part_id = session.package().main_part_id().clone();
        session
            .store_mut()
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: pid,
                    offset: 0,
                    text: "Sample".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pid,
                    utf16_offset: 3,
                },
            ))
            .unwrap();
        let collapsed_copy = export_selection_to_clipboard(&session).expect("collapsed copy");
        assert_eq!(collapsed_copy.plain_text, None);

        let empty_payload = ClipboardPayload::default();
        let changed = super::import_clipboard_payload_changed(
            &mut session,
            &empty_payload,
            PasteMode::KeepSourceFormatting,
        )
        .expect("empty payload ok");
        assert!(!changed);
        assert_eq!(body_para_text(&session, 0), "Sample");
    }

    #[test]
    fn html_entities_css_cf_fragment_and_plain_text_sanitization() {
        let mut s = blank_session();
        let bad_payload = ClipboardPayload {
            word_html: Some("<p>Bad &customEntity;</p>".to_owned()),
            ..Default::default()
        };
        assert!(matches!(
            import_clipboard_payload(&mut s, &bad_payload, PasteMode::KeepSourceFormatting),
            Err(CommandError::BadRequest(_))
        ));

        let bad_num = ClipboardPayload {
            word_html: Some("<p>&#x110000;</p>".to_owned()),
            ..Default::default()
        };
        assert!(matches!(
            import_clipboard_payload(&mut s, &bad_num, PasteMode::KeepSourceFormatting),
            Err(CommandError::BadRequest(_))
        ));

        let truncated_cf = "Version:0.9\r\n<!--StartFragment--><p style=\"color:#abc;font-size:12px;font-family:'Calibri';text-align:justify;background:url(x)\">\
             A&nbsp;B&#x2014;&#169;&hellip;&amp;&lt;&gt;&quot;&apos;</p><style>.x{}</style>";
        import_clipboard_payload(
            &mut s,
            &ClipboardPayload {
                word_html: Some(truncated_cf.to_owned()),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("truncated cf html");
        let all_text = body_para_ids(&s)
            .iter()
            .enumerate()
            .map(|(i, _)| body_para_text(&s, i))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(all_text.contains("A\u{00A0}B\u{2014}\u{00A9}\u{2026}&<>\"'"));

        let mut plain_dst = blank_session();
        import_clipboard_payload(
            &mut plain_dst,
            &ClipboardPayload {
                plain_text: Some("Line1\r\n\tTabbed\x00Clean\rLine3".to_owned()),
                ..Default::default()
            },
            PasteMode::KeepTextOnly,
        )
        .expect("plain text sanitize");
        assert_eq!(body_para_ids(&plain_dst).len(), 3);
        assert_eq!(body_para_text(&plain_dst, 0), "Line1");
        assert!(body_para_text(&plain_dst, 1).contains("TabbedClean"));
        assert_eq!(body_para_text(&plain_dst, 2), "Line3");
    }

    #[test]
    fn corrupt_png_malformed_ooxml_and_clear_table_cells_preserve_invariants() {
        let mut session = blank_session();
        let pid = body_para_ids(&session)[0];
        session
            .store_mut()
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: pid,
                    offset: 0,
                    text: "Untouched".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        assert!(
            import_clipboard_payload(
                &mut session,
                &ClipboardPayload {
                    png_bytes: Some(vec![1, 2, 3, 4]),
                    ..Default::default()
                },
                PasteMode::KeepSourceFormatting,
            )
            .is_err()
        );
        assert_eq!(body_para_text(&session, 0), "Untouched");

        assert!(
            import_clipboard_payload(
                &mut session,
                &ClipboardPayload {
                    ooxml_fragment: Some("<unclosed><w:p>".to_owned()),
                    ..Default::default()
                },
                PasteMode::KeepSourceFormatting,
            )
            .is_err()
        );
        assert_eq!(body_para_text(&session, 0), "Untouched");

        // Build 2x2 table via HTML paste, then clear its cells with clear_table_cells_contents.
        let mut tbl_session = blank_session();
        import_clipboard_payload(
            &mut tbl_session,
            &ClipboardPayload {
                word_html: Some(
                    "<table><tr><td>C1</td><td>C2</td></tr><tr><td>C3</td><td>C4</td></tr></table>"
                        .to_owned(),
                ),
                ..Default::default()
            },
            PasteMode::KeepSourceFormatting,
        )
        .expect("html table");
        let tbl_elem = tbl_session
            .package()
            .main_part()
            .root
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .and_then(|b| {
                b.children
                    .iter()
                    .filter_map(rocx_store::OoxmlNode::as_element)
                    .find(|e| e.is_wml("tbl"))
            })
            .expect("table");
        let mut tc_ids = Vec::new();
        for tr_n in &tbl_elem.children {
            if let Some(tr) = tr_n.as_element().filter(|e| e.is_wml("tr")) {
                for tc_n in &tr.children {
                    if let Some(tc) = tc_n.as_element().filter(|e| e.is_wml("tc")) {
                        tc_ids.push(tc.id);
                    }
                }
            }
        }
        assert_eq!(tc_ids.len(), 4);
        super::clear_table_cells_contents(&mut tbl_session, &StoryScope::Body, &tc_ids)
            .expect("clear cells");
    }
}
