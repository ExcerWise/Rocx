//! Pure-Rust bounded HTML5/XHTML (`.html`/`.htm`) importer and semantic HTML exporter.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io::Cursor;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use encoding_rs::Encoding;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder as _};
use rocx_contracts::{
    EngineError, ImportWarning, ImportWarningKind, PartId, ResourceLimits, sanitize_hyperlink_url,
};
use rocx_layout::{MAX_IMAGE_BYTES, PackageMetadata, ThemeCatalog};
use rocx_paint_ir::images::decode_raster_image;
use rocx_store::{
    CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, CP_NS,
    DC_NS, DCTERMS_NS, DRAWINGML_NS, MAX_STYLE_CHAIN_DEPTH, NodeKind, OPC_CONTENT_TYPES_NS,
    OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlProperty, PIC_NS,
    REL_TYPE_CORE_PROPERTIES, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS,
    StoreError, StyleDefinition, StyleKind, TargetMode, WML_NS, WP_NS, WarningCollector, XSI_NS,
    XmlNamespace, escape_xml, escape_xml_attr, is_valid_xml_text, list_styles, part_name_key,
    resolve_internal_target, write_zip_deterministic,
};
use sha2::{Digest, Sha256};

use crate::limits::{MAX_EPUB_CHAPTERS, MAX_HTML_BYTES, MAX_HTML_NODES};
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportArtifact, ExportContext,
    ExportOptions, FormatId, ImportOptions, ImportResult, IoError,
};

const MAX_HTML_DEPTH: usize = 256;
const MAX_HTML_TABLE_COLS: usize = 63;
const MAX_HTML_TABLE_ROWS: usize = 10_000;
const MAX_WORD_LIST_LEVEL: u8 = 8;
const MAX_WALK_DEPTH: usize = 64;
const EMU_PER_PX_96DPI: i64 = 9_525;
const EMU_PER_TWIP: i64 = 635;
const MAX_INLINE_WIDTH_EMU: i64 = 5_943_600;
const MAX_INLINE_HEIGHT_EMU: i64 = 8_229_600;
const TABLE_TOTAL_WIDTH_TWIPS: i32 = 9_360;
const MIN_TABLE_COL_TWIPS: i32 = 240;
/// Font sizes (half-points) of the `Heading1`..`Heading6` styles created for `<h1>`..`<h6>`.
const HEADING_FONT_SIZES_HP: [u32; 6] = [40, 32, 28, 26, 24, 22];
/// Font size (half-points) of the `CodeBlock` style created for `<pre>`.
const CODE_BLOCK_FONT_SIZE_HP: u32 = 20;
const HTML_META_PRESCAN_BYTES: usize = 16_384;
const HTML_CHARSET_DETECT_BYTES: usize = 65_536;

/// Lossy HTML5/XHTML (`.html`/`.htm`) codec with strict XSS/SSRF sanitization.
#[derive(Debug, Clone, Copy, Default)]
pub struct HtmlCodec;

impl DocumentImporter for HtmlCodec {
    fn format(&self) -> FormatId {
        FormatId::Html
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_html_to_package(bytes, opts)
    }
}

impl DocumentExporter for HtmlCodec {
    fn format(&self) -> FormatId {
        FormatId::Html
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        export_document_to_html(ctx, opts)
    }
}

mod dom_tree;
#[cfg(test)]
pub(crate) use self::dom_tree::parse_xhtml_fragment;
use self::dom_tree::{decode_html_entities, find_ascii_case_insensitive, push_html_warning};
pub use self::dom_tree::{export_document_to_html, import_html_to_package};
pub(crate) use self::dom_tree::{is_plausible_html_bytes, parse_xhtml_fragment_with_budget};

mod walk_dom_element;
use self::walk_dom_element::{convert_dom_to_ast, is_safe_fragment_id, walk_dom_children};
pub(crate) use self::walk_dom_element::{escape_clean_xml, escape_clean_xml_attr};

mod normalize_single_table;
use self::normalize_single_table::{
    apply_element_styles, charge_or_reuse_media, decode_data_image_uri,
    has_remote_or_unsafe_scheme, resolve_image_emu, walk_inline_element, walk_table_element,
};

mod ooxml;
#[cfg(test)]
use self::ooxml::{build_ooxml_core_xml, build_ooxml_doc_rels};
pub(crate) use self::ooxml::{
    build_ooxml_zip_from_html_ast, export_package_to_html_bundle, shared_css_rules,
};
use self::ooxml::{emit_html_blocks, render_standalone_html5};

mod html_drawing;
use self::html_drawing::{
    build_para_inline_css, build_row_grid_slots, collect_body_list_sequence, emit_html_inlines,
    emit_html_list_item, emit_html_table, flush_finished_lists, has_bottom_p_bdr,
    para_contains_page_break, para_left_indent_twips, render_footnotes_section,
    strip_block_implied_run_style,
};

mod rpr_elem_style;
use self::rpr_elem_style::{
    apply_props_to_run_style, apply_rpr_elem_to_run_style, collect_list_kinds,
    compute_html_rowspan_matrix, emit_html_tr, extract_plain_para_text, find_blip_embed_rid,
    find_drawing_alt, find_drawing_extent_px, find_raw_part_bytes, find_wml_child, index_footnotes,
    is_deleted_elem, is_inserted_wrapper, resolve_num_pr, resolve_outline_lvl,
};

// ---------------------------------------------------------------------------
// Shared HTML / XHTML AST Types (reused by `epub.rs`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum HtmlAlign {
    #[default]
    Left,
    Center,
    Right,
    Both,
}

impl HtmlAlign {
    fn as_wml(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
            Self::Both => "both",
        }
    }

    fn as_css(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
            Self::Both => "justify",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HtmlVertAlign {
    Superscript,
    Subscript,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct HtmlRunStyle {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub monospace: bool,
    pub vert_align: Option<HtmlVertAlign>,
    pub color_hex: Option<String>,
    pub bg_hex: Option<String>,
    pub font_size_hp: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct HtmlParaStyle {
    pub align: HtmlAlign,
    pub margin_left_twips: Option<i32>,
    pub outline_lvl: Option<u8>,
    pub page_break_before: bool,
    pub num_id: Option<u32>,
    pub ilvl: u8,
    pub code_block: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HtmlLinkTarget {
    External(String),
    Anchor(String),
}

#[derive(Debug, Clone)]
pub(crate) struct HtmlImageAsset {
    pub ext: &'static str,
    pub mime: &'static str,
    pub bytes: Arc<[u8]>,
    pub digest: [u8; 32],
    pub cx_emu: i64,
    pub cy_emu: i64,
    pub alt: String,
}

#[derive(Debug, Clone)]
pub(crate) enum HtmlInline {
    Text {
        text: String,
        style: HtmlRunStyle,
    },
    Break {
        page: bool,
    },
    Hyperlink {
        target: HtmlLinkTarget,
        inlines: Vec<HtmlInline>,
    },
    FootnoteRef {
        id: i32,
    },
    Image(HtmlImageAsset),
}

#[derive(Debug, Clone, Default)]
pub(crate) struct HtmlPara {
    pub style: HtmlParaStyle,
    pub inlines: Vec<HtmlInline>,
    pub is_hr: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HtmlVMerge {
    Restart,
    Continue,
}

#[derive(Debug, Clone)]
pub(crate) struct HtmlTableCell {
    pub blocks: Vec<HtmlBlock>,
    pub grid_span: usize,
    pub vmerge: Option<HtmlVMerge>,
    pub bg_hex: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct HtmlTableRow {
    pub is_header: bool,
    pub cells: Vec<HtmlTableCell>,
}

#[derive(Debug, Clone)]
pub(crate) enum HtmlBlock {
    Paragraph(HtmlPara),
    Table(Vec<HtmlTableRow>),
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct HtmlListDef {
    pub id: u32,
    pub ordered: bool,
    pub start: u32,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct HtmlDocAst {
    pub title: Option<String>,
    pub author: Option<String>,
    pub lang: Option<String>,
    pub lists: Vec<HtmlListDef>,
    pub blocks: Vec<HtmlBlock>,
    pub footnotes: BTreeMap<i32, Vec<HtmlPara>>,
}

#[derive(Debug, Clone)]
pub(crate) struct HtmlResolvedImage {
    pub ext: &'static str,
    pub mime: &'static str,
    pub bytes: Arc<[u8]>,
    pub digest: [u8; 32],
}

#[derive(Debug, Clone)]
pub(crate) struct CachedHtmlMedia {
    pub bytes: Arc<[u8]>,
    pub width_px: u32,
    pub height_px: u32,
}

#[derive(Debug, Default)]
pub(crate) struct HtmlParseBudget {
    pub raw_bytes: usize,
    pub nodes: usize,
    pub text_chars: usize,
    pub media_bytes: usize,
    pub seen_media: BTreeMap<[u8; 32], CachedHtmlMedia>,
}

// ---------------------------------------------------------------------------
// Zero-Dep Bounded HTML5 / XHTML Tokenizer & Tree Builder
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct DomElem {
    tag: String,
    attrs: BTreeMap<String, String>,
    children: Vec<DomNode>,
}

#[derive(Debug)]
enum DomNode {
    Element(DomElem),
    Text(String),
}

#[derive(Debug)]
enum HtmlToken {
    StartTag {
        name: String,
        attrs: BTreeMap<String, String>,
        self_closing: bool,
    },
    EndTag {
        name: String,
    },
    Text(String),
    Cdata(String),
}

struct HtmlTokenizer<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> HtmlTokenizer<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn next_token(&mut self) -> Option<HtmlToken> {
        while self.pos < self.src.len() {
            let rest = self.rest();
            if !rest.starts_with('<') {
                return Some(self.read_text_token());
            }
            if let Some(tok) = self.read_markup_token() {
                return Some(tok);
            }
        }
        None
    }

    fn read_text_token(&mut self) -> HtmlToken {
        let rest = self.rest();
        let end = rest.find('<').unwrap_or(rest.len());
        let raw = &rest[..end];
        self.pos += end;
        HtmlToken::Text(decode_html_entities(raw))
    }

    fn read_markup_token(&mut self) -> Option<HtmlToken> {
        let rest = self.rest();
        if rest.starts_with("<!--") {
            self.skip_until_str("-->");
            return None;
        }
        if rest.starts_with("<![CDATA[") {
            self.pos += 9;
            let after = self.rest();
            let end = after.find("]]>").unwrap_or(after.len());
            let cdata = after[..end].to_owned();
            self.pos += end + usize::from(after[end..].starts_with("]]>")) * 3;
            return Some(HtmlToken::Cdata(cdata));
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            self.skip_until_byte(b'>');
            return None;
        }
        if rest.starts_with("</") {
            return self.read_end_tag();
        }
        let Some(after_lt) = rest.get(1..) else {
            self.pos += 1;
            return Some(HtmlToken::Text("<".to_owned()));
        };
        if after_lt
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        {
            return self.read_start_tag();
        }
        self.pos += 1;
        Some(HtmlToken::Text("<".to_owned()))
    }

    fn skip_until_str(&mut self, marker: &str) {
        if let Some(idx) = self.rest().find(marker) {
            self.pos += idx + marker.len();
        } else {
            self.pos = self.src.len();
        }
    }

    fn skip_until_byte(&mut self, needle: u8) {
        if let Some(idx) = self.rest().as_bytes().iter().position(|&b| b == needle) {
            self.pos += idx + 1;
        } else {
            self.pos = self.src.len();
        }
    }

    fn read_end_tag(&mut self) -> Option<HtmlToken> {
        self.pos += 2;
        let name = self.consume_tag_name();
        self.skip_until_byte(b'>');
        if name.is_empty() {
            return None;
        }
        Some(HtmlToken::EndTag { name })
    }

    fn read_start_tag(&mut self) -> Option<HtmlToken> {
        self.pos += 1;
        let name = self.consume_tag_name();
        if name.is_empty() {
            return None;
        }
        let attrs = self.consume_attributes();
        let mut self_closing = false;
        let rest = self.rest();
        if rest.starts_with("/>") {
            self_closing = true;
            self.pos += 2;
        } else if rest.starts_with('>') {
            self.pos += 1;
        }
        if !self_closing && matches!(name.as_str(), "script" | "style") {
            self.skip_raw_text_element(&name);
        }
        Some(HtmlToken::StartTag {
            name,
            attrs,
            self_closing,
        })
    }

    fn consume_tag_name(&mut self) -> String {
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | ':') {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        self.src[start..self.pos].to_ascii_lowercase()
    }

    fn consume_attributes(&mut self) -> BTreeMap<String, String> {
        let mut attrs = BTreeMap::new();
        while self.pos < self.src.len() {
            self.skip_ws();
            let rest = self.rest();
            if rest.is_empty() || rest.starts_with('>') || rest.starts_with("/>") {
                break;
            }
            if rest.starts_with('/') {
                self.pos += 1;
                continue;
            }
            let attr_name = self.consume_attr_name();
            if attr_name.is_empty() {
                self.advance_one_char();
                continue;
            }
            self.skip_ws();
            let val = if self.rest().starts_with('=') {
                self.pos += 1;
                self.skip_ws();
                self.consume_attr_value()
            } else {
                String::new()
            };
            attrs.entry(attr_name).or_insert(val);
        }
        attrs
    }

    fn consume_attr_name(&mut self) -> String {
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if !ch.is_whitespace() && !matches!(ch, '=' | '>' | '/' | '<') {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        self.src[start..self.pos].to_ascii_lowercase()
    }

    fn consume_attr_value(&mut self) -> String {
        let rest = self.rest();
        if let Some(quote) = rest.chars().next().filter(|&c| c == '"' || c == '\'') {
            self.pos += 1;
            let inner_start = self.pos;
            while let Some(ch) = self.rest().chars().next() {
                if ch == quote {
                    let raw = &self.src[inner_start..self.pos];
                    self.pos += 1;
                    return decode_html_entities(raw);
                }
                self.pos += ch.len_utf8();
            }
            return decode_html_entities(&self.src[inner_start..self.pos]);
        }
        let start = self.pos;
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() || ch == '>' {
                break;
            }
            self.pos += ch.len_utf8();
        }
        decode_html_entities(&self.src[start..self.pos])
    }

    fn skip_raw_text_element(&mut self, tag: &str) {
        let needle = format!("</{tag}");
        while self.pos < self.src.len() {
            let Some(found) = find_ascii_case_insensitive(self.rest(), &needle) else {
                self.pos = self.src.len();
                return;
            };
            self.pos += found + needle.len();
            if self
                .rest()
                .chars()
                .next()
                .is_some_and(|c| c == '>' || c.is_whitespace())
            {
                self.skip_until_byte(b'>');
                return;
            }
        }
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.rest().chars().next() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn advance_one_char(&mut self) {
        if let Some(ch) = self.rest().chars().next() {
            self.pos += ch.len_utf8();
        }
    }
}

enum DecodedEntity {
    Char(char),
    Str(&'static str),
}

// ---------------------------------------------------------------------------
// DOM -> HtmlDocAst Conversion & CSS Subset Sanitizer
// ---------------------------------------------------------------------------

struct AstBuildCtx<'a> {
    ast: HtmlDocAst,
    limits: &'a ResourceLimits,
    budget: &'a mut HtmlParseBudget,
    cancel: &'a CancellationToken,
    warnings: &'a mut WarningCollector,
    resolve_image: &'a mut dyn FnMut(&str) -> Result<Option<HtmlResolvedImage>, IoError>,
    next_list_id: u32,
    list_stack: Vec<ActiveHtmlList>,
    blockquote_depth: usize,
    in_pre: bool,
    active_para: Option<HtmlPara>,
    pending_list_marker: Option<usize>,
    footnote_ids_by_key: BTreeMap<String, i32>,
    next_footnote_id: i32,
    active_footnote_id: Option<i32>,
    active_footnote_paras: Vec<HtmlPara>,
}

struct ActiveHtmlList {
    num_id: Option<u32>,
    ordered: bool,
    start: u32,
    level: u8,
}

impl<'a> AstBuildCtx<'a> {
    fn new(
        limits: &'a ResourceLimits,
        budget: &'a mut HtmlParseBudget,
        cancel: &'a CancellationToken,
        warnings: &'a mut WarningCollector,
        resolve_image: &'a mut dyn FnMut(&str) -> Result<Option<HtmlResolvedImage>, IoError>,
    ) -> Self {
        Self {
            ast: HtmlDocAst::default(),
            limits,
            budget,
            cancel,
            warnings,
            resolve_image,
            next_list_id: 1,
            list_stack: Vec::new(),
            blockquote_depth: 0,
            in_pre: false,
            active_para: None,
            pending_list_marker: None,
            footnote_ids_by_key: BTreeMap::new(),
            next_footnote_id: 1,
            active_footnote_id: None,
            active_footnote_paras: Vec::new(),
        }
    }

    fn flush_para(&mut self) {
        if let Some(p) = self.active_para.take() {
            self.push_block(HtmlBlock::Paragraph(p));
        }
    }

    fn push_block(&mut self, block: HtmlBlock) {
        if self.active_footnote_id.is_some() {
            if let HtmlBlock::Paragraph(p) = block {
                self.active_footnote_paras.push(p);
            }
        } else {
            self.ast.blocks.push(block);
        }
    }

    fn ensure_para(&mut self, base_para: &HtmlParaStyle) {
        if self.active_para.is_none() {
            let mut style = base_para.clone();
            if let Some(stack_idx) = self.pending_list_marker.take() {
                if let Some((num_id, ilvl)) = self.resolve_or_alloc_list_id(stack_idx) {
                    style.num_id = Some(num_id);
                    style.ilvl = ilvl;
                }
            } else if let Some(top) = self.list_stack.last() {
                let list_ind = (i32::from(top.level) + 1) * 720;
                style.margin_left_twips = Some(
                    style
                        .margin_left_twips
                        .unwrap_or(0)
                        .saturating_add(list_ind),
                );
            }
            if self.blockquote_depth > 0 {
                let quote_ind = i32::try_from(self.blockquote_depth).unwrap_or(8) * 720;
                style.margin_left_twips = Some(
                    style
                        .margin_left_twips
                        .unwrap_or(0)
                        .saturating_add(quote_ind),
                );
            }
            if self.in_pre {
                style.code_block = true;
            }
            self.active_para = Some(HtmlPara {
                style,
                inlines: Vec::new(),
                is_hr: false,
            });
        }
    }

    fn resolve_or_alloc_list_id(&mut self, stack_idx: usize) -> Option<(u32, u8)> {
        let entry = self.list_stack.get(stack_idx)?;
        let level = entry.level;
        if let Some(id) = entry.num_id {
            return Some((id, level));
        }
        let ordered = entry.ordered;
        let start = entry.start;
        if stack_idx > 0
            && start == 1
            && self.list_stack[stack_idx - 1].ordered == ordered
            && let Some((parent_id, _)) = self.resolve_or_alloc_list_id(stack_idx - 1)
        {
            self.list_stack[stack_idx].num_id = Some(parent_id);
            return Some((parent_id, level));
        }
        let num_id = self.next_list_id;
        self.next_list_id = self.next_list_id.saturating_add(1);
        self.ast.lists.push(HtmlListDef {
            id: num_id,
            ordered,
            start,
        });
        self.list_stack[stack_idx].num_id = Some(num_id);
        Some((num_id, level))
    }

    fn alloc_footnote_id(&mut self, key: &str) -> i32 {
        if let Some(&existing) = self.footnote_ids_by_key.get(key) {
            return existing;
        }
        let id = self.next_footnote_id;
        self.next_footnote_id = self.next_footnote_id.saturating_add(1);
        self.footnote_ids_by_key.insert(key.to_owned(), id);
        id
    }
}

// ---------------------------------------------------------------------------
// HTML Table Normalization (colspan / rowspan -> OOXML gridSpan / vMerge)
// ---------------------------------------------------------------------------

struct RawHtmlCell<'a> {
    elem: &'a DomElem,
    colspan: usize,
    rowspan: usize,
    is_header: bool,
    bg_hex: Option<String>,
}

struct ActiveRowSpan {
    remaining_rows: usize,
    grid_span: usize,
    bg_hex: Option<String>,
}

// ---------------------------------------------------------------------------
// HtmlDocAst -> Canonical OOXML ZIP Builder
// ---------------------------------------------------------------------------

struct OoxmlHtmlEmitCtx {
    next_rel_id: u32,
    next_doc_pr_id: u32,
    doc_rels: Vec<(String, &'static str, String, bool)>,
    media_parts: Vec<(String, Arc<[u8]>)>,
    media_exts: BTreeMap<String, &'static str>,
    media_rel_by_digest: BTreeMap<[u8; 32], (Arc<[u8]>, String)>,
}

impl OoxmlHtmlEmitCtx {
    fn new(first_rel_id: u32) -> Self {
        Self {
            next_rel_id: first_rel_id,
            next_doc_pr_id: 1,
            doc_rels: Vec::new(),
            media_parts: Vec::new(),
            media_exts: BTreeMap::new(),
            media_rel_by_digest: BTreeMap::new(),
        }
    }

    fn alloc_rel(&mut self, rel_type: &'static str, target: String, external: bool) -> String {
        let id = format!("rId{}", self.next_rel_id);
        self.next_rel_id = self.next_rel_id.saturating_add(1);
        self.doc_rels.push((id.clone(), rel_type, target, external));
        id
    }

    fn alloc_image(
        &mut self,
        ext: &str,
        mime: &'static str,
        digest: [u8; 32],
        bytes: Arc<[u8]>,
    ) -> String {
        if let Some((existing_bytes, existing_rid)) = self.media_rel_by_digest.get(&digest)
            && (Arc::ptr_eq(existing_bytes, &bytes) || existing_bytes.as_ref() == bytes.as_ref())
        {
            return existing_rid.clone();
        }
        let idx = self.media_parts.len() + 1;
        let filename = format!("img_{idx:04}.{ext}");
        let part_path = format!("word/media/{filename}");
        let target = format!("media/{filename}");
        self.media_exts.insert(ext.to_owned(), mime);
        self.media_parts.push((part_path, Arc::clone(&bytes)));
        let rid = self.alloc_rel(REL_TYPE_IMAGE, target, false);
        self.media_rel_by_digest
            .entry(digest)
            .or_insert_with(|| (bytes, rid.clone()));
        rid
    }
}

// ---------------------------------------------------------------------------
// Canonical OOXML -> Self-Contained HTML5 / EPUB XHTML Export
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(crate) struct HtmlHeadingEntry {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone)]
pub(crate) struct HtmlExportImage {
    pub filename: String,
    pub mime: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct HtmlExportChapter {
    pub title: String,
    pub headings: Vec<HtmlHeadingEntry>,
    pub body_xhtml: String,
    pub footnotes_xhtml: String,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct HtmlExportBundle {
    pub title: Option<String>,
    pub author: Option<String>,
    pub lang: Option<String>,
    pub chapters: Vec<HtmlExportChapter>,
    pub images: Vec<HtmlExportImage>,
}

struct OpenHtmlList {
    num_id: String,
    ordered: bool,
    li_open: bool,
}

struct HtmlExportCtx<'a> {
    pkg: &'a OoxmlPackage,
    split_chapters: bool,
    styles: BTreeMap<String, StyleDefinition>,
    default_para_id: Option<String>,
    theme: ThemeCatalog,
    list_ordered: BTreeMap<String, bool>,
    list_sequence: Vec<(String, u8)>,
    list_cursor: usize,
    footnotes_part_id: Option<&'a PartId>,
    footnotes: BTreeMap<String, &'a OoxmlElement>,
    cancel: &'a CancellationToken,
    warnings: &'a mut WarningCollector,
    chapters: Vec<HtmlExportChapter>,
    current_body: String,
    current_title: Option<String>,
    current_headings: Vec<HtmlHeadingEntry>,
    current_footnotes: Vec<(usize, String)>,
    list_stack: Vec<OpenHtmlList>,
    images: Vec<HtmlExportImage>,
    image_paths: BTreeMap<PartId, (String, &'static str, Vec<u8>)>,
    next_heading_seq: usize,
    next_footnote_seq: usize,
    in_table_cell: bool,
}

impl<'a> HtmlExportCtx<'a> {
    fn new(
        pkg: &'a OoxmlPackage,
        split_chapters: bool,
        cancel: &'a CancellationToken,
        warnings: &'a mut WarningCollector,
    ) -> Self {
        let theme = ThemeCatalog::from_package(pkg);
        let mut styles = BTreeMap::new();
        let mut default_para_id = None;
        for def in list_styles(pkg) {
            if def.is_default && def.kind == StyleKind::Paragraph && default_para_id.is_none() {
                default_para_id = Some(def.style_id.clone());
            }
            styles.insert(def.style_id.clone(), def);
        }
        let (footnotes_part_id, footnotes) = index_footnotes(pkg);
        let list_ordered = collect_list_kinds(pkg);
        Self {
            pkg,
            split_chapters,
            styles,
            default_para_id,
            theme,
            list_ordered,
            list_sequence: Vec::new(),
            list_cursor: 0,
            footnotes_part_id,
            footnotes,
            cancel,
            warnings,
            chapters: Vec::new(),
            current_body: String::new(),
            current_title: None,
            current_headings: Vec::new(),
            current_footnotes: Vec::new(),
            list_stack: Vec::new(),
            images: Vec::new(),
            image_paths: BTreeMap::new(),
            next_heading_seq: 1,
            next_footnote_seq: 1,
            in_table_cell: false,
        }
    }

    fn resolve_style_chain(&self, start_id: &str) -> Vec<StyleDefinition> {
        let mut chain = Vec::new();
        let mut seen = BTreeSet::new();
        let mut cur = Some(start_id.to_owned());
        while let Some(id) = cur {
            if chain.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id.clone()) {
                break;
            }
            let Some(def) = self.styles.get(&id) else {
                break;
            };
            cur = def.based_on.clone();
            chain.push(def.clone());
        }
        chain
    }

    fn flush_lists(&mut self, out: &mut String) {
        while let Some(item) = self.list_stack.pop() {
            if item.li_open {
                out.push_str("</li>");
            }
            out.push_str(if item.ordered { "</ol>" } else { "</ul>" });
        }
    }

    fn start_new_chapter_if_needed(&mut self) {
        if !self.split_chapters
            || self.current_body.is_empty()
            || self.chapters.len() + 1 >= MAX_EPUB_CHAPTERS
        {
            return;
        }
        let mut body = std::mem::take(&mut self.current_body);
        self.flush_lists(&mut body);
        let fn_html = render_footnotes_section(&self.current_footnotes, self.split_chapters);
        let title = self
            .current_title
            .take()
            .unwrap_or_else(|| format!("Chapter {}", self.chapters.len() + 1));
        self.chapters.push(HtmlExportChapter {
            title,
            headings: std::mem::take(&mut self.current_headings),
            body_xhtml: body,
            footnotes_xhtml: fn_html,
        });
        self.current_footnotes.clear();
    }

    fn finish_chapters(&mut self) {
        let mut body = std::mem::take(&mut self.current_body);
        self.flush_lists(&mut body);
        let fn_html = render_footnotes_section(&self.current_footnotes, self.split_chapters);
        let title = self
            .current_title
            .take()
            .unwrap_or_else(|| format!("Chapter {}", self.chapters.len() + 1));
        self.chapters.push(HtmlExportChapter {
            title,
            headings: std::mem::take(&mut self.current_headings),
            body_xhtml: body,
            footnotes_xhtml: fn_html,
        });
        self.current_footnotes.clear();
    }
}

#[derive(Clone, Copy)]
enum CellExportAction {
    Emit { colspan: usize, rowspan: usize },
    SkipContinued,
}

#[cfg(test)]
mod tests;
