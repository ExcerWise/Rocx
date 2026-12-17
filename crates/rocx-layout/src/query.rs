//! Hit-testing, caret geometry, and selection rectangle queries over laid-out pages.

use std::collections::BTreeMap;

use kurbo::{Point, Rect};
use rocx_contracts::{NodeId, PartId};

use crate::model::{
    BlockBox, DocumentLayout, InlineSpacerBox, InlineSpacerKind, LineBox, PageLayout, ParagraphBox,
    PositionedRun, PositionedRunKind,
};

/// Logical caret location inside an OOXML story part and paragraph (`UTF-16` code-unit offset).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaretPosition {
    /// Owning OPC part (`word/document.xml`, `word/header1.xml`, `word/footnotes.xml`, ...).
    pub part_id: PartId,
    /// Canonical `NodeId` of the target `<w:p>` element.
    pub paragraph_id: NodeId,
    /// Logical UTF-16 code-unit offset inside the final-markup projection (`0..=utf16_len`).
    pub utf16_offset: u32,
}

/// Visual caret geometry in page-point coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaretRect {
    /// Zero-based page index inside [`DocumentLayout::pages`].
    pub page_index: usize,
    /// Horizontal caret origin in page points.
    pub x_pt: f64,
    /// Top Y coordinate of the caret line in page points.
    pub top_pt: f64,
    /// Convenience alias preserved for callers reading `y_pt` (equals `top_pt`).
    pub y_pt: f64,
    /// Vertical caret height in page points (`1.0` for horizontal bars on vertical lines).
    pub height_pt: f64,
    /// Horizontal caret width in page points (`1.0` for vertical bars, column width for horizontal bars on vertical lines).
    pub width_pt: f64,
    /// Effective BiDi visual direction at the caret (`true` = RTL).
    pub is_rtl: bool,
    /// True when the caret renders horizontally across a vertical text column.
    pub is_vertical: bool,
}

impl CaretRect {
    const fn new(page_index: usize, x_pt: f64, y_pt: f64, height_pt: f64, is_rtl: bool) -> Self {
        Self {
            page_index,
            x_pt,
            top_pt: y_pt,
            y_pt,
            height_pt,
            width_pt: 1.0,
            is_rtl,
            is_vertical: false,
        }
    }

    const fn new_vertical(
        page_index: usize,
        x_pt: f64,
        y_pt: f64,
        col_width_pt: f64,
        is_rtl: bool,
    ) -> Self {
        Self {
            page_index,
            x_pt,
            top_pt: y_pt,
            y_pt,
            height_pt: 1.0,
            width_pt: if col_width_pt > 1.0 {
                col_width_pt
            } else {
                1.0
            },
            is_rtl,
            is_vertical: true,
        }
    }
}

/// Semantic kind of target hit by a pointer coordinate query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTargetKind {
    /// Ordinary text or field result run.
    Text,
    /// Inline DrawingML picture/shape or OMML equation spacer.
    InlineDrawing,
    /// Footnote or endnote reference mark spacer.
    NoteReference,
    /// Inline or legacy Structured Document Tag control (`w:sdt` / `w:ffData`).
    ContentControl,
}

/// Page-layer filter controlling which furniture/body zones [`hit_test`] inspects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HitTestScope {
    /// Body flow columns (including nested tables and body textboxes), skipping header/footer/note furniture.
    #[default]
    Body,
    /// Page headers and footers only.
    HeaderFooter,
    /// Page footnotes and endnotes only.
    Notes,
    /// All page layers (Body, then Notes, then HeaderFooter).
    All,
}

/// Pointer hit-test resolution result.
#[derive(Debug, Clone, PartialEq)]
pub struct HitTestResult {
    /// Resolved logical caret position (`UTF-16` code-unit offset).
    pub position: CaretPosition,
    /// `true` when the pointer fell on the trailing half of the hit glyph or inline spacer.
    pub trailing: bool,
    /// Semantic kind of inline target at the pointer location.
    pub target_kind: HitTargetKind,
}

/// Single contiguous selection highlight rectangle on a page in page-point coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SelectionRect {
    /// Zero-based page index.
    pub page_index: usize,
    /// Selection rectangle in page points.
    pub rect: Rect,
}

#[derive(Clone, Copy)]
struct FragRef<'a> {
    page_index: usize,
    para: &'a ParagraphBox,
}

mod selection_rects;
pub(crate) use self::selection_rects::caret_x_and_dir_on_line;
pub use self::selection_rects::{caret_at, hit_test, selection_rects};
use self::selection_rects::{
    caret_x_in_run, caret_y_in_vertical_run, collect_run_clusters, collect_vertical_run_clusters,
    is_editable_run, is_visible_spacer, line_has_editable_content,
};

mod hit_test_paragraph;
pub(crate) use self::hit_test_paragraph::line_x_intervals_for_utf16_range;
use self::hit_test_paragraph::{
    append_para_selection_rects, collect_all_paragraphs_from_blocks,
    collect_reading_order_paragraphs, find_para_order, hit_test_paragraph, pick_nearest_paragraph,
};

struct VisualCluster {
    utf16_start: u32,
    utf16_len: u32,
    x0: f64,
    x1: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoryZone {
    Body,
    Footnotes,
    Endnotes,
    HeaderFooter,
    FloatingTextbox,
}

struct ReadingParaEntry<'a> {
    zone: StoryZone,
    story_group: usize,
    order: usize,
    page_index: usize,
    is_final_frag: bool,
    para: &'a ParagraphBox,
}

struct RawStoryPara<'a> {
    zone: StoryZone,
    story_group: usize,
    page_index: usize,
    para: &'a ParagraphBox,
}

#[cfg(test)]
mod tests;
