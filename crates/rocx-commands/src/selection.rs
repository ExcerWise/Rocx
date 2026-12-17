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

impl DocumentSelection {
    /// Creates a collapsed caret selection at `pos` inside `story`.
    #[must_use]
    pub fn collapsed(story: StoryScope, pos: CaretPosition) -> Self {
        Self {
            story,
            part_id: pos.part_id,
            anchor_paragraph_id: pos.paragraph_id,
            anchor_utf16_offset: pos.utf16_offset,
            focus_paragraph_id: pos.paragraph_id,
            focus_utf16_offset: pos.utf16_offset,
            preferred_x_pt: None,
            extras: None,
        }
    }

    /// Creates a selection spanning `anchor` to `focus` inside `story`.
    pub fn new(
        story: StoryScope,
        anchor: CaretPosition,
        focus: CaretPosition,
    ) -> Result<Self, CommandError> {
        if anchor.part_id != focus.part_id {
            return Err(CommandError::BadRequest(format!(
                "selection anchor part `{}` does not match focus part `{}`",
                anchor.part_id, focus.part_id
            )));
        }
        Ok(Self {
            story,
            part_id: anchor.part_id,
            anchor_paragraph_id: anchor.paragraph_id,
            anchor_utf16_offset: anchor.utf16_offset,
            focus_paragraph_id: focus.paragraph_id,
            focus_utf16_offset: focus.utf16_offset,
            preferred_x_pt: None,
            extras: None,
        })
    }

    /// Returns the active [`StoryScope`].
    #[must_use]
    pub const fn story(&self) -> &StoryScope {
        &self.story
    }

    /// Returns the owning OPC [`PartId`].
    #[must_use]
    pub const fn part_id(&self) -> &PartId {
        &self.part_id
    }

    /// Returns the anchor [`CaretPosition`].
    #[must_use]
    pub fn anchor(&self) -> CaretPosition {
        CaretPosition {
            part_id: self.part_id.clone(),
            paragraph_id: self.anchor_paragraph_id,
            utf16_offset: self.anchor_utf16_offset,
        }
    }

    /// Returns the focus [`CaretPosition`].
    #[must_use]
    pub fn focus(&self) -> CaretPosition {
        CaretPosition {
            part_id: self.part_id.clone(),
            paragraph_id: self.focus_paragraph_id,
            utf16_offset: self.focus_utf16_offset,
        }
    }

    /// Returns `true` when anchor equals focus and no table/drawing/SDT object is selected.
    #[must_use]
    pub fn is_collapsed(&self) -> bool {
        self.is_caret_collapsed()
            && self.table_cells().is_empty()
            && self.selected_drawing().is_none()
            && self.selected_sdt().is_none()
    }

    /// Returns `true` when the caret endpoints `(paragraph_id, utf16_offset)` coincide.
    #[must_use]
    pub const fn is_caret_collapsed(&self) -> bool {
        self.anchor_paragraph_id.0 == self.focus_paragraph_id.0
            && self.anchor_utf16_offset == self.focus_utf16_offset
    }

    /// Returns the preserved preferred horizontal X coordinate used during vertical `Line` navigation.
    #[must_use]
    pub const fn preferred_x_pt(&self) -> Option<f64> {
        self.preferred_x_pt
    }

    /// Sets the preferred horizontal X coordinate used during vertical `Line` navigation.
    pub fn set_preferred_x_pt(&mut self, x_pt: Option<f64>) {
        self.preferred_x_pt = x_pt;
    }

    /// Returns selected table cell [`NodeId`]s, if any.
    #[must_use]
    pub fn table_cells(&self) -> &[NodeId] {
        self.extras
            .as_deref()
            .map_or(&[], |ex| ex.table_cells.as_slice())
    }

    /// Replaces the selected table cell [`NodeId`]s.
    pub fn set_table_cells(&mut self, cells: Vec<NodeId>) {
        if cells.is_empty() {
            if let Some(ex) = self.extras.as_deref_mut() {
                ex.table_cells.clear();
                self.prune_empty_extras();
            }
            return;
        }
        self.extras_mut().table_cells = cells;
    }

    /// Returns the selected drawing [`NodeId`], if any.
    #[must_use]
    pub fn selected_drawing(&self) -> Option<NodeId> {
        self.extras.as_deref().and_then(|ex| ex.selected_drawing)
    }

    /// Updates the selected drawing [`NodeId`].
    pub fn set_selected_drawing(&mut self, drawing: Option<NodeId>) {
        match drawing {
            Some(id) => self.extras_mut().selected_drawing = Some(id),
            None => {
                if let Some(ex) = self.extras.as_deref_mut() {
                    ex.selected_drawing = None;
                    self.prune_empty_extras();
                }
            }
        }
    }

    /// Returns the selected SDT content control [`NodeId`], if any.
    #[must_use]
    pub fn selected_sdt(&self) -> Option<NodeId> {
        self.extras.as_deref().and_then(|ex| ex.selected_sdt)
    }

    /// Updates the selected SDT content control [`NodeId`].
    pub fn set_selected_sdt(&mut self, sdt: Option<NodeId>) {
        match sdt {
            Some(id) => self.extras_mut().selected_sdt = Some(id),
            None => {
                if let Some(ex) = self.extras.as_deref_mut() {
                    ex.selected_sdt = None;
                    self.prune_empty_extras();
                }
            }
        }
    }

    fn extras_mut(&mut self) -> &mut SelectionExtras {
        self.extras
            .get_or_insert_with(|| Box::new(SelectionExtras::default()))
    }

    fn prune_empty_extras(&mut self) {
        if let Some(ex) = self.extras.as_deref()
            && ex.table_cells.is_empty()
            && ex.selected_drawing.is_none()
            && ex.selected_sdt.is_none()
        {
            self.extras = None;
        }
    }

    /// Collapses both anchor and focus to `pos` and clears object extras and preferred X.
    pub fn collapse_to(&mut self, pos: CaretPosition) {
        self.part_id = pos.part_id;
        self.anchor_paragraph_id = pos.paragraph_id;
        self.anchor_utf16_offset = pos.utf16_offset;
        self.focus_paragraph_id = pos.paragraph_id;
        self.focus_utf16_offset = pos.utf16_offset;
        self.preferred_x_pt = None;
        self.extras = None;
    }

    /// Collapses selection onto `pos` while switching to `story`.
    pub fn set_story_and_collapse(&mut self, story: StoryScope, pos: CaretPosition) {
        self.story = story;
        self.collapse_to(pos);
    }

    /// Moves `focus` to `pos` inside the same story part while preserving `anchor`.
    pub fn set_focus(&mut self, pos: CaretPosition) -> Result<(), CommandError> {
        if pos.part_id != self.part_id {
            return Err(CommandError::BadRequest(format!(
                "focus part `{}` does not match active selection part `{}`",
                pos.part_id, self.part_id
            )));
        }
        self.focus_paragraph_id = pos.paragraph_id;
        self.focus_utf16_offset = pos.utf16_offset;
        self.extras = None;
        Ok(())
    }

    /// Returns endpoints ordered `start <= end` regardless of drag direction.
    ///
    /// When `anchor` and `focus` occupy distinct paragraphs and no [`PartIndex`] is supplied,
    /// prefer [`Self::ordered_range_in_part`] for exact pre-order comparison after mid-document
    /// paragraph splits.
    #[must_use]
    pub fn ordered_range(&self) -> OrderedSelection {
        let anchor_first = if self.anchor_paragraph_id == self.focus_paragraph_id {
            self.anchor_utf16_offset <= self.focus_utf16_offset
        } else {
            self.anchor_paragraph_id <= self.focus_paragraph_id
        };
        if anchor_first {
            OrderedSelection {
                start: self.anchor(),
                end: self.focus(),
            }
        } else {
            OrderedSelection {
                start: self.focus(),
                end: self.anchor(),
            }
        }
    }

    /// Returns endpoints ordered `start <= end` using `index` paragraph pre-order ordinals.
    #[must_use]
    pub fn ordered_range_in_part(&self, index: &PartIndex) -> OrderedSelection {
        if self.anchor_paragraph_id == self.focus_paragraph_id {
            return self.ordered_range();
        }
        let Some(a_ord) = index.paragraph_ordinal(self.anchor_paragraph_id) else {
            return self.ordered_range();
        };
        let Some(f_ord) = index.paragraph_ordinal(self.focus_paragraph_id) else {
            return self.ordered_range();
        };
        if (a_ord, self.anchor_utf16_offset) <= (f_ord, self.focus_utf16_offset) {
            OrderedSelection {
                start: self.anchor(),
                end: self.focus(),
            }
        } else {
            OrderedSelection {
                start: self.focus(),
                end: self.anchor(),
            }
        }
    }

    /// Clamps `offset` so it never falls inside a UTF-16 surrogate pair or past `text`.
    #[must_use]
    pub fn clamp_utf16_to_valid_boundary(text: &str, offset: u32) -> u32 {
        let mut utf16_pos: u32 = 0;
        for ch in text.chars() {
            let step = u32::try_from(ch.len_utf16()).unwrap_or(1);
            let next = utf16_pos.saturating_add(step);
            if offset <= utf16_pos || offset < next {
                return utf16_pos;
            }
            utf16_pos = next;
        }
        utf16_pos
    }

    /// Snaps `offset` to a UAX #29 extended grapheme cluster boundary (`forward` chooses cluster end).
    #[must_use]
    pub fn snap_to_grapheme(text: &str, offset: u32, forward: bool) -> u32 {
        if offset == 0 || text.is_empty() {
            return 0;
        }
        let mut utf16_pos: u32 = 0;
        for grapheme in text.graphemes(true) {
            let step = u32::try_from(grapheme.encode_utf16().count()).unwrap_or(0);
            let next = utf16_pos.saturating_add(step);
            if offset == utf16_pos {
                return utf16_pos;
            }
            if offset < next {
                return if forward { next } else { utf16_pos };
            }
            utf16_pos = next;
        }
        utf16_pos
    }

    /// Clamps both `anchor` and `focus` onto valid paragraphs and grapheme boundaries inside `part`.
    pub fn normalize_in_part(&mut self, part: &OoxmlPart, index: &PartIndex) {
        self.normalize_in_part_for_mode(
            part,
            index,
            MarkupViewMode::NoMarkup,
            &MarkupFilter::default(),
        );
    }

    /// Clamps `anchor` and `focus` onto valid paragraphs and grapheme boundaries for `(mode, filter)`.
    pub fn normalize_in_part_for_mode(
        &mut self,
        part: &OoxmlPart,
        index: &PartIndex,
        mode: MarkupViewMode,
        filter: &MarkupFilter,
    ) {
        let proj = MarkupProj { mode, filter };
        self.part_id = part.part_id.clone();
        let (a_id, a_off) = normalize_endpoint(
            part,
            index,
            self.anchor_paragraph_id,
            self.anchor_utf16_offset,
            proj,
        );
        let (f_id, f_off) = normalize_endpoint(
            part,
            index,
            self.focus_paragraph_id,
            self.focus_utf16_offset,
            proj,
        );
        self.anchor_paragraph_id = a_id;
        self.anchor_utf16_offset = a_off;
        self.focus_paragraph_id = f_id;
        self.focus_utf16_offset = f_off;
    }

    /// Moves the caret/focus according to `unit`, `direction`, and `extend`.
    pub fn move_caret(
        &mut self,
        ctx: CaretMoveContext<'_>,
        unit: CaretMoveUnit,
        direction: CaretDirection,
        extend: bool,
    ) -> Result<(), CommandError> {
        self.move_caret_for_mode(
            ctx,
            unit,
            direction,
            extend,
            MarkupViewMode::NoMarkup,
            &MarkupFilter::default(),
        )
    }

    /// Moves the caret/focus using active `(mode, filter)` projected coordinates.
    pub fn move_caret_for_mode(
        &mut self,
        ctx: CaretMoveContext<'_>,
        unit: CaretMoveUnit,
        direction: CaretDirection,
        extend: bool,
        mode: MarkupViewMode,
        filter: &MarkupFilter,
    ) -> Result<(), CommandError> {
        let proj = MarkupProj { mode, filter };
        self.normalize_in_part_for_mode(ctx.part, ctx.index, mode, filter);
        let focus = self.focus();
        let is_rtl = paragraph_is_rtl(ctx.part, ctx.package, ctx.layout, focus.paragraph_id);
        let logical_forward = resolve_logical_forward(direction, is_rtl);

        if unit != CaretMoveUnit::Line
            || !matches!(direction, CaretDirection::Up | CaretDirection::Down)
        {
            self.preferred_x_pt = None;
        }

        if !extend
            && unit == CaretMoveUnit::Char
            && !self.is_caret_collapsed()
            && matches!(direction, CaretDirection::Left | CaretDirection::Right)
        {
            let ordered = self.ordered_range_in_part(ctx.index);
            let target = if logical_forward {
                ordered.end
            } else {
                ordered.start
            };
            self.collapse_to(target);
            return Ok(());
        }

        let next = match unit {
            CaretMoveUnit::Char => step_char(ctx.part, ctx.index, &focus, logical_forward, proj)?,
            CaretMoveUnit::Word => step_word(ctx.part, ctx.index, &focus, logical_forward, proj)?,
            CaretMoveUnit::Line => {
                let mut pref_x = self.preferred_x_pt;
                let moved = step_line(ctx, &focus, direction, is_rtl, &mut pref_x, proj)?;
                self.preferred_x_pt = pref_x;
                moved
            }
            CaretMoveUnit::ParagraphBoundary => {
                step_paragraph_boundary(ctx.part, ctx.index, &focus, logical_forward, proj)?
            }
            CaretMoveUnit::DocumentBoundary => {
                step_document_boundary(ctx.part, ctx.index, &focus, logical_forward, proj)?
            }
        };

        if extend {
            self.set_focus(next)?;
        } else {
            let keep_pref_x = self.preferred_x_pt;
            self.collapse_to(next);
            self.preferred_x_pt = keep_pref_x;
        }
        Ok(())
    }

    /// Resolves caret visual geometry for `self.focus()` inside `layout`.
    #[must_use]
    pub fn caret_rect(&self, layout: &DocumentLayout) -> Option<CaretRect> {
        caret_at(layout, &self.focus())
    }

    /// Resolves selection highlight rectangles between `anchor` and `focus` inside `layout`.
    #[must_use]
    pub fn selection_rects(&self, layout: &DocumentLayout) -> Vec<SelectionRect> {
        selection_rects(layout, &self.anchor(), &self.focus())
    }

    /// Hit-tests `point` on `page_index` under `scope` against `layout`.
    #[must_use]
    pub fn hit_test_layout(
        layout: &DocumentLayout,
        page_index: usize,
        point: Point,
        scope: HitTestScope,
    ) -> Option<HitTestResult> {
        hit_test(layout, page_index, point, scope)
    }

    /// Applies a [`HitTestResult`] to `self`, snapping to grapheme boundaries when `part` is given.
    pub fn set_from_hit_test(
        &mut self,
        story: StoryScope,
        hit: &HitTestResult,
        extend: bool,
        part: Option<&OoxmlPart>,
    ) -> Result<(), CommandError> {
        self.set_from_hit_test_for_mode(
            story,
            hit,
            extend,
            part,
            MarkupViewMode::NoMarkup,
            &MarkupFilter::default(),
        )
    }

    /// Applies a [`HitTestResult`] to `self` aligned with `(mode, filter)` projected boundaries.
    pub fn set_from_hit_test_for_mode(
        &mut self,
        story: StoryScope,
        hit: &HitTestResult,
        extend: bool,
        part: Option<&OoxmlPart>,
        mode: MarkupViewMode,
        filter: &MarkupFilter,
    ) -> Result<(), CommandError> {
        let mut pos = hit.position.clone();
        if let Some(story_part) = part
            && story_part.part_id == pos.part_id
            && let Some(elem) = find_element_in_part(story_part, pos.paragraph_id)
        {
            let text = project_paragraph_text_in_part(story_part, elem, mode, filter);
            pos.utf16_offset = Self::snap_to_grapheme(&text, pos.utf16_offset, hit.trailing);
        }

        if extend && self.story == story && self.part_id == pos.part_id {
            self.preferred_x_pt = None;
            self.set_focus(pos)
        } else {
            self.set_story_and_collapse(story, pos);
            Ok(())
        }
    }
}

#[derive(Clone, Copy)]
struct MarkupProj<'a> {
    mode: MarkupViewMode,
    filter: &'a MarkupFilter,
}

fn normalize_endpoint(
    part: &OoxmlPart,
    index: &PartIndex,
    para_id: NodeId,
    utf16_offset: u32,
    proj: MarkupProj<'_>,
) -> (NodeId, u32) {
    if index.paragraph_ordinal(para_id).is_some()
        && let Some(elem) = find_element_with_index(part, index, para_id)
    {
        let text = project_paragraph_text_indexed(part, index, elem, proj.mode, proj.filter);
        let snapped = DocumentSelection::snap_to_grapheme(&text, utf16_offset, false);
        return (para_id, snapped);
    }
    if let Some(&first) = index.paragraphs().first() {
        return (first, 0);
    }
    (para_id, 0)
}

const fn resolve_logical_forward(direction: CaretDirection, is_rtl_para: bool) -> bool {
    match direction {
        CaretDirection::Left => is_rtl_para,
        CaretDirection::Right => !is_rtl_para,
        CaretDirection::Up | CaretDirection::Start => false,
        CaretDirection::Down | CaretDirection::End => true,
    }
}

fn paragraph_text(
    part: &OoxmlPart,
    index: &PartIndex,
    paragraph_id: NodeId,
    proj: MarkupProj<'_>,
) -> Result<String, CommandError> {
    let elem = find_element_with_index(part, index, paragraph_id).ok_or_else(|| {
        CommandError::BadRequest(format!(
            "paragraph `{paragraph_id}` not found in part `{}`",
            part.part_id
        ))
    })?;
    Ok(project_paragraph_text_indexed(
        part,
        index,
        elem,
        proj.mode,
        proj.filter,
    ))
}

fn paragraph_is_rtl(
    part: &OoxmlPart,
    package: Option<&OoxmlPackage>,
    layout: Option<&DocumentLayout>,
    paragraph_id: NodeId,
) -> bool {
    if let Some(doc_layout) = layout
        && let Some(rtl) = find_paragraph_box_rtl(doc_layout, &part.part_id, paragraph_id)
    {
        return rtl;
    }
    let Some(elem) = find_element_in_part(part, paragraph_id) else {
        return false;
    };
    let direct_p_pr = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .map(std::sync::Arc::as_ref);
    if let Some(explicit) = direct_p_pr.and_then(direct_ppr_bidi_override) {
        return explicit;
    }
    if let Some(pkg) = package {
        let cascade = StyleCascade::from_package(
            pkg,
            &ThemeCatalog::default(),
            &CompatibilityProfile::default(),
        );
        return cascade.resolve_paragraph(None, direct_p_pr, None).bidi();
    }
    false
}

fn direct_ppr_bidi_override(ppr: &OoxmlElement) -> Option<bool> {
    ppr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("bidi"))
        .map(|bidi| {
            bidi.wml_attr("val")
                .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
        })
}

fn find_paragraph_box_rtl(
    layout: &DocumentLayout,
    part_id: &PartId,
    paragraph_id: NodeId,
) -> Option<bool> {
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            if let Some(rtl) = find_para_rtl_in_blocks(&col.blocks, part_id, paragraph_id, 0) {
                return Some(rtl);
            }
        }
        if let Some(rtl) = find_para_rtl_in_blocks(&page.footnotes, part_id, paragraph_id, 0)
            .or_else(|| find_para_rtl_in_blocks(&page.endnotes, part_id, paragraph_id, 0))
        {
            return Some(rtl);
        }
        for hf in page.headers.iter().chain(page.footers.iter()) {
            if let Some(rtl) = find_para_rtl_in_blocks(&hf.blocks, part_id, paragraph_id, 0) {
                return Some(rtl);
            }
        }
        for anc in page.floating_anchors.iter() {
            if let Some(drawing) = anc.drawing.as_deref()
                && let Some(rtl) =
                    find_para_rtl_in_blocks(&drawing.textbox_blocks, part_id, paragraph_id, 0)
            {
                return Some(rtl);
            }
        }
    }
    None
}

fn find_para_rtl_in_inline_drawings(
    para: &ParagraphBox,
    part_id: &PartId,
    paragraph_id: NodeId,
    depth: usize,
) -> Option<bool> {
    for line in para.lines.iter() {
        for sp in line.spacers.iter() {
            if let InlineSpacerKind::InlineDrawing(Some(drawing)) = &sp.kind
                && let Some(rtl) =
                    find_para_rtl_in_blocks(&drawing.textbox_blocks, part_id, paragraph_id, depth)
            {
                return Some(rtl);
            }
        }
    }
    None
}

fn find_para_rtl_in_blocks(
    blocks: &[BlockBox],
    part_id: &PartId,
    paragraph_id: NodeId,
    depth: usize,
) -> Option<bool> {
    if depth > MAX_PARAGRAPH_WALK_DEPTH {
        return None;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                if &p.part_id == part_id && p.paragraph_id == paragraph_id {
                    return Some(p.is_rtl);
                }
                if let Some(rtl) =
                    find_para_rtl_in_inline_drawings(p, part_id, paragraph_id, depth + 1)
                {
                    return Some(rtl);
                }
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(rtl) =
                            find_para_rtl_in_blocks(&cell.blocks, part_id, paragraph_id, depth + 1)
                        {
                            return Some(rtl);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

fn adjacent_paragraph(index: &PartIndex, para_id: NodeId, forward: bool) -> Option<NodeId> {
    let ord = index.paragraph_ordinal(para_id)?;
    if forward {
        index.paragraphs().get(ord + 1).copied()
    } else {
        ord.checked_sub(1)
            .and_then(|prev| index.paragraphs().get(prev).copied())
    }
}

fn prev_grapheme_boundary(text: &str, offset: u32) -> Option<u32> {
    if offset == 0 || text.is_empty() {
        return None;
    }
    let mut utf16_pos: u32 = 0;
    let mut last_start: u32 = 0;
    for grapheme in text.graphemes(true) {
        let step = u32::try_from(grapheme.encode_utf16().count()).unwrap_or(0);
        let next = utf16_pos.saturating_add(step);
        last_start = utf16_pos;
        if offset <= next {
            return Some(utf16_pos);
        }
        utf16_pos = next;
    }
    Some(last_start)
}

fn next_grapheme_boundary(text: &str, offset: u32) -> Option<u32> {
    let mut utf16_pos: u32 = 0;
    for grapheme in text.graphemes(true) {
        let step = u32::try_from(grapheme.encode_utf16().count()).unwrap_or(0);
        let next = utf16_pos.saturating_add(step);
        if next > offset {
            return Some(next);
        }
        utf16_pos = next;
    }
    None
}

fn word_start_offsets_utf16(text: &str) -> Vec<u32> {
    let mut starts = Vec::new();
    let mut last_byte = 0usize;
    let mut utf16_acc: u32 = 0;
    for (byte_idx, _) in text.unicode_word_indices() {
        let delta = text[last_byte..byte_idx].encode_utf16().count();
        utf16_acc = utf16_acc.saturating_add(u32::try_from(delta).unwrap_or(0));
        last_byte = byte_idx;
        starts.push(utf16_acc);
    }
    starts
}

fn step_char(
    part: &OoxmlPart,
    index: &PartIndex,
    pos: &CaretPosition,
    forward: bool,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    let text = paragraph_text(part, index, pos.paragraph_id, proj)?;
    if forward {
        if let Some(next_off) = next_grapheme_boundary(&text, pos.utf16_offset) {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: pos.paragraph_id,
                utf16_offset: next_off,
            });
        }
        if let Some(next_para) = adjacent_paragraph(index, pos.paragraph_id, true) {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: next_para,
                utf16_offset: 0,
            });
        }
        let end_off = DocumentSelection::clamp_utf16_to_valid_boundary(&text, u32::MAX);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: end_off,
        });
    }

    if let Some(prev_off) = prev_grapheme_boundary(&text, pos.utf16_offset) {
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: prev_off,
        });
    }
    if let Some(prev_para) = adjacent_paragraph(index, pos.paragraph_id, false) {
        let prev_text = paragraph_text(part, index, prev_para, proj)?;
        let prev_end = DocumentSelection::clamp_utf16_to_valid_boundary(&prev_text, u32::MAX);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: prev_para,
            utf16_offset: prev_end,
        });
    }
    Ok(CaretPosition {
        part_id: pos.part_id.clone(),
        paragraph_id: pos.paragraph_id,
        utf16_offset: 0,
    })
}

fn step_word(
    part: &OoxmlPart,
    index: &PartIndex,
    pos: &CaretPosition,
    forward: bool,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    let text = paragraph_text(part, index, pos.paragraph_id, proj)?;
    let total_u16 = DocumentSelection::clamp_utf16_to_valid_boundary(&text, u32::MAX);
    let starts = word_start_offsets_utf16(&text);

    if forward {
        if let Some(&next_start) = starts.iter().find(|&&s| s > pos.utf16_offset) {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: pos.paragraph_id,
                utf16_offset: next_start,
            });
        }
        if pos.utf16_offset < total_u16 {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: pos.paragraph_id,
                utf16_offset: total_u16,
            });
        }
        if let Some(next_para) = adjacent_paragraph(index, pos.paragraph_id, true) {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: next_para,
                utf16_offset: 0,
            });
        }
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: total_u16,
        });
    }

    if let Some(&prev_start) = starts.iter().rev().find(|&&s| s < pos.utf16_offset) {
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: prev_start,
        });
    }
    if pos.utf16_offset > 0 {
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: 0,
        });
    }
    if let Some(prev_para) = adjacent_paragraph(index, pos.paragraph_id, false) {
        let prev_text = paragraph_text(part, index, prev_para, proj)?;
        let prev_end = DocumentSelection::clamp_utf16_to_valid_boundary(&prev_text, u32::MAX);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: prev_para,
            utf16_offset: prev_end,
        });
    }
    Ok(CaretPosition {
        part_id: pos.part_id.clone(),
        paragraph_id: pos.paragraph_id,
        utf16_offset: 0,
    })
}

fn step_paragraph_boundary(
    part: &OoxmlPart,
    index: &PartIndex,
    pos: &CaretPosition,
    to_end: bool,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    let text = paragraph_text(part, index, pos.paragraph_id, proj)?;
    let total_u16 = DocumentSelection::clamp_utf16_to_valid_boundary(&text, u32::MAX);
    if !to_end {
        if pos.utf16_offset > 0 {
            return Ok(CaretPosition {
                part_id: pos.part_id.clone(),
                paragraph_id: pos.paragraph_id,
                utf16_offset: 0,
            });
        }
        let target_para =
            adjacent_paragraph(index, pos.paragraph_id, false).unwrap_or(pos.paragraph_id);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: target_para,
            utf16_offset: 0,
        });
    }

    if pos.utf16_offset < total_u16 {
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: pos.paragraph_id,
            utf16_offset: total_u16,
        });
    }
    if let Some(next_para) = adjacent_paragraph(index, pos.paragraph_id, true) {
        let next_text = paragraph_text(part, index, next_para, proj)?;
        let next_end = DocumentSelection::clamp_utf16_to_valid_boundary(&next_text, u32::MAX);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: next_para,
            utf16_offset: next_end,
        });
    }
    Ok(CaretPosition {
        part_id: pos.part_id.clone(),
        paragraph_id: pos.paragraph_id,
        utf16_offset: total_u16,
    })
}

fn step_document_boundary(
    part: &OoxmlPart,
    index: &PartIndex,
    pos: &CaretPosition,
    to_end: bool,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    if !to_end {
        let first = index
            .paragraphs()
            .first()
            .copied()
            .unwrap_or(pos.paragraph_id);
        return Ok(CaretPosition {
            part_id: pos.part_id.clone(),
            paragraph_id: first,
            utf16_offset: 0,
        });
    }
    let last = index
        .paragraphs()
        .last()
        .copied()
        .unwrap_or(pos.paragraph_id);
    let last_text = paragraph_text(part, index, last, proj)?;
    let last_end = DocumentSelection::clamp_utf16_to_valid_boundary(&last_text, u32::MAX);
    Ok(CaretPosition {
        part_id: pos.part_id.clone(),
        paragraph_id: last,
        utf16_offset: last_end,
    })
}

struct StoryLineEntry<'a> {
    page_index: usize,
    para: &'a ParagraphBox,
    line: Option<&'a LineBox>,
}

fn collect_story_lines<'a>(
    layout: &'a DocumentLayout,
    part_id: &PartId,
) -> Vec<StoryLineEntry<'a>> {
    let mut entries = Vec::new();
    for (page_idx, page) in layout.pages.iter().enumerate() {
        collect_page_story_lines(page, page_idx, part_id, &mut entries);
    }
    entries
}

fn collect_page_story_lines<'a>(
    page: &'a PageLayout,
    page_index: usize,
    part_id: &PartId,
    out: &mut Vec<StoryLineEntry<'a>>,
) {
    for col in page.columns.iter() {
        collect_block_story_lines(&col.blocks, page_index, part_id, out, 0);
    }
    collect_block_story_lines(&page.footnotes, page_index, part_id, out, 0);
    collect_block_story_lines(&page.endnotes, page_index, part_id, out, 0);
    for hf in page.headers.iter().chain(page.footers.iter()) {
        collect_block_story_lines(&hf.blocks, page_index, part_id, out, 0);
    }
    for anc in page.floating_anchors.iter() {
        if let Some(drawing) = anc.drawing.as_deref() {
            collect_block_story_lines(&drawing.textbox_blocks, page_index, part_id, out, 0);
        }
    }
}

fn collect_inline_drawing_story_lines<'a>(
    para: &'a ParagraphBox,
    page_index: usize,
    part_id: &PartId,
    out: &mut Vec<StoryLineEntry<'a>>,
    depth: usize,
) {
    for line in para.lines.iter() {
        for sp in line.spacers.iter() {
            if let InlineSpacerKind::InlineDrawing(Some(drawing)) = &sp.kind {
                collect_block_story_lines(&drawing.textbox_blocks, page_index, part_id, out, depth);
            }
        }
    }
}

fn collect_block_story_lines<'a>(
    blocks: &'a [BlockBox],
    page_index: usize,
    part_id: &PartId,
    out: &mut Vec<StoryLineEntry<'a>>,
    depth: usize,
) {
    if depth > MAX_PARAGRAPH_WALK_DEPTH {
        return;
    }
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                if &p.part_id == part_id {
                    if p.lines.is_empty() {
                        out.push(StoryLineEntry {
                            page_index,
                            para: p.as_ref(),
                            line: None,
                        });
                    } else {
                        for line in p.lines.iter() {
                            out.push(StoryLineEntry {
                                page_index,
                                para: p.as_ref(),
                                line: Some(line),
                            });
                        }
                    }
                }
                collect_inline_drawing_story_lines(p, page_index, part_id, out, depth + 1);
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_block_story_lines(
                            &cell.blocks,
                            page_index,
                            part_id,
                            out,
                            depth + 1,
                        );
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn find_story_line_index(entries: &[StoryLineEntry<'_>], pos: &CaretPosition) -> Option<usize> {
    if let Some(idx) = entries.iter().position(|e| {
        e.para.paragraph_id == pos.paragraph_id
            && e.line.is_some_and(|l| {
                l.utf16_start <= pos.utf16_offset && pos.utf16_offset < l.utf16_end
            })
    }) {
        return Some(idx);
    }
    if let Some(idx) = entries.iter().rposition(|e| {
        e.para.paragraph_id == pos.paragraph_id
            && e.line.is_some_and(|l| {
                l.utf16_start <= pos.utf16_offset && pos.utf16_offset <= l.utf16_end
            })
    }) {
        return Some(idx);
    }
    entries
        .iter()
        .position(|e| e.para.paragraph_id == pos.paragraph_id)
}

const fn resolve_line_edge_to_end(direction: CaretDirection, is_rtl: bool) -> bool {
    match direction {
        CaretDirection::Start => false,
        CaretDirection::End => true,
        CaretDirection::Left => is_rtl,
        CaretDirection::Right => !is_rtl,
        CaretDirection::Up | CaretDirection::Down => false,
    }
}

fn step_line(
    ctx: CaretMoveContext<'_>,
    focus: &CaretPosition,
    direction: CaretDirection,
    is_rtl: bool,
    preferred_x_pt: &mut Option<f64>,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    match direction {
        CaretDirection::Start
        | CaretDirection::End
        | CaretDirection::Left
        | CaretDirection::Right => step_line_horizontal_edge(ctx, focus, direction, is_rtl, proj),
        CaretDirection::Up | CaretDirection::Down => {
            let up = direction == CaretDirection::Up;
            step_line_vertical(ctx, focus, up, preferred_x_pt, proj)
        }
    }
}

fn step_line_horizontal_edge(
    ctx: CaretMoveContext<'_>,
    focus: &CaretPosition,
    direction: CaretDirection,
    para_is_rtl: bool,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    let text = paragraph_text(ctx.part, ctx.index, focus.paragraph_id, proj)?;
    let total_u16 = DocumentSelection::clamp_utf16_to_valid_boundary(&text, u32::MAX);
    let line_opt = ctx.layout.and_then(|layout| {
        let lines = collect_story_lines(layout, &ctx.part.part_id);
        find_story_line_index(&lines, focus).and_then(|idx| lines[idx].line)
    });
    let effective_rtl = line_opt.map_or(para_is_rtl, |l| l.is_rtl);
    let to_end = resolve_line_edge_to_end(direction, effective_rtl);
    let raw_off = line_opt.map_or(if to_end { total_u16 } else { 0 }, |line| {
        if to_end {
            line.utf16_end
        } else {
            line.utf16_start
        }
    });
    let snapped = DocumentSelection::snap_to_grapheme(&text, raw_off, false);
    Ok(CaretPosition {
        part_id: focus.part_id.clone(),
        paragraph_id: focus.paragraph_id,
        utf16_offset: snapped,
    })
}

fn step_line_vertical(
    ctx: CaretMoveContext<'_>,
    focus: &CaretPosition,
    up: bool,
    preferred_x_pt: &mut Option<f64>,
    proj: MarkupProj<'_>,
) -> Result<CaretPosition, CommandError> {
    let Some(layout) = ctx.layout else {
        let Some(adj) = adjacent_paragraph(ctx.index, focus.paragraph_id, !up) else {
            return Ok(focus.clone());
        };
        let adj_text = paragraph_text(ctx.part, ctx.index, adj, proj)?;
        let off = DocumentSelection::snap_to_grapheme(&adj_text, focus.utf16_offset, false);
        return Ok(CaretPosition {
            part_id: focus.part_id.clone(),
            paragraph_id: adj,
            utf16_offset: off,
        });
    };

    let lines = collect_story_lines(layout, &ctx.part.part_id);
    let Some(cur_idx) = find_story_line_index(&lines, focus) else {
        return Ok(focus.clone());
    };
    let target_x = *preferred_x_pt.get_or_insert_with(|| {
        caret_at(layout, focus).map_or(lines[cur_idx].para.empty_caret_x_pt, |r| r.x_pt)
    });

    let target_idx = if up {
        if cur_idx == 0 {
            return Ok(CaretPosition {
                part_id: focus.part_id.clone(),
                paragraph_id: lines[0].para.paragraph_id,
                utf16_offset: 0,
            });
        }
        cur_idx - 1
    } else {
        if cur_idx + 1 >= lines.len() {
            let last_id = lines[cur_idx].para.paragraph_id;
            let text = paragraph_text(ctx.part, ctx.index, last_id, proj)?;
            let end_off = DocumentSelection::clamp_utf16_to_valid_boundary(&text, u32::MAX);
            return Ok(CaretPosition {
                part_id: focus.part_id.clone(),
                paragraph_id: last_id,
                utf16_offset: end_off,
            });
        }
        cur_idx + 1
    };

    let target = &lines[target_idx];
    let target_para_id = target.para.paragraph_id;
    let target_text = paragraph_text(ctx.part, ctx.index, target_para_id, proj)?;
    let Some(line) = target.line else {
        return Ok(CaretPosition {
            part_id: focus.part_id.clone(),
            paragraph_id: target_para_id,
            utf16_offset: 0,
        });
    };

    let mid_y = (line.rect.y0 + line.rect.y1) * 0.5;
    let raw_off = hit_test(
        layout,
        target.page_index,
        Point::new(target_x, mid_y),
        HitTestScope::All,
    )
    .filter(|h| h.position.part_id == ctx.part.part_id && h.position.paragraph_id == target_para_id)
    .map_or_else(
        || fallback_line_x_offset(line, target_x),
        |h| h.position.utf16_offset,
    );
    let snapped = DocumentSelection::snap_to_grapheme(&target_text, raw_off, false);
    Ok(CaretPosition {
        part_id: focus.part_id.clone(),
        paragraph_id: target_para_id,
        utf16_offset: snapped,
    })
}

fn fallback_line_x_offset(line: &LineBox, target_x: f64) -> u32 {
    if target_x <= line.rect.x0 {
        if line.is_rtl {
            line.utf16_end
        } else {
            line.utf16_start
        }
    } else if line.is_rtl {
        line.utf16_start
    } else {
        line.utf16_end
    }
}

#[cfg(test)]
mod tests;
