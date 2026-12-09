//! Hancom HWPX (KS X 6101 / OWPML) to canonical OOXML package importer.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_contracts::{ImportWarning, ImportWarningKind, ResourceLimits, sanitize_hyperlink_url};
use rocx_layout::{MAX_IMAGE_BYTES, probe_image_natural_size_pt};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER,
    CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, CONTENT_TYPE_XML, DRAWINGML_NS,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, PIC_NS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_NUMBERING,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, RawXmlElement,
    RawXmlNode, WML_NS, WP_NS, WarningCollector, XmlNamespace, escape_xml, escape_xml_attr,
    is_valid_xml_text, normalize_part_name, parse_i64_bytes, part_name_key, read_xml_bounded,
    resolve_internal_target, write_zip_deterministic,
};

use super::header::{
    HwpxBorderFill, HwpxBorderSide, HwpxHeader, HwpxNumberingLevel, HwpxParaPr, HwpxStyle,
    HwpxTabPr, parse_hwpx_header,
};
use super::package::{HWPX_OPF_NS, HwpxRawArchive, map_store_error, read_hwpx_zip_bounded};
use super::units::{hwpunit_to_emu, hwpunit_to_half_pt, hwpunit_to_twips};
use crate::limits::{
    MAX_HWPX_IMAGES, MAX_HWPX_NESTING_DEPTH, MAX_HWPX_TABLE_COLS, MAX_HWPX_TABLE_ROWS,
};
use crate::{CancellationToken, FormatId, ImportOptions, ImportResult, IoError};

const XML_HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;
const HWPML_NS_PREFIX: &str = "http://www.hancom.co.kr/hwpml/";
const HWPX_OPF_NS_SLASH: &str = "http://www.idpf.org/2007/opf/";
const EMU_PER_PT: f64 = 12_700.0;
const DEFAULT_IMAGE_W_EMU: i64 = 1_828_800;
const DEFAULT_IMAGE_H_EMU: i64 = 1_371_600;
const DEFAULT_COL_WIDTH_TWIPS: i32 = 2_400;

#[derive(Debug, Clone)]
struct RelEntry {
    id: String,
    rel_type: &'static str,
    target: String,
    external: bool,
}

#[derive(Debug, Default)]
struct PartRelAlloc {
    next_id: u32,
    entries: Vec<RelEntry>,
}

impl PartRelAlloc {
    fn alloc_rel(&mut self, rel_type: &'static str, target: String, external: bool) -> String {
        self.next_id = self.next_id.saturating_add(1);
        let id = format!("rId{}", self.next_id);
        self.entries.push(RelEntry {
            id: id.clone(),
            rel_type,
            target,
            external,
        });
        id
    }

    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn to_xml(&self) -> Result<String, IoError> {
        let mut out = format!(r#"{XML_HEADER}<Relationships xmlns="{OPC_RELS_NS}">"#);
        for entry in &self.entries {
            let esc_t = escape_xml_attr(&entry.target).map_err(map_store_error)?;
            let mode = if entry.external {
                r#" TargetMode="External""#
            } else {
                ""
            };
            let _ = write!(
                out,
                r#"<Relationship Id="{}" Type="{}" Target="{esc_t}"{mode}/>"#,
                entry.id, entry.rel_type
            );
        }
        out.push_str("</Relationships>");
        Ok(out)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelScope {
    Document,
    HeaderFooter,
    Footnote,
    Endnote,
}

#[derive(Debug, Clone)]
struct SectionPageSetup {
    width_twips: i32,
    height_twips: i32,
    landscape: bool,
    mar_top: i32,
    mar_right: i32,
    mar_bottom: i32,
    mar_left: i32,
    mar_header: i32,
    mar_footer: i32,
    mar_gutter: i32,
    col_count: u32,
    col_gap_twips: i32,
    col_equal_width: bool,
    header_refs: Vec<(String, String)>,
    footer_refs: Vec<(String, String)>,
    has_first_hf: bool,
    mirror_margins: bool,
}

impl Default for SectionPageSetup {
    fn default() -> Self {
        Self {
            width_twips: 11_906,
            height_twips: 16_838,
            landscape: false,
            mar_top: 1_440,
            mar_right: 1_440,
            mar_bottom: 1_440,
            mar_left: 1_440,
            mar_header: 720,
            mar_footer: 720,
            mar_gutter: 0,
            col_count: 1,
            col_gap_twips: 720,
            col_equal_width: true,
            header_refs: Vec::new(),
            footer_refs: Vec::new(),
            has_first_hf: false,
            mirror_margins: false,
        }
    }
}

#[derive(Debug, Clone)]
struct NoteItem {
    id: u32,
    body_xml: String,
}

struct HwpxImportCtx<'a> {
    archive: &'a HwpxRawArchive,
    header: &'a HwpxHeader,
    manifest_items: BTreeMap<String, String>,
    limits: &'a ResourceLimits,
    cancel: &'a CancellationToken,
    warnings: WarningCollector,
    style_id_map: BTreeMap<u32, String>,
    num_id_map: BTreeMap<(bool, u32), u32>,
    doc_rels: PartRelAlloc,
    footnote_rels: PartRelAlloc,
    endnote_rels: PartRelAlloc,
    active_hf_rels: Option<(String, PartRelAlloc)>,
    header_parts: Vec<(String, String)>,
    footer_parts: Vec<(String, String)>,
    part_rels: Vec<(String, String)>,
    footnotes: Vec<NoteItem>,
    endnotes: Vec<NoteItem>,
    media_files: Vec<(String, Vec<u8>)>,
    media_by_source: BTreeMap<String, String>,
    media_exts: BTreeSet<(&'static str, &'static str)>,
    next_img_id: u32,
    image_count: usize,
    next_bookmark_id: u32,
    has_even_hf: bool,
    mirror_margins: bool,
    current_part: String,
}

impl<'a> HwpxImportCtx<'a> {
    fn alloc_rel(
        &mut self,
        scope: RelScope,
        rel_type: &'static str,
        target: String,
        external: bool,
    ) -> String {
        match scope {
            RelScope::Document => self.doc_rels.alloc_rel(rel_type, target, external),
            RelScope::Footnote => self.footnote_rels.alloc_rel(rel_type, target, external),
            RelScope::Endnote => self.endnote_rels.alloc_rel(rel_type, target, external),
            RelScope::HeaderFooter => {
                if let Some((_, alloc)) = self.active_hf_rels.as_mut() {
                    alloc.alloc_rel(rel_type, target, external)
                } else {
                    self.doc_rels.alloc_rel(rel_type, target, external)
                }
            }
        }
    }

    fn warn(&mut self, kind: ImportWarningKind, message: impl Into<String>) {
        self.warnings.push(ImportWarning {
            kind,
            part: Some(self.current_part.clone()),
            message: message.into(),
        });
    }
}

/// Decodes a Hancom HWPX (`.hwpx`) archive into a canonical validated [`OoxmlPackage`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::LimitExceeded`] when HWPX limits are
/// exceeded, [`IoError::InvalidInput`] / [`IoError::Hwpx`] / [`IoError::Store`] on invalid input,
/// or [`IoError::Engine`] on encrypted containers or contract violations.
pub fn import_hwpx_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    if bytes.is_empty() {
        return Err(IoError::InvalidInput(
            "HWPX input bytes are empty".to_owned(),
        ));
    }

    let archive = read_hwpx_zip_bounded(bytes, &opts.limits, &opts.cancel)?;
    let (_, header_bytes) = find_archive_entry(&archive, "Contents/header.xml").ok_or_else(|| {
        IoError::InvalidInput("HWPX archive is missing `Contents/header.xml`".to_owned())
    })?;
    let header = parse_hwpx_header(header_bytes, &opts.limits, &opts.cancel)?;
    let manifest_items = parse_content_hpf_items(&archive, &opts.limits)?;

    let style_id_map = build_style_id_map(&header);
    let num_id_map = build_num_id_map(&header);

    let mut ctx = HwpxImportCtx {
        archive: &archive,
        header: &header,
        manifest_items,
        limits: &opts.limits,
        cancel: &opts.cancel,
        warnings: WarningCollector::new(opts.limits.max_warnings),
        style_id_map,
        num_id_map,
        doc_rels: PartRelAlloc::default(),
        footnote_rels: PartRelAlloc::default(),
        endnote_rels: PartRelAlloc::default(),
        active_hf_rels: None,
        header_parts: Vec::new(),
        footer_parts: Vec::new(),
        part_rels: Vec::new(),
        footnotes: Vec::new(),
        endnotes: Vec::new(),
        media_files: Vec::new(),
        media_by_source: BTreeMap::new(),
        media_exts: BTreeSet::new(),
        next_img_id: 0,
        image_count: 0,
        next_bookmark_id: 0,
        has_even_hf: false,
        mirror_margins: false,
        current_part: "Contents/header.xml".to_owned(),
    };

    for skipped in &archive.skipped_spine_items {
        ctx.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("Contents/content.hpf".to_owned()),
            message: format!("omitted unsupported HWPX spine item `{skipped}`"),
        });
    }

    let mut body_inner = String::new();
    let total_sections = archive.section_paths.len();
    for (idx, sec_path) in archive.section_paths.iter().enumerate() {
        ctx.cancel.check()?;
        let is_last = idx + 1 == total_sections;
        translate_section(&mut ctx, sec_path, is_last, &mut body_inner)?;
    }

    let package_bytes = assemble_ooxml_zip(&mut ctx, &body_inner)?;
    ctx.cancel.check()?;

    let (package, store_warnings) =
        OoxmlPackage::from_bytes(&package_bytes, &opts.limits).map_err(map_store_error)?;
    package.validate_invariants().map_err(map_store_error)?;
    for w in store_warnings {
        ctx.warnings.push(w);
    }

    Ok(ImportResult {
        package,
        format: FormatId::Hwpx,
        warnings: ctx.warnings.into_warnings(),
        lossy_source: true,
    })
}

fn find_archive_entry<'a>(
    archive: &'a HwpxRawArchive,
    target: &str,
) -> Option<(&'a str, &'a [u8])> {
    if let Some((k, v)) = archive.entries.get_key_value(target) {
        return Some((k.as_str(), v.as_slice()));
    }
    let key = part_name_key(target);
    archive
        .entries
        .iter()
        .find(|(path, _)| part_name_key(path) == key)
        .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
}

fn parse_content_hpf_items(
    archive: &HwpxRawArchive,
    limits: &ResourceLimits,
) -> Result<BTreeMap<String, String>, IoError> {
    let mut map = BTreeMap::new();
    let Some((hpf_path, hpf_bytes)) = find_archive_entry(archive, "Contents/content.hpf") else {
        return Ok(map);
    };
    let root = read_xml_bounded(hpf_bytes, limits).map_err(map_store_error)?;
    let Ok(hpf_part) = normalize_part_name(hpf_path) else {
        return Ok(map);
    };
    for child in child_elements(&root) {
        if !is_opf_elem(child, "manifest") {
            continue;
        }
        for item in child_elements(child) {
            if !is_opf_elem(item, "item") {
                continue;
            }
            let Some(id) = opf_attr(item, "id").map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(href) = opf_attr(item, "href")
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let cleaned = href.split('#').next().unwrap_or(href).trim();
            if cleaned.is_empty() {
                continue;
            }
            if let Ok(resolved) = resolve_internal_target(Some(&hpf_part), cleaned) {
                map.insert(id.to_owned(), resolved.as_str().to_owned());
            } else if let Ok(root_resolved) = resolve_internal_target(None, cleaned) {
                map.insert(id.to_owned(), root_resolved.as_str().to_owned());
            }
        }
    }
    Ok(map)
}

fn is_opf_elem(elem: &RawXmlElement, local_name: &str) -> bool {
    elem.local_name.as_ref() == local_name
        && (elem.namespace.as_str() == HWPX_OPF_NS
            || elem.namespace.as_str() == HWPX_OPF_NS_SLASH
            || elem.namespace == XmlNamespace::None)
}

fn opf_attr<'a>(elem: &'a RawXmlElement, local_name: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|attr| {
            attr.local_name.as_ref() == local_name
                && (attr.namespace == XmlNamespace::None
                    || attr.namespace.as_str() == HWPX_OPF_NS
                    || attr.namespace.as_str() == HWPX_OPF_NS_SLASH)
        })
        .map(|attr| attr.value.as_ref())
}

fn is_hwpx_ns(ns: &XmlNamespace) -> bool {
    *ns == XmlNamespace::None || ns.as_str().starts_with(HWPML_NS_PREFIX)
}

fn is_hwpx_elem(elem: &RawXmlElement, local_name: &str) -> bool {
    elem.local_name.as_ref() == local_name && is_hwpx_ns(&elem.namespace)
}

fn hwpx_attr<'a>(elem: &'a RawXmlElement, local_name: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|attr| attr.local_name.as_ref() == local_name && is_hwpx_ns(&attr.namespace))
        .map(|attr| attr.value.as_ref())
}

fn child_elements(elem: &RawXmlElement) -> impl Iterator<Item = &RawXmlElement> {
    elem.children.iter().filter_map(|node| match node {
        RawXmlNode::Element(ce) => Some(ce),
        RawXmlNode::Text(_) => None,
    })
}

fn find_child<'a>(elem: &'a RawXmlElement, local_name: &str) -> Option<&'a RawXmlElement> {
    child_elements(elem).find(|ce| is_hwpx_elem(ce, local_name))
}

fn parse_i64_attr(elem: &RawXmlElement, attr: &str) -> Option<i64> {
    hwpx_attr(elem, attr).and_then(|raw| parse_i64_bytes(raw.trim().as_bytes()))
}

fn parse_u32_attr(elem: &RawXmlElement, attr: &str) -> Option<u32> {
    hwpx_attr(elem, attr).and_then(|raw| raw.trim().parse::<u32>().ok())
}

fn parse_bool_flag(elem: &RawXmlElement, attr: &str) -> bool {
    hwpx_attr(elem, attr).is_some_and(|raw| {
        let trimmed = raw.trim();
        trimmed == "1" || trimmed.eq_ignore_ascii_case("true")
    })
}

// ============================================================================
// Styles & Numbering
// ============================================================================

fn build_style_id_map(header: &HwpxHeader) -> BTreeMap<u32, String> {
    let mut map = BTreeMap::new();
    let mut used = BTreeSet::new();
    used.insert("Normal".to_owned());

    for st in header.styles.values() {
        if st.id == 0 && !st.style_type.eq_ignore_ascii_case("CHAR") {
            map.insert(st.id, "Normal".to_owned());
            continue;
        }
        let base = sanitize_style_id(st);
        let mut candidate = base.clone();
        let mut suffix = 1u32;
        while !used.insert(candidate.clone()) {
            candidate = format!("{base}_{suffix}");
            suffix = suffix.saturating_add(1);
        }
        map.insert(st.id, candidate);
    }
    map
}

fn sanitize_style_id(st: &HwpxStyle) -> String {
    let src = if !st.eng_name.trim().is_empty() {
        st.eng_name.as_str()
    } else {
        st.name.as_str()
    };
    let cleaned: String = src
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if cleaned.is_empty() || !cleaned.as_bytes()[0].is_ascii_alphabetic() {
        format!("HwpxStyle{}", st.id)
    } else {
        cleaned
    }
}

fn build_styles_xml(
    header: &HwpxHeader,
    style_id_map: &BTreeMap<u32, String>,
) -> Result<String, IoError> {
    let mut out = format!(r#"{XML_HEADER}<w:styles xmlns:w="{WML_NS}">"#);
    let has_default_normal = header
        .style(0)
        .is_some_and(|st| !st.style_type.eq_ignore_ascii_case("CHAR"));
    if !has_default_normal {
        out.push_str(
            r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>"#,
        );
    }

    for st in header.styles.values() {
        let style_id = style_id_map
            .get(&st.id)
            .cloned()
            .unwrap_or_else(|| format!("HwpxStyle{}", st.id));
        let is_char = st.style_type.eq_ignore_ascii_case("CHAR");
        let w_type = if is_char { "character" } else { "paragraph" };
        let default_attr = if !is_char && st.id == 0 {
            r#" w:default="1""#
        } else {
            ""
        };
        let esc_id = escape_xml_attr(&style_id).map_err(map_store_error)?;
        let disp_name = if !st.eng_name.trim().is_empty() {
            st.eng_name.as_str()
        } else if !st.name.trim().is_empty() {
            st.name.as_str()
        } else {
            style_id.as_str()
        };
        let esc_name = escape_xml_attr(disp_name).map_err(map_store_error)?;
        let _ = write!(
            out,
            r#"<w:style w:type="{w_type}"{default_attr} w:styleId="{esc_id}"><w:name w:val="{esc_name}"/>"#
        );

        if let Some(next_id) = style_id_map.get(&st.next_style_id_ref) {
            let esc_next = escape_xml_attr(next_id).map_err(map_store_error)?;
            let _ = write!(out, r#"<w:next w:val="{esc_next}"/>"#);
        }

        if !is_char && let Some(pp) = header.para_pr(st.para_pr_id_ref) {
            write_para_pr_inner(header, pp, None, false, None, &mut out)?;
        }
        if let Some(cp) = header.char_pr(st.char_pr_id_ref) {
            write_char_pr_xml(header, cp, &mut out)?;
        }
        out.push_str("</w:style>");
    }

    out.push_str("</w:styles>");
    Ok(out)
}

fn build_num_id_map(header: &HwpxHeader) -> BTreeMap<(bool, u32), u32> {
    let mut map = BTreeMap::new();
    let mut next_id = 1u32;
    for &id in header.numberings.keys() {
        map.insert((false, id), next_id);
        next_id = next_id.saturating_add(1);
    }
    for &id in header.bullets.keys() {
        map.insert((true, id), next_id);
        next_id = next_id.saturating_add(1);
    }
    map
}

fn map_hwpx_num_fmt(raw: &str) -> &'static str {
    match raw.trim().to_ascii_uppercase().as_str() {
        "GANADA" | "HANGUL_SYLLABLE" | "CIRCLED_HANGUL_SYLLABLE" => "ganada",
        "CHOSUNG" | "HANGUL_JAMO" => "chosung",
        "ROMAN_CAPITAL" => "upperRoman",
        "ROMAN_SMALL" => "lowerRoman",
        "LATIN_CAPITAL" => "upperLetter",
        "LATIN_SMALL" => "lowerLetter",
        "CIRCLED_DIGIT" | "CIRCLED_LATIN_SMALL" => "decimalEnclosedCircle",
        "HANGUL_PHONETIC" => "koreanCounting",
        "IDEOGRAPH" => "ideographDigital",
        _ => "decimal",
    }
}

fn convert_hwpx_lvl_text(raw: &str, ilvl: u8) -> String {
    if raw.trim().is_empty() {
        return format!("%{}.", u16::from(ilvl) + 1);
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '^'
            && let Some(&next) = chars.peek()
            && next.is_ascii_digit()
            && next != '0'
        {
            out.push('%');
            out.push(next);
            chars.next();
            continue;
        }
        out.push(ch);
    }
    out
}

fn map_hwpx_lvl_jc(raw: &str) -> &'static str {
    match raw.trim().to_ascii_uppercase().as_str() {
        "CENTER" => "center",
        "RIGHT" => "right",
        _ => "left",
    }
}

fn write_numbering_level(
    lvl: &HwpxNumberingLevel,
    zero_based_levels: bool,
    out: &mut String,
) -> Result<(), IoError> {
    let ilvl = if zero_based_levels {
        lvl.level.min(8)
    } else {
        lvl.level.saturating_sub(1).min(8)
    };
    let num_fmt = map_hwpx_num_fmt(&lvl.num_format);
    let txt = convert_hwpx_lvl_text(&lvl.text, ilvl);
    let esc_txt = escape_xml_attr(&txt).map_err(map_store_error)?;
    let jc = map_hwpx_lvl_jc(&lvl.align);
    let indent_left = (u32::from(ilvl) + 1) * 720;
    let _ = write!(
        out,
        r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="{}"/><w:numFmt w:val="{num_fmt}"/><w:lvlText w:val="{esc_txt}"/><w:lvlJc w:val="{jc}"/><w:pPr><w:ind w:left="{indent_left}" w:hanging="360"/></w:pPr></w:lvl>"#,
        lvl.start
    );
    Ok(())
}

fn build_numbering_xml(
    header: &HwpxHeader,
    num_id_map: &BTreeMap<(bool, u32), u32>,
) -> Result<Option<String>, IoError> {
    if num_id_map.is_empty() {
        return Ok(None);
    }
    let mut out = format!(r#"{XML_HEADER}<w:numbering xmlns:w="{WML_NS}">"#);

    for num in header.numberings.values() {
        let Some(&ooxml_id) = num_id_map.get(&(false, num.id)) else {
            continue;
        };
        let _ = write!(out, r#"<w:abstractNum w:abstractNumId="{ooxml_id}">"#);
        let zero_based = num.levels.iter().any(|l| l.level == 0);
        if num.levels.is_empty() {
            let _ = write!(
                out,
                r#"<w:lvl w:ilvl="0"><w:start w:val="{}"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl>"#,
                num.start.max(1)
            );
        } else {
            for lvl in &num.levels {
                write_numbering_level(lvl, zero_based, &mut out)?;
            }
        }
        out.push_str("</w:abstractNum>");
    }

    for bul in header.bullets.values() {
        let Some(&ooxml_id) = num_id_map.get(&(true, bul.id)) else {
            continue;
        };
        let bullet_char = if !bul.char_text.is_empty() {
            bul.char_text.as_str()
        } else if !bul.level_text.is_empty() {
            bul.level_text.as_str()
        } else {
            "\u{2022}"
        };
        let esc_bullet = escape_xml_attr(bullet_char).map_err(map_store_error)?;
        let _ = write!(
            out,
            r#"<w:abstractNum w:abstractNumId="{ooxml_id}"><w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:lvlText w:val="{esc_bullet}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl></w:abstractNum>"#
        );
    }

    for &ooxml_id in num_id_map.values() {
        let _ = write!(
            out,
            r#"<w:num w:numId="{ooxml_id}"><w:abstractNumId w:val="{ooxml_id}"/></w:num>"#
        );
    }

    out.push_str("</w:numbering>");
    Ok(Some(out))
}

// ============================================================================
// Paragraph & Run Properties
// ============================================================================

fn map_border_line_type(line_type: &str) -> Option<&'static str> {
    match line_type.trim().to_ascii_uppercase().as_str() {
        "" | "NONE" => None,
        "DASH" => Some("dashed"),
        "DOT" => Some("dotted"),
        "DASH_DOT" => Some("dotDash"),
        "DASH_DOT_DOT" => Some("dotDotDash"),
        "DOUBLE_SLIM" | "SLIM_THICK" | "THICK_SLIM" | "DOUBLE" => Some("double"),
        "TRIPLE" => Some("triple"),
        "WAVE" => Some("wave"),
        _ => Some("single"),
    }
}

fn parse_border_width_eighths(width_mm: &str) -> u32 {
    let trimmed = width_mm.trim();
    let num_str = trimmed
        .strip_suffix("mm")
        .or_else(|| trimmed.strip_suffix("MM"))
        .unwrap_or(trimmed)
        .trim();
    let Ok(mm) = num_str.parse::<f64>() else {
        return 4;
    };
    if !mm.is_finite() || mm <= 0.0 {
        return 4;
    }
    let eighths = (mm * 22.677_165).round();
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let sz = (eighths.clamp(2.0, 96.0)) as u32;
    sz
}

fn write_border_edge(tag: &str, side: &HwpxBorderSide, out: &mut String) {
    let Some(val) = map_border_line_type(&side.line_type) else {
        return;
    };
    let sz = parse_border_width_eighths(&side.width_mm);
    let color = side.color.as_deref().unwrap_or("auto");
    let _ = write!(
        out,
        r#"<w:{tag} w:val="{val}" w:sz="{sz}" w:space="0" w:color="{color}"/>"#
    );
}

fn border_fill_has_visible_border(bf: &HwpxBorderFill) -> bool {
    [&bf.top, &bf.left, &bf.bottom, &bf.right]
        .iter()
        .any(|s| map_border_line_type(&s.line_type).is_some())
}

fn write_border_fill_shd(bf: &HwpxBorderFill, is_default_para_fill: bool, out: &mut String) {
    if let Some(bg) = bf.bg_color.as_deref() {
        if is_default_para_fill && bf.id == 2 && bg == "FFFFFF" {
            return;
        }
        let _ = write!(out, r#"<w:shd w:val="clear" w:color="auto" w:fill="{bg}"/>"#);
    }
}

fn write_tabs_xml(tp: &HwpxTabPr, out: &mut String) {
    if tp.items.is_empty() {
        return;
    }
    out.push_str("<w:tabs>");
    for item in &tp.items {
        let val = match item.align.trim().to_ascii_uppercase().as_str() {
            "RIGHT" => "right",
            "CENTER" => "center",
            "DECIMAL" => "decimal",
            _ => "left",
        };
        let leader = match item.leader.trim().to_ascii_uppercase().as_str() {
            "DOT" => "dot",
            "DASH" => "dash",
            "SOLID" | "UNDERLINE" => "underscore",
            _ => "none",
        };
        let pos = hwpunit_to_twips(item.pos_hu);
        let _ = write!(
            out,
            r#"<w:tab w:val="{val}" w:leader="{leader}" w:pos="{pos}"/>"#
        );
    }
    out.push_str("</w:tabs>");
}

fn write_spacing_xml(pp: &HwpxParaPr, out: &mut String) {
    let before = hwpunit_to_twips(pp.prev_spacing_hu).max(0);
    let after = hwpunit_to_twips(pp.next_spacing_hu).max(0);
    let ls_upper = pp.line_spacing_type.trim().to_ascii_uppercase();
    let line_info = match ls_upper.as_str() {
        "FIXED" if pp.line_spacing_value > 0 => {
            Some((hwpunit_to_twips(pp.line_spacing_value).max(1), "exact"))
        }
        "AT_LEAST" if pp.line_spacing_value > 0 => {
            Some((hwpunit_to_twips(pp.line_spacing_value).max(1), "atLeast"))
        }
        "PERCENT" if pp.line_spacing_value > 0 && pp.line_spacing_value != 160 => {
            let line = i32::try_from((pp.line_spacing_value.saturating_mul(240) + 50) / 100)
                .unwrap_or(384)
                .max(1);
            Some((line, "auto"))
        }
        _ => None,
    };

    if before == 0 && after == 0 && line_info.is_none() {
        return;
    }
    out.push_str("<w:spacing");
    if before > 0 {
        let _ = write!(out, r#" w:before="{before}""#);
    }
    if after > 0 {
        let _ = write!(out, r#" w:after="{after}""#);
    }
    if let Some((line, rule)) = line_info {
        let _ = write!(out, r#" w:line="{line}" w:lineRule="{rule}""#);
    }
    out.push_str("/>");
}

fn write_ind_xml(pp: &HwpxParaPr, out: &mut String) {
    let left = hwpunit_to_twips(pp.left_margin_hu);
    let right = hwpunit_to_twips(pp.right_margin_hu);
    let indent = hwpunit_to_twips(pp.indent_hu);
    if left == 0 && right == 0 && indent == 0 {
        return;
    }
    out.push_str("<w:ind");
    if left != 0 {
        let _ = write!(out, r#" w:left="{left}""#);
    }
    if right != 0 {
        let _ = write!(out, r#" w:right="{right}""#);
    }
    if indent > 0 {
        let _ = write!(out, r#" w:firstLine="{indent}""#);
    } else if indent < 0 {
        let _ = write!(out, r#" w:hanging="{}""#, indent.saturating_neg());
    }
    out.push_str("/>");
}

fn resolve_para_num_pr(
    pp: &HwpxParaPr,
    num_id_map: Option<&BTreeMap<(bool, u32), u32>>,
) -> Option<(u8, u32)> {
    let map = num_id_map?;
    let is_bullet = match pp.heading_type.trim().to_ascii_uppercase().as_str() {
        "BULLET" => true,
        "NUMBER" => false,
        "OUTLINE" if pp.heading_id_ref > 0 => false,
        _ => return None,
    };
    let num_id = *map.get(&(is_bullet, pp.heading_id_ref))?;
    Some((pp.heading_level.min(8), num_id))
}

fn write_para_pr_inner(
    header: &HwpxHeader,
    pp: &HwpxParaPr,
    num_id_map: Option<&BTreeMap<(bool, u32), u32>>,
    page_break_attr: bool,
    style_val: Option<&str>,
    out: &mut String,
) -> Result<(), IoError> {
    out.push_str("<w:pPr>");
    if let Some(sid) = style_val {
        let esc = escape_xml_attr(sid).map_err(map_store_error)?;
        let _ = write!(out, r#"<w:pStyle w:val="{esc}"/>"#);
    }
    if pp.keep_with_next {
        out.push_str("<w:keepNext/>");
    }
    if pp.keep_lines {
        out.push_str("<w:keepLines/>");
    }
    if page_break_attr || pp.page_break_before {
        out.push_str("<w:pageBreakBefore/>");
    }
    if pp.widow_orphan {
        out.push_str("<w:widowControl/>");
    }
    if let Some((ilvl, num_id)) = resolve_para_num_pr(pp, num_id_map) {
        let _ = write!(
            out,
            r#"<w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{num_id}"/></w:numPr>"#
        );
    }
    if pp.border_fill_id_ref > 0
        && let Some(bf) = header.border_fill(pp.border_fill_id_ref)
    {
        if border_fill_has_visible_border(bf) {
            out.push_str("<w:pBdr>");
            write_border_edge("top", &bf.top, out);
            write_border_edge("left", &bf.left, out);
            write_border_edge("bottom", &bf.bottom, out);
            write_border_edge("right", &bf.right, out);
            out.push_str("</w:pBdr>");
        }
        write_border_fill_shd(bf, true, out);
    }
    if pp.tab_pr_id_ref > 0
        && let Some(tp) = header.tab_pr(pp.tab_pr_id_ref)
    {
        write_tabs_xml(tp, out);
    }
    write_spacing_xml(pp, out);
    write_ind_xml(pp, out);
    let jc = match pp.align.trim().to_ascii_uppercase().as_str() {
        "LEFT" => Some("left"),
        "RIGHT" => Some("right"),
        "CENTER" => Some("center"),
        "JUSTIFY" => Some("both"),
        "DISTRIBUTE" | "DISTRIBUTE_SPACE" => Some("distribute"),
        _ => None,
    };
    if let Some(jc_val) = jc {
        let _ = write!(out, r#"<w:jc w:val="{jc_val}"/>"#);
    }
    if pp.heading_type.trim().eq_ignore_ascii_case("OUTLINE") && pp.heading_level <= 8 {
        let _ = write!(out, r#"<w:outlineLvl w:val="{}"/>"#, pp.heading_level);
    }
    out.push_str("</w:pPr>");
    Ok(())
}

fn write_ppr_for_paragraph(
    ctx: &HwpxImportCtx<'_>,
    para_pr_id: u32,
    style_id: u32,
    page_break_attr: bool,
    out: &mut String,
) -> Result<(), IoError> {
    let para_style = ctx
        .header
        .style(style_id)
        .filter(|st| !st.style_type.eq_ignore_ascii_case("CHAR"));
    let style_val = para_style
        .and_then(|_| ctx.style_id_map.get(&style_id))
        .map(String::as_str);
    let fallback_pp = HwpxParaPr::default();
    let pp = ctx
        .header
        .para_pr(para_pr_id)
        .or_else(|| para_style.and_then(|st| ctx.header.para_pr(st.para_pr_id_ref)))
        .unwrap_or(&fallback_pp);

    write_para_pr_inner(
        ctx.header,
        pp,
        Some(&ctx.num_id_map),
        page_break_attr,
        style_val,
        out,
    )
}

fn write_char_pr_xml(
    header: &HwpxHeader,
    cp: &super::header::HwpxCharPr,
    out: &mut String,
) -> Result<(), IoError> {
    let east_asia = header.font_name("HANGUL", cp.font_ref_hangul);
    let latin = header.font_name("LATIN", cp.font_ref_latin);
    let half_pt = hwpunit_to_half_pt(cp.height_hu);
    let has_ul = !cp.underline_type.trim().eq_ignore_ascii_case("NONE")
        && !cp.underline_type.trim().is_empty();
    let has_strike = !cp.strikeout_shape.trim().eq_ignore_ascii_case("NONE")
        && !cp.strikeout_shape.trim().is_empty();

    let has_any = east_asia.is_some()
        || latin.is_some()
        || cp.bold
        || cp.italic
        || has_strike
        || cp.text_color.is_some()
        || (cp.ratio_hangul > 0 && cp.ratio_hangul != 100)
        || half_pt > 0
        || has_ul
        || cp.shade_color.is_some()
        || cp.superscript
        || cp.subscript;

    if !has_any {
        return Ok(());
    }

    out.push_str("<w:rPr>");
    if east_asia.is_some() || latin.is_some() {
        out.push_str("<w:rFonts");
        if let Some(lat) = latin {
            let esc = escape_xml_attr(lat).map_err(map_store_error)?;
            let _ = write!(out, r#" w:ascii="{esc}" w:hAnsi="{esc}""#);
        }
        if let Some(ea) = east_asia {
            let esc = escape_xml_attr(ea).map_err(map_store_error)?;
            let _ = write!(out, r#" w:eastAsia="{esc}""#);
        }
        out.push_str("/>");
    }
    if cp.bold {
        out.push_str("<w:b/>");
    }
    if cp.italic {
        out.push_str("<w:i/>");
    }
    if has_strike {
        out.push_str("<w:strike/>");
    }
    if let Some(color) = cp.text_color.as_deref() {
        let _ = write!(out, r#"<w:color w:val="{color}"/>"#);
    }
    if cp.ratio_hangul > 0 && cp.ratio_hangul != 100 {
        let _ = write!(out, r#"<w:w w:val="{}"/>"#, cp.ratio_hangul);
    }
    if half_pt > 0 {
        let _ = write!(out, r#"<w:sz w:val="{half_pt}"/><w:szCs w:val="{half_pt}"/>"#);
    }
    if has_ul {
        let _ = write!(out, r#"<w:u w:val="single""#);
        if let Some(ul_col) = cp.underline_color.as_deref() {
            let _ = write!(out, r#" w:color="{ul_col}""#);
        }
        out.push_str("/>");
    }
    if let Some(shade) = cp.shade_color.as_deref() {
        let _ = write!(out, r#"<w:shd w:val="clear" w:color="auto" w:fill="{shade}"/>"#);
    }
    if cp.superscript {
        out.push_str(r#"<w:vertAlign w:val="superscript"/>"#);
    } else if cp.subscript {
        out.push_str(r#"<w:vertAlign w:val="subscript"/>"#);
    }
    out.push_str("</w:rPr>");
    Ok(())
}

// ============================================================================
// Section, Page Setup, Headers & Footers
// ============================================================================

fn translate_section(
    ctx: &mut HwpxImportCtx<'_>,
    sec_path: &str,
    is_last: bool,
    out: &mut String,
) -> Result<(), IoError> {
    ctx.current_part = sec_path.to_owned();
    let (_, sec_bytes) = find_archive_entry(ctx.archive, sec_path).ok_or_else(|| {
        IoError::InvalidInput(format!("missing HWPX section entry `{sec_path}`"))
    })?;
    let root = read_xml_bounded(sec_bytes, ctx.limits).map_err(map_store_error)?;
    if !is_hwpx_elem(&root, "sec") {
        return Err(IoError::Hwpx(format!(
            "expected `<hs:sec>` root in `{sec_path}`, found `<{}>`",
            root.local_name
        )));
    }

    let mut setup = SectionPageSetup::default();
    let mut sec_body = String::new();
    translate_block_container(
        ctx,
        &root,
        RelScope::Document,
        0,
        Some(&mut setup),
        &mut sec_body,
    )?;

    if setup.mirror_margins {
        ctx.mirror_margins = true;
    }
    if sec_body.is_empty() && is_last {
        sec_body.push_str("<w:p/>");
    }
    out.push_str(&sec_body);

    let sect_pr = render_sect_pr(&setup);
    if is_last {
        out.push_str(&sect_pr);
    } else {
        let _ = write!(out, "<w:p><w:pPr>{sect_pr}</w:pPr></w:p>");
    }
    Ok(())
}

fn parse_sec_pr(sec_pr: &RawXmlElement, setup: &mut SectionPageSetup) -> Result<(), IoError> {
    if let Some(page_pr) = find_child(sec_pr, "pagePr") {
        let raw_w = parse_i64_attr(page_pr, "width").unwrap_or(59_528);
        let raw_h = parse_i64_attr(page_pr, "height").unwrap_or(84_188);
        let land_raw = hwpx_attr(page_pr, "landscape")
            .unwrap_or("NARROWLY")
            .trim()
            .to_ascii_uppercase();
        let is_landscape = matches!(land_raw.as_str(), "WIDELY" | "LANDSCAPE" | "1" | "TRUE");
        let mut w_tw = hwpunit_to_twips(raw_w).max(720);
        let mut h_tw = hwpunit_to_twips(raw_h).max(720);
        if is_landscape && w_tw < h_tw {
            std::mem::swap(&mut w_tw, &mut h_tw);
        }
        setup.width_twips = w_tw;
        setup.height_twips = h_tw;
        setup.landscape = is_landscape;
        if let Some(gutter_type) = hwpx_attr(page_pr, "gutterType")
            && gutter_type.trim().eq_ignore_ascii_case("LEFT_RIGHT")
        {
            setup.mirror_margins = true;
        }

        if let Some(margin) = find_child(page_pr, "margin") {
            apply_sec_margins(margin, setup);
        }
    }
    if let Some(margin) = find_child(sec_pr, "margin") {
        apply_sec_margins(margin, setup);
    }
    if let Some(col_pr) = find_child(sec_pr, "colPr") {
        parse_col_pr(col_pr, setup);
    }
    Ok(())
}

fn apply_sec_margins(margin: &RawXmlElement, setup: &mut SectionPageSetup) {
    if let Some(v) = parse_i64_attr(margin, "top") {
        setup.mar_top = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "right") {
        setup.mar_right = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "bottom") {
        setup.mar_bottom = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "left") {
        setup.mar_left = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "header") {
        setup.mar_header = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "footer") {
        setup.mar_footer = hwpunit_to_twips(v).max(0);
    }
    if let Some(v) = parse_i64_attr(margin, "gutter") {
        setup.mar_gutter = hwpunit_to_twips(v).max(0);
    }
}

fn parse_col_pr(col_pr: &RawXmlElement, setup: &mut SectionPageSetup) {
    let count = parse_u32_attr(col_pr, "colCount")
        .or_else(|| parse_u32_attr(col_pr, "colCnt"))
        .unwrap_or(1)
        .clamp(1, 45);
    setup.col_count = count;
    if let Some(gap) = parse_i64_attr(col_pr, "sameGap") {
        setup.col_gap_twips = hwpunit_to_twips(gap).max(0);
    }
    if hwpx_attr(col_pr, "sameSz").is_some() {
        setup.col_equal_width = parse_bool_flag(col_pr, "sameSz");
    }
}

fn render_sect_pr(setup: &SectionPageSetup) -> String {
    let mut out = String::from("<w:sectPr>");
    for (hf_type, rid) in &setup.header_refs {
        let _ = write!(
            out,
            r#"<w:headerReference w:type="{hf_type}" r:id="{rid}"/>"#
        );
    }
    for (hf_type, rid) in &setup.footer_refs {
        let _ = write!(
            out,
            r#"<w:footerReference w:type="{hf_type}" r:id="{rid}"/>"#
        );
    }
    let orient = if setup.landscape {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    let _ = write!(
        out,
        r#"<w:pgSz w:w="{}" w:h="{}"{orient}/><w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="{}" w:footer="{}" w:gutter="{}"/>"#,
        setup.width_twips,
        setup.height_twips,
        setup.mar_top,
        setup.mar_right,
        setup.mar_bottom,
        setup.mar_left,
        setup.mar_header,
        setup.mar_footer,
        setup.mar_gutter
    );
    if setup.col_count > 1 {
        let eq = if setup.col_equal_width {
            r#" w:equalWidth="1""#
        } else {
            ""
        };
        let _ = write!(
            out,
            r#"<w:cols w:num="{}" w:space="{}"{eq}/>"#,
            setup.col_count, setup.col_gap_twips
        );
    } else {
        let _ = write!(out, r#"<w:cols w:space="{}"/>"#, setup.col_gap_twips);
    }
    if setup.has_first_hf {
        out.push_str("<w:titlePg/>");
    }
    out.push_str("</w:sectPr>");
    out
}

fn translate_header_footer(
    ctx: &mut HwpxImportCtx<'_>,
    elem: &RawXmlElement,
    is_footer: bool,
    depth: usize,
    sec_setup: &mut SectionPageSetup,
) -> Result<(), IoError> {
    if depth >= MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    let apply = hwpx_attr(elem, "applyPageType")
        .unwrap_or("BOTH")
        .trim()
        .to_ascii_uppercase();
    let hf_type = match apply.as_str() {
        "EVEN" => {
            ctx.has_even_hf = true;
            "even".to_owned()
        }
        "FIRST" => {
            sec_setup.has_first_hf = true;
            "first".to_owned()
        }
        _ => "default".to_owned(),
    };

    let idx = if is_footer {
        ctx.footer_parts.len() + 1
    } else {
        ctx.header_parts.len() + 1
    };
    let file_name = if is_footer {
        format!("footer{idx}.xml")
    } else {
        format!("header{idx}.xml")
    };
    let part_path = format!("word/{file_name}");
    let rels_path = format!("word/_rels/{file_name}.rels");
    let root_tag = if is_footer { "w:ftr" } else { "w:hdr" };

    ctx.active_hf_rels = Some((rels_path.clone(), PartRelAlloc::default()));
    let mut inner = String::new();
    if let Some(sub) = find_child(elem, "subList") {
        translate_block_container(ctx, sub, RelScope::HeaderFooter, depth + 1, None, &mut inner)?;
    } else {
        translate_block_container(
            ctx,
            elem,
            RelScope::HeaderFooter,
            depth + 1,
            None,
            &mut inner,
        )?;
    }
    if inner.is_empty() {
        inner.push_str("<w:p/>");
    }
    if let Some((path, alloc)) = ctx.active_hf_rels.take()
        && !alloc.is_empty()
    {
        ctx.part_rels.push((path, alloc.to_xml()?));
    }

    let xml = format!(
        r#"{XML_HEADER}<{root_tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">{inner}</{root_tag}>"#
    );
    if is_footer {
        let rid = ctx.doc_rels.alloc_rel(REL_TYPE_FOOTER, file_name, false);
        ctx.footer_parts.push((part_path, xml));
        sec_setup.footer_refs.push((hf_type, rid));
    } else {
        let rid = ctx.doc_rels.alloc_rel(REL_TYPE_HEADER, file_name, false);
        ctx.header_parts.push((part_path, xml));
        sec_setup.header_refs.push((hf_type, rid));
    }
    Ok(())
}

// ============================================================================
// Block & Paragraph Translation
// ============================================================================

fn resolve_switch_branch(switch_elem: &RawXmlElement) -> Option<&RawXmlElement> {
    find_child(switch_elem, "default").or_else(|| find_child(switch_elem, "case"))
}

fn translate_block_container(
    ctx: &mut HwpxImportCtx<'_>,
    container: &RawXmlElement,
    scope: RelScope,
    depth: usize,
    mut sec_setup: Option<&mut SectionPageSetup>,
    out: &mut String,
) -> Result<(), IoError> {
    if depth > MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    for child in child_elements(container) {
        ctx.cancel.check()?;
        if is_hwpx_elem(child, "p") {
            translate_paragraph(ctx, child, scope, depth, sec_setup.as_deref_mut(), out)?;
        } else if is_hwpx_elem(child, "tbl") {
            translate_table(ctx, child, scope, depth, out)?;
        } else if is_hwpx_elem(child, "switch")
            && let Some(branch) = resolve_switch_branch(child)
        {
            translate_block_container(
                ctx,
                branch,
                scope,
                depth + 1,
                sec_setup.as_deref_mut(),
                out,
            )?;
        }
    }
    Ok(())
}

struct ActiveHyperlink {
    clean_url: Option<String>,
    runs_xml: String,
}

struct ParaBuilder<'a, 'b> {
    ctx: &'a mut HwpxImportCtx<'b>,
    scope: RelScope,
    depth: usize,
    sec_setup: Option<&'a mut SectionPageSetup>,
    para_pr_id: u32,
    style_id: u32,
    page_break: bool,
    open_p_written: bool,
    has_block_output: bool,
    active_hyperlink: Option<ActiveHyperlink>,
    blocks_out: String,
    runs_out: String,
}

impl<'a, 'b> ParaBuilder<'a, 'b> {
    fn emit_inline_xml(&mut self, xml: &str) {
        if let Some(hl) = self.active_hyperlink.as_mut() {
            hl.runs_xml.push_str(xml);
        } else {
            self.runs_out.push_str(xml);
        }
    }

    fn flush_open_paragraph(&mut self, force_empty: bool) -> Result<(), IoError> {
        self.flush_hyperlink()?;
        if self.runs_out.is_empty() && !force_empty {
            return Ok(());
        }
        self.blocks_out.push_str("<w:p>");
        if !self.open_p_written {
            write_ppr_for_paragraph(
                self.ctx,
                self.para_pr_id,
                self.style_id,
                self.page_break,
                &mut self.blocks_out,
            )?;
            self.open_p_written = true;
        }
        self.blocks_out.push_str(&self.runs_out);
        self.blocks_out.push_str("</w:p>");
        self.runs_out.clear();
        self.has_block_output = true;
        Ok(())
    }

    fn flush_hyperlink(&mut self) -> Result<(), IoError> {
        let Some(hl) = self.active_hyperlink.take() else {
            return Ok(());
        };
        if let Some(clean_url) = hl.clean_url {
            let rel_id = self
                .ctx
                .alloc_rel(self.scope, REL_TYPE_HYPERLINK, clean_url.clone(), true);
            let _ = write!(self.runs_out, r#"<w:hyperlink r:id="{rel_id}">"#);
            if hl.runs_xml.is_empty() {
                let esc = escape_xml(&clean_url).map_err(map_store_error)?;
                let _ = write!(self.runs_out, "<w:r><w:t>{esc}</w:t></w:r>");
            } else {
                self.runs_out.push_str(&hl.runs_xml);
            }
            self.runs_out.push_str("</w:hyperlink>");
        } else {
            self.runs_out.push_str(&hl.runs_xml);
        }
        Ok(())
    }
}

fn translate_paragraph(
    ctx: &mut HwpxImportCtx<'_>,
    p_elem: &RawXmlElement,
    scope: RelScope,
    depth: usize,
    sec_setup: Option<&mut SectionPageSetup>,
    out: &mut String,
) -> Result<(), IoError> {
    let para_pr_id = parse_u32_attr(p_elem, "paraPrIDRef").unwrap_or(0);
    let style_id = parse_u32_attr(p_elem, "styleIDRef").unwrap_or(0);
    let page_break = parse_bool_flag(p_elem, "pageBreak");
    let column_break = parse_bool_flag(p_elem, "columnBreak");

    let mut pb = ParaBuilder {
        ctx,
        scope,
        depth,
        sec_setup,
        para_pr_id,
        style_id,
        page_break,
        open_p_written: false,
        has_block_output: false,
        active_hyperlink: None,
        blocks_out: String::new(),
        runs_out: String::new(),
    };

    if column_break {
        pb.emit_inline_xml(r#"<w:r><w:br w:type="column"/></w:r>"#);
    }

    for child in child_elements(p_elem) {
        pb.ctx.cancel.check()?;
        if is_hwpx_elem(child, "run") {
            translate_run(&mut pb, child)?;
        } else if is_hwpx_elem(child, "tbl") {
            pb.flush_open_paragraph(false)?;
            translate_table(pb.ctx, child, pb.scope, pb.depth, &mut pb.blocks_out)?;
            pb.has_block_output = true;
        }
    }

    pb.flush_open_paragraph(!pb.has_block_output)?;
    out.push_str(&pb.blocks_out);
    Ok(())
}

fn translate_run(pb: &mut ParaBuilder<'_, '_>, run_elem: &RawXmlElement) -> Result<(), IoError> {
    let char_pr_id = parse_u32_attr(run_elem, "charPrIDRef").unwrap_or(0);
    for child in child_elements(run_elem) {
        pb.ctx.cancel.check()?;
        translate_run_child(pb, child, char_pr_id)?;
    }
    Ok(())
}

fn translate_run_child(
    pb: &mut ParaBuilder<'_, '_>,
    child: &RawXmlElement,
    char_pr_id: u32,
) -> Result<(), IoError> {
    let name = child.local_name.as_ref();
    if !is_hwpx_ns(&child.namespace) {
        return Ok(());
    }
    match name {
        "secPr" => {
            if let Some(setup) = pb.sec_setup.as_deref_mut() {
                parse_sec_pr(child, setup)?;
            }
        }
        "ctrl" => translate_ctrl(pb, child, char_pr_id)?,
        "t" => translate_text_elem(pb, child, char_pr_id)?,
        "tbl" => {
            pb.flush_open_paragraph(false)?;
            translate_table(pb.ctx, child, pb.scope, pb.depth, &mut pb.blocks_out)?;
            pb.has_block_output = true;
        }
        "pic" => {
            let mut img_xml = String::new();
            translate_pic(pb.ctx, child, pb.scope, &mut img_xml)?;
            pb.emit_inline_xml(&img_xml);
        }
        "header" | "footer" => {
            if let Some(setup) = pb.sec_setup.as_deref_mut() {
                translate_header_footer(pb.ctx, child, name == "footer", pb.depth, setup)?;
            }
        }
        "footNote" | "footnote" | "endNote" | "endnote" => {
            let is_end = name.eq_ignore_ascii_case("endnote");
            let mut note_ref = String::new();
            translate_note(pb.ctx, child, is_end, pb.depth, &mut note_ref)?;
            pb.emit_inline_xml(&note_ref);
        }
        "bookmark" => translate_bookmark_elem(pb, child, char_pr_id)?,
        "tab" => emit_simple_run_token(pb, char_pr_id, "<w:tab/>")?,
        "lineBreak" => emit_simple_run_token(pb, char_pr_id, "<w:br/>")?,
        "pageBreak" => emit_simple_run_token(pb, char_pr_id, r#"<w:br w:type="page"/>"#)?,
        "nbSpace" => emit_text_run(pb, char_pr_id, "\u{00A0}")?,
        "fwSpace" => emit_text_run(pb, char_pr_id, "\u{3000}")?,
        "switch" => {
            if let Some(branch) = resolve_switch_branch(child) {
                for bchild in child_elements(branch) {
                    translate_run_child(pb, bchild, char_pr_id)?;
                }
            }
        }
        other if is_unsupported_hwpx_element(other) => {
            pb.ctx.warn(
                ImportWarningKind::Loss,
                format!("omitted unsupported HWPX `<hp:{other}>` element"),
            );
            extract_shape_draw_text(pb, child, pb.depth)?;
        }
        _ => {}
    }
    Ok(())
}

fn extract_shape_draw_text(
    pb: &mut ParaBuilder<'_, '_>,
    elem: &RawXmlElement,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    if let Some(sub) = find_child(elem, "drawText").and_then(|dt| find_child(dt, "subList")) {
        pb.flush_open_paragraph(false)?;
        translate_block_container(pb.ctx, sub, pb.scope, depth + 1, None, &mut pb.blocks_out)?;
        pb.has_block_output = true;
    }
    if elem.local_name.as_ref() == "container" {
        for child in child_elements(elem) {
            if is_hwpx_ns(&child.namespace) {
                extract_shape_draw_text(pb, child, depth + 1)?;
            }
        }
    }
    Ok(())
}

fn is_unsupported_hwpx_element(name: &str) -> bool {
    matches!(
        name,
        "equation"
            | "rect"
            | "line"
            | "ellipse"
            | "arc"
            | "curve"
            | "polygon"
            | "connectLine"
            | "container"
            | "textart"
            | "ole"
            | "memo"
            | "memoPr"
            | "btn"
            | "checkBtn"
            | "radioBtn"
            | "comboBox"
            | "edit"
            | "listBox"
            | "scrollBar"
            | "video"
            | "chart"
    )
}

fn translate_ctrl(
    pb: &mut ParaBuilder<'_, '_>,
    ctrl: &RawXmlElement,
    char_pr_id: u32,
) -> Result<(), IoError> {
    for child in child_elements(ctrl) {
        if !is_hwpx_ns(&child.namespace) {
            continue;
        }
        match child.local_name.as_ref() {
            "colPr" => {
                if let Some(setup) = pb.sec_setup.as_deref_mut() {
                    parse_col_pr(child, setup);
                }
            }
            "header" | "footer" => {
                if let Some(setup) = pb.sec_setup.as_deref_mut() {
                    let is_footer = child.local_name.as_ref() == "footer";
                    translate_header_footer(pb.ctx, child, is_footer, pb.depth, setup)?;
                }
            }
            "footNote" | "footnote" | "endNote" | "endnote" => {
                let is_end = child.local_name.as_ref().eq_ignore_ascii_case("endnote");
                let mut note_ref = String::new();
                translate_note(pb.ctx, child, is_end, pb.depth, &mut note_ref)?;
                pb.emit_inline_xml(&note_ref);
            }
            "fieldBegin" => handle_field_begin(pb, child)?,
            "fieldEnd" => pb.flush_hyperlink()?,
            "bookmark" => translate_bookmark_elem(pb, child, char_pr_id)?,
            "pageNum" => {
                pb.emit_inline_xml(r#"<w:fldSimple w:instr=" PAGE "/>"#);
            }
            other if is_unsupported_hwpx_element(other) => {
                pb.ctx.warn(
                    ImportWarningKind::Loss,
                    format!("omitted unsupported HWPX `<hp:{other}>` control"),
                );
            }
            _ => {}
        }
    }
    Ok(())
}

fn handle_field_begin(pb: &mut ParaBuilder<'_, '_>, field: &RawXmlElement) -> Result<(), IoError> {
    let field_type = hwpx_attr(field, "type")
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase();
    if field_type == "HYPERLINK" {
        pb.flush_hyperlink()?;
        let raw_url = extract_hyperlink_url(field);
        let clean = raw_url.as_deref().and_then(sanitize_hyperlink_url);
        if clean.is_none() {
            let display = raw_url.as_deref().unwrap_or("");
            pb.ctx.warn(
                ImportWarningKind::Loss,
                format!("stripped unsafe or empty hyperlink URL `{display}`"),
            );
        }
        pb.active_hyperlink = Some(ActiveHyperlink {
            clean_url: clean,
            runs_xml: String::new(),
        });
    } else if field_type == "BOOKMARK"
        && let Some(bm_name) = extract_field_param(field, &["Name", "name"]).or_else(|| {
            hwpx_attr(field, "name")
                .map(str::trim)
                .map(str::to_owned)
                .filter(|s| !s.is_empty())
        })
    {
        emit_bookmark_pair(pb, &bm_name, None)?;
    }
    Ok(())
}

fn extract_field_param(field: &RawXmlElement, names: &[&str]) -> Option<String> {
    let params = find_child(field, "parameters")?;
    for param in child_elements(params) {
        if !is_hwpx_elem(param, "stringParam") {
            continue;
        }
        let Some(p_name) = hwpx_attr(param, "name") else {
            continue;
        };
        if names.iter().any(|cand| p_name.eq_ignore_ascii_case(cand)) {
            let txt = collect_raw_text(param);
            let trimmed = txt.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn extract_hyperlink_url(field: &RawXmlElement) -> Option<String> {
    if let Some(url) = extract_field_param(field, &["Path", "url", "href"]) {
        return Some(url);
    }
    let cmd = extract_field_param(field, &["Command"])
        .or_else(|| hwpx_attr(field, "command").map(str::to_owned))?;
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return None;
    }
    if sanitize_hyperlink_url(trimmed).is_some() {
        return Some(trimmed.to_owned());
    }
    let before_semi = trimmed.split([';', '|']).next().unwrap_or(trimmed).trim();
    Some(before_semi.to_owned())
}

fn collect_raw_text(elem: &RawXmlElement) -> String {
    let mut out = String::new();
    for node in &elem.children {
        if let RawXmlNode::Text(t) = node {
            out.push_str(t);
        }
    }
    out
}

fn translate_bookmark_elem(
    pb: &mut ParaBuilder<'_, '_>,
    bm: &RawXmlElement,
    char_pr_id: u32,
) -> Result<(), IoError> {
    let raw_name = hwpx_attr(bm, "name").unwrap_or_default().trim();
    let inner_text = collect_raw_text(bm);
    let inner_opt = if inner_text.is_empty() {
        None
    } else {
        Some((inner_text, char_pr_id))
    };
    emit_bookmark_pair(pb, raw_name, inner_opt)
}

fn emit_bookmark_pair(
    pb: &mut ParaBuilder<'_, '_>,
    raw_name: &str,
    inner: Option<(String, u32)>,
) -> Result<(), IoError> {
    pb.ctx.next_bookmark_id = pb.ctx.next_bookmark_id.saturating_add(1);
    let id = pb.ctx.next_bookmark_id;
    let name = if raw_name.is_empty() {
        format!("_HwpBookmark{id}")
    } else {
        raw_name.to_owned()
    };
    let esc_name = escape_xml_attr(&name).map_err(map_store_error)?;
    let start = format!(r#"<w:bookmarkStart w:id="{id}" w:name="{esc_name}"/>"#);
    pb.emit_inline_xml(&start);
    if let Some((text, char_pr_id)) = inner {
        emit_text_run(pb, char_pr_id, &text)?;
    }
    let end = format!(r#"<w:bookmarkEnd w:id="{id}"/>"#);
    pb.emit_inline_xml(&end);
    Ok(())
}

fn translate_text_elem(
    pb: &mut ParaBuilder<'_, '_>,
    t_elem: &RawXmlElement,
    char_pr_id: u32,
) -> Result<(), IoError> {
    let mut text_buf = String::new();
    for node in &t_elem.children {
        match node {
            RawXmlNode::Text(s) => text_buf.push_str(s),
            RawXmlNode::Element(ce) if is_hwpx_ns(&ce.namespace) => {
                match ce.local_name.as_ref() {
                    "nbSpace" => text_buf.push('\u{00A0}'),
                    "fwSpace" => text_buf.push('\u{3000}'),
                    "hyphen" => text_buf.push('-'),
                    "tab" => {
                        if !text_buf.is_empty() {
                            emit_text_run(pb, char_pr_id, &text_buf)?;
                            text_buf.clear();
                        }
                        emit_simple_run_token(pb, char_pr_id, "<w:tab/>")?;
                    }
                    "lineBreak" => {
                        if !text_buf.is_empty() {
                            emit_text_run(pb, char_pr_id, &text_buf)?;
                            text_buf.clear();
                        }
                        emit_simple_run_token(pb, char_pr_id, "<w:br/>")?;
                    }
                    _ => {}
                }
            }
            RawXmlNode::Element(_) => {}
        }
    }
    if !text_buf.is_empty() {
        emit_text_run(pb, char_pr_id, &text_buf)?;
    }
    Ok(())
}

fn sanitize_xml_text(ctx: &mut HwpxImportCtx<'_>, raw: &str) -> String {
    if is_valid_xml_text(raw) {
        return raw.to_owned();
    }
    ctx.warn(
        ImportWarningKind::Repair,
        "stripped invalid XML control characters from HWPX text",
    );
    raw.chars()
        .filter(|&c| {
            matches!(
                c,
                '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}'
            )
        })
        .collect()
}

fn emit_text_run(
    pb: &mut ParaBuilder<'_, '_>,
    char_pr_id: u32,
    raw_text: &str,
) -> Result<(), IoError> {
    let cleaned = sanitize_xml_text(pb.ctx, raw_text);
    if cleaned.is_empty() {
        return Ok(());
    }
    let mut run_xml = String::from("<w:r>");
    if let Some(cp) = pb.ctx.header.char_pr(char_pr_id) {
        write_char_pr_xml(pb.ctx.header, cp, &mut run_xml)?;
    }
    let preserve = cleaned.starts_with(char::is_whitespace)
        || cleaned.ends_with(char::is_whitespace)
        || cleaned.contains('\u{00A0}')
        || cleaned.contains('\u{3000}');
    let esc = escape_xml(&cleaned).map_err(map_store_error)?;
    if preserve {
        let _ = write!(run_xml, r#"<w:t xml:space="preserve">{esc}</w:t></w:r>"#);
    } else {
        let _ = write!(run_xml, "<w:t>{esc}</w:t></w:r>");
    }
    pb.emit_inline_xml(&run_xml);
    Ok(())
}

fn emit_simple_run_token(
    pb: &mut ParaBuilder<'_, '_>,
    char_pr_id: u32,
    token_xml: &str,
) -> Result<(), IoError> {
    let mut run_xml = String::from("<w:r>");
    if let Some(cp) = pb.ctx.header.char_pr(char_pr_id) {
        write_char_pr_xml(pb.ctx.header, cp, &mut run_xml)?;
    }
    run_xml.push_str(token_xml);
    run_xml.push_str("</w:r>");
    pb.emit_inline_xml(&run_xml);
    Ok(())
}

// ============================================================================
// Tables (<hp:tbl>)
// ============================================================================

#[derive(Debug, Clone)]
struct ParsedCell<'a> {
    col_addr: usize,
    row_addr: usize,
    col_span: usize,
    row_span: usize,
    width_twips: i32,
    border_fill_id: u32,
    margins_twips: Option<(i32, i32, i32, i32)>,
    sub_list: Option<&'a RawXmlElement>,
}

#[derive(Debug, Clone, Copy)]
enum CellSlot {
    Origin(usize),
    VSpanCont { origin_idx: usize, col_span: usize },
    HSpanCovered,
}

struct ParsedTable<'a> {
    num_rows: usize,
    num_cols: usize,
    border_fill_id: u32,
    col_widths_twips: Vec<i32>,
    cells: Vec<ParsedCell<'a>>,
    grid: Vec<Vec<Option<CellSlot>>>,
}

fn check_table_bounds(rows: usize, cols: usize) -> Result<(), IoError> {
    if cols > MAX_HWPX_TABLE_COLS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table column count {cols} exceeds MAX_HWPX_TABLE_COLS {MAX_HWPX_TABLE_COLS}"
        )));
    }
    if rows > MAX_HWPX_TABLE_ROWS {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table row count {rows} exceeds MAX_HWPX_TABLE_ROWS {MAX_HWPX_TABLE_ROWS}"
        )));
    }
    Ok(())
}

fn parse_one_cell<'a>(
    tc_elem: &'a RawXmlElement,
    default_row: usize,
    default_col: usize,
) -> Result<ParsedCell<'a>, IoError> {
    let addr = find_child(tc_elem, "cellAddr");
    let col_addr = addr
        .and_then(|a| parse_u32_attr(a, "colAddr"))
        .map_or(default_col, |v| v as usize);
    let row_addr = addr
        .and_then(|a| parse_u32_attr(a, "rowAddr"))
        .map_or(default_row, |v| v as usize);

    let span = find_child(tc_elem, "cellSpan");
    let col_span = span
        .and_then(|s| parse_u32_attr(s, "colSpan"))
        .map_or(1, |v| (v as usize).max(1));
    let row_span = span
        .and_then(|s| parse_u32_attr(s, "rowSpan"))
        .map_or(1, |v| (v as usize).max(1));

    check_table_bounds(
        row_addr.saturating_add(row_span),
        col_addr.saturating_add(col_span),
    )?;

    let width_twips = find_child(tc_elem, "cellSz")
        .and_then(|sz| parse_i64_attr(sz, "width"))
        .map_or(DEFAULT_COL_WIDTH_TWIPS, |hu| hwpunit_to_twips(hu).max(120));

    let margins_twips = find_child(tc_elem, "cellMargin").map(|m| {
        let top = parse_i64_attr(m, "top").map_or(0, |v| hwpunit_to_twips(v).max(0));
        let left = parse_i64_attr(m, "left").map_or(0, |v| hwpunit_to_twips(v).max(0));
        let bottom = parse_i64_attr(m, "bottom").map_or(0, |v| hwpunit_to_twips(v).max(0));
        let right = parse_i64_attr(m, "right").map_or(0, |v| hwpunit_to_twips(v).max(0));
        (top, left, bottom, right)
    });

    Ok(ParsedCell {
        col_addr,
        row_addr,
        col_span,
        row_span,
        width_twips,
        border_fill_id: parse_u32_attr(tc_elem, "borderFillIDRef").unwrap_or(0),
        margins_twips,
        sub_list: find_child(tc_elem, "subList"),
    })
}

fn parse_hwpx_table<'a>(
    ctx: &HwpxImportCtx<'_>,
    tbl_elem: &'a RawXmlElement,
    depth: usize,
) -> Result<ParsedTable<'a>, IoError> {
    if depth >= MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX table nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    let declared_rows = parse_u32_attr(tbl_elem, "rowCnt").unwrap_or(0) as usize;
    let declared_cols = parse_u32_attr(tbl_elem, "colCnt").unwrap_or(0) as usize;
    check_table_bounds(declared_rows, declared_cols)?;

    let mut cells = Vec::new();
    let mut max_row = declared_rows;
    let mut max_col = declared_cols;

    for (r_idx, tr_elem) in child_elements(tbl_elem)
        .filter(|ce| is_hwpx_elem(ce, "tr"))
        .enumerate()
    {
        ctx.cancel.check()?;
        check_table_bounds(r_idx + 1, max_col)?;
        for (c_idx, tc_elem) in child_elements(tr_elem)
            .filter(|ce| is_hwpx_elem(ce, "tc"))
            .enumerate()
        {
            let cell = parse_one_cell(tc_elem, r_idx, c_idx)?;
            max_row = max_row.max(cell.row_addr.saturating_add(cell.row_span));
            max_col = max_col.max(cell.col_addr.saturating_add(cell.col_span));
            check_table_bounds(max_row, max_col)?;
            cells.push(cell);
        }
    }

    let num_rows = max_row.max(1);
    let num_cols = max_col.max(1);
    check_table_bounds(num_rows, num_cols)?;

    let mut col_widths_twips = vec![0i32; num_cols];
    for cell in &cells {
        if cell.col_span == 1 && cell.col_addr < num_cols && col_widths_twips[cell.col_addr] == 0 {
            col_widths_twips[cell.col_addr] = cell.width_twips;
        }
    }
    for cell in &cells {
        if cell.col_span > 1 {
            let per_col = (cell.width_twips / i32::try_from(cell.col_span).unwrap_or(1)).max(120);
            for w in col_widths_twips
                .iter_mut()
                .take(cell.col_addr.saturating_add(cell.col_span).min(num_cols))
                .skip(cell.col_addr)
            {
                if *w == 0 {
                    *w = per_col;
                }
            }
        }
    }
    for w in &mut col_widths_twips {
        if *w == 0 {
            *w = DEFAULT_COL_WIDTH_TWIPS;
        }
    }

    let mut grid = vec![vec![None; num_cols]; num_rows];
    for (idx, cell) in cells.iter().enumerate() {
        let r_end = cell.row_addr.saturating_add(cell.row_span).min(num_rows);
        let c_end = cell.col_addr.saturating_add(cell.col_span).min(num_cols);
        for (r, row_slots) in grid.iter_mut().enumerate().take(r_end).skip(cell.row_addr) {
            for (c, slot) in row_slots.iter_mut().enumerate().take(c_end).skip(cell.col_addr) {
                if slot.is_some() {
                    continue;
                }
                *slot = if r == cell.row_addr && c == cell.col_addr {
                    Some(CellSlot::Origin(idx))
                } else if c == cell.col_addr {
                    Some(CellSlot::VSpanCont {
                        origin_idx: idx,
                        col_span: cell.col_span,
                    })
                } else {
                    Some(CellSlot::HSpanCovered)
                };
            }
        }
    }

    Ok(ParsedTable {
        num_rows,
        num_cols,
        border_fill_id: parse_u32_attr(tbl_elem, "borderFillIDRef").unwrap_or(0),
        col_widths_twips,
        cells,
        grid,
    })
}

fn write_tbl_pr_xml(parsed: &ParsedTable<'_>, header: &HwpxHeader, out: &mut String) {
    let total_w: i32 = parsed
        .col_widths_twips
        .iter()
        .fold(0i32, |acc, &w| acc.saturating_add(w));
    let _ = write!(out, r#"<w:tblPr><w:tblW w:w="{total_w}" w:type="dxa"/>"#);
    if parsed.border_fill_id > 0
        && let Some(bf) = header.border_fill(parsed.border_fill_id)
        && border_fill_has_visible_border(bf)
    {
        out.push_str("<w:tblBorders>");
        write_border_edge("top", &bf.top, out);
        write_border_edge("left", &bf.left, out);
        write_border_edge("bottom", &bf.bottom, out);
        write_border_edge("right", &bf.right, out);
        out.push_str("</w:tblBorders>");
    }
    out.push_str(r#"<w:tblLayout w:type="fixed"/></w:tblPr>"#);
}

fn write_cell_borders_and_shd(
    header: &HwpxHeader,
    border_fill_id: u32,
    out: &mut String,
) {
    if border_fill_id == 0 {
        return;
    }
    let Some(bf) = header.border_fill(border_fill_id) else {
        return;
    };
    if border_fill_has_visible_border(bf) {
        out.push_str("<w:tcBorders>");
        write_border_edge("top", &bf.top, out);
        write_border_edge("left", &bf.left, out);
        write_border_edge("bottom", &bf.bottom, out);
        write_border_edge("right", &bf.right, out);
        out.push_str("</w:tcBorders>");
    }
    write_border_fill_shd(bf, false, out);
}

fn translate_table(
    ctx: &mut HwpxImportCtx<'_>,
    tbl_elem: &RawXmlElement,
    scope: RelScope,
    depth: usize,
    out: &mut String,
) -> Result<(), IoError> {
    let parsed = parse_hwpx_table(ctx, tbl_elem, depth)?;
    out.push_str("<w:tbl>");
    write_tbl_pr_xml(&parsed, ctx.header, out);
    out.push_str("<w:tblGrid>");
    for &w in &parsed.col_widths_twips {
        let _ = write!(out, r#"<w:gridCol w:w="{w}"/>"#);
    }
    out.push_str("</w:tblGrid>");

    for r in 0..parsed.num_rows {
        out.push_str("<w:tr>");
        for c in 0..parsed.num_cols {
            match parsed.grid[r][c] {
                Some(CellSlot::Origin(idx)) => {
                    let cell = &parsed.cells[idx];
                    render_table_cell(ctx, cell, scope, depth, out)?;
                }
                Some(CellSlot::VSpanCont {
                    origin_idx,
                    col_span,
                }) => {
                    let origin = &parsed.cells[origin_idx];
                    render_vmerge_cont_cell(ctx.header, origin, col_span, out);
                }
                Some(CellSlot::HSpanCovered) => {}
                None => {
                    let w = parsed.col_widths_twips[c];
                    let _ = write!(
                        out,
                        r#"<w:tc><w:tcPr><w:tcW w:w="{w}" w:type="dxa"/></w:tcPr><w:p/></w:tc>"#
                    );
                }
            }
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
    Ok(())
}

fn render_table_cell(
    ctx: &mut HwpxImportCtx<'_>,
    cell: &ParsedCell<'_>,
    scope: RelScope,
    depth: usize,
    out: &mut String,
) -> Result<(), IoError> {
    let _ = write!(
        out,
        r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/>"#,
        cell.width_twips
    );
    if cell.col_span > 1 {
        let _ = write!(out, r#"<w:gridSpan w:val="{}"/>"#, cell.col_span);
    }
    if cell.row_span > 1 {
        out.push_str(r#"<w:vMerge w:val="restart"/>"#);
    }
    write_cell_borders_and_shd(ctx.header, cell.border_fill_id, out);
    if let Some((top, left, bottom, right)) = cell.margins_twips {
        let _ = write!(
            out,
            r#"<w:tcMar><w:top w:w="{top}" w:type="dxa"/><w:left w:w="{left}" w:type="dxa"/><w:bottom w:w="{bottom}" w:type="dxa"/><w:right w:w="{right}" w:type="dxa"/></w:tcMar>"#
        );
    }
    out.push_str("</w:tcPr>");

    let mut cell_body = String::new();
    if let Some(sub) = cell.sub_list {
        translate_block_container(ctx, sub, scope, depth + 1, None, &mut cell_body)?;
    }
    if cell_body.is_empty() || !cell_body.ends_with("</w:p>") {
        cell_body.push_str("<w:p/>");
    }
    out.push_str(&cell_body);
    out.push_str("</w:tc>");
    Ok(())
}

fn render_vmerge_cont_cell(
    header: &HwpxHeader,
    origin: &ParsedCell<'_>,
    col_span: usize,
    out: &mut String,
) {
    let _ = write!(
        out,
        r#"<w:tc><w:tcPr><w:tcW w:w="{}" w:type="dxa"/>"#,
        origin.width_twips
    );
    if col_span > 1 {
        let _ = write!(out, r#"<w:gridSpan w:val="{col_span}"/>"#);
    }
    out.push_str("<w:vMerge/>");
    write_cell_borders_and_shd(header, origin.border_fill_id, out);
    out.push_str("</w:tcPr><w:p/></w:tc>");
}

// ============================================================================
// Images (<hp:pic>) & Notes (<hp:footNote>, <hp:endNote>)
// ============================================================================

fn classify_raster_ext(path: &str, media_type: Option<&str>) -> Option<(&'static str, &'static str)> {
    let ext = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => Some(("png", "image/png")),
        Some("jpg") => Some(("jpg", "image/jpeg")),
        Some("jpeg") => Some(("jpeg", "image/jpeg")),
        Some("gif") => Some(("gif", "image/gif")),
        Some("bmp") => Some(("bmp", "image/bmp")),
        Some("webp") => Some(("webp", "image/webp")),
        _ => match media_type.map(str::trim) {
            Some("image/png") => Some(("png", "image/png")),
            Some("image/jpeg" | "image/jpg") => Some(("jpeg", "image/jpeg")),
            Some("image/gif") => Some(("gif", "image/gif")),
            Some("image/bmp") => Some(("bmp", "image/bmp")),
            Some("image/webp") => Some(("webp", "image/webp")),
            _ => None,
        },
    }
}

fn resolve_binary_item<'a>(
    ctx: &'a HwpxImportCtx<'_>,
    id_ref: &str,
) -> Option<(&'a str, &'a [u8])> {
    if let Some(target_path) = ctx.manifest_items.get(id_ref)
        && let Some(found) = find_archive_entry(ctx.archive, target_path)
    {
        return Some(found);
    }
    if let Some(found) = find_archive_entry(ctx.archive, id_ref) {
        return Some(found);
    }
    let id_lower = id_ref.to_ascii_lowercase();
    for (path, bytes) in &ctx.archive.entries {
        let key = part_name_key(path);
        if let Some(after) = key.strip_prefix("bindata/") {
            let stem = after.rsplit_once('.').map_or(after, |(s, _)| s);
            if stem == id_lower || after == id_lower {
                return Some((path.as_str(), bytes.as_slice()));
            }
        }
    }
    None
}

fn read_pic_dimensions_emu(
    pic_elem: &RawXmlElement,
    img_bytes: &[u8],
    mime: &'static str,
) -> (i64, i64) {
    let sz_elem = find_child(pic_elem, "curSz")
        .or_else(|| find_child(pic_elem, "orgSz"))
        .or_else(|| find_child(pic_elem, "sz"));
    if let Some(sz) = sz_elem {
        let w = parse_i64_attr(sz, "width").unwrap_or(0);
        let h = parse_i64_attr(sz, "height").unwrap_or(0);
        if w > 0 && h > 0 {
            return (hwpunit_to_emu(w).max(1), hwpunit_to_emu(h).max(1));
        }
    }
    if let Some((w_pt, h_pt)) = probe_image_natural_size_pt(img_bytes, Some(mime)) {
        #[allow(clippy::cast_possible_truncation)]
        let cx = ((w_pt * EMU_PER_PT).round() as i64).max(1);
        #[allow(clippy::cast_possible_truncation)]
        let cy = ((h_pt * EMU_PER_PT).round() as i64).max(1);
        return (cx, cy);
    }
    (DEFAULT_IMAGE_W_EMU, DEFAULT_IMAGE_H_EMU)
}

fn translate_pic(
    ctx: &mut HwpxImportCtx<'_>,
    pic_elem: &RawXmlElement,
    scope: RelScope,
    out: &mut String,
) -> Result<(), IoError> {
    if ctx.image_count >= MAX_HWPX_IMAGES {
        return Err(IoError::LimitExceeded(format!(
            "HWPX embedded image count exceeds MAX_HWPX_IMAGES {MAX_HWPX_IMAGES}"
        )));
    }
    ctx.image_count = ctx.image_count.saturating_add(1);

    let id_ref = find_child(pic_elem, "img")
        .and_then(|img| hwpx_attr(img, "binaryItemIDRef"))
        .or_else(|| hwpx_attr(pic_elem, "binaryItemIDRef"))
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let Some(id_ref) = id_ref else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            "omitted `<hp:pic>` missing `binaryItemIDRef`",
        );
        return Ok(());
    };

    let Some((src_path, img_bytes)) = resolve_binary_item(ctx, id_ref) else {
        ctx.warn(
            ImportWarningKind::UnreadablePart,
            format!("missing HWPX binary image `{id_ref}`"),
        );
        return Ok(());
    };
    let src_path = src_path.to_owned();
    let img_bytes = img_bytes.to_vec();

    if img_bytes.len() > MAX_IMAGE_BYTES || img_bytes.len() > ctx.limits.max_part_bytes {
        ctx.warn(
            ImportWarningKind::Truncated,
            format!("image `{src_path}` exceeds maximum image size limit"),
        );
        return Ok(());
    }

    let media_type = ctx
        .archive
        .manifest_media_types
        .get(&src_path)
        .map(String::as_str);
    let Some((ext, mime)) = classify_raster_ext(&src_path, media_type) else {
        ctx.warn(
            ImportWarningKind::Loss,
            format!("omitted unsupported HWPX image format `{src_path}`"),
        );
        return Ok(());
    };

    let (cx, cy) = read_pic_dimensions_emu(pic_elem, &img_bytes, mime);
    let file_name = if let Some(existing) = ctx.media_by_source.get(&src_path) {
        existing.clone()
    } else {
        ctx.next_img_id = ctx.next_img_id.saturating_add(1);
        let pic_id = ctx.next_img_id;
        let fname = format!("img_{pic_id}.{ext}");
        let part = format!("word/media/{fname}");
        ctx.media_exts.insert((ext, mime));
        ctx.media_files.push((part, img_bytes));
        ctx.media_by_source.insert(src_path, fname.clone());
        fname
    };

    let pic_id = ctx.image_count;
    let rel_id = ctx.alloc_rel(scope, REL_TYPE_IMAGE, format!("media/{file_name}"), false);
    let _ = write!(
        out,
        r#"<w:r><w:drawing><wp:inline xmlns:wp="{WP_NS}" distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{pic_id}" name="Picture {pic_id}"/><a:graphic xmlns:a="{DRAWINGML_NS}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="{PIC_NS}"><pic:nvPicPr><pic:cNvPr id="{pic_id}" name="Picture {pic_id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rel_id}" xmlns:r="{RELS_NS}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    );
    Ok(())
}

fn translate_note(
    ctx: &mut HwpxImportCtx<'_>,
    note_elem: &RawXmlElement,
    is_endnote: bool,
    depth: usize,
    out: &mut String,
) -> Result<(), IoError> {
    if depth >= MAX_HWPX_NESTING_DEPTH {
        return Err(IoError::LimitExceeded(format!(
            "HWPX note nesting depth exceeds MAX_HWPX_NESTING_DEPTH {MAX_HWPX_NESTING_DEPTH}"
        )));
    }
    let scope = if is_endnote {
        RelScope::Endnote
    } else {
        RelScope::Footnote
    };
    let id = if is_endnote {
        u32::try_from(ctx.endnotes.len() + 1).unwrap_or(u32::MAX)
    } else {
        u32::try_from(ctx.footnotes.len() + 1).unwrap_or(u32::MAX)
    };

    let mut body_xml = String::new();
    if let Some(sub) = find_child(note_elem, "subList") {
        translate_block_container(ctx, sub, scope, depth + 1, None, &mut body_xml)?;
    } else {
        translate_block_container(ctx, note_elem, scope, depth + 1, None, &mut body_xml)?;
    }
    if body_xml.is_empty() {
        body_xml.push_str("<w:p/>");
    }

    let item = NoteItem { id, body_xml };
    if is_endnote {
        ctx.endnotes.push(item);
        let _ = write!(out, r#"<w:r><w:endnoteReference w:id="{id}"/></w:r>"#);
    } else {
        ctx.footnotes.push(item);
        let _ = write!(out, r#"<w:r><w:footnoteReference w:id="{id}"/></w:r>"#);
    }
    Ok(())
}

// ============================================================================
// OPC Package Assembly
// ============================================================================

fn build_notes_part_xml(notes: &[NoteItem], is_endnotes: bool) -> String {
    let (root_tag, item_tag) = if is_endnotes {
        ("w:endnotes", "w:endnote")
    } else {
        ("w:footnotes", "w:footnote")
    };
    let mut xml = format!(
        r#"{XML_HEADER}<{root_tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}">"#
    );
    let _ = write!(
        xml,
        r#"<{item_tag} w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></{item_tag}><{item_tag} w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></{item_tag}>"#
    );
    for note in notes {
        let _ = write!(
            xml,
            r#"<{item_tag} w:id="{}">{}</{item_tag}>"#,
            note.id, note.body_xml
        );
    }
    let _ = write!(xml, "</{root_tag}>");
    xml
}

fn build_content_types_xml(
    media_exts: &BTreeSet<(&'static str, &'static str)>,
    overrides: &[(String, &'static str)],
) -> String {
    let mut xml = format!(
        r#"{XML_HEADER}<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/>"#
    );
    for (ext, mime) in media_exts {
        let _ = write!(xml, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    for (part_name, content_type) in overrides {
        let _ = write!(
            xml,
            r#"<Override PartName="{part_name}" ContentType="{content_type}"/>"#
        );
    }
    xml.push_str("</Types>");
    xml
}

fn assemble_ooxml_zip(ctx: &mut HwpxImportCtx<'_>, body_inner: &str) -> Result<Vec<u8>, IoError> {
    let doc_xml = format!(
        r#"{XML_HEADER}<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}"><w:body>{body_inner}</w:body></w:document>"#
    );
    let styles_xml = build_styles_xml(ctx.header, &ctx.style_id_map)?;
    let numbering_xml = build_numbering_xml(ctx.header, &ctx.num_id_map)?;
    let mut settings_inner = String::new();
    if ctx.mirror_margins {
        settings_inner.push_str("<w:mirrorMargins/>");
    }
    if ctx.has_even_hf {
        settings_inner.push_str("<w:evenAndOddHeaders/>");
    }
    let settings_xml = if settings_inner.is_empty() {
        format!(r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}"/>"#)
    } else {
        format!(r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}">{settings_inner}</w:settings>"#)
    };

    ctx.doc_rels
        .alloc_rel(REL_TYPE_STYLES, "styles.xml".to_owned(), false);
    ctx.doc_rels
        .alloc_rel(REL_TYPE_SETTINGS, "settings.xml".to_owned(), false);

    let mut overrides: Vec<(String, &'static str)> = vec![
        ("/word/document.xml".to_owned(), CONTENT_TYPE_DOCUMENT_MAIN),
        ("/word/styles.xml".to_owned(), CONTENT_TYPE_STYLES),
        ("/word/settings.xml".to_owned(), CONTENT_TYPE_SETTINGS),
    ];

    let mut parts: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());

    if let Some(num_xml) = numbering_xml {
        ctx.doc_rels
            .alloc_rel(REL_TYPE_NUMBERING, "numbering.xml".to_owned(), false);
        overrides.push(("/word/numbering.xml".to_owned(), CONTENT_TYPE_NUMBERING));
        parts.insert("word/numbering.xml".to_owned(), num_xml.into_bytes());
    }
    if !ctx.footnotes.is_empty() {
        ctx.doc_rels
            .alloc_rel(REL_TYPE_FOOTNOTES, "footnotes.xml".to_owned(), false);
        overrides.push(("/word/footnotes.xml".to_owned(), CONTENT_TYPE_FOOTNOTES));
        parts.insert(
            "word/footnotes.xml".to_owned(),
            build_notes_part_xml(&ctx.footnotes, false).into_bytes(),
        );
    }
    if !ctx.endnotes.is_empty() {
        ctx.doc_rels
            .alloc_rel(REL_TYPE_ENDNOTES, "endnotes.xml".to_owned(), false);
        overrides.push(("/word/endnotes.xml".to_owned(), CONTENT_TYPE_ENDNOTES));
        parts.insert(
            "word/endnotes.xml".to_owned(),
            build_notes_part_xml(&ctx.endnotes, true).into_bytes(),
        );
    }

    for (path, xml) in &ctx.header_parts {
        overrides.push((format!("/{path}"), CONTENT_TYPE_HEADER));
        parts.insert(path.clone(), xml.as_bytes().to_vec());
    }
    for (path, xml) in &ctx.footer_parts {
        overrides.push((format!("/{path}"), CONTENT_TYPE_FOOTER));
        parts.insert(path.clone(), xml.as_bytes().to_vec());
    }
    for (path, xml) in &ctx.part_rels {
        parts.insert(path.clone(), xml.as_bytes().to_vec());
    }
    for (rels_path, alloc) in [
        ("word/_rels/footnotes.xml.rels", &ctx.footnote_rels),
        ("word/_rels/endnotes.xml.rels", &ctx.endnote_rels),
    ] {
        if !alloc.is_empty() {
            parts.insert(rels_path.to_owned(), alloc.to_xml()?.into_bytes());
        }
    }
    for (path, media_bytes) in &ctx.media_files {
        parts.insert(path.clone(), media_bytes.clone());
    }

    let mut root_rels = PartRelAlloc::default();
    root_rels.alloc_rel(
        REL_TYPE_OFFICE_DOCUMENT,
        "word/document.xml".to_owned(),
        false,
    );
    parts.insert("_rels/.rels".to_owned(), root_rels.to_xml()?.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        ctx.doc_rels.to_xml()?.into_bytes(),
    );

    let ct_xml = build_content_types_xml(&ctx.media_exts, &overrides);
    parts.insert("[Content_Types].xml".to_owned(), ct_xml.into_bytes());

    let entries: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    write_zip_deterministic(&entries).map_err(map_store_error)
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};

    use super::import_hwpx_to_package;
    use crate::hwpx::HwpxCodec;
    use crate::hwpx::package::{HWPX_OPF_NS, HwpxWriteEntry, write_hwpx_zip};
    use crate::limits::{
        MAX_HWPX_IMAGES, MAX_HWPX_NESTING_DEPTH, MAX_HWPX_TABLE_COLS, MAX_HWPX_TABLE_ROWS,
    };
    use crate::{CancellationToken, DocumentImporter, FormatId, ImportOptions, IoError};

    fn make_hwpx(header_xml: &str, sections: &[(&str, &str)], extra: &[HwpxWriteEntry<'_>]) -> Vec<u8> {
        let mut entries = Vec::with_capacity(1 + sections.len() + extra.len());
        entries.push(HwpxWriteEntry {
            path: "Contents/header.xml",
            bytes: header_xml.as_bytes(),
            media_type: "application/xml",
        });
        for (path, xml) in sections {
            entries.push(HwpxWriteEntry {
                path,
                bytes: xml.as_bytes(),
                media_type: "application/xml",
            });
        }
        entries.extend_from_slice(extra);
        write_hwpx_zip(&entries, &ResourceLimits::DEFAULT, &CancellationToken::new())
            .expect("write test hwpx")
    }

    fn part_xml(pkg: &rocx_store::OoxmlPackage, path: &str) -> String {
        let pid = PartId::new(path).expect("valid part id");
        let part = pkg.part(&pid).expect("part present");
        let bytes = rocx_store::serialize_ooxml_part(part).expect("serialize part");
        String::from_utf8(bytes).expect("utf8 xml")
    }

    fn assert_contains_all(haystack: &str, needles: &[&str]) {
        for needle in needles {
            assert!(
                haystack.contains(needle),
                "expected XML to contain `{needle}`, got:\n{haystack}"
            );
        }
    }

    fn tiny_png_bytes() -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([0x1f, 0x4e, 0x79, 0xff]));
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut buf, image::ImageFormat::Png)
            .expect("encode png");
        buf.into_inner()
    }

    const SAMPLE_HEADER: &str = r##"<?xml version="1.0" encoding="UTF-8"?>
<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head"
         xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core"
         xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
         version="1.4" secCnt="1">
  <hh:refList>
    <hh:fontfaces itemCnt="2">
      <hh:fontface lang="HANGUL" fontCnt="2">
        <hh:font id="0" face="함초롬돋움" type="TTF" isEmbedded="0"/>
        <hh:font id="1" face="맑은 고딕" type="TTF" isEmbedded="0"/>
      </hh:fontface>
      <hh:fontface lang="LATIN" fontCnt="1">
        <hh:font id="0" face="Calibri" type="TTF" isEmbedded="0"/>
      </hh:fontface>
    </hh:fontfaces>
    <hh:borderFills itemCnt="3">
      <hh:borderFill id="1">
        <hh:leftBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:rightBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:topBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:bottomBorder type="NONE" width="0.1 mm" color="none"/>
      </hh:borderFill>
      <hh:borderFill id="2">
        <hh:leftBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:rightBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:topBorder type="NONE" width="0.1 mm" color="none"/>
        <hh:bottomBorder type="NONE" width="0.1 mm" color="none"/>
        <hc:fillBrush>
          <hc:winBrush faceColor="#ffffff" hatchColor="#999999" alpha="0"/>
        </hc:fillBrush>
      </hh:borderFill>
      <hh:borderFill id="3">
        <hh:leftBorder type="SOLID" width="0.2 mm" color="#1f4e79"/>
        <hh:rightBorder type="DASH" width="0.12 mm" color="#1f4e79"/>
        <hh:topBorder type="DOUBLE_SLIM" width="0.4 mm" color="#000000"/>
        <hh:bottomBorder type="DOT" width="0.1 mm" color="#333333"/>
        <hc:fillBrush>
          <hc:winBrush faceColor="#eef3f9" hatchColor="#999999" alpha="0"/>
        </hc:fillBrush>
      </hh:borderFill>
    </hh:borderFills>
    <hh:charProperties itemCnt="2">
      <hh:charPr id="0" height="1000" textColor="#000000" shadeColor="none">
        <hh:fontRef hangul="0" latin="0"/>
      </hh:charPr>
      <hh:charPr id="1" height="1400" textColor="#1f4e79" shadeColor="#ffff00">
        <hh:fontRef hangul="1" latin="0"/>
        <hh:bold/>
        <hh:italic/>
        <hh:underline type="BOTTOM" shape="SOLID" color="#1f4e79"/>
        <hh:strikeout shape="SOLID" color="#ff0000"/>
        <hh:supscript/>
      </hh:charPr>
    </hh:charProperties>
    <hh:tabProperties itemCnt="1">
      <hh:tabPr id="1" autoTabLeft="0" autoTabRight="0">
        <hh:tabItem pos="3600" type="CENTER" leader="DOT"/>
      </hh:tabPr>
    </hh:tabProperties>
    <hh:numberings itemCnt="1">
      <hh:numbering id="1" start="1">
        <hh:paraHead start="1" level="1" align="LEFT" numFormat="GANADA">^1.</hh:paraHead>
        <hh:paraHead start="1" level="2" align="LEFT" numFormat="CHOSUNG">^2)</hh:paraHead>
        <hh:paraHead start="1" level="3" align="LEFT" numFormat="DIGIT">^3.</hh:paraHead>
        <hh:paraHead start="1" level="4" align="LEFT" numFormat="ROMAN_CAPITAL">^4.</hh:paraHead>
        <hh:paraHead start="1" level="5" align="LEFT" numFormat="ROMAN_SMALL">^5.</hh:paraHead>
        <hh:paraHead start="1" level="6" align="LEFT" numFormat="LATIN_CAPITAL">^6.</hh:paraHead>
        <hh:paraHead start="1" level="7" align="LEFT" numFormat="LATIN_SMALL">^7.</hh:paraHead>
      </hh:numbering>
    </hh:numberings>
    <hh:bullets itemCnt="1">
      <hh:bullet id="1" char="•">
        <hh:paraHead level="0">•</hh:paraHead>
      </hh:bullet>
    </hh:bullets>
    <hh:paraProperties itemCnt="4">
      <hh:paraPr id="0" tabPrIDRef="0">
        <hh:align horizontal="JUSTIFY"/>
        <hh:border borderFillIDRef="2"/>
      </hh:paraPr>
      <hh:paraPr id="1" tabPrIDRef="1">
        <hh:align horizontal="CENTER"/>
        <hh:breakSetting widowOrphan="1" keepWithNext="1" keepLines="1" pageBreakBefore="1"/>
        <hh:margin>
          <hc:intent value="-200" unit="HWPUNIT"/>
          <hc:left value="400" unit="HWPUNIT"/>
          <hc:right value="100" unit="HWPUNIT"/>
          <hc:prev value="240" unit="HWPUNIT"/>
          <hc:next value="120" unit="HWPUNIT"/>
        </hh:margin>
        <hh:lineSpacing type="FIXED" value="1400" unit="HWPUNIT"/>
        <hh:border borderFillIDRef="3"/>
      </hh:paraPr>
      <hh:paraPr id="2" tabPrIDRef="0">
        <hh:align horizontal="LEFT"/>
        <hh:heading type="NUMBER" idRef="1" level="0"/>
      </hh:paraPr>
      <hh:paraPr id="3" tabPrIDRef="0">
        <hh:align horizontal="LEFT"/>
        <hh:heading type="BULLET" idRef="1" level="0"/>
      </hh:paraPr>
    </hh:paraProperties>
    <hh:styles itemCnt="2">
      <hh:style id="0" type="PARA" name="바탕글" engName="Normal" paraPrIDRef="0" charPrIDRef="0" nextStyleIDRef="0"/>
      <hh:style id="1" type="PARA" name="강조" engName="Emphasis" paraPrIDRef="1" charPrIDRef="1" nextStyleIDRef="0"/>
    </hh:styles>
  </hh:refList>
</hh:head>"##;

    #[test]
    fn codec_metadata_and_hangul_latin_formatted_runs() {
        let codec = HwpxCodec;
        assert_eq!(codec.format(), FormatId::Hwpx);
        assert!(codec.is_lossy());

        let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
        xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core">
  <hp:p paraPrIDRef="1" styleIDRef="1" pageBreak="1" columnBreak="1">
    <hp:run charPrIDRef="1">
      <hp:t> 안녕하세요 Hello <hp:nbSpace/><hp:fwSpace/><hp:tab/><hp:lineBreak/></hp:t>
    </hp:run>
  </hp:p>
</hs:sec>"#;

        let hwpx = make_hwpx(SAMPLE_HEADER, &[("Contents/section0.xml", sec0)], &[]);
        let res = codec
            .import(&hwpx, &ImportOptions::default())
            .expect("import hwpx");
        assert_eq!(res.format, FormatId::Hwpx);
        assert!(res.lossy_source);
        res.package.validate_invariants().expect("valid package");

        let doc_xml = part_xml(&res.package, "word/document.xml");
        assert_contains_all(
            &doc_xml,
            &[
                "안녕하세요 Hello ",
                "\u{00A0}",
                "\u{3000}",
                r#"xml:space="preserve""#,
                r#"w:eastAsia="맑은 고딕""#,
                r#"w:ascii="Calibri""#,
                r#"<w:sz w:val="28"/>"#,
                "<w:b/>",
                "<w:i/>",
                r#"<w:u w:color="1F4E79" w:val="single"/>"#,
                "<w:strike/>",
                r#"<w:vertAlign w:val="superscript"/>"#,
                r#"<w:color w:val="1F4E79"/>"#,
                r#"w:fill="FFFF00""#,
                "<w:pageBreakBefore/>",
                r#"<w:br w:type="column"/>"#,
                "<w:tab/>",
                "<w:br/>",
                "<w:keepNext/>",
                "<w:keepLines/>",
                "<w:widowControl/>",
            ],
        );

        let styles_xml = part_xml(&res.package, "word/styles.xml");
        assert_contains_all(
            &styles_xml,
            &[r#"w:styleId="Normal""#, r#"w:styleId="Emphasis""#],
        );
    }

    #[test]
    fn imports_multisection_headers_footers_footnotes_lists_links_and_bookmarks() {
        let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
        xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core">
  <hp:p paraPrIDRef="2" styleIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:secPr>
        <hp:pagePr width="59528" height="84188" landscape="NARROWLY" gutterType="LEFT_ONLY">
          <hp:margin left="7200" right="7200" top="7200" bottom="7200" header="3600" footer="3600" gutter="0"/>
        </hp:pagePr>
        <hp:colPr colCount="2" sameSz="1" sameGap="1800"/>
      </hp:secPr>
      <hp:ctrl>
        <hp:header id="1" applyPageType="BOTH">
          <hp:subList><hp:p><hp:run><hp:t>Odd Header</hp:t></hp:run></hp:p></hp:subList>
        </hp:header>
        <hp:header id="2" applyPageType="EVEN">
          <hp:subList><hp:p><hp:run><hp:t>Even Header</hp:t></hp:run></hp:p></hp:subList>
        </hp:header>
        <hp:footer id="1" applyPageType="BOTH">
          <hp:subList><hp:p><hp:run><hp:t>Main Footer</hp:t></hp:run></hp:p></hp:subList>
        </hp:footer>
      </hp:ctrl>
      <hp:t>가나다 항목</hp:t>
    </hp:run>
  </hp:p>
  <hp:p paraPrIDRef="3" styleIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:ctrl><hp:bookmark name="bm_start"/></hp:ctrl>
      <hp:t>Bullet item</hp:t>
      <hp:ctrl>
        <hp:footNote>
          <hp:subList><hp:p><hp:run><hp:t>각주 내용</hp:t></hp:run></hp:p></hp:subList>
        </hp:footNote>
        <hp:endNote>
          <hp:subList><hp:p><hp:run><hp:t>미주 내용</hp:t></hp:run></hp:p></hp:subList>
        </hp:endNote>
      </hp:ctrl>
    </hp:run>
  </hp:p>
</hs:sec>"#;

        let sec1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p paraPrIDRef="0" styleIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:secPr>
        <hp:pagePr width="59528" height="84188" landscape="WIDELY" gutterType="LEFT_RIGHT">
          <hp:margin left="3600" right="3600" top="3600" bottom="3600" header="1800" footer="1800" gutter="0"/>
        </hp:pagePr>
      </hp:secPr>
      <hp:ctrl>
        <hp:fieldBegin id="1" type="HYPERLINK">
          <hp:parameters count="1">
            <hp:stringParam name="Path">https://example.com/docs</hp:stringParam>
          </hp:parameters>
        </hp:fieldBegin>
      </hp:ctrl>
    </hp:run>
    <hp:run charPrIDRef="0"><hp:t>Safe Link</hp:t></hp:run>
    <hp:run charPrIDRef="0"><hp:ctrl><hp:fieldEnd beginIDRef="1"/></hp:ctrl></hp:run>
    <hp:run charPrIDRef="0">
      <hp:ctrl>
        <hp:fieldBegin id="2" type="HYPERLINK">
          <hp:parameters count="1">
            <hp:stringParam name="Path">javascript:alert(1)</hp:stringParam>
          </hp:parameters>
        </hp:fieldBegin>
      </hp:ctrl>
    </hp:run>
    <hp:run charPrIDRef="0"><hp:t>Unsafe Link</hp:t></hp:run>
    <hp:run charPrIDRef="0"><hp:ctrl><hp:fieldEnd beginIDRef="2"/></hp:ctrl></hp:run>
  </hp:p>
</hs:sec>"#;

        let hpf = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<opf:package xmlns:opf="{HWPX_OPF_NS}">
  <opf:manifest>
    <opf:item id="header" href="Contents/header.xml" media-type="application/xml"/>
    <opf:item id="section0" href="Contents/section0.xml" media-type="application/xml"/>
    <opf:item id="section1" href="Contents/section1.xml" media-type="application/xml"/>
  </opf:manifest>
  <opf:spine>
    <opf:itemref idref="header"/>
    <opf:itemref idref="section0"/>
    <opf:itemref idref="section1"/>
  </opf:spine>
</opf:package>"#
        );

        let hwpx = make_hwpx(
            SAMPLE_HEADER,
            &[
                ("Contents/section0.xml", sec0),
                ("Contents/section1.xml", sec1),
            ],
            &[HwpxWriteEntry {
                path: "Contents/content.hpf",
                bytes: hpf.as_bytes(),
                media_type: "application/xml",
            }],
        );
        let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import hwpx");
        res.package.validate_invariants().expect("valid invariants");

        let doc_xml = part_xml(&res.package, "word/document.xml");
        assert_contains_all(
            &doc_xml,
            &[
                "<w:pPr><w:sectPr>",
                r#"w:orient="landscape""#,
                r#"<w:cols w:equalWidth="1" w:num="2" w:space="360"/>"#,
                r#"<w:headerReference r:id="#,
                r#"w:type="default""#,
                r#"w:type="even""#,
                r#"<w:footerReference r:id="#,
                r#"<w:bookmarkStart w:id="1" w:name="bm_start"/>"#,
                r#"<w:bookmarkEnd w:id="1"/>"#,
                r#"<w:footnoteReference w:id="1"/>"#,
                r#"<w:endnoteReference w:id="1"/>"#,
                "<w:hyperlink r:id=",
                "Safe Link",
                "Unsafe Link",
            ],
        );
        assert!(
            res.package
                .external_targets()
                .iter()
                .any(|t| t.raw_target == "https://example.com/docs")
        );
        assert!(
            !res.package
                .external_targets()
                .iter()
                .any(|t| t.raw_target.contains("javascript"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("hyperlink"))
        );

        let settings_xml = part_xml(&res.package, "word/settings.xml");
        assert!(settings_xml.contains("<w:mirrorMargins/>"));
        assert!(settings_xml.contains("<w:evenAndOddHeaders/>"));

        let num_xml = part_xml(&res.package, "word/numbering.xml");
        assert_contains_all(
            &num_xml,
            &[
                r#"<w:numFmt w:val="ganada"/>"#,
                r#"<w:numFmt w:val="chosung"/>"#,
                r#"<w:numFmt w:val="decimal"/>"#,
                r#"<w:numFmt w:val="upperRoman"/>"#,
                r#"<w:numFmt w:val="lowerRoman"/>"#,
                r#"<w:numFmt w:val="upperLetter"/>"#,
                r#"<w:numFmt w:val="lowerLetter"/>"#,
                r#"<w:numFmt w:val="bullet"/>"#,
            ],
        );

        let fn_xml = part_xml(&res.package, "word/footnotes.xml");
        assert!(fn_xml.contains("각주 내용"));
        let en_xml = part_xml(&res.package, "word/endnotes.xml");
        assert!(en_xml.contains("미주 내용"));

        let h1 = part_xml(&res.package, "word/header1.xml");
        assert!(h1.contains("Odd Header"));
        let h2 = part_xml(&res.package, "word/header2.xml");
        assert!(h2.contains("Even Header"));
        let f1 = part_xml(&res.package, "word/footer1.xml");
        assert!(f1.contains("Main Footer"));
    }

    #[test]
    fn imports_merged_table_with_gridspan_vmerge_borders_and_shading() {
        let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p paraPrIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:tbl rowCnt="2" colCnt="3" borderFillIDRef="3">
        <hp:tr>
          <hp:tc borderFillIDRef="3">
            <hp:cellAddr colAddr="0" rowAddr="0"/>
            <hp:cellSpan colSpan="1" rowSpan="2"/>
            <hp:cellSz width="10000" height="4000"/>
            <hp:cellMargin left="500" right="500" top="250" bottom="250"/>
            <hp:subList><hp:p><hp:run><hp:t>VSpan</hp:t></hp:run></hp:p></hp:subList>
          </hp:tc>
          <hp:tc borderFillIDRef="3">
            <hp:cellAddr colAddr="1" rowAddr="0"/>
            <hp:cellSpan colSpan="2" rowSpan="1"/>
            <hp:cellSz width="20000" height="2000"/>
            <hp:subList><hp:p><hp:run><hp:t>HSpan</hp:t></hp:run></hp:p></hp:subList>
          </hp:tc>
        </hp:tr>
        <hp:tr>
          <hp:tc borderFillIDRef="1">
            <hp:cellAddr colAddr="1" rowAddr="1"/>
            <hp:cellSpan colSpan="1" rowSpan="1"/>
            <hp:cellSz width="10000" height="2000"/>
            <hp:subList><hp:p><hp:run><hp:t>R1C1</hp:t></hp:run></hp:p></hp:subList>
          </hp:tc>
          <hp:tc borderFillIDRef="1">
            <hp:cellAddr colAddr="2" rowAddr="1"/>
            <hp:cellSpan colSpan="1" rowSpan="1"/>
            <hp:cellSz width="10000" height="2000"/>
            <hp:subList><hp:p><hp:run><hp:t>R1C2</hp:t></hp:run></hp:p></hp:subList>
          </hp:tc>
        </hp:tr>
      </hp:tbl>
    </hp:run>
  </hp:p>
</hs:sec>"#;

        let hwpx = make_hwpx(SAMPLE_HEADER, &[("Contents/section0.xml", sec0)], &[]);
        let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import table");
        res.package.validate_invariants().expect("valid package");

        let doc_xml = part_xml(&res.package, "word/document.xml");
        assert!(doc_xml.contains("<w:tblGrid>"));
        assert_eq!(doc_xml.matches("<w:gridCol ").count(), 3);
        assert!(doc_xml.contains(r#"<w:gridSpan w:val="2"/>"#));
        assert!(doc_xml.contains(r#"<w:vMerge w:val="restart"/>"#));
        assert!(doc_xml.contains("<w:vMerge/>"));
        assert!(doc_xml.contains("<w:tcBorders>"));
        assert!(doc_xml.contains(r#"w:fill="EEF3F9""#));
        assert!(doc_xml.contains("<w:tcMar>"));
        assert!(doc_xml.contains("VSpan"));
        assert!(doc_xml.contains("HSpan"));
        assert!(doc_xml.contains("R1C1"));
        assert!(doc_xml.contains("R1C2"));
    }

    #[test]
    fn imports_embedded_png_image_and_warns_on_unsupported_elements() {
        let png = tiny_png_bytes();
        let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
        xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core">
  <hp:p paraPrIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:pic>
        <hp:curSz width="7200" height="3600"/>
        <hc:img binaryItemIDRef="image1"/>
      </hp:pic>
      <hp:equation><hp:script>a + b = c</hp:script></hp:equation>
      <hp:rect/>
      <hp:ole/>
      <hp:memo/>
      <hp:btn/>
    </hp:run>
  </hp:p>
</hs:sec>"#;

        let hpf = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<opf:package xmlns:opf="{HWPX_OPF_NS}">
  <opf:manifest>
    <opf:item id="header" href="Contents/header.xml" media-type="application/xml"/>
    <opf:item id="section0" href="Contents/section0.xml" media-type="application/xml"/>
    <opf:item id="image1" href="BinData/image1.png" media-type="image/png"/>
  </opf:manifest>
  <opf:spine>
    <opf:itemref idref="header"/>
    <opf:itemref idref="section0"/>
  </opf:spine>
</opf:package>"#
        );

        let hwpx = make_hwpx(
            SAMPLE_HEADER,
            &[("Contents/section0.xml", sec0)],
            &[
                HwpxWriteEntry {
                    path: "Contents/content.hpf",
                    bytes: hpf.as_bytes(),
                    media_type: "application/xml",
                },
                HwpxWriteEntry {
                    path: "BinData/image1.png",
                    bytes: &png,
                    media_type: "image/png",
                },
            ],
        );

        let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import image");
        res.package.validate_invariants().expect("valid invariants");

        let doc_xml = part_xml(&res.package, "word/document.xml");
        assert!(doc_xml.contains("<w:drawing>"));
        assert!(doc_xml.contains("<wp:inline"));
        assert!(doc_xml.contains(r#"cx="914400" cy="457200""#));
        assert!(
            res.package
                .raw_parts()
                .contains_key(&PartId::new("word/media/img_1.png").expect("media part"))
        );

        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("equation"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("rect"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("ole"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("memo"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("btn"))
        );
    }

    #[test]
    fn enforces_table_nesting_image_limits_and_cancellation() {
        assert!(matches!(
            import_hwpx_to_package(&[], &ImportOptions::default()),
            Err(IoError::InvalidInput(_))
        ));

        let cancel = CancellationToken::new();
        cancel.cancel();
        let minimal = make_hwpx(
            SAMPLE_HEADER,
            &[(
                "Contents/section0.xml",
                r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"><hp:p xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"/></hs:sec>"#,
            )],
            &[],
        );
        let cancel_opts = ImportOptions {
            cancel,
            ..ImportOptions::default()
        };
        assert!(matches!(
            import_hwpx_to_package(&minimal, &cancel_opts),
            Err(IoError::Cancelled)
        ));

        // Too many table columns
        let over_cols = format!(
            r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"><hp:p><hp:run><hp:tbl rowCnt="1" colCnt="{}"/></hp:run></hp:p></hs:sec>"#,
            MAX_HWPX_TABLE_COLS + 1
        );
        let over_cols_zip = make_hwpx(SAMPLE_HEADER, &[("Contents/section0.xml", &over_cols)], &[]);
        assert!(matches!(
            import_hwpx_to_package(&over_cols_zip, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        // Too many table rows
        let over_rows = format!(
            r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"><hp:p><hp:run><hp:tbl rowCnt="{}" colCnt="1"/></hp:run></hp:p></hs:sec>"#,
            MAX_HWPX_TABLE_ROWS + 1
        );
        let over_rows_zip = make_hwpx(SAMPLE_HEADER, &[("Contents/section0.xml", &over_rows)], &[]);
        assert!(matches!(
            import_hwpx_to_package(&over_rows_zip, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        // Excessive table nesting depth
        let mut nested = String::from(
            r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">"#,
        );
        for _ in 0..=MAX_HWPX_NESTING_DEPTH {
            nested.push_str("<hp:p><hp:run><hp:tbl rowCnt=\"1\" colCnt=\"1\"><hp:tr><hp:tc><hp:subList>");
        }
        nested.push_str("<hp:p><hp:run><hp:t>deep</hp:t></hp:run></hp:p>");
        for _ in 0..=MAX_HWPX_NESTING_DEPTH {
            nested.push_str("</hp:subList></hp:tc></hp:tr></hp:tbl></hp:run></hp:p>");
        }
        nested.push_str("</hs:sec>");
        let nested_zip = make_hwpx(SAMPLE_HEADER, &[("Contents/section0.xml", &nested)], &[]);
        assert!(matches!(
            import_hwpx_to_package(&nested_zip, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));

        // Excessive image count
        let png = tiny_png_bytes();
        let mut many_pics = String::from(
            r#"<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section" xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph" xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core"><hp:p><hp:run>"#,
        );
        for _ in 0..=MAX_HWPX_IMAGES {
            let _ = write!(
                many_pics,
                r#"<hp:pic><hp:curSz width="1000" height="1000"/><hc:img binaryItemIDRef="image1"/></hp:pic>"#
            );
        }
        many_pics.push_str("</hp:run></hp:p></hs:sec>");
        let many_pics_zip = make_hwpx(
            SAMPLE_HEADER,
            &[("Contents/section0.xml", &many_pics)],
            &[HwpxWriteEntry {
                path: "BinData/image1.png",
                bytes: &png,
                media_type: "image/png",
            }],
        );
        assert!(matches!(
            import_hwpx_to_package(&many_pics_zip, &ImportOptions::default()),
            Err(IoError::LimitExceeded(_))
        ));
    }

    #[test]
    fn handles_bindata_fallback_image_in_header_and_unsupported_media_ext() {
        let png = tiny_png_bytes();
        let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph"
        xmlns:hc="http://www.hancom.co.kr/hwpml/2011/core">
  <hp:p paraPrIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:ctrl>
        <hp:header id="1" applyPageType="FIRST">
          <hp:subList>
            <hp:p><hp:run><hp:pic><hc:img binaryItemIDRef="logo"/></hp:pic></hp:run></hp:p>
          </hp:subList>
        </hp:header>
      </hp:ctrl>
      <hp:pic><hc:img binaryItemIDRef="vec"/></hp:pic>
      <hp:pic><hc:img binaryItemIDRef="missing_img"/></hp:pic>
    </hp:run>
  </hp:p>
</hs:sec>"#;

        let hwpx = make_hwpx(
            SAMPLE_HEADER,
            &[("Contents/section0.xml", sec0)],
            &[
                HwpxWriteEntry {
                    path: "BinData/logo.png",
                    bytes: &png,
                    media_type: "image/png",
                },
                HwpxWriteEntry {
                    path: "BinData/vec.wmf",
                    bytes: b"wmf-bytes",
                    media_type: "image/wmf",
                },
            ],
        );

        let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import");
        res.package.validate_invariants().expect("valid invariants");
        let doc_xml = part_xml(&res.package, "word/document.xml");
        assert!(doc_xml.contains("<w:titlePg/>"));
        assert!(doc_xml.contains(r#"<w:headerReference r:id="rId1" w:type="first"/>"#));
        let hdr1 = part_xml(&res.package, "word/header1.xml");
        assert!(hdr1.contains("<w:drawing>"));
        assert!(
            res.package
                .part(&PartId::new("word/_rels/header1.xml.rels").expect("rels id"))
                .is_some()
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("vec.wmf"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::UnreadablePart
                    && w.message.contains("missing_img"))
        );
    }

    #[test]
    fn style_zero_char_type_still_emits_normal_and_skips_paragraph_pstyle() {
        let header = r##"<?xml version="1.0" encoding="UTF-8"?>
<hh:head xmlns:hh="http://www.hancom.co.kr/hwpml/2011/head" version="1.4" secCnt="1">
  <hh:refList>
    <hh:fontfaces itemCnt="1">
      <hh:fontface lang="HANGUL" fontCnt="1"><hh:font id="0" face="함초롬바탕" type="TTF" isEmbedded="0"/></hh:fontface>
    </hh:fontfaces>
    <hh:borderFills itemCnt="1">
      <hh:borderFill id="1"/>
    </hh:borderFills>
    <hh:charProperties itemCnt="1">
      <hh:charPr id="0" height="1000" textColor="#000000" shadeColor="none"><hh:fontRef hangul="0"/></hh:charPr>
    </hh:charProperties>
    <hh:paraProperties itemCnt="1">
      <hh:paraPr id="0" align="JUSTIFY"/>
    </hh:paraProperties>
    <hh:styles itemCnt="2">
      <hh:style id="0" type="CHAR" name="강조" engName="Normal" paraPrIDRef="0" charPrIDRef="0" nextStyleIDRef="0"/>
      <hh:style id="1" type="PARA" name="본문" engName="Body" paraPrIDRef="0" charPrIDRef="0" nextStyleIDRef="1"/>
    </hh:styles>
  </hh:refList>
</hh:head>"##;

        let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p paraPrIDRef="0" styleIDRef="0"><hp:run charPrIDRef="0"><hp:t>CharStyledPara</hp:t></hp:run></hp:p>
  <hp:p paraPrIDRef="0" styleIDRef="1"><hp:run charPrIDRef="0"><hp:t>ParaStyledPara</hp:t></hp:run></hp:p>
</hs:sec>"#;

        let hwpx = make_hwpx(header, &[("Contents/section0.xml", sec0)], &[]);
        let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import");
        res.package.validate_invariants().expect("valid invariants");

        let styles_xml = part_xml(&res.package, "word/styles.xml");
        assert!(
            styles_xml.contains(
                r#"<w:style w:default="1" w:styleId="Normal" w:type="paragraph"><w:name w:val="Normal"/></w:style>"#
            ),
            "expected synthetic default Normal paragraph style in {styles_xml}"
        );
        assert!(
            styles_xml.contains(r#"<w:style w:styleId="Normal_1" w:type="character">"#),
            "expected character style 0 mapped without colliding with Normal in {styles_xml}"
        );

        let doc_xml = part_xml(&res.package, "word/document.xml");
        assert!(
            !doc_xml.contains(r#"<w:pStyle w:val="Normal_1"/>"#),
            "paragraph must not emit pStyle pointing to character style: {doc_xml}"
        );
        assert!(
            doc_xml.contains(r#"<w:pStyle w:val="Body"/>"#),
            "paragraph style 1 should still emit pStyle Body: {doc_xml}"
        );
    }

    #[test]
    fn extracts_rect_draw_text_and_warns_on_script_spine_items() {
        let sec0 = r#"<?xml version="1.0" encoding="UTF-8"?>
<hs:sec xmlns:hs="http://www.hancom.co.kr/hwpml/2011/section"
        xmlns:hp="http://www.hancom.co.kr/hwpml/2011/paragraph">
  <hp:p paraPrIDRef="0">
    <hp:run charPrIDRef="0">
      <hp:rect id="1"><hp:drawText><hp:subList><hp:p paraPrIDRef="0"><hp:run charPrIDRef="0"><hp:t>Ⅰ. 평가개요</hp:t></hp:run></hp:p></hp:subList></hp:drawText></hp:rect>
    </hp:run>
  </hp:p>
  <hp:p paraPrIDRef="0"><hp:run charPrIDRef="0"><hp:t>본문 문단</hp:t></hp:run></hp:p>
</hs:sec>"#;

        let hpf = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<opf:package xmlns:opf="{HWPX_OPF_NS}">
  <opf:manifest>
    <opf:item id="header" href="Contents/header.xml" media-type="application/xml"/>
    <opf:item id="section0" href="Contents/section0.xml" media-type="application/xml"/>
    <opf:item id="headersc" href="Scripts/headerScripts.js" media-type="application/x-javascript ;charset=utf-16"/>
  </opf:manifest>
  <opf:spine>
    <opf:itemref idref="header"/>
    <opf:itemref idref="section0" linear="yes"/>
    <opf:itemref idref="headersc"/>
  </opf:spine>
</opf:package>"#
        );

        let hwpx = make_hwpx(
            SAMPLE_HEADER,
            &[("Contents/section0.xml", sec0)],
            &[
                HwpxWriteEntry {
                    path: "Scripts/headerScripts.js",
                    bytes: b"var x = 1;",
                    media_type: "application/x-javascript ;charset=utf-16",
                },
                HwpxWriteEntry {
                    path: "Contents/content.hpf",
                    bytes: hpf.as_bytes(),
                    media_type: "application/xml",
                },
            ],
        );

        let res = import_hwpx_to_package(&hwpx, &ImportOptions::default()).expect("import hwpx");
        res.package.validate_invariants().expect("valid invariants");

        let doc_xml = part_xml(&res.package, "word/document.xml");
        assert!(
            doc_xml.contains("Ⅰ. 평가개요"),
            "expected shape drawText extracted: {doc_xml}"
        );
        assert!(doc_xml.contains("본문 문단"));
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("rect"))
        );
        assert!(
            res.warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("headerScripts.js"))
        );
    }
}
