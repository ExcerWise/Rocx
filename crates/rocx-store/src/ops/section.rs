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
pub struct SectionMetrics {
    pub width: i32,
    pub height: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub left: i32,
    pub gutter: i32,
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

/// Effective dimensions and the governing properties for the selected paragraph.
pub fn paragraph_page_setup(
    part: &OoxmlPart,
    index: &PartIndex,
    paragraph: NodeId,
) -> (SectionMetrics, Option<Arc<OoxmlElement>>) {
    let section = governing_section_for_paragraph(part, index, paragraph);
    (metrics_of_section(section.as_ref()), section)
}

mod sect_pr;
pub(crate) use self::sect_pr::{
    body_sect_pr, collect_mid_body_section_owners, find_body, governing_content_width_twips,
    governing_section_for_paragraph, remove_wml_attr, sect_child, upsert_sect_child,
    upsert_wml_attr,
};
use self::sect_pr::{
    find_governing_section_owner, is_inside_table, metrics_of_section, remove_sect_child,
    update_sect_pr, validate_content_box, validate_section_spec,
};

mod section_operations;
pub(crate) use self::section_operations::apply_section_op;

pub use self::section_operations::{
    read_first_section_page_number_start, read_section_hf_state, read_section_line_numbering,
    section_anchor_paragraph,
};

#[derive(Debug, Clone, Copy)]
enum SectionTarget {
    ParagraphMark(NodeId),
    BodyTrailing,
}

type SectionTargetEntry = (SectionTarget, Option<Arc<OoxmlElement>>);

#[derive(Debug, Clone, Copy)]
enum SectionScopeSelector {
    All,
    Anchor(NodeId),
    Index(usize),
}

#[cfg(test)]
mod tests;
