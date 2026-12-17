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

mod section_spec;
#[cfg(test)]
use self::section_spec::find_body_element;
pub use self::section_spec::resolve_section_content_size_pt;
pub(crate) use self::section_spec::{
    group_blocks_into_sections, on_off_str, parse_raw_note_pr, parse_section_spec,
    read_section_settings, wml_attr,
};

mod page_background;
use self::page_background::is_standard_line_border;
pub(crate) use self::page_background::{
    apply_band_vertical_alignment, effective_page_lr_margins, emit_column_separators,
    emit_page_borders, is_section_continuous_balanced, parse_page_background, parse_vml_color,
    shift_blocks_xy, shift_drawing_box, shift_line_contents_xy, shift_rect,
};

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

const CONTINUOUS_VIEW_MARGIN_PT: f64 = 24.0;

#[cfg(test)]
mod tests;
