//! Pure-Rust bounded RTF 1.x (`.rtf`) importer and exporter.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::mem;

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
    StoreError, StyleDefinition, TargetMode, WML_NS, WP_NS, WarningCollector, XSI_NS, XmlNamespace,
    escape_xml, escape_xml_attr, list_styles, part_name_key, resolve_internal_target,
    write_zip_deterministic,
};

use crate::limits::{MAX_RTF_BYTES, MAX_RTF_DESTINATIONS, MAX_RTF_NESTING_DEPTH};
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportArtifact, ExportContext,
    ExportOptions, FormatId, ImportOptions, ImportResult, IoError,
};

const EMU_PER_TWIP: i64 = 635;
const EMU_PER_PX_96DPI: i64 = 9_525;
const MAX_INLINE_WIDTH_EMU: i64 = 5_943_600;
const MAX_INLINE_HEIGHT_EMU: i64 = 8_229_600;
const MAX_RTF_TABLE_COLS: usize = 63;
const MAX_RTF_TABLE_ROWS: usize = 10_000;
const MAX_RTF_LIST_LEVEL: u8 = 8;
const MAX_WALK_DEPTH: usize = 64;
const MAX_FIELD_STACK_DEPTH: usize = 16;

const CP1252_HIGH: [char; 32] = [
    '\u{20AC}', '\u{FFFD}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{FFFD}', '\u{017D}', '\u{FFFD}',
    '\u{FFFD}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{FFFD}', '\u{017E}', '\u{0178}',
];

/// Lossy Rich Text Format (`.rtf`) 1.x codec.
#[derive(Debug, Clone, Copy, Default)]
pub struct RtfCodec;

impl DocumentImporter for RtfCodec {
    fn format(&self) -> FormatId {
        FormatId::Rtf
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_rtf_to_package(bytes, opts)
    }
}

impl DocumentExporter for RtfCodec {
    fn format(&self) -> FormatId {
        FormatId::Rtf
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        export_document_to_rtf(ctx, opts)
    }
}

mod word;

mod push_char_ops;

mod ooxml;
use self::ooxml::{
    classify_destination, compute_pict_emu, compute_row_col_widths, decode_single_byte,
    dest_accepts_hex_chars, heading_level_from_style_name, hex_nibble, inherit_child_dest,
    is_allowed_xml_scalar, is_skipped_dest_name, parse_hyperlink_field_url, push_rtf_warning,
    validate_pict_payload,
};
pub use self::ooxml::{export_document_to_rtf, import_rtf_to_package};

mod rtf_operations;
use self::rtf_operations::build_rtf_from_package;

mod drawing_extent_twips;
use self::drawing_extent_twips::{
    find_blip_embed_rid, find_drawing_extent_twips, find_raw_part_bytes, find_related_part,
    find_wml_child, highlight_name_to_hex, index_footnotes, is_deleted_elem, is_inserted_wrapper,
    normalize_hex_rgb, resolve_color_from_elem, wml_flag_on,
};

// ---------------------------------------------------------------------------
// Shared AST Types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RtfAlign {
    #[default]
    Left,
    Center,
    Right,
    Both,
}

impl RtfAlign {
    fn as_wml(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
            Self::Both => "both",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RtfVertAlign {
    Superscript,
    Subscript,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct RtfRunProps {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    vert_align: Option<RtfVertAlign>,
    font_idx: Option<i32>,
    fs_half_pt: Option<u32>,
    cf_idx: Option<usize>,
    highlight_idx: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RtfListKind {
    Bullet,
    Ordered,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct RtfParaProps {
    align: RtfAlign,
    ind_left: Option<i32>,
    ind_right: Option<i32>,
    ind_first: Option<i32>,
    space_before: Option<u32>,
    space_after: Option<u32>,
    outline_lvl: Option<u8>,
    page_break_before: bool,
    ls_id: Option<i32>,
    ilvl: u8,
    fallback_list_kind: Option<RtfListKind>,
    in_table: bool,
}

#[derive(Debug, Clone)]
enum RtfInline {
    Text {
        text: String,
        props: RtfRunProps,
    },
    Tab {
        props: RtfRunProps,
    },
    Break {
        page: bool,
    },
    Hyperlink {
        url: String,
        inlines: Vec<RtfInline>,
    },
    FootnoteRef {
        id: i32,
    },
    Image {
        ext: &'static str,
        mime: &'static str,
        bytes: Vec<u8>,
        cx_emu: i64,
        cy_emu: i64,
    },
}

#[derive(Debug, Clone, Default)]
struct RtfPara {
    props: RtfParaProps,
    inlines: Vec<RtfInline>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RtfVMerge {
    Restart,
    Continue,
}

#[derive(Debug, Clone, Default)]
struct RtfTableCell {
    paragraphs: Vec<RtfPara>,
    grid_span: usize,
    vmerge: Option<RtfVMerge>,
}

#[derive(Debug, Clone, Default)]
struct RtfTableRow {
    col_widths_twips: Vec<i32>,
    is_header: bool,
    cells: Vec<RtfTableCell>,
}

#[derive(Debug, Clone)]
enum RtfBlock {
    Paragraph(RtfPara),
    Table(Vec<RtfTableRow>),
}

#[derive(Debug, Clone, Default)]
struct RtfDocAst {
    fonts: BTreeMap<i32, String>,
    colors: Vec<Option<String>>,
    styles: BTreeMap<i32, String>,
    lists: BTreeMap<i32, RtfListKind>,
    list_overrides: BTreeMap<i32, i32>,
    blocks: Vec<RtfBlock>,
    footnotes: BTreeMap<i32, Vec<RtfPara>>,
    title: Option<String>,
    author: Option<String>,
    paper_w: Option<i32>,
    paper_h: Option<i32>,
    marg_l: Option<i32>,
    marg_r: Option<i32>,
    marg_t: Option<i32>,
    marg_b: Option<i32>,
}

// ---------------------------------------------------------------------------
// RTF Lexer
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
enum RtfToken<'a> {
    GroupStart,
    GroupEnd,
    IgnorableStar,
    ControlWord { name: &'a str, param: Option<i32> },
    ControlSymbol(u8),
    HexByte(u8),
    TextByte(u8),
    BinaryData(&'a [u8]),
}

struct RtfLexer<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> RtfLexer<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn next_token(&mut self) -> Result<Option<RtfToken<'a>>, IoError> {
        while let Some(&b) = self.bytes.get(self.pos) {
            match b {
                b'\r' | b'\n' => self.pos += 1,
                b'{' => {
                    self.pos += 1;
                    return Ok(Some(RtfToken::GroupStart));
                }
                b'}' => {
                    self.pos += 1;
                    return Ok(Some(RtfToken::GroupEnd));
                }
                b'\\' => return self.lex_backslash(),
                _ => {
                    self.pos += 1;
                    return Ok(Some(RtfToken::TextByte(b)));
                }
            }
        }
        Ok(None)
    }

    fn lex_backslash(&mut self) -> Result<Option<RtfToken<'a>>, IoError> {
        self.pos += 1;
        let Some(&next) = self.bytes.get(self.pos) else {
            return Ok(None);
        };
        if next == b'*' {
            self.pos += 1;
            return Ok(Some(RtfToken::IgnorableStar));
        }
        if next == b'\'' {
            return Ok(Some(self.lex_hex_escape()));
        }
        if next == b'\r' || next == b'\n' {
            self.pos += 1;
            return Ok(Some(RtfToken::ControlWord {
                name: "par",
                param: None,
            }));
        }
        if next.is_ascii_alphabetic() {
            return self.lex_control_word();
        }
        self.pos += 1;
        Ok(Some(RtfToken::ControlSymbol(next)))
    }

    fn lex_hex_escape(&mut self) -> RtfToken<'a> {
        if let (Some(h), Some(l)) = (
            self.bytes.get(self.pos + 1).copied().and_then(hex_nibble),
            self.bytes.get(self.pos + 2).copied().and_then(hex_nibble),
        ) {
            self.pos += 3;
            RtfToken::HexByte((h << 4) | l)
        } else {
            self.pos += 1;
            RtfToken::TextByte(b'?')
        }
    }

    fn lex_control_word(&mut self) -> Result<Option<RtfToken<'a>>, IoError> {
        let name_start = self.pos;
        while self
            .bytes
            .get(self.pos)
            .is_some_and(u8::is_ascii_alphabetic)
        {
            self.pos += 1;
        }
        let name = std::str::from_utf8(&self.bytes[name_start..self.pos])
            .map_err(|_| IoError::Rtf("non-ASCII control word".to_owned()))?;

        let param = self.parse_optional_param();
        if self.bytes.get(self.pos) == Some(&b' ') {
            self.pos += 1;
        }

        if name == "bin"
            && let Some(raw_len) = param
        {
            let count = usize::try_from(raw_len.max(0)).unwrap_or(0);
            let avail = self.bytes.len().saturating_sub(self.pos);
            let take = count.min(avail);
            let slice = &self.bytes[self.pos..self.pos + take];
            self.pos += take;
            return Ok(Some(RtfToken::BinaryData(slice)));
        }

        Ok(Some(RtfToken::ControlWord { name, param }))
    }

    fn parse_optional_param(&mut self) -> Option<i32> {
        let p_start = self.pos;
        let has_minus = self.bytes.get(self.pos) == Some(&b'-');
        if has_minus {
            self.pos += 1;
        }
        let digit_start = self.pos;
        while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
            self.pos += 1;
        }
        if self.pos == digit_start {
            self.pos = p_start;
            return None;
        }
        let raw = std::str::from_utf8(&self.bytes[p_start..self.pos]).ok()?;
        Some(
            raw.parse::<i32>()
                .unwrap_or(if has_minus { i32::MIN } else { i32::MAX }),
        )
    }
}

// ---------------------------------------------------------------------------
// RTF Parser
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum CodePage {
    #[default]
    Cp1252,
    Cp949,
    Utf8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InfoFieldKind {
    Title,
    Author,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DestKind {
    Body,
    Skip,
    FontTbl,
    FontEntry(Option<i32>),
    ColorTbl,
    StyleSheet,
    StyleEntry(Option<i32>),
    ListTable,
    ListEntry,
    ListLevel,
    ListOverrideTable,
    ListOverrideEntry,
    Field,
    FieldInst,
    FieldResult,
    Pict,
    Footnote,
    ListText,
    Info,
    InfoField(InfoFieldKind),
}

#[derive(Debug, Clone)]
struct GroupFrame {
    uc: usize,
    run_props: RtfRunProps,
    dest: DestKind,
    at_start: bool,
    ignorable: bool,
    /// `true` when this group opened its destination (rather than inheriting
    /// it from the parent); only such groups finalize the destination on pop.
    owns_dest: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PictBlip {
    Png,
    Jpeg,
    Unsupported,
}

#[derive(Debug, Default)]
struct PictState {
    blip: Option<PictBlip>,
    hex_digits: Vec<u8>,
    bin_bytes: Vec<u8>,
    picw_goal: Option<i32>,
    pich_goal: Option<i32>,
    invalid_hex: bool,
    oversized: bool,
}

#[derive(Debug, Default)]
struct FieldState {
    inst: String,
    result: Vec<RtfInline>,
}

#[derive(Debug, Default)]
struct TableRowBuilder {
    cellx: Vec<i32>,
    merges: Vec<Option<RtfVMerge>>,
    col_merged: Vec<bool>,
    pending_vmerge: Option<RtfVMerge>,
    pending_col_merged: bool,
    is_header: bool,
    cells: Vec<RtfTableCell>,
}

impl TableRowBuilder {
    /// Resets row-definition properties on `\trowd` while preserving cells
    /// already closed in the current row (RTF permits `\trowd` after `\cell`).
    fn reset_row_props(&mut self) {
        self.cellx.clear();
        self.merges.clear();
        self.col_merged.clear();
        self.pending_vmerge = None;
        self.pending_col_merged = false;
        self.is_header = false;
    }
}

struct FootnoteSave {
    prev_para: RtfPara,
    prev_props: RtfParaProps,
    note_id: i32,
    paragraphs: Vec<RtfPara>,
}

struct RtfParser<'a> {
    limits: &'a ResourceLimits,
    cancel: &'a CancellationToken,
    warnings: &'a mut WarningCollector,
    ast: RtfDocAst,
    codepage: CodePage,
    default_font_idx: Option<i32>,
    font_codepages: BTreeMap<i32, CodePage>,
    stack: Vec<GroupFrame>,
    destinations_seen: usize,
    ast_nodes_seen: usize,
    total_chars: usize,
    skip_chars: usize,
    pending_high_surrogate: Option<u16>,
    pending_encoded_bytes: Vec<u8>,
    para_props: RtfParaProps,
    current_para: RtfPara,
    current_cell_paras: Vec<RtfPara>,
    row_builder: TableRowBuilder,
    pending_table_rows: Vec<RtfTableRow>,
    field_stack: Vec<FieldState>,
    pict_state: Option<PictState>,
    pict_depth: Option<usize>,
    footnote_save: Option<FootnoteSave>,
    next_footnote_id: i32,
    pending_text_buf: String,
    color_r: Option<u8>,
    color_g: Option<u8>,
    color_b: Option<u8>,
    color_has_component: bool,
    font_entry_buf: String,
    style_entry_buf: String,
    list_text_buf: String,
    active_list_id: Option<i32>,
    active_list_kind: Option<RtfListKind>,
    active_override_list_id: Option<i32>,
    active_override_ls: Option<i32>,
    info_buf: String,
    info_kind: Option<InfoFieldKind>,
}

// ---------------------------------------------------------------------------
// AST -> Canonical OOXML ZIP Builder
// ---------------------------------------------------------------------------

struct OoxmlEmitCtx<'a> {
    ast: &'a RtfDocAst,
    next_rel_id: u32,
    next_doc_pr_id: u32,
    next_media_id: u32,
    doc_rels: Vec<(String, &'static str, String, bool)>,
    media_parts: Vec<(String, Vec<u8>)>,
    media_exts: BTreeMap<String, &'static str>,
}

impl<'a> OoxmlEmitCtx<'a> {
    fn new(ast: &'a RtfDocAst, first_rel_id: u32) -> Self {
        Self {
            ast,
            next_rel_id: first_rel_id,
            next_doc_pr_id: 1,
            next_media_id: 1,
            doc_rels: Vec::new(),
            media_parts: Vec::new(),
            media_exts: BTreeMap::new(),
        }
    }

    fn alloc_rel(&mut self, rel_type: &'static str, target: String, external: bool) -> String {
        let id = format!("rId{}", self.next_rel_id);
        self.next_rel_id = self.next_rel_id.saturating_add(1);
        self.doc_rels.push((id.clone(), rel_type, target, external));
        id
    }

    fn alloc_image(&mut self, ext: &'static str, mime: &'static str, bytes: Vec<u8>) -> String {
        let num = self.next_media_id;
        self.next_media_id = self.next_media_id.saturating_add(1);
        let rel_target = format!("media/image{num}.{ext}");
        let part_path = format!("word/{rel_target}");
        self.media_parts.push((part_path, bytes));
        self.media_exts.insert(ext.to_owned(), mime);
        self.alloc_rel(REL_TYPE_IMAGE, rel_target, false)
    }
}

// ---------------------------------------------------------------------------
// OOXML -> RTF 1.x Exporter
// ---------------------------------------------------------------------------

struct RtfExportCatalog<'a> {
    pkg: &'a OoxmlPackage,
    styles: BTreeMap<String, StyleDefinition>,
    default_para_id: Option<String>,
    default_font: String,
    theme: ThemeCatalog,
    fonts: Vec<String>,
    font_ids: BTreeMap<String, usize>,
    colors: Vec<String>,
    color_ids: BTreeMap<String, usize>,
    list_kinds: BTreeMap<String, RtfListKind>,
    list_ls_map: BTreeMap<String, usize>,
    footnotes_part_id: Option<&'a PartId>,
    footnotes: BTreeMap<String, &'a OoxmlElement>,
    cancel: &'a CancellationToken,
    warnings: &'a mut WarningCollector,
}

impl<'a> RtfExportCatalog<'a> {
    fn new(
        pkg: &'a OoxmlPackage,
        cancel: &'a CancellationToken,
        warnings: &'a mut WarningCollector,
    ) -> Self {
        let theme = ThemeCatalog::from_package(pkg);
        let mut styles = BTreeMap::new();
        let mut default_para_id = None;
        for def in list_styles(pkg) {
            if def.is_default
                && def.kind == rocx_store::StyleKind::Paragraph
                && default_para_id.is_none()
            {
                default_para_id = Some(def.style_id.clone());
            }
            styles.insert(def.style_id.clone(), def);
        }
        let default_font = "Calibri".to_owned();
        let (footnotes_part_id, footnotes) = index_footnotes(pkg);
        let mut catalog = Self {
            pkg,
            styles,
            default_para_id,
            default_font: default_font.clone(),
            theme,
            fonts: Vec::new(),
            font_ids: BTreeMap::new(),
            colors: Vec::new(),
            color_ids: BTreeMap::new(),
            list_kinds: BTreeMap::new(),
            list_ls_map: BTreeMap::new(),
            footnotes_part_id,
            footnotes,
            cancel,
            warnings,
        };
        catalog.register_font(&default_font);
        catalog.collect_numbering();
        catalog.scan_body_fonts_and_colors();
        catalog
    }

    fn register_font(&mut self, name: &str) -> usize {
        let trimmed = name.trim();
        let key = if trimmed.is_empty() {
            self.default_font.clone()
        } else {
            trimmed.to_owned()
        };
        if let Some(&id) = self.font_ids.get(&key) {
            return id;
        }
        let id = self.fonts.len();
        self.fonts.push(key.clone());
        self.font_ids.insert(key, id);
        id
    }

    fn register_color(&mut self, hex_rgb: &str) -> Option<usize> {
        let norm = normalize_hex_rgb(hex_rgb)?;
        if let Some(&id) = self.color_ids.get(&norm) {
            return Some(id);
        }
        let id = self.colors.len() + 1;
        self.colors.push(norm.clone());
        self.color_ids.insert(norm, id);
        Some(id)
    }

    fn collect_numbering(&mut self) {
        let Some(part) = find_related_part(self.pkg, REL_TYPE_NUMBERING, "word/numbering.xml")
        else {
            return;
        };
        let mut abs_kinds: BTreeMap<String, RtfListKind> = BTreeMap::new();
        for child in &part.root.children {
            let Some(el) = child.as_element() else {
                continue;
            };
            if el.is_wml("abstractNum")
                && let Some(abs_id) = el.wml_attr("abstractNumId")
            {
                let is_bullet = el
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("lvl"))
                    .and_then(|lvl| find_wml_child(lvl, "numFmt"))
                    .and_then(|nf| nf.wml_attr("val"))
                    .is_some_and(|v| v.trim() == "bullet");
                abs_kinds.insert(
                    abs_id.to_owned(),
                    if is_bullet {
                        RtfListKind::Bullet
                    } else {
                        RtfListKind::Ordered
                    },
                );
            }
        }
        for child in &part.root.children {
            let Some(el) = child.as_element() else {
                continue;
            };
            if el.is_wml("num")
                && let Some(num_id) = el.wml_attr("numId")
                && let Some(abs_id) =
                    find_wml_child(el, "abstractNumId").and_then(|a| a.wml_attr("val"))
            {
                let kind = abs_kinds
                    .get(abs_id)
                    .copied()
                    .unwrap_or(RtfListKind::Ordered);
                let ls = self.list_ls_map.len() + 1;
                self.list_kinds.insert(num_id.to_owned(), kind);
                self.list_ls_map.insert(num_id.to_owned(), ls);
            }
        }
    }

    fn scan_body_fonts_and_colors(&mut self) {
        self.register_color("0563C1");
        let style_vals: Vec<(Vec<OoxmlProperty>, Vec<OoxmlProperty>)> = self
            .styles
            .values()
            .map(|s| (s.r_pr.clone(), s.p_pr.clone()))
            .collect();
        for (r_pr, _) in style_vals {
            for prop in &r_pr {
                if prop.local_name == "rFonts"
                    && let Some(f) = prop.attributes.get("ascii")
                {
                    self.register_font(f);
                } else if prop.local_name == "color"
                    && let Some(v) = prop.attributes.get("val")
                {
                    self.register_color(v);
                }
            }
        }
        if let Some(body) = find_wml_child(&self.pkg.main_part().root, "body") {
            self.scan_elem_fonts_colors(body, 0);
        }
        let note_elems: Vec<&OoxmlElement> = self.footnotes.values().copied().collect();
        for fn_el in note_elems {
            self.scan_elem_fonts_colors(fn_el, 0);
        }
    }

    fn scan_elem_fonts_colors(&mut self, elem: &OoxmlElement, depth: usize) {
        if depth > MAX_WALK_DEPTH {
            return;
        }
        if elem.is_wml("rFonts") {
            for attr in ["ascii", "hAnsi", "cs"] {
                if let Some(f) = elem.wml_attr(attr) {
                    self.register_font(f);
                }
            }
        } else if elem.is_wml("color") {
            if let Some(hex) = resolve_color_from_elem(elem, "val", &self.theme) {
                self.register_color(&hex);
            }
        } else if elem.is_wml("shd") {
            if let Some(hex) = resolve_color_from_elem(elem, "fill", &self.theme) {
                self.register_color(&hex);
            }
        } else if elem.is_wml("highlight")
            && let Some(name) = elem.wml_attr("val")
            && let Some(hex) = highlight_name_to_hex(name)
        {
            self.register_color(hex);
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                self.scan_elem_fonts_colors(ce, depth + 1);
            }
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
}

#[cfg(test)]
mod tests;
