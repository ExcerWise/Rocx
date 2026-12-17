//! CommonMark / GitHub Flavored Markdown importer via `pulldown-cmark 0.13.6`.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use rocx_contracts::{
    EngineError, ImportWarning, ImportWarningKind, ResourceLimits, sanitize_hyperlink_url,
};
use rocx_layout::MAX_IMAGE_BYTES;
use rocx_paint_ir::images::decode_raster_image;
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
    OoxmlPackage, PIC_NS, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS,
    StoreError, WML_NS, WP_NS, WarningCollector, escape_xml, escape_xml_attr, is_valid_xml_text,
    write_zip_deterministic,
};

use crate::limits::MAX_MARKDOWN_BYTES;
use crate::{DocumentImporter, FormatId, ImportOptions, ImportResult, IoError};

const EMU_PER_PX_96DPI: i64 = 9_525;
const MAX_INLINE_WIDTH_EMU: i64 = 5_943_600;
const MAX_INLINE_HEIGHT_EMU: i64 = 8_229_600;
const TABLE_TOTAL_WIDTH_TWIPS: i32 = 9_360;
const MIN_TABLE_COL_TWIPS: i32 = 240;
const MAX_TABLE_COLS: usize = 63;
const MAX_WORD_LIST_LEVEL: u8 = 8;
const MAX_LIST_START_VALUE: u64 = 999_999;

/// Importer converting UTF-8 CommonMark/GFM Markdown into a canonical OOXML package.
#[derive(Debug, Clone, Copy, Default)]
pub struct MarkdownImporter;

impl DocumentImporter for MarkdownImporter {
    fn format(&self) -> FormatId {
        FormatId::Markdown
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_markdown_to_package(bytes, opts)
    }
}

mod embed_data_image;

mod zip_bytes;

mod xml;
pub use self::xml::import_markdown_to_package;
use self::xml::{
    append_text_to_paragraph_target, append_to_paragraph_target, build_content_types_xml,
    build_doc_rels_xml, build_document_xml, build_footnotes_xml, build_inline_drawing_run,
    build_numbering_xml, build_paragraph_xml, build_rels_xml, build_root_rels_xml,
    build_run_properties_xml, build_settings_xml, build_styles_xml, compute_drawing_emu,
    empty_aligned_paragraph, footnote_ref_only_paragraph, heading_level_num,
    matches_declared_image_magic, needs_xml_space_preserve, parse_data_image_uri,
    sanitize_xml_10_text,
};

#[derive(Debug, Clone, Copy, Default)]
struct InlineFlags {
    bold: u32,
    italic: u32,
    strike: u32,
}

#[derive(Debug, Clone)]
struct ListLevel {
    num_id: u32,
    level: u8,
    item_needs_marker: bool,
}

#[derive(Debug, Clone)]
struct NumListDef {
    num_id: u32,
    abstract_num_id: u32,
    start: Option<(u8, u64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunStyleKey {
    bold: bool,
    italic: bool,
    strike: bool,
    is_code: bool,
    in_link: bool,
}

impl RunStyleKey {
    fn from_state(flags: InlineFlags, is_code: bool, in_link: bool) -> Self {
        Self {
            bold: flags.bold > 0,
            italic: flags.italic > 0,
            strike: flags.strike > 0,
            is_code,
            in_link,
        }
    }
}

#[derive(Debug, Clone)]
struct PendingTextRun {
    style: RunStyleKey,
    text: String,
}

/// Coalesces adjacent text runs sharing identical `<w:rPr>` properties within a run container.
#[derive(Debug, Clone, Default)]
struct RunBuffer {
    runs_xml: String,
    pending: Option<PendingTextRun>,
}

impl RunBuffer {
    fn push_text(&mut self, style: RunStyleKey, text: &str) -> Result<(), IoError> {
        if text.is_empty() {
            return Ok(());
        }
        if let Some(pending) = self.pending.as_mut()
            && pending.style == style
        {
            pending.text.push_str(text);
            return Ok(());
        }
        self.flush_pending()?;
        self.pending = Some(PendingTextRun {
            style,
            text: text.to_owned(),
        });
        Ok(())
    }

    fn push_xml(&mut self, xml: &str) -> Result<(), IoError> {
        self.flush_pending()?;
        self.runs_xml.push_str(xml);
        Ok(())
    }

    fn flush_pending(&mut self) -> Result<(), IoError> {
        let Some(pending) = self.pending.take() else {
            return Ok(());
        };
        let escaped = escape_xml(&pending.text)?;
        let rpr = build_run_properties_xml(pending.style);
        let space_attr = if needs_xml_space_preserve(&pending.text) {
            r#" xml:space="preserve""#
        } else {
            ""
        };
        let _ = write!(
            self.runs_xml,
            "<w:r>{rpr}<w:t{space_attr}>{escaped}</w:t></w:r>"
        );
        Ok(())
    }

    fn is_empty(&self) -> bool {
        self.runs_xml.is_empty() && self.pending.is_none()
    }

    fn into_runs_xml(mut self) -> Result<String, IoError> {
        self.flush_pending()?;
        Ok(self.runs_xml)
    }
}

#[derive(Debug, Clone)]
struct ActiveLink {
    rel_id: String,
    tooltip: Option<String>,
    runs: RunBuffer,
}

#[derive(Debug, Clone)]
struct ActiveImage {
    dest_url: String,
    title: String,
    alt_text: String,
    nested_depth: usize,
}

#[derive(Debug, Clone)]
struct ActiveParagraph {
    heading_level: Option<u8>,
    blockquote_depth: u32,
    num_pr: Option<(u32, u8)>,
    list_indent_level: Option<u8>,
    table_align: Option<Alignment>,
    prepend_footnote_ref: bool,
    runs: RunBuffer,
    link_stack: Vec<Option<ActiveLink>>,
}

#[derive(Debug, Clone)]
struct MdTableRow {
    is_header: bool,
    cells: Vec<String>,
}

#[derive(Debug, Clone)]
struct MdTableState {
    alignments: Vec<Alignment>,
    rows: Vec<MdTableRow>,
    current_row: Option<MdTableRow>,
    in_cell: bool,
    current_cell_col: usize,
    current_cell_xml: String,
}

#[derive(Debug, Clone)]
struct ActiveFootnote {
    note_id: i32,
    xml: String,
    needs_ref_mark: bool,
}

#[derive(Debug, Clone)]
struct EmbeddedMedia {
    part_name: String,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
struct StoryRel {
    id: String,
    rel_type: &'static str,
    target: String,
    external: bool,
}

#[derive(Debug, Clone)]
struct StoryRels {
    next_id: u32,
    rels: Vec<StoryRel>,
}

impl StoryRels {
    fn new(first_dynamic_id: u32) -> Self {
        Self {
            next_id: first_dynamic_id,
            rels: Vec::new(),
        }
    }

    fn alloc_rel(&mut self, rel_type: &'static str, target: String, external: bool) -> String {
        let id = format!("rId{}", self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        self.rels.push(StoryRel {
            id: id.clone(),
            rel_type,
            target,
            external,
        });
        id
    }
}

struct MdBuildState<'a> {
    limits: &'a ResourceLimits,
    warnings: WarningCollector,
    body_xml: String,
    body_rels: StoryRels,
    footnote_rels: StoryRels,
    media: Vec<EmbeddedMedia>,
    media_extensions: BTreeMap<String, &'static str>,
    total_media_bytes: usize,
    next_doc_pr_id: u32,
    elements: usize,
    list_items: usize,
    table_cells: usize,
    emitted_chars: usize,
    blockquote_depth: u32,
    list_stack: Vec<ListLevel>,
    num_defs: Vec<NumListDef>,
    next_num_id: u32,
    inline: InlineFlags,
    in_code_block: bool,
    code_block_buf: String,
    in_html_block: bool,
    html_block_buf: String,
    active_para: Option<ActiveParagraph>,
    active_image: Option<ActiveImage>,
    table_stack: Vec<MdTableState>,
    footnote_ids: BTreeMap<String, i32>,
    next_footnote_id: i32,
    footnotes: BTreeMap<i32, String>,
    active_footnote: Option<ActiveFootnote>,
    ignored_footnote_depth: u32,
}

#[cfg(test)]
mod tests;
