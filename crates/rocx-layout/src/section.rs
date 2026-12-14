//! OOXML section parsing, page margins (`w:gutter`, `w:rtlGutter`, `w:mirrorMargins`),
//! section breaks & even/odd parity, multi-column layout & balancing (`NoColumnBalance`),
//! page vertical alignment (`w:vAlign`), and page borders (`w:pgBorders`).

use std::sync::Arc;

use kurbo::Rect;
use rocx_contracts::{
    DocumentViewMode, LineNumberRestart, LineNumberingSpec, NodeId, PageMargins, PageSize,
};
use rocx_fonts::TextDirection;
use rocx_store::{OoxmlElement, OoxmlNode, OoxmlPackage, XmlNamespace, settings_part_id};

use crate::LayoutError;
use crate::cascade::{ResolvedBorderEdge, parse_border_from_element};
use crate::compat::{CompatibilityProfile, CompatibilityRule};
use crate::limits::{
    MAX_BORDER_SPACE_PT, MAX_DOCUMENT_SECTIONS, MAX_PARAGRAPH_SPACING_PT, MAX_SECTION_COLUMNS,
};
use crate::line_break::{
    LayoutOptions, MAX_VIEWPORT_WIDTH_PT, MIN_VIEWPORT_WIDTH_PT, quantize_viewport_width_pt,
};
use crate::model::{
    BlockBox, BorderBox, BorderEdgeKind, DrawingBox, GradientStop, HeaderFooterRole,
    InlineSpacerKind, LineBox, PageBackground, ParagraphBox, SectionColumnBox, TableBox,
    VmlBackgroundFill,
};
use crate::numbering::NumberFormat;
use crate::theme::{RgbColor, ThemeCatalog};
use crate::walker::StoryBlock;

/// OOXML section break transition behavior (`w:sectPr/w:type/@w:val`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SectionBreakType {
    NextPage,
    Continuous,
    EvenPage,
    OddPage,
    NextColumn,
}

/// Vertical alignment of body content on pages in a section (`w:sectPr/w:vAlign`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PageVerticalAlign {
    #[default]
    Top,
    Center,
    Bottom,
    Both,
}

/// Origin frame for page borders (`w:pgBorders/@w:offsetFrom`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PageBordersOffset {
    #[default]
    Page,
    Text,
}

/// Page visibility rule for page borders (`w:pgBorders/@w:display`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PageBordersDisplay {
    #[default]
    AllPages,
    FirstPage,
    NotFirstPage,
}

/// Draw stacking order for page borders (`w:pgBorders/@w:zOrder`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PageBordersZOrder {
    #[default]
    Front,
    Back,
}

/// Parsed `w:sectPr/w:pgBorders` configuration.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PageBordersSpec {
    pub(crate) top: Option<ResolvedBorderEdge>,
    pub(crate) left: Option<ResolvedBorderEdge>,
    pub(crate) bottom: Option<ResolvedBorderEdge>,
    pub(crate) right: Option<ResolvedBorderEdge>,
    pub(crate) offset_from: PageBordersOffset,
    pub(crate) display: PageBordersDisplay,
    pub(crate) z_order: PageBordersZOrder,
}

/// Chapter separator inserted between chapter number and page number (`w:pgNumType/@w:chapSep`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum ChapterSep {
    #[default]
    Hyphen = 0,
    Period = 1,
    Colon = 2,
    EmDash = 3,
    EnDash = 4,
}

impl ChapterSep {
    fn from_wml(raw: &str) -> Self {
        match raw.trim() {
            "period" => Self::Period,
            "colon" => Self::Colon,
            "emDash" => Self::EmDash,
            "enDash" => Self::EnDash,
            _ => Self::Hyphen,
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Hyphen => "-",
            Self::Period => ".",
            Self::Colon => ":",
            Self::EmDash => "\u{2014}",
            Self::EnDash => "\u{2013}",
        }
    }
}

/// Document grid mode (`w:docGrid/@w:type`, `ST_DocGrid`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum DocGridType {
    #[default]
    Default = 0,
    Lines = 1,
    LinesAndChars = 2,
    SnapToChars = 3,
}

impl DocGridType {
    pub(crate) fn from_wml(raw: &str) -> Self {
        match raw.trim() {
            "lines" => Self::Lines,
            "linesAndChars" => Self::LinesAndChars,
            "snapToChars" => Self::SnapToChars,
            _ => Self::Default,
        }
    }

    pub(crate) const fn uses_char_grid(self) -> bool {
        matches!(self, Self::LinesAndChars | Self::SnapToChars)
    }
}

/// Horizontal character grid configuration derived from `w:docGrid`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct CharGridSpec {
    pub(crate) grid_type: DocGridType,
    pub(crate) char_space_raw: Option<i32>,
}

impl CharGridSpec {
    pub(crate) fn char_pitch_pt(self, default_ea_size_pt: f64) -> Option<f64> {
        if !self.grid_type.uses_char_grid() {
            return None;
        }
        let delta_pt = f64::from(self.char_space_raw.unwrap_or(0)) / 4096.0;
        Some((default_ea_size_pt.max(1.0) + delta_pt).max(1.0))
    }

    pub(crate) fn char_indent_unit_pt(
        self,
        para_default_size_pt: f64,
        default_ea_size_pt: f64,
    ) -> f64 {
        if let Some(cs) = self.char_space_raw {
            (default_ea_size_pt.max(1.0) + f64::from(cs) / 4096.0).max(1.0)
        } else if self.grid_type.uses_char_grid() {
            default_ea_size_pt.max(1.0)
        } else {
            para_default_size_pt.max(1.0)
        }
    }
}

fn parse_char_space_4096(raw: &str) -> Option<i32> {
    const MAX_CHAR_SPACE_RAW: i32 = 720 * 4096;
    const MIN_CHAR_SPACE_RAW: i32 = -72 * 4096;
    let trimmed = raw.trim();
    let val = if let Ok(v) = trimmed.parse::<i32>() {
        v
    } else if let Ok(u) = trimmed.parse::<u32>()
        && u >= 0x8000_0000
    {
        u as i32
    } else {
        return None;
    };
    Some(val.clamp(MIN_CHAR_SPACE_RAW, MAX_CHAR_SPACE_RAW))
}

/// Paper tray IDs for a section (`w:sectPr/w:paperSrc/@w:first`, `@w:other`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) struct PaperSourceSpec {
    pub(crate) first_page_tray: Option<u32>,
    pub(crate) other_pages_tray: Option<u32>,
}

/// Raw footnote or endnote property overrides parsed from `settings.xml` or `w:sectPr`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct RawNotePr {
    pub(crate) pos: Option<String>,
    pub(crate) num_fmt: Option<NumberFormat>,
    pub(crate) num_start: Option<u32>,
    pub(crate) num_restart: Option<String>,
}

/// Horizontal slice of one section column relative to effective left content edge.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ColumnSpec {
    pub(crate) x_offset_pt: f64,
    pub(crate) width_pt: f64,
}

/// Resolved printable content-area bounds (in typographic points) for a document section.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SectionContentBoundsPt {
    /// Printable width between left/right margins and gutter (`>= 36.0` pt).
    pub margin_width_pt: f64,
    /// Printable height between top/bottom margins (`>= 36.0` pt).
    pub margin_height_pt: f64,
    /// Active column width (`<= margin_width_pt`, `>= 36.0` pt).
    pub column_width_pt: f64,
}

fn elem_contains_node(el: &OoxmlElement, target: NodeId) -> bool {
    if el.id == target {
        return true;
    }
    el.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|ce| elem_contains_node(ce, target))
    })
}

fn find_body_element(root: &OoxmlElement) -> Option<&OoxmlElement> {
    if root.namespace == XmlNamespace::Wml && root.local_name.as_ref() == "body" {
        return Some(root);
    }
    root.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.namespace == XmlNamespace::Wml && e.local_name.as_ref() == "body")
        .map(Arc::as_ref)
}

fn paragraph_sect_pr(el: &OoxmlElement) -> Option<&OoxmlElement> {
    if el.namespace != XmlNamespace::Wml || el.local_name.as_ref() != "p" {
        return None;
    }
    let ppr = el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.namespace == XmlNamespace::Wml && c.local_name.as_ref() == "pPr")?;
    ppr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.namespace == XmlNamespace::Wml && c.local_name.as_ref() == "sectPr")
        .map(Arc::as_ref)
}

/// Resolves the printable content dimensions (in points) for the section governing `paragraph_id`.
#[must_use]
pub fn resolve_section_content_size_pt(
    pkg: &OoxmlPackage,
    paragraph_id: Option<NodeId>,
) -> SectionContentBoundsPt {
    let body = find_body_element(&pkg.main_part().root);
    let sect_pr = body.and_then(|b| {
        let start_idx = paragraph_id
            .and_then(|pid| {
                b.children
                    .iter()
                    .position(|c| c.as_element().is_some_and(|e| elem_contains_node(e, pid)))
            })
            .unwrap_or(0);
        b.children[start_idx..]
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|e| paragraph_sect_pr(e))
            .or_else(|| {
                b.children
                    .iter()
                    .rev()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.namespace == XmlNamespace::Wml && e.local_name.as_ref() == "sectPr")
                    .map(Arc::as_ref)
            })
    });
    let (mirror, gutter_at_top) = read_section_settings(pkg);
    let spec = parse_section_spec(
        sect_pr,
        mirror,
        gutter_at_top,
        &ThemeCatalog::default(),
        &LayoutOptions::default(),
    );
    let horiz_gutter = if spec.gutter_at_top { 0.0 } else { spec.gutter_pt };
    let margin_width_pt =
        (spec.width_pt - spec.margin_left_pt - spec.margin_right_pt - horiz_gutter).max(36.0);
    let margin_height_pt = (spec.height_pt - spec.margin_top_pt - spec.margin_bottom_pt).max(36.0);
    let column_width_pt = spec
        .columns
        .first()
        .map_or(margin_width_pt, |c| c.width_pt.max(36.0));
    SectionContentBoundsPt {
        margin_width_pt,
        margin_height_pt,
        column_width_pt,
    }
}

/// Complete layout descriptor for one OOXML section (`w:sectPr`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SectionSpec {
    pub(crate) width_pt: f64,
    pub(crate) height_pt: f64,
    pub(crate) margin_top_signed_pt: f64,
    pub(crate) margin_bottom_signed_pt: f64,
    pub(crate) margin_top_pt: f64,
    pub(crate) margin_bottom_pt: f64,
    pub(crate) margin_left_pt: f64,
    pub(crate) margin_right_pt: f64,
    pub(crate) gutter_pt: f64,
    pub(crate) gutter_at_top: bool,
    pub(crate) rtl_gutter: bool,
    pub(crate) bidi: bool,
    pub(crate) mirror_margins: bool,
    pub(crate) header_distance_pt: f64,
    pub(crate) footer_distance_pt: f64,
    pub(crate) title_pg: bool,
    pub(crate) no_endnote: bool,
    pub(crate) columns: Vec<ColumnSpec>,
    pub(crate) has_column_sep: bool,
    pub(crate) break_type: SectionBreakType,
    pub(crate) pg_num_start: Option<u32>,
    pub(crate) pg_num_fmt: NumberFormat,
    pub(crate) pg_num_chap_style: Option<u8>,
    pub(crate) pg_num_chap_sep: ChapterSep,
    pub(crate) paper_src: Option<PaperSourceSpec>,
    pub(crate) form_prot: Option<bool>,
    pub(crate) line_numbering: Option<LineNumberingSpec>,
    pub(crate) v_align: PageVerticalAlign,
    pub(crate) grid_pitch_pt: Option<f64>,
    pub(crate) doc_grid_type: DocGridType,
    pub(crate) char_space_raw: Option<i32>,
    pub(crate) page_borders: Option<PageBordersSpec>,
    pub(crate) hf_rels: [Option<Arc<str>>; 6],
    pub(crate) footnote_pr: RawNotePr,
    pub(crate) endnote_pr: RawNotePr,
    pub(crate) text_direction: TextDirection,
}

impl SectionSpec {
    pub(crate) fn single_col_for_fragment(col_width: f64) -> Self {
        Self {
            width_pt: col_width.max(36.0),
            height_pt: 792.0,
            margin_top_signed_pt: 0.0,
            margin_bottom_signed_pt: 0.0,
            margin_top_pt: 0.0,
            margin_bottom_pt: 0.0,
            margin_left_pt: 0.0,
            margin_right_pt: 0.0,
            gutter_pt: 0.0,
            gutter_at_top: false,
            rtl_gutter: false,
            bidi: false,
            mirror_margins: false,
            header_distance_pt: 36.0,
            footer_distance_pt: 36.0,
            title_pg: false,
            no_endnote: false,
            columns: vec![ColumnSpec {
                x_offset_pt: 0.0,
                width_pt: col_width.max(18.0),
            }],
            has_column_sep: false,
            break_type: SectionBreakType::NextPage,
            pg_num_start: None,
            pg_num_fmt: NumberFormat::Decimal,
            pg_num_chap_style: None,
            pg_num_chap_sep: ChapterSep::Hyphen,
            paper_src: None,
            form_prot: None,
            line_numbering: None,
            v_align: PageVerticalAlign::Top,
            grid_pitch_pt: None,
            doc_grid_type: DocGridType::Default,
            char_space_raw: None,
            page_borders: None,
            hf_rels: Default::default(),
            footnote_pr: RawNotePr::default(),
            endnote_pr: RawNotePr::default(),
            text_direction: TextDirection::LrTb,
        }
    }

    pub(crate) fn content_height_pt(&self) -> f64 {
        (self.height_pt - self.margin_top_pt - self.margin_bottom_pt).max(18.0)
    }

    pub(crate) const fn char_grid_spec(&self) -> CharGridSpec {
        CharGridSpec {
            grid_type: self.doc_grid_type,
            char_space_raw: self.char_space_raw,
        }
    }

    pub(crate) fn page_and_margin_rects(&self) -> (kurbo::Rect, kurbo::Rect) {
        let page = kurbo::Rect::new(0.0, 0.0, self.width_pt, self.height_pt);
        let x1 = (self.width_pt - self.margin_right_pt).max(self.margin_left_pt);
        let y1 = (self.height_pt - self.margin_bottom_pt).max(self.margin_top_pt);
        let margin = kurbo::Rect::new(self.margin_left_pt, self.margin_top_pt, x1, y1);
        (page, margin)
    }
}

/// Contiguous range of story blocks belonging to one section.
pub(crate) struct SectionStorySlice<'a> {
    pub(crate) spec: SectionSpec,
    pub(crate) blocks: &'a [StoryBlock],
    pub(crate) is_trailing_empty: bool,
}

pub(crate) fn wml_attr<'a>(el: &'a OoxmlElement, name: &str) -> Option<&'a str> {
    el.wml_attr(name)
}

pub(crate) fn r_attr<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    for attr in &el.attributes {
        if attr.namespace == XmlNamespace::Rels && attr.local_name.as_ref() == local {
            return Some(attr.value.as_ref());
        }
    }
    el.wml_attr(local)
}

pub(crate) fn attr_signed_twips_f64(el: &OoxmlElement, name: &str) -> Option<f64> {
    let raw = wml_attr(el, name)?;
    let trimmed = raw.trim();
    let pt = if let Ok(parsed) = trimmed.parse::<i64>() {
        parsed as f64 / 20.0
    } else if let Some(pt_str) = trimmed.strip_suffix("pt") {
        let val = pt_str.trim().parse::<f64>().ok()?;
        if !val.is_finite() {
            return None;
        }
        val
    } else {
        let tw = trimmed.parse::<f64>().ok()?;
        if !tw.is_finite() {
            return None;
        }
        tw / 20.0
    };
    Some(pt.clamp(
        -MAX_PARAGRAPH_SPACING_PT * 2.0,
        MAX_PARAGRAPH_SPACING_PT * 2.0,
    ))
}

pub(crate) fn on_off_str(raw: &str) -> bool {
    !matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off"
    )
}

pub(crate) fn read_section_settings(pkg: &OoxmlPackage) -> (bool, bool) {
    let Some(settings_id) = settings_part_id(pkg) else {
        return (false, false);
    };
    let Some(part) = pkg.part(&settings_id) else {
        return (false, false);
    };
    let mut mirror_margins = false;
    let mut gutter_at_top = false;
    for child in &part.root.children {
        let OoxmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace != XmlNamespace::Wml {
            continue;
        }
        match el.local_name.as_ref() {
            "mirrorMargins" => mirror_margins = wml_attr(el, "val").is_none_or(on_off_str),
            "gutterAtTop" => gutter_at_top = wml_attr(el, "val").is_none_or(on_off_str),
            _ => {}
        }
    }
    (mirror_margins, gutter_at_top)
}

#[allow(dead_code)]
pub(crate) fn read_mirror_margins_setting(pkg: &OoxmlPackage) -> bool {
    read_section_settings(pkg).0
}

/// Splits body story blocks into sections delimited by `w:pPr/w:sectPr` and trailing `w:body/w:sectPr`.
pub(crate) fn group_blocks_into_sections<'a>(
    blocks: &'a [StoryBlock],
    trailing_sect_pr: Option<&'a OoxmlElement>,
    mirror_margins_setting: bool,
    gutter_at_top_setting: bool,
    theme: &ThemeCatalog,
    options: &LayoutOptions<'_>,
) -> Result<Vec<SectionStorySlice<'a>>, LayoutError> {
    let mut sections = Vec::new();
    let mut start = 0usize;
    for (idx, block) in blocks.iter().enumerate() {
        if let StoryBlock::Paragraph(sp) = block
            && let Some(sect_pr) = &sp.sect_pr
        {
            if sections.len() >= MAX_DOCUMENT_SECTIONS {
                return Err(LayoutError::ResourceLimitExceeded(format!(
                    "document exceeded {MAX_DOCUMENT_SECTIONS} sections"
                )));
            }
            sections.push(SectionStorySlice {
                spec: parse_section_spec(
                    Some(sect_pr.as_ref()),
                    mirror_margins_setting,
                    gutter_at_top_setting,
                    theme,
                    options,
                ),
                blocks: &blocks[start..=idx],
                is_trailing_empty: false,
            });
            start = idx + 1;
        }
    }
    if start < blocks.len() || sections.is_empty() || trailing_sect_pr.is_some() {
        if sections.len() >= MAX_DOCUMENT_SECTIONS {
            return Err(LayoutError::ResourceLimitExceeded(format!(
                "document exceeded {MAX_DOCUMENT_SECTIONS} sections"
            )));
        }
        let is_trailing_empty = start >= blocks.len() && !sections.is_empty();
        sections.push(SectionStorySlice {
            spec: parse_section_spec(
                trailing_sect_pr,
                mirror_margins_setting,
                gutter_at_top_setting,
                theme,
                options,
            ),
            blocks: &blocks[start..],
            is_trailing_empty,
        });
    }
    Ok(sections)
}

pub(crate) fn parse_raw_note_pr(el: &OoxmlElement) -> RawNotePr {
    let mut out = RawNotePr::default();
    for child in &el.children {
        let OoxmlNode::Element(ce) = child else {
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            continue;
        }
        match ce.local_name.as_ref() {
            "pos" => {
                if let Some(val) = wml_attr(ce, "val") {
                    out.pos = Some(val.trim().to_owned());
                }
            }
            "numFmt" => {
                if let Some(val) = wml_attr(ce, "val") {
                    out.num_fmt = Some(NumberFormat::from_wml(val));
                }
            }
            "numStart" => {
                if let Some(val) = wml_attr(ce, "val").and_then(|s| s.trim().parse::<u32>().ok()) {
                    out.num_start = Some(val.max(1));
                }
            }
            "numRestart" => {
                if let Some(val) = wml_attr(ce, "val") {
                    out.num_restart = Some(val.trim().to_owned());
                }
            }
            _ => {}
        }
    }
    out
}

pub(crate) fn parse_section_spec(
    sect_pr: Option<&OoxmlElement>,
    mirror_margins_setting: bool,
    gutter_at_top: bool,
    theme: &ThemeCatalog,
    options: &LayoutOptions<'_>,
) -> SectionSpec {
    let def_sz = options.default_section_size.unwrap_or(PageSize::LETTER);
    let def_mar = options
        .default_section_margins
        .unwrap_or(PageMargins::STANDARD_1_INCH);

    let mut width_pt = def_sz.width.to_points().value();
    let mut height_pt = def_sz.height.to_points().value();
    let mut margin_top_signed_pt = def_mar.top.to_points().value();
    let mut margin_bottom_signed_pt = def_mar.bottom.to_points().value();
    let mut margin_left_pt = def_mar.left.to_points().value();
    let mut margin_right_pt = def_mar.right.to_points().value();
    let mut gutter_pt = 0.0;
    let mut rtl_gutter = false;
    let mut mirror_margins = mirror_margins_setting;
    let mut header_distance_pt = 36.0;
    let mut footer_distance_pt = 36.0;
    let mut title_pg = false;
    let mut no_endnote = false;
    let mut break_type = SectionBreakType::NextPage;
    let mut pg_num_start = None;
    let mut pg_num_fmt = NumberFormat::Decimal;
    let mut pg_num_chap_style = None;
    let mut pg_num_chap_sep = ChapterSep::Hyphen;
    let mut paper_src = None;
    let mut form_prot = None;
    let mut line_numbering = None;
    let mut v_align = PageVerticalAlign::Top;
    let mut cols_elem: Option<&OoxmlElement> = None;
    let mut grid_pitch_pt = None;
    let mut doc_grid_type = DocGridType::Default;
    let mut char_space_raw = None;
    let mut page_borders = None;
    let mut hf_rels: [Option<Arc<str>>; 6] = Default::default();
    let mut footnote_pr = RawNotePr::default();
    let mut endnote_pr = RawNotePr::default();
    let mut sec_bidi = false;
    let mut text_direction = TextDirection::LrTb;

    if let Some(sp) = sect_pr {
        for child in &sp.children {
            let OoxmlNode::Element(el) = child else {
                continue;
            };
            if el.namespace != XmlNamespace::Wml {
                continue;
            }
            match el.local_name.as_ref() {
                "pgSz" => parse_pg_sz(el, &mut width_pt, &mut height_pt),
                "pgMar" => {
                    if let Some(t) = attr_signed_twips_f64(el, "top") {
                        margin_top_signed_pt = t;
                    }
                    if let Some(b) = attr_signed_twips_f64(el, "bottom") {
                        margin_bottom_signed_pt = b;
                    }
                    if let Some(l) = attr_signed_twips_f64(el, "left") {
                        margin_left_pt = l.max(0.0);
                    }
                    if let Some(r) = attr_signed_twips_f64(el, "right") {
                        margin_right_pt = r.max(0.0);
                    }
                    if let Some(g) = attr_signed_twips_f64(el, "gutter") {
                        gutter_pt = g.max(0.0);
                    }
                    if let Some(h) = attr_signed_twips_f64(el, "header") {
                        header_distance_pt = h.max(0.0);
                    }
                    if let Some(f) = attr_signed_twips_f64(el, "footer") {
                        footer_distance_pt = f.max(0.0);
                    }
                }
                "rtlGutter" => rtl_gutter = wml_attr(el, "val").is_none_or(on_off_str),
                "mirrorMargins" => mirror_margins = wml_attr(el, "val").is_none_or(on_off_str),
                "titlePg" => title_pg = wml_attr(el, "val").is_none_or(on_off_str),
                "noEndnote" => no_endnote = wml_attr(el, "val").is_none_or(on_off_str),
                "bidi" => sec_bidi = wml_attr(el, "val").is_none_or(on_off_str),
                "textDirection" => {
                    if let Some(dir) = wml_attr(el, "val").and_then(TextDirection::parse_wml) {
                        text_direction = dir;
                    }
                }
                "type" => break_type = parse_break_type(wml_attr(el, "val")),
                "pgNumType" => {
                    if let Some(s) = wml_attr(el, "start").and_then(|v| v.parse::<u32>().ok()) {
                        pg_num_start = Some(s);
                    }
                    if let Some(fmt_raw) = wml_attr(el, "fmt") {
                        pg_num_fmt = NumberFormat::from_wml(fmt_raw);
                    }
                    if let Some(cs) = wml_attr(el, "chapStyle")
                        .and_then(|v| v.trim().parse::<u8>().ok())
                        .filter(|&lvl| (1..=9).contains(&lvl))
                    {
                        pg_num_chap_style = Some(cs);
                    }
                    if let Some(sep_raw) = wml_attr(el, "chapSep") {
                        pg_num_chap_sep = ChapterSep::from_wml(sep_raw);
                    }
                }
                "paperSrc" => {
                    let first = wml_attr(el, "first").and_then(|v| v.trim().parse::<u32>().ok());
                    let other = wml_attr(el, "other").and_then(|v| v.trim().parse::<u32>().ok());
                    if first.is_some() || other.is_some() {
                        paper_src = Some(PaperSourceSpec {
                            first_page_tray: first,
                            other_pages_tray: other,
                        });
                    }
                }
                "formProt" => {
                    form_prot = Some(wml_attr(el, "val").is_none_or(on_off_str));
                }
                "lnNumType" => line_numbering = Some(parse_line_numbering(el)),
                "vAlign" => {
                    v_align = match wml_attr(el, "val") {
                        Some("center") => PageVerticalAlign::Center,
                        Some("bottom") => PageVerticalAlign::Bottom,
                        Some("both") => PageVerticalAlign::Both,
                        _ => PageVerticalAlign::Top,
                    };
                }
                "cols" => cols_elem = Some(el.as_ref()),
                "docGrid" => {
                    (doc_grid_type, grid_pitch_pt, char_space_raw) = parse_doc_grid(el);
                }
                "pgBorders" => page_borders = Some(parse_page_borders(el, theme)),
                "headerReference" | "footerReference" => {
                    let is_hdr = el.local_name.as_ref() == "headerReference";
                    if let Some(rid) = r_attr(el, "id") {
                        let role = match (is_hdr, wml_attr(el, "type")) {
                            (true, Some("first")) => HeaderFooterRole::HeaderFirst,
                            (true, Some("even")) => HeaderFooterRole::HeaderEven,
                            (true, _) => HeaderFooterRole::HeaderDefault,
                            (false, Some("first")) => HeaderFooterRole::FooterFirst,
                            (false, Some("even")) => HeaderFooterRole::FooterEven,
                            (false, _) => HeaderFooterRole::FooterDefault,
                        };
                        hf_rels[role as usize] = Some(Arc::from(rid));
                    }
                }
                "footnotePr" => footnote_pr = parse_raw_note_pr(el),
                "endnotePr" => endnote_pr = parse_raw_note_pr(el),
                _ => {}
            }
        }
    }

    let top_gutter = if gutter_at_top { gutter_pt } else { 0.0 };
    let horiz_gutter = if gutter_at_top { 0.0 } else { gutter_pt };
    let margin_top_pt = margin_top_signed_pt.abs() + top_gutter;
    let margin_bottom_pt = margin_bottom_signed_pt.abs();
    let content_width = (width_pt - margin_left_pt - margin_right_pt - horiz_gutter).max(36.0);
    let (columns, has_column_sep) = parse_section_columns(cols_elem, content_width, sec_bidi);

    let mut spec = SectionSpec {
        width_pt,
        height_pt,
        margin_top_signed_pt,
        margin_bottom_signed_pt,
        margin_top_pt,
        margin_bottom_pt,
        margin_left_pt,
        margin_right_pt,
        gutter_pt,
        gutter_at_top,
        rtl_gutter,
        bidi: sec_bidi,
        mirror_margins,
        header_distance_pt,
        footer_distance_pt,
        title_pg,
        no_endnote,
        columns,
        has_column_sep,
        break_type,
        pg_num_start,
        pg_num_fmt,
        pg_num_chap_style,
        pg_num_chap_sep,
        paper_src,
        form_prot,
        line_numbering,
        v_align,
        grid_pitch_pt,
        doc_grid_type,
        char_space_raw,
        page_borders,
        hf_rels,
        footnote_pr,
        endnote_pr,
        text_direction,
    };
    apply_view_mode_section_overrides(options, sec_bidi, &mut spec);
    spec
}

fn parse_doc_grid(el: &OoxmlElement) -> (DocGridType, Option<f64>, Option<i32>) {
    let doc_grid_type = DocGridType::from_wml(wml_attr(el, "type").unwrap_or("default"));
    let grid_pitch_pt = if matches!(
        doc_grid_type,
        DocGridType::Lines | DocGridType::LinesAndChars | DocGridType::SnapToChars
    ) {
        attr_signed_twips_f64(el, "linePitch").filter(|&p| p > 0.0)
    } else {
        None
    };
    let char_space_raw = wml_attr(el, "charSpace").and_then(parse_char_space_4096);
    (doc_grid_type, grid_pitch_pt, char_space_raw)
}

fn parse_line_numbering(el: &OoxmlElement) -> LineNumberingSpec {
    let count_by = wml_attr(el, "countBy")
        .and_then(|v| v.trim().parse::<i32>().ok())
        .map_or(LineNumberingSpec::MIN_COUNT_BY, |v| {
            v.clamp(
                i32::from(LineNumberingSpec::MIN_COUNT_BY),
                i32::from(LineNumberingSpec::MAX_COUNT_BY),
            ) as u16
        });
    let start = wml_attr(el, "start")
        .and_then(|v| v.trim().parse::<i32>().ok())
        .map_or(LineNumberingSpec::MIN_START, |v| {
            v.clamp(
                LineNumberingSpec::MIN_START as i32,
                LineNumberingSpec::MAX_START as i32,
            ) as u32
        });
    let distance_twips = wml_attr(el, "distance")
        .and_then(crate::cascade::parse_twips_measure)
        .map(|v| v.clamp(0, LineNumberingSpec::MAX_DISTANCE_TWIPS));
    let restart = wml_attr(el, "restart")
        .and_then(LineNumberRestart::from_wml_str)
        .unwrap_or_default();
    LineNumberingSpec {
        count_by,
        start,
        distance_twips,
        restart,
    }
}

const CONTINUOUS_VIEW_MARGIN_PT: f64 = 24.0;

fn apply_view_mode_section_overrides(
    options: &LayoutOptions<'_>,
    sec_bidi: bool,
    spec: &mut SectionSpec,
) {
    match options.view_mode {
        DocumentViewMode::WebLayout => {
            let fallback_w = spec
                .width_pt
                .clamp(MIN_VIEWPORT_WIDTH_PT, MAX_VIEWPORT_WIDTH_PT)
                .round() as u32;
            let q_w = quantize_viewport_width_pt(options.viewport_width_pt).unwrap_or(fallback_w);
            spec.width_pt = f64::from(q_w);
            spec.margin_left_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_right_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_top_signed_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_bottom_signed_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_top_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_bottom_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.gutter_pt = 0.0;
            spec.rtl_gutter = false;
            spec.mirror_margins = false;
            spec.header_distance_pt = 0.0;
            spec.footer_distance_pt = 0.0;
            spec.title_pg = false;
            spec.v_align = PageVerticalAlign::Top;
            spec.page_borders = None;
            spec.line_numbering = None;
            spec.hf_rels = Default::default();
            let content_w = (spec.width_pt - spec.margin_left_pt - spec.margin_right_pt).max(36.0);
            spec.columns = parse_section_columns(None, content_w, sec_bidi).0;
            spec.has_column_sep = false;
        }
        DocumentViewMode::Draft => {
            spec.margin_top_signed_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_bottom_signed_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_top_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.margin_bottom_pt = CONTINUOUS_VIEW_MARGIN_PT;
            spec.gutter_pt = 0.0;
            spec.rtl_gutter = false;
            spec.mirror_margins = false;
            spec.header_distance_pt = 0.0;
            spec.footer_distance_pt = 0.0;
            spec.title_pg = false;
            spec.v_align = PageVerticalAlign::Top;
            spec.page_borders = None;
            spec.line_numbering = None;
            spec.hf_rels = Default::default();
            let content_w = (spec.width_pt - spec.margin_left_pt - spec.margin_right_pt).max(36.0);
            spec.columns = parse_section_columns(None, content_w, sec_bidi).0;
            spec.has_column_sep = false;
        }
        DocumentViewMode::PrintLayout
        | DocumentViewMode::Outline
        | DocumentViewMode::ReadMode
        | DocumentViewMode::PrintPreview => {}
    }
}

fn parse_pg_sz(el: &OoxmlElement, width_pt: &mut f64, height_pt: &mut f64) {
    if let Some(w) = attr_signed_twips_f64(el, "w") {
        *width_pt = w.max(72.0);
    }
    if let Some(h) = attr_signed_twips_f64(el, "h") {
        *height_pt = h.max(72.0);
    }
}

fn parse_break_type(val: Option<&str>) -> SectionBreakType {
    match val {
        Some("continuous") => SectionBreakType::Continuous,
        Some("evenPage") => SectionBreakType::EvenPage,
        Some("oddPage") => SectionBreakType::OddPage,
        Some("nextColumn") => SectionBreakType::NextColumn,
        _ => SectionBreakType::NextPage,
    }
}

fn parse_page_borders(el: &OoxmlElement, theme: &ThemeCatalog) -> PageBordersSpec {
    let offset_from = match wml_attr(el, "offsetFrom") {
        Some("text") => PageBordersOffset::Text,
        _ => PageBordersOffset::Page,
    };
    let display = match wml_attr(el, "display") {
        Some("firstPage") => PageBordersDisplay::FirstPage,
        Some("notFirstPage") => PageBordersDisplay::NotFirstPage,
        _ => PageBordersDisplay::AllPages,
    };
    let z_order = match wml_attr(el, "zOrder") {
        Some("back") => PageBordersZOrder::Back,
        _ => PageBordersZOrder::Front,
    };
    let mut spec = PageBordersSpec {
        top: None,
        left: None,
        bottom: None,
        right: None,
        offset_from,
        display,
        z_order,
    };
    for child in &el.children {
        let OoxmlNode::Element(edge_el) = child else {
            continue;
        };
        if edge_el.namespace != XmlNamespace::Wml {
            continue;
        }
        let mut parsed = parse_border_from_element(edge_el, Some(theme));
        if let Some(edge) = parsed.as_mut()
            && !is_standard_line_border(&edge.val)
        {
            // OOXML ST_Border decorative art borders specify w:sz in points (4..=31),
            // whereas standard line borders use eighths of a point.
            let art_pt = wml_attr(edge_el, "sz")
                .and_then(|v| v.trim().parse::<u32>().ok())
                .map_or(12.0, |sz| f64::from(sz).clamp(4.0, 31.0));
            edge.width_pt = art_pt;
        }
        match edge_el.local_name.as_ref() {
            "top" => spec.top = parsed,
            "left" => spec.left = parsed,
            "bottom" => spec.bottom = parsed,
            "right" => spec.right = parsed,
            _ => {}
        }
    }
    spec
}

fn parse_section_columns(
    cols_elem: Option<&OoxmlElement>,
    content_width: f64,
    sec_bidi: bool,
) -> (Vec<ColumnSpec>, bool) {
    let Some(el) = cols_elem else {
        return (
            vec![ColumnSpec {
                x_offset_pt: 0.0,
                width_pt: content_width,
            }],
            false,
        );
    };
    let num = wml_attr(el, "num")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_SECTION_COLUMNS);
    let space_pt = attr_signed_twips_f64(el, "space").unwrap_or(36.0).max(0.0);
    let equal_width =
        wml_attr(el, "equalWidth") != Some("0") && wml_attr(el, "equalWidth") != Some("false");
    let sep = wml_attr(el, "sep").is_some_and(on_off_str);
    let bidi = wml_attr(el, "bidi").map_or(sec_bidi, on_off_str);

    let mut cols = if !equal_width {
        parse_custom_columns(el, content_width, space_pt)
    } else {
        Vec::new()
    };
    if cols.is_empty() {
        let max_total_gap = (content_width - 18.0 * num as f64).max(0.0);
        let eff_space = if num > 1 {
            space_pt.min(max_total_gap / (num - 1) as f64)
        } else {
            0.0
        };
        let total_gap = eff_space * (num.saturating_sub(1)) as f64;
        let col_w = ((content_width - total_gap) / num as f64).clamp(18.0, content_width);
        for i in 0..num {
            cols.push(ColumnSpec {
                x_offset_pt: ((col_w + eff_space) * i as f64)
                    .clamp(0.0, (content_width - col_w).max(0.0)),
                width_pt: col_w,
            });
        }
    }
    if bidi && cols.len() > 1 {
        for c in &mut cols {
            let max_x = (content_width - c.width_pt).max(0.0);
            c.x_offset_pt = (content_width - c.x_offset_pt - c.width_pt).clamp(0.0, max_x);
        }
    }
    (cols, sep)
}

fn parse_custom_columns(
    el: &OoxmlElement,
    content_width: f64,
    default_space: f64,
) -> Vec<ColumnSpec> {
    let mut custom = Vec::new();
    let mut x = 0.0_f64;
    for child in &el.children {
        let OoxmlNode::Element(col) = child else {
            continue;
        };
        if col.namespace == XmlNamespace::Wml && col.local_name.as_ref() == "col" {
            let remaining = (content_width - x).max(0.0);
            if remaining <= 0.0 && !custom.is_empty() {
                break;
            }
            let raw_w = attr_signed_twips_f64(col, "w")
                .unwrap_or(content_width)
                .max(18.0);
            let w = raw_w.min(remaining);
            let sp = attr_signed_twips_f64(col, "space")
                .unwrap_or(default_space)
                .max(0.0);
            let x_offset_pt = x.clamp(0.0, content_width);
            let width_pt = w.clamp(0.0, (content_width - x_offset_pt).max(0.0));
            custom.push(ColumnSpec {
                x_offset_pt,
                width_pt,
            });
            x = (x_offset_pt + width_pt + sp).min(content_width);
            if custom.len() >= MAX_SECTION_COLUMNS {
                break;
            }
        }
    }
    custom
}

/// Computes `(effective_left_pt, effective_right_pt)` accounting for `mirrorMargins`, `gutter`, and `rtlGutter`.
#[must_use]
pub(crate) fn effective_page_lr_margins(
    spec: &SectionSpec,
    display_page_number: u32,
) -> (f64, f64) {
    let is_even = display_page_number.is_multiple_of(2);
    let flipped = spec.mirror_margins && is_even;
    let horiz_gutter = if spec.gutter_at_top {
        0.0
    } else {
        spec.gutter_pt
    };
    if !flipped {
        if spec.rtl_gutter {
            (spec.margin_left_pt, spec.margin_right_pt + horiz_gutter)
        } else {
            (spec.margin_left_pt + horiz_gutter, spec.margin_right_pt)
        }
    } else if spec.rtl_gutter {
        // Inside = margin_left_pt (right edge in RTL? flipped inside sits on left side of even RTL page)
        (spec.margin_right_pt + horiz_gutter, spec.margin_left_pt)
    } else {
        // Flipped LTR facing pages: inside (`left` + `gutter`) sits on the RIGHT edge of even pages
        (spec.margin_right_pt, spec.margin_left_pt + horiz_gutter)
    }
}

/// Returns true when `section_idx` uses multi-column flow balanced against a following `Continuous` break.
#[must_use]
pub(crate) fn is_section_continuous_balanced(
    section_idx: usize,
    specs: &[SectionSpec],
    compat: &CompatibilityProfile,
) -> bool {
    let Some(curr) = specs.get(section_idx) else {
        return false;
    };
    let Some(next) = specs.get(section_idx + 1) else {
        return false;
    };
    curr.columns.len() > 1
        && next.break_type == SectionBreakType::Continuous
        && !compat.applies(CompatibilityRule::NoColumnBalance)
}

/// Emits vertical column separator rules (`BorderEdgeKind::ColumnSeparator`) between adjacent columns.
pub(crate) fn emit_column_separators(
    spec: &SectionSpec,
    columns: &[SectionColumnBox],
    band_top_pt: f64,
) -> Vec<BorderBox> {
    if !spec.has_column_sep || columns.len() <= 1 {
        return Vec::new();
    }
    let band_bottom_pt = columns
        .iter()
        .flat_map(|col| col.blocks.iter())
        .map(|b| b.rect().y1)
        .fold(band_top_pt, f64::max);
    if band_bottom_pt <= band_top_pt + 1e-3 {
        return Vec::new();
    }
    let mut seps = Vec::with_capacity(columns.len().saturating_sub(1));
    for pair in columns.windows(2) {
        let a = pair[0].rect;
        let b = pair[1].rect;
        let sep_x = if a.x1 <= b.x0 {
            (a.x1 + b.x0) * 0.5
        } else {
            (b.x1 + a.x0) * 0.5
        };
        seps.push(BorderBox {
            edge: BorderEdgeKind::ColumnSeparator,
            rect: Rect::new(sep_x - 0.25, band_top_pt, sep_x + 0.25, band_bottom_pt),
            style_val: Arc::from("single"),
            width_pt: 0.5,
            color: RgbColor::new(0, 0, 0),
            shadow: false,
        });
    }
    seps
}

/// Emits page-level borders (`w:pgBorders`) honoring `display`, `offsetFrom`, and edge specs.
pub(crate) fn emit_page_borders(
    spec: &SectionSpec,
    eff_content_rect: Rect,
    section_page_index: usize,
    display_page_number: u32,
) -> Vec<BorderBox> {
    let Some(pb) = &spec.page_borders else {
        return Vec::new();
    };
    let visible = match pb.display {
        PageBordersDisplay::AllPages => true,
        PageBordersDisplay::FirstPage => section_page_index == 0,
        PageBordersDisplay::NotFirstPage => section_page_index > 0,
    };
    if !visible {
        return Vec::new();
    }
    let inset_space = |edge: &Option<ResolvedBorderEdge>| {
        edge.as_ref()
            .map_or(0.0, |e| e.space_pt.clamp(0.0, MAX_BORDER_SPACE_PT))
    };
    let (frame_x0, frame_y0, frame_x1, frame_y1) = match pb.offset_from {
        PageBordersOffset::Page => {
            let mut gx0 = 0.0;
            let mut gy0 = 0.0;
            let mut gx1 = 0.0;
            if spec.gutter_pt > 0.0 {
                if spec.gutter_at_top {
                    gy0 = spec.gutter_pt;
                } else {
                    let is_even = display_page_number.is_multiple_of(2);
                    let flipped = spec.mirror_margins && is_even;
                    let gutter_left = (!flipped && !spec.rtl_gutter) || (flipped && spec.rtl_gutter);
                    if gutter_left {
                        gx0 = spec.gutter_pt;
                    } else {
                        gx1 = spec.gutter_pt;
                    }
                }
            }
            (
                (gx0 + inset_space(&pb.left)).min(spec.width_pt * 0.45),
                (gy0 + inset_space(&pb.top)).min(spec.height_pt * 0.45),
                (spec.width_pt - gx1 - inset_space(&pb.right)).max(spec.width_pt * 0.55),
                (spec.height_pt - inset_space(&pb.bottom)).max(spec.height_pt * 0.55),
            )
        }
        PageBordersOffset::Text => (
            (eff_content_rect.x0 - inset_space(&pb.left)).max(0.0),
            (eff_content_rect.y0 - inset_space(&pb.top)).max(0.0),
            (eff_content_rect.x1 + inset_space(&pb.right)).min(spec.width_pt),
            (eff_content_rect.y1 + inset_space(&pb.bottom)).min(spec.height_pt),
        ),
    };
    let mut out = Vec::new();
    push_page_border_edge(
        &mut out, &pb.top, frame_x0, frame_y0, frame_x1, frame_y0, true,
    );
    push_page_border_edge(
        &mut out, &pb.bottom, frame_x0, frame_y1, frame_x1, frame_y1, true,
    );
    push_page_border_edge(
        &mut out, &pb.left, frame_x0, frame_y0, frame_x0, frame_y1, false,
    );
    push_page_border_edge(
        &mut out, &pb.right, frame_x1, frame_y0, frame_x1, frame_y1, false,
    );
    out
}

fn push_page_border_edge(
    out: &mut Vec<BorderBox>,
    edge: &Option<ResolvedBorderEdge>,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    horizontal: bool,
) {
    let Some(spec) = edge else {
        return;
    };
    let half = spec.width_pt * 0.5;
    let rect = if horizontal {
        Rect::new(x0, y0 - half, x1, y0 + half)
    } else {
        Rect::new(x0 - half, y0, x0 + half, y1)
    };
    out.push(BorderBox {
        edge: BorderEdgeKind::PageBorder,
        rect,
        style_val: spec.val.clone(),
        width_pt: spec.width_pt,
        color: spec.color.unwrap_or_else(|| RgbColor::new(0, 0, 0)),
        shadow: spec.shadow,
    });
}

/// Applies `w:vAlign` (`center`, `bottom`, `both`) to a laid-out column band's blocks.
pub(crate) fn apply_band_vertical_alignment(
    col_blocks: &mut [Vec<BlockBox>],
    v_align: PageVerticalAlign,
    band_top_pt: f64,
    band_bottom_pt: f64,
) {
    if v_align == PageVerticalAlign::Top {
        return;
    }
    let avail_h = (band_bottom_pt - band_top_pt).max(0.0);
    if avail_h <= 0.0 {
        return;
    }
    let mut min_y0 = f64::INFINITY;
    let mut max_y1 = f64::NEG_INFINITY;
    for col in col_blocks.iter() {
        for blk in col {
            let r = blk.rect();
            min_y0 = min_y0.min(r.y0);
            max_y1 = max_y1.max(r.y1);
        }
    }
    if !min_y0.is_finite() || max_y1 <= min_y0 {
        return;
    }
    let content_h = max_y1 - min_y0;
    let slack = (avail_h - content_h).max(0.0);
    if slack <= 0.25 {
        return;
    }
    match v_align {
        PageVerticalAlign::Top => {}
        PageVerticalAlign::Center => {
            let dy = ((band_top_pt + band_bottom_pt) * 0.5 - (min_y0 + max_y1) * 0.5).max(0.0);
            for col in col_blocks {
                shift_blocks_xy(col, 0.0, dy);
            }
        }
        PageVerticalAlign::Bottom => {
            let dy = (band_bottom_pt - max_y1).max(0.0);
            for col in col_blocks {
                shift_blocks_xy(col, 0.0, dy);
            }
        }
        PageVerticalAlign::Both => {
            for col in col_blocks {
                if col.len() <= 1 {
                    continue;
                }
                let col_max = col.iter().map(|b| b.rect().y1).fold(band_top_pt, f64::max);
                let col_slack = (band_bottom_pt - col_max).max(0.0);
                let gaps = (col.len() - 1) as f64;
                for (idx, blk) in col.iter_mut().enumerate().skip(1) {
                    let dy = col_slack * (idx as f64 / gaps);
                    shift_block_xy(blk, 0.0, dy);
                }
            }
        }
    }
}

/// Shifts a slice of laid-out blocks cleanly by `(dx, dy)` in page points.
pub(crate) fn shift_blocks_xy(blocks: &mut [BlockBox], dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    for blk in blocks {
        shift_block_xy(blk, dx, dy);
    }
}

/// Shifts one laid-out block (paragraph or nested table recursively) by `(dx, dy)` in page points.
pub(crate) fn shift_block_xy(blk: &mut BlockBox, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    match blk {
        BlockBox::Paragraph(p) => shift_paragraph_xy(Arc::make_mut(p), dx, dy),
        BlockBox::Table(t) => shift_table_xy(Arc::make_mut(t), dx, dy),
        BlockBox::SubDocument(s) => {
            let sub = Arc::make_mut(s);
            sub.rect = shift_rect(sub.rect, dx, dy);
        }
    }
}

pub(crate) fn shift_rect(r: Rect, dx: f64, dy: f64) -> Rect {
    Rect::new(r.x0 + dx, r.y0 + dy, r.x1 + dx, r.y1 + dy)
}

fn shift_paragraph_xy(p: &mut ParagraphBox, dx: f64, dy: f64) {
    p.rect = shift_rect(p.rect, dx, dy);
    p.content_rect = shift_rect(p.content_rect, dx, dy);
    p.empty_baseline_y_pt += dy;
    p.empty_caret_x_pt += dx;
    for line in Arc::make_mut(&mut p.lines) {
        shift_line_contents_xy(line, dx, dy, false);
    }
    for b in Arc::make_mut(&mut p.borders) {
        b.rect = shift_rect(b.rect, dx, dy);
    }
    for s in Arc::make_mut(&mut p.shadings) {
        s.rect = shift_rect(s.rect, dx, dy);
    }
    for q in Arc::make_mut(&mut p.proof_squiggles) {
        q.x_pt += dx;
        q.baseline_y_pt += dy;
    }
    for ctl in Arc::make_mut(&mut p.sdt_controls) {
        ctl.rect = shift_rect(ctl.rect, dx, dy);
    }
}

fn shift_table_xy(t: &mut TableBox, dx: f64, dy: f64) {
    t.rect = shift_rect(t.rect, dx, dy);
    for b in Arc::make_mut(&mut t.borders) {
        b.rect = shift_rect(b.rect, dx, dy);
    }
    for s in Arc::make_mut(&mut t.shadings) {
        s.rect = shift_rect(s.rect, dx, dy);
    }
    for row in Arc::make_mut(&mut t.rows) {
        row.rect = shift_rect(row.rect, dx, dy);
        for cell in Arc::make_mut(&mut row.cells) {
            cell.rect = shift_rect(cell.rect, dx, dy);
            shift_blocks_xy(Arc::make_mut(&mut cell.blocks), dx, dy);
        }
    }
}

/// Shared line-coordinate shifter used both by initial placement (`reset_y0 = true`) and post-layout shifts (`reset_y0 = false`).
pub(crate) fn shift_line_contents_xy(line: &mut LineBox, dx: f64, dy: f64, reset_y0: bool) {
    let is_vert = line.vertical_mode.is_vertical_flow();
    line.rect = if reset_y0 && !is_vert {
        Rect::new(
            line.rect.x0 + dx,
            dy,
            line.rect.x1 + dx,
            dy + line.rect.height(),
        )
    } else {
        shift_rect(line.rect, dx, dy)
    };
    if is_vert {
        line.baseline_y_pt += dx;
    } else {
        line.baseline_y_pt += dy;
    }

    for r in Arc::make_mut(&mut line.runs) {
        r.x_pt += dx;
        r.baseline_y_pt += dy;
        for g in Arc::make_mut(&mut r.glyphs) {
            g.x_pt += dx as f32;
            g.y_pt += dy as f32;
        }
    }
    for sp in Arc::make_mut(&mut line.spacers) {
        sp.x_pt += dx;
        sp.y_pt += dy;
        match &mut sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => {
                shift_drawing_box(Arc::make_mut(db), dx, dy);
            }
            InlineSpacerKind::Equation(Some(mb)) => {
                crate::omml::shift_math_layout_box(Arc::make_mut(mb), dx, dy);
            }
            InlineSpacerKind::Ruby(Some(rb)) => {
                crate::model::shift_ruby_layout_box(Arc::make_mut(rb), dx, dy);
            }
            InlineSpacerKind::AttachmentCard(card) => {
                crate::drawing::shift_attachment_card(Arc::make_mut(card), dx, dy);
            }
            _ => {}
        }
    }
    for tl in Arc::make_mut(&mut line.tab_leaders) {
        tl.rect = shift_rect(tl.rect, dx, dy);
        if is_vert {
            tl.baseline_y_pt += dx;
        } else {
            tl.baseline_y_pt += dy;
        }
    }
    for sh in Arc::make_mut(&mut line.shadings) {
        sh.rect = shift_rect(sh.rect, dx, dy);
    }
    for b in Arc::make_mut(&mut line.inline_borders) {
        b.rect = shift_rect(b.rect, dx, dy);
    }
    for mark in Arc::make_mut(&mut line.formatting_marks) {
        mark.x_pt += dx;
        mark.baseline_y_pt += dy;
    }
    if let Some(ref mut img) = line.list_bullet_image {
        let img_mut = Arc::make_mut(img);
        img_mut.rect = shift_rect(img_mut.rect, dx, dy);
    }
}

pub(crate) fn shift_drawing_box(db: &mut DrawingBox, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    db.rect = shift_rect(db.rect, dx, dy);
    if let Some(vp) = &mut db.vector_path {
        vp.apply_affine(kurbo::Affine::translate((dx, dy)));
    }
    if !db.textbox_blocks.is_empty() {
        let mut tb: Vec<BlockBox> = db.textbox_blocks.iter().cloned().collect();
        shift_blocks_xy(&mut tb, dx, dy);
        db.textbox_blocks = Arc::from(tb);
    }
    if !db.diagram_shapes.is_empty() {
        let mut shapes: Vec<crate::smartart::DiagramShapeBox> = db.diagram_shapes.to_vec();
        crate::smartart::shift_diagram_shapes(&mut shapes, dx, dy);
        db.diagram_shapes = Arc::from(shapes);
    }
    if let Some(card) = &mut db.attachment_card {
        crate::drawing::shift_attachment_card(Arc::make_mut(card), dx, dy);
    }
    if let Some(ex) = &mut db.style_extras {
        crate::model::shift_drawing_style_extras(Arc::make_mut(ex), dx, dy);
    }
}

/// Parses document-level `<w:background>` / `<v:background>` / `<v:fill>`.
pub(crate) fn parse_page_background(pkg: &OoxmlPackage) -> Option<PageBackground> {
    let main_part = pkg.main_part();
    let w_bg = main_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("background"))?;

    let v_bg = w_bg
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.local_name.as_ref() == "background");

    if let Some(vb) = v_bg
        && attr_local(vb, "filled")
            .is_some_and(|v| v.eq_ignore_ascii_case("f") || v.eq_ignore_ascii_case("false"))
    {
        return None;
    }

    let w_color = w_bg.wml_attr("color").and_then(parse_vml_color);
    let v_fillcolor = v_bg
        .and_then(|vb| attr_local(vb, "fillcolor"))
        .and_then(parse_vml_color);

    // Word omits page fill when neither <w:background w:color> nor <v:background fillcolor> is set.
    let base_color = w_color.or(v_fillcolor)?;

    let v_fill = v_bg.and_then(|vb| {
        vb.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.local_name.as_ref() == "fill")
    });

    let fill = v_fill.and_then(|vf| {
        let ftype = attr_local(vf, "type").unwrap_or("solid");
        let fg_color = v_fillcolor.unwrap_or(base_color);
        let color2 = attr_local(vf, "color2")
            .and_then(parse_vml_color)
            .unwrap_or(RgbColor::new(255, 255, 255));
        let rel_id = attr_local(vf, "id").map(Arc::<str>::from);
        let part_id = pkg.main_part_id().clone();

        match ftype {
            "pattern" => rel_id.map(|rel_id| VmlBackgroundFill::PatternImage {
                part_id,
                rel_id,
                fg_color,
                bg_color: color2,
            }),
            "frame" => rel_id.map(|rel_id| VmlBackgroundFill::FrameImage { part_id, rel_id }),
            "tile" => rel_id.map(|rel_id| VmlBackgroundFill::TileImage { part_id, rel_id }),
            "gradient" => {
                let angle_deg = attr_local(vf, "angle")
                    .and_then(|s| fast_float2::parse::<f64, _>(s.trim()).ok())
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0);
                let focus = parse_vml_pct(attr_local(vf, "focus").unwrap_or("0")).unwrap_or(0.0);
                let stops = parse_vml_gradient_stops(vf, fg_color, color2, focus, false);
                Some(VmlBackgroundFill::LinearGradient {
                    angle_deg,
                    focus,
                    stops: Arc::from(stops),
                })
            }
            "gradientRadial" => {
                let focus = parse_vml_pct(attr_local(vf, "focus").unwrap_or("0")).unwrap_or(0.0);
                let has_center = vf
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|e| {
                        e.local_name.as_ref() == "fill"
                            && attr_local(e, "type") == Some("gradientCenter")
                    });
                let (cx, cy) = parse_vml_focus_position(attr_local(vf, "focusposition"))
                    .unwrap_or(if has_center { (0.5, 0.5) } else { (0.0, 0.0) });
                let stops = parse_vml_gradient_stops(vf, fg_color, color2, focus, true);
                Some(VmlBackgroundFill::RadialGradient {
                    center_x: cx,
                    center_y: cy,
                    stops: Arc::from(stops),
                })
            }
            _ => None,
        }
    });

    Some(PageBackground { base_color, fill })
}

fn attr_local<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn parse_vml_pct(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if let Some(pct) = t.strip_suffix('%') {
        fast_float2::parse::<f64, _>(pct.trim())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v / 100.0).clamp(-1.0, 1.0))
    } else {
        fast_float2::parse::<f64, _>(t)
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(-1.0, 1.0))
    }
}

fn parse_vml_focus_position(raw: Option<&str>) -> Option<(f64, f64)> {
    let raw = raw?.trim();
    let (a, b) = raw.split_once(',')?;
    let parse_coord = |s: &str| -> Option<f64> {
        let t = s.trim();
        let val = if let Some(p) = t.strip_suffix('%') {
            fast_float2::parse::<f64, _>(p.trim()).ok()? / 100.0
        } else {
            fast_float2::parse::<f64, _>(t).ok()?
        };
        val.is_finite().then_some(val.clamp(0.0, 1.0))
    };
    Some((parse_coord(a)?, parse_coord(b)?))
}

fn parse_vml_gradient_stops(
    vf: &OoxmlElement,
    c1: RgbColor,
    c2: RgbColor,
    focus: f64,
    is_radial: bool,
) -> Vec<GradientStop> {
    if let Some(raw_colors) = attr_local(vf, "colors") {
        let mut stops = Vec::new();
        for entry in raw_colors.split(';') {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let Some((pos_raw, col_raw)) = entry.split_once(char::is_whitespace) else {
                continue;
            };
            let pos = if let Some(fixed) = pos_raw.trim().strip_suffix('f') {
                fast_float2::parse::<f64, _>(fixed)
                    .ok()
                    .map(|v| (v / 65536.0).clamp(0.0, 1.0))
            } else {
                fast_float2::parse::<f64, _>(pos_raw.trim())
                    .ok()
                    .map(|v| v.clamp(0.0, 1.0))
            };
            if let (Some(pos), Some(color)) = (pos, parse_vml_color(col_raw)) {
                stops.push(GradientStop {
                    pos,
                    color,
                    alpha: 1.0,
                });
            }
        }
        if stops.len() >= 2 {
            if is_radial && focus >= 0.99 {
                for st in &mut stops {
                    st.pos = 1.0 - st.pos;
                }
            }
            stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
            return stops;
        }
    }
    if !is_radial && (focus - 0.5).abs() < 0.05 {
        return vec![
            GradientStop {
                pos: 0.0,
                color: c1,
                alpha: 1.0,
            },
            GradientStop {
                pos: 0.5,
                color: c2,
                alpha: 1.0,
            },
            GradientStop {
                pos: 1.0,
                color: c1,
                alpha: 1.0,
            },
        ];
    }
    if focus >= 0.99 {
        vec![
            GradientStop {
                pos: 0.0,
                color: c2,
                alpha: 1.0,
            },
            GradientStop {
                pos: 1.0,
                color: c1,
                alpha: 1.0,
            },
        ]
    } else {
        vec![
            GradientStop {
                pos: 0.0,
                color: c1,
                alpha: 1.0,
            },
            GradientStop {
                pos: 1.0,
                color: c2,
                alpha: 1.0,
            },
        ]
    }
}

pub(crate) fn parse_vml_color(raw: &str) -> Option<RgbColor> {
    let base = raw.split_whitespace().next()?;
    if let Some(hex) = base.strip_prefix('#') {
        if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
            let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
            let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
            return Some(RgbColor::new(r, g, b));
        }
        return RgbColor::from_hex(hex);
    }
    if let Some(rgb) = RgbColor::from_hex(base) {
        return Some(rgb);
    }
    crate::theme_fmt::parse_preset_color_name(base)
}

fn is_standard_line_border(val: &str) -> bool {
    matches!(
        val.to_ascii_lowercase().as_str(),
        "nil"
            | "none"
            | "single"
            | "thick"
            | "double"
            | "dotted"
            | "dashed"
            | "dashsmallgap"
            | "dotdash"
            | "dashdotstroked"
            | "dotdotdash"
            | "triple"
            | "thinthicksmallgap"
            | "thickthinsmallgap"
            | "thinthickthinsmallgap"
            | "thinthickmediumgap"
            | "thickthinmediumgap"
            | "thinthickthinmediumgap"
            | "thinthicklargegap"
            | "thickthinlargegap"
            | "thinthickthinlargegap"
            | "wave"
            | "doublewave"
            | "threedemboss"
            | "threedengrave"
            | "outset"
            | "inset"
    )
}

#[cfg(test)]
mod tests {
    use rocx_store::WML_NS;

    use crate::line_break::{LayoutOptions, layout_document_full};
    use crate::tests::{build_test_pkg, bundled_measurer, collect_paragraphs};

    #[test]
    fn sections_cover_parity_fillers_landscape_unequal_cols_margins_valign_and_borders() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:vAlign w:val="center"/><w:pgBorders w:offsetFrom="page" w:display="firstPage"><w:top w:val="single" w:sz="12" w:color="112233"/><w:left w:val="single" w:sz="12" w:color="112233"/><w:bottom w:val="single" w:sz="12" w:color="112233"/><w:right w:val="single" w:sz="12" w:color="112233"/></w:pgBorders><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:gutter="720"/><w:rtlGutter/></w:sectPr></w:pPr><w:r><w:t>Sec1</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:vAlign w:val="bottom"/><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>Sec2 odd parity filler test</w:t></w:r></w:p>
                <w:p><w:r><w:t>Continuous col A</w:t></w:r></w:p>
                <w:p><w:r><w:t>Continuous col B</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="continuous"/><w:vAlign w:val="both"/><w:cols w:num="2" w:equalWidth="0" w:sep="1"><w:col w:w="3000" w:space="720"/><w:col w:w="5640"/></w:cols><w:pgBorders w:offsetFrom="text" w:display="notFirstPage"><w:top w:val="single" w:sz="6" w:color="445566"/></w:pgBorders><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:mirrorMargins/></w:settings>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert!(layout.pages.len() >= 3);
        assert!(!layout.pages[0].page_borders.is_empty());
        assert!(layout.pages.iter().any(|p| p.is_blank_filler));
        assert!(layout.pages.iter().any(|p| p.width_pt > p.height_pt));
        let p0 = collect_paragraphs(&layout, 0)[0];
        assert!(p0.content_rect.y0 > layout.pages[0].content_rect.y0);
    }

    #[test]
    fn resolve_section_content_size_pt_tracks_orientation_margins_columns_and_sections() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:pgSz w:w="15840" w:h="12240" w:orient="landscape"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr></w:pPr><w:r><w:t>Sec1</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec2</w:t></w:r></w:p>
                <w:sectPr><w:cols w:num="2" w:space="720"/><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);

        let body = super::find_body_element(&pkg.main_part().root).unwrap();
        let paras: Vec<_> = body
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .filter(|e| e.local_name.as_ref() == "p")
            .collect();
        let p0_id = paras[0].id;
        let p1_id = paras[1].id;

        // Sec1: 11x8.5 in landscape with 0.5in margins -> 720x540 pt printable.
        let s1 = super::resolve_section_content_size_pt(&pkg, Some(p0_id));
        assert!((s1.margin_width_pt - 720.0).abs() < 0.5);
        assert!((s1.margin_height_pt - 540.0).abs() < 0.5);
        assert!((s1.column_width_pt - 720.0).abs() < 0.5);

        // Sec2: A4 (595.3 x 841.9 pt) with 1in margins -> 451.3 x 697.9 pt, 2 equal cols w/ 36pt space.
        let s2 = super::resolve_section_content_size_pt(&pkg, Some(p1_id));
        assert!((s2.margin_width_pt - 451.3).abs() < 0.5);
        assert!((s2.margin_height_pt - 697.9).abs() < 0.5);
        assert!((s2.column_width_pt - (451.3 - 36.0) * 0.5).abs() < 0.5);
    }

    #[test]
    fn parse_pg_sz_honors_explicit_dimensions_when_orient_mismatches() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>A5 booklet</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="8419" w:h="11906" w:orient="landscape"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert!((layout.pages[0].width_pt - 420.95).abs() < 0.2);
        assert!((layout.pages[0].height_pt - 595.30).abs() < 0.2);
    }

    #[test]
    fn parse_pg_mar_and_pg_sz_accept_decimal_twips_and_pt_units() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Decimal section margins</w:t></w:r></w:p>
                <w:sectPr>
                    <w:pgSz w:w="11909.0" w:h="16834.5"/>
                    <w:pgMar w:top="566.9291338582677" w:right="566.9291338582677" w:bottom="566.9291338582677" w:left="566.9291338582677" w:header="36pt" w:footer="720.0"/>
                </w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let page = &layout.pages[0];
        let col = &page.columns[0];
        assert!((page.width_pt - 595.45).abs() < 0.1, "got {}", page.width_pt);
        assert!((page.height_pt - 841.725).abs() < 0.1, "got {}", page.height_pt);
        assert!((col.rect.x0 - 28.346).abs() < 0.1, "got x0={}", col.rect.x0);
        assert!(
            (col.rect.x1 - (595.45 - 28.346)).abs() < 0.1,
            "got x1={}",
            col.rect.x1
        );
        assert!((col.rect.y0 - 28.346).abs() < 0.1, "got y0={}", col.rect.y0);

        let invalid_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Fallback on non-finite</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="720" w:right="infpt" w:bottom="720" w:left="NaN"/></w:sectPr>
            </w:body></w:document>"#
        );
        let invalid_pkg = build_test_pkg(&invalid_doc, &styles, &settings, None, None);
        let invalid_layout = layout_document_full(&invalid_pkg, &measurer, None, &LayoutOptions::default())
            .expect("non-finite margins fall back safely");
        assert!((invalid_layout.pages[0].columns[0].rect.x0 - 72.0).abs() < 0.1);
        assert!(
            (invalid_layout.pages[0].columns[0].rect.x1 - (612.0 - 72.0)).abs() < 0.1
        );
    }

    #[test]
    fn chapter_prefixed_page_numbers_flow_into_page_pageref_and_toc() {
        use rocx_store::{
            CONTENT_TYPE_FOOTER, CONTENT_TYPE_NUMBERING, REL_TYPE_FOOTER, REL_TYPE_NUMBERING,
        };
        use crate::model::{BlockBox, PositionedRunKind};
        use crate::tests::{ExtraTestPart, build_test_pkg_extra};

        let numbering = format!(
            r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1">
                    <w:lvl w:ilvl="0"><w:start w:val="1"/><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr></w:style>
            </w:styles>"#
        );
        let footer_xml = format!(
            r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr=" PAGE "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:ftr>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{rels_ns}">
                <w:body>
                    <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="1" w:name="ch1"/><w:r><w:t>Intro Chapter</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                    <w:p><w:r><w:t xml:space="preserve">Ref ch2: </w:t></w:r><w:fldSimple w:instr=" PAGEREF ch2 "><w:r><w:t>0</w:t></w:r></w:fldSimple><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="2" w:name="ch2"/><w:r><w:t>Second Chapter</w:t></w:r><w:bookmarkEnd w:id="2"/></w:p>
                    <w:p><w:pPr><w:sectPr><w:footerReference w:type="default" r:id="rIdFtr"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:pgNumType w:chapStyle="1" w:chapSep="period"/></w:sectPr></w:pPr><w:r><w:t>Sec1 body</w:t></w:r></w:p>
                    <w:p><w:r><w:t>EmDash section</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:pgNumType w:start="1" w:chapStyle="1" w:chapSep="enDash"/></w:sectPr>
                </w:body>
            </w:document>"#,
            rels_ns = rocx_store::RELS_NS
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg_extra(
            &doc,
            &styles,
            &settings,
            None,
            None,
            &[
                ExtraTestPart {
                    part_path: "word/numbering.xml",
                    content_type: CONTENT_TYPE_NUMBERING,
                    rel_id: "rIdNum",
                    rel_type: REL_TYPE_NUMBERING,
                    target: "numbering.xml",
                    xml: &numbering,
                },
                ExtraTestPart {
                    part_path: "word/footer1.xml",
                    content_type: CONTENT_TYPE_FOOTER,
                    rel_id: "rIdFtr",
                    rel_type: REL_TYPE_FOOTER,
                    target: "footer1.xml",
                    xml: &footer_xml,
                },
            ],
        );
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert_eq!(layout.pages.len(), 3);
        assert_eq!(layout.pages[0].formatted_page_number.as_ref(), "1.1");
        assert_eq!(layout.pages[1].formatted_page_number.as_ref(), "2.2");
        assert_eq!(layout.pages[2].formatted_page_number.as_ref(), "2\u{2013}1");
        assert_eq!(layout.toc_entries.len(), 2);
        assert_eq!(layout.toc_entries[0].page_number, "1.1");
        assert_eq!(layout.toc_entries[1].page_number, "2.2");
        assert_eq!(
            layout.bookmarks.get("ch2").expect("ch2").display_page_number,
            "2.2"
        );
        let ftr_run = layout.pages[1]
            .footers
            .first()
            .and_then(|f| f.blocks.first())
            .and_then(|b| match b {
                BlockBox::Paragraph(p) => p
                    .lines
                    .first()
                    .and_then(|l| l.runs.iter().find(|r| r.kind == PositionedRunKind::FieldResult)),
                _ => None,
            })
            .expect("footer PAGE run");
        assert!(!ftr_run.glyphs.is_empty());
    }

    #[test]
    fn paper_src_and_form_prot_populate_page_layout_metadata() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec0 page 1</w:t><w:br w:type="page"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:paperSrc w:first="1" w:other="4"/><w:formProt w:val="0"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>Sec0 page 2</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec1 locked</w:t></w:r></w:p>
                <w:sectPr><w:paperSrc w:first="15"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        let pkg = build_test_pkg(&doc, &styles, &settings, None, None);
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert_eq!(layout.pages.len(), 3);
        assert_eq!(layout.pages[0].paper_tray_id, Some(1));
        assert!(!layout.pages[0].forms_protected);
        assert_eq!(layout.pages[1].paper_tray_id, Some(4));
        assert!(!layout.pages[1].forms_protected);
        assert_eq!(layout.pages[2].paper_tray_id, Some(15));
        assert!(layout.pages[2].forms_protected);
    }

    #[test]
    fn shift_line_contents_xy_shifts_vertical_tab_leader_baseline_by_dx() {
        use std::sync::Arc;

        use crate::cascade::TabStopLeader;
        use crate::model::{LineBox, TabLeaderBox};
        use crate::section::shift_line_contents_xy;
        use rocx_fonts::{FontKey, GlyphSynthesis, VerticalLayoutMode};

        let make_line = |vertical_mode: VerticalLayoutMode| LineBox {
            line_index: 0,
            rect: kurbo::Rect::new(0.0, 0.0, 14.0, 5.0),
            baseline_y_pt: 7.0,
            ascent_pt: 10.0,
            descent_pt: 4.0,
            is_rtl: false,
            is_last_line_of_paragraph: true,
            ended_by_manual_break: false,
            ended_by_page_break: false,
            ended_with_hyphen: false,
            utf16_start: 0,
            utf16_end: 0,
            runs: Arc::from([]),
            spacers: Arc::from([]),
            shadings: Arc::from([]),
            inline_borders: Arc::from([]),
            tab_leaders: Arc::from([TabLeaderBox {
                rect: kurbo::Rect::new(0.0, 1.0, 14.0, 4.0),
                baseline_y_pt: 7.0,
                leader: TabStopLeader::Dot,
                leader_char: '.',
                offset_pt: 0.0,
                advance_pt: 1.5,
                glyph_count: 2,
                glyph_id: 1,
                font_key: FontKey(1),
                font_size_pt: 10.0,
                synthesis: GlyphSynthesis::default(),
                color: crate::theme::RgbColor::new(0, 0, 0),
            }]),
            list_bullet_image: None,
            formatting_marks: Arc::from([]),
            proof_squiggles: Arc::from([]),
            language_spans: Arc::from([]),
            has_change_bar: false,
            change_bar_author_color: None,
            vertical_mode,
        };

        let mut vert = make_line(VerticalLayoutMode::VerticalUax50Rl);
        shift_line_contents_xy(&mut vert, 120.0, 35.0, false);
        assert!((vert.baseline_y_pt - 127.0).abs() < 1e-6);
        assert!((vert.tab_leaders[0].baseline_y_pt - 127.0).abs() < 1e-6);
        assert!((vert.tab_leaders[0].rect.x0 - 120.0).abs() < 1e-6);
        assert!((vert.tab_leaders[0].rect.y0 - 36.0).abs() < 1e-6);

        let mut horz = make_line(VerticalLayoutMode::Horizontal);
        shift_line_contents_xy(&mut horz, 120.0, 35.0, false);
        assert!((horz.baseline_y_pt - 42.0).abs() < 1e-6);
        assert!((horz.tab_leaders[0].baseline_y_pt - 42.0).abs() < 1e-6);
    }

    #[test]
    fn doc_grid_parses_all_types_and_char_space_units() {
        use super::{DocGridType, parse_section_spec};
        use crate::line_break::LayoutOptions;
        use crate::theme::ThemeCatalog;

        let parse_grid = |attrs: &str| {
            let doc = format!(
                r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr><w:docGrid {attrs}/></w:sectPr></w:body></w:document>"#
            );
            let pkg = build_test_pkg(
                &doc,
                &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
                &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
                None,
                None,
            );
            let body = crate::line_break::find_body_element(pkg.main_part().root.as_ref())
                .expect("body");
            let sect_pr = crate::cascade::find_wml_child(body, "sectPr").expect("sectPr");
            parse_section_spec(
                Some(sect_pr),
                false,
                false,
                &ThemeCatalog::default(),
                &LayoutOptions::default(),
            )
        };

        let sp_default = parse_grid(r#"w:type="default" w:linePitch="360""#);
        assert_eq!(sp_default.doc_grid_type, DocGridType::Default);
        assert_eq!(sp_default.grid_pitch_pt, None);
        assert_eq!(sp_default.char_grid_spec().char_pitch_pt(10.5), None);

        let sp_lines = parse_grid(r#"w:type="lines" w:linePitch="360" w:charSpace="4096""#);
        assert_eq!(sp_lines.doc_grid_type, DocGridType::Lines);
        assert_eq!(sp_lines.grid_pitch_pt, Some(18.0));
        assert_eq!(sp_lines.char_space_raw, Some(4096));
        assert_eq!(sp_lines.char_grid_spec().char_pitch_pt(10.5), None);

        let sp_lac = parse_grid(r#"w:type="linesAndChars" w:linePitch="312" w:charSpace="8192""#);
        assert_eq!(sp_lac.doc_grid_type, DocGridType::LinesAndChars);
        assert_eq!(sp_lac.grid_pitch_pt, Some(15.6));
        assert_eq!(sp_lac.char_grid_spec().char_pitch_pt(10.0), Some(12.0));

        // Negative charSpace (two's complement u32 encoding of -4096) shrinks pitch by 1pt.
        let sp_snap = parse_grid(r#"w:type="snapToChars" w:charSpace="4294963200""#);
        assert_eq!(sp_snap.doc_grid_type, DocGridType::SnapToChars);
        assert_eq!(sp_snap.grid_pitch_pt, None);
        assert_eq!(sp_snap.char_space_raw, Some(-4096));
        assert_eq!(sp_snap.char_grid_spec().char_pitch_pt(10.0), Some(9.0));
    }
}
