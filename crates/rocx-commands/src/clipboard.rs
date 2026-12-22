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
    Image(Box<ClipImage>),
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
    props: ClipImageProps,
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

mod walk_inline_slice;
use self::walk_inline_slice::story_part_id;
pub(crate) use self::walk_inline_slice::{
    export_range_selection, import_clipboard_payload_changed,
};
pub use self::walk_inline_slice::{export_selection_to_clipboard, import_clipboard_payload};

mod rpr_inline_css;
use self::rpr_inline_css::{
    build_payload_from_clip_doc, detect_raster_mime, enforce_payload_pre_bounds,
    ensure_paste_editable, extract_drawing_image, parse_payload_by_priority, render_plain_text,
};

mod raw;
use self::raw::{
    parse_raw_wml_blocks, parse_raw_wml_para, parse_raw_wml_table, parse_word_html,
    parse_xml_package_parts,
};

mod materialize_clip_document;
pub(crate) use self::materialize_clip_document::decode_bounded_base64_labeled;
use self::materialize_clip_document::{
    decode_bounded_base64, escape_html_attr, escape_html_text, extract_html_block_ppr,
    finish_html_table, finish_html_table_cell, finish_html_table_row, handle_html_text,
    highlight_name_to_hex, is_toggle_on, materialize_clip_document, normalize_hex_color,
    parse_css_color, parse_html_img, parse_inline_css_into_rpr, parse_plain_text, parse_png_bytes,
    resolve_html_entity, sanitize_css_font_family, start_html_table_cell, start_html_table_row,
    tag_default_rpr, upsert_prop,
};

mod clip_paragraph;
pub(crate) use self::clip_paragraph::{clear_table_cells_contents, insert_clip_blocks_at};
use self::clip_paragraph::{
    flatten_doc_to_plain, insert_clip_paragraph, materialize_inner, snapshot_dest_run_props,
    split_para_at_cursor,
};

mod image_props;
use self::image_props::{
    ClipImageProps, build_image_post_insert_ops, extract_ooxml_drawing_props,
    render_wml_drawing_image,
};

mod image_props_raw;
use self::image_props_raw::extract_raw_drawing_props;

mod table;
#[cfg(test)]
use self::table::compute_html_grid_layout;
use self::table::insert_clip_table;

struct RangeExportCtx<'a> {
    pkg: &'a OoxmlPackage,
    part_id: &'a PartId,
    ranges: &'a BTreeMap<NodeId, Vec<(usize, usize)>>,
    blocks: &'a mut Vec<ClipBlock>,
}

struct InlineSliceCtx<'a> {
    pkg: &'a OoxmlPackage,
    part_id: &'a PartId,
    sel_ranges: &'a [(usize, usize)],
    cursor_u16: &'a mut usize,
    items: &'a mut Vec<ClipInline>,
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

// ---------- 1. Bounded OOXML Fragment Parser ----------

#[derive(Default)]
struct FragmentRels {
    links: BTreeMap<String, String>,
    image_targets: BTreeMap<String, String>,
    media: BTreeMap<String, (Vec<u8>, String)>,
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

#[derive(Clone, Copy)]
struct MaterializeConfig<'a> {
    paste_mode: PasteMode,
    markup_mode: MarkupViewMode,
    markup_filter: &'a MarkupFilter,
    tracked: Option<&'a TrackedAuthoringConfig>,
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

#[cfg(test)]
mod tests;
