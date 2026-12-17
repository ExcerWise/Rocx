//! Compact document selection, caret navigation, UTF-16/grapheme clamping, and layout queries.

use kurbo::Point;
use rocx_contracts::{MarkupFilter, MarkupViewMode, NodeId, PartId};
use rocx_layout::{
    BlockBox, CaretPosition, CaretRect, CompatibilityProfile, DocumentLayout, HitTestResult,
    HitTestScope, InlineSpacerKind, LineBox, PageLayout, ParagraphBox, SelectionRect, StyleCascade,
    ThemeCatalog, caret_at, hit_test, selection_rects,
};
use rocx_store::ops::find_element_in_part;
use rocx_store::{OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartIndex, StoryScope};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::error::CommandError;
use crate::markup_map::{
    find_element_with_index, project_paragraph_text_in_part, project_paragraph_text_indexed,
};

const MAX_PARAGRAPH_WALK_DEPTH: usize = 128;

/// Granularity unit for caret movement commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum CaretMoveUnit {
    /// Single user-perceived extended grapheme cluster.
    Char,
    /// Word boundary.
    Word,
    /// Visual line boundary or vertical line step.
    Line,
    /// Paragraph start/end boundary.
    ParagraphBoundary,
    /// Story/document start/end boundary.
    DocumentBoundary,
}

/// Logical or visual caret movement direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum CaretDirection {
    /// Visual left (backward in LTR paragraphs, forward in RTL paragraphs).
    Left,
    /// Visual right (forward in LTR paragraphs, backward in RTL paragraphs).
    Right,
    /// Visual line up (or previous paragraph when layout is absent).
    Up,
    /// Visual line down (or next paragraph when layout is absent).
    Down,
    /// Start of line, paragraph, or document.
    Start,
    /// End of line, paragraph, or document.
    End,
}

/// Selection endpoints normalized in document reading order (`start <= end`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderedSelection {
    /// Earlier endpoint in document reading order.
    pub start: CaretPosition,
    /// Later endpoint in document reading order.
    pub end: CaretPosition,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
struct SelectionExtras {
    table_cells: Vec<NodeId>,
    selected_drawing: Option<NodeId>,
    selected_sdt: Option<NodeId>,
}

/// Compact active selection state (`<= 128` bytes on 64-bit).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentSelection {
    story: StoryScope,
    part_id: PartId,
    anchor_paragraph_id: NodeId,
    anchor_utf16_offset: u32,
    focus_paragraph_id: NodeId,
    focus_utf16_offset: u32,
    preferred_x_pt: Option<f64>,
    extras: Option<Box<SelectionExtras>>,
}

/// Immutable story/layout context passed to [`DocumentSelection::move_caret`].
#[derive(Clone, Copy)]
pub struct CaretMoveContext<'a> {
    /// Active OOXML story part (`word/document.xml`, header, footer, or notes part).
    pub part: &'a OoxmlPart,
    /// Derived structural index for `part`.
    pub index: &'a PartIndex,
    /// Optional laid-out document used for visual `Line` navigation.
    pub layout: Option<&'a DocumentLayout>,
    /// Optional owning package used to resolve style-inherited `<w:bidi/>` when layout is absent.
    pub package: Option<&'a OoxmlPackage>,
}

mod move_caret_mode;

mod step_line_vertical;
#[cfg(test)]
use self::step_line_vertical::{collect_story_lines, find_paragraph_box_rtl};
use self::step_line_vertical::{
    normalize_endpoint, paragraph_is_rtl, resolve_logical_forward, step_char,
    step_document_boundary, step_line, step_paragraph_boundary, step_word,
};

#[derive(Clone, Copy)]
struct MarkupProj<'a> {
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
}

struct StoryLineEntry<'a> {
    page_index: usize,
    para: &'a ParagraphBox,
    line: Option<&'a LineBox>,
}

#[cfg(test)]
mod tests;
