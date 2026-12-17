//! Section page setup and section mark operations.

use std::collections::BTreeSet;
use std::sync::Arc;

use rocx_contracts::{LineNumberRestart, LineNumberingSpec, NodeId, PartId};
use serde::{Deserialize, Serialize};

use crate::errors::StoreRejection;
use crate::namespaces::XmlNamespace;
use crate::ops::formatting::{
    border_write_as_input, build_border_elem, update_paragraph_with_ppr_children,
    validate_border_attrs,
};
use crate::ops::lifecycle::{HeaderFooterKind, HeaderFooterType};
use crate::ops::{
    AppliedOpSummary, BorderEdgeName, BorderEdgeWrite, ImpactClass, MAX_PAGE_SIZE_TWIPS,
    MAX_TWIPS_SIGNED, PageOrientation, SectionBreakType, TreeDocOp, WmlBuilder, ancestor_sdt_lock,
    clone_subtree_fresh_ids, commit_part_to_package, find_element_indexed, find_ppr,
    ppr_has_revision_markup, replace_element_in_part, subtree_has_revision_markup,
};
use crate::package::OoxmlPackage;
use crate::package_edit::settings_part_id;
use crate::tree::{
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart, PartIndex,
};
use crate::xml_util::parse_i32_bytes;

const DEFAULT_WIDTH_TWIPS: i32 = 12_240;
const DEFAULT_HEIGHT_TWIPS: i32 = 15_840;
const DEFAULT_MARGIN_TWIPS: i32 = 1_440;
const DEFAULT_HF_MARGIN_TWIPS: i32 = 720;

pub(crate) const CT_SECTPR_SEQUENCE: &[&str] = &[
    "headerReference",
    "footerReference",
    "footnotePr",
    "endnotePr",
    "type",
    "pgSz",
    "pgMar",
    "paperSrc",
    "pgBorders",
    "lnNumType",
    "pgNumType",
    "cols",
    "formProt",
    "vAlign",
    "noEndnote",
    "titlePg",
    "textDirection",
    "bidi",
    "rtlGutter",
    "docGrid",
    "printerSettings",
    "sectPrChange",
];

/// Maximum number of columns permitted in a single section (`<w:cols>`).
pub const MAX_SECTION_COLUMNS: usize = 45;

/// Page vertical alignment (`ST_VerticalJc` on `<w:vAlign>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SectionVerticalAlign {
    /// Align body text to top margin (`top`).
    #[default]
    Top,
    /// Center body text vertically (`center`).
    Center,
    /// Distribute paragraphs vertically between top and bottom margins (`both`).
    Both,
    /// Align body text to bottom margin (`bottom`).
    Bottom,
}

impl SectionVerticalAlign {
    /// Returns the OOXML `w:val` token for `<w:vAlign>`.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Center => "center",
            Self::Both => "both",
            Self::Bottom => "bottom",
        }
    }
}

/// Custom width and spacing entry for one column inside `<w:cols w:equalWidth="0">`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SectionColumnEntry {
    /// Explicit column width in twips (`1..=63_360`).
    pub width_twips: i32,
    /// Space following this column in twips (`0..=31_680`).
    pub space_twips: Option<i32>,
}

/// Section multi-column specification written to `<w:sectPr>/<w:cols>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SectionColumnsSpec {
    /// Column count (`1..=45`).
    pub count: usize,
    /// Inter-column spacing in twips (`0..=31_680`).
    pub space_twips: Option<i32>,
    /// Whether columns share equal widths (`w:equalWidth`).
    pub equal_width: bool,
    /// Whether vertical divider rules appear between columns (`w:sep`).
    pub separator: bool,
    /// Custom `<w:col>` definitions when `equal_width == false`.
    pub custom_cols: Vec<SectionColumnEntry>,
}

impl Default for SectionColumnsSpec {
    fn default() -> Self {
        Self {
            count: 1,
            space_twips: None,
            equal_width: true,
            separator: false,
            custom_cols: Vec::new(),
        }
    }
}

/// Origin frame for page borders (`<w:pgBorders/@w:offsetFrom>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PageBordersOffset {
    /// Measured inward from page edges (`page`).
    #[default]
    Page,
    /// Measured outward from text margins (`text`).
    Text,
}

impl PageBordersOffset {
    /// Returns the OOXML `w:offsetFrom` token.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Text => "text",
        }
    }
}

/// Page visibility rule for page borders (`<w:pgBorders/@w:display>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PageBordersDisplay {
    /// Show on every page in the section (`allPages`).
    #[default]
    AllPages,
    /// Show only on the first page (`firstPage`).
    FirstPage,
    /// Show on all pages except the first (`notFirstPage`).
    NotFirstPage,
}

impl PageBordersDisplay {
    /// Returns the OOXML `w:display` token.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::AllPages => "allPages",
            Self::FirstPage => "firstPage",
            Self::NotFirstPage => "notFirstPage",
        }
    }
}

/// Layer ordering for page borders (`<w:pgBorders/@w:zOrder>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PageBordersZOrder {
    /// Paint in front of text (`front`).
    #[default]
    Front,
    /// Paint behind text (`back`).
    Back,
}

impl PageBordersZOrder {
    /// Returns the OOXML `w:zOrder` token.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Front => "front",
            Self::Back => "back",
        }
    }
}

/// Page-level border specification written to `<w:sectPr>/<w:pgBorders>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PageBordersSpec {
    /// Replacement edge definitions (`Top`, `Left`, `Bottom`, `Right`). Empty removes `<w:pgBorders>`.
    pub edges: Vec<BorderEdgeWrite>,
    /// Measurement origin (`page` or `text`).
    pub offset_from: PageBordersOffset,
    /// Page visibility rule (`allPages`, `firstPage`, `notFirstPage`).
    pub display: PageBordersDisplay,
    /// Layer ordering (`front` or `back`).
    pub z_order: PageBordersZOrder,
}

/// Unified section page setup update combining size, orientation, margins, and extended properties.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct SectionPageSetupSpec {
    /// Optional page width in twips (`1..=63_360`).
    pub page_width_twips: Option<i32>,
    /// Optional page height in twips (`1..=63_360`).
    pub page_height_twips: Option<i32>,
    /// Optional page orientation.
    pub orientation: Option<PageOrientation>,
    /// Optional top margin in twips (`0..=31_680`).
    pub margin_top_twips: Option<i32>,
    /// Optional right margin in twips (`0..=31_680`).
    pub margin_right_twips: Option<i32>,
    /// Optional bottom margin in twips (`0..=31_680`).
    pub margin_bottom_twips: Option<i32>,
    /// Optional left margin in twips (`0..=31_680`).
    pub margin_left_twips: Option<i32>,
    /// Optional header distance from top page edge in twips (`0..=31_680`).
    pub header_distance_twips: Option<i32>,
    /// Optional footer distance from bottom page edge in twips (`0..=31_680`).
    pub footer_distance_twips: Option<i32>,
    /// Optional binding gutter width in twips (`0..=31_680`).
    pub gutter_twips: Option<i32>,
    /// Optional right-to-left gutter toggle (`w:rtlGutter`).
    pub rtl_gutter: Option<bool>,
    /// Optional vertical alignment (`w:vAlign`).
    pub vertical_align: Option<SectionVerticalAlign>,
    /// Optional replacement multi-column layout (`w:cols`).
    pub columns: Option<SectionColumnsSpec>,
    /// Optional replacement page borders (`w:pgBorders`).
    pub page_borders: Option<PageBordersSpec>,
    /// Optional anchor paragraph limiting update to its governing section.
    pub anchor_paragraph_id: Option<NodeId>,
    /// Optional zero-based section index targeting one specific section (including an empty trailing section).
    #[serde(default)]
    pub section_index: Option<usize>,
}

/// Summary of one header or footer slot on a section (including link inheritance).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeaderFooterSlotSummary {
    /// `true` when this section explicitly owns a `<w:headerReference>` / `<w:footerReference>` part.
    pub has_own_part: bool,
    /// `true` when `section_index > 0` and this slot inherits from a preceding section.
    pub linked_to_previous: bool,
    /// Effective relationship ID (`r:id`) from this section or inherited from a preceding section.
    pub rel_id: Option<String>,
}

/// Read-only summary of header/footer options, edge distances, and slot states for one section.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionHeaderFooterSummary {
    /// Zero-based section index queried.
    pub section_index: usize,
    /// Total number of sections in `word/document.xml`.
    pub section_count: usize,
    /// Whether `<w:titlePg/>` is enabled on this section.
    pub different_first_page: bool,
    /// Whether `<w:evenAndOddHeaders/>` is enabled in `word/settings.xml`.
    pub even_and_odd_headers: bool,
    /// Header distance from top edge in twips (`<w:pgMar/@w:header>`).
    pub header_distance_twips: i32,
    /// Footer distance from bottom edge in twips (`<w:pgMar/@w:footer>`).
    pub footer_distance_twips: i32,
    /// Default header slot (`w:type="default"`).
    pub header_default: HeaderFooterSlotSummary,
    /// First-page header slot (`w:type="first"`).
    pub header_first: HeaderFooterSlotSummary,
    /// Even-page header slot (`w:type="even"`).
    pub header_even: HeaderFooterSlotSummary,
    /// Default footer slot (`w:type="default"`).
    pub footer_default: HeaderFooterSlotSummary,
    /// First-page footer slot (`w:type="first"`).
    pub footer_first: HeaderFooterSlotSummary,
    /// Even-page footer slot (`w:type="even"`).
    pub footer_even: HeaderFooterSlotSummary,
}

impl SectionHeaderFooterSummary {
    /// Returns the slot summary matching `(kind, hf_type)`.
    #[must_use]
    pub const fn slot(
        &self,
        kind: HeaderFooterKind,
        hf_type: HeaderFooterType,
    ) -> &HeaderFooterSlotSummary {
        match (kind, hf_type) {
            (HeaderFooterKind::Header, HeaderFooterType::Default) => &self.header_default,
            (HeaderFooterKind::Header, HeaderFooterType::First) => &self.header_first,
            (HeaderFooterKind::Header, HeaderFooterType::Even) => &self.header_even,
            (HeaderFooterKind::Footer, HeaderFooterType::Default) => &self.footer_default,
            (HeaderFooterKind::Footer, HeaderFooterType::First) => &self.footer_first,
            (HeaderFooterKind::Footer, HeaderFooterType::Even) => &self.footer_even,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct SectionMetrics {
    width: i32,
    height: i32,
    top: i32,
    right: i32,
    bottom: i32,
    left: i32,
    gutter: i32,
}

#[derive(Debug, Clone, Default)]
struct SectionWriteSpec {
    page_width: Option<i32>,
    page_height: Option<i32>,
    orientation: Option<PageOrientation>,
    margin_top: Option<i32>,
    margin_right: Option<i32>,
    margin_bottom: Option<i32>,
    margin_left: Option<i32>,
    header_distance: Option<i32>,
    footer_distance: Option<i32>,
    gutter: Option<i32>,
    rtl_gutter: Option<bool>,
    vertical_align: Option<SectionVerticalAlign>,
    columns: Option<SectionColumnsSpec>,
    page_borders: Option<PageBordersSpec>,
}

pub(crate) fn sect_child<'a>(sect: &'a OoxmlElement, local: &str) -> Option<&'a Arc<OoxmlElement>> {
    sect.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
}

fn clamped_twips(raw: Option<&str>, fallback: i32, max: i32) -> i32 {
    let Some(s) = raw else {
        return fallback;
    };
    let Some(v) = parse_i32_bytes(s.as_bytes()) else {
        return fallback;
    };
    if v <= 0 || v > max { fallback } else { v }
}

fn clamped_margin(raw: Option<&str>, fallback: i32) -> i32 {
    let Some(s) = raw else {
        return fallback;
    };
    let Some(v) = parse_i32_bytes(s.as_bytes()) else {
        return fallback;
    };
    if v.abs() > MAX_TWIPS_SIGNED {
        fallback
    } else {
        v
    }
}

fn metrics_of_section(sect: Option<&Arc<OoxmlElement>>) -> SectionMetrics {
    let pg_sz = sect.and_then(|s| sect_child(s, "pgSz"));
    let pg_mar = sect.and_then(|s| sect_child(s, "pgMar"));
    SectionMetrics {
        width: clamped_twips(
            pg_sz.and_then(|e| e.wml_attr("w")),
            DEFAULT_WIDTH_TWIPS,
            MAX_PAGE_SIZE_TWIPS,
        ),
        height: clamped_twips(
            pg_sz.and_then(|e| e.wml_attr("h")),
            DEFAULT_HEIGHT_TWIPS,
            MAX_PAGE_SIZE_TWIPS,
        ),
        top: clamped_margin(pg_mar.and_then(|e| e.wml_attr("top")), DEFAULT_MARGIN_TWIPS),
        right: clamped_margin(
            pg_mar.and_then(|e| e.wml_attr("right")),
            DEFAULT_MARGIN_TWIPS,
        ),
        bottom: clamped_margin(
            pg_mar.and_then(|e| e.wml_attr("bottom")),
            DEFAULT_MARGIN_TWIPS,
        ),
        left: clamped_margin(
            pg_mar.and_then(|e| e.wml_attr("left")),
            DEFAULT_MARGIN_TWIPS,
        ),
        gutter: clamped_margin(pg_mar.and_then(|e| e.wml_attr("gutter")), 0),
    }
}

fn planned_dimensions(metrics: SectionMetrics, spec: &SectionWriteSpec) -> (i32, i32) {
    let mut width = spec.page_width.unwrap_or(metrics.width);
    let mut height = spec.page_height.unwrap_or(metrics.height);
    if let Some(orient) = spec.orientation
        && spec.page_width.is_none()
        && spec.page_height.is_none()
    {
        let long = metrics.width.max(metrics.height);
        let short = metrics.width.min(metrics.height);
        match orient {
            PageOrientation::Landscape => {
                width = long;
                height = short;
            }
            PageOrientation::Portrait => {
                width = short;
                height = long;
            }
        }
    }
    (width, height)
}

fn validate_columns_spec(cols: &SectionColumnsSpec) -> Result<(), StoreRejection> {
    if !(1..=MAX_SECTION_COLUMNS).contains(&cols.count) {
        return Err(StoreRejection::InvalidArgs(format!(
            "columns count {} must be in 1..={MAX_SECTION_COLUMNS}",
            cols.count
        )));
    }
    if let Some(sp) = cols.space_twips
        && !(0..=MAX_TWIPS_SIGNED).contains(&sp)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "columns space_twips {sp} must be in 0..={MAX_TWIPS_SIGNED}"
        )));
    }
    if cols.equal_width && !cols.custom_cols.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "equal-width columns cannot carry custom column entries".to_owned(),
        ));
    }
    if !cols.equal_width {
        if cols.custom_cols.len() != cols.count {
            return Err(StoreRejection::InvalidArgs(format!(
                "custom_cols length {} must match count {}",
                cols.custom_cols.len(),
                cols.count
            )));
        }
        for entry in &cols.custom_cols {
            if !(1..=MAX_PAGE_SIZE_TWIPS).contains(&entry.width_twips) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "column width_twips {} must be in 1..={MAX_PAGE_SIZE_TWIPS}",
                    entry.width_twips
                )));
            }
            if let Some(sp) = entry.space_twips
                && !(0..=MAX_TWIPS_SIGNED).contains(&sp)
            {
                return Err(StoreRejection::InvalidArgs(format!(
                    "column space_twips {sp} must be in 0..={MAX_TWIPS_SIGNED}"
                )));
            }
        }
    }
    Ok(())
}

fn is_page_border_edge(edge: BorderEdgeName) -> bool {
    matches!(
        edge,
        BorderEdgeName::Top | BorderEdgeName::Left | BorderEdgeName::Bottom | BorderEdgeName::Right
    )
}

fn validate_page_borders_spec(pb: &PageBordersSpec) -> Result<(), StoreRejection> {
    let mut seen = BTreeSet::new();
    for edge in &pb.edges {
        if !is_page_border_edge(edge.edge) {
            return Err(StoreRejection::InvalidArgs(format!(
                "page border cannot use edge {:?}",
                edge.edge
            )));
        }
        if !seen.insert(edge.edge.as_wml_local()) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate page border edge {:?}",
                edge.edge
            )));
        }
        validate_border_attrs(&border_write_as_input(edge))?;
        if let Some(color) = edge.color.as_deref() {
            let clean = color.strip_prefix('#').unwrap_or(color);
            let valid = clean == "auto"
                || (clean.len() == 6 && clean.bytes().all(|b| b.is_ascii_hexdigit()));
            if !valid {
                return Err(StoreRejection::InvalidArgs(format!(
                    "invalid page border color `{color}`"
                )));
            }
        }
    }
    Ok(())
}

fn validate_section_spec(spec: &SectionWriteSpec) -> Result<(), StoreRejection> {
    for (name, val) in [
        ("page_width_twips", spec.page_width),
        ("page_height_twips", spec.page_height),
    ] {
        if let Some(v) = val
            && !(1..=MAX_PAGE_SIZE_TWIPS).contains(&v)
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "{name} {v} must be in 1..={MAX_PAGE_SIZE_TWIPS}"
            )));
        }
    }
    for (name, val) in [
        ("margin_top_twips", spec.margin_top),
        ("margin_right_twips", spec.margin_right),
        ("margin_bottom_twips", spec.margin_bottom),
        ("margin_left_twips", spec.margin_left),
        ("header_distance_twips", spec.header_distance),
        ("footer_distance_twips", spec.footer_distance),
        ("gutter_twips", spec.gutter),
    ] {
        if let Some(v) = val
            && !(0..=MAX_TWIPS_SIGNED).contains(&v)
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "{name} {v} must be in 0..={MAX_TWIPS_SIGNED}"
            )));
        }
    }
    if let Some(cols) = &spec.columns {
        validate_columns_spec(cols)?;
    }
    if let Some(pb) = &spec.page_borders {
        validate_page_borders_spec(pb)?;
    }
    Ok(())
}

fn validate_content_box(
    metrics: SectionMetrics,
    spec: &SectionWriteSpec,
) -> Result<(), StoreRejection> {
    let (w, h) = planned_dimensions(metrics, spec);
    let top = spec.margin_top.unwrap_or(metrics.top);
    let right = spec.margin_right.unwrap_or(metrics.right);
    let bottom = spec.margin_bottom.unwrap_or(metrics.bottom);
    let left = spec.margin_left.unwrap_or(metrics.left);
    let gutter = spec.gutter.unwrap_or(metrics.gutter);

    if w - left - gutter - right <= 0 {
        return Err(StoreRejection::InvalidArgs(
            "margins exceed available page width".to_owned(),
        ));
    }
    if h - top.abs() - bottom.abs() <= 0 {
        return Err(StoreRejection::InvalidArgs(
            "margins exceed available page height".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn upsert_wml_attr(
    attrs: &[OoxmlAttribute],
    local: &str,
    val: String,
    builder: &WmlBuilder,
) -> Vec<OoxmlAttribute> {
    let mut out = Vec::with_capacity(attrs.len() + 1);
    let mut replaced = false;
    for a in attrs {
        if a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == local {
            out.push(builder.attr(local, val.clone()));
            replaced = true;
        } else {
            out.push(a.clone());
        }
    }
    if !replaced {
        out.push(builder.attr(local, val));
    }
    out
}

pub(crate) fn remove_wml_attr(attrs: &[OoxmlAttribute], local: &str) -> Vec<OoxmlAttribute> {
    attrs
        .iter()
        .filter(|a| !(a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == local))
        .cloned()
        .collect()
}

fn remove_sect_child(sect_children: &mut Vec<OoxmlNode>, local: &str) {
    sect_children.retain(|c| c.as_element().is_none_or(|e| !e.is_wml(local)));
}

fn sect_schema_insert_index(children: &[OoxmlNode], target_local: &str) -> usize {
    let target_rank = CT_SECTPR_SEQUENCE
        .iter()
        .position(|&name| name == target_local)
        .unwrap_or(CT_SECTPR_SEQUENCE.len());
    for (idx, child) in children.iter().enumerate() {
        if let Some(ce) = child.as_element()
            && ce.namespace == XmlNamespace::Wml
            && let Some(rank) = CT_SECTPR_SEQUENCE
                .iter()
                .position(|&name| name == ce.local_name.as_ref())
            && rank > target_rank
        {
            return idx;
        }
    }
    children.len()
}

pub(crate) fn upsert_sect_child(
    sect_children: &mut Vec<OoxmlNode>,
    local: &str,
    new_elem: Arc<OoxmlElement>,
) {
    if let Some(pos) = sect_children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| e.is_wml(local)))
    {
        sect_children[pos] = OoxmlNode::Element(new_elem);
    } else {
        let pos = sect_schema_insert_index(sect_children, local);
        sect_children.insert(pos, OoxmlNode::Element(new_elem));
    }
}

fn build_updated_pg_sz(
    existing: Option<&Arc<OoxmlElement>>,
    width: i32,
    height: i32,
    orient: Option<PageOrientation>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = existing.map_or_else(Vec::new, |e| e.attributes.to_vec());
    attrs = upsert_wml_attr(&attrs, "w", width.to_string(), builder);
    attrs = upsert_wml_attr(&attrs, "h", height.to_string(), builder);
    if let Some(o) = orient {
        match o {
            PageOrientation::Landscape => {
                attrs = upsert_wml_attr(&attrs, "orient", "landscape".to_owned(), builder);
            }
            PageOrientation::Portrait => {
                attrs = remove_wml_attr(&attrs, "orient");
            }
        }
    }
    match existing {
        Some(prev) => builder.with_updated_attrs(prev, attrs, None),
        None => builder.generic_wml(alloc.alloc(), "pgSz", attrs, Vec::new()),
    }
}

fn build_updated_pg_mar(
    existing: Option<&Arc<OoxmlElement>>,
    metrics: SectionMetrics,
    spec: &SectionWriteSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = existing.map_or_else(
        || {
            vec![
                builder.attr("top", metrics.top.to_string()),
                builder.attr("right", metrics.right.to_string()),
                builder.attr("bottom", metrics.bottom.to_string()),
                builder.attr("left", metrics.left.to_string()),
                builder.attr("header", DEFAULT_HF_MARGIN_TWIPS.to_string()),
                builder.attr("footer", DEFAULT_HF_MARGIN_TWIPS.to_string()),
                builder.attr("gutter", metrics.gutter.to_string()),
            ]
        },
        |e| e.attributes.to_vec(),
    );
    for (name, val) in [
        ("top", spec.margin_top),
        ("right", spec.margin_right),
        ("bottom", spec.margin_bottom),
        ("left", spec.margin_left),
        ("header", spec.header_distance),
        ("footer", spec.footer_distance),
        ("gutter", spec.gutter),
    ] {
        if let Some(v) = val {
            attrs = upsert_wml_attr(&attrs, name, v.to_string(), builder);
        }
    }
    match existing {
        Some(prev) => builder.with_updated_attrs(prev, attrs, None),
        None => builder.generic_wml(alloc.alloc(), "pgMar", attrs, Vec::new()),
    }
}

fn build_cols_element(
    spec: &SectionColumnsSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = vec![builder.attr("num", spec.count.to_string())];
    if let Some(sp) = spec.space_twips {
        attrs.push(builder.attr("space", sp.to_string()));
    }
    if !spec.equal_width {
        attrs.push(builder.attr("equalWidth", "0"));
    }
    if spec.separator {
        attrs.push(builder.attr("sep", "1"));
    }
    let children = if spec.equal_width {
        Vec::new()
    } else {
        spec.custom_cols
            .iter()
            .map(|entry| {
                let mut col_attrs = vec![builder.attr("w", entry.width_twips.to_string())];
                if let Some(sp) = entry.space_twips {
                    col_attrs.push(builder.attr("space", sp.to_string()));
                }
                OoxmlNode::Element(builder.generic_wml(alloc.alloc(), "col", col_attrs, Vec::new()))
            })
            .collect()
    };
    builder.generic_wml(alloc.alloc(), "cols", attrs, children)
}

fn build_page_borders_element(
    spec: &PageBordersSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let active_edges: Vec<&BorderEdgeWrite> = [
        BorderEdgeName::Top,
        BorderEdgeName::Left,
        BorderEdgeName::Bottom,
        BorderEdgeName::Right,
    ]
    .into_iter()
    .filter_map(|edge_name| {
        spec.edges
            .iter()
            .find(|e| e.edge == edge_name && e.val != "none" && e.val != "nil")
    })
    .collect();
    if active_edges.is_empty() {
        return None;
    }
    let attrs = vec![
        builder.attr("zOrder", spec.z_order.as_wml_str()),
        builder.attr("display", spec.display.as_wml_str()),
        builder.attr("offsetFrom", spec.offset_from.as_wml_str()),
    ];
    let children = active_edges
        .into_iter()
        .map(|edge| {
            let mut input = border_write_as_input(edge);
            let normalized_color = edge.color.as_deref().map(|c| {
                let s = c.strip_prefix('#').unwrap_or(c);
                if s == "auto" {
                    "auto".to_owned()
                } else {
                    s.to_ascii_uppercase()
                }
            });
            input.color = normalized_color.as_deref();
            OoxmlNode::Element(build_border_elem(&input, builder, alloc))
        })
        .collect();
    Some(builder.generic_wml(alloc.alloc(), "pgBorders", attrs, children))
}

fn update_sect_pr(
    existing: Option<&Arc<OoxmlElement>>,
    spec: &SectionWriteSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let metrics = metrics_of_section(existing);
    let (w, h) = planned_dimensions(metrics, spec);
    let mut children = existing.map_or_else(Vec::new, |s| s.children.to_vec());

    let pg_sz_touched =
        spec.page_width.is_some() || spec.page_height.is_some() || spec.orientation.is_some();
    if pg_sz_touched || existing.is_none() {
        let cur_sz = existing.and_then(|s| sect_child(s, "pgSz"));
        let next_sz = build_updated_pg_sz(cur_sz, w, h, spec.orientation, builder, alloc);
        upsert_sect_child(&mut children, "pgSz", next_sz);
    }

    let pg_mar_touched = spec.margin_top.is_some()
        || spec.margin_right.is_some()
        || spec.margin_bottom.is_some()
        || spec.margin_left.is_some()
        || spec.header_distance.is_some()
        || spec.footer_distance.is_some()
        || spec.gutter.is_some();
    if pg_mar_touched || existing.is_none() {
        let cur_mar = existing.and_then(|s| sect_child(s, "pgMar"));
        let next_mar = build_updated_pg_mar(cur_mar, metrics, spec, builder, alloc);
        upsert_sect_child(&mut children, "pgMar", next_mar);
    }

    if let Some(pb) = &spec.page_borders {
        match build_page_borders_element(pb, builder, alloc) {
            Some(elem) => upsert_sect_child(&mut children, "pgBorders", elem),
            None => remove_sect_child(&mut children, "pgBorders"),
        }
    }
    if let Some(cols) = &spec.columns {
        let cols_elem = build_cols_element(cols, builder, alloc);
        upsert_sect_child(&mut children, "cols", cols_elem);
    }
    if let Some(va) = spec.vertical_align {
        let va_elem = builder.generic_wml(
            alloc.alloc(),
            "vAlign",
            vec![builder.attr("val", va.as_wml_str())],
            Vec::new(),
        );
        upsert_sect_child(&mut children, "vAlign", va_elem);
    }
    if let Some(rtl) = spec.rtl_gutter {
        if rtl {
            let rtl_elem = builder.generic_wml(alloc.alloc(), "rtlGutter", Vec::new(), Vec::new());
            upsert_sect_child(&mut children, "rtlGutter", rtl_elem);
        } else {
            remove_sect_child(&mut children, "rtlGutter");
        }
    }

    match existing {
        Some(prev) => prev.with_children(children),
        None => builder.generic_wml(alloc.alloc(), "sectPr", Vec::new(), children),
    }
}

pub(crate) fn find_body(part: &OoxmlPart) -> Result<&Arc<OoxmlElement>, StoreRejection> {
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body)
        .ok_or_else(|| StoreRejection::InvalidOperation("part does not contain w:body".to_owned()))
}

fn is_inside_table(part: &OoxmlPart, index: &PartIndex, node_id: NodeId) -> bool {
    let mut cur = index.parent_of(node_id);
    let mut steps = 0usize;
    while let Some(pid) = cur {
        steps += 1;
        if steps > 1024 {
            break;
        }
        if let Some(elem) = find_element_indexed(part, index, pid)
            && elem.kind == NodeKind::Table
        {
            return true;
        }
        cur = index.parent_of(pid);
    }
    false
}

#[derive(Debug, Clone, Copy)]
enum SectionTarget {
    ParagraphMark(NodeId),
    BodyTrailing,
}

pub(crate) fn collect_mid_body_section_owners(
    part: &OoxmlPart,
) -> Vec<(NodeId, Arc<OoxmlElement>)> {
    let mut out = Vec::new();
    fn walk(elem: &OoxmlElement, in_table: bool, out: &mut Vec<(NodeId, Arc<OoxmlElement>)>) {
        if elem.kind == NodeKind::Table
            || elem.kind == NodeKind::Drawing
            || elem.is_wml("txbxContent")
        {
            return;
        }
        if elem.kind == NodeKind::Paragraph {
            if !in_table
                && let Some((_, ppr)) = find_ppr(elem)
                && let Some(sect) = sect_child(ppr, "sectPr")
            {
                out.push((elem.id, Arc::clone(sect)));
            }
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                walk(ce, in_table, out);
            }
        }
    }
    walk(&part.root, false, &mut out);
    out
}

fn find_governing_section_owner(
    part: &OoxmlPart,
    anchor_id: NodeId,
) -> Option<(NodeId, Arc<OoxmlElement>)> {
    let mut seen = false;
    let mut found = None;
    fn walk(
        elem: &OoxmlElement,
        anchor_id: NodeId,
        in_table: bool,
        seen: &mut bool,
        found: &mut Option<(NodeId, Arc<OoxmlElement>)>,
    ) {
        if found.is_some() || elem.kind == NodeKind::Drawing || elem.is_wml("txbxContent") {
            return;
        }
        if elem.id == anchor_id {
            *seen = true;
        }
        let next_in_table = in_table || elem.kind == NodeKind::Table;
        if elem.kind == NodeKind::Paragraph {
            if !*seen {
                for child in &elem.children {
                    if let Some(ce) = child.as_element() {
                        walk(ce, anchor_id, next_in_table, seen, found);
                    }
                }
            }
            if *seen
                && !in_table
                && let Some((_, ppr)) = find_ppr(elem)
                && let Some(sect) = sect_child(ppr, "sectPr")
            {
                *found = Some((elem.id, Arc::clone(sect)));
            }
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                walk(ce, anchor_id, next_in_table, seen, found);
            }
        }
    }
    walk(&part.root, anchor_id, false, &mut seen, &mut found);
    found
}

fn resolve_section_anchor_id(
    part: &OoxmlPart,
    index: &PartIndex,
    body_id: NodeId,
    node_id: NodeId,
) -> NodeId {
    let mut cur = Some(node_id);
    let mut steps = 0usize;
    let mut anchor_para = None;
    while let Some(id) = cur {
        steps += 1;
        if steps > 1024 || id == body_id {
            break;
        }
        if let Some(elem) = crate::ops::find_element_indexed(part, index, id) {
            if elem.kind == NodeKind::Drawing || elem.is_wml("txbxContent") {
                anchor_para = None;
            } else if elem.kind == NodeKind::Paragraph {
                anchor_para = Some(id);
            }
        }
        cur = index.parent_of(id);
    }
    anchor_para.unwrap_or(node_id)
}

/// Resolves the governing `<w:sectPr>` for `node_id` inside the main body story.
#[must_use]
pub(crate) fn governing_section_for_paragraph(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> Option<Arc<OoxmlElement>> {
    let body = find_body(part).ok()?;
    let anchor_id = resolve_section_anchor_id(part, index, body.id, node_id);
    let loc = index.location(anchor_id)?;
    if loc.story_root != body.id {
        return None;
    }
    if let Some((_, sect)) = find_governing_section_owner(part, anchor_id) {
        Some(sect)
    } else {
        body_sect_pr(body).cloned()
    }
}

pub(crate) fn body_sect_pr(body: &OoxmlElement) -> Option<&Arc<OoxmlElement>> {
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sectPr"))
}

pub(crate) fn governing_content_width_twips(
    part: &OoxmlPart,
    index: &PartIndex,
    node_id: NodeId,
) -> i32 {
    let sect = governing_section_for_paragraph(part, index, node_id);
    let m = metrics_of_section(sect.as_ref());
    (m.width - m.left - m.right - m.gutter).max(720)
}

type SectionTargetEntry = (SectionTarget, Option<Arc<OoxmlElement>>);

#[derive(Debug, Clone, Copy)]
enum SectionScopeSelector {
    All,
    Anchor(NodeId),
    Index(usize),
}

fn resolve_section_targets(
    part: &OoxmlPart,
    index: &PartIndex,
    body: &OoxmlElement,
    selector: SectionScopeSelector,
) -> Result<Vec<SectionTargetEntry>, StoreRejection> {
    match selector {
        SectionScopeSelector::Index(sec_idx) => {
            let mids = collect_mid_body_section_owners(part);
            if let Some((pid, sect)) = mids.get(sec_idx) {
                Ok(vec![(
                    SectionTarget::ParagraphMark(*pid),
                    Some(Arc::clone(sect)),
                )])
            } else if sec_idx == mids.len() {
                Ok(vec![(
                    SectionTarget::BodyTrailing,
                    body_sect_pr(body).cloned(),
                )])
            } else {
                Err(StoreRejection::OutOfBounds)
            }
        }
        SectionScopeSelector::Anchor(anchor_id) => {
            let anchor =
                find_element_indexed(part, index, anchor_id).ok_or(StoreRejection::NodeNotFound)?;
            if anchor.kind != NodeKind::Paragraph {
                return Err(StoreRejection::InvalidOperation(
                    "anchor_paragraph_id is not a paragraph".to_owned(),
                ));
            }
            let loc = index
                .location(anchor_id)
                .ok_or(StoreRejection::NodeNotFound)?;
            if loc.story_root != body.id {
                return Err(StoreRejection::InvalidOperation(
                    "anchor_paragraph_id must belong to the main body story".to_owned(),
                ));
            }
            if let Some((owner_id, sect)) = find_governing_section_owner(part, anchor_id) {
                Ok(vec![(SectionTarget::ParagraphMark(owner_id), Some(sect))])
            } else {
                Ok(vec![(
                    SectionTarget::BodyTrailing,
                    body_sect_pr(body).cloned(),
                )])
            }
        }
        SectionScopeSelector::All => {
            let mut list: Vec<SectionTargetEntry> = collect_mid_body_section_owners(part)
                .into_iter()
                .map(|(pid, s)| (SectionTarget::ParagraphMark(pid), Some(s)))
                .collect();
            list.push((SectionTarget::BodyTrailing, body_sect_pr(body).cloned()));
            Ok(list)
        }
    }
}

fn validate_section_targets_writable(
    part: &OoxmlPart,
    index: &PartIndex,
    targets: &[SectionTargetEntry],
) -> Result<(), StoreRejection> {
    for (target, existing) in targets {
        if let SectionTarget::ParagraphMark(pid) = target
            && ancestor_sdt_lock(part, index, *pid).content_locked
        {
            return Err(StoreRejection::ContentControlLocked);
        }
        if existing.as_deref().is_some_and(subtree_has_revision_markup) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
    }
    Ok(())
}

fn write_section_targets<F>(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    part: OoxmlPart,
    targets: Vec<SectionTargetEntry>,
    alloc: &mut NodeIdAllocator,
    mut build_next_sect: F,
) -> Result<AppliedOpSummary, StoreRejection>
where
    F: FnMut(
        Option<&Arc<OoxmlElement>>,
        &WmlBuilder,
        &mut NodeIdAllocator,
    ) -> Option<Arc<OoxmlElement>>,
{
    let builder = WmlBuilder::for_part(&part);
    let mut updated_part = part;
    let mut working_index = index.clone();
    let mut dirty = Vec::new();

    for (target, existing) in targets {
        let Some(next_sect) = build_next_sect(existing.as_ref(), &builder, alloc) else {
            continue;
        };
        match target {
            SectionTarget::ParagraphMark(pid) => {
                let para = find_element_indexed(&updated_part, &working_index, pid)
                    .ok_or(StoreRejection::NodeNotFound)?
                    .clone();
                let mut next_ppr_children: Vec<OoxmlNode> = find_ppr(&para)
                    .map_or(&[][..], |(_, p)| &p.children)
                    .iter()
                    .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                    .cloned()
                    .collect();
                next_ppr_children.push(OoxmlNode::Element(next_sect));
                let updated_para =
                    update_paragraph_with_ppr_children(&para, next_ppr_children, &builder, alloc);
                updated_part =
                    replace_element_in_part(&updated_part, &working_index, pid, updated_para)?;
                dirty.push(pid);
            }
            SectionTarget::BodyTrailing => {
                let cur_body = find_body(&updated_part)?.clone();
                let mut next_body_children: Vec<OoxmlNode> = cur_body
                    .children
                    .iter()
                    .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                    .cloned()
                    .collect();
                let sect_id = next_sect.id;
                next_body_children.push(OoxmlNode::Element(next_sect));
                let updated_body = cur_body.with_children(next_body_children);
                updated_part = replace_element_in_part(
                    &updated_part,
                    &working_index,
                    cur_body.id,
                    updated_body,
                )?;
                dirty.push(sect_id);
            }
        }
        working_index = PartIndex::build(&updated_part);
    }

    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_set_section_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    spec: &SectionWriteSpec,
    selector: SectionScopeSelector,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_section_spec(spec)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let body = find_body(&part)?;

    let targets = resolve_section_targets(&part, index, body, selector)?;
    validate_section_targets_writable(&part, index, &targets)?;
    for (_, existing) in &targets {
        validate_content_box(metrics_of_section(existing.as_ref()), spec)?;
    }

    write_section_targets(
        pkg,
        index,
        target_part,
        part,
        targets,
        alloc,
        |existing, builder, alloc| Some(update_sect_pr(existing, spec, builder, alloc)),
    )
}

fn build_ln_num_type_elem(
    spec: &LineNumberingSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = vec![
        builder.attr("countBy", spec.count_by.to_string()),
        builder.attr("start", spec.start.to_string()),
    ];
    if let Some(dist) = spec.distance_twips {
        attrs.push(builder.attr("distance", dist.to_string()));
    }
    attrs.push(builder.attr("restart", spec.restart.as_wml_str()));
    builder.generic_wml(alloc.alloc(), "lnNumType", attrs, Vec::new())
}

fn apply_set_section_line_numbering(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    anchor_paragraph_id: Option<NodeId>,
    spec: Option<&LineNumberingSpec>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(ln) = spec {
        ln.validate()
            .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let body = find_body(&part)?;
    let selector =
        anchor_paragraph_id.map_or(SectionScopeSelector::All, SectionScopeSelector::Anchor);
    let targets = resolve_section_targets(&part, index, body, selector)?;
    validate_section_targets_writable(&part, index, &targets)?;

    write_section_targets(
        pkg,
        index,
        target_part,
        part,
        targets,
        alloc,
        |existing, builder, alloc| {
            let Some(ln) = spec else {
                let prev = existing?;
                sect_child(prev, "lnNumType")?;
                let mut children = prev.children.to_vec();
                remove_sect_child(&mut children, "lnNumType");
                return Some(prev.with_children(children));
            };
            let base = match existing {
                Some(prev) => Arc::clone(prev),
                None => update_sect_pr(None, &SectionWriteSpec::default(), builder, alloc),
            };
            let mut children = base.children.to_vec();
            let ln_elem = build_ln_num_type_elem(ln, builder, alloc);
            upsert_sect_child(&mut children, "lnNumType", ln_elem);
            Some(base.with_children(children))
        },
    )
}

fn apply_set_section_page_number_start(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    start: Option<u32>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(n) = start
        && !(1..=10_000).contains(&n)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "first page number {n} must be within 1..=10000"
        )));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let body = find_body(&part)?;
    let targets = resolve_section_targets(&part, index, body, SectionScopeSelector::Index(0))?;
    validate_section_targets_writable(&part, index, &targets)?;

    write_section_targets(
        pkg,
        index,
        target_part,
        part,
        targets,
        alloc,
        |existing, builder, alloc| match start {
            Some(n) => {
                let base = match existing {
                    Some(prev) => Arc::clone(prev),
                    None => update_sect_pr(None, &SectionWriteSpec::default(), builder, alloc),
                };
                let mut children = base.children.to_vec();
                let prev_pg = sect_child(&base, "pgNumType");
                let attrs = upsert_wml_attr(
                    prev_pg.map_or(&[][..], |e| &e.attributes),
                    "start",
                    n.to_string(),
                    builder,
                );
                let pg_elem = if let Some(e) = prev_pg {
                    builder.elem(
                        alloc.alloc(),
                        e.kind,
                        &e.local_name,
                        attrs,
                        e.children.to_vec(),
                    )
                } else {
                    builder.elem(
                        alloc.alloc(),
                        NodeKind::Generic,
                        "pgNumType",
                        attrs,
                        Vec::new(),
                    )
                };
                upsert_sect_child(&mut children, "pgNumType", pg_elem);
                Some(base.with_children(children))
            }
            None => {
                let prev = existing?;
                let pg = sect_child(prev, "pgNumType")?;
                let attrs = remove_wml_attr(&pg.attributes, "start");
                let mut children = prev.children.to_vec();
                if attrs.is_empty() && pg.children.is_empty() {
                    remove_sect_child(&mut children, "pgNumType");
                } else {
                    let pg_elem = builder.elem(
                        alloc.alloc(),
                        pg.kind,
                        &pg.local_name,
                        attrs,
                        pg.children.to_vec(),
                    );
                    upsert_sect_child(&mut children, "pgNumType", pg_elem);
                }
                Some(prev.with_children(children))
            }
        },
    )
}

fn clone_sect_without_change(
    sect: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let Some(src) = sect else {
        return update_sect_pr(None, &SectionWriteSpec::default(), builder, alloc);
    };
    let children: Vec<OoxmlNode> = src
        .children
        .iter()
        .filter_map(|c| {
            let ce = c.as_element()?;
            if ce.is_wml("sectPrChange") {
                None
            } else {
                Some(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)))
            }
        })
        .collect();
    builder.elem(
        alloc.alloc(),
        src.kind,
        &src.local_name,
        src.attributes.to_vec(),
        children,
    )
}

fn with_break_type(
    sect: Option<&Arc<OoxmlElement>>,
    break_type: SectionBreakType,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let base = match sect {
        Some(existing) => Arc::clone(existing),
        None => update_sect_pr(None, &SectionWriteSpec::default(), builder, alloc),
    };
    let mut children: Vec<OoxmlNode> = base
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("type")))
        .cloned()
        .collect();
    if let Some(val) = break_type.as_wml_str() {
        let type_elem = builder.generic_wml(
            alloc.alloc(),
            "type",
            vec![builder.attr("val", val)],
            Vec::new(),
        );
        upsert_sect_child(&mut children, "type", type_elem);
    }
    base.with_children(children)
}

fn apply_set_section_mark(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    break_type: Option<SectionBreakType>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = find_element_indexed(&part, index, paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if para.kind != NodeKind::Paragraph {
        return Err(StoreRejection::InvalidOperation(
            "SetSectionMark targets must be a paragraph".to_owned(),
        ));
    }
    if is_inside_table(&part, index, paragraph_id) {
        return Err(StoreRejection::InvalidOperation(
            "cannot place section mark inside a table".to_owned(),
        ));
    }
    if ppr_has_revision_markup(&para) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if ancestor_sdt_lock(&part, index, paragraph_id).content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    if find_ppr(&para).is_some_and(|(_, ppr)| sect_child(ppr, "sectPr").is_some()) {
        return Err(StoreRejection::InvalidOperation(
            "paragraph already carries a section mark".to_owned(),
        ));
    }

    let body = find_body(&part)?;
    let loc = index
        .location(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if loc.story_root != body.id {
        return Err(StoreRejection::InvalidOperation(
            "section marks are only valid in the main body story".to_owned(),
        ));
    }
    let builder = WmlBuilder::for_part(&part);

    let (following_owner, governing_sect) = match find_governing_section_owner(&part, paragraph_id)
    {
        Some((owner_id, sect)) => (Some(owner_id), Some(sect)),
        None => (None, body_sect_pr(body).cloned()),
    };

    if governing_sect
        .as_deref()
        .is_some_and(subtree_has_revision_markup)
    {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let minted_sect = clone_sect_without_change(governing_sect.as_ref(), &builder, alloc);
    let minted_sect_id = minted_sect.id;
    let mut next_ppr_children = find_ppr(&para).map_or_else(Vec::new, |(_, p)| p.children.to_vec());
    next_ppr_children.push(OoxmlNode::Element(minted_sect));
    let updated_para =
        update_paragraph_with_ppr_children(&para, next_ppr_children, &builder, alloc);

    let mut updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    let mut working_index = PartIndex::build(&updated_part);

    if let Some(bt) = break_type {
        match following_owner {
            Some(owner_id) => {
                let owner_para = find_element_indexed(&updated_part, &working_index, owner_id)
                    .ok_or(StoreRejection::NodeNotFound)?
                    .clone();
                let next_sect = with_break_type(governing_sect.as_ref(), bt, &builder, alloc);
                let mut owner_ppr: Vec<OoxmlNode> = find_ppr(&owner_para)
                    .map_or(&[][..], |(_, p)| &p.children)
                    .iter()
                    .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                    .cloned()
                    .collect();
                owner_ppr.push(OoxmlNode::Element(next_sect));
                let updated_owner =
                    update_paragraph_with_ppr_children(&owner_para, owner_ppr, &builder, alloc);
                updated_part = replace_element_in_part(
                    &updated_part,
                    &working_index,
                    owner_id,
                    updated_owner,
                )?;
            }
            None => {
                let cur_body = find_body(&updated_part)?.clone();
                let next_sect = with_break_type(governing_sect.as_ref(), bt, &builder, alloc);
                let mut next_body_children: Vec<OoxmlNode> = cur_body
                    .children
                    .iter()
                    .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                    .cloned()
                    .collect();
                next_body_children.push(OoxmlNode::Element(next_sect));
                let updated_body = cur_body.with_children(next_body_children);
                updated_part = replace_element_in_part(
                    &updated_part,
                    &working_index,
                    cur_body.id,
                    updated_body,
                )?;
            }
        }
        working_index = PartIndex::build(&updated_part);
    }

    *index = working_index;
    Arc::make_mut(&mut pkg.parts).insert(updated_part.part_id.clone(), updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![minted_sect_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn apply_section_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::SetSectionProperties {
            page_width_twips,
            page_height_twips,
            orientation,
            margin_top_twips,
            margin_right_twips,
            margin_bottom_twips,
            margin_left_twips,
            anchor_paragraph_id,
        } => {
            let spec = SectionWriteSpec {
                page_width: *page_width_twips,
                page_height: *page_height_twips,
                orientation: *orientation,
                margin_top: *margin_top_twips,
                margin_right: *margin_right_twips,
                margin_bottom: *margin_bottom_twips,
                margin_left: *margin_left_twips,
                ..SectionWriteSpec::default()
            };
            apply_set_section_properties(
                pkg,
                index,
                target_part,
                &spec,
                anchor_paragraph_id.map_or(SectionScopeSelector::All, SectionScopeSelector::Anchor),
                alloc,
            )
        }
        TreeDocOp::SetSectionExtendedProperties {
            gutter_twips,
            rtl_gutter,
            vertical_align,
            columns,
            page_borders,
            anchor_paragraph_id,
        } => {
            let spec = SectionWriteSpec {
                gutter: *gutter_twips,
                rtl_gutter: *rtl_gutter,
                vertical_align: *vertical_align,
                columns: columns.clone(),
                page_borders: page_borders.as_deref().cloned(),
                ..SectionWriteSpec::default()
            };
            apply_set_section_properties(
                pkg,
                index,
                target_part,
                &spec,
                anchor_paragraph_id.map_or(SectionScopeSelector::All, SectionScopeSelector::Anchor),
                alloc,
            )
        }
        TreeDocOp::SetSectionPageSetup(setup) => {
            let spec = SectionWriteSpec {
                page_width: setup.page_width_twips,
                page_height: setup.page_height_twips,
                orientation: setup.orientation,
                margin_top: setup.margin_top_twips,
                margin_right: setup.margin_right_twips,
                margin_bottom: setup.margin_bottom_twips,
                margin_left: setup.margin_left_twips,
                header_distance: setup.header_distance_twips,
                footer_distance: setup.footer_distance_twips,
                gutter: setup.gutter_twips,
                rtl_gutter: setup.rtl_gutter,
                vertical_align: setup.vertical_align,
                columns: setup.columns.clone(),
                page_borders: setup.page_borders.clone(),
            };
            let selector = match (setup.section_index, setup.anchor_paragraph_id) {
                (Some(sec_idx), _) => SectionScopeSelector::Index(sec_idx),
                (None, Some(pid)) => SectionScopeSelector::Anchor(pid),
                (None, None) => SectionScopeSelector::All,
            };
            apply_set_section_properties(pkg, index, target_part, &spec, selector, alloc)
        }
        TreeDocOp::SetSectionLineNumbering {
            anchor_paragraph_id,
            spec,
        } => apply_set_section_line_numbering(
            pkg,
            index,
            target_part,
            *anchor_paragraph_id,
            spec.as_ref(),
            alloc,
        ),
        TreeDocOp::SetSectionMark {
            paragraph_id,
            break_type,
        } => apply_set_section_mark(pkg, index, target_part, *paragraph_id, *break_type, alloc),
        TreeDocOp::SetSectionPageNumberStart { start } => {
            apply_set_section_page_number_start(pkg, index, target_part, *start, alloc)
        }
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-section op in apply_section_op".to_owned(),
        )),
    }
}

fn wml_flag_enabled(elem: &OoxmlElement) -> bool {
    elem.wml_attr("val")
        .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
}

fn read_even_and_odd_headers(pkg: &OoxmlPackage) -> bool {
    let Some(sid) = settings_part_id(pkg) else {
        return false;
    };
    let Some(part) = pkg.part(&sid) else {
        return false;
    };
    sect_child(&part.root, "evenAndOddHeaders").is_some_and(|e| wml_flag_enabled(e))
}

fn sect_hf_rel(
    sect: &OoxmlElement,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Option<String> {
    let ref_local = kind.ref_local();
    let expected = hf_type.as_wml_str();
    sect.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(ref_local) && e.wml_attr("type").unwrap_or("default") == expected)
        .and_then(|e| e.attr(&XmlNamespace::Rels, "id"))
        .map(str::to_owned)
}

fn read_hf_slot_summary(
    sections: &[Option<Arc<OoxmlElement>>],
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> HeaderFooterSlotSummary {
    let own_rid = sections
        .get(section_index)
        .and_then(|s| s.as_deref())
        .and_then(|s| sect_hf_rel(s, kind, hf_type));
    let prev_rid = (0..section_index).rev().find_map(|idx| {
        sections
            .get(idx)
            .and_then(|s| s.as_deref())
            .and_then(|s| sect_hf_rel(s, kind, hf_type))
    });
    match own_rid {
        Some(rid) => {
            if section_index > 0 && prev_rid.as_deref() == Some(rid.as_str()) {
                HeaderFooterSlotSummary {
                    has_own_part: false,
                    linked_to_previous: true,
                    rel_id: Some(rid),
                }
            } else {
                HeaderFooterSlotSummary {
                    has_own_part: true,
                    linked_to_previous: false,
                    rel_id: Some(rid),
                }
            }
        }
        None => HeaderFooterSlotSummary {
            has_own_part: false,
            linked_to_previous: section_index > 0,
            rel_id: if section_index > 0 { prev_rid } else { None },
        },
    }
}

fn read_hf_distance_twips(sect: Option<&OoxmlElement>, attr: &str) -> i32 {
    sect.and_then(|s| sect_child(s, "pgMar"))
        .and_then(|m| m.wml_attr(attr))
        .and_then(|raw| parse_i32_bytes(raw.as_bytes()))
        .filter(|v| (0..=MAX_TWIPS_SIGNED).contains(v))
        .unwrap_or(DEFAULT_HF_MARGIN_TWIPS)
}

/// Reads header/footer options, edge distances, and per-slot states for `section_index`.
#[must_use]
pub fn read_section_hf_state(
    pkg: &OoxmlPackage,
    section_index: usize,
) -> SectionHeaderFooterSummary {
    let even_and_odd_headers = read_even_and_odd_headers(pkg);
    let main_part = pkg.main_part();
    let mut sections: Vec<Option<Arc<OoxmlElement>>> = collect_mid_body_section_owners(main_part)
        .into_iter()
        .map(|(_, s)| Some(s))
        .collect();
    if let Ok(body) = find_body(main_part) {
        sections.push(body_sect_pr(body).cloned());
    }
    let section_count = sections.len();
    if section_index >= section_count {
        return SectionHeaderFooterSummary {
            section_index,
            section_count,
            different_first_page: false,
            even_and_odd_headers,
            header_distance_twips: DEFAULT_HF_MARGIN_TWIPS,
            footer_distance_twips: DEFAULT_HF_MARGIN_TWIPS,
            ..SectionHeaderFooterSummary::default()
        };
    }
    let sect = sections[section_index].as_deref();
    let different_first_page = sect
        .and_then(|s| sect_child(s, "titlePg"))
        .is_some_and(|e| wml_flag_enabled(e));
    SectionHeaderFooterSummary {
        section_index,
        section_count,
        different_first_page,
        even_and_odd_headers,
        header_distance_twips: read_hf_distance_twips(sect, "header"),
        footer_distance_twips: read_hf_distance_twips(sect, "footer"),
        header_default: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Header,
            HeaderFooterType::Default,
        ),
        header_first: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Header,
            HeaderFooterType::First,
        ),
        header_even: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Header,
            HeaderFooterType::Even,
        ),
        footer_default: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Footer,
            HeaderFooterType::Default,
        ),
        footer_first: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Footer,
            HeaderFooterType::First,
        ),
        footer_even: read_hf_slot_summary(
            &sections,
            section_index,
            HeaderFooterKind::Footer,
            HeaderFooterType::Even,
        ),
    }
}

fn parse_ln_num_type_elem(elem: &OoxmlElement) -> LineNumberingSpec {
    let count_by = elem
        .wml_attr("countBy")
        .and_then(|s| parse_i32_bytes(s.as_bytes()))
        .map_or(LineNumberingSpec::MIN_COUNT_BY, |v| {
            v.clamp(
                i32::from(LineNumberingSpec::MIN_COUNT_BY),
                i32::from(LineNumberingSpec::MAX_COUNT_BY),
            ) as u16
        });
    let start = elem
        .wml_attr("start")
        .and_then(|s| parse_i32_bytes(s.as_bytes()))
        .map_or(LineNumberingSpec::MIN_START, |v| {
            v.clamp(
                LineNumberingSpec::MIN_START as i32,
                LineNumberingSpec::MAX_START as i32,
            ) as u32
        });
    let distance_twips = elem
        .wml_attr("distance")
        .and_then(|s| parse_i32_bytes(s.as_bytes()))
        .map(|v| v.clamp(0, LineNumberingSpec::MAX_DISTANCE_TWIPS));
    let restart = elem
        .wml_attr("restart")
        .and_then(LineNumberRestart::from_wml_str)
        .unwrap_or_default();
    LineNumberingSpec {
        count_by,
        start,
        distance_twips,
        restart,
    }
}

/// Reads `<w:lnNumType>` from the governing section for `anchor_paragraph_id` (or first section when `None`).
#[must_use]
pub fn read_section_line_numbering(
    pkg: &OoxmlPackage,
    anchor_paragraph_id: Option<NodeId>,
) -> Option<LineNumberingSpec> {
    let main_part = pkg.main_part();
    let body = find_body(main_part).ok()?;
    let sect = match anchor_paragraph_id {
        Some(pid) => find_governing_section_owner(main_part, pid)
            .map(|(_, s)| s)
            .or_else(|| body_sect_pr(body).cloned())?,
        None => collect_mid_body_section_owners(main_part)
            .into_iter()
            .next()
            .map(|(_, s)| s)
            .or_else(|| body_sect_pr(body).cloned())?,
    };
    let ln = sect_child(&sect, "lnNumType")?;
    Some(parse_ln_num_type_elem(ln))
}

/// Reads `<w:pgNumType w:start="..."/>` from the document's first section if present.
#[must_use]
pub fn read_first_section_page_number_start(pkg: &OoxmlPackage) -> Option<u32> {
    let main_part = pkg.main_part();
    let body = find_body(main_part).ok()?;
    let sect = collect_mid_body_section_owners(main_part)
        .into_iter()
        .next()
        .map(|(_, s)| s)
        .or_else(|| body_sect_pr(body).cloned())?;
    let pg = sect_child(&sect, "pgNumType")?;
    pg.wml_attr("start")?
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|&n| n >= 1)
}

fn first_para_in_subtree(elem: &OoxmlElement) -> Option<NodeId> {
    if elem.kind == NodeKind::Paragraph {
        return Some(elem.id);
    }
    if elem.kind == NodeKind::Drawing || elem.is_wml("txbxContent") {
        return None;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(pid) = first_para_in_subtree(ce)
        {
            return Some(pid);
        }
    }
    None
}

/// Resolves an anchor paragraph inside `section_index` (or `None` when targeting the sole section).
pub fn section_anchor_paragraph(
    pkg: &OoxmlPackage,
    section_index: usize,
) -> Result<Option<NodeId>, StoreRejection> {
    let main_part = pkg.main_part();
    let body = find_body(main_part)?;
    let mids = collect_mid_body_section_owners(main_part);
    if section_index > mids.len() {
        return Err(StoreRejection::OutOfBounds);
    }
    if mids.is_empty() {
        return Ok(None);
    }
    if let Some((owner_id, _)) = mids.get(section_index) {
        return Ok(Some(*owner_id));
    }
    let last_owner_id = mids[mids.len() - 1].0;
    let mut seen_last = false;
    for child in &body.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if !seen_last {
            if ce.id == last_owner_id || elem_contains_id(ce, last_owner_id) {
                seen_last = true;
            }
            continue;
        }
        if let Some(pid) = first_para_in_subtree(ce) {
            return Ok(Some(pid));
        }
    }
    Ok(None)
}

fn elem_contains_id(elem: &OoxmlElement, target: NodeId) -> bool {
    if elem.id == target {
        return true;
    }
    elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|ce| elem_contains_id(ce, target))
    })
}

#[cfg(test)]
mod tests;
