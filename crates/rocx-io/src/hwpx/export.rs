//! Canonical OOXML package to Hancom HWPX (KS X 6101 / OWPML) exporter.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;

use rocx_contracts::{ImportWarning, ImportWarningKind, PartId, ResourceLimits, sanitize_hyperlink_url};
use rocx_layout::{
    CompatibilityProfile, HighlightColor, LineSpacingRule, ParagraphAlignment,
    ResolvedBorderEdge, ResolvedParagraphStyle, ResolvedRunStyle, RgbColor, StyleCascade,
    TabStopAlignment, TabStopLeader, TableCellStyleContext, TableLookFlags, ThemeCatalog,
    UnderlineStyle, VerticalAlign, probe_image_natural_size_pt,
};
use rocx_store::{
    MAX_MCE_DEPTH, MceContext, MceScope, OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_ENDNOTES,
    REL_TYPE_FOOTNOTES, REL_TYPE_NUMBERING, TargetMode, WarningCollector, XmlNamespace,
    escape_xml, escape_xml_attr, list_styles, resolve_internal_target, settings_part_id,
};
use sha2::{Digest, Sha256};

use super::header::{
    HwpxBorderFill, HwpxBorderSide, HwpxBullet, HwpxCharPr, HwpxHeaderBuilder, HwpxNumbering,
    HwpxNumberingLevel, HwpxParaPr, HwpxStyle, HwpxTabItem, HwpxTabPr,
};
use super::package::{
    HWPX_HC_NS, HWPX_HH_NS, HWPX_HP_NS, HWPX_HS_NS, HWPX_OPF_NS, HwpxWriteEntry,
    map_store_error, write_hwpx_zip,
};
use super::units::{emu_to_hwpunit, twips_to_hwpunit};
use crate::limits::{
    MAX_HWPX_IMAGES, MAX_HWPX_NESTING_DEPTH, MAX_HWPX_SECTIONS, MAX_HWPX_TABLE_COLS,
    MAX_HWPX_TABLE_ROWS,
};
use crate::{CancellationToken, ExportArtifact, ExportContext, ExportOptions, FormatId, IoError};

const HWPX_VERSION_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
    "<hv:HCFVersion xmlns:hv=\"http://www.hancom.co.kr/hwpml/2011/version\" ",
    "tagetApplication=\"WORDPROCESSOR\" application=\"Hancom Office Hangul\" ",
    "appVersion=\"11, 0, 0, 0\" os=\"1\" xmlVersion=\"1.4\" ",
    "major=\"5\" minor=\"1\" micro=\"0\" buildNumber=\"0\"/>\n",
);

const HWPX_CONTAINER_XML: &str = concat!(
    "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
    "<ocf:container xmlns:ocf=\"urn:oasis:names:tc:opendocument:xmlns:container\" ",
    "xmlns:hpf=\"http://www.hancom.co.kr/schema/2011/hpf\">\n",
    "  <ocf:rootfiles>\n",
    "    <ocf:rootfile full-path=\"Contents/content.hpf\" ",
    "media-type=\"application/hwpml-package+xml\"/>\n",
    "  </ocf:rootfiles>\n",
    "</ocf:container>\n",
);

const DEFAULT_FONT_EA: &str = "Malgun Gothic";
const DEFAULT_FONT_LATIN: &str = "Calibri";
const DEFAULT_COL_WIDTH_TWIPS: i32 = 2_400;
const DEFAULT_CELL_MARGIN_HU: i64 = 100;
const DEFAULT_PIC_W_HU: i64 = 14_400;
const DEFAULT_PIC_H_HU: i64 = 10_800;
const EMU_PER_PT: f64 = 12_700.0;

#[derive(Debug, Clone)]
struct StoredBinData {
    item_id: String,
    archive_path: String,
    hpf_href: String,
    mime: &'static str,
    bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
struct RegisteredHwpxMedia {
    item_id: String,
    natural_pt: Option<(f64, f64)>,
}

#[derive(Debug, Default)]
struct HwpxMediaRegistry {
    by_digest_and_ext: BTreeMap<String, String>,
    entries: Vec<StoredBinData>,
}

impl HwpxMediaRegistry {
    fn register_part(
        &mut self,
        ctx: &MediaRegisterArgs<'_>,
        part_id: &PartId,
        warnings: &mut WarningCollector,
    ) -> Result<Option<RegisteredHwpxMedia>, IoError> {
        ctx.cancel.check()?;
        let Some(bytes) = ctx.pkg.raw_part(part_id) else {
            warn_loss(
                warnings,
                Some(part_id.as_str()),
                format!("referenced image part `{}` not found", part_id.as_str()),
            );
            return Ok(None);
        };
        if bytes.len() > ctx.max_part_bytes {
            warn_loss_kind(
                warnings,
                Some(part_id.as_str()),
                ImportWarningKind::Truncated,
                format!("image `{}` exceeds maximum part size limit", part_id.as_str()),
            );
            return Ok(None);
        }
        let Some((ext, mime)) = classify_raster_media(bytes, part_id.as_str()) else {
            warn_loss(
                warnings,
                Some(part_id.as_str()),
                format!("omitted unsupported non-raster image `{}`", part_id.as_str()),
            );
            return Ok(None);
        };

        let natural_pt = probe_image_natural_size_pt(bytes, Some(mime));
        let digest = sha256_hex(bytes);
        let key = format!("{digest}:{ext}");
        if let Some(existing_id) = self.by_digest_and_ext.get(&key) {
            return Ok(Some(RegisteredHwpxMedia {
                item_id: existing_id.clone(),
                natural_pt,
            }));
        }

        if self.entries.len() >= MAX_HWPX_IMAGES {
            return Err(IoError::LimitExceeded(format!(
                "HWPX image count exceeds MAX_HWPX_IMAGES {MAX_HWPX_IMAGES}"
            )));
        }

        let seq = self.entries.len() + 1;
        let item_id = format!("BIN{seq:04}");
        let archive_path = format!("BinData/{item_id}.{ext}");
        let hpf_href = format!("../BinData/{item_id}.{ext}");
        self.by_digest_and_ext.insert(key, item_id.clone());
        self.entries.push(StoredBinData {
            item_id: item_id.clone(),
            archive_path,
            hpf_href,
            mime,
            bytes: bytes.to_vec(),
        });
        Ok(Some(RegisteredHwpxMedia {
            item_id,
            natural_pt,
        }))
    }
}

struct MediaRegisterArgs<'a> {
    pkg: &'a OoxmlPackage,
    max_part_bytes: usize,
    cancel: &'a CancellationToken,
}

#[derive(Debug, Clone, Default)]
struct HeaderFooterSlots {
    default: Option<PartId>,
    first: Option<PartId>,
    even: Option<PartId>,
}

#[derive(Debug, Clone)]
struct SectionPageSpec {
    width_hu: i64,
    height_hu: i64,
    landscape: bool,
    mar_top_hu: i64,
    mar_right_hu: i64,
    mar_bottom_hu: i64,
    mar_left_hu: i64,
    mar_header_hu: i64,
    mar_footer_hu: i64,
    mar_gutter_hu: i64,
    col_count: u32,
    col_gap_hu: i64,
    col_equal: bool,
    headers: HeaderFooterSlots,
    footers: HeaderFooterSlots,
}

impl Default for SectionPageSpec {
    fn default() -> Self {
        Self {
            width_hu: twips_to_hwpunit(11_906),
            height_hu: twips_to_hwpunit(16_838),
            landscape: false,
            mar_top_hu: twips_to_hwpunit(1_440),
            mar_right_hu: twips_to_hwpunit(1_440),
            mar_bottom_hu: twips_to_hwpunit(1_440),
            mar_left_hu: twips_to_hwpunit(1_440),
            mar_header_hu: twips_to_hwpunit(720),
            mar_footer_hu: twips_to_hwpunit(720),
            mar_gutter_hu: 0,
            col_count: 1,
            col_gap_hu: twips_to_hwpunit(720),
            col_equal: true,
            headers: HeaderFooterSlots::default(),
            footers: HeaderFooterSlots::default(),
        }
    }
}

struct BodySection<'a> {
    spec: SectionPageSpec,
    blocks: Vec<(&'a OoxmlElement, MceScope)>,
}

struct HwpxExportCtx<'a> {
    pkg: &'a OoxmlPackage,
    doc_part: PartId,
    theme: ThemeCatalog,
    cascade: StyleCascade,
    header: HwpxHeaderBuilder,
    style_id_map: BTreeMap<String, u32>,
    num_map: BTreeMap<String, (bool, u32)>,
    media: HwpxMediaRegistry,
    footnotes: BTreeMap<String, &'a OoxmlElement>,
    endnotes: BTreeMap<String, &'a OoxmlElement>,
    footnotes_part: PartId,
    endnotes_part: PartId,
    mirror_margins: bool,
    next_para_id: u32,
    next_obj_id: u32,
    next_field_id: u32,
    next_note_num: u32,
    note_depth: usize,
    table_depth: usize,
    limits: &'a ResourceLimits,
    cancel: &'a CancellationToken,
    warnings: WarningCollector,
}

impl<'a> HwpxExportCtx<'a> {
    fn next_para_id(&mut self) -> u32 {
        self.next_para_id = self.next_para_id.saturating_add(1);
        self.next_para_id
    }

    fn next_obj_id(&mut self) -> u32 {
        self.next_obj_id = self.next_obj_id.saturating_add(1);
        self.next_obj_id
    }

    fn next_field_id(&mut self) -> u32 {
        self.next_field_id = self.next_field_id.saturating_add(1);
        self.next_field_id
    }

    fn next_note_num(&mut self) -> u32 {
        self.next_note_num = self.next_note_num.saturating_add(1);
        self.next_note_num
    }
}

/// Encodes the canonical OOXML package in `ctx` into Hancom HWPX (`.hwpx`) archive bytes.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cooperative cancellation, [`IoError::LimitExceeded`] when
/// section/table/image/style/size caps are exceeded, or [`IoError::Hwpx`] / [`IoError::Store`]
/// when the source package is missing `word/document.xml` or serialization fails.
pub fn export_document_to_hwpx(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    opts.cancel.check()?;
    let pkg = ctx.package;
    let doc_part = pkg.main_part_id().clone();
    let doc = pkg
        .part(&doc_part)
        .ok_or_else(|| IoError::Hwpx("missing required word/document.xml part".to_owned()))?;
    let body = find_wml_child(&doc.root, "body")
        .ok_or_else(|| IoError::Hwpx("missing `<w:body>` in word/document.xml".to_owned()))?;

    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);

    let (footnotes_part, footnotes) = index_notes(pkg, &doc_part, REL_TYPE_FOOTNOTES, "word/footnotes.xml", "footnote");
    let (endnotes_part, endnotes) = index_notes(pkg, &doc_part, REL_TYPE_ENDNOTES, "word/endnotes.xml", "endnote");

    let mut export_ctx = HwpxExportCtx {
        pkg,
        doc_part: doc_part.clone(),
        theme,
        cascade,
        header: HwpxHeaderBuilder::new(),
        style_id_map: BTreeMap::new(),
        num_map: BTreeMap::new(),
        media: HwpxMediaRegistry::default(),
        footnotes,
        endnotes,
        footnotes_part,
        endnotes_part,
        mirror_margins: read_mirror_margins(pkg),
        next_para_id: 0,
        next_obj_id: 100,
        next_field_id: 0,
        next_note_num: 0,
        note_depth: 0,
        table_depth: 0,
        limits: &opts.limits,
        cancel: &opts.cancel,
        warnings: WarningCollector::new(opts.limits.max_warnings),
    };

    populate_numbering(&mut export_ctx)?;
    populate_named_styles(&mut export_ctx)?;

    let sections = split_body_sections(pkg, &doc_part, body)?;
    if sections.len() > MAX_HWPX_SECTIONS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX section count {} exceeds MAX_HWPX_SECTIONS {MAX_HWPX_SECTIONS}",
            sections.len()
        )));
    }

    let mut section_xmls = Vec::with_capacity(sections.len());
    for (idx, sec) in sections.iter().enumerate() {
        export_ctx.cancel.check()?;
        let sec_xml = render_section_xml(&mut export_ctx, sec, idx)?;
        section_xmls.push((format!("Contents/section{idx}.xml"), sec_xml));
    }

    let header_xml = export_ctx
        .header
        .to_xml_with_section_count(sections.len().max(1))?;
    let hpf_xml = build_content_hpf_xml(&section_xmls, &export_ctx.media.entries)?;

    let mut entries: Vec<HwpxWriteEntry<'_>> = vec![
        HwpxWriteEntry {
            path: "version.xml",
            bytes: HWPX_VERSION_XML.as_bytes(),
            media_type: "application/xml",
        },
        HwpxWriteEntry {
            path: "META-INF/container.xml",
            bytes: HWPX_CONTAINER_XML.as_bytes(),
            media_type: "application/xml",
        },
        HwpxWriteEntry {
            path: "Contents/content.hpf",
            bytes: hpf_xml.as_bytes(),
            media_type: "application/hwpml-package+xml",
        },
        HwpxWriteEntry {
            path: "Contents/header.xml",
            bytes: header_xml.as_bytes(),
            media_type: "application/xml",
        },
    ];
    for (path, xml) in &section_xmls {
        entries.push(HwpxWriteEntry {
            path: path.as_str(),
            bytes: xml.as_bytes(),
            media_type: "application/xml",
        });
    }
    for bin in &export_ctx.media.entries {
        entries.push(HwpxWriteEntry {
            path: bin.archive_path.as_str(),
            bytes: bin.bytes.as_slice(),
            media_type: bin.mime,
        });
    }

    let bytes = write_hwpx_zip(&entries, &opts.limits, &opts.cancel)?;
    Ok(ExportArtifact {
        bytes,
        format: FormatId::Hwpx,
        warnings: export_ctx.warnings.into_warnings(),
        diagnostics: rocx_contracts::FidelityDiagnostics::new(),
        sidecar_media: Vec::new(),
    })
}

// ============================================================================
// XML & Relationship Helpers
// ============================================================================

fn esc_text_val(s: &str) -> Result<String, IoError> {
    escape_xml(s).map(|c| c.into_owned()).map_err(map_store_error)
}

fn esc_attr_val(s: &str) -> Result<String, IoError> {
    escape_xml_attr(s)
        .map(|c| c.into_owned())
        .map_err(map_store_error)
}

fn child_elements(elem: &OoxmlElement) -> impl Iterator<Item = &OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .map(Arc::as_ref)
}

fn find_wml_child<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    child_elements(elem).find(|ce| ce.is_wml(local))
}

fn collect_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        if let Some(t) = child.as_text() {
            out.push_str(&t.value);
        }
    }
    out
}

fn wml_on_off(elem: &OoxmlElement) -> bool {
    match elem.wml_attr("val").map(str::trim) {
        None => true,
        Some(v) => !matches!(v, "0" | "false" | "off"),
    }
}

fn parse_wml_i32(elem: &OoxmlElement, attr: &str) -> Option<i32> {
    elem.wml_attr(attr)
        .and_then(|v| v.trim().parse::<i32>().ok())
}

fn parse_wml_u32(elem: &OoxmlElement, attr: &str) -> Option<u32> {
    elem.wml_attr(attr)
        .and_then(|v| v.trim().parse::<u32>().ok())
}

fn parse_i64_attr_any(elem: &OoxmlElement, attr: &str) -> Option<i64> {
    elem.attr(&XmlNamespace::None, attr)
        .or_else(|| elem.wml_attr(attr))
        .and_then(|v| v.trim().parse::<i64>().ok())
}

fn find_related_part(
    pkg: &OoxmlPackage,
    owner: &PartId,
    rel_type: &str,
    fallback_path: &str,
) -> Option<PartId> {
    for rel in pkg.relationships().for_owner(Some(owner)) {
        if rel.rel_type == rel_type && rel.target_mode == TargetMode::Internal {
            if let Some(target) = &rel.resolved_target {
                return Some(target.clone());
            }
            if let Ok(target) = resolve_internal_target(Some(owner), &rel.raw_target) {
                return Some(target);
            }
        }
    }
    PartId::new(fallback_path).ok().filter(|p| pkg.part(p).is_some())
}

fn resolve_rel_target(
    pkg: &OoxmlPackage,
    owner: &PartId,
    rid: &str,
) -> Option<(TargetMode, String)> {
    let rel = pkg
        .relationships()
        .for_owner(Some(owner))
        .iter()
        .find(|r| r.id == rid)?;
    Some((rel.target_mode, rel.raw_target.clone()))
}

fn warn_loss(warnings: &mut WarningCollector, part: Option<&str>, message: impl Into<String>) {
    warn_loss_kind(warnings, part, ImportWarningKind::Loss, message);
}

fn warn_loss_kind(
    warnings: &mut WarningCollector,
    part: Option<&str>,
    kind: ImportWarningKind,
    message: impl Into<String>,
) {
    warnings.push(ImportWarning {
        kind,
        part: part.map(str::to_owned),
        message: message.into(),
    });
}

fn rgb_to_hex(rgb: RgbColor) -> String {
    format!("{:02X}{:02X}{:02X}", rgb.r, rgb.g, rgb.b)
}

fn highlight_to_rgb(hl: HighlightColor) -> Option<RgbColor> {
    match hl {
        HighlightColor::None => None,
        HighlightColor::Black => Some(RgbColor::new(0x00, 0x00, 0x00)),
        HighlightColor::Blue => Some(RgbColor::new(0x00, 0x00, 0xFF)),
        HighlightColor::Cyan => Some(RgbColor::new(0x00, 0xFF, 0xFF)),
        HighlightColor::Green => Some(RgbColor::new(0x00, 0xFF, 0x00)),
        HighlightColor::Magenta => Some(RgbColor::new(0xFF, 0x00, 0xFF)),
        HighlightColor::Red => Some(RgbColor::new(0xFF, 0x00, 0x00)),
        HighlightColor::Yellow => Some(RgbColor::new(0xFF, 0xFF, 0x00)),
        HighlightColor::White => Some(RgbColor::new(0xFF, 0xFF, 0xFF)),
        HighlightColor::DarkBlue => Some(RgbColor::new(0x00, 0x00, 0x80)),
        HighlightColor::DarkCyan => Some(RgbColor::new(0x00, 0x80, 0x80)),
        HighlightColor::DarkGreen => Some(RgbColor::new(0x00, 0x80, 0x00)),
        HighlightColor::DarkMagenta => Some(RgbColor::new(0x80, 0x00, 0x80)),
        HighlightColor::DarkRed => Some(RgbColor::new(0x80, 0x00, 0x00)),
        HighlightColor::DarkYellow => Some(RgbColor::new(0x80, 0x80, 0x00)),
        HighlightColor::DarkGray => Some(RgbColor::new(0x80, 0x80, 0x80)),
        HighlightColor::LightGray => Some(RgbColor::new(0xC0, 0xC0, 0xC0)),
    }
}

fn pt_to_hwpunit(pt: f64) -> i64 {
    if !pt.is_finite() {
        return 0;
    }
    #[allow(clippy::cast_possible_truncation)]
    let hu = (pt * 100.0).round() as i64;
    hu
}

fn read_mirror_margins(pkg: &OoxmlPackage) -> bool {
    let Some(sid) = settings_part_id(pkg) else {
        return false;
    };
    let Some(part) = pkg.part(&sid) else {
        return false;
    };
    find_wml_child(&part.root, "mirrorMargins").is_some_and(wml_on_off)
}

// ============================================================================
// Header Tables: Fonts, Borders, CharPr, ParaPr, Numbering, Styles
// ============================================================================

fn intern_ea_font(header: &mut HwpxHeaderBuilder, face: &str) -> Result<u32, IoError> {
    let clean = face.trim();
    if clean.is_empty() {
        return Ok(0);
    }
    let id = header.intern_font("HANGUL", clean)?;
    for lang in ["HANJA", "JAPANESE", "OTHER", "USER"] {
        let _ = header.intern_font(lang, clean)?;
    }
    Ok(id)
}

fn intern_latin_font(header: &mut HwpxHeaderBuilder, face: &str) -> Result<u32, IoError> {
    let clean = face.trim();
    if clean.is_empty() {
        return Ok(0);
    }
    let id = header.intern_font("LATIN", clean)?;
    let _ = header.intern_font("SYMBOL", clean)?;
    Ok(id)
}

fn intern_char_pr_resolved(
    header: &mut HwpxHeaderBuilder,
    run: &ResolvedRunStyle,
) -> Result<u32, IoError> {
    let latin_face = run.font_family.as_deref().unwrap_or(DEFAULT_FONT_LATIN);
    let ea_face = run
        .font_family_east_asia
        .as_deref()
        .or(run.font_family.as_deref())
        .unwrap_or(DEFAULT_FONT_EA);
    let font_ref_hangul = intern_ea_font(header, ea_face)?;
    let font_ref_latin = intern_latin_font(header, latin_face)?;

    let height_hu = pt_to_hwpunit(f64::from(run.font_size_pt)).max(100);
    let text_color = Some(rgb_to_hex(run.color.unwrap_or(RgbColor::new(0, 0, 0))));
    let shade_color = run
        .shading_color
        .or_else(|| highlight_to_rgb(run.highlight))
        .map(rgb_to_hex);
    let underline_type = if run.underline == UnderlineStyle::None {
        "NONE"
    } else {
        "BOTTOM"
    }
    .to_owned();
    let strikeout_shape = if run.is_strike() || run.is_double_strike() {
        "SOLID"
    } else {
        "NONE"
    }
    .to_owned();

    header.intern_char_pr(HwpxCharPr {
        id: 0,
        height_hu,
        text_color,
        shade_color,
        bold: run.is_bold(),
        italic: run.is_italic(),
        underline_type,
        underline_color: run.underline_color().map(rgb_to_hex),
        strikeout_shape,
        strikeout_color: None,
        superscript: run.vertical_align == VerticalAlign::Superscript,
        subscript: run.vertical_align == VerticalAlign::Subscript,
        font_ref_hangul,
        font_ref_latin,
        spacing_hangul: 0,
        ratio_hangul: u32::from(run.horizontal_scale_pct.clamp(10, 500)),
    })
}

fn map_resolved_border_side(edge: Option<&ResolvedBorderEdge>) -> HwpxBorderSide {
    let Some(e) = edge else {
        return HwpxBorderSide::default();
    };
    let line_type = match e.val.trim().to_ascii_lowercase().as_str() {
        "" | "none" | "nil" => return HwpxBorderSide::default(),
        "dashed" | "dash" => "DASH",
        "dotted" => "DOT",
        "dotdash" => "DASH_DOT",
        "dotdotdash" => "DASH_DOT_DOT",
        "double" => "DOUBLE_SLIM",
        "triple" => "TRIPLE",
        "wave" => "WAVE",
        _ => "SOLID",
    }
    .to_owned();
    let mm = (e.width_pt * 25.4 / 72.0).clamp(0.05, 5.0);
    let width_mm = format!("{mm:.2} mm");
    let color = Some(rgb_to_hex(e.color.unwrap_or(RgbColor::new(0, 0, 0))));
    HwpxBorderSide {
        line_type,
        width_mm,
        color,
    }
}

fn intern_para_border_fill(
    header: &mut HwpxHeaderBuilder,
    para: &ResolvedParagraphStyle,
) -> Result<u32, IoError> {
    let left = map_resolved_border_side(para.borders.as_deref().and_then(|b| b.left.as_ref()));
    let right = map_resolved_border_side(para.borders.as_deref().and_then(|b| b.right.as_ref()));
    let top = map_resolved_border_side(para.borders.as_deref().and_then(|b| b.top.as_ref()));
    let bottom = map_resolved_border_side(para.borders.as_deref().and_then(|b| b.bottom.as_ref()));
    let bg_color = para.shading_color.map(rgb_to_hex);

    let has_border = [&left, &right, &top, &bottom]
        .iter()
        .any(|s| s.line_type != "NONE");
    if !has_border && bg_color.is_none() {
        return Ok(2);
    }
    header.intern_border_fill(HwpxBorderFill {
        id: 0,
        left,
        right,
        top,
        bottom,
        bg_color,
    })
}

fn intern_para_tabs(
    header: &mut HwpxHeaderBuilder,
    para: &ResolvedParagraphStyle,
) -> Result<u32, IoError> {
    if para.tab_stops.is_empty() {
        return Ok(0);
    }
    let mut items = Vec::new();
    for tab in para.tab_stops.iter() {
        let align = match tab.alignment {
            TabStopAlignment::Right => "RIGHT",
            TabStopAlignment::Center => "CENTER",
            TabStopAlignment::Decimal => "DECIMAL",
            TabStopAlignment::Clear => continue,
            _ => "LEFT",
        }
        .to_owned();
        let leader = match tab.leader {
            TabStopLeader::Dot | TabStopLeader::MiddleDot => "DOT",
            TabStopLeader::Hyphen => "DASH",
            TabStopLeader::Underscore | TabStopLeader::Heavy => "SOLID",
            TabStopLeader::None => "NONE",
        }
        .to_owned();
        items.push(HwpxTabItem {
            pos_hu: pt_to_hwpunit(tab.position_pt).max(0),
            align,
            leader,
        });
    }
    if items.is_empty() {
        return Ok(0);
    }
    header.intern_tab_pr(HwpxTabPr {
        id: 0,
        auto_tab_left: false,
        auto_tab_right: false,
        items,
    })
}

fn map_para_align(align: ParagraphAlignment) -> &'static str {
    match align {
        ParagraphAlignment::Left => "LEFT",
        ParagraphAlignment::Center => "CENTER",
        ParagraphAlignment::Right => "RIGHT",
        ParagraphAlignment::Distribute | ParagraphAlignment::ThaiDistribute => "DISTRIBUTE",
        _ => "JUSTIFY",
    }
}

fn map_line_spacing(para: &ResolvedParagraphStyle) -> (String, i64) {
    match para.line_spacing.rule {
        LineSpacingRule::Exact => (
            "FIXED".to_owned(),
            pt_to_hwpunit(para.line_spacing.value).max(50),
        ),
        LineSpacingRule::AtLeast => (
            "AT_LEAST".to_owned(),
            pt_to_hwpunit(para.line_spacing.value).max(50),
        ),
        LineSpacingRule::Auto => {
            let pct = if para.line_spacing.value > 0.0 {
                #[allow(clippy::cast_possible_truncation)]
                let p = ((para.line_spacing.value * 100.0) / 240.0).round() as i64;
                p.clamp(50, 1_000)
            } else {
                160
            };
            ("PERCENT".to_owned(), pct)
        }
    }
}

fn resolve_para_heading_fields(
    para: &ResolvedParagraphStyle,
    num_map: &BTreeMap<String, (bool, u32)>,
) -> (String, u32, u8) {
    if let Some(num_id) = para.num_id.as_deref()
        && num_id != "0"
        && let Some(&(is_bullet, hwpx_id)) = num_map.get(num_id)
    {
        let htype = if is_bullet { "BULLET" } else { "NUMBER" }.to_owned();
        let lvl = para.ilvl.unwrap_or(0).min(8);
        return (htype, hwpx_id, lvl);
    }
    if let Some(outline) = para.outline_level
        && outline <= 8
    {
        return ("OUTLINE".to_owned(), 0, outline);
    }
    ("NONE".to_owned(), 0, 0)
}

fn intern_para_pr_resolved(
    header: &mut HwpxHeaderBuilder,
    num_map: &BTreeMap<String, (bool, u32)>,
    para: &ResolvedParagraphStyle,
) -> Result<u32, IoError> {
    let border_fill_id_ref = intern_para_border_fill(header, para)?;
    let tab_pr_id_ref = intern_para_tabs(header, para)?;
    let (line_spacing_type, line_spacing_value) = map_line_spacing(para);
    let (heading_type, heading_id_ref, heading_level) = resolve_para_heading_fields(para, num_map);
    let indent_hu = if para.indent_first_line_pt > 0.0 {
        pt_to_hwpunit(para.indent_first_line_pt)
    } else if para.indent_hanging_pt > 0.0 {
        -pt_to_hwpunit(para.indent_hanging_pt)
    } else {
        0
    };

    header.intern_para_pr(HwpxParaPr {
        id: 0,
        align: map_para_align(para.alignment).to_owned(),
        left_margin_hu: pt_to_hwpunit(para.indent_left_pt),
        right_margin_hu: pt_to_hwpunit(para.indent_right_pt),
        indent_hu,
        prev_spacing_hu: pt_to_hwpunit(para.space_before_pt).max(0),
        next_spacing_hu: pt_to_hwpunit(para.space_after_pt).max(0),
        line_spacing_type,
        line_spacing_value,
        border_fill_id_ref,
        tab_pr_id_ref,
        heading_type,
        heading_id_ref,
        heading_level,
        keep_with_next: para.keep_next(),
        keep_lines: para.keep_lines(),
        page_break_before: para.page_break_before(),
        widow_orphan: para.widow_control(),
    })
}

fn map_ooxml_num_fmt_to_hwpx(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "ganada" => "GANADA",
        "chosung" => "CHOSUNG",
        "upperroman" => "ROMAN_CAPITAL",
        "lowerroman" => "ROMAN_SMALL",
        "upperletter" => "LATIN_CAPITAL",
        "lowerletter" => "LATIN_SMALL",
        "decimalenclosedcircle" => "CIRCLED_DIGIT",
        "koreancounting" => "HANGUL_PHONETIC",
        "ideographdigital" => "IDEOGRAPH",
        _ => "DIGIT",
    }
}

fn convert_ooxml_lvl_text(raw: &str, ilvl: u8) -> String {
    if raw.trim().is_empty() {
        return format!("^{}.", u16::from(ilvl) + 1);
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '%'
            && let Some(&next) = chars.peek()
            && next.is_ascii_digit()
            && next != '0'
        {
            out.push('^');
            out.push(next);
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}

#[derive(Debug, Clone)]
struct RawNumLvl {
    ilvl: u8,
    start: u32,
    num_fmt: String,
    lvl_text: String,
    align: String,
}

fn parse_raw_num_levels(container: &OoxmlElement) -> Vec<RawNumLvl> {
    let mut levels = Vec::new();
    for lvl_elem in child_elements(container).filter(|e| e.is_wml("lvl")) {
        let ilvl = parse_wml_u32(lvl_elem, "ilvl").unwrap_or(0).min(8) as u8;
        let start = find_wml_child(lvl_elem, "start")
            .and_then(|e| parse_wml_u32(e, "val"))
            .unwrap_or(1);
        let num_fmt = find_wml_child(lvl_elem, "numFmt")
            .and_then(|e| e.wml_attr("val"))
            .unwrap_or("decimal")
            .to_owned();
        let lvl_text = find_wml_child(lvl_elem, "lvlText")
            .and_then(|e| e.wml_attr("val"))
            .unwrap_or_default()
            .to_owned();
        let align = match find_wml_child(lvl_elem, "lvlJc")
            .and_then(|e| e.wml_attr("val"))
            .unwrap_or("left")
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "center" => "CENTER",
            "right" => "RIGHT",
            _ => "LEFT",
        }
        .to_owned();
        levels.push(RawNumLvl {
            ilvl,
            start,
            num_fmt,
            lvl_text,
            align,
        });
    }
    levels.sort_by_key(|l| l.ilvl);
    levels
}

fn populate_numbering(ctx: &mut HwpxExportCtx<'_>) -> Result<(), IoError> {
    let Some(num_part_id) =
        find_related_part(ctx.pkg, &ctx.doc_part, REL_TYPE_NUMBERING, "word/numbering.xml")
    else {
        return Ok(());
    };
    let Some(num_part) = ctx.pkg.part(&num_part_id) else {
        return Ok(());
    };

    let mut abstract_nums: BTreeMap<String, Vec<RawNumLvl>> = BTreeMap::new();
    let mut nums: Vec<(String, String, BTreeMap<u8, u32>)> = Vec::new();

    for child in child_elements(&num_part.root) {
        if child.is_wml("abstractNum") {
            if let Some(abs_id) = child.wml_attr("abstractNumId") {
                abstract_nums.insert(abs_id.to_owned(), parse_raw_num_levels(child));
            }
        } else if child.is_wml("num")
            && let Some(num_id) = child.wml_attr("numId")
        {
            let abs_id = find_wml_child(child, "abstractNumId")
                .and_then(|e| e.wml_attr("val"))
                .unwrap_or_default()
                .to_owned();
            let mut start_overrides = BTreeMap::new();
            for ov in child_elements(child).filter(|e| e.is_wml("lvlOverride")) {
                let ilvl = parse_wml_u32(ov, "ilvl").unwrap_or(0).min(8) as u8;
                if let Some(st) = find_wml_child(ov, "startOverride").and_then(|e| parse_wml_u32(e, "val"))
                {
                    start_overrides.insert(ilvl, st);
                }
            }
            nums.push((num_id.to_owned(), abs_id, start_overrides));
        }
    }

    for (num_id, abs_id, overrides) in nums {
        ctx.cancel.check()?;
        let mut lvls = abstract_nums.get(&abs_id).cloned().unwrap_or_default();
        for lvl in &mut lvls {
            if let Some(&ov_start) = overrides.get(&lvl.ilvl) {
                lvl.start = ov_start;
            }
        }
        let is_bullet = lvls
            .first()
            .is_some_and(|l| l.num_fmt.eq_ignore_ascii_case("bullet"));
        if is_bullet {
            let bullet_char = lvls
                .first()
                .map(|l| l.lvl_text.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("\u{2022}")
                .to_owned();
            let hwpx_id = ctx.header.intern_bullet(HwpxBullet {
                id: 0,
                char_text: bullet_char.clone(),
                level_text: bullet_char,
            })?;
            ctx.num_map.insert(num_id, (true, hwpx_id));
        } else {
            let hwpx_levels: Vec<HwpxNumberingLevel> = lvls
                .iter()
                .map(|l| HwpxNumberingLevel {
                    level: l.ilvl.saturating_add(1),
                    start: l.start,
                    num_format: map_ooxml_num_fmt_to_hwpx(&l.num_fmt).to_owned(),
                    text: convert_ooxml_lvl_text(&l.lvl_text, l.ilvl),
                    align: l.align.clone(),
                })
                .collect();
            let start = lvls.first().map_or(1, |l| l.start);
            let hwpx_id = ctx.header.intern_numbering(HwpxNumbering {
                id: 0,
                start,
                levels: hwpx_levels,
            })?;
            ctx.num_map.insert(num_id, (false, hwpx_id));
        }
    }
    Ok(())
}

fn populate_named_styles(ctx: &mut HwpxExportCtx<'_>) -> Result<(), IoError> {
    let styles = list_styles(ctx.pkg);
    for st in styles {
        ctx.cancel.check()?;
        let style_id = st.style_id;
        if style_id.eq_ignore_ascii_case("Normal") || st.is_default && st.kind == rocx_store::StyleKind::Paragraph {
            ctx.style_id_map.insert(style_id, 0);
            continue;
        }
        if st.kind == rocx_store::StyleKind::Paragraph {
            let resolved = ctx.cascade.resolve_paragraph(Some(&style_id), None, None);
            let para_pr_id_ref = intern_para_pr_resolved(&mut ctx.header, &ctx.num_map, &resolved)?;
            let char_pr_id_ref = intern_char_pr_resolved(&mut ctx.header, &resolved.default_run_style)?;
            let name = if st.name.trim().is_empty() {
                style_id.clone()
            } else {
                st.name
            };
            let hwpx_id = ctx.header.intern_style(HwpxStyle {
                id: 0,
                style_type: "PARA".to_owned(),
                name,
                eng_name: style_id.clone(),
                para_pr_id_ref,
                char_pr_id_ref,
                next_style_id_ref: 0,
            })?;
            ctx.style_id_map.insert(style_id, hwpx_id);
        }
    }
    Ok(())
}

// ============================================================================
// Sections & Headers/Footers
// ============================================================================

fn index_notes<'a>(
    pkg: &'a OoxmlPackage,
    doc_part: &PartId,
    rel_type: &str,
    fallback_path: &str,
    tag_name: &str,
) -> (PartId, BTreeMap<String, &'a OoxmlElement>) {
    let part_id = find_related_part(pkg, doc_part, rel_type, fallback_path)
        .unwrap_or_else(|| doc_part.clone());
    let mut map = BTreeMap::new();
    if let Some(part) = pkg.part(&part_id) {
        for child in child_elements(&part.root) {
            if child.is_wml(tag_name)
                && let Some(id) = child.wml_attr("id")
            {
                let trimmed = id.trim();
                let ntype = child.wml_attr("type").map(str::trim);
                if trimmed.parse::<i32>().is_ok_and(|v| v > 0)
                    && !matches!(
                        ntype,
                        Some("separator" | "continuationSeparator" | "continuationNotice")
                    )
                {
                    map.insert(trimmed.to_owned(), child);
                }
            }
        }
    }
    (part_id, map)
}

fn is_bare_sect_break_para(p: &OoxmlElement) -> bool {
    for child in child_elements(p) {
        if !child.is_wml("pPr") {
            return false;
        }
        for p_child in child_elements(child) {
            if !matches!(p_child.local_name.as_ref(), "sectPr" | "rPr" | "pPrChange") {
                return false;
            }
        }
    }
    true
}

fn split_body_sections<'a>(
    pkg: &OoxmlPackage,
    doc_part: &PartId,
    body_elem: &'a OoxmlElement,
) -> Result<Vec<BodySection<'a>>, IoError> {
    type RawSection<'a> = (Option<&'a OoxmlElement>, Vec<(&'a OoxmlElement, MceScope)>);
    let mut raw_sections: Vec<RawSection<'a>> = Vec::new();
    let mut cur_blocks: Vec<(&'a OoxmlElement, MceScope)> = Vec::new();
    let mut final_sect_pr: Option<&'a OoxmlElement> = None;

    let mce = MceContext::standard();
    let scope = MceScope::from_part_and_container(pkg.part(doc_part), body_elem);
    let logical = mce.logical_children(&body_elem.children, &scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(&scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        let child = child.as_ref();
        if child.is_wml("sectPr") {
            final_sect_pr = Some(child);
            continue;
        }
        let child_scope = item.scope.push_element(child).into_owned();
        let para_sect_pr = if child.is_wml("p") {
            find_wml_child(child, "pPr").and_then(|p| find_wml_child(p, "sectPr"))
        } else {
            None
        };
        if let Some(sp) = para_sect_pr {
            if !is_bare_sect_break_para(child) || cur_blocks.is_empty() {
                cur_blocks.push((child, child_scope));
            }
            raw_sections.push((Some(sp), std::mem::take(&mut cur_blocks)));
        } else {
            cur_blocks.push((child, child_scope));
        }
    }

    if !cur_blocks.is_empty() || raw_sections.is_empty() {
        raw_sections.push((final_sect_pr, cur_blocks));
    }

    let mut out = Vec::with_capacity(raw_sections.len());
    let mut prev_hdrs = HeaderFooterSlots::default();
    let mut prev_ftrs = HeaderFooterSlots::default();

    for (sect_pr, blocks) in raw_sections {
        let mut spec = SectionPageSpec::default();
        if let Some(sp) = sect_pr {
            parse_sect_pr(sp, pkg, doc_part, &mut spec, &prev_hdrs, &prev_ftrs);
        } else {
            spec.headers = prev_hdrs.clone();
            spec.footers = prev_ftrs.clone();
        }
        prev_hdrs = spec.headers.clone();
        prev_ftrs = spec.footers.clone();
        out.push(BodySection { spec, blocks });
    }
    Ok(out)
}

fn parse_sect_pr(
    sp: &OoxmlElement,
    pkg: &OoxmlPackage,
    doc_part: &PartId,
    spec: &mut SectionPageSpec,
    prev_hdrs: &HeaderFooterSlots,
    prev_ftrs: &HeaderFooterSlots,
) {
    if let Some(pg_sz) = find_wml_child(sp, "pgSz") {
        let w_tw = parse_wml_i32(pg_sz, "w").unwrap_or(11_906).max(720);
        let h_tw = parse_wml_i32(pg_sz, "h").unwrap_or(16_838).max(720);
        spec.width_hu = twips_to_hwpunit(w_tw);
        spec.height_hu = twips_to_hwpunit(h_tw);
        spec.landscape = pg_sz
            .wml_attr("orient")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("landscape"));
    }
    if let Some(pg_mar) = find_wml_child(sp, "pgMar") {
        if let Some(v) = parse_wml_i32(pg_mar, "top") {
            spec.mar_top_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "right") {
            spec.mar_right_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "bottom") {
            spec.mar_bottom_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "left") {
            spec.mar_left_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "header") {
            spec.mar_header_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "footer") {
            spec.mar_footer_hu = twips_to_hwpunit(v.max(0));
        }
        if let Some(v) = parse_wml_i32(pg_mar, "gutter") {
            spec.mar_gutter_hu = twips_to_hwpunit(v.max(0));
        }
    }
    if let Some(cols) = find_wml_child(sp, "cols") {
        spec.col_count = parse_wml_u32(cols, "num").unwrap_or(1).clamp(1, 45);
        if let Some(space) = parse_wml_i32(cols, "space") {
            spec.col_gap_hu = twips_to_hwpunit(space.max(0));
        }
        if cols.wml_attr("equalWidth").is_some() {
            spec.col_equal = wml_on_off(cols);
        }
    }

    spec.headers = prev_hdrs.clone();
    spec.footers = prev_ftrs.clone();
    for child in child_elements(sp) {
        if child.is_wml("headerReference") {
            assign_hf_slot(pkg, doc_part, child, &mut spec.headers);
        } else if child.is_wml("footerReference") {
            assign_hf_slot(pkg, doc_part, child, &mut spec.footers);
        }
    }
}

fn assign_hf_slot(
    pkg: &OoxmlPackage,
    doc_part: &PartId,
    elem: &OoxmlElement,
    slots: &mut HeaderFooterSlots,
) {
    let Some(rid) = elem
        .attr(&XmlNamespace::Rels, "id")
        .or_else(|| elem.wml_attr("id"))
    else {
        return;
    };
    let Some((TargetMode::Internal, target)) = resolve_rel_target(pkg, doc_part, rid) else {
        return;
    };
    let Ok(part_id) = resolve_internal_target(Some(doc_part), &target) else {
        return;
    };
    match elem.wml_attr("type").map(str::trim) {
        Some("first") => slots.first = Some(part_id),
        Some("even") => slots.even = Some(part_id),
        _ => slots.default = Some(part_id),
    }
}

fn render_section_xml(
    ctx: &mut HwpxExportCtx<'_>,
    sec: &BodySection<'_>,
    sec_idx: usize,
) -> Result<String, IoError> {
    let mut xml = String::with_capacity(2048);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        xml,
        "<hs:sec xmlns:hs=\"{HWPX_HS_NS}\" xmlns:hp=\"{HWPX_HP_NS}\" xmlns:hh=\"{HWPX_HH_NS}\" xmlns:hc=\"{HWPX_HC_NS}\">"
    );

    let sec_prefix = build_section_prefix_xml(ctx, &sec.spec, sec_idx)?;
    let mut prefix_pending = Some(sec_prefix);
    let doc_part = ctx.doc_part.clone();

    for (block, block_scope) in &sec.blocks {
        let block = *block;
        ctx.cancel.check()?;
        if block.is_wml("p") {
            let leading = prefix_pending.take();
            export_paragraph(
                ctx,
                &doc_part,
                block,
                block_scope,
                None,
                leading.as_deref(),
                &mut xml,
            )?;
        } else if block.is_wml("tbl") {
            let leading = prefix_pending.take();
            export_table_paragraph(
                ctx,
                &doc_part,
                block,
                block_scope,
                leading.as_deref(),
                &mut xml,
            )?;
        } else if block.is_wml("sdt")
            && let Some(content) = find_wml_child(block, "sdtContent")
        {
            let content_scope = block_scope.push_element(content);
            export_block_container_with_prefix(
                ctx,
                &doc_part,
                content,
                content_scope.as_ref(),
                &mut prefix_pending,
                &mut xml,
            )?;
        } else if block.is_wml("ins") || block.is_wml("moveTo") {
            export_block_container_with_prefix(
                ctx,
                &doc_part,
                block,
                block_scope,
                &mut prefix_pending,
                &mut xml,
            )?;
        }
    }

    if let Some(leading) = prefix_pending.take() {
        emit_empty_sec_anchor_para(ctx, &leading, &mut xml);
    }

    xml.push_str("</hs:sec>\n");
    Ok(xml)
}

fn export_block_container_with_prefix(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    container: &OoxmlElement,
    scope: &MceScope,
    prefix_pending: &mut Option<String>,
    out: &mut String,
) -> Result<(), IoError> {
    let mce = MceContext::standard();
    let logical = mce.logical_children(&container.children, scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        let child_scope = item.scope.push_element(child);
        if child.is_wml("p") {
            let leading = prefix_pending.take();
            export_paragraph(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                None,
                leading.as_deref(),
                out,
            )?;
        } else if child.is_wml("tbl") {
            let leading = prefix_pending.take();
            export_table_paragraph(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                leading.as_deref(),
                out,
            )?;
        } else if child.is_wml("sdt")
            && let Some(content) = find_wml_child(child, "sdtContent")
        {
            let content_scope = child_scope.push_element(content);
            export_block_container_with_prefix(
                ctx,
                owner_part,
                content,
                content_scope.as_ref(),
                prefix_pending,
                out,
            )?;
        } else if child.is_wml("ins") || child.is_wml("moveTo") {
            export_block_container_with_prefix(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                prefix_pending,
                out,
            )?;
        }
    }
    Ok(())
}

fn emit_empty_sec_anchor_para(ctx: &mut HwpxExportCtx<'_>, prefix: &str, out: &mut String) {
    let pid = ctx.next_para_id();
    let _ = writeln!(
        out,
        "<hp:p id=\"{pid}\" paraPrIDRef=\"0\" styleIDRef=\"0\" pageBreak=\"0\" columnBreak=\"0\" merged=\"0\">{prefix}</hp:p>"
    );
}

fn build_section_prefix_xml(
    ctx: &mut HwpxExportCtx<'_>,
    spec: &SectionPageSpec,
    sec_idx: usize,
) -> Result<String, IoError> {
    let landscape = if spec.landscape { "WIDELY" } else { "NARROWLY" };
    let gutter_type = if ctx.mirror_margins {
        "LEFT_RIGHT"
    } else {
        "LEFT_ONLY"
    };
    let same_sz = u8::from(spec.col_equal);
    let mut out = String::with_capacity(512);
    let _ = write!(
        out,
        "<hp:run charPrIDRef=\"0\">\
         <hp:secPr id=\"\" textDirection=\"HORIZONTAL\" spaceColumns=\"{}\" tabStop=\"8000\" outlineShapeIDRef=\"1\" memoShapeIDRef=\"0\" textVerticalWidthHead=\"0\">\
           <hp:grid lineGrid=\"0\" charGrid=\"0\" wonggojiFormat=\"0\"/>\
           <hp:startNum pageStartsOn=\"BOTH\" page=\"{}\" pic=\"0\" tbl=\"0\" equation=\"0\"/>\
           <hp:pagePr landscape=\"{landscape}\" width=\"{}\" height=\"{}\" gutterType=\"{gutter_type}\">\
             <hp:margin header=\"{}\" footer=\"{}\" gutter=\"{}\" left=\"{}\" right=\"{}\" top=\"{}\" bottom=\"{}\"/>\
           </hp:pagePr>\
         </hp:secPr>\
         <hp:ctrl>\
           <hp:colPr id=\"\" type=\"NEWSPAPER\" layout=\"LEFT\" colCount=\"{}\" sameSz=\"{same_sz}\" sameGap=\"{}\"/>",
        spec.col_gap_hu,
        if sec_idx == 0 { 1 } else { 0 },
        spec.width_hu,
        spec.height_hu,
        spec.mar_header_hu,
        spec.mar_footer_hu,
        spec.mar_gutter_hu,
        spec.mar_left_hu,
        spec.mar_right_hu,
        spec.mar_top_hu,
        spec.mar_bottom_hu,
        spec.col_count,
        spec.col_gap_hu,
    );

    emit_hf_entries(ctx, false, &spec.headers, &mut out)?;
    emit_hf_entries(ctx, true, &spec.footers, &mut out)?;

    out.push_str("</hp:ctrl></hp:run>");
    Ok(out)
}

fn emit_hf_entries(
    ctx: &mut HwpxExportCtx<'_>,
    is_footer: bool,
    slots: &HeaderFooterSlots,
    out: &mut String,
) -> Result<(), IoError> {
    let tag = if is_footer { "hp:footer" } else { "hp:header" };
    for (apply_type, part_opt) in [
        ("BOTH", slots.default.as_ref()),
        ("FIRST", slots.first.as_ref()),
        ("EVEN", slots.even.as_ref()),
    ] {
        let Some(part_id) = part_opt else {
            continue;
        };
        let Some(part) = ctx.pkg.part(part_id) else {
            continue;
        };
        let id = ctx.next_obj_id();
        let _ = write!(
            out,
            "<{tag} id=\"{id}\" applyPageType=\"{apply_type}\"><hp:subList id=\"\" textDirection=\"HORIZONTAL\" lineWrap=\"BREAK\" vertAlign=\"TOP\" linkListIDRef=\"0\" linkListNextIDRef=\"0\" textWidth=\"0\" textHeight=\"0\" hasTextRef=\"0\" hasNumRef=\"0\">"
        );
        export_story_children(ctx, part_id, &part.root, out)?;
        let _ = write!(out, "</hp:subList></{tag}>");
    }
    Ok(())
}

// ============================================================================
// Story, Paragraphs, Runs & Inlines
// ============================================================================

fn export_story_children(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    container: &OoxmlElement,
    out: &mut String,
) -> Result<(), IoError> {
    let mce = MceContext::standard();
    let scope = MceScope::from_part_and_container(ctx.pkg.part(owner_part), container);
    export_story_children_mce(ctx, owner_part, container, &mce, &scope, 0, out)
}

fn export_story_children_mce(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    container: &OoxmlElement,
    mce: &MceContext,
    scope: &MceScope,
    depth: usize,
    out: &mut String,
) -> Result<(), IoError> {
    let mut wrote_any = false;
    let logical = mce.logical_children(&container.children, scope, depth, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        ctx.cancel.check()?;
        let child_scope = item.scope.push_element(child);
        if child.is_wml("p") {
            export_paragraph(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                None,
                None,
                out,
            )?;
            wrote_any = true;
        } else if child.is_wml("tbl") {
            export_table_paragraph(ctx, owner_part, child, child_scope.as_ref(), None, out)?;
            wrote_any = true;
        } else if child.is_wml("sdt")
            && let Some(content) = find_wml_child(child, "sdtContent")
        {
            let content_scope = child_scope.push_element(content);
            export_story_children_mce(
                ctx,
                owner_part,
                content,
                mce,
                content_scope.as_ref(),
                depth + 1,
                out,
            )?;
            wrote_any = true;
        } else if child.is_wml("ins") || child.is_wml("moveTo") {
            export_story_children_mce(
                ctx,
                owner_part,
                child,
                mce,
                child_scope.as_ref(),
                depth + 1,
                out,
            )?;
            wrote_any = true;
        }
    }
    if !wrote_any && depth == 0 {
        let pid = ctx.next_para_id();
        let _ = write!(
            out,
            "<hp:p id=\"{pid}\" paraPrIDRef=\"0\" styleIDRef=\"0\" pageBreak=\"0\" columnBreak=\"0\" merged=\"0\"/>"
        );
    }
    Ok(())
}

fn export_paragraph(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    p_elem: &OoxmlElement,
    scope: &MceScope,
    table_ctx: Option<&TableCellStyleContext<'_>>,
    leading_run_xml: Option<&str>,
    out: &mut String,
) -> Result<(), IoError> {
    let p_pr = find_wml_child(p_elem, "pPr");
    let p_style_id = p_pr
        .and_then(|p| find_wml_child(p, "pStyle"))
        .and_then(|ps| ps.wml_attr("val"));
    let resolved_para = ctx
        .cascade
        .resolve_paragraph(p_style_id, p_pr, table_ctx);

    let para_pr_id = intern_para_pr_resolved(&mut ctx.header, &ctx.num_map, &resolved_para)?;
    let style_id = resolved_para
        .style_id
        .as_deref()
        .and_then(|sid| ctx.style_id_map.get(sid).copied())
        .unwrap_or(0);
    let page_break = u8::from(resolved_para.page_break_before());
    let column_break = u8::from(has_column_break(p_elem));
    let pid = ctx.next_para_id();

    let _ = write!(
        out,
        "<hp:p id=\"{pid}\" paraPrIDRef=\"{para_pr_id}\" styleIDRef=\"{style_id}\" pageBreak=\"{page_break}\" columnBreak=\"{column_break}\" merged=\"0\">"
    );
    if let Some(leading) = leading_run_xml {
        out.push_str(leading);
    }

    let mce = MceContext::standard();
    let mut runs_xml = String::new();
    let logical = mce.logical_children(&p_elem.children, scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        ctx.cancel.check()?;
        export_para_child(
            ctx,
            owner_part,
            child,
            &resolved_para.default_run_style,
            item.scope,
            &mut runs_xml,
        )?;
    }
    if runs_xml.is_empty() && leading_run_xml.is_none() {
        let char_pr_id = intern_char_pr_resolved(&mut ctx.header, &resolved_para.default_run_style)?;
        let _ = write!(out, "<hp:run charPrIDRef=\"{char_pr_id}\"/>");
    } else {
        out.push_str(&runs_xml);
    }
    out.push_str("</hp:p>\n");
    Ok(())
}

fn has_column_break(p_elem: &OoxmlElement) -> bool {
    child_elements(p_elem)
        .filter(|e| e.is_wml("r"))
        .flat_map(child_elements)
        .any(|c| c.is_wml("br") && c.wml_attr("type") == Some("column"))
}

fn export_para_child(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    child: &OoxmlElement,
    base_run: &ResolvedRunStyle,
    scope: &MceScope,
    out: &mut String,
) -> Result<(), IoError> {
    if child.is_wml("pPr") || child.is_wml("del") || child.is_wml("moveFrom") {
        return Ok(());
    }
    let child_scope = scope.push_element(child);
    if child.is_wml("r") {
        return export_run(ctx, owner_part, child, base_run, child_scope.as_ref(), out);
    }
    if child.is_wml("hyperlink") {
        return export_hyperlink(ctx, owner_part, child, base_run, child_scope.as_ref(), out);
    }
    if child.is_wml("bookmarkStart") {
        return export_bookmark_start(ctx, child, out);
    }
    if child.is_wml("fldSimple") {
        return export_fld_simple(ctx, owner_part, child, base_run, child_scope.as_ref(), out);
    }
    if child.is_wml("ins") || child.is_wml("moveTo") {
        let mce = MceContext::standard();
        let logical = mce.logical_children(&child.children, child_scope.as_ref(), 0, MAX_MCE_DEPTH);
        for item in logical.iter(child_scope.as_ref()) {
            if let Some(inner) = item.node.as_element() {
                export_para_child(ctx, owner_part, inner, base_run, item.scope, out)?;
            }
        }
        return Ok(());
    }
    if child.is_wml("sdt")
        && let Some(content) = find_wml_child(child, "sdtContent")
    {
        let content_scope = child_scope.push_element(content);
        let mce = MceContext::standard();
        let logical =
            mce.logical_children(&content.children, content_scope.as_ref(), 0, MAX_MCE_DEPTH);
        for item in logical.iter(content_scope.as_ref()) {
            if let Some(inner) = item.node.as_element() {
                export_para_child(ctx, owner_part, inner, base_run, item.scope, out)?;
            }
        }
        return Ok(());
    }
    if child.namespace == XmlNamespace::Omml {
        warn_loss(
            &mut ctx.warnings,
            Some(owner_part.as_str()),
            "omitted OMML math equation during HWPX export",
        );
    }
    Ok(())
}

fn export_hyperlink(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    hl_elem: &OoxmlElement,
    base_run: &ResolvedRunStyle,
    scope: &MceScope,
    out: &mut String,
) -> Result<(), IoError> {
    let raw_url = hl_elem
        .attr(&XmlNamespace::Rels, "id")
        .or_else(|| hl_elem.wml_attr("id"))
        .and_then(|rid| resolve_rel_target(ctx.pkg, owner_part, rid))
        .and_then(|(mode, target)| (mode == TargetMode::External).then_some(target));

    let clean_url = raw_url.as_deref().and_then(sanitize_hyperlink_url);
    let mce = MceContext::standard();
    let logical = mce.logical_children(&hl_elem.children, scope, 0, MAX_MCE_DEPTH);
    let Some(url) = clean_url else {
        if raw_url.is_some() {
            warn_loss(
                &mut ctx.warnings,
                Some(owner_part.as_str()),
                "stripped unsafe hyperlink URL during HWPX export",
            );
        } else if hl_elem.wml_attr("anchor").is_some() {
            warn_loss(
                &mut ctx.warnings,
                Some(owner_part.as_str()),
                "stripped internal anchor hyperlink to plain text during HWPX export",
            );
        }
        for item in logical.iter(scope) {
            if let Some(child) = item.node.as_element() {
                export_para_child(ctx, owner_part, child, base_run, item.scope, out)?;
            }
        }
        return Ok(());
    };

    let fid = ctx.next_field_id();
    let esc_url = esc_text_val(&url)?;
    let _ = write!(
        out,
        "<hp:run charPrIDRef=\"0\"><hp:ctrl><hp:fieldBegin id=\"{fid}\" type=\"HYPERLINK\" name=\"\" editable=\"0\" dirty=\"1\" zorder=\"-1\" fieldid=\"{fid}\"><hp:parameters count=\"2\" name=\"\"><hp:stringParam name=\"Command\">{esc_url}</hp:stringParam><hp:stringParam name=\"Path\">{esc_url}</hp:stringParam></hp:parameters></hp:fieldBegin></hp:ctrl></hp:run>"
    );
    for item in logical.iter(scope) {
        if let Some(child) = item.node.as_element() {
            export_para_child(ctx, owner_part, child, base_run, item.scope, out)?;
        }
    }
    let _ = write!(
        out,
        "<hp:run charPrIDRef=\"0\"><hp:ctrl><hp:fieldEnd beginIDRef=\"{fid}\" fieldid=\"{fid}\"/></hp:ctrl></hp:run>"
    );
    Ok(())
}

fn export_bookmark_start(
    ctx: &mut HwpxExportCtx<'_>,
    bm: &OoxmlElement,
    out: &mut String,
) -> Result<(), IoError> {
    let Some(name) = bm.wml_attr("name").map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    if name == "_GoBack" {
        return Ok(());
    }
    let esc_name = esc_attr_val(name)?;
    let _ = ctx;
    let _ = write!(
        out,
        "<hp:run charPrIDRef=\"0\"><hp:ctrl><hp:bookmark name=\"{esc_name}\"/></hp:ctrl></hp:run>"
    );
    Ok(())
}

fn export_fld_simple(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    fld: &OoxmlElement,
    base_run: &ResolvedRunStyle,
    scope: &MceScope,
    out: &mut String,
) -> Result<(), IoError> {
    let instr = fld.wml_attr("instr").unwrap_or_default();
    let cmd = instr.split_whitespace().next().unwrap_or_default();
    if cmd.eq_ignore_ascii_case("PAGE") {
        out.push_str("<hp:run charPrIDRef=\"0\"><hp:ctrl><hp:pageNum pos=\"TOP_LEFT\" formatType=\"DIGIT\" sideChar=\"\"/></hp:ctrl></hp:run>");
        return Ok(());
    }
    let mce = MceContext::standard();
    let logical = mce.logical_children(&fld.children, scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        if let Some(child) = item.node.as_element() {
            export_para_child(ctx, owner_part, child, base_run, item.scope, out)?;
        }
    }
    Ok(())
}

fn export_run(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    r_elem: &OoxmlElement,
    base_run: &ResolvedRunStyle,
    scope: &MceScope,
    out: &mut String,
) -> Result<(), IoError> {
    let r_pr = find_wml_child(r_elem, "rPr");
    let r_style_id = r_pr
        .and_then(|p| find_wml_child(p, "rStyle"))
        .and_then(|rs| rs.wml_attr("val"));
    let resolved_run = ctx.cascade.resolve_run(base_run, r_style_id, r_pr);
    let char_pr_id = intern_char_pr_resolved(&mut ctx.header, &resolved_run)?;

    let mce = MceContext::standard();
    let logical = mce.logical_children(&r_elem.children, scope, 0, MAX_MCE_DEPTH);
    let mut inner = String::new();
    for item in logical.iter(scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        ctx.cancel.check()?;
        export_run_child(ctx, owner_part, child, &mut inner)?;
    }
    if !inner.is_empty() {
        let _ = write!(out, "<hp:run charPrIDRef=\"{char_pr_id}\">{inner}</hp:run>");
    }
    Ok(())
}

fn export_run_child(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    child: &OoxmlElement,
    out: &mut String,
) -> Result<(), IoError> {
    if child.is_wml("rPr")
        || child.is_wml("footnoteRef")
        || child.is_wml("endnoteRef")
        || child.is_wml("fldChar")
        || child.is_wml("instrText")
    {
        return Ok(());
    }
    if child.is_wml("t") {
        return emit_hwpx_text(&collect_text(child), out);
    }
    if child.is_wml("tab") {
        out.push_str("<hp:tab/>");
        return Ok(());
    }
    if child.is_wml("br") {
        match child.wml_attr("type").map(str::trim) {
            Some("page") => out.push_str("<hp:pageBreak/>"),
            Some("column") => {}
            _ => out.push_str("<hp:lineBreak/>"),
        }
        return Ok(());
    }
    if child.is_wml("drawing") {
        return export_w_drawing(ctx, owner_part, child, out);
    }
    if child.is_wml("footnoteReference") {
        if let Some(id) = child.wml_attr("id") {
            return export_note_ref(ctx, id.trim(), false, out);
        }
        return Ok(());
    }
    if child.is_wml("endnoteReference") {
        if let Some(id) = child.wml_attr("id") {
            return export_note_ref(ctx, id.trim(), true, out);
        }
        return Ok(());
    }
    if child.is_wml("pict") || child.is_wml("object") || child.is_wml("control") {
        warn_loss(
            &mut ctx.warnings,
            Some(owner_part.as_str()),
            format!("omitted unsupported `<w:{}>` element in HWPX export", child.local_name),
        );
    }
    Ok(())
}

fn emit_hwpx_text(text: &str, out: &mut String) -> Result<(), IoError> {
    if text.is_empty() {
        return Ok(());
    }
    let mut chunk = String::new();
    for ch in text.chars() {
        match ch {
            '\u{00A0}' => {
                flush_t_chunk(&mut chunk, out)?;
                out.push_str("<hp:nbSpace/>");
            }
            '\u{3000}' => {
                flush_t_chunk(&mut chunk, out)?;
                out.push_str("<hp:fwSpace/>");
            }
            _ => chunk.push(ch),
        }
    }
    flush_t_chunk(&mut chunk, out)
}

fn flush_t_chunk(chunk: &mut String, out: &mut String) -> Result<(), IoError> {
    if chunk.is_empty() {
        return Ok(());
    }
    let esc = esc_text_val(chunk)?;
    let _ = write!(out, "<hp:t>{esc}</hp:t>");
    chunk.clear();
    Ok(())
}

fn export_note_ref(
    ctx: &mut HwpxExportCtx<'_>,
    note_id: &str,
    is_endnote: bool,
    out: &mut String,
) -> Result<(), IoError> {
    if ctx.note_depth >= MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX note nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    let (note_part, note_elem) = if is_endnote {
        (ctx.endnotes_part.clone(), ctx.endnotes.get(note_id).copied())
    } else {
        (ctx.footnotes_part.clone(), ctx.footnotes.get(note_id).copied())
    };
    let Some(elem) = note_elem else {
        return Ok(());
    };
    let num = ctx.next_note_num();
    let tag = if is_endnote { "hp:endNote" } else { "hp:footNote" };
    let _ = write!(
        out,
        "<hp:ctrl><{tag} number=\"{num}\" suffixChar=\"41\" instId=\"{num}\"><hp:subList id=\"\" textDirection=\"HORIZONTAL\" lineWrap=\"BREAK\" vertAlign=\"TOP\" linkListIDRef=\"0\" linkListNextIDRef=\"0\" textWidth=\"0\" textHeight=\"0\" hasTextRef=\"0\" hasNumRef=\"0\">"
    );
    ctx.note_depth += 1;
    let res = export_story_children(ctx, &note_part, elem, out);
    ctx.note_depth -= 1;
    res?;
    let _ = write!(out, "</hp:subList></{tag}></hp:ctrl>");
    Ok(())
}

// ============================================================================
// Images (<w:drawing> -> <hp:pic>)
// ============================================================================

fn find_descendant<'a>(elem: &'a OoxmlElement, ns: &XmlNamespace, local: &str) -> Option<&'a OoxmlElement> {
    for child in child_elements(elem) {
        if child.namespace == *ns && child.local_name.as_ref() == local {
            return Some(child);
        }
        if let Some(found) = find_descendant(child, ns, local) {
            return Some(found);
        }
    }
    None
}

fn export_w_drawing(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    drawing: &OoxmlElement,
    out: &mut String,
) -> Result<(), IoError> {
    let Some(blip) = find_descendant(drawing, &XmlNamespace::DrawingMl, "blip") else {
        warn_loss(
            &mut ctx.warnings,
            Some(owner_part.as_str()),
            "omitted non-raster drawing or shape during HWPX export",
        );
        return Ok(());
    };
    let Some(embed_rid) = blip.attr(&XmlNamespace::Rels, "embed") else {
        if blip.attr(&XmlNamespace::Rels, "link").is_some() {
            warn_loss(
                &mut ctx.warnings,
                Some(owner_part.as_str()),
                "omitted external linked image during HWPX export",
            );
        }
        return Ok(());
    };
    let Some((TargetMode::Internal, target)) = resolve_rel_target(ctx.pkg, owner_part, embed_rid)
    else {
        warn_loss(
            &mut ctx.warnings,
            Some(owner_part.as_str()),
            "omitted drawing with unresolved image relationship during HWPX export",
        );
        return Ok(());
    };
    let Ok(part_id) = resolve_internal_target(Some(owner_part), &target) else {
        warn_loss(
            &mut ctx.warnings,
            Some(owner_part.as_str()),
            "omitted drawing with invalid internal image target during HWPX export",
        );
        return Ok(());
    };
    let reg_args = MediaRegisterArgs {
        pkg: ctx.pkg,
        max_part_bytes: ctx.limits.max_part_bytes,
        cancel: ctx.cancel,
    };
    let Some(RegisteredHwpxMedia {
        item_id: bin_id,
        natural_pt,
    }) = ctx
        .media
        .register_part(&reg_args, &part_id, &mut ctx.warnings)?
    else {
        return Ok(());
    };

    let (w_hu, h_hu) = resolve_drawing_size_hu(drawing, natural_pt);
    let pic_id = ctx.next_obj_id();
    let cx = w_hu / 2;
    let cy = h_hu / 2;
    let _ = write!(
        out,
        "<hp:pic id=\"{pic_id}\" zOrder=\"0\" numberingType=\"PICTURE\" textWrap=\"TOP_AND_BOTTOM\" textFlow=\"BOTH_SIDES\" lock=\"0\" dropcapstyle=\"None\" href=\"\" groupLevel=\"0\" instid=\"{pic_id}\" reverse=\"0\">\
           <hp:offset x=\"0\" y=\"0\"/>\
           <hp:orgSz width=\"{w_hu}\" height=\"{h_hu}\"/>\
           <hp:curSz width=\"{w_hu}\" height=\"{h_hu}\"/>\
           <hp:flip horizontal=\"0\" vertical=\"0\"/>\
           <hp:rotationInfo angle=\"0\" centerX=\"{cx}\" centerY=\"{cy}\" rotateimage=\"1\"/>\
           <hp:renderingInfo><hc:transMatrix e1=\"1\" e2=\"0\" e3=\"0\" e4=\"0\" e5=\"1\" e6=\"0\"/><hc:scaMatrix e1=\"1\" e2=\"0\" e3=\"0\" e4=\"0\" e5=\"1\" e6=\"0\"/><hc:rotMatrix e1=\"1\" e2=\"0\" e3=\"0\" e4=\"0\" e5=\"1\" e6=\"0\"/></hp:renderingInfo>\
           <hc:img binaryItemIDRef=\"{bin_id}\" bright=\"0\" contrast=\"0\" effect=\"REAL_PIC\" alpha=\"0\"/>\
           <hp:imgRect><hc:pt0 x=\"0\" y=\"0\"/><hc:pt1 x=\"{w_hu}\" y=\"0\"/><hc:pt2 x=\"{w_hu}\" y=\"{h_hu}\"/><hc:pt3 x=\"0\" y=\"{h_hu}\"/></hp:imgRect>\
           <hp:imgClip left=\"0\" right=\"{w_hu}\" top=\"0\" bottom=\"{h_hu}\"/>\
           <hp:inMargin left=\"0\" right=\"0\" top=\"0\" bottom=\"0\"/>\
           <hp:imgDim dimwidth=\"{w_hu}\" dimheight=\"{h_hu}\"/>\
           <hp:sz width=\"{w_hu}\" widthRelTo=\"ABSOLUTE\" height=\"{h_hu}\" heightRelTo=\"ABSOLUTE\" protect=\"0\"/>\
           <hp:pos treatAsChar=\"1\" affectLSpacing=\"0\" flowWithText=\"1\" allowOverlap=\"0\" holdAnchorAndSO=\"0\" vertRelTo=\"PARA\" horzRelTo=\"COLUMN\" vertAlign=\"TOP\" horzAlign=\"LEFT\" vertOffset=\"0\" horzOffset=\"0\"/>\
           <hp:outMargin left=\"0\" right=\"0\" top=\"0\" bottom=\"0\"/>\
         </hp:pic>"
    );
    Ok(())
}

fn resolve_drawing_size_hu(drawing: &OoxmlElement, natural_pt: Option<(f64, f64)>) -> (i64, i64) {
    if let Some(ext) = find_descendant(drawing, &XmlNamespace::Wp, "extent") {
        let cx = parse_i64_attr_any(ext, "cx").unwrap_or(0);
        let cy = parse_i64_attr_any(ext, "cy").unwrap_or(0);
        if cx > 0 && cy > 0 {
            return (emu_to_hwpunit(cx).max(100), emu_to_hwpunit(cy).max(100));
        }
    }
    if let Some((w_pt, h_pt)) = natural_pt {
        #[allow(clippy::cast_possible_truncation)]
        let cx = (w_pt * EMU_PER_PT).round() as i64;
        #[allow(clippy::cast_possible_truncation)]
        let cy = (h_pt * EMU_PER_PT).round() as i64;
        return (emu_to_hwpunit(cx).max(100), emu_to_hwpunit(cy).max(100));
    }
    (DEFAULT_PIC_W_HU, DEFAULT_PIC_H_HU)
}

fn classify_raster_media(bytes: &[u8], path: &str) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some(("png", "image/png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("jpg", "image/jpeg"));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(("gif", "image/gif"));
    }
    if bytes.starts_with(b"BM") {
        return Some(("bmp", "image/bmp"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("webp", "image/webp"));
    }
    match path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).as_deref() {
        Some("png") => Some(("png", "image/png")),
        Some("jpg") => Some(("jpg", "image/jpeg")),
        Some("jpeg") => Some(("jpeg", "image/jpeg")),
        Some("gif") => Some(("gif", "image/gif")),
        Some("bmp") => Some(("bmp", "image/bmp")),
        Some("webp") => Some(("webp", "image/webp")),
        _ => None,
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        let _ = write!(out, "{b:02x}");
    }
    out
}

// ============================================================================
// Tables (<w:tbl> -> <hp:tbl>)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VMergeKind {
    None,
    Restart,
    Continue,
}

struct PlannedCell<'a> {
    elem: &'a OoxmlElement,
    mce_scope: MceScope,
    col_start: usize,
    grid_span: usize,
    row_span: usize,
    is_covered_vmerge: bool,
    last_extended_row: Option<usize>,
}

struct PlannedRow<'a> {
    height_hu: i64,
    is_header: bool,
    cells: Vec<PlannedCell<'a>>,
}

#[derive(Debug, Clone, Default)]
struct TableBorderBox {
    top: HwpxBorderSide,
    left: HwpxBorderSide,
    bottom: HwpxBorderSide,
    right: HwpxBorderSide,
    inside_h: HwpxBorderSide,
    inside_v: HwpxBorderSide,
}

fn export_table_paragraph(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    tbl: &OoxmlElement,
    tbl_scope: &MceScope,
    leading_run_xml: Option<&str>,
    out: &mut String,
) -> Result<(), IoError> {
    let pid = ctx.next_para_id();
    let _ = write!(
        out,
        "<hp:p id=\"{pid}\" paraPrIDRef=\"0\" styleIDRef=\"0\" pageBreak=\"0\" columnBreak=\"0\" merged=\"0\">"
    );
    if let Some(leading) = leading_run_xml {
        out.push_str(leading);
    }
    out.push_str("<hp:run charPrIDRef=\"0\">");
    export_table(ctx, owner_part, tbl, tbl_scope, out)?;
    out.push_str("</hp:run></hp:p>\n");
    Ok(())
}

fn export_table(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    tbl: &OoxmlElement,
    tbl_scope: &MceScope,
    out: &mut String,
) -> Result<(), IoError> {
    if ctx.table_depth >= MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    let mce = MceContext::standard();
    let rows_raw: Vec<(&OoxmlElement, MceScope)> = mce
        .logical_children(&tbl.children, tbl_scope, 0, MAX_MCE_DEPTH)
        .iter(tbl_scope)
        .filter_map(|item| {
            item.node
                .as_element()
                .filter(|e| e.is_wml("tr"))
                .map(|e| (e.as_ref(), item.scope.push_element(e.as_ref()).into_owned()))
        })
        .collect();
    if rows_raw.len() > MAX_HWPX_TABLE_ROWS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table row count {} exceeds MAX_HWPX_TABLE_ROWS {MAX_HWPX_TABLE_ROWS}",
            rows_raw.len()
        )));
    }

    let mut grid_cols = parse_tbl_grid(tbl);
    let planned_rows = plan_table_rows(&rows_raw, grid_cols.len(), &mce)?;
    let max_cols = planned_rows
        .iter()
        .filter_map(|r| r.cells.last().map(|c| c.col_start + c.grid_span))
        .max()
        .unwrap_or(1)
        .max(grid_cols.len());
    if max_cols > MAX_HWPX_TABLE_COLS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table col count {max_cols} exceeds MAX_HWPX_TABLE_COLS {MAX_HWPX_TABLE_COLS}"
        )));
    }
    while grid_cols.len() < max_cols {
        grid_cols.push(DEFAULT_COL_WIDTH_TWIPS);
    }

    let tbl_pr = find_wml_child(tbl, "tblPr");
    let tbl_style_id = tbl_pr
        .and_then(|p| find_wml_child(p, "tblStyle"))
        .and_then(|s| s.wml_attr("val"))
        .map(str::to_owned);
    let tbl_look = tbl_pr
        .and_then(|p| find_wml_child(p, "tblLook"))
        .map(TableLookFlags::from_element)
        .unwrap_or_default();
    let tbl_box = parse_table_borders(tbl_pr.and_then(|p| find_wml_child(p, "tblBorders")), &ctx.theme);
    let tbl_bg = tbl_pr
        .and_then(|p| find_wml_child(p, "shd"))
        .and_then(|s| resolve_shd_hex(s, &ctx.theme));
    let tbl_bf_id = ctx.header.intern_border_fill(HwpxBorderFill {
        id: 0,
        left: tbl_box.left.clone(),
        right: tbl_box.right.clone(),
        top: tbl_box.top.clone(),
        bottom: tbl_box.bottom.clone(),
        bg_color: tbl_bg.clone(),
    })?;
    let tbl_margins_hu = parse_cell_margins_hu(tbl_pr.and_then(|p| find_wml_child(p, "tblCellMar")));

    let total_w_hu: i64 = grid_cols.iter().map(|&w| twips_to_hwpunit(w)).sum();
    let total_h_hu: i64 = planned_rows.iter().map(|r| r.height_hu).sum();
    let repeat_header = u8::from(planned_rows.first().is_some_and(|r| r.is_header));
    let tbl_id = ctx.next_obj_id();

    let _ = write!(
        out,
        "<hp:tbl id=\"{tbl_id}\" zOrder=\"0\" numberingType=\"TABLE\" textWrap=\"TOP_AND_BOTTOM\" textFlow=\"BOTH_SIDES\" lock=\"0\" dropcapstyle=\"None\" pageBreak=\"CELL\" repeatHeader=\"{repeat_header}\" rowCnt=\"{}\" colCnt=\"{max_cols}\" cellSpacing=\"0\" borderFillIDRef=\"{tbl_bf_id}\" noAdjust=\"0\">\
         <hp:sz width=\"{total_w_hu}\" widthRelTo=\"ABSOLUTE\" height=\"{total_h_hu}\" heightRelTo=\"ABSOLUTE\" protect=\"0\"/>\
         <hp:pos treatAsChar=\"1\" affectLSpacing=\"0\" flowWithText=\"1\" allowOverlap=\"0\" holdAnchorAndSO=\"0\" vertRelTo=\"PARA\" horzRelTo=\"COLUMN\" vertAlign=\"TOP\" horzAlign=\"LEFT\" vertOffset=\"0\" horzOffset=\"0\"/>\
         <hp:outMargin left=\"0\" right=\"0\" top=\"0\" bottom=\"0\"/>\
         <hp:inMargin left=\"0\" right=\"0\" top=\"0\" bottom=\"0\"/>",
        planned_rows.len(),
    );

    ctx.table_depth += 1;
    let row_count = planned_rows.len();
    let cell_ctx_args = TableRenderArgs {
        owner_part,
        grid_cols: &grid_cols,
        row_count,
        col_count: max_cols,
        tbl_box: &tbl_box,
        tbl_bg: tbl_bg.as_deref(),
        tbl_margins_hu,
        tbl_style_id: tbl_style_id.as_deref(),
        tbl_look,
    };
    let render_res = emit_table_rows(ctx, &planned_rows, &cell_ctx_args, out);
    ctx.table_depth -= 1;
    render_res?;

    out.push_str("</hp:tbl>");
    Ok(())
}

struct TableRenderArgs<'a> {
    owner_part: &'a PartId,
    grid_cols: &'a [i32],
    row_count: usize,
    col_count: usize,
    tbl_box: &'a TableBorderBox,
    tbl_bg: Option<&'a str>,
    tbl_margins_hu: (i64, i64, i64, i64),
    tbl_style_id: Option<&'a str>,
    tbl_look: TableLookFlags,
}

fn emit_table_rows(
    ctx: &mut HwpxExportCtx<'_>,
    planned_rows: &[PlannedRow<'_>],
    args: &TableRenderArgs<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    for (r_idx, row) in planned_rows.iter().enumerate() {
        ctx.cancel.check()?;
        out.push_str("<hp:tr>");
        for cell in &row.cells {
            if cell.is_covered_vmerge {
                continue;
            }
            let row_end = (r_idx + cell.row_span).min(planned_rows.len());
            let span_height_hu: i64 = planned_rows[r_idx..row_end]
                .iter()
                .map(|r| r.height_hu)
                .sum();
            emit_table_cell(ctx, r_idx, span_height_hu, cell, args, out)?;
        }
        out.push_str("</hp:tr>");
    }
    Ok(())
}

fn emit_table_cell(
    ctx: &mut HwpxExportCtx<'_>,
    r_idx: usize,
    span_height_hu: i64,
    cell: &PlannedCell<'_>,
    args: &TableRenderArgs<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let tc_pr = find_wml_child(cell.elem, "tcPr");
    let cell_bf = resolve_cell_border_fill(
        tc_pr,
        r_idx,
        cell,
        args,
        &ctx.theme,
    );
    let bf_id = ctx.header.intern_border_fill(cell_bf)?;

    let col_end = (cell.col_start + cell.grid_span).min(args.grid_cols.len());
    let span_w_tw: i32 = args.grid_cols[cell.col_start..col_end].iter().sum();
    let tc_w_hu = tc_pr
        .and_then(|p| find_wml_child(p, "tcW"))
        .filter(|w| w.wml_attr("type").is_none_or(|t| t == "dxa"))
        .and_then(|w| parse_wml_i32(w, "w"))
        .map_or_else(|| twips_to_hwpunit(span_w_tw), twips_to_hwpunit)
        .max(100);
    let (m_top, m_left, m_bottom, m_right) = tc_pr
        .and_then(|p| find_wml_child(p, "tcMar"))
        .map_or(args.tbl_margins_hu, |m| parse_cell_margins_hu(Some(m)));

    let _ = write!(
        out,
        "<hp:tc name=\"\" header=\"0\" hasMargin=\"1\" protect=\"0\" editable=\"0\" dirty=\"0\" borderFillIDRef=\"{bf_id}\">\
         <hp:subList id=\"\" textDirection=\"HORIZONTAL\" lineWrap=\"BREAK\" vertAlign=\"TOP\" linkListIDRef=\"0\" linkListNextIDRef=\"0\" textWidth=\"0\" textHeight=\"0\" hasTextRef=\"0\" hasNumRef=\"0\">"
    );

    let cell_style_ctx = TableCellStyleContext {
        table_style_id: args.tbl_style_id,
        tbl_look: args.tbl_look,
        row_index: r_idx,
        row_count: args.row_count,
        col_index: cell.col_start,
        col_count: args.col_count,
    };
    emit_cell_blocks(
        ctx,
        args.owner_part,
        cell.elem,
        &cell.mce_scope,
        &cell_style_ctx,
        out,
    )?;

    let _ = write!(
        out,
        "</hp:subList>\
         <hp:cellAddr colAddr=\"{}\" rowAddr=\"{r_idx}\"/>\
         <hp:cellSpan colSpan=\"{}\" rowSpan=\"{}\"/>\
         <hp:cellSz width=\"{tc_w_hu}\" height=\"{span_height_hu}\"/>\
         <hp:cellMargin left=\"{m_left}\" right=\"{m_right}\" top=\"{m_top}\" bottom=\"{m_bottom}\"/>\
         </hp:tc>",
        cell.col_start, cell.grid_span, cell.row_span,
    );
    Ok(())
}

fn emit_cell_blocks(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    tc_elem: &OoxmlElement,
    cell_scope: &MceScope,
    cell_style_ctx: &TableCellStyleContext<'_>,
    out: &mut String,
) -> Result<(), IoError> {
    let wrote = emit_cell_blocks_inner(
        ctx,
        owner_part,
        tc_elem,
        cell_scope,
        cell_style_ctx,
        out,
    )?;
    if !wrote {
        let pid = ctx.next_para_id();
        let _ = write!(
            out,
            "<hp:p id=\"{pid}\" paraPrIDRef=\"0\" styleIDRef=\"0\" pageBreak=\"0\" columnBreak=\"0\" merged=\"0\"/>"
        );
    }
    Ok(())
}

fn emit_cell_blocks_inner(
    ctx: &mut HwpxExportCtx<'_>,
    owner_part: &PartId,
    container: &OoxmlElement,
    scope: &MceScope,
    cell_style_ctx: &TableCellStyleContext<'_>,
    out: &mut String,
) -> Result<bool, IoError> {
    let mce = MceContext::standard();
    let mut wrote = false;
    let logical = mce.logical_children(&container.children, scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        let child_scope = item.scope.push_element(child);
        if child.is_wml("p") {
            export_paragraph(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                Some(cell_style_ctx),
                None,
                out,
            )?;
            wrote = true;
        } else if child.is_wml("tbl") {
            export_table_paragraph(ctx, owner_part, child, child_scope.as_ref(), None, out)?;
            wrote = true;
        } else if child.is_wml("sdt")
            && let Some(content) = find_wml_child(child, "sdtContent")
        {
            let content_scope = child_scope.push_element(content);
            wrote |= emit_cell_blocks_inner(
                ctx,
                owner_part,
                content,
                content_scope.as_ref(),
                cell_style_ctx,
                out,
            )?;
        } else if child.is_wml("ins") || child.is_wml("moveTo") {
            wrote |= emit_cell_blocks_inner(
                ctx,
                owner_part,
                child,
                child_scope.as_ref(),
                cell_style_ctx,
                out,
            )?;
        }
    }
    Ok(wrote)
}

fn parse_tbl_grid(tbl: &OoxmlElement) -> Vec<i32> {
    let Some(grid) = find_wml_child(tbl, "tblGrid") else {
        return Vec::new();
    };
    child_elements(grid)
        .filter(|e| e.is_wml("gridCol"))
        .map(|col| parse_wml_i32(col, "w").unwrap_or(DEFAULT_COL_WIDTH_TWIPS).max(120))
        .collect()
}

fn plan_table_rows<'a>(
    rows_raw: &[(&'a OoxmlElement, MceScope)],
    grid_len: usize,
    mce: &MceContext,
) -> Result<Vec<PlannedRow<'a>>, IoError> {
    let mut planned: Vec<PlannedRow<'a>> = Vec::with_capacity(rows_raw.len());
    let mut active_vmerge: Vec<Option<(usize, usize)>> = vec![None; grid_len];

    for (r_idx, (tr, tr_scope)) in rows_raw.iter().enumerate() {
        let tr_pr = find_wml_child(tr, "trPr");
        let is_header = tr_pr.is_some_and(|p| find_wml_child(p, "tblHeader").is_some_and(wml_on_off));
        let height_hu = tr_pr
            .and_then(|p| find_wml_child(p, "trHeight"))
            .and_then(|h| parse_wml_i32(h, "val"))
            .map_or(1_000, |tw| twips_to_hwpunit(tw.max(100)));
        let grid_before = tr_pr
            .and_then(|p| find_wml_child(p, "gridBefore"))
            .and_then(|g| parse_wml_u32(g, "val"))
            .unwrap_or(0) as usize;

        let mut col_cursor = grid_before;
        let mut cells = Vec::new();

        for item in mce
            .logical_children(&tr.children, tr_scope, 0, MAX_MCE_DEPTH)
            .iter(tr_scope)
        {
            let Some(tc) = item.node.as_element().filter(|e| e.is_wml("tc")) else {
                continue;
            };
            let tc = tc.as_ref();
            let tc_scope = item.scope.push_element(tc).into_owned();
            let tc_pr = find_wml_child(tc, "tcPr");
            let grid_span = tc_pr
                .and_then(|p| find_wml_child(p, "gridSpan"))
                .and_then(|g| parse_wml_u32(g, "val"))
                .unwrap_or(1)
                .max(1) as usize;
            let vmerge = parse_vmerge(tc_pr);
            let col_start = col_cursor;
            col_cursor = col_cursor.saturating_add(grid_span);
            if col_cursor > MAX_HWPX_TABLE_COLS {
                return Err(IoError::LimitExceeded(format!(
                    "HWPX table col count {col_cursor} exceeds MAX_HWPX_TABLE_COLS {MAX_HWPX_TABLE_COLS}"
                )));
            }
            if active_vmerge.len() < col_cursor {
                active_vmerge.resize(col_cursor, None);
            }

            let is_covered = apply_vmerge_step(
                vmerge,
                r_idx,
                cells.len(),
                col_start..col_cursor,
                &mut planned,
                &mut active_vmerge,
            );

            cells.push(PlannedCell {
                elem: tc,
                mce_scope: tc_scope,
                col_start,
                grid_span,
                row_span: 1,
                is_covered_vmerge: is_covered,
                last_extended_row: None,
            });
        }

        planned.push(PlannedRow {
            height_hu,
            is_header,
            cells,
        });
    }
    Ok(planned)
}

fn apply_vmerge_step(
    vmerge: VMergeKind,
    r_idx: usize,
    cell_idx: usize,
    cols: std::ops::Range<usize>,
    planned: &mut [PlannedRow<'_>],
    active_vmerge: &mut [Option<(usize, usize)>],
) -> bool {
    match vmerge {
        VMergeKind::Continue => {
            let origin_match = active_vmerge[cols.start].filter(|&origin_ref| {
                active_vmerge[cols.clone()]
                    .iter()
                    .all(|slot| *slot == Some(origin_ref))
            });
            if let Some((origin_r, origin_idx)) = origin_match {
                let origin = &mut planned[origin_r].cells[origin_idx];
                if origin.last_extended_row != Some(r_idx) {
                    origin.row_span = origin.row_span.saturating_add(1);
                    origin.last_extended_row = Some(r_idx);
                }
                true
            } else {
                active_vmerge[cols].fill(None);
                false
            }
        }
        VMergeKind::Restart => {
            active_vmerge[cols].fill(Some((r_idx, cell_idx)));
            false
        }
        VMergeKind::None => {
            active_vmerge[cols].fill(None);
            false
        }
    }
}

fn parse_vmerge(tc_pr: Option<&OoxmlElement>) -> VMergeKind {
    let Some(vm) = tc_pr.and_then(|p| find_wml_child(p, "vMerge")) else {
        return VMergeKind::None;
    };
    match vm.wml_attr("val").map(str::trim) {
        Some(v) if v.eq_ignore_ascii_case("restart") => VMergeKind::Restart,
        _ => VMergeKind::Continue,
    }
}

fn parse_wml_border_side(edge: Option<&OoxmlElement>, theme: &ThemeCatalog) -> Option<HwpxBorderSide> {
    let e = edge?;
    let val = e.wml_attr("val").unwrap_or("single").trim();
    if matches!(val, "none" | "nil") {
        return Some(HwpxBorderSide::default());
    }
    let line_type = match val.to_ascii_lowercase().as_str() {
        "dashed" | "dash" => "DASH",
        "dotted" => "DOT",
        "dotdash" => "DASH_DOT",
        "dotdotdash" => "DASH_DOT_DOT",
        "double" => "DOUBLE_SLIM",
        "triple" => "TRIPLE",
        "wave" => "WAVE",
        _ => "SOLID",
    }
    .to_owned();
    let sz_eighths = parse_wml_u32(e, "sz").unwrap_or(4).clamp(1, 96);
    let mm = f64::from(sz_eighths) / 22.677_165;
    let width_mm = format!("{mm:.2} mm");
    let color = Some(resolve_wml_color_attr(e, "color", theme).unwrap_or_else(|| "000000".to_owned()));
    Some(HwpxBorderSide {
        line_type,
        width_mm,
        color,
    })
}

fn parse_table_borders(borders: Option<&OoxmlElement>, theme: &ThemeCatalog) -> TableBorderBox {
    let Some(b) = borders else {
        return TableBorderBox::default();
    };
    TableBorderBox {
        top: parse_wml_border_side(find_wml_child(b, "top"), theme).unwrap_or_default(),
        left: parse_wml_border_side(find_wml_child(b, "left"), theme).unwrap_or_default(),
        bottom: parse_wml_border_side(find_wml_child(b, "bottom"), theme).unwrap_or_default(),
        right: parse_wml_border_side(find_wml_child(b, "right"), theme).unwrap_or_default(),
        inside_h: parse_wml_border_side(find_wml_child(b, "insideH"), theme).unwrap_or_default(),
        inside_v: parse_wml_border_side(find_wml_child(b, "insideV"), theme).unwrap_or_default(),
    }
}

fn resolve_cell_border_fill(
    tc_pr: Option<&OoxmlElement>,
    r_idx: usize,
    cell: &PlannedCell<'_>,
    args: &TableRenderArgs<'_>,
    theme: &ThemeCatalog,
) -> HwpxBorderFill {
    let tc_borders = tc_pr.and_then(|p| find_wml_child(p, "tcBorders"));
    let is_top = r_idx == 0;
    let is_bottom = r_idx + cell.row_span >= args.row_count;
    let is_left = cell.col_start == 0;
    let is_right = cell.col_start + cell.grid_span >= args.col_count;

    let top = tc_borders
        .and_then(|b| parse_wml_border_side(find_wml_child(b, "top"), theme))
        .unwrap_or_else(|| {
            if is_top {
                args.tbl_box.top.clone()
            } else {
                args.tbl_box.inside_h.clone()
            }
        });
    let bottom = tc_borders
        .and_then(|b| parse_wml_border_side(find_wml_child(b, "bottom"), theme))
        .unwrap_or_else(|| {
            if is_bottom {
                args.tbl_box.bottom.clone()
            } else {
                args.tbl_box.inside_h.clone()
            }
        });
    let left = tc_borders
        .and_then(|b| parse_wml_border_side(find_wml_child(b, "left"), theme))
        .unwrap_or_else(|| {
            if is_left {
                args.tbl_box.left.clone()
            } else {
                args.tbl_box.inside_v.clone()
            }
        });
    let right = tc_borders
        .and_then(|b| parse_wml_border_side(find_wml_child(b, "right"), theme))
        .unwrap_or_else(|| {
            if is_right {
                args.tbl_box.right.clone()
            } else {
                args.tbl_box.inside_v.clone()
            }
        });

    let bg_color = tc_pr
        .and_then(|p| find_wml_child(p, "shd"))
        .and_then(|s| resolve_shd_hex(s, theme))
        .or_else(|| args.tbl_bg.map(str::to_owned));

    HwpxBorderFill {
        id: 0,
        left,
        right,
        top,
        bottom,
        bg_color,
    }
}

fn parse_cell_margins_hu(mar: Option<&OoxmlElement>) -> (i64, i64, i64, i64) {
    let Some(m) = mar else {
        return (
            DEFAULT_CELL_MARGIN_HU,
            DEFAULT_CELL_MARGIN_HU,
            DEFAULT_CELL_MARGIN_HU,
            DEFAULT_CELL_MARGIN_HU,
        );
    };
    let read_side = |name: &str| -> i64 {
        find_wml_child(m, name)
            .and_then(|e| parse_wml_i32(e, "w"))
            .map_or(DEFAULT_CELL_MARGIN_HU, |tw| twips_to_hwpunit(tw.max(0)))
    };
    (
        read_side("top"),
        read_side("left"),
        read_side("bottom"),
        read_side("right"),
    )
}

fn resolve_wml_color_attr(
    elem: &OoxmlElement,
    attr_name: &str,
    theme: &ThemeCatalog,
) -> Option<String> {
    if attr_name == "color"
        && let Some(theme_key) = elem.wml_attr("themeColor")
        && let Some(base) = theme.resolve_color(theme_key)
    {
        let tinted = rocx_layout::apply_theme_tint_shade(
            base,
            elem.wml_attr("themeTint"),
            elem.wml_attr("themeShade"),
        );
        return Some(rgb_to_hex(tinted));
    }
    let raw = elem.wml_attr(attr_name)?.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("auto") || raw.eq_ignore_ascii_case("none") {
        return None;
    }
    super::units::parse_hwpx_color(raw)
}

fn resolve_shd_hex(shd: &OoxmlElement, theme: &ThemeCatalog) -> Option<String> {
    if let Some(theme_key) = shd.wml_attr("themeFill")
        && let Some(base) = theme.resolve_color(theme_key)
    {
        let tinted = rocx_layout::apply_theme_tint_shade(
            base,
            shd.wml_attr("themeFillTint"),
            shd.wml_attr("themeFillShade"),
        );
        return Some(rgb_to_hex(tinted));
    }
    let fill = shd.wml_attr("fill")?.trim();
    if fill.is_empty() || fill.eq_ignore_ascii_case("auto") || fill.eq_ignore_ascii_case("none") {
        return None;
    }
    super::units::parse_hwpx_color(fill)
}

// ============================================================================
// Content HPF Manifest & Spine
// ============================================================================

fn build_content_hpf_xml(
    sections: &[(String, String)],
    media: &[StoredBinData],
) -> Result<String, IoError> {
    let mut xml = String::with_capacity(1024);
    xml.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        xml,
        "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\" version=\"\" unique-identifier=\"\" id=\"\">"
    );
    xml.push_str("  <opf:metadata>\n");
    xml.push_str("    <opf:title/>\n");
    xml.push_str("    <opf:language>ko</opf:language>\n");
    xml.push_str("  </opf:metadata>\n");
    xml.push_str("  <opf:manifest>\n");
    xml.push_str("    <opf:item id=\"header\" href=\"header.xml\" media-type=\"application/xml\"/>\n");
    for (idx, _) in sections.iter().enumerate() {
        let _ = writeln!(
            xml,
            "    <opf:item id=\"section{idx}\" href=\"section{idx}.xml\" media-type=\"application/xml\"/>"
        );
    }
    for bin in media {
        let esc_id = esc_attr_val(&bin.item_id)?;
        let esc_href = esc_attr_val(&bin.hpf_href)?;
        let esc_mime = esc_attr_val(bin.mime)?;
        let _ = writeln!(
            xml,
            "    <opf:item id=\"{esc_id}\" href=\"{esc_href}\" media-type=\"{esc_mime}\" isEmbeded=\"1\"/>"
        );
    }
    xml.push_str("  </opf:manifest>\n");
    xml.push_str("  <opf:spine>\n");
    xml.push_str("    <opf:itemref idref=\"header\" linear=\"yes\"/>\n");
    for (idx, _) in sections.iter().enumerate() {
        let _ = writeln!(
            xml,
            "    <opf:itemref idref=\"section{idx}\" linear=\"yes\"/>"
        );
    }
    xml.push_str("  </opf:spine>\n");
    xml.push_str("</opf:package>\n");
    Ok(xml)
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read as _};

    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
        CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, CONTENT_TYPE_XML, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, PIC_NS, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
        REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, WP_NS, project_final_paragraph_text,
        write_zip_deterministic,
    };

    use super::export_document_to_hwpx;
    use crate::hwpx::import_hwpx_to_package;
    use crate::hwpx::package::{HWPX_MIME, sniff_hwpx_zip_magic};
    use crate::{CancellationToken, ExportContext, ExportOptions, FormatId, ImportOptions, IoError};

    const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

    fn sample_png() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([0x1F, 0x4E, 0x79, 0xFF]));
        let mut cur = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut cur, image::ImageFormat::Png)
            .expect("png");
        cur.into_inner()
    }

    fn build_rich_docx() -> OoxmlPackage {
        let png = sample_png();
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:rPr><w:b/><w:sz w:val="32"/></w:rPr></w:style>
            </w:styles>"#
        );
        let numbering_xml = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum>
                <w:abstractNum w:abstractNumId="2"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl></w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
                <w:num w:numId="2"><w:abstractNumId w:val="2"/></w:num>
            </w:numbering>"#
        );
        let header_xml = format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>HdrText</w:t></w:r></w:p></w:hdr>"#);
        let footer_xml = format!(r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>FtrText</w:t></w:r></w:p></w:ftr>"#);
        let footnotes_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>FnBody</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">
                <w:body>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>한글 Title</w:t></w:r></w:p>
                    <w:p>
                        <w:pPr><w:jc w:val="center"/></w:pPr>
                        <w:r><w:rPr><w:b/><w:i/><w:u w:val="single"/><w:color w:val="1F4E79"/></w:rPr><w:t>BoldItalic</w:t></w:r>
                        <w:hyperlink r:id="rIdLink"><w:r><w:t>LinkText</w:t></w:r></w:hyperlink>
                        <w:r><w:footnoteReference w:id="1"/></w:r>
                        <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="1" name="Pic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Pic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdImg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>BulletItem</w:t></w:r></w:p>
                    <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr><w:r><w:t>NumItem</w:t></w:r></w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:shd w:val="clear" w:fill="DDEEFF"/></w:tcPr><w:p><w:r><w:t>SpanHdr</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>VM</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:r><w:t>R1C2</w:t></w:r></w:p></w:tc>
                        </w:tr>
                        <w:tr>
                            <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                            <w:tc><w:p><w:r><w:t>R2C2</w:t></w:r></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:footerReference w:type="default" r:id="rIdFtr"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdNum" Type="{REL_TYPE_NUMBERING}" Target="numbering.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdFtr" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/><Relationship Id="rIdFn" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rIdImg" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/><Relationship Id="rIdLink" Type="{REL_TYPE_HYPERLINK}" Target="https://example.org" TargetMode="External"/></Relationships>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/numbering.xml".to_owned(), numbering_xml.as_bytes()),
            ("word/header1.xml".to_owned(), header_xml.as_bytes()),
            ("word/footer1.xml".to_owned(), footer_xml.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
            ("word/media/img1.png".to_owned(), png.as_slice()),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open")
            .0
    }

    #[test]
    fn export_hwpx_is_deterministic_valid_owpml_and_roundtrips_cleanly() {
        let pkg = build_rich_docx();
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        let art_a = export_document_to_hwpx(&ctx, &ExportOptions::default()).expect("export A");
        let art_b = export_document_to_hwpx(&ctx, &ExportOptions::default()).expect("export B");
        assert_eq!(art_a.format, FormatId::Hwpx);
        assert_eq!(art_a.bytes, art_b.bytes, "HWPX export must be deterministic");
        assert!(sniff_hwpx_zip_magic(&art_a.bytes));

        let mut zip = zip::ZipArchive::new(Cursor::new(&art_a.bytes)).expect("open zip");
        let mut mime = String::new();
        zip.by_name("mimetype")
            .expect("mimetype")
            .read_to_string(&mut mime)
            .expect("read mime");
        assert_eq!(mime, HWPX_MIME);
        for required in [
            "version.xml",
            "META-INF/container.xml",
            "META-INF/manifest.xml",
            "Contents/content.hpf",
            "Contents/header.xml",
            "Contents/section0.xml",
            "BinData/BIN0001.png",
        ] {
            assert!(zip.by_name(required).is_ok(), "missing `{required}`");
        }

        let re = import_hwpx_to_package(&art_a.bytes, &ImportOptions::default()).expect("reimport");
        re.package.validate_invariants().expect("valid package");
        let mut texts = Vec::new();
        for child in &re.package.main_part().root.children {
            if let Some(el) = child.as_element()
                && el.is_wml("body")
            {
                for b in &el.children {
                    if let Some(p) = b.as_element()
                        && p.is_wml("p")
                    {
                        texts.push(project_final_paragraph_text(p));
                    }
                }
            }
        }
        assert!(texts.iter().any(|t| t.contains("한글 Title")));
        assert!(texts.iter().any(|t| t.contains("BoldItalic")));
        assert!(texts.iter().any(|t| t.contains("BulletItem")));
        assert!(texts.iter().any(|t| t.contains("NumItem")));
        assert!(!re.package.raw_parts().is_empty(), "expected embedded image");
        assert!(!re.package.external_targets().is_empty(), "expected hyperlink");
    }

    #[test]
    fn export_hwpx_respects_cancellation_and_skips_non_raster_media() {
        let pkg = OoxmlPackage::new_blank();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = export_document_to_hwpx(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions {
                cancel,
                ..ExportOptions::default()
            },
        )
        .expect_err("cancelled");
        assert_eq!(err, IoError::Cancelled);

        let endnotes_xml = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>EndBody</w:t></w:r></w:p></w:endnote></w:endnotes>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">
                <w:body>
                    <w:p>
                        <w:bookmarkStart w:id="1" w:name="sec1bm"/>
                        <w:r><w:t>SecOne</w:t><w:tab/><w:br/><w:endnoteReference w:id="1"/></w:r>
                        <w:bookmarkEnd w:id="1"/>
                        <w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Vec"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Vec"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rIdSvg"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>
                    </w:p>
                    <w:p><w:pPr><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:pPr></w:p>
                    <w:p><w:r><w:t>SecTwo</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Default Extension="svg" ContentType="image/svg+xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/endnotes.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdEn" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes" Target="endnotes.xml"/><Relationship Id="rIdSvg" Type="{REL_TYPE_IMAGE}" Target="media/vec.svg"/></Relationships>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
            ("word/media/vec.svg".to_owned(), b"<svg/>"),
        ])
        .expect("zip");
        let (multi_pkg, _) =
            OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("open multi");

        let art = export_document_to_hwpx(
            &ExportContext {
                package: &multi_pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export multi-section with svg");
        assert!(
            art.warnings
                .iter()
                .any(|w| w.kind == rocx_contracts::ImportWarningKind::Loss),
            "expected Loss warning for skipped non-raster SVG"
        );

        let mut zip_out = zip::ZipArchive::new(Cursor::new(&art.bytes)).expect("zip");
        assert!(zip_out.by_name("Contents/section0.xml").is_ok());
        assert!(zip_out.by_name("Contents/section1.xml").is_ok());
        assert!(zip_out.by_name("BinData/BIN0001.svg").is_err());
        let mut hdr_xml = String::new();
        zip_out
            .by_name("Contents/header.xml")
            .expect("header.xml")
            .read_to_string(&mut hdr_xml)
            .expect("read header.xml");
        assert!(
            hdr_xml.contains(r#"secCnt="2""#),
            "expected secCnt=\"2\" in multi-section header.xml: {hdr_xml}"
        );

        let re = import_hwpx_to_package(&art.bytes, &ImportOptions::default()).expect("reimport");
        re.package.validate_invariants().expect("valid invariants");
        assert!(
            re.package
                .part(&rocx_contracts::PartId::new("word/endnotes.xml").unwrap())
                .is_some()
        );
    }

    fn minimal_docx_from_body(body_inner: &str) -> OoxmlPackage {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                <w:body>
                    {body_inner}
                    <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("open")
            .0
    }

    fn export_section0_xml(pkg: &OoxmlPackage) -> (crate::ExportArtifact, String) {
        let art = export_document_to_hwpx(
            &ExportContext {
                package: pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("export");
        let mut zip_out = zip::ZipArchive::new(Cursor::new(&art.bytes)).expect("zip");
        let mut sec0 = String::new();
        zip_out
            .by_name("Contents/section0.xml")
            .expect("section0.xml")
            .read_to_string(&mut sec0)
            .expect("read section0.xml");
        (art, sec0)
    }

    #[test]
    fn leading_and_nested_tables_wrap_in_paragraph_runs_and_roundtrip() {
        let pkg = minimal_docx_from_body(
            r#"<w:tbl>
                <w:tblGrid><w:gridCol w:w="4800"/></w:tblGrid>
                <w:tr>
                    <w:tc>
                        <w:tbl>
                            <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                            <w:tr><w:tc><w:p><w:r><w:t>NestedCell</w:t></w:r></w:p></w:tc></w:tr>
                        </w:tbl>
                        <w:p><w:r><w:t>OuterAfter</w:t></w:r></w:p>
                    </w:tc>
                </w:tr>
            </w:tbl>"#,
        );
        let (art, sec0) = export_section0_xml(&pkg);

        // Leading table shares the section-prefix paragraph rather than emitting a separate anchor <hp:p>.
        assert!(
            sec0.contains(r#"</hp:ctrl></hp:run><hp:run charPrIDRef="0"><hp:tbl "#),
            "expected leading <hp:tbl> wrapped in <hp:run> inside section-prefix <hp:p>: {sec0}"
        );
        // Every <hp:tbl> (outer and nested inside <hp:subList>) must appear directly inside <hp:run charPrIDRef="0">.
        let tbl_count = sec0.matches("<hp:tbl ").count();
        let wrapped_count = sec0.matches(r#"<hp:run charPrIDRef="0"><hp:tbl "#).count();
        assert_eq!(tbl_count, 2);
        assert_eq!(wrapped_count, 2);
        assert!(sec0.contains("</hp:tbl></hp:run></hp:p>"));

        let re = import_hwpx_to_package(&art.bytes, &ImportOptions::default()).expect("reimport");
        re.package.validate_invariants().expect("valid invariants");
        let re_doc =
            rocx_store::serialize_ooxml_element(&re.package.main_part().root).expect("serialize doc");
        assert!(re_doc.contains("NestedCell"));
        assert!(re_doc.contains("OuterAfter"));
    }

    #[test]
    fn vmerge_emits_cumulative_cell_height_and_handles_asymmetric_and_oversized_continue() {
        let pkg = minimal_docx_from_body(
            r#"<w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:trHeight w:val="600"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>Tall</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>R0C1</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:trPr><w:trHeight w:val="900"/></w:trPr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:p><w:r><w:t>R1C1</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>AsymOrigin</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                    <w:tc><w:tcPr><w:vMerge/></w:tcPr><w:p/></w:tc>
                </w:tr>
            </w:tbl>
            <w:tbl>
                <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                <w:tr>
                    <w:tc><w:tcPr><w:vMerge w:val="restart"/></w:tcPr><w:p><w:r><w:t>LeftOnly</w:t></w:r></w:p></w:tc>
                    <w:tc><w:p><w:r><w:t>RightNormal</w:t></w:r></w:p></w:tc>
                </w:tr>
                <w:tr>
                    <w:tc><w:tcPr><w:gridSpan w:val="2"/><w:vMerge/></w:tcPr><w:p><w:r><w:t>OversizedCont</w:t></w:r></w:p></w:tc>
                </w:tr>
            </w:tbl>"#,
        );
        let (art, sec0) = export_section0_xml(&pkg);

        // Table 1: 600 twips = 3000 hu, 900 twips = 4500 hu -> merged cellSz height="7500"
        assert!(
            sec0.contains(r#"<hp:cellSpan colSpan="1" rowSpan="2"/><hp:cellSz width="12000" height="7500"/>"#),
            "expected merged 2-row cellSz height=7500 in {sec0}"
        );
        // Table 2: asymmetric gridSpan=2 origin + two vMerge Continue cells -> rowSpan="2" (not 3)
        assert!(
            sec0.contains(r#"<hp:cellSpan colSpan="2" rowSpan="2"/>"#),
            "expected asymmetric vMerge origin rowSpan=2 in {sec0}"
        );
        assert!(
            !sec0.contains(r#"rowSpan="3""#),
            "asymmetric vMerge must not double-increment rowSpan: {sec0}"
        );
        // Table 3: oversized Continue cell spanning non-matching col 1 must not be silently dropped as covered
        assert!(
            sec0.contains("OversizedCont"),
            "oversized Continue cell covering non-matching column must remain emitted: {sec0}"
        );

        let re = import_hwpx_to_package(&art.bytes, &ImportOptions::default()).expect("reimport");
        re.package.validate_invariants().expect("valid invariants");
    }

    #[test]
    fn shape_only_drawing_unresolved_embed_and_anchor_hyperlink_emit_loss_warnings() {
        let pkg = minimal_docx_from_body(
            r#"<w:p>
                <w:r>
                    <w:drawing>
                        <wp:inline>
                            <wp:extent cx="914400" cy="457200"/>
                            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"/></a:graphic>
                        </wp:inline>
                    </w:drawing>
                </w:r>
                <w:r>
                    <w:drawing>
                        <wp:inline>
                            <wp:extent cx="914400" cy="457200"/>
                            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:blipFill><a:blip r:embed="rIdMissing"/></pic:blipFill></pic:pic></a:graphicData></a:graphic>
                        </wp:inline>
                    </w:drawing>
                </w:r>
                <w:hyperlink w:anchor="section_bm"><w:r><w:t>InternalJump</w:t></w:r></w:hyperlink>
            </w:p>"#,
        );
        let (art, sec0) = export_section0_xml(&pkg);
        let loss_msgs: Vec<&str> = art
            .warnings
            .iter()
            .filter(|w| w.kind == rocx_contracts::ImportWarningKind::Loss)
            .map(|w| w.message.as_str())
            .collect();
        assert!(
            loss_msgs.iter().any(|m| m.contains("non-raster drawing")),
            "expected Loss warning for shape/chart without blip: {loss_msgs:?}"
        );
        assert!(
            loss_msgs.iter().any(|m| m.contains("unresolved image")),
            "expected Loss warning for unresolved r:embed: {loss_msgs:?}"
        );
        assert!(
            loss_msgs.iter().any(|m| m.contains("internal anchor hyperlink")),
            "expected Loss warning for w:anchor hyperlink: {loss_msgs:?}"
        );
        assert!(sec0.contains("InternalJump"));
    }

    #[test]
    fn hwpx_export_evaluates_choice_requires_and_process_content() {
        let pkg = minimal_docx_from_body(&format!(
            r#"<w:p xmlns:mc="{}" xmlns:wps="{}" xmlns:ext="urn:example:ext"
              mc:Ignorable="ext" mc:ProcessContent="ext:*">
              <ext:wrap><w:r><w:t>HwpxUnwrapped</w:t></w:r></ext:wrap>
              <mc:AlternateContent>
                <mc:Choice Requires="ext"><w:r><w:t>HwpxBadChoice</w:t></w:r></mc:Choice>
                <mc:Choice Requires="wps"><w:r><w:t>HwpxGoodChoice</w:t></w:r></mc:Choice>
                <mc:Fallback><w:r><w:t>HwpxUnusedFallback</w:t></w:r></mc:Fallback>
              </mc:AlternateContent>
              <mc:AlternateContent>
                <mc:Choice Requires="ext"><w:r><w:t>HwpxHidden</w:t></w:r></mc:Choice>
                <mc:Fallback><w:r><w:t>HwpxUsedFallback</w:t></w:r></mc:Fallback>
              </mc:AlternateContent>
            </w:p>"#,
            rocx_store::MC_NS,
            rocx_store::WPS_NS
        ));
        let (_art, sec0) = export_section0_xml(&pkg);
        assert!(sec0.contains("HwpxUnwrapped"), "{sec0}");
        assert!(sec0.contains("HwpxGoodChoice"), "{sec0}");
        assert!(sec0.contains("HwpxUsedFallback"), "{sec0}");
        assert!(!sec0.contains("HwpxBadChoice"), "{sec0}");
        assert!(!sec0.contains("HwpxUnusedFallback"), "{sec0}");
        assert!(!sec0.contains("HwpxHidden"), "{sec0}");
    }

    #[test]
    fn hwpx_export_propagates_ancestor_mce_scope_through_wrappers_and_cells() {
        let pkg = minimal_docx_from_body(&format!(
            r#"<w:sdt xmlns:mc="{}" xmlns:sdtext="urn:example:sdt-ext" mc:Ignorable="sdtext" mc:ProcessContent="sdtext:*">
              <w:sdtContent>
                <w:ins w:id="1" w:author="Tester" xmlns:insext="urn:example:ins-ext" mc:Ignorable="insext" mc:ProcessContent="insext:*">
                  <w:p>
                    <sdtext:a><insext:b><w:r><w:t>HwpxWrapperChain</w:t></w:r></insext:b></sdtext:a>
                  </w:p>
                </w:ins>
                <w:tbl>
                  <w:tr>
                    <w:tc>
                      <w:p>
                        <sdtext:cellWrap><w:r><w:t>HwpxCellInherited</w:t></w:r></sdtext:cellWrap>
                      </w:p>
                    </w:tc>
                  </w:tr>
                </w:tbl>
              </w:sdtContent>
            </w:sdt>"#,
            rocx_store::MC_NS
        ));
        let (_art, sec0) = export_section0_xml(&pkg);
        assert!(sec0.contains("HwpxWrapperChain"), "{sec0}");
        assert!(sec0.contains("HwpxCellInherited"), "{sec0}");
    }
}
