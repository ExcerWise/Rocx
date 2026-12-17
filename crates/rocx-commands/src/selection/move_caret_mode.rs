use super::{
    CaretDirection, CaretMoveContext, CaretMoveUnit, CaretPosition, CaretRect, CommandError,
    DocumentLayout, DocumentSelection, HitTestResult, HitTestScope, MarkupFilter, MarkupProj,
    MarkupViewMode, NodeId, OoxmlPart, OrderedSelection, PartId, PartIndex, Point, SelectionExtras,
    SelectionRect, StoryScope, UnicodeSegmentation, caret_at, find_element_in_part, hit_test,
    normalize_endpoint, paragraph_is_rtl, project_paragraph_text_in_part, resolve_logical_forward,
    selection_rects, step_char, step_document_boundary, step_line, step_paragraph_boundary,
    step_word,
};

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

    pub(super) fn extras_mut(&mut self) -> &mut SelectionExtras {
        self.extras
            .get_or_insert_with(|| Box::new(SelectionExtras::default()))
    }

    pub(super) fn prune_empty_extras(&mut self) {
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
