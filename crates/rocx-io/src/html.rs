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

/// Decodes UTF-8 HTML5/XHTML `bytes` into a validated canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], [`IoError::Html`], or
/// [`IoError::Store`].
pub fn import_html_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let ast = parse_xhtml_fragment(
        bytes,
        &opts.limits,
        &opts.cancel,
        &mut warnings,
        &mut |_| Ok(None),
    )?;
    opts.cancel.check()?;

    let zip_bytes = build_ooxml_zip_from_html_ast(&ast)?;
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
        format: FormatId::Html,
        warnings: warnings.into_warnings(),
        lossy_source: true,
    })
}

/// Exports the canonical package in `ctx` into self-contained HTML5 bytes.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], or [`IoError::Html`].
pub fn export_document_to_html(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    opts.cancel.check()?;
    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let bundle = export_package_to_html_bundle(ctx.package, false, &opts.cancel, &mut warnings)?;

    let html = render_standalone_html5(&bundle)?;
    let bytes = html.into_bytes();
    check_html_size_limit(bytes.len(), &opts.limits)?;

    Ok(ExportArtifact {
        bytes,
        format: FormatId::Html,
        warnings: warnings.into_warnings(),
        diagnostics: rocx_contracts::FidelityDiagnostics::new(),
        sidecar_media: Vec::new(),
    })
}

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

pub(crate) fn parse_xhtml_fragment(
    bytes: &[u8],
    limits: &ResourceLimits,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
    resolve_relative_image: &mut dyn FnMut(&str) -> Result<Option<HtmlResolvedImage>, IoError>,
) -> Result<HtmlDocAst, IoError> {
    let mut budget = HtmlParseBudget::default();
    parse_xhtml_fragment_with_budget(
        bytes,
        limits,
        &mut budget,
        cancel,
        warnings,
        resolve_relative_image,
    )
}

pub(crate) fn parse_xhtml_fragment_with_budget(
    bytes: &[u8],
    limits: &ResourceLimits,
    budget: &mut HtmlParseBudget,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
    resolve_relative_image: &mut dyn FnMut(&str) -> Result<Option<HtmlResolvedImage>, IoError>,
) -> Result<HtmlDocAst, IoError> {
    cancel.check()?;
    check_html_size_limit(bytes.len(), limits)?;
    budget.raw_bytes = budget.raw_bytes.saturating_add(bytes.len());
    if budget.raw_bytes > limits.max_package_bytes {
        return Err(IoError::LimitExceeded(format!(
            "aggregate HTML size {} bytes exceeds max_package_bytes {}",
            budget.raw_bytes, limits.max_package_bytes
        )));
    }

    let decoded = decode_html_bytes(bytes, warnings);
    let text = decoded.as_ref();
    let char_count = text.chars().count();
    budget.text_chars = budget.text_chars.saturating_add(char_count);
    if budget.text_chars > limits.max_text_chars {
        return Err(IoError::LimitExceeded(format!(
            "HTML text length {} chars exceeds max_text_chars {}",
            budget.text_chars, limits.max_text_chars
        )));
    }

    let root = build_dom_tree(text, limits, &mut budget.nodes, cancel, warnings)?;
    cancel.check()?;

    convert_dom_to_ast(
        &root,
        limits,
        budget,
        cancel,
        warnings,
        resolve_relative_image,
    )
}

/// Returns `true` when `bytes` is valid UTF-8, carries a UTF-8/UTF-16 BOM or BOM-less UTF-16
/// pattern, declares an HTML/XML charset in a bounded prefix, or decodes plausibly as HTML.
#[must_use]
pub(crate) fn is_plausible_html_bytes(bytes: &[u8]) -> bool {
    if Encoding::for_bom(bytes).is_some()
        || crate::txt::sniff_utf16_without_bom(bytes).is_some()
        || std::str::from_utf8(bytes).is_ok()
    {
        return true;
    }
    let meta_prefix = &bytes[..bytes.len().min(HTML_META_PRESCAN_BYTES)];
    if extract_html_meta_charset(meta_prefix).is_some() {
        return true;
    }
    let prefix = &bytes[..bytes.len().min(HTML_CHARSET_DETECT_BYTES)];
    let enc = crate::txt::detect_legacy_encoding_from_prefix(bytes);
    let (decoded, had_errors) = enc.decode_without_bom_handling(prefix);
    let has_ascii_text = prefix
        .iter()
        .any(|&b| matches!(b, 0x09 | 0x0A | 0x0D | 0x20..=0x7E));
    decoded.contains('<') || (!had_errors && has_ascii_text)
}

fn decode_html_bytes<'a>(bytes: &'a [u8], warnings: &mut WarningCollector) -> Cow<'a, str> {
    if let Some((enc, _)) = Encoding::for_bom(bytes) {
        let (decoded, _, had_errors) = enc.decode(bytes);
        if enc != encoding_rs::UTF_8 || had_errors {
            push_html_warning(
                warnings,
                ImportWarningKind::Repair,
                format!("decoded {} HTML input via BOM", enc.name()),
            );
        }
        return decoded;
    }
    if let Some(le) = crate::txt::sniff_utf16_without_bom(bytes) {
        let enc = if le {
            encoding_rs::UTF_16LE
        } else {
            encoding_rs::UTF_16BE
        };
        let (decoded, _) = enc.decode_without_bom_handling(bytes);
        push_html_warning(
            warnings,
            ImportWarningKind::Repair,
            format!("decoded {} HTML input without BOM", enc.name()),
        );
        return decoded;
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return Cow::Borrowed(utf8.strip_prefix('\u{FEFF}').unwrap_or(utf8));
    }
    let meta_prefix = &bytes[..bytes.len().min(HTML_META_PRESCAN_BYTES)];
    let detect_prefix = &bytes[..bytes.len().min(HTML_CHARSET_DETECT_BYTES)];
    let enc = match extract_html_meta_charset(meta_prefix) {
        Some(declared) if declared == encoding_rs::UTF_8 => {
            if utf8_looks_misleading(detect_prefix) {
                crate::txt::detect_legacy_encoding_from_prefix(bytes)
            } else {
                declared
            }
        }
        Some(declared) => declared,
        None => crate::txt::detect_legacy_encoding_from_prefix(bytes),
    };
    let (decoded, had_errors) = enc.decode_without_bom_handling(bytes);
    let msg = if had_errors {
        format!(
            "decoded {} HTML input with replacement characters",
            enc.name()
        )
    } else {
        format!("decoded legacy {} HTML input to UTF-8", enc.name())
    };
    push_html_warning(warnings, ImportWarningKind::Repair, msg);
    decoded
}

fn utf8_looks_misleading(prefix: &[u8]) -> bool {
    let non_ascii = prefix.iter().filter(|&&b| b >= 0x80).count();
    if non_ascii == 0 {
        return false;
    }
    let (decoded, had_errors) = encoding_rs::UTF_8.decode_without_bom_handling(prefix);
    if !had_errors {
        return false;
    }
    let replacements = decoded.chars().filter(|&c| c == '\u{FFFD}').count();
    replacements.saturating_mul(4) > non_ascii
}

fn extract_html_meta_charset(prefix: &[u8]) -> Option<&'static Encoding> {
    let mut i = 0usize;
    while i < prefix.len() {
        if prefix[i..].starts_with(b"<?xml")
            && let Some(end) = prefix[i..].iter().position(|&b| b == b'>')
        {
            if let Some(enc) = find_charset_attr_in_tag(&prefix[i..i + end], b"encoding") {
                return Some(enc);
            }
            i += end + 1;
            continue;
        }
        if prefix[i] == b'<'
            && prefix
                .get(i + 1..i + 5)
                .is_some_and(|w| w.eq_ignore_ascii_case(b"meta"))
            && prefix
                .get(i + 5)
                .is_some_and(|b| b.is_ascii_whitespace() || *b == b'/')
            && let Some(end) = prefix[i..].iter().position(|&b| b == b'>')
        {
            let tag = &prefix[i..i + end];
            if let Some(enc) =
                find_charset_attr_in_tag(tag, b"charset").or_else(|| find_content_type_charset(tag))
            {
                return Some(enc);
            }
            i += end + 1;
            continue;
        }
        i += 1;
    }
    None
}

fn find_charset_attr_in_tag(tag: &[u8], key: &[u8]) -> Option<&'static Encoding> {
    let mut i = 0usize;
    while i + key.len() < tag.len() {
        if tag[i..i + key.len()].eq_ignore_ascii_case(key)
            && (i == 0 || !tag[i - 1].is_ascii_alphanumeric())
        {
            let mut j = i + key.len();
            while j < tag.len() && tag[j].is_ascii_whitespace() {
                j += 1;
            }
            if tag.get(j) == Some(&b'=') {
                j += 1;
                while j < tag.len() && tag[j].is_ascii_whitespace() {
                    j += 1;
                }
                let val = read_attr_value_slice(&tag[j..]);
                if let Some(enc) = Encoding::for_label(val) {
                    return Some(enc);
                }
            }
        }
        i += 1;
    }
    None
}

fn find_content_type_charset(tag: &[u8]) -> Option<&'static Encoding> {
    let mut i = 0usize;
    while i + 7 < tag.len() {
        if tag[i..i + 7].eq_ignore_ascii_case(b"charset") {
            let mut j = i + 7;
            while j < tag.len() && tag[j].is_ascii_whitespace() {
                j += 1;
            }
            if tag.get(j) == Some(&b'=') {
                j += 1;
                while j < tag.len() && tag[j].is_ascii_whitespace() {
                    j += 1;
                }
                let val = read_charset_token(&tag[j..]);
                if let Some(enc) = Encoding::for_label(val) {
                    return Some(enc);
                }
            }
        }
        i += 1;
    }
    None
}

fn read_attr_value_slice(slice: &[u8]) -> &[u8] {
    if let Some(&q @ (b'"' | b'\'')) = slice.first() {
        let rest = &slice[1..];
        let end = rest.iter().position(|&b| b == q).unwrap_or(rest.len());
        return rest[..end].trim_ascii();
    }
    let end = slice
        .iter()
        .position(|b| b.is_ascii_whitespace() || *b == b'>' || *b == b'/')
        .unwrap_or(slice.len());
    slice[..end].trim_ascii()
}

fn read_charset_token(slice: &[u8]) -> &[u8] {
    let s = if let Some(&q @ (b'"' | b'\'')) = slice.first() {
        let rest = &slice[1..];
        let end = rest.iter().position(|&b| b == q).unwrap_or(rest.len());
        &rest[..end]
    } else {
        slice
    };
    let end = s
        .iter()
        .position(|&b| b.is_ascii_whitespace() || matches!(b, b';' | b'"' | b'\'' | b'>' | b'/'))
        .unwrap_or(s.len());
    s[..end].trim_ascii()
}

fn check_html_size_limit(len: usize, limits: &ResourceLimits) -> Result<(), IoError> {
    let cap = MAX_HTML_BYTES
        .min(limits.max_part_bytes)
        .min(limits.max_package_bytes);
    if len > cap {
        return Err(IoError::LimitExceeded(format!(
            "HTML size {len} bytes exceeds limit {cap}"
        )));
    }
    Ok(())
}

fn push_html_warning(
    warnings: &mut WarningCollector,
    kind: ImportWarningKind,
    msg: impl Into<String>,
) {
    warnings.push(ImportWarning {
        kind,
        part: Some("word/document.xml".to_owned()),
        message: msg.into(),
    });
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

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

enum DecodedEntity {
    Char(char),
    Str(&'static str),
}

fn push_decoded_entity(out: &mut String, ent: DecodedEntity) {
    match ent {
        DecodedEntity::Char(c) => out.push(c),
        DecodedEntity::Str(s) => out.push_str(s),
    }
}

fn decode_single_entity(name: &str) -> Option<DecodedEntity> {
    if let Some(num) = name.strip_prefix('#') {
        let code = if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
            u32::from_str_radix(hex, 16).ok()?
        } else {
            num.parse::<u32>().ok()?
        };
        if code == 0 || code > 0x10_FFFF {
            return Some(DecodedEntity::Char('\u{FFFD}'));
        }
        return Some(DecodedEntity::Char(
            char::from_u32(code).unwrap_or('\u{FFFD}'),
        ));
    }
    let s = match name {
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
        "bull" => "\u{2022}",
        "middot" => "\u{00B7}",
        "deg" => "\u{00B0}",
        "times" => "\u{00D7}",
        "divide" => "\u{00F7}",
        "plusmn" => "\u{00B1}",
        "laquo" => "\u{00AB}",
        "raquo" => "\u{00BB}",
        "sect" => "\u{00A7}",
        "para" => "\u{00B6}",
        "euro" => "\u{20AC}",
        "pound" => "\u{00A3}",
        "yen" => "\u{00A5}",
        "cent" => "\u{00A2}",
        "larr" => "\u{2190}",
        "uarr" => "\u{2191}",
        "rarr" => "\u{2192}",
        "darr" => "\u{2193}",
        "harr" => "\u{2194}",
        "le" => "\u{2264}",
        "ge" => "\u{2265}",
        "ne" => "\u{2260}",
        "asymp" => "\u{2248}",
        _ => return None,
    };
    Some(DecodedEntity::Str(s))
}

fn decode_html_entities(raw: &str) -> String {
    if !raw.contains('&') {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let search_len = rest.len().min(34);
        if let Some(semi) = rest.as_bytes()[..search_len]
            .iter()
            .position(|&b| b == b';')
            && semi > 1
            && semi <= 32
            && let Some(ent) = decode_single_entity(&rest[1..semi])
        {
            push_decoded_entity(&mut out, ent);
            rest = &rest[semi + 1..];
            continue;
        }
        out.push('&');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

fn build_dom_tree(
    src: &str,
    limits: &ResourceLimits,
    node_count: &mut usize,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
) -> Result<DomElem, IoError> {
    let max_nodes = MAX_HTML_NODES.min(limits.max_xml_nodes);
    let max_depth = MAX_HTML_DEPTH.min(limits.max_xml_depth).max(1);
    let mut tokenizer = HtmlTokenizer::new(src);
    let mut stack: Vec<DomElem> = vec![DomElem {
        tag: "__root__".to_owned(),
        attrs: BTreeMap::new(),
        children: Vec::new(),
    }];

    while let Some(tok) = tokenizer.next_token() {
        cancel.check()?;
        match tok {
            HtmlToken::StartTag {
                name,
                attrs,
                self_closing,
            } => {
                if name == "script" || name == "style" {
                    if name == "script" {
                        push_html_warning(
                            warnings,
                            ImportWarningKind::Loss,
                            "stripped disallowed <script> element",
                        );
                    }
                    continue;
                }
                charge_dom_node(node_count, max_nodes)?;
                apply_implicit_closes(&mut stack, &name);
                if stack.len() > max_depth {
                    return Err(IoError::LimitExceeded(format!(
                        "HTML nesting depth {} exceeds limit {max_depth}",
                        stack.len()
                    )));
                }
                let sanitized_attrs = sanitize_tag_attrs(&name, attrs, warnings);
                let is_void = self_closing || is_html_void_element(&name);
                let elem = DomElem {
                    tag: name,
                    attrs: sanitized_attrs,
                    children: Vec::new(),
                };
                if is_void {
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(DomNode::Element(elem));
                    }
                } else {
                    stack.push(elem);
                }
            }
            HtmlToken::EndTag { name } => {
                if !matches!(name.as_str(), "script" | "style") {
                    pop_matching_tag(&mut stack, &name);
                }
            }
            HtmlToken::Text(text) | HtmlToken::Cdata(text) => {
                if text.is_empty() {
                    continue;
                }
                charge_dom_node(node_count, max_nodes)?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(DomNode::Text(text));
                }
            }
        }
    }

    while stack.len() > 1 {
        if let Some(elem) = stack.pop()
            && let Some(parent) = stack.last_mut()
        {
            parent.children.push(DomNode::Element(elem));
        }
    }
    Ok(stack.pop().unwrap_or_else(|| DomElem {
        tag: "__root__".to_owned(),
        attrs: BTreeMap::new(),
        children: Vec::new(),
    }))
}

fn charge_dom_node(count: &mut usize, max_nodes: usize) -> Result<(), IoError> {
    *count = count.saturating_add(1);
    if *count > max_nodes {
        return Err(IoError::LimitExceeded(format!(
            "HTML DOM node count {} exceeds limit {max_nodes}",
            *count
        )));
    }
    Ok(())
}

fn sanitize_tag_attrs(
    tag: &str,
    attrs: BTreeMap<String, String>,
    warnings: &mut WarningCollector,
) -> BTreeMap<String, String> {
    let mut clean = BTreeMap::new();
    for (k, v) in attrs {
        if is_event_handler_attr(&k) || matches!(k.as_str(), "srcdoc" | "formaction") {
            push_html_warning(
                warnings,
                ImportWarningKind::Loss,
                format!("stripped unsafe `{k}` attribute on <{tag}>"),
            );
            continue;
        }
        clean.insert(k, v);
    }
    clean
}

fn is_event_handler_attr(name: &str) -> bool {
    name.len() >= 3 && name.starts_with("on")
}

fn is_html_void_element(tag: &str) -> bool {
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

fn is_heading_tag(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn apply_implicit_closes(stack: &mut Vec<DomElem>, next_tag: &str) {
    let closes_p = matches!(
        next_tag,
        "p" | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "ul"
            | "ol"
            | "dl"
            | "dt"
            | "dd"
            | "blockquote"
            | "pre"
            | "hr"
            | "table"
            | "div"
            | "section"
            | "article"
            | "aside"
            | "header"
            | "footer"
    );
    if closes_p {
        pop_until_any(
            stack,
            &["p"],
            &[
                "body",
                "div",
                "section",
                "article",
                "aside",
                "header",
                "footer",
                "blockquote",
                "td",
                "th",
                "li",
                "table",
                "dt",
                "dd",
            ],
        );
    }
    if next_tag == "a" {
        pop_until_any(stack, &["a"], &["td", "th", "table", "body"]);
    }
    if is_heading_tag(next_tag) && stack.last().is_some_and(|e| is_heading_tag(&e.tag)) {
        pop_one_into_parent(stack);
    }
    if next_tag == "li" {
        pop_until_any(stack, &["li"], &["ul", "ol"]);
    } else if matches!(next_tag, "dt" | "dd") {
        pop_until_any(stack, &["dt", "dd"], &["dl"]);
    } else if next_tag == "option" {
        pop_until_any(stack, &["option"], &["select", "optgroup"]);
    } else if next_tag == "optgroup" {
        pop_until_any(stack, &["option", "optgroup"], &["select"]);
    } else if matches!(next_tag, "td" | "th") {
        pop_until_any(stack, &["td", "th"], &["tr", "table"]);
    } else if next_tag == "tr" {
        pop_until_any(stack, &["tr"], &["thead", "tbody", "tfoot", "table"]);
    } else if matches!(next_tag, "thead" | "tbody" | "tfoot") {
        pop_until_any(stack, &["thead", "tbody", "tfoot"], &["table"]);
    }
}

fn pop_until_any(stack: &mut Vec<DomElem>, targets: &[&str], barriers: &[&str]) {
    let Some(idx) = stack
        .iter()
        .rposition(|e| targets.contains(&e.tag.as_str()) || barriers.contains(&e.tag.as_str()))
    else {
        return;
    };
    if idx == 0 || barriers.contains(&stack[idx].tag.as_str()) {
        return;
    }
    while stack.len() > idx {
        pop_one_into_parent(stack);
    }
}

fn pop_matching_tag(stack: &mut Vec<DomElem>, target: &str) {
    let stop_at_table = target != "table";
    for idx in (1..stack.len()).rev() {
        if stack[idx].tag == target {
            while stack.len() > idx {
                pop_one_into_parent(stack);
            }
            return;
        }
        if stop_at_table && stack[idx].tag == "table" {
            return;
        }
    }
}

fn pop_one_into_parent(stack: &mut Vec<DomElem>) {
    if stack.len() <= 1 {
        return;
    }
    if let Some(elem) = stack.pop()
        && let Some(parent) = stack.last_mut()
    {
        parent.children.push(DomNode::Element(elem));
    }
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

fn convert_dom_to_ast(
    root: &DomElem,
    limits: &ResourceLimits,
    budget: &mut HtmlParseBudget,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
    resolve_relative_image: &mut dyn FnMut(&str) -> Result<Option<HtmlResolvedImage>, IoError>,
) -> Result<HtmlDocAst, IoError> {
    let mut ctx = AstBuildCtx::new(limits, budget, cancel, warnings, resolve_relative_image);
    let base_para = HtmlParaStyle::default();
    let base_run = HtmlRunStyle::default();
    walk_dom_children(&root.children, 0, &base_para, &base_run, &mut ctx)?;
    ctx.flush_para();
    Ok(ctx.ast)
}

fn walk_dom_children(
    nodes: &[DomNode],
    depth: usize,
    para_style: &HtmlParaStyle,
    run_style: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    if depth > MAX_HTML_DEPTH {
        return Ok(());
    }
    for node in nodes {
        ctx.cancel.check()?;
        match node {
            DomNode::Text(text) => {
                emit_dom_text(text, para_style, run_style, ctx);
            }
            DomNode::Element(elem) => {
                walk_dom_element(elem, depth + 1, para_style, run_style, ctx)?;
            }
        }
    }
    Ok(())
}

fn emit_dom_text(
    raw: &str,
    para_style: &HtmlParaStyle,
    run_style: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) {
    let clean = strip_invalid_xml_chars(raw);
    if clean.is_empty() {
        return;
    }
    if !ctx.in_pre && clean.trim().is_empty() {
        if let Some(p) = ctx.active_para.as_mut()
            && let Some(HtmlInline::Text { text, .. }) = p.inlines.last_mut()
            && !text.ends_with(' ')
        {
            text.push(' ');
        }
        return;
    }
    ctx.ensure_para(para_style);
    if ctx.in_pre {
        emit_preformatted_text(&clean, para_style, run_style, ctx);
        return;
    }
    let normalized = collapse_html_whitespace(&clean);
    if normalized.is_empty() {
        return;
    }
    if let Some(p) = ctx.active_para.as_mut() {
        let mut to_push = normalized.as_str();
        if p.inlines.is_empty() || ends_with_html_space(&p.inlines) {
            to_push = to_push.trim_start_matches(' ');
        }
        if !to_push.is_empty() {
            let owned = to_push.to_owned();
            push_text_inline(ctx, owned, run_style);
        }
    }
}

fn ends_with_html_space(inlines: &[HtmlInline]) -> bool {
    match inlines.last() {
        Some(HtmlInline::Text { text, .. }) => text.ends_with(' '),
        Some(HtmlInline::Break { .. }) => true,
        Some(HtmlInline::Hyperlink { inlines: inner, .. }) => ends_with_html_space(inner),
        _ => false,
    }
}

/// Appends `text` to the active paragraph, extending the previous text inline when it has the
/// same run style so that equally formatted adjacent text always forms a single run (as Word
/// coalesces them), independent of how the HTML source split it into nodes.
fn push_text_inline(ctx: &mut AstBuildCtx<'_>, text: String, style: &HtmlRunStyle) {
    let Some(p) = ctx.active_para.as_mut() else {
        return;
    };
    if let Some(HtmlInline::Text {
        text: last,
        style: last_style,
    }) = p.inlines.last_mut()
        && last_style == style
    {
        last.push_str(&text);
        return;
    }
    p.inlines.push(HtmlInline::Text {
        text,
        style: style.clone(),
    });
}

fn emit_preformatted_text(
    text: &str,
    para_style: &HtmlParaStyle,
    run_style: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) {
    let mut style = run_style.clone();
    if !para_style.code_block {
        style.monospace = true;
    }
    for (idx, line) in text.split('\n').enumerate() {
        if idx > 0
            && let Some(p) = ctx.active_para.as_mut()
        {
            p.inlines.push(HtmlInline::Break { page: false });
        }
        let clean_line = line.strip_suffix('\r').unwrap_or(line);
        if !clean_line.is_empty() {
            push_text_inline(ctx, clean_line.to_owned(), &style);
        }
    }
}

fn collapse_html_whitespace(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_ws = false;
    for ch in s.chars() {
        if ch.is_ascii_whitespace() {
            if !prev_ws {
                out.push(' ');
                prev_ws = true;
            }
        } else {
            out.push(ch);
            prev_ws = false;
        }
    }
    out
}

pub(crate) fn strip_invalid_xml_chars(s: &str) -> String {
    if is_valid_xml_text(s) {
        return s.to_owned();
    }
    s.chars()
        .filter(|&c| {
            matches!(
                c as u32,
                0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
            )
        })
        .collect()
}

pub(crate) fn escape_clean_xml(s: &str) -> Result<String, IoError> {
    if is_valid_xml_text(s) {
        Ok(escape_xml(s)?.into_owned())
    } else {
        Ok(escape_xml(&strip_invalid_xml_chars(s))?.into_owned())
    }
}

pub(crate) fn escape_clean_xml_attr(s: &str) -> Result<String, IoError> {
    if is_valid_xml_text(s) {
        Ok(escape_xml_attr(s)?.into_owned())
    } else {
        Ok(escape_xml_attr(&strip_invalid_xml_chars(s))?.into_owned())
    }
}

fn walk_dom_element(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    if depth > MAX_HTML_DEPTH {
        return Ok(());
    }
    if is_disallowed_embed_tag(&elem.tag) {
        push_html_warning(
            ctx.warnings,
            ImportWarningKind::Loss,
            format!("stripped disallowed <{}> element", elem.tag),
        );
        return Ok(());
    }
    match elem.tag.as_str() {
        "head" => extract_head_metadata(elem, ctx),
        "html" => {
            if let Some(lang) = elem
                .attrs
                .get("lang")
                .or_else(|| elem.attrs.get("xml:lang"))
                .map(|s| strip_invalid_xml_chars(s.trim()))
                .filter(|s| !s.is_empty())
            {
                ctx.ast.lang = Some(lang);
            }
            walk_dom_children(&elem.children, depth, parent_para, parent_run, ctx)
        }
        "svg" => walk_svg_images_only(elem, depth, parent_para, ctx),
        "style" | "meta" | "link" | "base" | "title" | "noscript" | "template" | "nav"
            if elem.attrs.get("epub:type").map(String::as_str) == Some("toc") =>
        {
            Ok(())
        }
        "title" => {
            if ctx.ast.title.is_none() {
                let t = collect_dom_text(elem, 0);
                let clean = strip_invalid_xml_chars(t.trim());
                if !clean.is_empty() {
                    ctx.ast.title = Some(clean);
                }
            }
            Ok(())
        }
        "style" | "meta" | "link" | "base" | "noscript" | "template" => Ok(()),
        "section" if is_footnotes_container(elem) => extract_footnotes_section(elem, depth, ctx),
        "aside" if elem.attrs.get("epub:type").map(String::as_str) == Some("footnote") => {
            extract_single_footnote_elem(elem, depth, ctx)
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            walk_heading_element(elem, depth, parent_para, parent_run, ctx)
        }
        "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "body" | "aside" => {
            walk_block_container(elem, depth, parent_para, parent_run, ctx)
        }
        "blockquote" => {
            ctx.flush_para();
            ctx.blockquote_depth = ctx.blockquote_depth.saturating_add(1);
            let res = walk_dom_children(&elem.children, depth, parent_para, parent_run, ctx);
            ctx.flush_para();
            ctx.blockquote_depth = ctx.blockquote_depth.saturating_sub(1);
            res
        }
        "pre" => {
            ctx.flush_para();
            let was_pre = ctx.in_pre;
            ctx.in_pre = true;
            let (mut next_para, next_run) = apply_element_styles(elem, parent_para, parent_run);
            next_para.code_block = true;
            if !has_block_child(&elem.children) {
                ctx.ensure_para(&next_para);
            }
            let res = walk_dom_children(&elem.children, depth, &next_para, &next_run, ctx);
            ctx.flush_para();
            ctx.in_pre = was_pre;
            res
        }
        "br" => {
            ctx.ensure_para(parent_para);
            if let Some(p) = ctx.active_para.as_mut() {
                p.inlines.push(HtmlInline::Break { page: false });
            }
            Ok(())
        }
        "hr" => {
            ctx.flush_para();
            let (mut p_style, _) = apply_element_styles(elem, parent_para, parent_run);
            p_style.code_block = false;
            ctx.push_block(HtmlBlock::Paragraph(HtmlPara {
                style: p_style,
                inlines: Vec::new(),
                is_hr: true,
            }));
            Ok(())
        }
        "ul" | "ol" => walk_list_container(elem, depth, parent_para, parent_run, ctx),
        "li" => walk_list_item(elem, depth, parent_para, parent_run, ctx),
        "table" => walk_table_element(elem, depth, ctx),
        "a" => walk_anchor_element(elem, depth, parent_para, parent_run, ctx),
        "img" => walk_image_element(elem, parent_para, parent_run, ctx),
        _ => walk_inline_element(elem, depth, parent_para, parent_run, ctx),
    }
}

fn is_disallowed_embed_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script" | "iframe" | "object" | "embed" | "applet" | "frame" | "frameset"
    )
}

fn is_footnotes_container(elem: &DomElem) -> bool {
    elem.attrs
        .get("epub:type")
        .is_some_and(|v| v.split_whitespace().any(|t| t == "footnotes"))
        || elem
            .attrs
            .get("class")
            .is_some_and(|c| c.split_whitespace().any(|t| t == "footnotes"))
}

fn extract_head_metadata(head: &DomElem, ctx: &mut AstBuildCtx<'_>) -> Result<(), IoError> {
    for node in &head.children {
        let DomNode::Element(ce) = node else {
            continue;
        };
        if ce.tag == "title" {
            let t = collect_dom_text(ce, 0);
            let clean = strip_invalid_xml_chars(t.trim());
            if !clean.is_empty() && ctx.ast.title.is_none() {
                ctx.ast.title = Some(clean);
            }
        } else if ce.tag == "meta"
            && ce
                .attrs
                .get("name")
                .is_some_and(|n| n.eq_ignore_ascii_case("author"))
            && let Some(content) = ce.attrs.get("content")
        {
            let clean = strip_invalid_xml_chars(content.trim());
            if !clean.is_empty() && ctx.ast.author.is_none() {
                ctx.ast.author = Some(clean);
            }
        }
    }
    Ok(())
}

fn collect_dom_text(elem: &DomElem, depth: usize) -> String {
    if depth > 32 {
        return String::new();
    }
    let mut out = String::new();
    for node in &elem.children {
        match node {
            DomNode::Text(t) => out.push_str(t),
            DomNode::Element(ce) => out.push_str(&collect_dom_text(ce, depth + 1)),
        }
    }
    out
}

fn walk_svg_images_only(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    if depth > MAX_HTML_DEPTH {
        return Ok(());
    }
    for child in &elem.children {
        let DomNode::Element(ce) = child else {
            continue;
        };
        if ce.tag == "script" {
            push_html_warning(
                ctx.warnings,
                ImportWarningKind::Loss,
                "stripped disallowed <script> inside <svg>",
            );
            continue;
        }
        if ce.tag == "image" {
            walk_image_element(ce, parent_para, &HtmlRunStyle::default(), ctx)?;
        } else {
            walk_svg_images_only(ce, depth + 1, parent_para, ctx)?;
        }
    }
    Ok(())
}

fn walk_heading_element(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.flush_para();
    let lvl = elem
        .tag
        .as_bytes()
        .get(1)
        .and_then(|b| b.checked_sub(b'1'))
        .unwrap_or(0)
        .min(5);
    let (mut p_style, r_style) = apply_element_styles(elem, parent_para, parent_run);
    p_style.outline_lvl = Some(lvl);
    ctx.ensure_para(&p_style);
    walk_dom_children(&elem.children, depth, &p_style, &r_style, ctx)?;
    ctx.flush_para();
    Ok(())
}

fn walk_block_container(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    let is_para = elem.tag == "p";
    let (p_style, r_style) = apply_element_styles(elem, parent_para, parent_run);
    if is_para || has_block_child(&elem.children) {
        ctx.flush_para();
        if is_para {
            ctx.ensure_para(&p_style);
        }
        walk_dom_children(&elem.children, depth, &p_style, &r_style, ctx)?;
        ctx.flush_para();
    } else {
        walk_dom_children(&elem.children, depth, &p_style, &r_style, ctx)?;
    }
    Ok(())
}

fn has_block_child(nodes: &[DomNode]) -> bool {
    nodes.iter().any(|n| match n {
        DomNode::Element(ce) => matches!(
            ce.tag.as_str(),
            "p" | "div"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "ul"
                | "ol"
                | "table"
                | "blockquote"
                | "pre"
                | "hr"
                | "section"
                | "article"
        ),
        DomNode::Text(_) => false,
    })
}

fn walk_list_container(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.flush_para();
    let ordered = elem.tag == "ol";
    let start = elem
        .attrs
        .get("start")
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(1);
    let level = u8::try_from(ctx.list_stack.len())
        .unwrap_or(MAX_WORD_LIST_LEVEL)
        .min(MAX_WORD_LIST_LEVEL);
    ctx.list_stack.push(ActiveHtmlList {
        num_id: None,
        ordered,
        start,
        level,
    });
    let res = walk_dom_children(&elem.children, depth, parent_para, parent_run, ctx);
    ctx.flush_para();
    ctx.list_stack.pop();
    res
}

fn walk_list_item(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.flush_para();
    ctx.pending_list_marker = ctx.list_stack.len().checked_sub(1);
    let (p_style, r_style) = apply_element_styles(elem, parent_para, parent_run);
    walk_dom_children(&elem.children, depth, &p_style, &r_style, ctx)?;
    ctx.flush_para();
    ctx.pending_list_marker = None;
    Ok(())
}

fn extract_footnotes_section(
    elem: &DomElem,
    depth: usize,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.flush_para();
    for child in &elem.children {
        let DomNode::Element(ce) = child else {
            continue;
        };
        if ce.tag == "ol" || ce.tag == "ul" {
            for li_node in &ce.children {
                if let DomNode::Element(li) = li_node
                    && li.tag == "li"
                {
                    extract_single_footnote_elem(li, depth + 1, ctx)?;
                }
            }
        } else if matches!(ce.tag.as_str(), "aside" | "p" | "div") {
            extract_single_footnote_elem(ce, depth + 1, ctx)?;
        }
    }
    Ok(())
}

fn extract_single_footnote_elem(
    elem: &DomElem,
    depth: usize,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    let Some(raw_id) = elem.attrs.get("id").map(|s| s.trim().to_owned()) else {
        return Ok(());
    };
    if raw_id.is_empty() {
        return Ok(());
    }
    let fn_id = ctx.alloc_footnote_id(&raw_id);
    ctx.flush_para();
    let prev = ctx.active_footnote_id.replace(fn_id);
    ctx.active_footnote_paras.clear();
    let base_p = HtmlParaStyle::default();
    let base_r = HtmlRunStyle::default();
    walk_dom_children(&elem.children, depth + 1, &base_p, &base_r, ctx)?;
    ctx.flush_para();
    let mut paras = std::mem::take(&mut ctx.active_footnote_paras);
    strip_footnote_backlinks(&mut paras);
    if paras.is_empty() {
        paras.push(HtmlPara::default());
    }
    ctx.ast.footnotes.insert(fn_id, paras);
    ctx.active_footnote_id = prev;
    Ok(())
}

fn strip_footnote_backlinks(paras: &mut [HtmlPara]) {
    let Some(last) = paras.last_mut() else {
        return;
    };
    if let Some(HtmlInline::Hyperlink { inlines, .. }) = last.inlines.last()
        && inlines.len() == 1
        && matches!(&inlines[0], HtmlInline::Text { text, .. } if text.trim() == "\u{21A9}")
    {
        last.inlines.pop();
    }
    if let Some(HtmlInline::Text { text, .. }) = last.inlines.last_mut() {
        let trimmed = text.trim_end();
        if trimmed.is_empty() {
            last.inlines.pop();
        } else if trimmed.len() != text.len() {
            *text = trimmed.to_owned();
        }
    }
}

fn walk_anchor_element(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    let (_, mut r_style) = apply_element_styles(elem, parent_para, parent_run);
    let raw_href = elem.attrs.get("href").map(String::as_str).unwrap_or("");
    let trimmed = raw_href.trim();
    if let Some(frag) = trimmed.strip_prefix('#') {
        if let Some(fn_id) = try_match_footnote_anchor(frag, ctx) {
            ctx.ensure_para(parent_para);
            if let Some(p) = ctx.active_para.as_mut() {
                p.inlines.push(HtmlInline::FootnoteRef { id: fn_id });
            }
            return Ok(());
        }
        if is_safe_fragment_id(frag) {
            return collect_hyperlink_children(
                elem,
                depth,
                HtmlLinkTarget::Anchor(frag.to_owned()),
                parent_para,
                &mut r_style,
                ctx,
            );
        }
    }
    if trimmed.is_empty() {
        return walk_dom_children(&elem.children, depth, parent_para, &r_style, ctx);
    }
    if let Some(safe_url) = sanitize_hyperlink_url(trimmed) {
        return collect_hyperlink_children(
            elem,
            depth,
            HtmlLinkTarget::External(safe_url),
            parent_para,
            &mut r_style,
            ctx,
        );
    }
    if !is_relative_non_script_href(trimmed) {
        push_html_warning(
            ctx.warnings,
            ImportWarningKind::Loss,
            "dropped unsafe hyperlink URL",
        );
    }
    walk_dom_children(&elem.children, depth, parent_para, &r_style, ctx)
}

fn try_match_footnote_anchor(frag: &str, ctx: &mut AstBuildCtx<'_>) -> Option<i32> {
    if frag.starts_with("fn-") || frag.starts_with("fn_") {
        return Some(ctx.alloc_footnote_id(frag));
    }
    None
}

fn is_safe_fragment_id(frag: &str) -> bool {
    !frag.is_empty()
        && frag.len() <= 128
        && frag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn is_relative_non_script_href(href: &str) -> bool {
    let no_ctrl: String = href.chars().filter(|c| !c.is_control()).collect();
    let lower = no_ctrl.trim().to_ascii_lowercase();
    !lower.contains(':') && !lower.starts_with("//")
}

fn collect_hyperlink_children(
    elem: &DomElem,
    depth: usize,
    target: HtmlLinkTarget,
    parent_para: &HtmlParaStyle,
    r_style: &mut HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.ensure_para(parent_para);
    if r_style.color_hex.is_none() {
        r_style.color_hex = Some("0563C1".to_owned());
    }
    r_style.underline = true;
    let saved = ctx.active_para.take();
    ctx.active_para = Some(HtmlPara::default());
    walk_dom_children(&elem.children, depth, parent_para, r_style, ctx)?;
    let collected = ctx
        .active_para
        .take()
        .map(|p| p.inlines)
        .unwrap_or_default();
    ctx.active_para = saved;
    if !collected.is_empty()
        && let Some(p) = ctx.active_para.as_mut()
    {
        p.inlines.push(HtmlInline::Hyperlink {
            target,
            inlines: collected,
        });
    }
    Ok(())
}

fn walk_image_element(
    elem: &DomElem,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.ensure_para(parent_para);
    let src = elem
        .attrs
        .get("src")
        .or_else(|| elem.attrs.get("xlink:href"))
        .or_else(|| elem.attrs.get("href"))
        .map(String::as_str)
        .unwrap_or("")
        .trim();
    let alt = elem
        .attrs
        .get("alt")
        .map(|s| strip_invalid_xml_chars(s.trim()))
        .unwrap_or_default();

    if let Some(asset) = try_resolve_image(elem, src, &alt, ctx)? {
        if let Some(p) = ctx.active_para.as_mut() {
            p.inlines.push(HtmlInline::Image(asset));
        }
        return Ok(());
    }

    push_html_warning(
        ctx.warnings,
        ImportWarningKind::Loss,
        "blocked or omitted remote/unsupported image reference",
    );
    let collapsed_alt = collapse_html_whitespace(&alt);
    let fallback = if collapsed_alt.is_empty() {
        "[image]".to_owned()
    } else {
        collapsed_alt
    };
    // The alt text stands in for the image, so it keeps the formatting (e.g. link styling) of
    // the surrounding inline content.
    push_text_inline(ctx, fallback, parent_run);
    Ok(())
}

fn try_resolve_image(
    elem: &DomElem,
    src: &str,
    alt: &str,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<Option<HtmlImageAsset>, IoError> {
    if src.is_empty() {
        return Ok(None);
    }
    let resolved = if src.len() >= 5 && src[..5].eq_ignore_ascii_case("data:") {
        decode_data_image_uri(src, ctx.limits)?
    } else if has_remote_or_unsafe_scheme(src) {
        None
    } else {
        (ctx.resolve_image)(src)?
    };
    let Some(img) = resolved else {
        return Ok(None);
    };
    if img.bytes.is_empty() || img.bytes.len() > MAX_IMAGE_BYTES {
        return Ok(None);
    }
    let Some((shared_bytes, width_px, height_px)) =
        charge_or_reuse_media(img.digest, img.bytes, ctx)
    else {
        return Ok(None);
    };
    let (cx_emu, cy_emu) = resolve_image_emu(elem, width_px, height_px);
    Ok(Some(HtmlImageAsset {
        ext: img.ext,
        mime: img.mime,
        bytes: shared_bytes,
        digest: img.digest,
        cx_emu,
        cy_emu,
        alt: alt.to_owned(),
    }))
}

fn charge_or_reuse_media(
    digest: [u8; 32],
    bytes: Arc<[u8]>,
    ctx: &mut AstBuildCtx<'_>,
) -> Option<(Arc<[u8]>, u32, u32)> {
    if let Some(cached) = ctx.budget.seen_media.get(&digest)
        && (Arc::ptr_eq(&cached.bytes, &bytes) || cached.bytes.as_ref() == bytes.as_ref())
    {
        return Some((Arc::clone(&cached.bytes), cached.width_px, cached.height_px));
    }
    let next_bytes = ctx.budget.media_bytes.saturating_add(bytes.len());
    if next_bytes > ctx.limits.max_memory_bytes || next_bytes > ctx.limits.max_package_bytes {
        return None;
    }
    let Ok(raster) = decode_raster_image(&bytes) else {
        return None;
    };
    ctx.budget.media_bytes = next_bytes;
    ctx.budget.seen_media.insert(
        digest,
        CachedHtmlMedia {
            bytes: Arc::clone(&bytes),
            width_px: raster.width_px,
            height_px: raster.height_px,
        },
    );
    Some((bytes, raster.width_px, raster.height_px))
}

fn has_remote_or_unsafe_scheme(src: &str) -> bool {
    let cleaned: String = src.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    trimmed.starts_with("//") || trimmed.contains(':')
}

fn decode_data_image_uri(
    uri: &str,
    limits: &ResourceLimits,
) -> Result<Option<HtmlResolvedImage>, IoError> {
    let Some(after_scheme) = uri.get(5..) else {
        return Ok(None);
    };
    let Some((meta, raw_payload)) = after_scheme.split_once(',') else {
        return Ok(None);
    };
    let mut parts = meta.split(';');
    let mime_raw = parts.next().map_or("", str::trim);
    let Some((mime, ext)) = map_data_image_mime(mime_raw) else {
        return Ok(None);
    };
    if !parts.any(|p| p.trim().eq_ignore_ascii_case("base64")) {
        return Ok(None);
    }
    let b64: String = raw_payload
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let max_raw = MAX_IMAGE_BYTES
        .min(limits.max_part_bytes)
        .min(limits.max_memory_bytes);
    let max_b64 = max_raw.div_ceil(3).saturating_mul(4).saturating_add(16);
    if b64.is_empty() || b64.len() > max_b64 {
        return Ok(None);
    }
    let Ok(bytes) = BASE64_STANDARD.decode(b64.as_bytes()) else {
        return Ok(None);
    };
    if !matches_image_magic(ext, &bytes) {
        return Ok(None);
    }
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    Ok(Some(HtmlResolvedImage {
        ext,
        mime,
        bytes: Arc::from(bytes),
        digest,
    }))
}

fn map_data_image_mime(mime: &str) -> Option<(&'static str, &'static str)> {
    if mime.eq_ignore_ascii_case("image/png") {
        Some(("image/png", "png"))
    } else if mime.eq_ignore_ascii_case("image/jpeg") || mime.eq_ignore_ascii_case("image/jpg") {
        Some(("image/jpeg", "jpeg"))
    } else if mime.eq_ignore_ascii_case("image/gif") {
        Some(("image/gif", "gif"))
    } else if mime.eq_ignore_ascii_case("image/webp") {
        Some(("image/webp", "webp"))
    } else if mime.eq_ignore_ascii_case("image/jxl") {
        Some(("image/jxl", "jxl"))
    } else {
        None
    }
}

fn matches_image_magic(ext: &str, bytes: &[u8]) -> bool {
    match ext {
        "png" => bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "jpeg" | "jpg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "webp" => bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        "jxl" => {
            bytes.starts_with(&[0xFF, 0x0A])
                || bytes.starts_with(&[
                    0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
                ])
        }
        _ => false,
    }
}

fn resolve_image_emu(elem: &DomElem, w_px: u32, h_px: u32) -> (i64, i64) {
    let mut w = elem
        .attrs
        .get("width")
        .and_then(|s| s.trim().trim_end_matches("px").parse::<u32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(w_px.max(1)) as f64;
    let mut h = elem
        .attrs
        .get("height")
        .and_then(|s| s.trim().trim_end_matches("px").parse::<u32>().ok())
        .filter(|&v| v > 0)
        .unwrap_or(h_px.max(1)) as f64;
    let max_w_px = (MAX_INLINE_WIDTH_EMU / EMU_PER_PX_96DPI) as f64;
    let max_h_px = (MAX_INLINE_HEIGHT_EMU / EMU_PER_PX_96DPI) as f64;
    if w > max_w_px {
        let scale = max_w_px / w;
        w = max_w_px;
        h = (h * scale).round().max(1.0);
    }
    if h > max_h_px {
        let scale = max_h_px / h;
        h = max_h_px;
        w = (w * scale).round().max(1.0);
    }
    let cx = (w.round() as i64).max(1).saturating_mul(EMU_PER_PX_96DPI);
    let cy = (h.round() as i64).max(1).saturating_mul(EMU_PER_PX_96DPI);
    (cx, cy)
}

fn walk_inline_element(
    elem: &DomElem,
    depth: usize,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    let (p_style, r_style) = apply_element_styles(elem, parent_para, parent_run);
    walk_dom_children(&elem.children, depth, &p_style, &r_style, ctx)
}

fn apply_element_styles(
    elem: &DomElem,
    parent_para: &HtmlParaStyle,
    parent_run: &HtmlRunStyle,
) -> (HtmlParaStyle, HtmlRunStyle) {
    let mut p_style = parent_para.clone();
    let mut r_style = parent_run.clone();
    match elem.tag.as_str() {
        "b" | "strong" | "th" => r_style.bold = true,
        "i" | "em" | "cite" | "var" => r_style.italic = true,
        "u" | "ins" => r_style.underline = true,
        "s" | "del" | "strike" => r_style.strike = true,
        "sup" => r_style.vert_align = Some(HtmlVertAlign::Superscript),
        "sub" => r_style.vert_align = Some(HtmlVertAlign::Subscript),
        "code" | "kbd" | "samp" | "tt" => {
            if !parent_para.code_block {
                r_style.monospace = true;
                if r_style.bg_hex.is_none() {
                    r_style.bg_hex = Some("F3F4F6".to_owned());
                }
            }
        }
        "mark" if r_style.bg_hex.is_none() => {
            r_style.bg_hex = Some("FFFF00".to_owned());
        }
        "font" => {
            if let Some(c) = elem.attrs.get("color").and_then(|v| parse_css_color(v)) {
                r_style.color_hex = Some(c);
            }
        }
        _ => {}
    }
    if let Some(align_attr) = elem.attrs.get("align")
        && let Some(al) = parse_css_align(align_attr)
    {
        p_style.align = al;
    }
    if let Some(style_str) = elem.attrs.get("style") {
        parse_inline_css(style_str, &mut p_style, &mut r_style);
    }
    (p_style, r_style)
}

fn parse_inline_css(css: &str, p_style: &mut HtmlParaStyle, r_style: &mut HtmlRunStyle) {
    for decl in css.split(';') {
        let Some((raw_prop, raw_val)) = decl.split_once(':') else {
            continue;
        };
        let prop = raw_prop.trim().to_ascii_lowercase();
        let val = raw_val.trim();
        if val.is_empty() || has_dangerous_css_value(val) {
            continue;
        }
        apply_css_property(&prop, val, p_style, r_style);
    }
}

fn has_dangerous_css_value(val: &str) -> bool {
    let lower = val.to_ascii_lowercase();
    lower.contains("url(")
        || lower.contains("expression(")
        || lower.contains("javascript:")
        || lower.contains("vbscript:")
        || val.contains(['<', '>', '\0'])
}

fn apply_css_property(
    prop: &str,
    val: &str,
    p_style: &mut HtmlParaStyle,
    r_style: &mut HtmlRunStyle,
) {
    match prop {
        "font-weight" => apply_css_font_weight(val, r_style),
        "font-style" => {
            let lower = val.to_ascii_lowercase();
            if lower == "italic" || lower == "oblique" {
                r_style.italic = true;
            } else if lower == "normal" {
                r_style.italic = false;
            }
        }
        "text-decoration" | "text-decoration-line" => apply_css_text_decoration(val, r_style),
        "color" => {
            if let Some(hex) = parse_css_color(val) {
                r_style.color_hex = Some(hex);
            }
        }
        "background-color" => {
            if !val.eq_ignore_ascii_case("transparent")
                && let Some(hex) = parse_css_color(val)
            {
                r_style.bg_hex = Some(hex);
            }
        }
        "text-align" => {
            if let Some(al) = parse_css_align(val) {
                p_style.align = al;
            }
        }
        "font-size" => {
            if let Some(hp) = parse_css_font_size_hp(val) {
                r_style.font_size_hp = Some(hp);
            }
        }
        "margin-left" => {
            if let Some(tw) = parse_css_length_twips(val) {
                p_style.margin_left_twips = Some(tw);
            }
        }
        _ => {}
    }
}

fn apply_css_font_weight(val: &str, r_style: &mut HtmlRunStyle) {
    let lower = val.trim().to_ascii_lowercase();
    if lower == "bold" || lower == "bolder" {
        r_style.bold = true;
    } else if lower == "normal" || lower == "lighter" {
        r_style.bold = false;
    } else if let Ok(num) = lower.parse::<u32>() {
        r_style.bold = num >= 600;
    }
}

fn apply_css_text_decoration(val: &str, r_style: &mut HtmlRunStyle) {
    for tok in val.split_whitespace() {
        if tok.eq_ignore_ascii_case("underline") {
            r_style.underline = true;
        } else if tok.eq_ignore_ascii_case("line-through") {
            r_style.strike = true;
        } else if tok.eq_ignore_ascii_case("none") {
            r_style.underline = false;
            r_style.strike = false;
        }
    }
}

fn parse_css_align(val: &str) -> Option<HtmlAlign> {
    match val.trim().to_ascii_lowercase().as_str() {
        "left" | "start" => Some(HtmlAlign::Left),
        "center" => Some(HtmlAlign::Center),
        "right" | "end" => Some(HtmlAlign::Right),
        "justify" => Some(HtmlAlign::Both),
        _ => None,
    }
}

fn parse_css_font_size_hp(val: &str) -> Option<u32> {
    let lower = val.trim().to_ascii_lowercase();
    let pt = if let Some(n) = lower.strip_suffix("pt") {
        n.trim().parse::<f64>().ok()?
    } else if let Some(n) = lower.strip_suffix("px") {
        n.trim().parse::<f64>().ok()? * 0.75
    } else if let Some(n) = lower
        .strip_suffix("rem")
        .or_else(|| lower.strip_suffix("em"))
    {
        n.trim().parse::<f64>().ok()? * 12.0
    } else {
        let n = lower.strip_suffix('%')?;
        n.trim().parse::<f64>().ok()? * 0.12
    };
    if !pt.is_finite() || pt <= 0.0 {
        return None;
    }
    Some(((pt * 2.0).round() as u32).clamp(2, 1_638))
}

fn parse_css_length_twips(val: &str) -> Option<i32> {
    let lower = val.trim().to_ascii_lowercase();
    let twips = if let Some(n) = lower.strip_suffix("pt") {
        n.trim().parse::<f64>().ok()? * 20.0
    } else if let Some(n) = lower.strip_suffix("px") {
        n.trim().parse::<f64>().ok()? * 15.0
    } else if let Some(n) = lower.strip_suffix("in") {
        n.trim().parse::<f64>().ok()? * 1_440.0
    } else if let Some(n) = lower.strip_suffix("cm") {
        n.trim().parse::<f64>().ok()? * 566.93
    } else if let Some(n) = lower.strip_suffix("mm") {
        n.trim().parse::<f64>().ok()? * 56.693
    } else {
        let n = lower
            .strip_suffix("rem")
            .or_else(|| lower.strip_suffix("em"))?;
        n.trim().parse::<f64>().ok()? * 240.0
    };
    if !twips.is_finite() || twips < 0.0 {
        return None;
    }
    Some((twips.round() as i32).clamp(0, 14_400))
}

fn parse_css_color(val: &str) -> Option<String> {
    let trimmed = val.trim();
    if let Some(hex) = trimmed.strip_prefix('#') {
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hex.to_ascii_uppercase());
        }
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let b = hex.as_bytes();
            let expanded = [b[0], b[0], b[1], b[1], b[2], b[2]];
            return std::str::from_utf8(&expanded)
                .ok()
                .map(|s| s.to_ascii_uppercase());
        }
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .or_else(|| lower.strip_prefix("rgba("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let mut nums = inner.split(',').map(|p| p.trim().parse::<f64>().ok());
        let r = nums.next()??.round().clamp(0.0, 255.0) as u8;
        let g = nums.next()??.round().clamp(0.0, 255.0) as u8;
        let b = nums.next()??.round().clamp(0.0, 255.0) as u8;
        return Some(format!("{r:02X}{g:02X}{b:02X}"));
    }
    named_css_color(&lower).map(str::to_owned)
}

fn named_css_color(name: &str) -> Option<&'static str> {
    match name {
        "black" => Some("000000"),
        "white" => Some("FFFFFF"),
        "red" => Some("FF0000"),
        "green" => Some("008000"),
        "blue" => Some("0000FF"),
        "navy" => Some("000080"),
        "gray" | "grey" => Some("808080"),
        "silver" => Some("C0C0C0"),
        "yellow" => Some("FFFF00"),
        "orange" => Some("FFA500"),
        "purple" => Some("800080"),
        "maroon" => Some("800000"),
        "teal" => Some("008080"),
        "aqua" | "cyan" => Some("00FFFF"),
        "fuchsia" | "magenta" => Some("FF00FF"),
        "lime" => Some("00FF00"),
        "olive" => Some("808000"),
        _ => None,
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

fn walk_table_element(
    table: &DomElem,
    depth: usize,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<(), IoError> {
    ctx.flush_para();
    let mut raw_rows: Vec<(bool, Vec<RawHtmlCell<'_>>)> = Vec::new();
    collect_table_rows(&table.children, false, &mut raw_rows);
    if raw_rows.is_empty() {
        return Ok(());
    }
    if raw_rows.len() > MAX_HTML_TABLE_ROWS {
        raw_rows.truncate(MAX_HTML_TABLE_ROWS);
        push_html_warning(
            ctx.warnings,
            ImportWarningKind::Truncated,
            "truncated oversized HTML table rows",
        );
    }

    let mut active_spans: Vec<Option<ActiveRowSpan>> = Vec::new();
    let mut normalized_rows = Vec::with_capacity(raw_rows.len());
    let total_rows = raw_rows.len();

    for (row_idx, (in_thead, cells)) in raw_rows.into_iter().enumerate() {
        ctx.cancel.check()?;
        let row_is_header = in_thead || (!cells.is_empty() && cells.iter().all(|c| c.is_header));
        let max_rowspan = total_rows.saturating_sub(row_idx).max(1);
        let row = normalize_single_table_row(
            row_is_header,
            &cells,
            max_rowspan,
            &mut active_spans,
            depth,
            ctx,
        )?;
        normalized_rows.push(row);
    }

    if !normalized_rows.is_empty() {
        ctx.push_block(HtmlBlock::Table(normalized_rows));
    }
    Ok(())
}

fn collect_table_rows<'a>(
    nodes: &'a [DomNode],
    in_thead: bool,
    out: &mut Vec<(bool, Vec<RawHtmlCell<'a>>)>,
) {
    for node in nodes {
        let DomNode::Element(ce) = node else {
            continue;
        };
        match ce.tag.as_str() {
            "thead" => collect_table_rows(&ce.children, true, out),
            "tbody" | "tfoot" => collect_table_rows(&ce.children, false, out),
            "tr" => {
                let mut cells = Vec::new();
                for cell_node in &ce.children {
                    if let DomNode::Element(cell_el) = cell_node
                        && matches!(cell_el.tag.as_str(), "td" | "th")
                        && cells.len() < MAX_HTML_TABLE_COLS
                    {
                        cells.push(parse_raw_html_cell(cell_el));
                    }
                }
                if !cells.is_empty() {
                    out.push((in_thead, cells));
                }
            }
            _ => {}
        }
    }
}

fn parse_raw_html_cell(elem: &DomElem) -> RawHtmlCell<'_> {
    let colspan = elem
        .attrs
        .get("colspan")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_HTML_TABLE_COLS);
    let rowspan = elem
        .attrs
        .get("rowspan")
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_HTML_TABLE_ROWS);
    let mut dummy_p = HtmlParaStyle::default();
    let mut dummy_r = HtmlRunStyle::default();
    if let Some(style) = elem.attrs.get("style") {
        parse_inline_css(style, &mut dummy_p, &mut dummy_r);
    }
    RawHtmlCell {
        elem,
        colspan,
        rowspan,
        is_header: elem.tag == "th",
        bg_hex: dummy_r.bg_hex,
    }
}

fn emit_continued_row_span(
    col: usize,
    span: &ActiveRowSpan,
    active_spans: &[Option<ActiveRowSpan>],
    out_cells: &mut Vec<HtmlTableCell>,
    next_spans: &mut Vec<Option<ActiveRowSpan>>,
) -> usize {
    let cs = span
        .grid_span
        .min(MAX_HTML_TABLE_COLS.saturating_sub(col))
        .max(1);
    out_cells.push(HtmlTableCell {
        blocks: vec![HtmlBlock::Paragraph(HtmlPara::default())],
        grid_span: cs,
        vmerge: Some(HtmlVMerge::Continue),
        bg_hex: span.bg_hex.clone(),
    });
    for k in 0..cs {
        let rem = active_spans
            .get(col + k)
            .and_then(Option::as_ref)
            .map_or(0, |s| s.remaining_rows.saturating_sub(1));
        let entry = (rem > 0).then(|| ActiveRowSpan {
            remaining_rows: rem,
            grid_span: if k == 0 { cs } else { 1 },
            bg_hex: span.bg_hex.clone(),
        });
        set_span_slot(next_spans, col + k, entry);
    }
    cs
}

fn fit_colspan_before_active(
    col: usize,
    requested: usize,
    active_spans: &[Option<ActiveRowSpan>],
) -> usize {
    let max_fit = MAX_HTML_TABLE_COLS.saturating_sub(col);
    let mut cs = requested.min(max_fit).max(1);
    for off in 1..cs {
        if active_spans.get(col + off).is_some_and(Option::is_some) {
            cs = off;
            break;
        }
    }
    cs
}

fn normalize_single_table_row(
    row_is_header: bool,
    cells: &[RawHtmlCell<'_>],
    max_rowspan: usize,
    active_spans: &mut Vec<Option<ActiveRowSpan>>,
    depth: usize,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<HtmlTableRow, IoError> {
    let mut out_cells = Vec::new();
    let mut next_spans: Vec<Option<ActiveRowSpan>> = Vec::with_capacity(active_spans.len());
    let mut col = 0usize;
    let mut cell_idx = 0usize;

    while col < active_spans.len() || cell_idx < cells.len() {
        if let Some(Some(span)) = active_spans.get(col) {
            col +=
                emit_continued_row_span(col, span, active_spans, &mut out_cells, &mut next_spans);
            continue;
        }
        let Some(raw) = cells.get(cell_idx) else {
            // Keep grid column indices aligned for any subsequent continued rowspan cell.
            out_cells.push(HtmlTableCell {
                blocks: vec![HtmlBlock::Paragraph(HtmlPara::default())],
                grid_span: 1,
                vmerge: None,
                bg_hex: None,
            });
            col += 1;
            continue;
        };
        cell_idx += 1;
        if col >= MAX_HTML_TABLE_COLS {
            break;
        }
        let cs = fit_colspan_before_active(col, raw.colspan, active_spans);
        let rs = raw.rowspan.min(max_rowspan).max(1);
        let blocks = build_cell_blocks(raw.elem, depth, ctx)?;
        let bg_hex = raw
            .bg_hex
            .clone()
            .or_else(|| (row_is_header || raw.is_header).then(|| "F2F2F2".to_owned()));
        out_cells.push(HtmlTableCell {
            blocks,
            grid_span: cs,
            vmerge: (rs > 1).then_some(HtmlVMerge::Restart),
            bg_hex: bg_hex.clone(),
        });
        for k in 0..cs {
            let entry = (rs > 1).then(|| ActiveRowSpan {
                remaining_rows: rs - 1,
                grid_span: if k == 0 { cs } else { 1 },
                bg_hex: bg_hex.clone(),
            });
            set_span_slot(&mut next_spans, col + k, entry);
        }
        col += cs;
    }

    while next_spans.last().is_some_and(Option::is_none) {
        next_spans.pop();
    }
    *active_spans = next_spans;

    Ok(HtmlTableRow {
        is_header: row_is_header,
        cells: out_cells,
    })
}

fn set_span_slot(slots: &mut Vec<Option<ActiveRowSpan>>, idx: usize, val: Option<ActiveRowSpan>) {
    if idx >= slots.len() {
        slots.resize_with(idx + 1, || None);
    }
    slots[idx] = val;
}

fn build_cell_blocks(
    cell_elem: &DomElem,
    depth: usize,
    ctx: &mut AstBuildCtx<'_>,
) -> Result<Vec<HtmlBlock>, IoError> {
    let saved_blocks = std::mem::take(&mut ctx.ast.blocks);
    let saved_para = ctx.active_para.take();
    let saved_fn = ctx.active_footnote_id.take();
    let saved_lists = std::mem::take(&mut ctx.list_stack);
    let saved_marker = ctx.pending_list_marker.take();
    let saved_in_pre = ctx.in_pre;
    ctx.in_pre = false;
    let (p_style, mut r_style) = apply_element_styles(
        cell_elem,
        &HtmlParaStyle::default(),
        &HtmlRunStyle::default(),
    );
    // Table cell background-color is stored on HtmlTableCell::bg_hex, not duplicated onto runs.
    r_style.bg_hex = None;
    walk_dom_children(&cell_elem.children, depth + 1, &p_style, &r_style, ctx)?;
    ctx.flush_para();
    let mut cell_blocks = std::mem::replace(&mut ctx.ast.blocks, saved_blocks);
    ctx.active_para = saved_para;
    ctx.active_footnote_id = saved_fn;
    ctx.list_stack = saved_lists;
    ctx.pending_list_marker = saved_marker;
    ctx.in_pre = saved_in_pre;
    if cell_blocks.is_empty() {
        cell_blocks.push(HtmlBlock::Paragraph(HtmlPara {
            style: p_style,
            inlines: Vec::new(),
            is_hr: false,
        }));
    }
    Ok(cell_blocks)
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

pub(crate) fn build_ooxml_zip_from_html_ast(ast: &HtmlDocAst) -> Result<Vec<u8>, IoError> {
    let has_footnotes = !ast.footnotes.is_empty();
    let has_core = ast.title.is_some() || ast.author.is_some();
    let first_rel_id = 4 + u32::from(has_footnotes);
    let mut ctx = OoxmlHtmlEmitCtx::new(first_rel_id);

    let mut body_xml = String::new();
    for block in &ast.blocks {
        emit_ooxml_block(block, &mut body_xml, &mut ctx, true)?;
    }
    if !matches!(ast.blocks.last(), Some(HtmlBlock::Paragraph(_))) {
        body_xml.push_str("<w:p/>");
    }

    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let styles_xml = build_ooxml_styles_xml();
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    );
    let numbering_xml = build_ooxml_numbering_xml(&ast.lists);
    let footnotes_xml = has_footnotes
        .then(|| build_ooxml_footnotes_xml(&ast.footnotes, &mut ctx))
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

    let mut refs: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(p, b)| (p.clone(), b.as_slice()))
        .collect();
    for (p, b) in &ctx.media_parts {
        refs.push((p.clone(), b.as_ref()));
    }
    Ok(write_zip_deterministic(&refs)?)
}

fn emit_ooxml_block(
    block: &HtmlBlock,
    out: &mut String,
    ctx: &mut OoxmlHtmlEmitCtx,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    match block {
        HtmlBlock::Paragraph(para) => emit_ooxml_paragraph(para, out, ctx, allow_media_rels),
        HtmlBlock::Table(rows) => emit_ooxml_table(rows, out, ctx, allow_media_rels),
    }
}

fn emit_ooxml_paragraph(
    para: &HtmlPara,
    out: &mut String,
    ctx: &mut OoxmlHtmlEmitCtx,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    out.push_str("<w:p>");
    emit_ooxml_ppr(&para.style, para.is_hr, out);
    for inline in &para.inlines {
        emit_ooxml_inline(inline, out, ctx, allow_media_rels)?;
    }
    out.push_str("</w:p>");
    Ok(())
}

fn emit_ooxml_ppr(style: &HtmlParaStyle, is_hr: bool, out: &mut String) {
    let mut inner = String::new();
    if let Some(lvl) = style.outline_lvl {
        let h_num = (lvl + 1).min(6);
        let _ = write!(
            inner,
            r#"<w:pStyle w:val="Heading{h_num}"/><w:outlineLvl w:val="{lvl}"/>"#
        );
    } else if style.code_block {
        inner.push_str(r#"<w:pStyle w:val="CodeBlock"/>"#);
    }
    if style.page_break_before {
        inner.push_str("<w:pageBreakBefore/>");
    }
    if let Some(num_id) = style.num_id {
        let _ = write!(
            inner,
            r#"<w:numPr><w:ilvl w:val="{}"/><w:numId w:val="{num_id}"/></w:numPr>"#,
            style.ilvl.min(MAX_WORD_LIST_LEVEL)
        );
    }
    if is_hr {
        inner.push_str(
            r#"<w:pBdr><w:bottom w:val="single" w:sz="6" w:space="1" w:color="CCCCCC"/></w:pBdr><w:spacing w:before="120" w:after="120"/>"#,
        );
    }
    if let Some(left) = style.margin_left_twips.filter(|&v| v > 0) {
        let _ = write!(inner, r#"<w:ind w:left="{left}"/>"#);
    }
    if style.align != HtmlAlign::Left {
        let _ = write!(inner, r#"<w:jc w:val="{}"/>"#, style.align.as_wml());
    }
    if !inner.is_empty() {
        let _ = write!(out, "<w:pPr>{inner}</w:pPr>");
    }
}

fn emit_ooxml_inline(
    inline: &HtmlInline,
    out: &mut String,
    ctx: &mut OoxmlHtmlEmitCtx,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    match inline {
        HtmlInline::Text { text, style } => {
            let escaped = escape_clean_xml(text)?;
            out.push_str("<w:r>");
            emit_ooxml_rpr(style, out);
            let _ = write!(out, r#"<w:t xml:space="preserve">{escaped}</w:t></w:r>"#);
        }
        HtmlInline::Break { page } => {
            if *page {
                out.push_str(r#"<w:r><w:br w:type="page"/></w:r>"#);
            } else {
                out.push_str("<w:r><w:br/></w:r>");
            }
        }
        HtmlInline::FootnoteRef { id } => {
            let _ = write!(
                out,
                r#"<w:r><w:rPr><w:rStyle w:val="FootnoteReference"/></w:rPr><w:footnoteReference w:id="{id}"/></w:r>"#
            );
        }
        HtmlInline::Hyperlink { target, inlines } => match target {
            HtmlLinkTarget::External(url) if allow_media_rels => {
                let rel_id = ctx.alloc_rel(REL_TYPE_HYPERLINK, url.clone(), true);
                let _ = write!(out, r#"<w:hyperlink r:id="{rel_id}">"#);
                for child in inlines {
                    emit_ooxml_inline(child, out, ctx, allow_media_rels)?;
                }
                out.push_str("</w:hyperlink>");
            }
            HtmlLinkTarget::Anchor(anchor) => {
                let esc_anchor = escape_clean_xml_attr(anchor)?;
                let _ = write!(out, r#"<w:hyperlink w:anchor="{esc_anchor}">"#);
                for child in inlines {
                    emit_ooxml_inline(child, out, ctx, allow_media_rels)?;
                }
                out.push_str("</w:hyperlink>");
            }
            _ => {
                for child in inlines {
                    emit_ooxml_inline(child, out, ctx, false)?;
                }
            }
        },
        HtmlInline::Image(img) if allow_media_rels => {
            let rel_id = ctx.alloc_image(img.ext, img.mime, img.digest, Arc::clone(&img.bytes));
            let doc_pr_id = ctx.next_doc_pr_id;
            ctx.next_doc_pr_id = ctx.next_doc_pr_id.saturating_add(1);
            let esc_alt = escape_clean_xml_attr(&img.alt)?;
            let _ = write!(
                out,
                r#"<w:r><w:drawing xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{}" cy="{}"/><wp:docPr id="{doc_pr_id}" name="Picture {doc_pr_id}" descr="{esc_alt}"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="{doc_pr_id}" name="Picture {doc_pr_id}" descr="{esc_alt}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rel_id}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{}" cy="{}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#,
                img.cx_emu, img.cy_emu, img.cx_emu, img.cy_emu
            );
        }
        HtmlInline::Image(_) => {}
    }
    Ok(())
}

fn emit_ooxml_rpr(style: &HtmlRunStyle, out: &mut String) {
    let mut inner = String::new();
    if style.monospace {
        inner.push_str(r#"<w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/>"#);
    }
    if style.bold {
        inner.push_str("<w:b/><w:bCs/>");
    }
    if style.italic {
        inner.push_str("<w:i/><w:iCs/>");
    }
    if style.strike {
        inner.push_str("<w:strike/>");
    }
    if let Some(hex) = &style.color_hex {
        let _ = write!(inner, r#"<w:color w:val="{hex}"/>"#);
    }
    if let Some(sz) = style.font_size_hp {
        let _ = write!(inner, r#"<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/>"#);
    }
    if style.underline {
        inner.push_str(r#"<w:u w:val="single"/>"#);
    }
    if let Some(bg) = &style.bg_hex {
        let _ = write!(
            inner,
            r#"<w:shd w:val="clear" w:color="auto" w:fill="{bg}"/>"#
        );
    }
    if let Some(va) = style.vert_align {
        let v = match va {
            HtmlVertAlign::Superscript => "superscript",
            HtmlVertAlign::Subscript => "subscript",
        };
        let _ = write!(inner, r#"<w:vertAlign w:val="{v}"/>"#);
    }
    if !inner.is_empty() {
        let _ = write!(out, "<w:rPr>{inner}</w:rPr>");
    }
}

fn emit_ooxml_table(
    rows: &[HtmlTableRow],
    out: &mut String,
    ctx: &mut OoxmlHtmlEmitCtx,
    allow_media_rels: bool,
) -> Result<(), IoError> {
    let num_cols = rows
        .iter()
        .map(|r| r.cells.iter().map(|c| c.grid_span.max(1)).sum::<usize>())
        .max()
        .unwrap_or(1)
        .clamp(1, MAX_HTML_TABLE_COLS);
    let col_w =
        (TABLE_TOTAL_WIDTH_TWIPS / i32::try_from(num_cols).unwrap_or(1)).max(MIN_TABLE_COL_TWIPS);
    let total_w = col_w.saturating_mul(i32::try_from(num_cols).unwrap_or(1));

    let _ = write!(
        out,
        r#"<w:tbl><w:tblPr><w:tblStyle w:val="TableGrid"/><w:tblW w:w="{total_w}" w:type="dxa"/><w:tblBorders><w:top w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:left w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:bottom w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:right w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:insideH w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/><w:insideV w:val="single" w:sz="4" w:space="0" w:color="D0D0D0"/></w:tblBorders></w:tblPr><w:tblGrid>"#
    );
    for _ in 0..num_cols {
        let _ = write!(out, r#"<w:gridCol w:w="{col_w}"/>"#);
    }
    out.push_str("</w:tblGrid>");

    for row in rows {
        out.push_str("<w:tr>");
        if row.is_header {
            out.push_str("<w:trPr><w:tblHeader/></w:trPr>");
        }
        for cell in &row.cells {
            let cell_w = col_w.saturating_mul(i32::try_from(cell.grid_span.max(1)).unwrap_or(1));
            let _ = write!(out, r#"<w:tc><w:tcPr><w:tcW w:w="{cell_w}" w:type="dxa"/>"#);
            if cell.grid_span > 1 {
                let _ = write!(out, r#"<w:gridSpan w:val="{}"/>"#, cell.grid_span);
            }
            match cell.vmerge {
                Some(HtmlVMerge::Restart) => out.push_str(r#"<w:vMerge w:val="restart"/>"#),
                Some(HtmlVMerge::Continue) => out.push_str("<w:vMerge/>"),
                None => {}
            }
            if let Some(bg) = &cell.bg_hex {
                let _ = write!(
                    out,
                    r#"<w:shd w:val="clear" w:color="auto" w:fill="{bg}"/>"#
                );
            }
            out.push_str("</w:tcPr>");
            for b in &cell.blocks {
                emit_ooxml_block(b, out, ctx, allow_media_rels)?;
            }
            if !matches!(cell.blocks.last(), Some(HtmlBlock::Paragraph(_))) {
                out.push_str("<w:p/>");
            }
            out.push_str("</w:tc>");
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
    Ok(())
}

fn build_ooxml_styles_xml() -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:eastAsia="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr><w:spacing w:after="120" w:line="259" w:lineRule="auto"/></w:pPr></w:pPrDefault></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/><w:uiPriority w:val="1"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:default="1" w:styleId="TableNormal"><w:name w:val="Normal Table"/><w:uiPriority w:val="99"/><w:semiHidden/><w:unhideWhenUsed/></w:style><w:style w:type="table" w:styleId="TableGrid"><w:name w:val="Table Grid"/><w:basedOn w:val="TableNormal"/></w:style><w:style w:type="paragraph" w:styleId="CodeBlock"><w:name w:val="Code Block"/><w:basedOn w:val="Normal"/><w:pPr><w:shd w:val="clear" w:color="auto" w:fill="F3F4F6"/></w:pPr><w:rPr><w:rFonts w:ascii="Consolas" w:hAnsi="Consolas" w:cs="Consolas"/><w:sz w:val="{CODE_BLOCK_FONT_SIZE_HP}"/><w:szCs w:val="{CODE_BLOCK_FONT_SIZE_HP}"/></w:rPr></w:style>"#
    );
    for (lvl, sz_hp, before) in [
        (1u8, HEADING_FONT_SIZES_HP[0], 240u32),
        (2, HEADING_FONT_SIZES_HP[1], 200),
        (3, HEADING_FONT_SIZES_HP[2], 160),
        (4, HEADING_FONT_SIZES_HP[3], 120),
        (5, HEADING_FONT_SIZES_HP[4], 100),
        (6, HEADING_FONT_SIZES_HP[5], 80),
    ] {
        let ol = lvl - 1;
        let _ = write!(
            xml,
            r#"<w:style w:type="paragraph" w:styleId="Heading{lvl}"><w:name w:val="heading {lvl}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:keepLines/><w:spacing w:before="{before}" w:after="80"/><w:outlineLvl w:val="{ol}"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val="{sz_hp}"/><w:szCs w:val="{sz_hp}"/></w:rPr></w:style>"#
        );
    }
    xml.push_str(
        r#"<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:basedOn w:val="DefaultParagraphFont"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style></w:styles>"#,
    );
    xml
}

fn build_ooxml_numbering_xml(lists: &[HtmlListDef]) -> String {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering xmlns:w="{WML_NS}">"#
    );
    const BULLETS: [&str; 3] = ["\u{2022}", "o", "\u{25AA}"];
    xml.push_str(
        r#"<w:abstractNum w:abstractNumId="1"><w:multiLevelType w:val="hybridMultilevel"/>"#,
    );
    for lvl in 0..=MAX_WORD_LIST_LEVEL {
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
    for lvl in 0..=MAX_WORD_LIST_LEVEL {
        let left = (u32::from(lvl) + 1) * 720;
        let ph = usize::from(lvl) + 1;
        let _ = write!(
            xml,
            r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%{ph}."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{left}" w:hanging="360"/></w:pPr></w:lvl>"#
        );
    }
    xml.push_str("</w:abstractNum>");
    for def in lists {
        let abs = if def.ordered { 2 } else { 1 };
        let _ = write!(
            xml,
            r#"<w:num w:numId="{}"><w:abstractNumId w:val="{abs}"/>"#,
            def.id
        );
        if def.ordered && def.start != 1 {
            let _ = write!(
                xml,
                r#"<w:lvlOverride w:ilvl="0"><w:startOverride w:val="{}"/></w:lvlOverride>"#,
                def.start
            );
        }
        xml.push_str("</w:num>");
    }
    xml.push_str("</w:numbering>");
    xml
}

fn build_ooxml_footnotes_xml(
    footnotes: &BTreeMap<i32, Vec<HtmlPara>>,
    ctx: &mut OoxmlHtmlEmitCtx,
) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>"#
    );
    for (id, paras) in footnotes {
        let _ = write!(xml, r#"<w:footnote w:id="{id}">"#);
        for p in paras {
            emit_ooxml_paragraph(p, &mut xml, ctx, false)?;
        }
        xml.push_str("</w:footnote>");
    }
    xml.push_str("</w:footnotes>");
    Ok(xml)
}

fn build_ooxml_core_xml(ast: &HtmlDocAst) -> Result<String, IoError> {
    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:dcterms="{DCTERMS_NS}" xmlns:xsi="{XSI_NS}">"#
    );
    if let Some(title) = &ast.title {
        let _ = write!(xml, "<dc:title>{}</dc:title>", escape_clean_xml(title)?);
    }
    if let Some(author) = &ast.author {
        let _ = write!(
            xml,
            "<dc:creator>{}</dc:creator>",
            escape_clean_xml(author)?
        );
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
        let esc_t = escape_clean_xml_attr(target)?;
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

pub(crate) fn export_package_to_html_bundle(
    pkg: &OoxmlPackage,
    split_chapters: bool,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
) -> Result<HtmlExportBundle, IoError> {
    let meta = PackageMetadata::from_package(pkg);
    let mut ctx = HtmlExportCtx::new(pkg, split_chapters, cancel, warnings);
    if let Some(body) = find_wml_child(&pkg.main_part().root, "body") {
        let mut list_sequence = Vec::new();
        collect_body_list_sequence(
            &body.children,
            0,
            &ctx.styles,
            ctx.default_para_id.as_deref(),
            &mut list_sequence,
        );
        ctx.list_sequence = list_sequence;
        let mut out = String::new();
        emit_html_blocks(&body.children, 0, &mut ctx, &mut out)?;
        ctx.current_body.push_str(&out);
    }
    ctx.finish_chapters();

    Ok(HtmlExportBundle {
        title: meta.title,
        author: meta.author,
        lang: detect_package_lang(pkg),
        chapters: ctx.chapters,
        images: ctx.images,
    })
}

fn detect_package_lang(pkg: &OoxmlPackage) -> Option<String> {
    let body = find_wml_child(&pkg.main_part().root, "body")?;
    for node in &body.children {
        if let Some(p) = node.as_element()
            && p.is_wml("p")
            && let Some(r) = find_wml_child(p, "r")
            && let Some(r_pr) = find_wml_child(r, "rPr")
            && let Some(lang) = find_wml_child(r_pr, "lang").and_then(|l| l.wml_attr("val"))
        {
            return Some(lang.trim().to_owned());
        }
    }
    None
}

fn render_standalone_html5(bundle: &HtmlExportBundle) -> Result<String, IoError> {
    let lang = bundle.lang.as_deref().unwrap_or("en");
    let title = bundle.title.as_deref().unwrap_or("");
    let esc_lang = escape_clean_xml_attr(lang)?;
    let esc_title = escape_clean_xml(title)?;
    let mut out = format!(
        "<!DOCTYPE html>\n<html lang=\"{esc_lang}\">\n<head>\n<meta charset=\"utf-8\"/>\n<title>{esc_title}</title>\n"
    );
    if let Some(author) = &bundle.author {
        let _ = writeln!(
            out,
            "<meta name=\"author\" content=\"{}\"/>",
            escape_clean_xml_attr(author)?
        );
    }
    let _ = writeln!(
        out,
        "<style>{}</style>\n</head>\n<body>",
        shared_css_rules()
    );
    for ch in &bundle.chapters {
        out.push_str(&ch.body_xhtml);
        out.push_str(&ch.footnotes_xhtml);
    }
    out.push_str("</body>\n</html>\n");
    Ok(out)
}

pub(crate) fn shared_css_rules() -> &'static str {
    "body{font-family:system-ui,-apple-system,sans-serif;line-height:1.5;max-width:52rem;margin:2rem auto;padding:0 1rem;color:#111}h1,h2,h3,h4,h5,h6{margin:1.2em 0 .4em;line-height:1.25}p{margin:.5em 0}pre{background:#f3f4f6;padding:.75rem;border-radius:4px;overflow-x:auto}code{font-family:Consolas,monospace;background:#f3f4f6;padding:.1em .25em}table{border-collapse:collapse;width:100%;margin:.75rem 0}th,td{border:1px solid #d0d0d0;padding:.4rem .6rem;vertical-align:top}th{background:#f2f2f2;font-weight:bold}img{max-width:100%;height:auto}hr.page-break{border:0;border-top:1px dashed #ccc;margin:1.5rem 0}.footnotes{margin-top:2rem;font-size:.9em}"
}

fn emit_html_blocks(
    children: &[OoxmlNode],
    depth: usize,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    for node in children {
        ctx.cancel.check()?;
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_elem(elem) || elem.is_wml("sectPr") {
            continue;
        }
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            emit_html_paragraph(elem, ctx, out)?;
        } else if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
            flush_finished_lists(ctx, None, out);
            emit_html_table(elem, depth + 1, ctx, out)?;
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                emit_html_blocks(&content.children, depth + 1, ctx, out)?;
            }
        } else if is_inserted_wrapper(elem) {
            emit_html_blocks(&elem.children, depth + 1, ctx, out)?;
        }
    }
    Ok(())
}

fn emit_html_paragraph(
    para: &OoxmlElement,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let p_pr = find_wml_child(para, "pPr");
    let style_id = p_pr
        .and_then(|p| find_wml_child(p, "pStyle"))
        .and_then(|s| s.wml_attr("val"))
        .map(str::to_owned)
        .or_else(|| ctx.default_para_id.clone());
    let chain = style_id
        .as_deref()
        .map(|id| ctx.resolve_style_chain(id))
        .unwrap_or_default();

    let outline_lvl = resolve_outline_lvl(p_pr, &chain);
    let has_page_break = p_pr.is_some_and(|p| find_wml_child(p, "pageBreakBefore").is_some())
        || para_contains_page_break(para);
    if !ctx.in_table_cell && (outline_lvl == Some(0) || has_page_break) {
        ctx.current_body.push_str(out);
        out.clear();
        ctx.start_new_chapter_if_needed();
    }

    let mut base_run = HtmlRunStyle::default();
    for def in chain.iter().rev() {
        apply_props_to_run_style(&def.r_pr, ctx, &mut base_run);
    }
    let is_code_block = style_id
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case("CodeBlock"));
    let list_item = resolve_num_pr(p_pr, &chain);
    strip_block_implied_run_style(&mut base_run, outline_lvl, is_code_block);

    let mut inline_buf = String::new();
    emit_html_inlines(
        &para.children,
        0,
        ctx.pkg.main_part_id(),
        &base_run,
        ctx,
        &mut inline_buf,
    )?;

    if let Some((num_id, ilvl)) = list_item {
        if !ctx.in_table_cell {
            ctx.list_cursor = ctx.list_cursor.saturating_add(1);
        }
        let css = build_para_inline_css(p_pr, 0);
        let style_attr = format_style_attr(&css);
        let li_body = if let Some(lvl) = outline_lvl {
            record_and_format_heading(para, lvl, &inline_buf, "", ctx)
        } else if is_code_block {
            format!("<pre><code>{inline_buf}</code></pre>")
        } else {
            inline_buf
        };
        emit_html_list_item(&num_id, ilvl, &style_attr, &li_body, ctx, out);
        return Ok(());
    }

    let is_hr = p_pr.is_some_and(has_bottom_p_bdr) && inline_buf.is_empty();
    let max_keep_depth = (!is_hr).then(|| {
        let left = para_left_indent_twips(p_pr).unwrap_or(0);
        usize::try_from((left / 720).max(0)).unwrap_or(0)
    });
    flush_finished_lists(ctx, max_keep_depth, out);
    let keep_in_li = !ctx.list_stack.is_empty() && ctx.list_stack.last().is_some_and(|t| t.li_open);
    let list_offset_twips = if keep_in_li && !is_hr {
        i32::try_from(ctx.list_stack.len()).unwrap_or(8) * 720
    } else {
        0
    };

    let css = build_para_inline_css(p_pr, list_offset_twips);
    let style_attr = format_style_attr(&css);

    if is_hr {
        let _ = writeln!(out, "<hr{style_attr}/>");
        return Ok(());
    }
    if !ctx.split_chapters && has_page_break && inline_buf.is_empty() {
        out.push_str("<hr class=\"page-break\"/>\n");
        return Ok(());
    }
    if !ctx.split_chapters && p_pr.is_some_and(|p| find_wml_child(p, "pageBreakBefore").is_some()) {
        out.push_str("<hr class=\"page-break\"/>\n");
    }

    if let Some(lvl) = outline_lvl {
        let h_html = record_and_format_heading(para, lvl, &inline_buf, &style_attr, ctx);
        let _ = writeln!(out, "{h_html}");
    } else if is_code_block {
        let _ = writeln!(out, "<pre{style_attr}><code>{inline_buf}</code></pre>");
    } else {
        let _ = writeln!(out, "<p{style_attr}>{inline_buf}</p>");
    }
    Ok(())
}

fn format_style_attr(css: &str) -> String {
    if css.is_empty() {
        String::new()
    } else {
        format!(" style=\"{css}\"")
    }
}

fn record_and_format_heading(
    para: &OoxmlElement,
    lvl: u8,
    inline_buf: &str,
    style_attr: &str,
    ctx: &mut HtmlExportCtx<'_>,
) -> String {
    let h_num = (lvl + 1).min(6);
    let hid = format!("h-{}", ctx.next_heading_seq);
    ctx.next_heading_seq = ctx.next_heading_seq.saturating_add(1);
    let plain = extract_plain_para_text(para);
    if ctx.current_title.is_none() && h_num == 1 && !plain.trim().is_empty() {
        ctx.current_title = Some(plain.trim().to_owned());
    }
    ctx.current_headings.push(HtmlHeadingEntry {
        id: hid.clone(),
        text: plain.trim().to_owned(),
    });
    format!("<h{h_num} id=\"{hid}\"{style_attr}>{inline_buf}</h{h_num}>")
}

/// Clears run formatting that is already implied by emitting `<h1..6>` or `<pre><code>`,
/// so export does not materialize heading bold/size or code-block monospace/size as inline tags.
fn strip_block_implied_run_style(
    base_run: &mut HtmlRunStyle,
    outline_lvl: Option<u8>,
    is_code_block: bool,
) {
    if let Some(lvl) = outline_lvl {
        base_run.bold = false;
        if base_run.font_size_hp == HEADING_FONT_SIZES_HP.get(usize::from(lvl.min(5))).copied() {
            base_run.font_size_hp = None;
        }
    } else if is_code_block {
        base_run.monospace = false;
        if base_run.font_size_hp == Some(CODE_BLOCK_FONT_SIZE_HP) {
            base_run.font_size_hp = None;
        }
    }
}

fn collect_body_list_sequence(
    children: &[OoxmlNode],
    depth: usize,
    styles: &BTreeMap<String, StyleDefinition>,
    default_para_id: Option<&str>,
    sequence: &mut Vec<(String, u8)>,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for node in children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_elem(elem) || elem.is_wml("sectPr") {
            continue;
        }
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            let p_pr = find_wml_child(elem, "pPr");
            let style_id = p_pr
                .and_then(|p| find_wml_child(p, "pStyle"))
                .and_then(|s| s.wml_attr("val"))
                .or(default_para_id);
            let chain = style_id
                .map(|id| resolve_style_chain_from_map(styles, id))
                .unwrap_or_default();
            if let Some((num_id, ilvl)) = resolve_num_pr(p_pr, &chain) {
                sequence.push((num_id, ilvl));
            }
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                collect_body_list_sequence(
                    &content.children,
                    depth + 1,
                    styles,
                    default_para_id,
                    sequence,
                );
            }
        } else if is_inserted_wrapper(elem) {
            collect_body_list_sequence(
                &elem.children,
                depth + 1,
                styles,
                default_para_id,
                sequence,
            );
        }
    }
}

fn resolve_style_chain_from_map(
    styles: &BTreeMap<String, StyleDefinition>,
    start_id: &str,
) -> Vec<StyleDefinition> {
    let mut chain = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cur = Some(start_id.to_owned());
    while let Some(id) = cur {
        if chain.len() >= MAX_STYLE_CHAIN_DEPTH || !seen.insert(id.clone()) {
            break;
        }
        let Some(def) = styles.get(&id) else {
            break;
        };
        cur = def.based_on.clone();
        chain.push(def.clone());
    }
    chain
}

fn list_level_continues(num_id: &str, lvl: u8, remaining: &[(String, u8)]) -> bool {
    for (id, ilvl) in remaining {
        if id == num_id {
            return *ilvl >= lvl;
        }
        if *ilvl <= lvl {
            return false;
        }
    }
    false
}

fn flush_finished_lists(
    ctx: &mut HtmlExportCtx<'_>,
    max_keep_depth: Option<usize>,
    out: &mut String,
) {
    if ctx.in_table_cell {
        ctx.flush_lists(out);
        return;
    }
    while let Some(top) = ctx.list_stack.last() {
        let should_keep = if max_keep_depth.is_some_and(|d| ctx.list_stack.len() > d) {
            false
        } else {
            let lvl = u8::try_from(ctx.list_stack.len() - 1).unwrap_or(MAX_WORD_LIST_LEVEL);
            let remaining = ctx.list_sequence.get(ctx.list_cursor..).unwrap_or(&[]);
            list_level_continues(&top.num_id, lvl, remaining)
        };
        if should_keep {
            break;
        }
        pop_open_html_list(ctx, out);
    }
}

fn pop_open_html_list(ctx: &mut HtmlExportCtx<'_>, out: &mut String) {
    if let Some(item) = ctx.list_stack.pop() {
        if item.li_open {
            out.push_str("</li>");
        }
        out.push_str(if item.ordered { "</ol>" } else { "</ul>" });
    }
}

fn emit_html_list_item(
    num_id: &str,
    ilvl: u8,
    style_attr: &str,
    inline_buf: &str,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) {
    let ordered = ctx.list_ordered.get(num_id).copied().unwrap_or(false);
    let target_depth = usize::from(ilvl.min(MAX_WORD_LIST_LEVEL)) + 1;

    while ctx.list_stack.len() > target_depth {
        pop_open_html_list(ctx, out);
    }

    if ctx.list_stack.len() == target_depth
        && let Some(top) = ctx.list_stack.last()
        && (top.num_id != num_id || top.ordered != ordered)
    {
        pop_open_html_list(ctx, out);
    }

    while ctx.list_stack.len() < target_depth {
        if let Some(parent) = ctx.list_stack.last_mut()
            && !parent.li_open
        {
            out.push_str("<li>");
            parent.li_open = true;
        }
        out.push_str(if ordered { "<ol>" } else { "<ul>" });
        ctx.list_stack.push(OpenHtmlList {
            num_id: num_id.to_owned(),
            ordered,
            li_open: false,
        });
    }

    if let Some(top) = ctx.list_stack.last_mut() {
        if top.li_open {
            out.push_str("</li>");
        }
        let _ = write!(out, "<li{style_attr}>{inline_buf}");
        top.li_open = true;
    }
}

fn para_left_indent_twips(p_pr: Option<&OoxmlElement>) -> Option<i32> {
    let pr = p_pr?;
    let ind = find_wml_child(pr, "ind")?;
    ind.wml_attr("left")
        .and_then(|s| s.trim().parse::<i32>().ok())
        .filter(|&v| v > 0)
}

fn build_para_inline_css(p_pr: Option<&OoxmlElement>, list_indent_offset_twips: i32) -> String {
    let Some(pr) = p_pr else {
        return String::new();
    };
    let mut parts = Vec::new();
    if let Some(jc) = find_wml_child(pr, "jc").and_then(|e| e.wml_attr("val")) {
        let align = match jc.trim() {
            "center" => Some(HtmlAlign::Center),
            "right" | "end" => Some(HtmlAlign::Right),
            "both" => Some(HtmlAlign::Both),
            _ => None,
        };
        if let Some(a) = align {
            parts.push(format!("text-align:{}", a.as_css()));
        }
    }
    if let Some(left) = para_left_indent_twips(Some(pr))
        .map(|v| v.saturating_sub(list_indent_offset_twips))
        .filter(|&v| v > 0)
    {
        let pt = f64::from(left) / 20.0;
        let formatted = format!("{pt:.2}");
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        parts.push(format!("margin-left:{trimmed}pt"));
    }
    parts.join(";")
}

fn has_bottom_p_bdr(p_pr: &OoxmlElement) -> bool {
    find_wml_child(p_pr, "pBdr")
        .and_then(|b| find_wml_child(b, "bottom"))
        .is_some()
}

fn para_contains_page_break(para: &OoxmlElement) -> bool {
    para.children.iter().any(|n| {
        n.as_element().is_some_and(|r| {
            r.is_wml("r")
                && r.children.iter().any(|rn| {
                    rn.as_element()
                        .is_some_and(|c| c.is_wml("br") && c.wml_attr("type") == Some("page"))
                })
        })
    })
}

fn emit_html_inlines(
    children: &[OoxmlNode],
    depth: usize,
    owner_part: &PartId,
    base_run: &HtmlRunStyle,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    for node in children {
        ctx.cancel.check()?;
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_deleted_elem(elem) || elem.is_wml("pPr") {
            continue;
        }
        if elem.kind == NodeKind::Run || elem.is_wml("r") {
            emit_html_run(elem, owner_part, base_run, ctx, out)?;
        } else if elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink") {
            emit_html_hyperlink(elem, depth + 1, owner_part, base_run, ctx, out)?;
        } else if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
            if let Some(content) = elem
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
            {
                emit_html_inlines(&content.children, depth + 1, owner_part, base_run, ctx, out)?;
            }
        } else if is_inserted_wrapper(elem) || elem.is_wml("fldSimple") {
            emit_html_inlines(&elem.children, depth + 1, owner_part, base_run, ctx, out)?;
        }
    }
    Ok(())
}

fn emit_html_hyperlink(
    link: &OoxmlElement,
    depth: usize,
    owner_part: &PartId,
    base_run: &HtmlRunStyle,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let mut inner = String::new();
    emit_html_inlines(&link.children, depth, owner_part, base_run, ctx, &mut inner)?;
    let url = link
        .attr(&XmlNamespace::Rels, "id")
        .and_then(|rid| {
            ctx.pkg
                .relationships()
                .for_owner(Some(owner_part))
                .iter()
                .find(|r| r.id == rid && r.rel_type == REL_TYPE_HYPERLINK)
        })
        .and_then(|r| sanitize_hyperlink_url(&r.raw_target));
    if let Some(safe) = url {
        let esc = escape_clean_xml_attr(&safe)?;
        let _ = write!(out, "<a href=\"{esc}\">{inner}</a>");
    } else if let Some(anchor) = link.wml_attr("anchor").filter(|a| is_safe_fragment_id(a)) {
        let esc = escape_clean_xml_attr(anchor)?;
        let _ = write!(out, "<a href=\"#{esc}\">{inner}</a>");
    } else {
        out.push_str(&inner);
    }
    Ok(())
}

fn emit_html_run(
    run: &OoxmlElement,
    owner_part: &PartId,
    base_run: &HtmlRunStyle,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let mut style = base_run.clone();
    if let Some(r_pr) = find_wml_child(run, "rPr") {
        if let Some(rs) = find_wml_child(r_pr, "rStyle").and_then(|e| e.wml_attr("val")) {
            let chain = ctx.resolve_style_chain(rs);
            for def in chain.iter().rev() {
                apply_props_to_run_style(&def.r_pr, ctx, &mut style);
            }
        }
        apply_rpr_elem_to_run_style(r_pr, ctx, &mut style);
    }

    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("rPr") || is_deleted_elem(ce) {
            continue;
        }
        if ce.is_wml("t") {
            let mut txt = String::new();
            for tn in &ce.children {
                if let Some(t) = tn.as_text() {
                    txt.push_str(&t.value);
                }
            }
            if !txt.is_empty() {
                let esc = escape_clean_xml(&txt)?;
                wrap_styled_text(&esc, &style, out);
            }
        } else if ce.is_wml("tab") {
            out.push_str("&#9;");
        } else if ce.is_wml("br") || ce.is_wml("cr") {
            if ce.wml_attr("type") != Some("page") {
                out.push_str("<br/>");
            }
        } else if ce.is_wml("footnoteReference")
            && let Some(id) = ce.wml_attr("id")
        {
            emit_html_footnote_ref(id, ctx, out)?;
        } else if ce.is_wml("drawing") {
            emit_html_drawing(ce, owner_part, ctx, out)?;
        }
    }
    Ok(())
}

fn wrap_styled_text(escaped_text: &str, style: &HtmlRunStyle, out: &mut String) {
    let mut prefix = String::new();
    let mut suffix = String::new();
    let mut css = Vec::new();
    if let Some(c) = &style.color_hex {
        css.push(format!("color:#{c}"));
    }
    if let Some(bg) = &style.bg_hex {
        css.push(format!("background-color:#{bg}"));
    }
    if let Some(sz) = style.font_size_hp {
        let pt = f64::from(sz) / 2.0;
        css.push(format!("font-size:{pt:.1}pt"));
    }
    if !css.is_empty() {
        let _ = write!(prefix, "<span style=\"{}\">", css.join(";"));
        suffix.insert_str(0, "</span>");
    }
    for (flag, open, close) in [
        (style.monospace, "<code>", "</code>"),
        (style.bold, "<strong>", "</strong>"),
        (style.italic, "<em>", "</em>"),
        (style.underline, "<u>", "</u>"),
        (style.strike, "<s>", "</s>"),
    ] {
        if flag {
            prefix.push_str(open);
            suffix.insert_str(0, close);
        }
    }
    if let Some(va) = style.vert_align {
        let (open, close) = match va {
            HtmlVertAlign::Superscript => ("<sup>", "</sup>"),
            HtmlVertAlign::Subscript => ("<sub>", "</sub>"),
        };
        prefix.push_str(open);
        suffix.insert_str(0, close);
    }
    out.push_str(&prefix);
    out.push_str(escaped_text);
    out.push_str(&suffix);
}

fn emit_html_footnote_ref(
    id: &str,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let Some(&fn_elem) = ctx.footnotes.get(id) else {
        return Ok(());
    };
    let owner_part = ctx
        .footnotes_part_id
        .unwrap_or_else(|| ctx.pkg.main_part_id());
    let num = ctx.next_footnote_seq;
    ctx.next_footnote_seq = ctx.next_footnote_seq.saturating_add(1);

    let mut body_html = String::new();
    for child in &fn_elem.children {
        let Some(p) = child.as_element() else {
            continue;
        };
        if p.is_wml("p") {
            if !body_html.is_empty() {
                body_html.push(' ');
            }
            emit_html_inlines(
                &p.children,
                0,
                owner_part,
                &HtmlRunStyle::default(),
                ctx,
                &mut body_html,
            )?;
        }
    }
    ctx.current_footnotes.push((num, body_html));

    if ctx.split_chapters {
        let _ = write!(
            out,
            "<a id=\"fnref-{num}\" epub:type=\"noteref\" href=\"#fn-{num}\"><sup>{num}</sup></a>"
        );
    } else {
        let _ = write!(
            out,
            "<sup id=\"fnref-{num}\"><a href=\"#fn-{num}\">{num}</a></sup>"
        );
    }
    Ok(())
}

fn render_footnotes_section(footnotes: &[(usize, String)], is_epub: bool) -> String {
    if footnotes.is_empty() {
        return String::new();
    }
    let mut out = if is_epub {
        String::from("\n<section class=\"footnotes\" epub:type=\"footnotes\">\n<hr/>\n<ol>\n")
    } else {
        String::from("\n<section class=\"footnotes\">\n<hr/>\n<ol>\n")
    };
    for (num, body) in footnotes {
        let epub_attr = if is_epub {
            " epub:type=\"footnote\""
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "<li id=\"fn-{num}\"{epub_attr}>{body} <a href=\"#fnref-{num}\">&#8617;</a></li>"
        );
    }
    out.push_str("</ol>\n</section>\n");
    out
}

fn emit_html_drawing(
    drawing: &OoxmlElement,
    owner_part: &PartId,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let Some(rid) = find_blip_embed_rid(drawing, 0) else {
        return Ok(());
    };
    let Some(rel) = ctx
        .pkg
        .relationships()
        .for_owner(Some(owner_part))
        .iter()
        .find(|r| {
            r.id == rid && r.rel_type == REL_TYPE_IMAGE && r.target_mode == TargetMode::Internal
        })
    else {
        return Ok(());
    };
    let target = rel
        .resolved_target
        .clone()
        .or_else(|| resolve_internal_target(Some(owner_part), &rel.raw_target).ok());
    let Some(part_id) = target else {
        return Ok(());
    };
    let Some(raw) = find_raw_part_bytes(ctx.pkg, &part_id) else {
        return Ok(());
    };
    let Some((ext, mime, payload)) = normalize_export_image(raw, ctx.warnings) else {
        return Ok(());
    };
    let (w_px, h_px) = find_drawing_extent_px(drawing, &payload);
    let alt = find_drawing_alt(drawing).unwrap_or_default();
    let esc_alt = escape_clean_xml_attr(&alt)?;

    let src = if ctx.split_chapters {
        let filename = if let Some((existing, _, _)) = ctx.image_paths.get(&part_id) {
            existing.clone()
        } else {
            let idx = ctx.images.len() + 1;
            let name = format!("img-{idx:04}.{ext}");
            ctx.image_paths
                .insert(part_id, (name.clone(), mime, payload.clone()));
            ctx.images.push(HtmlExportImage {
                filename: name.clone(),
                mime,
                bytes: payload,
            });
            name
        };
        format!("images/{filename}")
    } else {
        let b64 = BASE64_STANDARD.encode(&payload);
        format!("data:{mime};base64,{b64}")
    };

    let _ = write!(
        out,
        "<img src=\"{src}\" alt=\"{esc_alt}\" width=\"{w_px}\" height=\"{h_px}\"/>"
    );
    Ok(())
}

fn normalize_export_image(
    raw: &[u8],
    warnings: &mut WarningCollector,
) -> Option<(&'static str, &'static str, Vec<u8>)> {
    if raw.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(("png", "image/png", raw.to_vec()));
    }
    if raw.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("jpg", "image/jpeg", raw.to_vec()));
    }
    let Ok(raster) = decode_raster_image(raw) else {
        push_html_warning(
            warnings,
            ImportWarningKind::Loss,
            "omitted unsupported embedded image during HTML/EPUB export",
        );
        return None;
    };
    let mut png_bytes = Vec::new();
    let mut cursor = Cursor::new(&mut png_bytes);
    if PngEncoder::new_with_quality(
        &mut cursor,
        CompressionType::Default,
        PngFilterType::Adaptive,
    )
    .write_image(
        &raster.rgba8,
        raster.width_px,
        raster.height_px,
        ExtendedColorType::Rgba8,
    )
    .is_err()
    {
        return None;
    }
    Some(("png", "image/png", png_bytes))
}

fn emit_html_table(
    tbl: &OoxmlElement,
    depth: usize,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_WALK_DEPTH {
        return Ok(());
    }
    let rows = collect_ooxml_table_rows(tbl);
    if rows.is_empty() {
        return Ok(());
    }

    let span_matrix = compute_html_rowspan_matrix(&rows);
    let header_end = rows.iter().take_while(|(is_hdr, _)| *is_hdr).count();

    out.push_str("<table>\n");
    let was_in_cell = ctx.in_table_cell;
    ctx.in_table_cell = true;

    if header_end > 0 {
        out.push_str("<thead>\n");
        for r_idx in 0..header_end {
            emit_html_tr(&rows[r_idx].1, &span_matrix[r_idx], true, depth, ctx, out)?;
        }
        out.push_str("</thead>\n");
    }
    if header_end < rows.len() {
        out.push_str("<tbody>\n");
        for r_idx in header_end..rows.len() {
            emit_html_tr(
                &rows[r_idx].1,
                &span_matrix[r_idx],
                rows[r_idx].0,
                depth,
                ctx,
                out,
            )?;
        }
        out.push_str("</tbody>\n");
    }

    ctx.in_table_cell = was_in_cell;
    out.push_str("</table>\n");
    Ok(())
}

fn collect_ooxml_table_rows(tbl: &OoxmlElement) -> Vec<(bool, Vec<&OoxmlElement>)> {
    let mut rows = Vec::new();
    for node in &tbl.children {
        let Some(tr) = node.as_element() else {
            continue;
        };
        if !tr.is_wml("tr") || is_deleted_elem(tr) {
            continue;
        }
        let is_hdr = find_wml_child(tr, "trPr")
            .and_then(|p| find_wml_child(p, "tblHeader"))
            .is_some();
        let cells: Vec<&OoxmlElement> = tr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(std::sync::Arc::as_ref)
            .filter(|c| c.is_wml("tc"))
            .collect();
        if !cells.is_empty() {
            rows.push((is_hdr, cells));
        }
    }
    rows
}

#[derive(Clone, Copy)]
enum CellExportAction {
    Emit { colspan: usize, rowspan: usize },
    SkipContinued,
}

fn build_row_grid_slots(cells: &[&OoxmlElement]) -> Vec<(Option<HtmlVMerge>, usize)> {
    let mut row_slots = Vec::new();
    for tc in cells {
        let tc_pr = find_wml_child(tc, "tcPr");
        let cs = tc_pr
            .and_then(|p| find_wml_child(p, "gridSpan"))
            .and_then(|g| g.wml_attr("val"))
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, MAX_HTML_TABLE_COLS);
        let vm = tc_pr.and_then(|p| find_wml_child(p, "vMerge")).map(|m| {
            if m.wml_attr("val") == Some("restart") {
                HtmlVMerge::Restart
            } else {
                HtmlVMerge::Continue
            }
        });
        for k in 0..cs {
            row_slots.push((vm, if k == 0 { cs } else { 0 }));
        }
    }
    row_slots
}

fn measure_vmerge_rowspan(
    following_rows: &[Vec<(Option<HtmlVMerge>, usize)>],
    g_col: usize,
) -> usize {
    following_rows
        .iter()
        .take_while(|row| {
            row.get(g_col)
                .is_some_and(|(nvm, _)| *nvm == Some(HtmlVMerge::Continue))
        })
        .count()
        + 1
}

fn compute_html_rowspan_matrix(rows: &[(bool, Vec<&OoxmlElement>)]) -> Vec<Vec<CellExportAction>> {
    let grid: Vec<Vec<(Option<HtmlVMerge>, usize)>> = rows
        .iter()
        .map(|(_, cells)| build_row_grid_slots(cells))
        .collect();

    let mut out = Vec::with_capacity(rows.len());
    for (r_idx, (_, cells)) in rows.iter().enumerate() {
        let mut row_actions = Vec::with_capacity(cells.len());
        let mut g_col = 0usize;
        for _ in cells {
            while g_col < grid[r_idx].len() && grid[r_idx][g_col].1 == 0 {
                g_col += 1;
            }
            let (vm, cs) = grid[r_idx].get(g_col).copied().unwrap_or((None, 1));
            let colspan = cs.max(1);
            let action = match vm {
                Some(HtmlVMerge::Continue) => CellExportAction::SkipContinued,
                Some(HtmlVMerge::Restart) => CellExportAction::Emit {
                    colspan,
                    rowspan: measure_vmerge_rowspan(&grid[r_idx + 1..], g_col),
                },
                None => CellExportAction::Emit {
                    colspan,
                    rowspan: 1,
                },
            };
            row_actions.push(action);
            g_col += colspan;
        }
        out.push(row_actions);
    }
    out
}

fn emit_html_tr(
    cells: &[&OoxmlElement],
    actions: &[CellExportAction],
    is_header: bool,
    depth: usize,
    ctx: &mut HtmlExportCtx<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    out.push_str("<tr>");
    for (tc, action) in cells.iter().zip(actions.iter()) {
        let CellExportAction::Emit { colspan, rowspan } = *action else {
            continue;
        };
        let tag = if is_header && cell_is_all_bold(tc) {
            "th"
        } else {
            "td"
        };
        let _ = write!(out, "<{tag}");
        if colspan > 1 {
            let _ = write!(out, " colspan=\"{colspan}\"");
        }
        if rowspan > 1 {
            let _ = write!(out, " rowspan=\"{rowspan}\"");
        }
        if let Some(fill) = find_wml_child(tc, "tcPr")
            .and_then(|p| find_wml_child(p, "shd"))
            .and_then(|s| s.wml_attr("fill"))
            .map(str::trim)
            .filter(|f| f.len() == 6 && f.bytes().all(|b| b.is_ascii_hexdigit()))
            && (tag == "td" || !fill.eq_ignore_ascii_case("F2F2F2"))
        {
            let _ = write!(
                out,
                " style=\"background-color:#{}\"",
                fill.to_ascii_uppercase()
            );
        }
        out.push('>');
        let saved_lists = std::mem::take(&mut ctx.list_stack);
        let mut cell_out = String::new();
        emit_html_blocks(&tc.children, depth + 1, ctx, &mut cell_out)?;
        ctx.flush_lists(&mut cell_out);
        ctx.list_stack = saved_lists;
        out.push_str(&cell_out);
        let _ = write!(out, "</{tag}>");
    }
    out.push_str("</tr>\n");
    Ok(())
}

fn cell_is_all_bold(tc: &OoxmlElement) -> bool {
    let mut saw_run = false;
    for node in &tc.children {
        let Some(p) = node.as_element() else {
            continue;
        };
        if !p.is_wml("p") {
            continue;
        }
        for child in &p.children {
            let Some(el) = child.as_element() else {
                continue;
            };
            if el.is_wml("r") && find_wml_child(el, "t").is_some() {
                saw_run = true;
                if !run_has_bold_on(el) {
                    return false;
                }
            } else if el.is_wml("hyperlink") {
                for hc in &el.children {
                    if let Some(r) = hc.as_element()
                        && r.is_wml("r")
                        && find_wml_child(r, "t").is_some()
                    {
                        saw_run = true;
                        if !run_has_bold_on(r) {
                            return false;
                        }
                    }
                }
            }
        }
    }
    saw_run
}

fn run_has_bold_on(run: &OoxmlElement) -> bool {
    let Some(r_pr) = find_wml_child(run, "rPr") else {
        return false;
    };
    let Some(b) = find_wml_child(r_pr, "b") else {
        return false;
    };
    !matches!(b.wml_attr("val"), Some("0" | "false"))
}

// ---------------------------------------------------------------------------
// Shared OOXML Inspection Helpers
// ---------------------------------------------------------------------------

fn collect_list_kinds(pkg: &OoxmlPackage) -> BTreeMap<String, bool> {
    let mut map = BTreeMap::new();
    let Some(part) = find_related_part(pkg, REL_TYPE_NUMBERING, "word/numbering.xml") else {
        return map;
    };
    let mut abs_ordered = BTreeMap::new();
    for child in &part.root.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("abstractNum")
            && let Some(abs_id) = el.wml_attr("abstractNumId")
        {
            let ordered = el
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml("lvl"))
                .and_then(|lvl| find_wml_child(lvl, "numFmt"))
                .and_then(|nf| nf.wml_attr("val"))
                .is_none_or(|v| v.trim() != "bullet");
            abs_ordered.insert(abs_id.to_owned(), ordered);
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
            map.insert(
                num_id.to_owned(),
                abs_ordered.get(abs_id).copied().unwrap_or(true),
            );
        }
    }
    map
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

fn find_drawing_alt(elem: &OoxmlElement) -> Option<String> {
    if let Some(descr) = find_doc_pr_raw_attr(elem, "descr", 0) {
        let trimmed = descr.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_owned());
    }
    find_doc_pr_attr(elem, "name", 0).filter(|n| !n.starts_with("Picture "))
}

fn find_doc_pr_raw_attr(elem: &OoxmlElement, attr: &str, depth: usize) -> Option<String> {
    if depth > 8 {
        return None;
    }
    if elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "docPr" {
        return elem.attr(&XmlNamespace::None, attr).map(str::to_owned);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_doc_pr_raw_attr(ce, attr, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn find_doc_pr_attr(elem: &OoxmlElement, attr: &str, depth: usize) -> Option<String> {
    if depth > 8 {
        return None;
    }
    if elem.namespace == XmlNamespace::Wp && elem.local_name.as_ref() == "docPr" {
        return elem
            .attr(&XmlNamespace::None, attr)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_doc_pr_attr(ce, attr, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

fn find_drawing_extent_px(drawing: &OoxmlElement, raw_img: &[u8]) -> (u32, u32) {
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
            u32::try_from(((cx + EMU_PER_PX_96DPI / 2) / EMU_PER_PX_96DPI).max(1)).unwrap_or(1),
            u32::try_from(((cy + EMU_PER_PX_96DPI / 2) / EMU_PER_PX_96DPI).max(1)).unwrap_or(1),
        );
    }
    if let Ok(decoded) = decode_raster_image(raw_img) {
        return (decoded.width_px.max(1), decoded.height_px.max(1));
    }
    let _ = EMU_PER_TWIP;
    (100, 100)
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
        if let Some(lvl) =
            heading_level_from_name(&def.style_id).or_else(|| heading_level_from_name(&def.name))
        {
            return Some(lvl - 1);
        }
    }
    None
}

fn heading_level_from_name(name: &str) -> Option<u8> {
    let lower = name.trim().to_ascii_lowercase();
    let suffix = lower.strip_prefix("heading")?.trim();
    suffix.parse::<u8>().ok().filter(|&n| (1..=9).contains(&n))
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
            .min(MAX_WORD_LIST_LEVEL);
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
                .min(MAX_WORD_LIST_LEVEL);
            return Some((num_id.to_owned(), ilvl));
        }
    }
    None
}

fn apply_props_to_run_style(
    props: &[OoxmlProperty],
    ctx: &HtmlExportCtx<'_>,
    out: &mut HtmlRunStyle,
) {
    for prop in props {
        let val = prop.attributes.get("val").map(String::as_str);
        match prop.local_name.as_str() {
            "b" => out.bold = wml_flag_on(val),
            "i" => out.italic = wml_flag_on(val),
            "strike" | "dstrike" => out.strike = wml_flag_on(val),
            "u" => {
                out.underline = val.is_some_and(|v| !matches!(v.trim(), "none" | "0" | "false"));
            }
            "sz" => out.font_size_hp = val.and_then(|v| v.trim().parse::<u32>().ok()),
            "rFonts" => {
                if let Some(f) = prop.attributes.get("ascii")
                    && is_monospace_font(f)
                {
                    out.monospace = true;
                }
            }
            "color" => {
                if let Some(v) = val
                    && let Some(hex) = normalize_hex_rgb(v)
                {
                    out.color_hex = Some(hex);
                }
            }
            "vertAlign" => {
                out.vert_align = match val.map(str::trim) {
                    Some("superscript") => Some(HtmlVertAlign::Superscript),
                    Some("subscript") => Some(HtmlVertAlign::Subscript),
                    _ => None,
                };
            }
            _ => {}
        }
    }
    let _ = ctx;
}

fn apply_rpr_elem_to_run_style(
    r_pr: &OoxmlElement,
    ctx: &HtmlExportCtx<'_>,
    out: &mut HtmlRunStyle,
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
            "u" => {
                out.underline = val.is_some_and(|v| !matches!(v.trim(), "none" | "0" | "false"));
            }
            "sz" => out.font_size_hp = val.and_then(|v| v.trim().parse::<u32>().ok()),
            "rFonts" => {
                if let Some(f) = ce.wml_attr("ascii").or_else(|| ce.wml_attr("hAnsi"))
                    && is_monospace_font(f)
                {
                    out.monospace = true;
                }
            }
            "color" => {
                if let Some(hex) = resolve_color_from_elem(ce, "val", &ctx.theme) {
                    out.color_hex = Some(hex);
                }
            }
            "shd" => {
                if let Some(hex) = resolve_color_from_elem(ce, "fill", &ctx.theme) {
                    out.bg_hex = Some(hex);
                }
            }
            "highlight" => {
                if let Some(name) = val
                    && let Some(hex) = highlight_name_to_hex(name)
                {
                    out.bg_hex = Some(hex.to_owned());
                }
            }
            "vertAlign" => {
                out.vert_align = match val.map(str::trim) {
                    Some("superscript") => Some(HtmlVertAlign::Superscript),
                    Some("subscript") => Some(HtmlVertAlign::Subscript),
                    _ => None,
                };
            }
            _ => {}
        }
    }
}

fn is_monospace_font(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.contains("consolas") || lower.contains("courier") || lower.contains("mono")
}

fn wml_flag_on(val: Option<&str>) -> bool {
    match val {
        None => true,
        Some(v) => !matches!(v.trim(), "0" | "false" | "off"),
    }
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

fn extract_plain_para_text(para: &OoxmlElement) -> String {
    let mut out = String::new();
    collect_wml_text(&para.children, 0, &mut out);
    out
}

fn collect_wml_text(nodes: &[OoxmlNode], depth: usize, out: &mut String) {
    if depth > 16 {
        return;
    }
    for n in nodes {
        match n {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(ce)
                if !is_deleted_elem(ce) && !ce.is_wml("pPr") && !ce.is_wml("rPr") =>
            {
                collect_wml_text(&ce.children, depth + 1, out);
            }
            _ => {}
        }
    }
}

fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(std::sync::Arc::as_ref)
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
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_store::{
        OoxmlPackage, WML_NS, ensure_raw_part, project_final_paragraph_text,
        write_zip_deterministic,
    };

    use super::{HtmlCodec, export_document_to_html, import_html_to_package};
    use crate::limits::{MAX_HTML_BYTES, MAX_HTML_NODES};
    use crate::{
        CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions,
        FormatId, ImportOptions, IoError,
    };

    fn png_2x2() -> Vec<u8> {
        use image::codecs::png::PngEncoder;
        use image::{ExtendedColorType, ImageEncoder as _};
        let mut out = Vec::new();
        let pixels = [
            255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        PngEncoder::new(&mut out)
            .write_image(&pixels, 2, 2, ExtendedColorType::Rgba8)
            .expect("encode 2x2 png");
        out
    }

    fn export_ctx(package: &OoxmlPackage) -> ExportContext<'_> {
        ExportContext {
            package,
            layout: None,
            fonts: None,
        }
    }

    fn build_rich_html_source_pkg() -> OoxmlPackage {
        let ct = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/><Override PartName="/word/footnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"/></Types>"#;
        let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        let doc_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes" Target="footnotes.xml"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com/docs" TargetMode="External"/><Relationship Id="rId5" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/sample.png"/></Relationships>"#;
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style><w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style></w:styles>"#
        );
        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="2"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num></w:numbering>"#
        );
        let footnotes = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p/></w:footnote><w:footnote w:type="continuationSeparator" w:id="0"><w:p/></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Footnote note</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter One</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:b/><w:color w:val="1F4E79"/></w:rPr><w:t>Styled</w:t></w:r><w:r><w:t xml:space="preserve"> and </w:t></w:r><w:hyperlink r:id="rId4"><w:r><w:t>Link</w:t></w:r></w:hyperlink><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Bullet item</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>Ordered item</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="4000"/></w:tblGrid>
                    <w:tr><w:trPr><w:tblHeader/></w:trPr><w:tc><w:tcPr><w:gridSpan w:val="2"/></w:tcPr><w:p><w:r><w:t>Banner</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Tall</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc></w:tr>
                    <w:tr><w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc><w:tc><w:p><w:r><w:t>R2C2</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="19050" cy="19050"/><wp:docPr id="1" name="Pic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Pic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId5"/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="19050" cy="19050"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter Two</w:t></w:r></w:p>
                <w:p><w:r><w:t>Second section</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
        );
        let png = png_2x2();
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/numbering.xml".to_owned(), numbering.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
            ("word/media/sample.png".to_owned(), png.as_slice()),
        ])
        .expect("write rich docx");
        let mut pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("parse rich docx")
            .0;
        let _ = ensure_raw_part(
            &mut pkg,
            PartId::new("word/media/sample.png").expect("part"),
            "image/png",
            png,
        );
        pkg
    }

    #[test]
    fn html_and_epub_round_trip_chapters_tables_lists_and_embedded_images() {
        assert_eq!(DocumentImporter::format(&HtmlCodec), FormatId::Html);
        assert_eq!(DocumentExporter::format(&HtmlCodec), FormatId::Html);
        assert!(DocumentImporter::is_lossy(&HtmlCodec));
        assert!(DocumentExporter::is_lossy(&HtmlCodec));

        let pkg = build_rich_html_source_pkg();
        let exported = export_document_to_html(&export_ctx(&pkg), &ExportOptions::default())
            .expect("export html");
        assert_eq!(exported.format, FormatId::Html);
        let html_str = std::str::from_utf8(&exported.bytes).expect("utf-8 html");
        assert!(html_str.starts_with("<!DOCTYPE html>"));
        assert!(html_str.contains("<style>"));
        assert!(html_str.contains("<h1"));
        assert!(html_str.contains("data:image/png;base64,"));
        assert!(html_str.contains("colspan=\"2\""));
        assert!(html_str.contains("rowspan=\"2\""));
        assert!(html_str.contains("Footnote note"));

        let imported = import_html_to_package(&exported.bytes, &ImportOptions::default())
            .expect("re-import html");
        assert_eq!(imported.format, FormatId::Html);
        assert!(imported.lossy_source);
        imported
            .package
            .validate_invariants()
            .expect("valid reimported html package");

        let png = png_2x2();
        let has_png = imported
            .package
            .raw_parts()
            .iter()
            .any(|(id, bytes)| id.as_str().starts_with("word/media/") && bytes == &png);
        assert!(has_png, "re-imported HTML must preserve embedded 2x2 PNG");

        let body_text: Vec<String> = imported
            .package
            .main_part()
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .flat_map(|b| b.children.iter())
            .filter_map(|n| n.as_element())
            .filter(|e| e.is_wml("p"))
            .map(|p| project_final_paragraph_text(p))
            .collect();
        assert!(body_text.iter().any(|t| t.contains("Chapter One")));
        assert!(body_text.iter().any(|t| t.contains("Bullet item")));
        assert!(body_text.iter().any(|t| t.contains("Ordered item")));

        let inline_html = format!(
            r#"<!DOCTYPE html><html><head><title>Spec</title><meta name="author" content="Alice"/></head><body>
            <h2 style="text-align:right">Sub</h2>
            <blockquote><p style="margin-left:18pt;font-size:14pt;background-color:#EEE"><b style="color:#112233">Bold</b> <u>Under</u> <s>Del</s> <sup>2</sup> <sub>1</sub> <a href="https://example.org">Ref</a></p></blockquote>
            <ol start="3"><li>Third<ul><li>Nested</li></ul></li></ol>
            <pre><code>let x = 1;</code></pre><hr/>
            <img src="data:image/png;base64,{}" alt="Tiny"/>
            </body></html>"#,
            BASE64_STANDARD.encode(&png)
        );
        let inline_imp = import_html_to_package(inline_html.as_bytes(), &ImportOptions::default())
            .expect("import styled html");
        inline_imp.package.validate_invariants().expect("valid");
        assert!(!inline_imp.package.raw_parts().is_empty());
    }

    #[test]
    fn html_and_epub_reject_xss_remote_fetch_encryption_and_zip_traversal() {
        let hostile_html = r#"<!DOCTYPE html><html><head><style>body{color:red}</style></head><body>
            <script>alert(1)</script>
            <iframe src="https://evil.test/frame"></iframe>
            <object data="https://evil.test/obj"></object>
            <embed src="https://evil.test/emb"/>
            <svg onload="alert(2)"><script>alert(3)</script></svg>
            <p onload="alert(4)" onclick="steal()">Clean <a href="javascript:alert(5)">BadLink</a> and <a href="&#106;avascript:alert(6)">Encoded</a></p>
            <img src="https://evil.test/x.png" alt="BlockedRemote"/>
        </body></html>"#;

        let res = import_html_to_package(hostile_html.as_bytes(), &ImportOptions::default())
            .expect("hostile HTML sanitized cleanly");
        assert!(
            !res.warnings.is_empty(),
            "stripped scripts/on*/unsafe links/remote images must emit warnings"
        );
        let serialized =
            String::from_utf8_lossy(&res.package.to_bytes().expect("serialize sanitized package"))
                .into_owned();
        assert!(!serialized.is_empty());
        assert!(
            res.package.relationships().external_targets().is_empty(),
            "unsafe javascript: links must not create external relationships"
        );
        assert!(
            res.package.raw_parts().is_empty(),
            "remote https:// image must not embed any media or fetch network"
        );
        let body_texts: Vec<String> = res
            .package
            .main_part()
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .flat_map(|b| b.children.iter())
            .filter_map(|n| n.as_element())
            .filter(|e| e.is_wml("p"))
            .map(|p| project_final_paragraph_text(p))
            .collect();
        let joined = body_texts.join("\n");
        assert!(!joined.contains("alert("));
        assert!(!joined.contains("color:red"));
        assert!(joined.contains("Clean"));
        assert!(joined.contains("BlockedRemote"));

        let mut too_many_nodes = String::from("<html><body>");
        for _ in 0..=MAX_HTML_NODES {
            too_many_nodes.push_str("<br/>");
        }
        too_many_nodes.push_str("</body></html>");
        assert!(matches!(
            import_html_to_package(too_many_nodes.as_bytes(), &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        let oversized_bytes = vec![b'a'; MAX_HTML_BYTES + 1];
        assert!(matches!(
            import_html_to_package(&oversized_bytes, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            import_html_to_package(
                b"<p>hi</p>",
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
    fn html_handles_css_subset_tables_unclosed_tags_and_utf16() {
        let utf16_html = [0xFFu8, 0xFE, b'<', 0, b'p', 0, b'>', 0, b'H', 0, b'i', 0];
        let u16_res = import_html_to_package(&utf16_html, &ImportOptions::default())
            .expect("utf-16le html with BOM imports cleanly");
        assert!(!u16_res.warnings.is_empty());

        let unclosed = b"<p>First<p>Second<ul><li>Item1<li>Item2</ul><table><tr><th>H1<th>H2<tr><td rowspan=\"2\">Span<td style=\"color:rgb(255,0,0);font-weight:700;font-style:italic;text-decoration:underline line-through\">Styled<tr><td>Next</table>";
        let res =
            import_html_to_package(unclosed, &ImportOptions::default()).expect("unclosed html5");
        res.package.validate_invariants().expect("valid");

        let back = export_document_to_html(&export_ctx(&res.package), &ExportOptions::default())
            .expect("export back");
        let html = std::str::from_utf8(&back.bytes).unwrap();
        assert!(html.contains("First"));
        assert!(html.contains("Second"));
        assert!(html.contains("<strong>"));
        assert!(html.contains("<em>"));
        assert!(html.contains("rowspan=\"2\""));
    }

    #[test]
    fn html_blocks_svg_data_uris_spoofed_png_and_css_url_injection() {
        let mut jpeg = Vec::new();
        {
            use image::codecs::jpeg::JpegEncoder;
            use image::{ExtendedColorType, ImageEncoder as _};
            let pixels = [10u8, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120];
            JpegEncoder::new(&mut jpeg)
                .write_image(&pixels, 2, 2, ExtendedColorType::Rgb8)
                .expect("encode 2x2 jpeg");
        }
        let svg_xss = BASE64_STANDARD
            .encode(b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>");
        let doc = format!(
            r##"<!DOCTYPE html><!-- comment --><html lang="en"><body>
            <![CDATA[Literal & Text]]>
            <p style="color:url(https://evil.test/c);background-color:navy;font-size:16px">CssCheck</p>
            <img src="data:image/svg+xml;base64,{svg_xss}" alt="SvgBlocked"/>
            <img src="data:image/png;base64,{}" alt="SpoofBlocked"/>
            <img src="data:image/jpeg;base64,{}" alt="JpegOk"/>
            <a href="vbscript:msgbox(1)">Vbs</a>
            <a href="#sec1">LocalAnchor</a>
            </body></html>"##,
            BASE64_STANDARD.encode(&jpeg),
            BASE64_STANDARD.encode(&jpeg)
        );
        let res =
            import_html_to_package(doc.as_bytes(), &ImportOptions::default()).expect("import");
        res.package.validate_invariants().expect("valid");
        assert!(!res.warnings.is_empty());
        assert_eq!(
            res.package.raw_parts().len(),
            1,
            "only valid JPEG should embed"
        );
        let exported =
            export_document_to_html(&export_ctx(&res.package), &ExportOptions::default())
                .expect("export");
        let out_str = std::str::from_utf8(&exported.bytes).unwrap();
        assert!(out_str.contains("data:image/jpeg;base64,"));
        assert!(out_str.contains("Literal &amp; Text"));
        assert!(out_str.contains("#000080"));
    }

    #[test]
    fn html_linear_entity_decoding_on_many_ampersands() {
        let payload = "&".repeat(400_000);
        let html = format!("<p>{payload}</p>");
        let mut warnings = rocx_store::WarningCollector::new(16);
        let start = std::time::Instant::now();
        let decoded = super::decode_html_entities(&payload);
        let ast = super::parse_xhtml_fragment(
            html.as_bytes(),
            &ResourceLimits::DEFAULT,
            &CancellationToken::default(),
            &mut warnings,
            &mut |_| Ok(None),
        )
        .expect("many ampersands must parse cleanly");
        let elapsed = start.elapsed();
        assert_eq!(decoded.len(), payload.len());
        assert!(!ast.blocks.is_empty());
        assert!(
            elapsed < std::time::Duration::from_millis(500),
            "decode_html_entities took {elapsed:?}; expected linear O(n) runtime"
        );
    }

    #[test]
    fn html_decodes_entities_once_and_preserves_cdata_verbatim() {
        let png = png_2x2();
        let html = format!(
            concat!(
                r#"<!DOCTYPE html><html><body>"#,
                r#"<p>&amp;lt;script&amp;gt;alert(1)&amp;lt;/script&amp;gt; &amp;copy;</p>"#,
                r#"<pre><![CDATA[a&amp;b <raw/>]]></pre>"#,
                r#"<img src="data:image/png;base64,{}" alt="&amp;copy; &amp;lt;tag&amp;gt;"/>"#,
                r#"</body></html>"#,
            ),
            BASE64_STANDARD.encode(&png),
        );
        let res = import_html_to_package(html.as_bytes(), &ImportOptions::default())
            .expect("import escaped html and cdata");
        let joined: String = res
            .package
            .main_part()
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .flat_map(|b| b.children.iter())
            .filter_map(|n| n.as_element())
            .filter(|e| e.is_wml("p"))
            .map(|p| project_final_paragraph_text(p))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("&lt;script&gt;alert(1)&lt;/script&gt; &copy;"),
            "double-escaped entities should decode once, got: {joined}"
        );
        assert!(!joined.contains("<script>"));
        assert!(!joined.contains('\u{00A9}'));
        assert!(
            joined.contains("a&amp;b <raw/>"),
            "CDATA must not entity-decode, got: {joined}"
        );

        let pkg_bytes = res.package.to_bytes().expect("ooxml zip");
        let zip_pkg =
            rocx_store::read_zip_bounded(&pkg_bytes, &ResourceLimits::DEFAULT).expect("read zip");
        let raw_doc = std::str::from_utf8(&zip_pkg.get("word/document.xml").expect("doc").bytes)
            .expect("utf8");
        assert!(
            raw_doc.contains(r#"descr="&amp;copy; &amp;lt;tag&amp;gt;""#),
            "attribute entities must decode once, got: {raw_doc}"
        );
    }

    #[test]
    fn html_and_epub_export_strip_invalid_xml_chars_across_fields() {
        let dirty_html = "<!DOCTYPE html><html><head><title>Hi</title></head><body><h1><a href=\"https://example.com/\u{FFFE}path\">Heading</a></h1></body></html>";
        let imp = import_html_to_package(dirty_html.as_bytes(), &ImportOptions::default())
            .expect("import HTML with U+FFFE in URL");
        assert!(!imp.package.relationships().external_targets().is_empty());

        let core_xml = super::build_ooxml_core_xml(&super::HtmlDocAst {
            title: Some("Title\x07\u{FFFE}".to_owned()),
            author: Some("Author\x00".to_owned()),
            ..Default::default()
        })
        .expect("core xml must strip invalid XML chars");
        assert!(core_xml.contains("<dc:title>Title</dc:title>"));
        assert!(core_xml.contains("<dc:creator>Author</dc:creator>"));

        let rels_xml = super::build_ooxml_doc_rels(
            &[(
                "rId5".to_owned(),
                rocx_store::REL_TYPE_HYPERLINK,
                "https://example.com/\x07\u{FFFE}bad".to_owned(),
                true,
            )],
            false,
        )
        .expect("doc rels must strip invalid XML chars");
        assert!(rels_xml.contains("https://example.com/bad"));

        let rendered_html = super::render_standalone_html5(&super::HtmlExportBundle {
            title: Some("Book\x07Title\u{FFFE}".to_owned()),
            author: Some("Book\x00Author\u{FFFE}".to_owned()),
            lang: Some("en\x07".to_owned()),
            chapters: vec![super::HtmlExportChapter {
                title: "Ch\x07One".to_owned(),
                headings: Vec::new(),
                body_xhtml: "<p>Ok</p>\n".to_owned(),
                footnotes_xhtml: String::new(),
            }],
            images: Vec::new(),
        })
        .expect("render_standalone_html5 must strip invalid XML chars");
        assert!(rendered_html.contains("<html lang=\"en\">"));
        assert!(rendered_html.contains("<title>BookTitle</title>"));
        assert!(rendered_html.contains("content=\"BookAuthor\""));

        let pkg = build_rich_html_source_pkg();
        let html_out = export_document_to_html(&export_ctx(&pkg), &ExportOptions::default())
            .expect("html export succeeds");
        let epub_out =
            crate::epub::export_document_to_epub(&export_ctx(&pkg), &ExportOptions::default())
                .expect("epub export succeeds");
        assert!(!html_out.bytes.is_empty());
        assert!(!epub_out.bytes.is_empty());
    }

    fn assert_html_roundtrip_identical(html: &[u8]) {
        let first = import_html_to_package(html, &ImportOptions::default()).expect("first import");
        let exported =
            export_document_to_html(&export_ctx(&first.package), &ExportOptions::default())
                .expect("export html");
        let reloaded =
            import_html_to_package(&exported.bytes, &ImportOptions::default()).expect("reload");
        assert_eq!(
            rocx_store::semantic_digest(&first.package),
            rocx_store::semantic_digest(&reloaded.package)
        );
    }

    #[test]
    fn html_round_trip_preserves_headings_code_links_lists_tables_and_metadata() {
        // Headings, pre/code blocks, aligned hr, inline spacing across nodes, and missing <title>
        assert_html_roundtrip_identical(
            br#"<!DOCTYPE html><html><body>
                <h1>Heading One</h1>
                <p>Hello, <span> world</span> <a href="https://example.org">link</a></p>
                <blockquote><pre>fn main() {}</pre></blockquote>
                <center><hr/></center>
            </body></html>"#,
        );

        // Nested lists with empty outer <li>, unused list wrapper, and lists inside table cells
        assert_html_roundtrip_identical(
            br#"<!DOCTYPE html><html><body>
                <ul><li><ul><li>Nested A</li><li>Nested B</li></ul></li></ul>
                <ul><table><tr><td><ul><li>Cell Item</li></ul></td></tr></table></ul>
                <ol><li>Outer<ol><li>Inner</li></ol></li></ol>
            </body></html>"#,
        );

        // Table with banner row before <th> header row, gap before rowspan, and trailing rowspan
        assert_html_roundtrip_identical(
            br#"<!DOCTYPE html><html><body>
                <table>
                    <tr><td colspan="3">Banner</td></tr>
                    <tr><th>A</th><th>B</th><th>C</th></tr>
                    <tr><th>MixedHdr</th><td>Val</td><td>Val2</td></tr>
                    <tr><td>1</td><td>2</td><td rowspan="2">Span</td></tr>
                    <tr><td>OnlyOne</td></tr>
                </table>
                <table><tr><td rowspan="3">LastRow</td></tr></table>
            </body></html>"#,
        );

        // Unclosed <dt>/<dd> sequence exceeding MAX_HTML_DEPTH if not implicitly closed
        let mut dl = String::from("<html><body><dl>");
        for i in 0..300 {
            use std::fmt::Write as _;
            let _ = write!(dl, "<dt>Term {i}<dd>Def {i}");
        }
        dl.push_str("</dl></body></html>");
        assert_html_roundtrip_identical(dl.as_bytes());

        // <thead> with non-bold <td>, <pre> with <hr>/<table>/empty, list-item headings & continuations,
        // fractional pt margin, fallback alt whitespace collapsing, and unclosed <p><b> / <a>
        assert_html_roundtrip_identical(
            br#"<!DOCTYPE html><html><body>
                <table><thead><tr><td>ColA</td><td>ColB</td></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table>
                <pre><hr/><table><tr><td>InPreTable</td></tr></table></pre>
                <pre><code></code></pre>
                <ul><li><h4>ListHeading</h4></li><li>Lead<pre>code</pre>tail</li><li>Next</li></ul>
                <ul><li>Lead<hr/><p>AfterHr</p><ul><li>SubItem</li></ul></li></ul>
                <ol><li>A<ol type="A"><li>A1</li></ol><h3>MidA</h3><p>ContA</p></li><li>B<ol type="A"><li>B1</li></ol></li></ol>
                <ol><li><p>ItemOne</p><h3>Note:</h3><p>NoteBody</p></li><li><p>ItemTwo</p></li></ol>
                <blockquote><ul><li>Quoted<p>Cont</p></li><li>QuotedTwo</li></ul></blockquote>
                <p style="margin-left:18.75pt">Exact twips</p>
                <p><img src="missing.png" alt="Two  spaces
here"/></p>
            </body></html>"#,
        );

        let mut unclosed_p_a = String::from("<html><body>");
        for i in 0..300 {
            use std::fmt::Write as _;
            let _ = write!(
                unclosed_p_a,
                "<p><b><a href=\"https://example.org/{i}\">Item {i}"
            );
        }
        unclosed_p_a.push_str("</body></html>");
        assert_html_roundtrip_identical(unclosed_p_a.as_bytes());
    }

    #[test]
    fn html_decodes_legacy_meta_charsets_and_misleading_utf8_headers() {
        // Declared Windows-1251 after a >4 KiB script preamble
        let mut big_preamble = b"<script>".to_vec();
        big_preamble.resize(5_000, b' ');
        big_preamble.extend_from_slice(
            b"</script><meta http-equiv=\"Content-Type\" content=\"text/html; charset=windows-1251\"><p>",
        );
        let (cp1251, _, _) = encoding_rs::WINDOWS_1251.encode("Привет");
        big_preamble.extend_from_slice(&cp1251);
        big_preamble.extend_from_slice(b"</p>");
        assert_html_roundtrip_identical(&big_preamble);

        // Misleading charset=UTF-8 on Windows-1256 Arabic bytes
        let (cp1256, _, _) =
            encoding_rs::WINDOWS_1256.encode("في قرية من القرى كان هناك رجل حكيم يعرف كل شيء");
        let mut arabic = b"<html><head><meta charset=\"UTF-8\"></head><body><p>".to_vec();
        arabic.extend_from_slice(&cp1256);
        arabic.extend_from_slice(b"</p></body></html>");
        let res = import_html_to_package(&arabic, &ImportOptions::default()).expect("arabic");
        let exp = export_document_to_html(&export_ctx(&res.package), &ExportOptions::default())
            .expect("export");
        let out_str = std::str::from_utf8(&exp.bytes).unwrap();
        assert!(out_str.contains("قرية"));
    }
}
