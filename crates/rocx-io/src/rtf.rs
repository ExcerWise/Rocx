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

/// Decodes RTF 1.x `bytes` into a validated canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], [`IoError::Rtf`], or
/// [`IoError::Store`].
pub fn import_rtf_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    check_rtf_size_limit(bytes.len(), &opts.limits)?;

    let trimmed = bytes.trim_ascii_start();
    if !trimmed.starts_with(b"{\\rtf") {
        return Err(IoError::Rtf(
            "missing {\\rtf signature at start of RTF document".to_owned(),
        ));
    }

    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let ast = parse_rtf_document(trimmed, &opts.limits, &opts.cancel, &mut warnings)?;
    opts.cancel.check()?;

    let zip_bytes = build_ooxml_zip_from_ast(&ast, &mut warnings)?;
    opts.cancel.check()?;

    let (package, pkg_warnings) = match OoxmlPackage::from_bytes(&zip_bytes, &opts.limits) {
        Ok(ok) => ok,
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(msg))) => {
            return Err(IoError::LimitExceeded(msg));
        }
        Err(err) => return Err(IoError::Store(err)),
    };
    for w in pkg_warnings {
        warnings.push(w);
    }

    Ok(ImportResult {
        package,
        format: FormatId::Rtf,
        warnings: warnings.into_warnings(),
        lossy_source: true,
    })
}

/// Exports the canonical package in `ctx` into valid RTF 1.x bytes.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], or [`IoError::Rtf`].
pub fn export_document_to_rtf(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    opts.cancel.check()?;
    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let rtf_text = build_rtf_from_package(ctx.package, &opts.cancel, &mut warnings)?;
    let bytes = rtf_text.into_bytes();
    check_rtf_size_limit(bytes.len(), &opts.limits)?;

    Ok(ExportArtifact {
        bytes,
        format: FormatId::Rtf,
        warnings: warnings.into_warnings(),
        diagnostics: rocx_contracts::FidelityDiagnostics::new(),
        sidecar_media: Vec::new(),
    })
}

fn check_rtf_size_limit(len: usize, limits: &ResourceLimits) -> Result<(), IoError> {
    let cap = MAX_RTF_BYTES
        .min(limits.max_part_bytes)
        .min(limits.max_package_bytes);
    if len > cap {
        return Err(IoError::LimitExceeded(format!(
            "RTF size {len} bytes exceeds limit {cap}"
        )));
    }
    Ok(())
}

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

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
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

impl<'a> RtfParser<'a> {
    fn new(
        limits: &'a ResourceLimits,
        cancel: &'a CancellationToken,
        warnings: &'a mut WarningCollector,
    ) -> Self {
        Self {
            limits,
            cancel,
            warnings,
            ast: RtfDocAst::default(),
            codepage: CodePage::Cp1252,
            default_font_idx: None,
            font_codepages: BTreeMap::new(),
            stack: Vec::new(),
            destinations_seen: 0,
            ast_nodes_seen: 0,
            total_chars: 0,
            skip_chars: 0,
            pending_high_surrogate: None,
            pending_encoded_bytes: Vec::new(),
            para_props: RtfParaProps::default(),
            current_para: RtfPara::default(),
            current_cell_paras: Vec::new(),
            row_builder: TableRowBuilder::default(),
            pending_table_rows: Vec::new(),
            field_stack: Vec::new(),
            pict_state: None,
            pict_depth: None,
            footnote_save: None,
            next_footnote_id: 1,
            pending_text_buf: String::new(),
            color_r: None,
            color_g: None,
            color_b: None,
            color_has_component: false,
            font_entry_buf: String::new(),
            style_entry_buf: String::new(),
            list_text_buf: String::new(),
            active_list_id: None,
            active_list_kind: None,
            active_override_list_id: None,
            active_override_ls: None,
            info_buf: String::new(),
            info_kind: None,
        }
    }

    fn parse(&mut self, bytes: &[u8]) -> Result<(), IoError> {
        let mut lexer = RtfLexer::new(bytes);
        while let Some(tok) = lexer.next_token()? {
            self.cancel.check()?;
            self.handle_token(tok)?;
        }
        self.flush_encoded_and_surrogate()?;
        self.flush_text_buf()?;
        if let Some(save) = self.footnote_save.take() {
            self.finish_footnote(save)?;
        }
        if !self.current_para.inlines.is_empty() {
            self.emit_body_or_cell_paragraph()?;
        }
        self.flush_pending_table();
        if self.ast.blocks.is_empty() {
            self.ast
                .blocks
                .push(RtfBlock::Paragraph(RtfPara::default()));
        }
        Ok(())
    }

    fn handle_token(&mut self, tok: RtfToken<'_>) -> Result<(), IoError> {
        match tok {
            RtfToken::GroupStart => self.push_group(),
            RtfToken::GroupEnd => self.pop_group(),
            RtfToken::IgnorableStar => self.mark_ignorable_star(),
            RtfToken::ControlWord { name, param } => self.handle_control_word(name, param),
            RtfToken::ControlSymbol(sym) => self.handle_control_symbol(sym),
            RtfToken::HexByte(byte) => self.handle_hex_byte(byte),
            RtfToken::TextByte(byte) => self.handle_text_byte(byte),
            RtfToken::BinaryData(data) => self.handle_binary_data(data),
        }
    }

    fn push_group(&mut self) -> Result<(), IoError> {
        self.flush_encoded_and_surrogate()?;
        self.flush_text_buf()?;
        if self.stack.len() > MAX_RTF_NESTING_DEPTH {
            return Err(IoError::LimitExceeded(format!(
                "RTF group nesting exceeds MAX_RTF_NESTING_DEPTH ({MAX_RTF_NESTING_DEPTH})"
            )));
        }
        let next_frame = match self.stack.last() {
            Some(parent) => GroupFrame {
                uc: parent.uc,
                run_props: parent.run_props.clone(),
                dest: inherit_child_dest(parent.dest),
                at_start: true,
                ignorable: false,
                owns_dest: false,
            },
            None => GroupFrame {
                uc: 1,
                run_props: RtfRunProps::default(),
                dest: DestKind::Body,
                at_start: true,
                ignorable: false,
                owns_dest: false,
            },
        };
        self.stack.push(next_frame);
        Ok(())
    }

    fn pop_group(&mut self) -> Result<(), IoError> {
        self.flush_encoded_and_surrogate()?;
        self.flush_text_buf()?;
        self.skip_chars = 0;

        let depth = self.stack.len();
        let Some(frame) = self.stack.pop() else {
            return Ok(());
        };

        if self.pict_depth == Some(depth) {
            self.finish_pict()?;
        }
        if !frame.owns_dest {
            return Ok(());
        }
        self.finalize_popped_dest(frame.dest)
    }

    fn finalize_popped_dest(&mut self, dest: DestKind) -> Result<(), IoError> {
        match dest {
            DestKind::FontEntry(Some(id)) => {
                let name = self.font_entry_buf.trim().trim_end_matches(';').trim();
                if !name.is_empty() {
                    self.ast.fonts.insert(id, name.to_owned());
                }
                self.font_entry_buf.clear();
            }
            DestKind::StyleEntry(Some(id)) => {
                let name = self.style_entry_buf.trim().trim_end_matches(';').trim();
                if !name.is_empty() {
                    self.ast.styles.insert(id, name.to_owned());
                }
                self.style_entry_buf.clear();
            }
            DestKind::ListEntry => {
                if let Some(id) = self.active_list_id.take() {
                    let kind = self.active_list_kind.take().unwrap_or(RtfListKind::Bullet);
                    self.ast.lists.entry(id).or_insert(kind);
                }
            }
            DestKind::ListOverrideEntry => {
                if let (Some(ls), Some(lid)) = (
                    self.active_override_ls.take(),
                    self.active_override_list_id.take(),
                ) {
                    self.ast.list_overrides.insert(ls, lid);
                }
            }
            DestKind::Field => {
                if let Some(field) = self.field_stack.pop() {
                    self.finish_field(field)?;
                }
            }
            DestKind::ListText => {
                let marker = self.list_text_buf.trim();
                if !marker.is_empty() && self.para_props.fallback_list_kind.is_none() {
                    let kind = if marker.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                        RtfListKind::Ordered
                    } else {
                        RtfListKind::Bullet
                    };
                    self.para_props.fallback_list_kind = Some(kind);
                }
                self.list_text_buf.clear();
            }
            DestKind::InfoField(kind) => {
                let val = self.info_buf.trim().to_owned();
                if !val.is_empty() {
                    match kind {
                        InfoFieldKind::Title => self.ast.title = Some(val),
                        InfoFieldKind::Author => self.ast.author = Some(val),
                    }
                }
                self.info_buf.clear();
                self.info_kind = None;
            }
            DestKind::Footnote => {
                if let Some(save) = self.footnote_save.take() {
                    self.finish_footnote(save)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn mark_ignorable_star(&mut self) -> Result<(), IoError> {
        self.record_destination()?;
        if let Some(top) = self.stack.last_mut()
            && top.at_start
        {
            top.ignorable = true;
        }
        Ok(())
    }

    fn record_destination(&mut self) -> Result<(), IoError> {
        self.destinations_seen = self.destinations_seen.saturating_add(1);
        if self.destinations_seen > MAX_RTF_DESTINATIONS {
            return Err(IoError::LimitExceeded(format!(
                "RTF destination count exceeds MAX_RTF_DESTINATIONS ({MAX_RTF_DESTINATIONS})"
            )));
        }
        Ok(())
    }

    fn record_ast_nodes(&mut self, count: usize) -> Result<(), IoError> {
        self.ast_nodes_seen = self.ast_nodes_seen.saturating_add(count);
        if self.ast_nodes_seen > self.limits.max_xml_nodes {
            return Err(IoError::LimitExceeded(format!(
                "RTF node count {} exceeds max_xml_nodes {}",
                self.ast_nodes_seen, self.limits.max_xml_nodes
            )));
        }
        Ok(())
    }

    fn current_dest(&self) -> DestKind {
        self.stack.last().map_or(DestKind::Body, |f| f.dest)
    }

    fn consume_group_start_token(&mut self) -> DestKind {
        if let Some(top) = self.stack.last_mut() {
            if top.at_start && top.ignorable {
                top.dest = DestKind::Skip;
            }
            top.at_start = false;
        }
        self.current_dest()
    }

    fn handle_control_word(&mut self, name: &str, param: Option<i32>) -> Result<(), IoError> {
        let was_at_start = self.stack.last().is_some_and(|f| f.at_start);
        if was_at_start && self.try_switch_destination(name, param)? {
            return Ok(());
        }
        let dest = self.consume_group_start_token();
        match dest {
            DestKind::Skip => Ok(()),
            DestKind::Pict => {
                self.handle_pict_control_word(name, param);
                Ok(())
            }
            DestKind::FontTbl | DestKind::FontEntry(_) => {
                if name == "u" {
                    return self.handle_unicode_escape(param);
                }
                self.handle_fonttbl_word(name, param);
                Ok(())
            }
            DestKind::ColorTbl => {
                self.handle_colortbl_word(name, param);
                Ok(())
            }
            DestKind::StyleSheet | DestKind::StyleEntry(_) => {
                if name == "u" {
                    return self.handle_unicode_escape(param);
                }
                self.handle_stylesheet_word(name, param);
                Ok(())
            }
            DestKind::ListTable | DestKind::ListEntry | DestKind::ListLevel => {
                self.handle_listtable_word(name, param);
                Ok(())
            }
            DestKind::ListOverrideTable | DestKind::ListOverrideEntry => {
                self.handle_listoverride_word(name, param);
                Ok(())
            }
            DestKind::Body | DestKind::FieldResult | DestKind::Footnote => {
                self.handle_body_control_word(name, param)
            }
            DestKind::FieldInst | DestKind::ListText | DestKind::Info | DestKind::InfoField(_) => {
                if name == "u" {
                    self.handle_unicode_escape(param)?;
                } else if name == "uc"
                    && let Some(top) = self.stack.last_mut()
                {
                    top.uc = usize::try_from(param.unwrap_or(1).clamp(0, 255)).unwrap_or(1);
                }
                Ok(())
            }
            DestKind::Field => Ok(()),
        }
    }

    fn try_switch_destination(&mut self, name: &str, param: Option<i32>) -> Result<bool, IoError> {
        let parent_dest = self
            .stack
            .len()
            .checked_sub(2)
            .and_then(|i| self.stack.get(i))
            .map_or(DestKind::Body, |f| f.dest);
        let depth = self.stack.len();
        let Some(top) = self.stack.last_mut() else {
            return Ok(false);
        };
        let ignorable = top.ignorable;
        top.at_start = false;

        if parent_dest == DestKind::Skip {
            top.dest = DestKind::Skip;
            return Ok(false);
        }
        if parent_dest == DestKind::Pict {
            if ignorable || is_skipped_dest_name(name) {
                top.dest = DestKind::Skip;
            }
            return Ok(false);
        }

        if let Some(new_dest) = classify_destination(name, parent_dest, ignorable, param) {
            self.record_destination()?;
            return self.activate_destination(new_dest, depth, name, param);
        }
        if ignorable {
            top.dest = DestKind::Skip;
            return Ok(true);
        }
        Ok(false)
    }

    fn activate_destination(
        &mut self,
        new_dest: DestKind,
        depth: usize,
        _name: &str,
        _param: Option<i32>,
    ) -> Result<bool, IoError> {
        if let Some(top) = self.stack.last_mut() {
            top.dest = new_dest;
            top.owns_dest = true;
        }
        match new_dest {
            DestKind::Field => {
                if self.field_stack.len() < MAX_FIELD_STACK_DEPTH {
                    self.field_stack.push(FieldState::default());
                } else if let Some(top) = self.stack.last_mut() {
                    top.dest = DestKind::Skip;
                }
                Ok(true)
            }
            DestKind::Pict => {
                self.pict_state = Some(PictState::default());
                self.pict_depth = Some(depth);
                Ok(true)
            }
            DestKind::Footnote => {
                if self.footnote_save.is_some() {
                    if let Some(top) = self.stack.last_mut() {
                        top.dest = DestKind::Skip;
                    }
                    return Ok(true);
                }
                let id = self.next_footnote_id;
                self.next_footnote_id = self.next_footnote_id.saturating_add(1);
                let prev_para = mem::take(&mut self.current_para);
                let prev_props = mem::take(&mut self.para_props);
                self.footnote_save = Some(FootnoteSave {
                    prev_para,
                    prev_props,
                    note_id: id,
                    paragraphs: Vec::new(),
                });
                Ok(true)
            }
            DestKind::FontEntry(_) => {
                self.font_entry_buf.clear();
                Ok(false)
            }
            DestKind::StyleEntry(_) => {
                self.style_entry_buf.clear();
                Ok(false)
            }
            DestKind::InfoField(k) => {
                self.info_buf.clear();
                self.info_kind = Some(k);
                Ok(true)
            }
            DestKind::ListText => {
                self.list_text_buf.clear();
                Ok(true)
            }
            DestKind::ListEntry => {
                self.active_list_id = None;
                self.active_list_kind = None;
                Ok(true)
            }
            DestKind::ListOverrideEntry => {
                self.active_override_list_id = None;
                self.active_override_ls = None;
                Ok(true)
            }
            DestKind::FontTbl
            | DestKind::ColorTbl
            | DestKind::StyleSheet
            | DestKind::ListTable
            | DestKind::ListLevel
            | DestKind::ListOverrideTable
            | DestKind::FieldInst
            | DestKind::FieldResult
            | DestKind::Info
            | DestKind::Skip
            | DestKind::Body => Ok(true),
        }
    }

    fn handle_fonttbl_word(&mut self, name: &str, param: Option<i32>) {
        if name == "f"
            && let Some(id) = param
            && let Some(top) = self.stack.last_mut()
            && matches!(top.dest, DestKind::FontEntry(None) | DestKind::FontTbl)
        {
            top.dest = DestKind::FontEntry(Some(id));
        } else if name == "fcharset"
            && param == Some(129)
            && let DestKind::FontEntry(Some(id)) = self.current_dest()
        {
            self.font_codepages.insert(id, CodePage::Cp949);
        }
    }

    fn handle_colortbl_word(&mut self, name: &str, param: Option<i32>) {
        let v = u8::try_from(param.unwrap_or(0).clamp(0, 255)).unwrap_or(0);
        match name {
            "red" => {
                self.color_r = Some(v);
                self.color_has_component = true;
            }
            "green" => {
                self.color_g = Some(v);
                self.color_has_component = true;
            }
            "blue" => {
                self.color_b = Some(v);
                self.color_has_component = true;
            }
            _ => {}
        }
    }

    fn handle_stylesheet_word(&mut self, name: &str, param: Option<i32>) {
        if name == "s"
            && let Some(id) = param
            && let Some(top) = self.stack.last_mut()
            && matches!(top.dest, DestKind::StyleEntry(None) | DestKind::StyleSheet)
        {
            top.dest = DestKind::StyleEntry(Some(id));
        }
    }

    fn handle_listtable_word(&mut self, name: &str, param: Option<i32>) {
        match name {
            "listid" => self.active_list_id = param,
            "levelnfc" | "levelnfcn" if self.active_list_kind.is_none() => {
                self.active_list_kind = Some(if param == Some(23) {
                    RtfListKind::Bullet
                } else {
                    RtfListKind::Ordered
                });
            }
            _ => {}
        }
    }

    fn handle_listoverride_word(&mut self, name: &str, param: Option<i32>) {
        match name {
            "listid" => self.active_override_list_id = param,
            "ls" => self.active_override_ls = param,
            _ => {}
        }
    }

    fn handle_pict_control_word(&mut self, name: &str, param: Option<i32>) {
        let Some(pict) = self.pict_state.as_mut() else {
            return;
        };
        match name {
            "pngblip" => pict.blip = Some(PictBlip::Png),
            "jpegblip" => pict.blip = Some(PictBlip::Jpeg),
            "emfblip" | "wmetafile" | "macpict" | "pmmetafile" | "dibitmap" => {
                pict.blip = Some(PictBlip::Unsupported);
            }
            "picwgoal" => pict.picw_goal = param,
            "pichgoal" => pict.pich_goal = param,
            _ => {}
        }
    }

    fn handle_body_control_word(&mut self, name: &str, param: Option<i32>) -> Result<(), IoError> {
        if name == "u" {
            return self.handle_unicode_escape(param);
        }
        self.flush_encoded_and_surrogate()?;
        self.flush_text_buf()?;
        if self.apply_encoding_or_char_word(name, param)? {
            return Ok(());
        }
        if self.apply_para_or_run_word(name, param) {
            return Ok(());
        }
        self.apply_table_or_break_word(name, param)
    }

    fn apply_encoding_or_char_word(
        &mut self,
        name: &str,
        param: Option<i32>,
    ) -> Result<bool, IoError> {
        match name {
            "ansi" => self.codepage = CodePage::Cp1252,
            "ansicpg" => {
                self.codepage = match param {
                    Some(65001) => CodePage::Utf8,
                    Some(949) => CodePage::Cp949,
                    _ => CodePage::Cp1252,
                };
            }
            "deff" => self.default_font_idx = param,
            "uc" => {
                if let Some(top) = self.stack.last_mut() {
                    top.uc = usize::try_from(param.unwrap_or(1).clamp(0, 255)).unwrap_or(1);
                }
            }
            "tab" => self.push_tab()?,
            "line" => self.push_inline(RtfInline::Break { page: false })?,
            "page" => self.push_inline(RtfInline::Break { page: true })?,
            "emdash" => self.push_char('\u{2014}')?,
            "endash" => self.push_char('\u{2013}')?,
            "lquote" => self.push_char('\u{2018}')?,
            "rquote" => self.push_char('\u{2019}')?,
            "ldblquote" => self.push_char('\u{201C}')?,
            "rdblquote" => self.push_char('\u{201D}')?,
            "bullet" => self.push_char('\u{2022}')?,
            "chftn" => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn apply_para_or_run_word(&mut self, name: &str, param: Option<i32>) -> bool {
        if self.apply_run_word(name, param) {
            return true;
        }
        match name {
            "pard" => {
                self.para_props = RtfParaProps::default();
            }
            "ql" => self.para_props.align = RtfAlign::Left,
            "qc" => self.para_props.align = RtfAlign::Center,
            "qr" => self.para_props.align = RtfAlign::Right,
            "qj" => self.para_props.align = RtfAlign::Both,
            "li" => self.para_props.ind_left = param,
            "ri" => self.para_props.ind_right = param,
            "fi" => self.para_props.ind_first = param,
            "sb" => self.para_props.space_before = param.and_then(|v| u32::try_from(v).ok()),
            "sa" => self.para_props.space_after = param.and_then(|v| u32::try_from(v).ok()),
            "outlinelevel" => {
                self.para_props.outline_lvl =
                    param.and_then(|v| u8::try_from(v).ok()).filter(|&l| l < 9);
            }
            "s" => {
                if let Some(id) = param
                    && let Some(sname) = self.ast.styles.get(&id)
                    && let Some(lvl) = heading_level_from_style_name(sname)
                {
                    self.para_props.outline_lvl = Some(lvl - 1);
                }
            }
            "pagebb" => self.para_props.page_break_before = true,
            "ls" => self.para_props.ls_id = param.filter(|&v| v > 0),
            "ilvl" => {
                self.para_props.ilvl = param
                    .and_then(|v| u8::try_from(v).ok())
                    .unwrap_or(0)
                    .min(MAX_RTF_LIST_LEVEL);
            }
            "intbl" => self.para_props.in_table = true,
            "paperw" => self.ast.paper_w = param,
            "paperh" => self.ast.paper_h = param,
            "margl" => self.ast.marg_l = param,
            "margr" => self.ast.marg_r = param,
            "margt" => self.ast.marg_t = param,
            "margb" => self.ast.marg_b = param,
            _ => return false,
        }
        true
    }

    fn apply_run_word(&mut self, name: &str, param: Option<i32>) -> bool {
        let Some(top) = self.stack.last_mut() else {
            return false;
        };
        let on = param != Some(0);
        match name {
            "plain" => top.run_props = RtfRunProps::default(),
            "b" => top.run_props.bold = on,
            "i" => top.run_props.italic = on,
            "ul" | "uldb" | "ulth" | "ulw" => top.run_props.underline = on,
            "ulnone" => top.run_props.underline = false,
            "strike" | "striked" => top.run_props.strike = on,
            "super" => top.run_props.vert_align = Some(RtfVertAlign::Superscript),
            "sub" => top.run_props.vert_align = Some(RtfVertAlign::Subscript),
            "nosupersub" => top.run_props.vert_align = None,
            "f" => top.run_props.font_idx = param,
            "fs" => {
                top.run_props.fs_half_pt =
                    param.and_then(|v| u32::try_from(v).ok()).filter(|&v| v > 0);
            }
            "cf" => top.run_props.cf_idx = param.and_then(|v| usize::try_from(v).ok()),
            "highlight" | "chcbpat" => {
                top.run_props.highlight_idx = param.and_then(|v| usize::try_from(v).ok());
            }
            _ => return false,
        }
        true
    }

    fn apply_table_or_break_word(&mut self, name: &str, param: Option<i32>) -> Result<(), IoError> {
        match name {
            "par" => self.emit_body_or_cell_paragraph()?,
            "trowd" => {
                self.row_builder.reset_row_props();
            }
            "trhdr" => self.row_builder.is_header = true,
            "cellx" => {
                let vmerge = self.row_builder.pending_vmerge.take();
                let col_merged = mem::take(&mut self.row_builder.pending_col_merged);
                if self.row_builder.cellx.len() < MAX_RTF_TABLE_COLS
                    && let Some(x) = param
                {
                    self.row_builder.cellx.push(x);
                    self.row_builder.merges.push(vmerge);
                    self.row_builder.col_merged.push(col_merged);
                }
            }
            "clmrg" => {
                self.row_builder.pending_col_merged = true;
            }
            "clvmgf" => {
                self.row_builder.pending_vmerge = Some(RtfVMerge::Restart);
            }
            "clvmrg" => {
                self.row_builder.pending_vmerge = Some(RtfVMerge::Continue);
            }
            "cell" => self.finish_table_cell()?,
            "row" => self.finish_table_row()?,
            _ => {}
        }
        Ok(())
    }

    fn handle_control_symbol(&mut self, sym: u8) -> Result<(), IoError> {
        let dest = self.consume_group_start_token();
        if !matches!(
            dest,
            DestKind::Body
                | DestKind::FieldResult
                | DestKind::Footnote
                | DestKind::FieldInst
                | DestKind::InfoField(_)
        ) {
            return Ok(());
        }
        self.flush_encoded_and_surrogate()?;
        let ch = match sym {
            b'\\' => '\\',
            b'{' => '{',
            b'}' => '}',
            b'~' => '\u{00A0}',
            b'_' => '\u{2011}',
            b'-' => '\u{00AD}',
            _ => return Ok(()),
        };
        self.push_char(ch)
    }

    fn handle_unicode_escape(&mut self, param: Option<i32>) -> Result<(), IoError> {
        self.flush_encoded_bytes()?;
        let Some(raw) = param else {
            return Ok(());
        };
        let uc = self.stack.last().map_or(1, |f| f.uc);
        if (-32_768..=65_535).contains(&raw) {
            let unit = (raw & 0xFFFF) as u16;
            self.push_utf16_unit(unit)?;
        } else {
            self.flush_pending_surrogate()?;
            let ch = u32::try_from(raw)
                .ok()
                .and_then(char::from_u32)
                .unwrap_or('\u{FFFD}');
            self.push_char(ch)?;
        }
        self.skip_chars = uc;
        Ok(())
    }

    fn push_utf16_unit(&mut self, unit: u16) -> Result<(), IoError> {
        if (0xD800..=0xDBFF).contains(&unit) {
            self.flush_pending_surrogate()?;
            self.pending_high_surrogate = Some(unit);
            return Ok(());
        }
        if (0xDC00..=0xDFFF).contains(&unit) {
            if let Some(hi) = self.pending_high_surrogate.take() {
                let code =
                    0x10000 + (((u32::from(hi) - 0xD800) << 10) | (u32::from(unit) - 0xDC00));
                let ch = char::from_u32(code).unwrap_or('\u{FFFD}');
                return self.push_char(ch);
            }
            self.warn_unpaired_surrogate();
            return self.push_char('\u{FFFD}');
        }
        self.flush_pending_surrogate()?;
        let ch = char::from_u32(u32::from(unit)).unwrap_or('\u{FFFD}');
        self.push_char(ch)
    }

    fn flush_pending_surrogate(&mut self) -> Result<(), IoError> {
        if self.pending_high_surrogate.take().is_some() {
            self.warn_unpaired_surrogate();
            self.push_char('\u{FFFD}')?;
        }
        Ok(())
    }

    fn warn_unpaired_surrogate(&mut self) {
        push_rtf_warning(
            self.warnings,
            ImportWarningKind::Repair,
            Some("word/document.xml"),
            "replaced unpaired RTF \\u surrogate with U+FFFD",
        );
    }

    fn handle_hex_byte(&mut self, byte: u8) -> Result<(), IoError> {
        let dest = self.consume_group_start_token();
        if !dest_accepts_hex_chars(dest) {
            return Ok(());
        }
        if self.skip_chars > 0 {
            self.skip_chars -= 1;
            return Ok(());
        }
        self.queue_encoded_byte(byte)
    }

    fn queue_encoded_byte(&mut self, byte: u8) -> Result<(), IoError> {
        self.flush_pending_surrogate()?;
        if self.pending_encoded_bytes.len() >= self.limits.max_text_chars.saturating_mul(4) {
            return Err(IoError::LimitExceeded(format!(
                "RTF encoded text buffer exceeds max_text_chars {}",
                self.limits.max_text_chars
            )));
        }
        self.pending_encoded_bytes.push(byte);
        Ok(())
    }

    fn handle_text_byte(&mut self, byte: u8) -> Result<(), IoError> {
        let dest = self.consume_group_start_token();
        if dest == DestKind::Skip {
            return Ok(());
        }
        if dest == DestKind::Pict {
            self.push_pict_hex_byte(byte);
            return Ok(());
        }
        if self.skip_chars > 0 {
            self.skip_chars -= 1;
            return Ok(());
        }
        // Literal and hex-escaped bytes can form a single encoded character.
        // CP949 trail bytes may even be ASCII letters.
        if (byte >= 0x80 || !self.pending_encoded_bytes.is_empty())
            && dest_accepts_hex_chars(dest)
            && self.effective_codepage() != CodePage::Cp1252
        {
            return self.queue_encoded_byte(byte);
        }
        self.flush_encoded_and_surrogate()?;
        let ch = if byte < 0x80 {
            byte as char
        } else {
            decode_single_byte(byte, self.codepage)
        };
        self.push_char(ch)
    }

    fn handle_binary_data(&mut self, data: &[u8]) -> Result<(), IoError> {
        let dest = self.consume_group_start_token();
        if dest == DestKind::Pict
            && let Some(pict) = self.pict_state.as_mut()
        {
            if pict.bin_bytes.len().saturating_add(data.len()) > MAX_IMAGE_BYTES {
                pict.oversized = true;
            } else {
                pict.bin_bytes.extend_from_slice(data);
            }
        }
        Ok(())
    }

    fn push_pict_hex_byte(&mut self, byte: u8) {
        let Some(pict) = self.pict_state.as_mut() else {
            return;
        };
        if byte.is_ascii_whitespace() {
            return;
        }
        if pict.hex_digits.len() >= MAX_IMAGE_BYTES.saturating_mul(2) {
            pict.oversized = true;
            return;
        }
        if !byte.is_ascii_hexdigit() {
            pict.invalid_hex = true;
            return;
        }
        pict.hex_digits.push(byte);
    }

    fn flush_encoded_and_surrogate(&mut self) -> Result<(), IoError> {
        self.flush_encoded_bytes()?;
        self.flush_pending_surrogate()
    }

    fn effective_codepage(&self) -> CodePage {
        if self.codepage != CodePage::Cp1252 {
            return self.codepage;
        }
        let font_id = match self.current_dest() {
            DestKind::FontEntry(Some(id)) => Some(id),
            _ => self
                .stack
                .last()
                .and_then(|f| f.run_props.font_idx)
                .or(self.default_font_idx),
        };
        font_id
            .and_then(|id| self.font_codepages.get(&id).copied())
            .unwrap_or(self.codepage)
    }

    fn flush_encoded_bytes(&mut self) -> Result<(), IoError> {
        if self.pending_encoded_bytes.is_empty() {
            return Ok(());
        }
        let codepage = self.effective_codepage();
        let raw = mem::take(&mut self.pending_encoded_bytes);
        let decoded = match codepage {
            CodePage::Utf8 => String::from_utf8_lossy(&raw).into_owned(),
            CodePage::Cp949 => encoding_rs::EUC_KR.decode(&raw).0.into_owned(),
            CodePage::Cp1252 => raw
                .into_iter()
                .map(|b| decode_single_byte(b, CodePage::Cp1252))
                .collect(),
        };
        for ch in decoded.chars() {
            self.push_char(ch)?;
        }
        Ok(())
    }

    fn push_char(&mut self, ch: char) -> Result<(), IoError> {
        if !is_allowed_xml_scalar(ch) {
            return Ok(());
        }
        match self.current_dest() {
            DestKind::Skip | DestKind::Pict | DestKind::Field => return Ok(()),
            DestKind::FontEntry(_) => {
                if self.font_entry_buf.len() < 256 {
                    self.font_entry_buf.push(ch);
                }
                return Ok(());
            }
            DestKind::StyleEntry(_) => {
                if self.style_entry_buf.len() < 256 {
                    self.style_entry_buf.push(ch);
                }
                return Ok(());
            }
            DestKind::ColorTbl => {
                if ch == ';' {
                    self.push_colortbl_entry();
                }
                return Ok(());
            }
            DestKind::FieldInst => {
                if let Some(top) = self.field_stack.last_mut()
                    && top.inst.len() < 4_096
                {
                    top.inst.push(ch);
                }
                return Ok(());
            }
            DestKind::ListText => {
                if self.list_text_buf.len() < 64 {
                    self.list_text_buf.push(ch);
                }
                return Ok(());
            }
            DestKind::InfoField(_) => {
                if self.info_buf.len() < 4_096 {
                    self.info_buf.push(ch);
                }
                return Ok(());
            }
            DestKind::FontTbl
            | DestKind::StyleSheet
            | DestKind::ListTable
            | DestKind::ListEntry
            | DestKind::ListLevel
            | DestKind::ListOverrideTable
            | DestKind::ListOverrideEntry
            | DestKind::Info => return Ok(()),
            DestKind::Body | DestKind::FieldResult | DestKind::Footnote => {}
        }

        if ch == '\t' {
            self.flush_text_buf()?;
            return self.push_tab();
        }

        self.total_chars = self.total_chars.saturating_add(1);
        if self.total_chars > self.limits.max_text_chars {
            return Err(IoError::LimitExceeded(format!(
                "RTF text length exceeds max_text_chars {}",
                self.limits.max_text_chars
            )));
        }
        self.pending_text_buf.push(ch);
        Ok(())
    }

    fn push_colortbl_entry(&mut self) {
        if self.ast.colors.len() >= MAX_RTF_DESTINATIONS {
            return;
        }
        let color = if self.color_has_component {
            let r = self.color_r.unwrap_or(0);
            let g = self.color_g.unwrap_or(0);
            let b = self.color_b.unwrap_or(0);
            Some(format!("{r:02X}{g:02X}{b:02X}"))
        } else {
            None
        };
        self.ast.colors.push(color);
        self.color_r = None;
        self.color_g = None;
        self.color_b = None;
        self.color_has_component = false;
    }

    fn flush_text_buf(&mut self) -> Result<(), IoError> {
        if self.pending_text_buf.is_empty() {
            return Ok(());
        }
        let text = mem::take(&mut self.pending_text_buf);
        let props = self
            .stack
            .last()
            .map_or_else(RtfRunProps::default, |f| f.run_props.clone());
        self.push_inline(RtfInline::Text { text, props })
    }

    fn push_tab(&mut self) -> Result<(), IoError> {
        let props = self
            .stack
            .last()
            .map_or_else(RtfRunProps::default, |f| f.run_props.clone());
        self.push_inline(RtfInline::Tab { props })
    }

    fn push_inline(&mut self, inline: RtfInline) -> Result<(), IoError> {
        self.record_ast_nodes(2)?;
        self.push_inline_unchecked(inline);
        Ok(())
    }

    fn push_inline_unchecked(&mut self, inline: RtfInline) {
        if self.current_dest() == DestKind::FieldResult
            && let Some(field) = self.field_stack.last_mut()
        {
            field.result.push(inline);
            return;
        }
        self.current_para.inlines.push(inline);
    }

    fn finish_field(&mut self, field: FieldState) -> Result<(), IoError> {
        let trimmed = field.inst.trim();
        if let Some(url) = parse_hyperlink_field_url(trimmed) {
            if let Some(safe) = sanitize_hyperlink_url(&url) {
                self.record_ast_nodes(1)?;
                self.push_inline_unchecked(RtfInline::Hyperlink {
                    url: safe,
                    inlines: field.result,
                });
                return Ok(());
            }
            push_rtf_warning(
                self.warnings,
                ImportWarningKind::Repair,
                Some("word/document.xml"),
                "stripped unsafe hyperlink target from RTF HYPERLINK field",
            );
        }
        for inline in field.result {
            self.push_inline_unchecked(inline);
        }
        Ok(())
    }

    fn finish_pict(&mut self) -> Result<(), IoError> {
        self.pict_depth = None;
        let Some(pict) = self.pict_state.take() else {
            return Ok(());
        };
        let picw_goal = pict.picw_goal;
        let pich_goal = pict.pich_goal;
        let Some((ext, mime, bytes)) = validate_pict_payload(pict, self.warnings) else {
            return Ok(());
        };
        let (cx_emu, cy_emu) = compute_pict_emu(&bytes, picw_goal, pich_goal);
        self.push_inline(RtfInline::Image {
            ext,
            mime,
            bytes,
            cx_emu,
            cy_emu,
        })
    }

    fn finish_footnote(&mut self, mut save: FootnoteSave) -> Result<(), IoError> {
        if !self.current_para.inlines.is_empty() {
            self.record_ast_nodes(4)?;
            let mut para = mem::take(&mut self.current_para);
            para.props = self.para_props.clone();
            save.paragraphs.push(para);
        }
        if save.paragraphs.is_empty() {
            self.record_ast_nodes(4)?;
            save.paragraphs.push(RtfPara::default());
        }
        let note_id = save.note_id;
        self.ast.footnotes.insert(note_id, save.paragraphs);
        self.current_para = save.prev_para;
        self.para_props = save.prev_props;
        self.push_inline(RtfInline::FootnoteRef { id: note_id })
    }

    fn emit_body_or_cell_paragraph(&mut self) -> Result<(), IoError> {
        self.record_ast_nodes(4)?;
        let mut para = mem::take(&mut self.current_para);
        para.props = self.para_props.clone();

        if let Some(save) = self.footnote_save.as_mut() {
            save.paragraphs.push(para);
            return Ok(());
        }
        if self.para_props.in_table {
            self.current_cell_paras.push(para);
            return Ok(());
        }
        if !self.current_cell_paras.is_empty() {
            let paragraphs = mem::take(&mut self.current_cell_paras);
            self.push_table_cell_paragraphs(paragraphs);
        }
        if !self.row_builder.cells.is_empty() {
            self.finish_table_row()?;
        }
        self.flush_pending_table();
        self.ast.blocks.push(RtfBlock::Paragraph(para));
        Ok(())
    }

    fn finish_table_cell(&mut self) -> Result<(), IoError> {
        self.record_ast_nodes(4)?;
        let mut para = mem::take(&mut self.current_para);
        para.props = self.para_props.clone();
        if !para.inlines.is_empty() || self.current_cell_paras.is_empty() {
            self.current_cell_paras.push(para);
        }
        let paragraphs = mem::take(&mut self.current_cell_paras);
        self.push_table_cell_paragraphs(paragraphs);
        Ok(())
    }

    fn push_table_cell_paragraphs(&mut self, paragraphs: Vec<RtfPara>) {
        let idx = self.row_builder.cells.len();
        if idx < MAX_RTF_TABLE_COLS {
            let vmerge = self.row_builder.merges.get(idx).copied().flatten();
            self.row_builder.cells.push(RtfTableCell {
                paragraphs,
                grid_span: 1,
                vmerge,
            });
        }
    }

    fn finish_table_row(&mut self) -> Result<(), IoError> {
        if self.pending_table_rows.len() >= MAX_RTF_TABLE_ROWS {
            return Err(IoError::LimitExceeded(format!(
                "RTF table rows exceed MAX_RTF_TABLE_ROWS ({MAX_RTF_TABLE_ROWS})"
            )));
        }
        let mut builder = mem::take(&mut self.row_builder);
        self.current_cell_paras.clear();
        self.current_para = RtfPara::default();
        self.para_props.in_table = false;

        if builder.cells.is_empty() {
            return Ok(());
        }
        for (idx, cell) in builder.cells.iter_mut().enumerate() {
            if cell.vmerge.is_none() {
                cell.vmerge = builder.merges.get(idx).copied().flatten();
            }
        }
        self.record_ast_nodes(2)?;
        let col_widths_twips = compute_row_col_widths(&builder.cellx, builder.cells.len());
        self.pending_table_rows.push(RtfTableRow {
            col_widths_twips,
            is_header: builder.is_header,
            cells: builder.cells,
        });
        Ok(())
    }

    fn flush_pending_table(&mut self) {
        if !self.pending_table_rows.is_empty() {
            let rows = mem::take(&mut self.pending_table_rows);
            self.ast.blocks.push(RtfBlock::Table(rows));
        }
    }
}

fn parse_rtf_document(
    bytes: &[u8],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
) -> Result<RtfDocAst, IoError> {
    let mut parser = RtfParser::new(limits, cancel, warnings);
    parser.parse(bytes)?;
    Ok(parser.ast)
}

fn inherit_child_dest(parent: DestKind) -> DestKind {
    match parent {
        DestKind::Body | DestKind::FieldResult | DestKind::Footnote => parent,
        DestKind::FieldInst
        | DestKind::FontTbl
        | DestKind::ColorTbl
        | DestKind::StyleSheet
        | DestKind::ListTable
        | DestKind::ListEntry
        | DestKind::ListLevel
        | DestKind::ListOverrideTable
        | DestKind::ListOverrideEntry
        | DestKind::ListText
        | DestKind::Info
        | DestKind::InfoField(_)
        | DestKind::Field
        | DestKind::Pict
        | DestKind::Skip
        | DestKind::FontEntry(_)
        | DestKind::StyleEntry(_) => parent,
    }
}

fn classify_destination(
    name: &str,
    parent: DestKind,
    ignorable: bool,
    param: Option<i32>,
) -> Option<DestKind> {
    match name {
        "fldinst" => return Some(DestKind::FieldInst),
        "listtable" => return Some(DestKind::ListTable),
        "listoverridetable" => return Some(DestKind::ListOverrideTable),
        "list" if parent == DestKind::ListTable => return Some(DestKind::ListEntry),
        "listlevel" if matches!(parent, DestKind::ListEntry | DestKind::ListLevel) => {
            return Some(DestKind::ListLevel);
        }
        "listoverride" if parent == DestKind::ListOverrideTable => {
            return Some(DestKind::ListOverrideEntry);
        }
        _ => {}
    }
    if ignorable {
        return Some(DestKind::Skip);
    }
    match name {
        "fonttbl" => Some(DestKind::FontTbl),
        "colortbl" => Some(DestKind::ColorTbl),
        "stylesheet" => Some(DestKind::StyleSheet),
        "field" => Some(DestKind::Field),
        "fldrslt" => Some(DestKind::FieldResult),
        "pict" => Some(DestKind::Pict),
        "footnote" => Some(DestKind::Footnote),
        "listtext" | "pntext" => Some(DestKind::ListText),
        "info" => Some(DestKind::Info),
        "title" if parent == DestKind::Info => Some(DestKind::InfoField(InfoFieldKind::Title)),
        "author" if parent == DestKind::Info => Some(DestKind::InfoField(InfoFieldKind::Author)),
        "f" if parent == DestKind::FontTbl => Some(DestKind::FontEntry(param)),
        "s" if parent == DestKind::StyleSheet => Some(DestKind::StyleEntry(param)),
        _ if is_skipped_dest_name(name) => Some(DestKind::Skip),
        _ => None,
    }
}

fn is_skipped_dest_name(name: &str) -> bool {
    matches!(
        name,
        "header"
            | "headerl"
            | "headerr"
            | "headerf"
            | "footer"
            | "footerl"
            | "footerr"
            | "footerf"
            | "object"
            | "objdata"
            | "shp"
            | "shptxt"
            | "shpinst"
            | "atnid"
            | "annotation"
            | "atnauthor"
            | "bkmkstart"
            | "bkmkend"
            | "xe"
            | "tc"
            | "rxe"
            | "datafield"
            | "themedata"
            | "colorschememapping"
            | "datastore"
            | "latentstyles"
            | "rsidtbl"
            | "xmlnstbl"
            | "generator"
            | "pgdsctbl"
            | "panose"
            | "falt"
            | "picprop"
            | "listpicture"
    )
}

const fn is_allowed_xml_scalar(c: char) -> bool {
    matches!(
        c as u32,
        0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

const fn dest_accepts_hex_chars(dest: DestKind) -> bool {
    matches!(
        dest,
        DestKind::Body
            | DestKind::FieldResult
            | DestKind::Footnote
            | DestKind::FieldInst
            | DestKind::ListText
            | DestKind::InfoField(_)
            | DestKind::FontEntry(_)
            | DestKind::StyleEntry(_)
    )
}

fn decode_single_byte(byte: u8, cp: CodePage) -> char {
    if byte < 0x80 {
        return byte as char;
    }
    match cp {
        CodePage::Cp1252 => {
            if byte < 0xA0 {
                CP1252_HIGH[usize::from(byte - 0x80)]
            } else {
                char::from(byte)
            }
        }
        CodePage::Utf8 | CodePage::Cp949 => '\u{FFFD}',
    }
}

fn heading_level_from_style_name(name: &str) -> Option<u8> {
    let norm = name.trim().to_ascii_lowercase();
    let rest = norm.strip_prefix("heading")?.trim();
    let lvl = rest.parse::<u8>().ok()?;
    (1..=6).contains(&lvl).then_some(lvl)
}

fn parse_hyperlink_field_url(inst: &str) -> Option<String> {
    let trimmed = inst.trim();
    let prefix = trimmed.get(..9)?;
    if !prefix.eq_ignore_ascii_case("HYPERLINK") {
        return None;
    }
    let rest = trimmed.get(9..)?.trim_start();
    if let Some(after_quote) = rest.strip_prefix('"') {
        let end = after_quote.find('"')?;
        return after_quote.get(..end).map(str::to_owned);
    }
    rest.split_whitespace().next().map(str::to_owned)
}

fn push_rtf_warning(
    warnings: &mut WarningCollector,
    kind: ImportWarningKind,
    part: Option<&str>,
    msg: impl Into<String>,
) {
    warnings.push(ImportWarning {
        kind,
        part: part.map(str::to_owned),
        message: msg.into(),
    });
}

fn validate_pict_payload(
    pict: PictState,
    warnings: &mut WarningCollector,
) -> Option<(&'static str, &'static str, Vec<u8>)> {
    if pict.oversized || pict.invalid_hex {
        push_rtf_warning(
            warnings,
            ImportWarningKind::UnreadablePart,
            Some("word/media"),
            "skipped malformed or oversized RTF \\pict payload",
        );
        return None;
    }
    let raw = if !pict.bin_bytes.is_empty() {
        pict.bin_bytes
    } else {
        decode_hex_bytes(&pict.hex_digits, warnings)?
    };
    let (ext, mime) = match pict.blip {
        Some(PictBlip::Png)
            if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) =>
        {
            ("png", "image/png")
        }
        Some(PictBlip::Jpeg) if raw.starts_with(&[0xFF, 0xD8, 0xFF]) => ("jpeg", "image/jpeg"),
        Some(PictBlip::Unsupported) | None => {
            push_rtf_warning(
                warnings,
                ImportWarningKind::Loss,
                Some("word/media"),
                "skipped unsupported non-PNG/JPEG RTF \\pict format",
            );
            return None;
        }
        _ => {
            push_rtf_warning(
                warnings,
                ImportWarningKind::UnreadablePart,
                Some("word/media"),
                "skipped truncated or mismatched RTF \\pict header",
            );
            return None;
        }
    };
    if decode_raster_image(&raw).is_err() {
        push_rtf_warning(
            warnings,
            ImportWarningKind::UnreadablePart,
            Some("word/media"),
            "skipped truncated or corrupted RTF \\pict image bytes",
        );
        return None;
    }
    let _ = (pict.picw_goal, pict.pich_goal);
    Some((ext, mime, raw))
}

fn decode_hex_bytes(digits: &[u8], warnings: &mut WarningCollector) -> Option<Vec<u8>> {
    if digits.is_empty() || !digits.len().is_multiple_of(2) {
        push_rtf_warning(
            warnings,
            ImportWarningKind::UnreadablePart,
            Some("word/media"),
            "skipped empty or truncated odd-length RTF \\pict hex stream",
        );
        return None;
    }
    let mut out = Vec::with_capacity(digits.len() / 2);
    let (pairs, _) = digits.as_chunks::<2>();
    for &[b0, b1] in pairs {
        let (Some(hi), Some(lo)) = (hex_nibble(b0), hex_nibble(b1)) else {
            push_rtf_warning(
                warnings,
                ImportWarningKind::UnreadablePart,
                Some("word/media"),
                "skipped invalid hex digit in RTF \\pict stream",
            );
            return None;
        };
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn compute_pict_emu(bytes: &[u8], picw_goal: Option<i32>, pich_goal: Option<i32>) -> (i64, i64) {
    if let (Some(wg), Some(hg)) = (picw_goal, pich_goal)
        && wg > 0
        && hg > 0
    {
        return clamp_emu(i64::from(wg) * EMU_PER_TWIP, i64::from(hg) * EMU_PER_TWIP);
    }
    if let Ok(decoded) = decode_raster_image(bytes) {
        return clamp_emu(
            i64::from(decoded.width_px.max(1)) * EMU_PER_PX_96DPI,
            i64::from(decoded.height_px.max(1)) * EMU_PER_PX_96DPI,
        );
    }
    (914_400, 914_400)
}

fn clamp_emu(mut w: i64, mut h: i64) -> (i64, i64) {
    if w > MAX_INLINE_WIDTH_EMU || h > MAX_INLINE_HEIGHT_EMU {
        let scale =
            (MAX_INLINE_WIDTH_EMU as f64 / w as f64).min(MAX_INLINE_HEIGHT_EMU as f64 / h as f64);
        let max_w_twips = MAX_INLINE_WIDTH_EMU / EMU_PER_TWIP;
        let max_h_twips = MAX_INLINE_HEIGHT_EMU / EMU_PER_TWIP;
        let w_twips = ((w as f64 / EMU_PER_TWIP as f64) * scale)
            .round()
            .clamp(1.0, max_w_twips as f64) as i64;
        let h_twips = ((h as f64 / EMU_PER_TWIP as f64) * scale)
            .round()
            .clamp(1.0, max_h_twips as f64) as i64;
        w = w_twips * EMU_PER_TWIP;
        h = h_twips * EMU_PER_TWIP;
    }
    (w.max(1), h.max(1))
}

fn compute_row_col_widths(cellx: &[i32], cell_count: usize) -> Vec<i32> {
    let mut widths = Vec::with_capacity(cell_count);
    let mut prev = 0i32;
    for i in 0..cell_count {
        if let Some(&x) = cellx.get(i) {
            let w = x.saturating_sub(prev).max(240);
            prev = x;
            widths.push(w);
        } else {
            widths.push(2_400);
        }
    }
    widths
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

fn build_ooxml_zip_from_ast(
    ast: &RtfDocAst,
    _warnings: &mut WarningCollector,
) -> Result<Vec<u8>, IoError> {
    let has_footnotes = !ast.footnotes.is_empty();
    let has_core = ast.title.is_some() || ast.author.is_some();
    let first_rel_id = 4 + u32::from(has_footnotes);
    let mut ctx = OoxmlEmitCtx::new(ast, first_rel_id);

    let mut body_xml = String::new();
    for block in &ast.blocks {
        match block {
            RtfBlock::Paragraph(para) => {
                emit_ooxml_paragraph(para, &mut body_xml, &mut ctx, true)?;
            }
            RtfBlock::Table(rows) => {
                emit_ooxml_table(rows, &mut body_xml, &mut ctx)?;
            }
        }
    }
    if !matches!(ast.blocks.last(), Some(RtfBlock::Paragraph(_))) {
        body_xml.push_str("<w:p/>");
    }

    let doc_xml = build_ooxml_doc_xml(ast, &body_xml);
    let styles_xml = build_ooxml_styles_xml();
    let settings_xml = build_ooxml_settings_xml();
    let numbering_xml = build_ooxml_numbering_xml();
    let footnotes_xml = has_footnotes
        .then(|| build_ooxml_footnotes_xml(ast, &mut ctx))
        .transpose()?;
    let core_xml = has_core.then(|| build_ooxml_core_xml(ast)).transpose()?;

    let ct_xml = build_ooxml_content_types(&ctx.media_exts, has_footnotes, has_core);
    let root_rels = build_ooxml_root_rels(has_core);
    let doc_rels = build_ooxml_doc_rels(&ctx.doc_rels, has_footnotes)?;

    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct_xml.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.into_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
        ("word/numbering.xml".to_owned(), numbering_xml.into_bytes()),
    ];
    if let Some(fn_xml) = footnotes_xml {
        entries.push(("word/footnotes.xml".to_owned(), fn_xml.into_bytes()));
    }
    if let Some(c_xml) = core_xml {
        entries.push(("docProps/core.xml".to_owned(), c_xml.into_bytes()));
    }
    entries.extend(ctx.media_parts);

    let refs: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(p, b)| (p.clone(), b.as_slice()))
        .collect();
    Ok(write_zip_deterministic(&refs)?)
}

fn emit_ooxml_paragraph(
    para: &RtfPara,
    out: &mut String,
    ctx: &mut OoxmlEmitCtx<'_>,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    out.push_str("<w:p>");
    emit_ooxml_ppr(&para.props, ctx.ast, out);
    for inline in &para.inlines {
        emit_ooxml_inline(inline, out, ctx, allow_media_rels)?;
    }
    out.push_str("</w:p>");
    Ok(())
}

fn emit_ooxml_ppr(props: &RtfParaProps, ast: &RtfDocAst, out: &mut String) {
    let mut inner = String::new();
    if let Some(lvl) = props.outline_lvl {
        let heading_num = (lvl + 1).min(6);
        let _ = write!(
            inner,
            r#"<w:pStyle w:val="Heading{heading_num}"/><w:outlineLvl w:val="{lvl}"/>"#
        );
    }
    if props.page_break_before {
        inner.push_str("<w:pageBreakBefore/>");
    }
    if let Some(num_id) = resolve_ooxml_num_id(props, ast) {
        let _ = write!(
            inner,
            r#"<w:numPr><w:ilvl w:val="{}"/><w:numId w:val="{num_id}"/></w:numPr>"#,
            props.ilvl.min(MAX_RTF_LIST_LEVEL)
        );
    }
    if props.space_before.is_some() || props.space_after.is_some() {
        inner.push_str("<w:spacing");
        if let Some(b) = props.space_before {
            let _ = write!(inner, r#" w:before="{b}""#);
        }
        if let Some(a) = props.space_after {
            let _ = write!(inner, r#" w:after="{a}""#);
        }
        inner.push_str("/>");
    }
    emit_ooxml_ind(props, &mut inner);
    if props.align != RtfAlign::Left {
        let _ = write!(inner, r#"<w:jc w:val="{}"/>"#, props.align.as_wml());
    }
    if !inner.is_empty() {
        let _ = write!(out, "<w:pPr>{inner}</w:pPr>");
    }
}

/// Emits `<w:ind>` for the non-zero RTF indents (`\li`, `\ri`, `\fi`).
///
/// Zero values equal the defaults of the generated styles, so an element
/// without attributes would carry no meaning and is omitted entirely.
/// Negative left/right indents are legal in Word and are preserved.
fn emit_ooxml_ind(props: &RtfParaProps, out: &mut String) {
    let mut attrs = String::new();
    if let Some(l) = props.ind_left.filter(|&v| v != 0) {
        let _ = write!(attrs, r#" w:left="{l}""#);
    }
    if let Some(r) = props.ind_right.filter(|&v| v != 0) {
        let _ = write!(attrs, r#" w:right="{r}""#);
    }
    if let Some(f) = props.ind_first {
        if f > 0 {
            let _ = write!(attrs, r#" w:firstLine="{f}""#);
        } else if f < 0 {
            let _ = write!(attrs, r#" w:hanging="{}""#, f.saturating_abs());
        }
    }
    if !attrs.is_empty() {
        let _ = write!(out, "<w:ind{attrs}/>");
    }
}

fn resolve_ooxml_num_id(props: &RtfParaProps, ast: &RtfDocAst) -> Option<u32> {
    if let Some(ls) = props.ls_id {
        let kind = ast
            .list_overrides
            .get(&ls)
            .and_then(|lid| ast.lists.get(lid))
            .copied()
            .or(props.fallback_list_kind)
            .unwrap_or(RtfListKind::Ordered);
        return Some(match kind {
            RtfListKind::Bullet => 1,
            RtfListKind::Ordered => 2,
        });
    }
    props.fallback_list_kind.map(|k| match k {
        RtfListKind::Bullet => 1,
        RtfListKind::Ordered => 2,
    })
}

fn emit_ooxml_inline(
    inline: &RtfInline,
    out: &mut String,
    ctx: &mut OoxmlEmitCtx<'_>,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    match inline {
        RtfInline::Text { text, props } => {
            let escaped = escape_xml(text)?;
            out.push_str("<w:r>");
            emit_ooxml_rpr(props, ctx.ast, out)?;
            let _ = write!(out, r#"<w:t xml:space="preserve">{escaped}</w:t></w:r>"#);
        }
        RtfInline::Tab { props } => {
            out.push_str("<w:r>");
            emit_ooxml_rpr(props, ctx.ast, out)?;
            out.push_str("<w:tab/></w:r>");
        }
        RtfInline::Break { page } => {
            if *page {
                out.push_str(r#"<w:r><w:br w:type="page"/></w:r>"#);
            } else {
                out.push_str("<w:r><w:br/></w:r>");
            }
        }
        RtfInline::FootnoteRef { id } => {
            let _ = write!(
                out,
                r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="{id}"/></w:r>"#
            );
        }
        RtfInline::Hyperlink { url, inlines } => {
            if allow_media_rels {
                let rel_id = ctx.alloc_rel(REL_TYPE_HYPERLINK, url.clone(), true);
                let _ = write!(out, r#"<w:hyperlink r:id="{rel_id}">"#);
                for child in inlines {
                    emit_ooxml_inline(child, out, ctx, allow_media_rels)?;
                }
                out.push_str("</w:hyperlink>");
            } else {
                for child in inlines {
                    emit_ooxml_inline(child, out, ctx, false)?;
                }
            }
        }
        RtfInline::Image {
            ext,
            mime,
            bytes,
            cx_emu,
            cy_emu,
        } if allow_media_rels => {
            let rel_id = ctx.alloc_image(ext, mime, bytes.clone());
            let doc_pr_id = ctx.next_doc_pr_id;
            ctx.next_doc_pr_id = ctx.next_doc_pr_id.saturating_add(1);
            let _ = write!(
                out,
                r#"<w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx_emu}" cy="{cy_emu}"/><wp:docPr id="{doc_pr_id}" name="Picture {doc_pr_id}"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="{doc_pr_id}" name="Picture {doc_pr_id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rel_id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx_emu}" cy="{cy_emu}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
            );
        }
        RtfInline::Image { .. } => {}
    }
    Ok(())
}

fn emit_ooxml_rpr(props: &RtfRunProps, ast: &RtfDocAst, out: &mut String) -> Result<(), IoError> {
    let mut inner = String::new();
    if let Some(fidx) = props.font_idx
        && let Some(fname) = ast.fonts.get(&fidx)
    {
        let esc_f = escape_xml_attr(fname)?;
        let _ = write!(
            inner,
            r#"<w:rFonts w:ascii="{esc_f}" w:hAnsi="{esc_f}" w:cs="{esc_f}"/>"#
        );
    }
    if props.bold {
        inner.push_str("<w:b/><w:bCs/>");
    }
    if props.italic {
        inner.push_str("<w:i/><w:iCs/>");
    }
    if props.strike {
        inner.push_str("<w:strike/>");
    }
    if let Some(idx) = props.cf_idx
        && let Some(Some(hex)) = ast.colors.get(idx)
    {
        let _ = write!(inner, r#"<w:color w:val="{hex}"/>"#);
    }
    if let Some(sz) = props.fs_half_pt {
        let _ = write!(inner, r#"<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/>"#);
    }
    if props.underline {
        inner.push_str(r#"<w:u w:val="single"/>"#);
    }
    if let Some(idx) = props.highlight_idx
        && let Some(Some(hex)) = ast.colors.get(idx)
    {
        let _ = write!(
            inner,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{hex}"/>"#
        );
    }
    if let Some(va) = props.vert_align {
        let v = match va {
            RtfVertAlign::Superscript => "superscript",
            RtfVertAlign::Subscript => "subscript",
        };
        let _ = write!(inner, r#"<w:vertAlign w:val="{v}"/>"#);
    }
    if !inner.is_empty() {
        let _ = write!(out, "<w:rPr>{inner}</w:rPr>");
    }
    Ok(())
}

fn emit_ooxml_table(
    rows: &[RtfTableRow],
    out: &mut String,
    ctx: &mut OoxmlEmitCtx<'_>,
) -> Result<(), IoError> {
    let col_widths = rows
        .iter()
        .max_by_key(|r| r.col_widths_twips.len())
        .map_or(&[][..], |r| r.col_widths_twips.as_slice());

    out.push_str(
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="0" w:type="auto"/><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:left w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:right w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/></w:tblBorders></w:tblPr><w:tblGrid>"#,
    );
    for w in col_widths {
        let _ = write!(out, r#"<w:gridCol w:w="{w}"/>"#);
    }
    out.push_str("</w:tblGrid>");

    for row in rows {
        out.push_str("<w:tr>");
        if row.is_header {
            out.push_str("<w:trPr><w:tblHeader/></w:trPr>");
        }
        for (cidx, cell) in row.cells.iter().enumerate() {
            let w = row.col_widths_twips.get(cidx).copied().unwrap_or(2_400);
            let _ = write!(out, r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/>"#);
            if cell.grid_span > 1 {
                let _ = write!(out, r#"<w:gridSpan w:val="{}"/>"#, cell.grid_span);
            }
            match cell.vmerge {
                Some(RtfVMerge::Restart) => out.push_str(r#"<w:vMerge w:val="restart"/>"#),
                Some(RtfVMerge::Continue) => out.push_str("<w:vMerge/>"),
                None => {}
            }
            out.push_str("</w:tcPr>");
            for p in &cell.paragraphs {
                emit_ooxml_paragraph(p, out, ctx, true)?;
            }
            out.push_str("</w:tc>");
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
    Ok(())
}

fn build_ooxml_doc_xml(ast: &RtfDocAst, body_xml: &str) -> String {
    let pw = ast.paper_w.unwrap_or(12_240).max(1_440);
    let ph = ast.paper_h.unwrap_or(15_840).max(1_440);
    let mt = ast.marg_t.unwrap_or(1_440).max(0);
    let mr = ast.marg_r.unwrap_or(1_440).max(0);
    let mb = ast.marg_b.unwrap_or(1_440).max(0);
    let ml = ast.marg_l.unwrap_or(1_440).max(0);
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="{pw}" w:h="{ph}"/><w:pgMar w:top="{mt}" w:right="{mr}" w:bottom="{mb}" w:left="{ml}" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    )
}

fn build_ooxml_styles_xml() -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/></w:style>"#
    );
    // RTF character formatting is absolute and repeated on every run, so the
    // generated heading styles carry no `w:rPr`: inventing bold/size here
    // would render text differently from the RTF source and turn into direct
    // formatting on the next RTF round trip.
    for (lvl, before) in [
        (1u8, 240u32),
        (2, 200),
        (3, 160),
        (4, 120),
        (5, 100),
        (6, 80),
    ] {
        let ol = lvl - 1;
        let _ = write!(
            xml,
            r#"<w:style w:type="paragraph" w:styleId="Heading{lvl}"><w:name w:val="heading {lvl}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{before}" w:after="80"/><w:outlineLvl w:val="{ol}"/></w:pPr></w:style>"#
        );
    }
    xml.push_str(
        r#"<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style></w:styles>"#,
    );
    xml
}

fn build_ooxml_settings_xml() -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    )
}

fn build_ooxml_numbering_xml() -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="{WML_NS}">"#
    );
    const BULLETS: [&str; 3] = ["\u{2022}", "o", "\u{25AA}"];
    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_RTF_LIST_LEVEL {
        let left = (u32::from(lvl) + 1) * 720;
        let glyph = BULLETS[usize::from(lvl) % BULLETS.len()];
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="{glyph}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str(
        r#"</w:abstractNum><w:abstractNum w:abstractNumId="2"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_RTF_LIST_LEVEL {
        let left = (u32::from(lvl) + 1) * 720;
        let ph = usize::from(lvl) + 1;
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%{ph}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str(
        r#"</w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num></w:numbering>"#,
    );
    xml
}

fn build_ooxml_footnotes_xml(
    ast: &RtfDocAst,
    ctx: &mut OoxmlEmitCtx<'_>,
) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#
    );
    for (id, paras) in &ast.footnotes {
        let _ = write!(xml, r#"<w:footnote w:id="{id}">"#);
        for p in paras {
            emit_ooxml_paragraph(p, &mut xml, ctx, false)?;
        }
        xml.push_str("</w:footnote>");
    }
    xml.push_str("</w:footnotes>");
    Ok(xml)
}

fn build_ooxml_core_xml(ast: &RtfDocAst) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:xsi="{XSI_NS}">"#
    );
    if let Some(title) = &ast.title {
        let _ = write!(xml, "<dc:title>{}</dc:title>", escape_xml(title)?);
    }
    if let Some(author) = &ast.author {
        let _ = write!(xml, "<dc:creator>{}</dc:creator>", escape_xml(author)?);
    }
    xml.push_str("</cp:coreProperties>");
    Ok(xml)
}

fn build_ooxml_content_types(
    media_exts: &BTreeMap<String, &'static str>,
    has_footnotes: bool,
    has_core: bool,
) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/>"#
    );
    for (ext, mime) in media_exts {
        let _ = write!(xml, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    let _ = write!(
        xml,
        r#"<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
    );
    if has_footnotes {
        let _ = write!(
            xml,
            r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
        );
    }
    if has_core {
        let _ = write!(
            xml,
            r#"<Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>"#
        );
    }
    xml.push_str("</Types>");
    xml
}

fn build_ooxml_root_rels(has_core: bool) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>"#
    );
    if has_core {
        let _ = write!(
            xml,
            r#"<Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>"#
        );
    }
    xml.push_str("</Relationships>");
    xml
}

fn build_ooxml_doc_rels(
    dynamic: &[(String, &'static str, String, bool)],
    has_footnotes: bool,
) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/>"#
    );
    if has_footnotes {
        let _ = write!(
            xml,
            r#"<Relationship Id="rId4" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/>"#
        );
    }
    for (id, rel_type, target, external) in dynamic {
        let esc_t = escape_xml_attr(target)?;
        let mode = if *external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        let _ = write!(
            xml,
            r#"<Relationship Id="{id}" Type="{rel_type}" Target="{esc_t}"{mode}/>"#
        );
    }
    xml.push_str("</Relationships>");
    Ok(xml)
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

fn build_rtf_from_package(
    pkg: &OoxmlPackage,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let mut cat = RtfExportCatalog::new(pkg, cancel, warnings);
    let meta = PackageMetadata::from_package(pkg);
    let mut out = String::from("{\\rtf1\\ansi\\ansicpg1252\\deff0\n");

    write_rtf_fonttbl(&cat, &mut out);
    write_rtf_colortbl(&cat, &mut out);
    write_rtf_list_tables(&cat, &mut out);
    write_rtf_info(&meta, &mut out);

    if let Some(body) = find_wml_child(&pkg.main_part().root, "body") {
        if let Some(sect_pr) = find_wml_child(body, "sectPr") {
            write_rtf_page_setup(sect_pr, &mut out);
        }
        emit_rtf_block_children(&body.children, 0, &mut cat, &mut out)?;
    }

    out.push('}');
    Ok(out)
}

fn write_rtf_fonttbl(cat: &RtfExportCatalog<'_>, out: &mut String) {
    out.push_str("{\\fonttbl");
    for (idx, name) in cat.fonts.iter().enumerate() {
        let _ = write!(out, "{{\\f{idx}\\fnil ");
        push_rtf_escaped_text(name, out);
        out.push_str(";}");
    }
    out.push_str("}\n");
}

fn write_rtf_colortbl(cat: &RtfExportCatalog<'_>, out: &mut String) {
    out.push_str("{\\colortbl ;");
    for hex in &cat.colors {
        if let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&hex[0..2], 16),
            u8::from_str_radix(&hex[2..4], 16),
            u8::from_str_radix(&hex[4..6], 16),
        ) {
            let _ = write!(out, "\\red{r}\\green{g}\\blue{b};");
        }
    }
    out.push_str("}\n");
}

fn write_rtf_list_tables(cat: &RtfExportCatalog<'_>, out: &mut String) {
    if cat.list_ls_map.is_empty() {
        return;
    }
    out.push_str("{\\*\\listtable\n");
    for (num_id, ls) in &cat.list_ls_map {
        let kind = cat
            .list_kinds
            .get(num_id)
            .copied()
            .unwrap_or(RtfListKind::Ordered);
        let _ = write!(out, "{{\\list\\listtemplateid{ls}\\listhybrid");
        for lvl in 0..9usize {
            let indent = 720 * (lvl + 1);
            match kind {
                RtfListKind::Bullet => {
                    let _ = write!(
                        out,
                        "{{\\listlevel\\levelnfc23\\levelnfcn23\\leveljc0\\levelfollow0{{\\leveltext\\'01\\u8226 ?;}}{{\\levelnumbers;}}\\fi-360\\li{indent}}}"
                    );
                }
                RtfListKind::Ordered => {
                    let nfc = match lvl % 3 {
                        0 => 0,
                        1 => 4,
                        _ => 2,
                    };
                    let _ = write!(
                        out,
                        "{{\\listlevel\\levelnfc{nfc}\\levelnfcn{nfc}\\leveljc0\\levelfollow0{{\\leveltext\\'02\\'{lvl:02x}.;}}{{\\levelnumbers\\'01;}}\\fi-360\\li{indent}}}"
                    );
                }
            }
        }
        let _ = writeln!(out, "\\listid{ls}}}");
    }
    out.push_str("}\n{\\*\\listoverridetable");
    for ls in cat.list_ls_map.values() {
        let _ = write!(
            out,
            "{{\\listoverride\\listid{ls}\\listoverridecount0\\ls{ls}}}"
        );
    }
    out.push_str("}\n");
}

fn write_rtf_info(meta: &PackageMetadata, out: &mut String) {
    if meta.title.is_none()
        && meta.author.is_none()
        && meta.subject.is_none()
        && meta.keywords.is_none()
    {
        return;
    }
    out.push_str("{\\info");
    if let Some(t) = &meta.title {
        out.push_str("{\\title ");
        push_rtf_escaped_text(t, out);
        out.push('}');
    }
    if let Some(a) = &meta.author {
        out.push_str("{\\author ");
        push_rtf_escaped_text(a, out);
        out.push('}');
    }
    if let Some(s) = &meta.subject {
        out.push_str("{\\subject ");
        push_rtf_escaped_text(s, out);
        out.push('}');
    }
    if let Some(k) = &meta.keywords {
        out.push_str("{\\keywords ");
        push_rtf_escaped_text(k, out);
        out.push('}');
    }
    out.push_str("}\n");
}

fn write_rtf_page_setup(sect_pr: &OoxmlElement, out: &mut String) {
    if let Some(pg_sz) = find_wml_child(sect_pr, "pgSz") {
        if let Some(w) = pg_sz
            .wml_attr("w")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\paperw{w}");
        }
        if let Some(h) = pg_sz
            .wml_attr("h")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\paperh{h}");
        }
    }
    if let Some(pg_mar) = find_wml_child(sect_pr, "pgMar") {
        for (attr, cmd) in [
            ("left", "\\margl"),
            ("right", "\\margr"),
            ("top", "\\margt"),
            ("bottom", "\\margb"),
        ] {
            if let Some(v) = pg_mar
                .wml_attr(attr)
                .and_then(|s| s.trim().parse::<i32>().ok())
            {
                let _ = write!(out, "{cmd}{v}");
            }
        }
    }
    out.push('\n');
}

fn emit_rtf_block_children(
    children: &[OoxmlNode],
    depth: usize,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    for node in children {
        cat.cancel.check()?;
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_elem(elem) || elem.is_wml("sectPr") {
            continue;
        }
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            emit_rtf_paragraph(elem, false, cat, out)?;
            out.push_str("\\par\n");
        } else if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
            emit_rtf_table(elem, depth + 1, cat, out)?;
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                emit_rtf_block_children(&content.children, depth + 1, cat, out)?;
            }
        } else if is_inserted_wrapper(elem) {
            emit_rtf_block_children(&elem.children, depth + 1, cat, out)?;
        }
    }
    Ok(())
}

fn emit_rtf_paragraph(
    para: &OoxmlElement,
    in_table: bool,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let owner_part = cat.pkg.main_part_id();
    emit_rtf_paragraph_in(para, in_table, owner_part, cat, out)
}

/// Writes one paragraph (`\pard`, its properties and inline content) whose
/// relationships (hyperlinks, images) resolve against `owner_part`.
fn emit_rtf_paragraph_in(
    para: &OoxmlElement,
    in_table: bool,
    owner_part: &PartId,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let p_pr = find_wml_child(para, "pPr");
    let style_id = p_pr
        .and_then(|p| find_wml_child(p, "pStyle"))
        .and_then(|s| s.wml_attr("val"))
        .map(str::to_owned)
        .or_else(|| cat.default_para_id.clone());
    let chain = style_id
        .as_deref()
        .map(|id| cat.resolve_style_chain(id))
        .unwrap_or_default();

    let mut base_run = RtfRunProps::default();
    for def in chain.iter().rev() {
        apply_props_to_rtf_run(&def.r_pr, cat, &mut base_run);
    }

    out.push_str("\\pard");
    if in_table {
        out.push_str("\\intbl");
    }
    emit_rtf_para_props(p_pr, &chain, cat, out);

    emit_rtf_inline_children(&para.children, 0, owner_part, &base_run, cat, out)
}

fn emit_rtf_para_props(
    p_pr: Option<&OoxmlElement>,
    chain: &[StyleDefinition],
    cat: &RtfExportCatalog<'_>,
    out: &mut String,
) {
    if let Some(lvl) = resolve_outline_lvl(p_pr, chain) {
        let _ = write!(out, "\\outlinelevel{lvl}");
    }
    let list_marker = resolve_num_pr(p_pr, chain).and_then(|(num_id, ilvl)| {
        let ls = *cat.list_ls_map.get(&num_id)?;
        let kind = cat
            .list_kinds
            .get(&num_id)
            .copied()
            .unwrap_or(RtfListKind::Ordered);
        let marker = match kind {
            RtfListKind::Bullet => "\\u8226?",
            RtfListKind::Ordered => match ilvl % 3 {
                0 => "1.",
                1 => "a.",
                _ => "i.",
            },
        };
        // Indents come from the `\listlevel` definition; direct `w:ind`
        // values are written by `emit_rtf_ppr_direct`.
        let _ = write!(out, "\\ls{ls}\\ilvl{ilvl}");
        Some(marker)
    });

    if let Some(pr) = p_pr {
        emit_rtf_ppr_direct(pr, out);
    }
    out.push(' ');
    if let Some(marker) = list_marker {
        let _ = write!(out, "{{\\listtext\\f0 {marker}\\tab}}");
    }
}

fn emit_rtf_ppr_direct(pr: &OoxmlElement, out: &mut String) {
    if let Some(jc) = find_wml_child(pr, "jc").and_then(|e| e.wml_attr("val")) {
        let code = match jc.trim() {
            "center" => "\\qc",
            "right" | "end" => "\\qr",
            "both" => "\\qj",
            _ => "\\ql",
        };
        out.push_str(code);
    }
    if let Some(ind) = find_wml_child(pr, "ind") {
        if let Some(l) = ind
            .wml_attr("left")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\li{l}");
        }
        if let Some(r) = ind
            .wml_attr("right")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\ri{r}");
        }
        if let Some(f) = ind
            .wml_attr("firstLine")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\fi{f}");
        } else if let Some(h) = ind
            .wml_attr("hanging")
            .and_then(|s| s.trim().parse::<i32>().ok())
        {
            let _ = write!(out, "\\fi-{}", h.abs());
        }
    }
    if let Some(sp) = find_wml_child(pr, "spacing") {
        if let Some(b) = sp
            .wml_attr("before")
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            let _ = write!(out, "\\sb{b}");
        }
        if let Some(a) = sp
            .wml_attr("after")
            .and_then(|s| s.trim().parse::<u32>().ok())
        {
            let _ = write!(out, "\\sa{a}");
        }
    }
    if find_wml_child(pr, "pageBreakBefore").is_some() {
        out.push_str("\\pagebb");
    }
}

fn resolve_outline_lvl(p_pr: Option<&OoxmlElement>, chain: &[StyleDefinition]) -> Option<u8> {
    if let Some(val) = p_pr
        .and_then(|p| find_wml_child(p, "outlineLvl"))
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.trim().parse::<u8>().ok())
        .filter(|&l| l < 9)
    {
        return Some(val);
    }
    for def in chain {
        if let Some(prop) = def.p_pr.iter().find(|p| p.local_name == "outlineLvl")
            && let Some(val) = prop.attributes.get("val")
            && let Ok(lvl) = val.trim().parse::<u8>()
            && lvl < 9
        {
            return Some(lvl);
        }
    }
    for def in chain {
        if let Some(lvl) = heading_level_from_style_name(&def.style_id)
            .or_else(|| heading_level_from_style_name(&def.name))
        {
            return Some(lvl - 1);
        }
    }
    None
}

fn resolve_num_pr(p_pr: Option<&OoxmlElement>, chain: &[StyleDefinition]) -> Option<(String, u8)> {
    if let Some(np) = p_pr.and_then(|p| find_wml_child(p, "numPr")) {
        let num_id = find_wml_child(np, "numId")
            .and_then(|e| e.wml_attr("val"))
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "0")?;
        let ilvl = find_wml_child(np, "ilvl")
            .and_then(|e| e.wml_attr("val"))
            .and_then(|v| v.trim().parse::<u8>().ok())
            .unwrap_or(0)
            .min(MAX_RTF_LIST_LEVEL);
        return Some((num_id.to_owned(), ilvl));
    }
    for def in chain {
        if let Some(prop) = def.p_pr.iter().find(|p| p.local_name == "numId")
            && let Some(num_id) = prop.attributes.get("val").map(String::as_str)
            && !num_id.is_empty()
            && num_id != "0"
        {
            let ilvl = def
                .p_pr
                .iter()
                .find(|p| p.local_name == "ilvl")
                .and_then(|p| p.attributes.get("val"))
                .and_then(|v| v.trim().parse::<u8>().ok())
                .unwrap_or(0)
                .min(MAX_RTF_LIST_LEVEL);
            return Some((num_id.to_owned(), ilvl));
        }
    }
    None
}

fn emit_rtf_inline_children(
    children: &[OoxmlNode],
    depth: usize,
    owner_part: &PartId,
    base_run: &RtfRunProps,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    for node in children {
        cat.cancel.check()?;
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_elem(elem) || elem.is_wml("pPr") {
            continue;
        }
        if elem.kind == NodeKind::Run || elem.is_wml("r") {
            emit_rtf_run(elem, owner_part, base_run, cat, out)?;
        } else if elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink") {
            emit_rtf_hyperlink(elem, depth + 1, owner_part, base_run, cat, out)?;
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                emit_rtf_inline_children(
                    &content.children,
                    depth + 1,
                    owner_part,
                    base_run,
                    cat,
                    out,
                )?;
            }
        } else if is_inserted_wrapper(elem) || elem.is_wml("fldSimple") {
            emit_rtf_inline_children(&elem.children, depth + 1, owner_part, base_run, cat, out)?;
        }
    }
    Ok(())
}

fn emit_rtf_hyperlink(
    link: &OoxmlElement,
    depth: usize,
    owner_part: &PartId,
    base_run: &RtfRunProps,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let url = link
        .attr(&XmlNamespace::Rels, "id")
        .and_then(|rid| {
            cat.pkg
                .relationships()
                .for_owner(Some(owner_part))
                .iter()
                .find(|r| r.id == rid && r.rel_type == REL_TYPE_HYPERLINK)
        })
        .and_then(|r| sanitize_hyperlink_url(&r.raw_target));

    if let Some(safe_url) = url {
        out.push_str("{\\field{\\*\\fldinst{HYPERLINK \"");
        push_rtf_escaped_text(&safe_url, out);
        out.push_str("\"}}{\\fldrslt{");
        emit_rtf_inline_children(&link.children, depth, owner_part, base_run, cat, out)?;
        out.push_str("}}}");
    } else {
        emit_rtf_inline_children(&link.children, depth, owner_part, base_run, cat, out)?;
    }
    Ok(())
}

fn emit_rtf_run(
    run: &OoxmlElement,
    owner_part: &PartId,
    base_run: &RtfRunProps,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let mut props = base_run.clone();
    if let Some(r_pr) = find_wml_child(run, "rPr") {
        if let Some(rs) = find_wml_child(r_pr, "rStyle").and_then(|e| e.wml_attr("val")) {
            let chain = cat.resolve_style_chain(rs);
            for def in chain.iter().rev() {
                apply_props_to_rtf_run(&def.r_pr, cat, &mut props);
            }
        }
        apply_rpr_elem_to_rtf_run(r_pr, cat, &mut props);
    }

    out.push('{');
    write_rtf_run_flags(&props, out);

    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("rPr") || is_deleted_elem(ce) {
            continue;
        }
        if ce.is_wml("t") {
            for txt_node in &ce.children {
                if let Some(t) = txt_node.as_text() {
                    push_rtf_escaped_text(&t.value, out);
                }
            }
        } else if ce.is_wml("tab") {
            out.push_str("\\tab ");
        } else if ce.is_wml("br") || ce.is_wml("cr") {
            if ce.wml_attr("type") == Some("page") {
                out.push_str("\\page ");
            } else {
                out.push_str("\\line ");
            }
        } else if ce.is_wml("noBreakHyphen") {
            out.push_str("\\_");
        } else if ce.is_wml("softHyphen") {
            out.push_str("\\-");
        } else if ce.is_wml("footnoteReference")
            && let Some(id) = ce.wml_attr("id")
        {
            emit_rtf_footnote_ref(id, cat, out)?;
        } else if ce.is_wml("drawing") {
            emit_rtf_drawing_pict(ce, owner_part, cat, out);
        }
    }
    out.push('}');
    Ok(())
}

fn write_rtf_run_flags(props: &RtfRunProps, out: &mut String) {
    let mut has_flag = false;
    if let Some(f) = props.font_idx {
        let _ = write!(out, "\\f{f}");
        has_flag = true;
    }
    if let Some(fs) = props.fs_half_pt {
        let _ = write!(out, "\\fs{fs}");
        has_flag = true;
    }
    if props.bold {
        out.push_str("\\b");
        has_flag = true;
    }
    if props.italic {
        out.push_str("\\i");
        has_flag = true;
    }
    if props.underline {
        out.push_str("\\ul");
        has_flag = true;
    }
    if props.strike {
        out.push_str("\\strike");
        has_flag = true;
    }
    if let Some(va) = props.vert_align {
        out.push_str(match va {
            RtfVertAlign::Superscript => "\\super",
            RtfVertAlign::Subscript => "\\sub",
        });
        has_flag = true;
    }
    if let Some(cf) = props.cf_idx {
        let _ = write!(out, "\\cf{cf}");
        has_flag = true;
    }
    if let Some(hl) = props.highlight_idx {
        let _ = write!(out, "\\highlight{hl}");
        has_flag = true;
    }
    if has_flag {
        out.push(' ');
    }
}

fn emit_rtf_footnote_ref(
    id: &str,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let Some(&fn_elem) = cat.footnotes.get(id) else {
        return Ok(());
    };
    let owner_part = cat
        .footnotes_part_id
        .unwrap_or_else(|| cat.pkg.main_part_id());
    // `\plain` stops the reference run's formatting from leaking into the note;
    // each note paragraph then writes its own `\pard` properties and runs.
    out.push_str("{\\super\\chftn}{\\footnote\\pard\\plain{\\super\\chftn}");
    let paras: Vec<&OoxmlElement> = fn_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(std::sync::Arc::as_ref)
        .filter(|e| e.is_wml("p"))
        .collect();
    for (idx, p) in paras.iter().enumerate() {
        if idx > 0 {
            out.push_str("\\par ");
        }
        emit_rtf_paragraph_in(p, false, owner_part, cat, out)?;
    }
    out.push('}');
    Ok(())
}

fn emit_rtf_drawing_pict(
    drawing: &OoxmlElement,
    owner_part: &PartId,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) {
    let Some(rid) = find_blip_embed_rid(drawing, 0) else {
        return;
    };
    let Some(rel) = cat
        .pkg
        .relationships()
        .for_owner(Some(owner_part))
        .iter()
        .find(|r| {
            r.id == rid && r.rel_type == REL_TYPE_IMAGE && r.target_mode == TargetMode::Internal
        })
    else {
        return;
    };
    let target = rel
        .resolved_target
        .clone()
        .or_else(|| resolve_internal_target(Some(owner_part), &rel.raw_target).ok());
    let Some(part_id) = target else {
        return;
    };
    let Some(raw) = find_raw_part_bytes(cat.pkg, &part_id) else {
        return;
    };
    let blip_cmd = if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        "\\pngblip"
    } else if raw.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "\\jpegblip"
    } else {
        push_rtf_warning(
            cat.warnings,
            ImportWarningKind::Loss,
            Some(part_id.as_str()),
            "omitted non-PNG/JPEG image during RTF export",
        );
        return;
    };

    let (cx_twips, cy_twips) = find_drawing_extent_twips(drawing, raw);
    let _ = writeln!(
        out,
        "{{\\pict{blip_cmd}\\picwgoal{cx_twips}\\pichgoal{cy_twips}"
    );
    for (idx, b) in raw.iter().enumerate() {
        if idx > 0 && idx % 32 == 0 {
            out.push('\n');
        }
        let _ = write!(out, "{b:02x}");
    }
    out.push('}');
}

fn emit_rtf_table(
    tbl: &OoxmlElement,
    depth: usize,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let grid_widths: Vec<i32> = find_wml_child(tbl, "tblGrid")
        .map(|grid| {
            grid.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|c| c.is_wml("gridCol"))
                .filter_map(|c| c.wml_attr("w").and_then(|s| s.trim().parse::<i32>().ok()))
                .collect()
        })
        .unwrap_or_default();

    for node in &tbl.children {
        cat.cancel.check()?;
        let Some(tr) = node.as_element() else {
            continue;
        };
        if !tr.is_wml("tr") || is_deleted_elem(tr) {
            continue;
        }
        let cells: Vec<&OoxmlElement> = tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(std::sync::Arc::as_ref)
            .filter(|c| c.is_wml("tc"))
            .collect();
        if cells.is_empty() {
            continue;
        }
        out.push_str("\\trowd\\trgaph108");
        if find_wml_child(tr, "trPr")
            .and_then(|p| find_wml_child(p, "tblHeader"))
            .is_some()
        {
            out.push_str("\\trhdr");
        }
        let mut cum_x = 0i32;
        for (idx, tc) in cells.iter().enumerate() {
            let tc_pr = find_wml_child(tc, "tcPr");
            if let Some(vm) = tc_pr.and_then(|p| find_wml_child(p, "vMerge")) {
                if vm.wml_attr("val") == Some("restart") {
                    out.push_str("\\clvmgf");
                } else {
                    out.push_str("\\clvmrg");
                }
            }
            let w = tc_pr
                .and_then(|p| find_wml_child(p, "tcW"))
                .and_then(|cw| cw.wml_attr("w"))
                .and_then(|s| s.trim().parse::<i32>().ok())
                .filter(|&v| v > 0)
                .or_else(|| grid_widths.get(idx).copied())
                .unwrap_or(2_400);
            cum_x = cum_x.saturating_add(w);
            let _ = write!(out, "\\cellx{cum_x}");
        }
        out.push('\n');

        for tc in cells {
            let paras: Vec<&OoxmlElement> = tc
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .map(std::sync::Arc::as_ref)
                .filter(|c| c.is_wml("p"))
                .collect();
            if paras.is_empty() {
                out.push_str("\\pard\\intbl\\cell\n");
            } else {
                for (pidx, p) in paras.iter().enumerate() {
                    emit_rtf_paragraph(p, true, cat, out)?;
                    let trailing_empty = pidx + 1 == paras.len()
                        && paras.len() > 1
                        && !para_has_rtf_inline_content(p, 0);
                    if pidx + 1 < paras.len() || trailing_empty {
                        out.push_str("\\par ");
                    }
                }
                out.push_str("\\cell\n");
            }
        }
        out.push_str("\\row\n");
    }
    Ok(())
}

/// Returns `true` if `elem` contains any non-deleted inline content that RTF
/// export emits as inline AST nodes (so an empty trailing cell paragraph is
/// distinguished from a `\par` immediately before `\cell`).
fn para_has_rtf_inline_content(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_WALK_DEPTH {
        return false;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_deleted_elem(ce) || ce.is_wml("pPr") || ce.is_wml("rPr") {
            continue;
        }
        if ce.is_wml("t") {
            if ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_text)
                .any(|t| !t.value.is_empty())
            {
                return true;
            }
        } else if ce.is_wml("tab")
            || ce.is_wml("br")
            || ce.is_wml("cr")
            || ce.is_wml("noBreakHyphen")
            || ce.is_wml("softHyphen")
            || ce.is_wml("footnoteReference")
            || ce.is_wml("drawing")
            || para_has_rtf_inline_content(ce, depth + 1)
        {
            return true;
        }
    }
    false
}

fn push_rtf_escaped_text(text: &str, out: &mut String) {
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\t' => out.push_str("\\tab "),
            '\n' => out.push_str("\\line "),
            '\r' => {}
            c if c.is_ascii() && !c.is_ascii_control() => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for &mut unit in c.encode_utf16(&mut buf) {
                    let signed = unit as i16;
                    let _ = write!(out, "\\u{signed}?");
                }
            }
        }
    }
}

fn apply_props_to_rtf_run(
    props: &[OoxmlProperty],
    cat: &mut RtfExportCatalog<'_>,
    out: &mut RtfRunProps,
) {
    for prop in props {
        let val = prop.attributes.get("val").map(String::as_str);
        match prop.local_name.as_str() {
            "b" => out.bold = wml_flag_on(val),
            "i" => out.italic = wml_flag_on(val),
            "strike" | "dstrike" => out.strike = wml_flag_on(val),
            "u" => out.underline = val.is_some_and(|v| !matches!(v.trim(), "none" | "0" | "false")),
            "sz" => {
                out.fs_half_pt = val.and_then(|v| v.trim().parse::<u32>().ok());
            }
            "rFonts" => {
                if let Some(f) = prop.attributes.get("ascii") {
                    out.font_idx = Some(cat.register_font(f) as i32);
                }
            }
            "color" => {
                if let Some(v) = val {
                    out.cf_idx = cat.register_color(v);
                }
            }
            "vertAlign" => {
                out.vert_align = match val.map(str::trim) {
                    Some("superscript") => Some(RtfVertAlign::Superscript),
                    Some("subscript") => Some(RtfVertAlign::Subscript),
                    _ => None,
                };
            }
            _ => {}
        }
    }
}

fn apply_rpr_elem_to_rtf_run(
    r_pr: &OoxmlElement,
    cat: &mut RtfExportCatalog<'_>,
    out: &mut RtfRunProps,
) {
    for child in &r_pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        let val = ce.wml_attr("val");
        match ce.local_name.as_ref() {
            "b" => out.bold = wml_flag_on(val),
            "i" => out.italic = wml_flag_on(val),
            "strike" | "dstrike" => out.strike = wml_flag_on(val),
            "u" => out.underline = val.is_some_and(|v| !matches!(v.trim(), "none" | "0" | "false")),
            "sz" => out.fs_half_pt = val.and_then(|v| v.trim().parse::<u32>().ok()),
            "rFonts" => {
                if let Some(f) = ce.wml_attr("ascii").or_else(|| ce.wml_attr("hAnsi")) {
                    out.font_idx = Some(cat.register_font(f) as i32);
                }
            }
            "color" => {
                if let Some(hex) = resolve_color_from_elem(ce, "val", &cat.theme) {
                    out.cf_idx = cat.register_color(&hex);
                }
            }
            "shd" => {
                if let Some(hex) = resolve_color_from_elem(ce, "fill", &cat.theme) {
                    out.highlight_idx = cat.register_color(&hex);
                }
            }
            "highlight" => {
                if let Some(name) = val
                    && let Some(hex) = highlight_name_to_hex(name)
                {
                    out.highlight_idx = cat.register_color(hex);
                }
            }
            "vertAlign" => {
                out.vert_align = match val.map(str::trim) {
                    Some("superscript") => Some(RtfVertAlign::Superscript),
                    Some("subscript") => Some(RtfVertAlign::Subscript),
                    _ => None,
                };
            }
            _ => {}
        }
    }
}

fn wml_flag_on(val: Option<&str>) -> bool {
    match val {
        None => true,
        Some(v) => !matches!(v.trim(), "0" | "false" | "off"),
    }
}

fn index_footnotes(pkg: &OoxmlPackage) -> (Option<&PartId>, BTreeMap<String, &OoxmlElement>) {
    let mut map = BTreeMap::new();
    let Some(part) = find_related_part(pkg, REL_TYPE_FOOTNOTES, "word/footnotes.xml") else {
        return (None, map);
    };
    for child in &part.root.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("footnote")
            && let Some(id) = el.wml_attr("id")
        {
            let ty = el.wml_attr("type").unwrap_or("normal");
            if id != "-1" && id != "0" && ty == "normal" {
                map.insert(id.to_owned(), el.as_ref());
            }
        }
    }
    (Some(&part.part_id), map)
}

fn find_related_part<'a>(
    pkg: &'a OoxmlPackage,
    rel_type: &str,
    fallback: &str,
) -> Option<&'a rocx_store::OoxmlPart> {
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
        {
            return Some(part);
        }
    }
    PartId::new(fallback).ok().and_then(|id| pkg.part(&id))
}

fn find_raw_part_bytes<'a>(pkg: &'a OoxmlPackage, part_id: &PartId) -> Option<&'a [u8]> {
    if let Some(b) = pkg.raw_part(part_id) {
        return Some(b);
    }
    let key = part_name_key(part_id.as_str());
    pkg.raw_parts()
        .iter()
        .find(|(k, _)| part_name_key(k.as_str()) == key)
        .map(|(_, b)| b.as_slice())
}

fn find_blip_embed_rid(elem: &OoxmlElement, depth: usize) -> Option<&str> {
    if depth > 16 {
        return None;
    }
    if elem.namespace == XmlNamespace::DrawingMl && elem.local_name.as_ref() == "blip" {
        return elem.attr(&XmlNamespace::Rels, "embed");
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(rid) = find_blip_embed_rid(ce, depth + 1)
        {
            return Some(rid);
        }
    }
    None
}

fn find_drawing_extent_twips(drawing: &OoxmlElement, raw_img: &[u8]) -> (i64, i64) {
    if let Some(ext) = find_extent_elem(drawing, 0)
        && let (Some(cx), Some(cy)) = (
            ext.attr(&XmlNamespace::None, "cx")
                .and_then(|s| s.parse::<i64>().ok()),
            ext.attr(&XmlNamespace::None, "cy")
                .and_then(|s| s.parse::<i64>().ok()),
        )
        && cx > 0
        && cy > 0
    {
        return (
            ((cx + EMU_PER_TWIP / 2) / EMU_PER_TWIP).max(1),
            ((cy + EMU_PER_TWIP / 2) / EMU_PER_TWIP).max(1),
        );
    }
    if let Ok(decoded) = decode_raster_image(raw_img) {
        return (
            (i64::from(decoded.width_px) * 15).max(1),
            (i64::from(decoded.height_px) * 15).max(1),
        );
    }
    (1_440, 1_440)
}

fn find_extent_elem(elem: &OoxmlElement, depth: usize) -> Option<&OoxmlElement> {
    if depth > 8 {
        return None;
    }
    if elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "extent" {
        return Some(elem);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_extent_elem(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(std::sync::Arc::as_ref)
}

fn resolve_color_from_elem(
    elem: &OoxmlElement,
    attr: &str,
    theme: &ThemeCatalog,
) -> Option<String> {
    if let Some(raw) = elem.wml_attr(attr)
        && let Some(hex) = normalize_hex_rgb(raw)
    {
        return Some(hex);
    }
    if let Some(theme_key) = elem.wml_attr("themeColor") {
        return theme
            .resolve_color_with_modifiers(
                theme_key,
                elem.wml_attr("themeTint"),
                elem.wml_attr("themeShade"),
            )
            .map(|rgb| format!("{:02X}{:02X}{:02X}", rgb.r, rgb.g, rgb.b));
    }
    None
}

fn normalize_hex_rgb(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() == 6 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Some(trimmed.to_ascii_uppercase());
    }
    None
}

fn highlight_name_to_hex(name: &str) -> Option<&'static str> {
    match name.trim().to_ascii_lowercase().as_str() {
        "yellow" => Some("FFFF00"),
        "green" => Some("00FF00"),
        "cyan" => Some("00FFFF"),
        "magenta" => Some("FF00FF"),
        "blue" => Some("0000FF"),
        "red" => Some("FF0000"),
        "darkblue" => Some("000080"),
        "darkcyan" => Some("008080"),
        "darkgreen" => Some("008000"),
        "darkmagenta" => Some("800080"),
        "darkred" => Some("800000"),
        "darkyellow" => Some("808000"),
        "darkgray" => Some("808080"),
        "lightgray" => Some("C0C0C0"),
        "black" => Some("000000"),
        _ => None,
    }
}

fn is_deleted_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom | NodeKind::DeletedText
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "del" | "moveFrom" | "delText"))
}

fn is_inserted_wrapper(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "ins" | "moveTo" | "customXml" | "smartTag"
        ))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, DRAWINGML_NS, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, PIC_NS, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, TreePackageStore,
        WML_NS, WP_NS, ops::find_element_in_part, project_final_paragraph_text,
        write_zip_deterministic,
    };

    use super::{RtfCodec, export_document_to_rtf, import_rtf_to_package};
    use crate::limits::{MAX_RTF_BYTES, MAX_RTF_NESTING_DEPTH};
    use crate::{
        CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions,
        FormatId, ImportOptions, IoError,
    };

    const TINY_PNG_BYTES: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    fn export_ctx(package: &OoxmlPackage) -> ExportContext<'_> {
        ExportContext {
            package,
            layout: None,
            fonts: None,
        }
    }

    fn png_hex() -> String {
        let mut s = String::with_capacity(TINY_PNG_BYTES.len() * 2);
        for b in TINY_PNG_BYTES {
            use std::fmt::Write as _;
            let _ = write!(s, "{b:02x}");
        }
        s
    }

    fn collect_para_texts(pkg: &OoxmlPackage) -> Vec<String> {
        let store = TreePackageStore::new(pkg.clone());
        store
            .body()
            .index()
            .paragraphs()
            .iter()
            .filter_map(|pid| find_element_in_part(pkg.main_part(), *pid))
            .map(project_final_paragraph_text)
            .collect()
    }

    fn assert_rich_rtf_package_content(pkg: &OoxmlPackage, check_rels: bool) {
        let para_texts = collect_para_texts(pkg);
        assert!(
            para_texts
                .iter()
                .any(|t| t.contains("Caf\u{00E9}") && t.contains('\u{1F600}')),
            "expected decoded unicode and emoji in {para_texts:?}"
        );
        for expected in ["Bullet one", "Nested bullet", "Numbered item", "Visit Rocx"] {
            assert!(
                para_texts.iter().any(|t| t.contains(expected)),
                "missing `{expected}` in {para_texts:?}"
            );
        }
        assert!(
            !para_texts
                .iter()
                .any(|t| t.contains("ignored_payload") || t.contains("HYPERLINK")),
            "ignorable destinations must not leak into body text: {para_texts:?}"
        );
        if check_rels {
            assert!(
                pkg.relationships()
                    .all()
                    .any(|r| r.rel_type == REL_TYPE_HYPERLINK
                        && r.raw_target == "https://example.com/docs")
            );
            assert!(
                pkg.relationships()
                    .all()
                    .any(|r| r.rel_type == REL_TYPE_IMAGE)
            );
            assert!(
                pkg.parts()
                    .keys()
                    .any(|p| p.as_str() == "word/footnotes.xml")
            );
        }
        assert!(
            pkg.raw_parts()
                .keys()
                .any(|p| p.as_str().starts_with("word/media/"))
        );
    }

    #[test]
    fn txt_and_rtf_round_trip_unicode_formatting_tables_and_lists() {
        assert_eq!(DocumentImporter::format(&RtfCodec), FormatId::Rtf);
        assert_eq!(DocumentExporter::format(&RtfCodec), FormatId::Rtf);
        assert!(DocumentImporter::is_lossy(&RtfCodec));
        assert!(DocumentExporter::is_lossy(&RtfCodec));

        let hex_img = png_hex();
        let rtf = format!(
            r#"{{\rtf1\ansi\ansicpg1252\deff0
{{\fonttbl{{\f0\fnil Calibri;}}{{\f1\fmodern Courier New;}}}}
{{\colortbl ;\red31\green78\blue121;\red255\green255\blue0;}}
{{\info{{\title Demo Title}}{{\author Alice}}}}
{{\*\datastore ignored_payload}}
{{\*\xmlnstbl{{\xmlns1 http://example.com}}}}
{{\*\listtable
{{\list\listtemplateid1\listsimple0{{\listlevel\levelnfc23\leveljc0\levelfollow0{{\leveltext\'01\u8226 ?;}}{{\levelnumbers;}}\fi-360\li720}}{{\listlevel\levelnfc23\leveljc0\levelfollow0{{\leveltext\'01o;}}{{\levelnumbers;}}\fi-360\li1440}}\listid1}}
{{\list\listtemplateid2\listsimple0{{\listlevel\levelnfc0\leveljc0\levelfollow0{{\leveltext\'02\'00.;}}{{\levelnumbers\'01;}}\fi-360\li720}}\listid2}}
}}
{{\*\listoverridetable{{\listoverride\listid1\listoverridecount0\ls1}}{{\listoverride\listid2\listoverridecount0\ls2}}}}
\pard\qc\b\i\ul\cf1\highlight2\fs28 Caf\u233? \u-10179?\u-8704? \'93hi\'94 \b0\i0\ul0\cf0\highlight0\fs22 normal\par
\pard\ls1\ilvl0{{\listtext\f0 \u8226?\tab}}Bullet one\par
\pard\ls1\ilvl1{{\listtext\f0 o\tab}}Nested bullet\par
\pard\ls2\ilvl0{{\listtext\f0 1.\tab}}Numbered item\par
\pard{{\field{{\*\fldinst HYPERLINK "https://example.com/docs"}}{{\fldrslt Visit Rocx}}}}\par
\pard See note{{\super\chftn}}{{\footnote\pard\plain Footnote body}}\par
\trowd\cellx2400\cellx4800\pard\intbl Cell A\cell Cell B\cell\row
\pard{{\pict\pngblip\picw1\pich1\picwgoal300\pichgoal300 {hex_img}}}\par
}}"#
        );

        let imported = import_rtf_to_package(rtf.as_bytes(), &ImportOptions::default())
            .expect("import rich rtf");
        assert_eq!(imported.format, FormatId::Rtf);
        assert!(imported.lossy_source);
        imported
            .package
            .validate_invariants()
            .expect("valid imported rtf package");
        assert_rich_rtf_package_content(&imported.package, true);

        let exported =
            export_document_to_rtf(&export_ctx(&imported.package), &ExportOptions::default())
                .expect("export rtf");
        assert_eq!(exported.format, FormatId::Rtf);
        let rtf_str = std::str::from_utf8(&exported.bytes).expect("ascii/utf8 rtf");
        for needle in [
            r"{\rtf1\ansi\ansicpg1252\deff0",
            r"{\fonttbl",
            r"{\colortbl",
            r"{\info",
            r"\u233?",
            r"\u-10179?\u-8704?",
            r"\trowd",
            r"\cell",
            r"\row",
            r"\pngblip",
            "HYPERLINK",
            r"{\footnote",
            r"\listhybrid",
            r"\levelnfc0\levelnfcn0",
            r"{\levelnumbers\'01;}",
        ] {
            assert!(rtf_str.contains(needle), "exported RTF missing `{needle}`");
        }
        assert_eq!(
            rtf_str.matches(r"\levelnfc0\levelnfcn0").count(),
            3,
            "ordered list should emit decimal format at levels 0, 3, and 6 without bullet glyphs"
        );
        let ordered_list_line = rtf_str
            .lines()
            .find(|l| l.contains(r"\levelnfc0\levelnfcn0"))
            .expect("ordered list entry");
        assert!(
            !ordered_list_line.contains(r"\u8226"),
            "ordered RTF list definition must not contain bullet \\u8226"
        );
        assert_eq!(ordered_list_line.matches(r"\listlevel").count(), 9);

        let reimported = import_rtf_to_package(&exported.bytes, &ImportOptions::default())
            .expect("reimport exported rtf");
        assert_rich_rtf_package_content(&reimported.package, true);
    }

    #[test]
    fn rtf_decodes_literal_and_mixed_multibyte_runs_on_first_import() {
        for (input, expected) in [
            (r"{\rtf1\ansi\ansicpg65001 Café}".as_bytes(), "Café"),
            (
                b"{\\rtf1\\ansi\\ansicpg65001 Caf\xc3\\'a9}".as_slice(),
                "Café",
            ),
            (b"{\\rtf1\\ansi\\ansicpg949 \xc7\xd1\xb1\xdb}", "한글"),
            (b"{\\rtf1\\ansi\\ansicpg949 \\'c7\xd1\\'b1\xdb}", "한글"),
            (
                b"{\\rtf1\\ansi{\\fonttbl{\\f0\\fcharset129 Batang;}}\\f0 \xc7\xd1}",
                "한",
            ),
            (b"{\\rtf1\\ansi\\ansicpg65001 \xc3{\\b X}\xa9}", "�X�"),
            (b"{\\rtf1\\ansi\\ansicpg1252 Caf\xe9}", "Café"),
        ] {
            let result = import_rtf_to_package(input, &ImportOptions::default()).unwrap();
            assert_eq!(collect_para_texts(&result.package), vec![expected]);
        }
    }

    #[test]
    fn rtf_literal_queue_handles_ascii_trails_and_enforces_the_text_budget() {
        let input = b"{\\rtf1\\ansi\\ansicpg949 \x81A\\u65?}";
        let parsed = import_rtf_to_package(input, &ImportOptions::default()).unwrap();
        assert_eq!(collect_para_texts(&parsed.package), vec!["갂A"]);

        let mut options = ImportOptions::default();
        options.limits.max_text_chars = 1;
        let over = b"{\\rtf1\\ansi\\ansicpg65001 \xc3\xa9\xc3\xa9\xc3\xa9}";
        assert!(matches!(
            import_rtf_to_package(over, &options),
            Err(IoError::LimitExceeded(_))
        ));
    }

    #[test]
    fn rtf_supports_utf8_codepage_styles_indents_spacing_and_special_escapes() {
        let utf8_rtf = br"{\rtf1\ansi\ansicpg65001\deff0 {\stylesheet{\s1 heading 1;}}\pard\s1 Heading\par\pard\ql\li360\ri180\fi-180\sb120\sa80\pagebb\strike\super x\nosupersub\sub y\nosupersub \emdash\endash\lquote\rquote\ldblquote\rdblquote\bullet\~\_\\\tab\{\}\line\par}";
        let imported =
            import_rtf_to_package(utf8_rtf, &ImportOptions::default()).expect("import styled rtf");
        let texts = collect_para_texts(&imported.package);
        assert_eq!(texts[0], "Heading");
        assert!(texts[1].contains('\u{2014}') && texts[1].contains('\t'));

        let exported =
            export_document_to_rtf(&export_ctx(&imported.package), &ExportOptions::default())
                .expect("export styled rtf");
        let s = std::str::from_utf8(&exported.bytes).expect("utf-8");
        assert!(s.contains("\\outlinelevel0"));
        assert!(s.contains("\\li360"));
        assert!(s.contains("\\strike"));
        assert!(s.contains("\\super"));
        assert!(s.contains("\\sub"));

        let cpg_rtf = br"{\rtf1\ansi\ansicpg65001\deff0 Caf\'c3\'a9}";
        let cpg_pkg = import_rtf_to_package(cpg_rtf, &ImportOptions::default())
            .expect("ansicpg65001")
            .package;
        assert_eq!(collect_para_texts(&cpg_pkg), vec!["Caf\u{00E9}"]);

        let cp949_rtf = br"{\rtf1\ansi\ansicpg949\deff0 \'c7\'d1\'b1\'db}";
        let cp949_pkg = import_rtf_to_package(cp949_rtf, &ImportOptions::default())
            .expect("ansicpg949")
            .package;
        assert_eq!(collect_para_texts(&cp949_pkg), vec!["한글"]);

        let fcharset_rtf =
            br"{\rtf1\ansi\deff0 {\fonttbl{\f0\fcharset129 Batang;}}\f0 \'c7\'d1\'b1\'db}";
        let fcharset_pkg = import_rtf_to_package(fcharset_rtf, &ImportOptions::default())
            .expect("fcharset129")
            .package;
        assert_eq!(collect_para_texts(&fcharset_pkg), vec!["한글"]);
    }

    #[test]
    fn rtf_handles_legacy_pntext_bin_pict_unsupported_blip_and_destination_bounds() {
        let legacy_rtf = br"{\rtf1\ansi {\*\pn\pnlvlblt}\pard{\pntext\f0 *\tab}Legacy Bullet\par{\pict\emfblip aabb}\par{\pict\pngblip\bin4 \x89PNG}\par}";
        let res = import_rtf_to_package(legacy_rtf, &ImportOptions::default())
            .expect("legacy pntext and emfblip handled safely");
        assert!(
            collect_para_texts(&res.package)
                .iter()
                .any(|t| t == "Legacy Bullet")
        );
        assert!(!res.warnings.is_empty());

        let mut many_dest = String::from(r"{\rtf1\ansi ");
        for _ in 0..(crate::limits::MAX_RTF_DESTINATIONS + 5) {
            many_dest.push_str(r"{\*\x}");
        }
        many_dest.push('}');
        assert!(matches!(
            import_rtf_to_package(many_dest.as_bytes(), &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));
    }

    #[test]
    fn rtf_and_txt_reject_hostile_nesting_oversized_and_truncated_pict() {
        let depth = MAX_RTF_NESTING_DEPTH + 2;
        let mut deep_rtf = String::from(r"{\rtf1\ansi ");
        for _ in 0..depth {
            deep_rtf.push_str(r"{\*");
        }
        deep_rtf.push_str("boom");
        for _ in 0..depth {
            deep_rtf.push('}');
        }
        deep_rtf.push('}');
        let err = import_rtf_to_package(deep_rtf.as_bytes(), &ImportOptions::default())
            .expect_err("deep RTF nesting must fail");
        assert!(matches!(err, IoError::LimitExceeded(_) | IoError::Rtf(_)));

        let mut oversized = vec![b' '; MAX_RTF_BYTES + 1];
        oversized[..6].copy_from_slice(br"{\rtf1");
        assert!(matches!(
            import_rtf_to_package(&oversized, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        let truncated_pict_rtf =
            br#"{\rtf1\ansi {\pict\pngblip\picwgoal100\pichgoal100 89504e470}\par Safe text}"#;
        let pict_res = import_rtf_to_package(truncated_pict_rtf, &ImportOptions::default())
            .expect("truncated pict should degrade with warning instead of crashing");
        assert!(
            !pict_res.warnings.is_empty(),
            "truncated pict must emit a diagnostic warning"
        );
        let store = TreePackageStore::new(pict_res.package.clone());
        let texts: Vec<String> = store
            .body()
            .index()
            .paragraphs()
            .iter()
            .filter_map(|pid| find_element_in_part(pict_res.package.main_part(), *pid))
            .map(project_final_paragraph_text)
            .collect();
        assert!(texts.iter().any(|t| t.contains("Safe text")));

        let unpaired_rtf = br"{\rtf1\ansi Bad:\u-10179?end}";
        let unpaired_res = import_rtf_to_package(unpaired_rtf, &ImportOptions::default())
            .expect("unpaired surrogate should replace with U+FFFD");
        assert!(!unpaired_res.warnings.is_empty());
        let u_store = TreePackageStore::new(unpaired_res.package.clone());
        let u_texts: Vec<String> = u_store
            .body()
            .index()
            .paragraphs()
            .iter()
            .filter_map(|pid| find_element_in_part(unpaired_res.package.main_part(), *pid))
            .map(project_final_paragraph_text)
            .collect();
        assert!(u_texts.iter().any(|t| t == "Bad:\u{FFFD}end"));

        // Unsafe hyperlink stripped with warning
        let unsafe_link_rtf =
            br#"{\rtf1\ansi {\field{\*\fldinst HYPERLINK "javascript:alert(1)"}{\fldrslt Click}}}"#;
        let link_res = import_rtf_to_package(unsafe_link_rtf, &ImportOptions::default())
            .expect("unsafe link stripped safely");
        assert!(!link_res.warnings.is_empty());
        assert!(
            !link_res
                .package
                .relationships()
                .all()
                .any(|r| r.rel_type == REL_TYPE_HYPERLINK)
        );

        assert!(matches!(
            import_rtf_to_package(b"not an rtf document", &ImportOptions::default()),
            Err(IoError::Rtf(_))
        ));

        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            import_rtf_to_package(
                br"{\rtf1\ansi hi}",
                &ImportOptions {
                    cancel,
                    ..ImportOptions::default()
                }
            )
            .unwrap_err(),
            IoError::Cancelled
        );
    }

    #[test]
    fn rtf_handles_multibyte_utf8_in_hyperlink_field_instruction_without_panic() {
        let rtf = br"{\rtf1\ansi {\field{\*\fldinst \u233?\u233?\u233?\u233?\u233?}{\fldrslt utf8_safe}}}";
        let res = import_rtf_to_package(rtf, &ImportOptions::default())
            .expect("multi-byte UTF-8 fldinst must not panic");
        let texts = collect_para_texts(&res.package);
        assert!(texts.iter().any(|t| t == "utf8_safe"), "got {texts:?}");
        assert!(
            !res.package
                .relationships()
                .all()
                .any(|r| r.rel_type == REL_TYPE_HYPERLINK)
        );
    }

    #[test]
    fn rtf_ignorable_groups_starting_with_hex_or_control_symbol_do_not_leak() {
        let rtf = br"{\rtf1\ansi Visible{\*\'41hidden}{\*\~hidden2}{\*\\hidden3}{\*\{hidden4}{\*\'e9\'e9}End}";
        let res = import_rtf_to_package(rtf, &ImportOptions::default())
            .expect("ignorable hex/symbol groups must parse cleanly");
        let texts = collect_para_texts(&res.package);
        assert_eq!(texts, vec!["VisibleEnd".to_owned()]);
    }

    #[test]
    fn rtf_rejects_pathological_par_and_tab_counts_upfront() {
        let tight = ImportOptions {
            limits: ResourceLimits {
                max_xml_nodes: 32,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        };
        let mut many_pars = String::from(r"{\rtf1\ansi ");
        for _ in 0..40 {
            many_pars.push_str(r"\par");
        }
        many_pars.push('}');
        let par_err = import_rtf_to_package(many_pars.as_bytes(), &tight)
            .expect_err("pathological \\par stream must trip upfront node limit");
        assert!(
            matches!(par_err, IoError::LimitExceeded(ref m) if m.contains("RTF node count")),
            "expected upfront RtfParser node limit, got {par_err:?}"
        );

        let mut many_tabs = String::from(r"{\rtf1\ansi ");
        for _ in 0..40 {
            many_tabs.push_str(r"\tab");
        }
        many_tabs.push('}');
        let tab_err = import_rtf_to_package(many_tabs.as_bytes(), &tight)
            .expect_err("pathological \\tab stream must trip upfront node limit");
        assert!(
            matches!(tab_err, IoError::LimitExceeded(ref m) if m.contains("RTF node count")),
            "expected upfront RtfParser node limit, got {tab_err:?}"
        );
    }

    #[test]
    fn rtf_export_preserves_footnote_hyperlinks_and_images() {
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
        );
        let fn_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rFnLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org/footnote" TargetMode="External"/><Relationship Id="rFnImg" Type="{REL_TYPE_IMAGE}" Target="media/fn_icon.png"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:r><w:t>Body text</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let fn_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:hyperlink r:id="rFnLink"><w:r><w:t>Footnote Link</w:t></w:r></w:hyperlink><w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><wp:inline><wp:extent cx="9525" cy="9525"/><wp:docPr id="1" name="FnPic"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="FnPic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rFnImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="9525" cy="9525"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let styles_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
        );
        let settings_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
        );
        let entries: Vec<(String, &[u8])> = vec![
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            (
                "word/_rels/footnotes.xml.rels".to_owned(),
                fn_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/footnotes.xml".to_owned(), fn_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/media/fn_icon.png".to_owned(), TINY_PNG_BYTES),
        ];
        let zip = write_zip_deterministic(&entries).expect("write footnote media zip");
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("parse footnote media pkg");

        let artifact = export_document_to_rtf(&export_ctx(&pkg), &ExportOptions::default())
            .expect("export rtf with footnote link and image");
        let rtf_str = std::str::from_utf8(&artifact.bytes).expect("utf-8 rtf");
        assert!(
            rtf_str.contains(r#"HYPERLINK "https://example.org/footnote""#),
            "expected footnote hyperlink in exported RTF: {rtf_str}"
        );
        assert!(
            rtf_str.contains(r"\pngblip"),
            "expected footnote image in exported RTF: {rtf_str}"
        );
    }

    #[test]
    fn rtf_clamped_picture_preserves_twip_aligned_extents_across_round_trip() {
        let hex = png_hex();
        let rtf =
            format!(r"{{\rtf1\ansi\pard{{\pict\pngblip\picwgoal10635\pichgoal1050 {hex}}}\par}}");
        let first = import_rtf_to_package(rtf.as_bytes(), &ImportOptions::default())
            .expect("import oversized pict");
        let exported =
            export_document_to_rtf(&export_ctx(&first.package), &ExportOptions::default())
                .expect("export oversized pict");
        let reloaded = import_rtf_to_package(&exported.bytes, &ImportOptions::default())
            .expect("reload oversized pict");

        let d1 = rocx_store::semantic_digest(&first.package);
        let d2 = rocx_store::semantic_digest(&reloaded.package);
        let diffs = rocx_store::diff_semantic_digests(&d1, &d2);
        assert!(
            diffs.is_empty(),
            "expected identical extents, got {diffs:?}"
        );
    }

    #[test]
    fn rtf_tabs_and_literal_tab_bytes_preserve_run_properties() {
        let rtf = b"{\\rtf1\\ansi{\\fonttbl{\\f0 Arial;}}\\pard\\f0\\fs20\t\\b\\fs24 Bold\\tab\\b0\\fs20 Tail\\par}";
        let first = import_rtf_to_package(rtf, &ImportOptions::default()).expect("import tabs");
        let exported =
            export_document_to_rtf(&export_ctx(&first.package), &ExportOptions::default())
                .expect("export tabs");
        let reloaded =
            import_rtf_to_package(&exported.bytes, &ImportOptions::default()).expect("reload tabs");

        let d1 = rocx_store::semantic_digest(&first.package);
        let d2 = rocx_store::semantic_digest(&reloaded.package);
        let diffs = rocx_store::diff_semantic_digests(&d1, &d2);
        assert!(
            diffs.is_empty(),
            "expected identical tab run props, got {diffs:?}"
        );

        let doc_story = d1
            .stories
            .iter()
            .find(|s| s.part_name == "word/document.xml")
            .expect("document story");
        assert!(
            doc_story.paragraphs[0].run_properties.len() == 4
                && doc_story.paragraphs[0].run_properties[0]
                    .iter()
                    .any(|p| p == "sz(val=20)")
                && doc_story.paragraphs[0].run_properties[2]
                    .iter()
                    .any(|p| p == "b"),
            "expected preserved run properties on tab runs: {:?}",
            doc_story.paragraphs[0].run_properties
        );
    }

    #[test]
    fn rtf_table_vertical_merge_trailing_trowd_and_empty_cell_para_round_trip() {
        let rtf = concat!(
            r"{\rtf1\ansi",
            r"\trowd\clvmgf\cellx2400\cellx4800\pard\intbl Top\par\par\cell\pard\intbl Right\cell\row",
            r"\pard\intbl Bottom\cell\pard\intbl Next{\footnote\pard\plain Note}\cell\trowd\clvmrg\cellx2400\cellx4800\row",
            r"\pard After\par}",
        );
        let first =
            import_rtf_to_package(rtf.as_bytes(), &ImportOptions::default()).expect("import table");
        let exported =
            export_document_to_rtf(&export_ctx(&first.package), &ExportOptions::default())
                .expect("export table");
        let rtf_str = std::str::from_utf8(&exported.bytes).expect("utf-8 rtf");
        assert!(rtf_str.contains(r"\clvmgf"), "missing \\clvmgf: {rtf_str}");
        assert!(rtf_str.contains(r"\clvmrg"), "missing \\clvmrg: {rtf_str}");

        let reloaded = import_rtf_to_package(&exported.bytes, &ImportOptions::default())
            .expect("reload table");
        let d1 = rocx_store::semantic_digest(&first.package);
        let d2 = rocx_store::semantic_digest(&reloaded.package);
        let diffs = rocx_store::diff_semantic_digests(&d1, &d2);
        assert!(
            diffs.is_empty(),
            "expected table round-trip match, got {diffs:?}"
        );
        assert_eq!(
            collect_para_texts(&reloaded.package),
            vec!["Top", "", "Right", "Bottom", "Next\u{FFFC}", "After"]
        );
    }

    #[test]
    fn rtf_non_table_paragraph_flushes_unclosed_cell_in_stream_order() {
        let rtf = concat!(
            r"{\rtf1\ansi",
            r"\trowd\cellx2400\cellx4800\pard\intbl 1\cell\pard\intbl First{\footnote\pard\plain FnOne}\par",
            r"\pard Body{\footnote\pard\plain FnTwo}\par",
            r"\pard\intbl Second\cell\trowd\cellx2400\cellx4800\row}",
        );
        let first = import_rtf_to_package(rtf.as_bytes(), &ImportOptions::default())
            .expect("import unclosed cell");
        let exported =
            export_document_to_rtf(&export_ctx(&first.package), &ExportOptions::default())
                .expect("export unclosed cell");
        let reloaded = import_rtf_to_package(&exported.bytes, &ImportOptions::default())
            .expect("reload unclosed cell");

        let d1 = rocx_store::semantic_digest(&first.package);
        let d2 = rocx_store::semantic_digest(&reloaded.package);
        let diffs = rocx_store::diff_semantic_digests(&d1, &d2);
        assert!(
            diffs.is_empty(),
            "expected footnote order preserved, got {diffs:?}"
        );
        assert_eq!(
            collect_para_texts(&reloaded.package),
            vec!["1", "First\u{FFFC}", "Body\u{FFFC}", "Second", ""]
        );
    }
}
