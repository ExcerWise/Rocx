use super::*;

impl RulerState {
    /// Extracts active page margins, paragraph indents, columns, table dividers, and tab stops at current caret.
    #[must_use]
    pub fn from_state(state: &DocumentWindowState, layout: &DocumentLayout) -> Option<Self> {
        let pkg = state.session.package();
        let theme = ThemeCatalog::from_package(pkg);
        let compat = CompatibilityProfile::from_package(pkg);
        let cascade = StyleCascade::from_package(pkg, &theme, &compat);
        Self::from_state_with_cascade(state, layout, &cascade)
    }

    /// Extracts active page margins, paragraph indents, columns, table dividers, and tab stops using a cached [`StyleCascade`].
    #[must_use]
    pub fn from_state_with_cascade(
        state: &DocumentWindowState,
        layout: &DocumentLayout,
        cascade: &StyleCascade,
    ) -> Option<Self> {
        let caret = state.session.ordered_selection().start.clone();
        let active_page = layout
            .pages
            .iter()
            .find(|p| page_contains_paragraph(p, caret.paragraph_id))
            .or_else(|| layout.pages.first())?;

        let pkg = state.session.package();
        let part = pkg.part(&caret.part_id);
        let para_elem = part.and_then(|p| find_element_by_id(&p.root, caret.paragraph_id, 0));
        let p_pr = para_elem.and_then(|p| {
            p.children
                .iter()
                .filter_map(|n| n.as_element())
                .find(|e| e.is_wml("pPr"))
        });
        let p_style_id = p_pr.and_then(|pr| {
            pr.children
                .iter()
                .filter_map(|n| n.as_element())
                .find(|e| e.is_wml("pStyle"))
                .and_then(|s| s.wml_attr("val"))
        });

        let resolved = cascade.resolve_paragraph(p_style_id, p_pr.map(|v| &**v), None);
        let cleared_tab_positions_twips = extract_cleared_tab_positions(p_pr.map(|v| &**v));

        let left_margin_pt = active_page.content_rect.x0.max(0.0);
        let right_margin_pt = (active_page.width_pt - active_page.content_rect.x1).max(0.0);
        let top_margin_pt = active_page.content_rect.y0.max(0.0);
        let bottom_margin_pt = (active_page.height_pt - active_page.content_rect.y1).max(0.0);

        let columns = extract_columns_info(active_page, pkg.main_part(), caret.paragraph_id);
        let (table_columns, table_rows) =
            extract_active_table_info(active_page, part, caret.paragraph_id);

        Some(Self {
            unit: RulerUnit::from_measurement_system(state.measurement_system),
            page_index: active_page.page_index,
            page_width_pt: active_page.width_pt,
            page_height_pt: active_page.height_pt,
            left_margin_pt,
            right_margin_pt,
            top_margin_pt,
            bottom_margin_pt,
            first_line_indent_pt: resolved.indent_first_line_pt,
            hanging_indent_pt: resolved.indent_hanging_pt,
            left_indent_pt: resolved.indent_left_pt,
            right_indent_pt: resolved.indent_right_pt,
            active_tab_alignment: RulerTabAlignment::Left,
            tab_stops: resolved.tab_stops.to_vec(),
            cleared_tab_positions_twips,
            columns,
            table_columns,
            table_rows,
        })
    }

    /// Advances `active_tab_alignment` along `Left -> Center -> Right -> Decimal -> Bar -> Left`.
    pub fn cycle_tab_alignment(&mut self) -> RulerTabAlignment {
        self.active_tab_alignment = next_ruler_tab_alignment(self.active_tab_alignment);
        self.active_tab_alignment
    }

    /// Returns a [`RulerState`] whose page dimensions and margins reflect `page_index` in `layout`.
    #[must_use]
    pub fn for_page(&self, layout: &DocumentLayout, page_index: usize) -> Self {
        if self.page_index == page_index {
            return self.clone();
        }
        let Some(page) = layout.pages.get(page_index) else {
            return self.clone();
        };
        let mut out = self.clone();
        out.page_index = page.page_index;
        out.page_width_pt = page.width_pt;
        out.page_height_pt = page.height_pt;
        out.left_margin_pt = page.content_rect.x0.max(0.0);
        out.right_margin_pt = (page.width_pt - page.content_rect.x1).max(0.0);
        out.top_margin_pt = page.content_rect.y0.max(0.0);
        out.bottom_margin_pt = (page.height_pt - page.content_rect.y1).max(0.0);
        out.table_columns = None;
        out.table_rows.clear();
        out
    }

    /// Printable width between left and right page margins in points.
    #[must_use]
    pub fn content_width_pt(&self) -> f64 {
        (self.page_width_pt - self.left_margin_pt - self.right_margin_pt).max(0.0)
    }

    /// Visual page X position in points of the active first-line indent triangle.
    #[must_use]
    pub fn first_line_marker_pt(&self) -> f64 {
        self.left_margin_pt + self.left_indent_pt + self.first_line_indent_pt
            - self.hanging_indent_pt
    }

    /// Visual page X position in points of the active left-indent block/triangle.
    #[must_use]
    pub fn left_indent_marker_pt(&self) -> f64 {
        self.left_margin_pt + self.left_indent_pt
    }

    /// Visual page X position in points of the active right-indent triangle.
    #[must_use]
    pub fn right_indent_marker_pt(&self) -> f64 {
        self.page_width_pt - self.right_margin_pt - self.right_indent_pt
    }

    /// Hit-tests `(x_from_page_left_pt, y_px)` against upper/lower indent bands on the horizontal ruler.
    #[must_use]
    pub fn hit_test_indent_handle(
        &self,
        x_from_page_left_pt: f64,
        y_px: f64,
        zoom: f64,
    ) -> Option<RulerDragHandle> {
        let tolerance_pt = 6.0 / zoom.max(MIN_ZOOM);
        let in_upper_band = y_px <= RULER_THICKNESS_PX * 0.5;
        if in_upper_band {
            if (x_from_page_left_pt - self.first_line_marker_pt()).abs() <= tolerance_pt {
                return Some(RulerDragHandle::FirstLineIndent);
            }
            return None;
        }
        if (x_from_page_left_pt - self.left_indent_marker_pt()).abs() <= tolerance_pt {
            return Some(RulerDragHandle::LeftIndent);
        }
        if (x_from_page_left_pt - self.right_indent_marker_pt()).abs() <= tolerance_pt {
            return Some(RulerDragHandle::RightIndent);
        }
        None
    }

    /// Hit-tests `(x_from_page_left_pt, y_px)` across indents, tab stops, table columns, section
    /// column dividers, and left/right page margins on the horizontal ruler.
    #[must_use]
    pub fn hit_test_horizontal_handle(
        &self,
        x_from_page_left_pt: f64,
        y_px: f64,
        zoom: f64,
    ) -> Option<RulerDragHandle> {
        if !x_from_page_left_pt.is_finite() || !y_px.is_finite() {
            return None;
        }
        let tol = 6.0 / zoom.max(MIN_ZOOM);
        if let Some(indent) = self.hit_test_indent_band_strict(x_from_page_left_pt, y_px, tol) {
            return Some(indent);
        }
        if y_px >= 9.0
            && let Some(tab) = self.hit_test_tab_stop(x_from_page_left_pt, tol)
        {
            return Some(tab);
        }
        if let Some(tbl_col) = self.hit_test_table_column_boundary(x_from_page_left_pt, y_px, tol) {
            return Some(tbl_col);
        }
        if let Some(col_div) = self.hit_test_column_boundary(x_from_page_left_pt, tol) {
            return Some(col_div);
        }
        self.hit_test_horizontal_margin(x_from_page_left_pt, y_px, tol)
    }

    /// Resolves a double-click action at `(x_from_page_left_pt, y_px)` on the horizontal ruler.
    #[must_use]
    pub fn resolve_double_click_action(
        &self,
        x_from_page_left_pt: f64,
        y_px: f64,
        zoom: f64,
        grid_spacing_pt: f64,
        snap_to_grid: bool,
        alt_bypass: bool,
    ) -> HorizontalRulerDoubleClickAction {
        if let Some(handle) = self.hit_test_horizontal_handle(x_from_page_left_pt, y_px, zoom) {
            match handle {
                RulerDragHandle::FirstLineIndent
                | RulerDragHandle::LeftIndent
                | RulerDragHandle::RightIndent => {
                    return HorizontalRulerDoubleClickAction::OpenParagraphIndents;
                }
                RulerDragHandle::LeftMargin | RulerDragHandle::RightMargin => {
                    return HorizontalRulerDoubleClickAction::OpenPageSetup;
                }
                RulerDragHandle::TabStop { index } => {
                    if let Some(stop) = self.tab_stops.get(index) {
                        return HorizontalRulerDoubleClickAction::OpenTabsAt {
                            position_pt: stop.position_pt,
                        };
                    }
                }
                RulerDragHandle::ColumnBoundary { .. }
                | RulerDragHandle::TableColumnBoundary { .. } => {
                    return HorizontalRulerDoubleClickAction::OpenPageSetup;
                }
                RulerDragHandle::TopMargin
                | RulerDragHandle::BottomMargin
                | RulerDragHandle::TableRowBoundary { .. } => {
                    return HorizontalRulerDoubleClickAction::OpenPageSetup;
                }
            }
        }
        let printable_end = self.page_width_pt - self.right_margin_pt;
        if x_from_page_left_pt < self.left_margin_pt || x_from_page_left_pt > printable_end {
            return HorizontalRulerDoubleClickAction::OpenPageSetup;
        }
        let snapped_x = self.snap_pointer_x_for_grid(
            x_from_page_left_pt,
            grid_spacing_pt,
            snap_to_grid,
            alt_bypass,
        );
        let rel_pt = (snapped_x - self.left_margin_pt)
            .clamp(0.0, (printable_end - self.left_margin_pt).max(0.0));
        HorizontalRulerDoubleClickAction::OpenTabsAt {
            position_pt: rel_pt,
        }
    }

    pub(super) fn hit_test_indent_band_strict(
        &self,
        x_pt: f64,
        y_px: f64,
        tol: f64,
    ) -> Option<RulerDragHandle> {
        if y_px <= 9.0 && (x_pt - self.first_line_marker_pt()).abs() <= tol {
            return Some(RulerDragHandle::FirstLineIndent);
        }
        if y_px >= 13.0 {
            if (x_pt - self.left_indent_marker_pt()).abs() <= tol {
                return Some(RulerDragHandle::LeftIndent);
            }
            if (x_pt - self.right_indent_marker_pt()).abs() <= tol {
                return Some(RulerDragHandle::RightIndent);
            }
        }
        None
    }

    pub(super) fn hit_test_tab_stop(&self, x_pt: f64, tol: f64) -> Option<RulerDragHandle> {
        let mut best: Option<(usize, f64)> = None;
        for (idx, stop) in self.tab_stops.iter().enumerate() {
            if stop.alignment == TabStopAlignment::Clear {
                continue;
            }
            let stop_x = self.left_margin_pt + stop.position_pt;
            let dist = (x_pt - stop_x).abs();
            if dist <= tol && best.is_none_or(|(_, d)| dist < d) {
                best = Some((idx, dist));
            }
        }
        best.map(|(index, _)| RulerDragHandle::TabStop { index })
    }

    pub(super) fn hit_test_table_column_boundary(
        &self,
        x_pt: f64,
        y_px: f64,
        tol: f64,
    ) -> Option<RulerDragHandle> {
        let tbl = self.table_columns.as_ref()?;
        let right_margin_x = self.page_width_pt - self.right_margin_pt;
        let mut x = tbl.left_pt;
        let mut best: Option<(usize, f64)> = None;
        for (col_index, &w) in tbl.col_widths_pt.iter().enumerate() {
            x += w;
            let is_last_on_margin =
                col_index + 1 == tbl.col_widths_pt.len() && (x - right_margin_x).abs() <= 1.0;
            if is_last_on_margin && (y_px < 6.0 || x_pt > x + 0.5) {
                continue;
            }
            let dist = (x_pt - x).abs();
            if dist <= tol && best.is_none_or(|(_, d)| dist < d) {
                best = Some((col_index, dist));
            }
        }
        best.map(|(col_index, _)| RulerDragHandle::TableColumnBoundary {
            table_id: tbl.table_id,
            col_index,
        })
    }

    pub(super) fn hit_test_column_boundary(&self, x_pt: f64, tol: f64) -> Option<RulerDragHandle> {
        let info = self.columns.as_ref()?;
        if info.cols.len() < 2 {
            return None;
        }
        let mut best: Option<(usize, f64)> = None;
        for (idx, pair) in info.cols.windows(2).enumerate() {
            let gap_start = pair[0].x1_pt.min(pair[1].x0_pt);
            let gap_end = pair[0].x1_pt.max(pair[1].x0_pt);
            if x_pt >= gap_start - tol && x_pt <= gap_end + tol {
                let dist = (x_pt - (gap_start + gap_end) * 0.5).abs();
                if best.is_none_or(|(_, d)| dist < d) {
                    best = Some((idx, dist));
                }
            }
        }
        best.map(|(col_index, _)| RulerDragHandle::ColumnBoundary { col_index })
    }

    pub(super) fn hit_test_horizontal_margin(
        &self,
        x_pt: f64,
        y_px: f64,
        tol: f64,
    ) -> Option<RulerDragHandle> {
        let left_dist = (x_pt - self.left_margin_pt).abs();
        let left_indent_shares_edge =
            (self.left_indent_marker_pt() - self.left_margin_pt).abs() <= tol;
        if left_dist <= tol
            && (!left_indent_shares_edge
                || (y_px > 9.0 && y_px < 13.0)
                || x_pt < self.left_margin_pt - 0.5)
        {
            return Some(RulerDragHandle::LeftMargin);
        }
        let right_edge = self.page_width_pt - self.right_margin_pt;
        let right_dist = (x_pt - right_edge).abs();
        let right_indent_shares_edge = (self.right_indent_marker_pt() - right_edge).abs() <= tol;
        if right_dist <= tol
            && (!right_indent_shares_edge || y_px < 13.0 || x_pt > right_edge + 0.5)
        {
            return Some(RulerDragHandle::RightMargin);
        }
        None
    }

    /// Hit-tests `y_from_page_top_pt` against table row boundaries and top/bottom page margins on the vertical ruler.
    #[must_use]
    pub fn hit_test_vertical_handle(
        &self,
        y_from_page_top_pt: f64,
        zoom: f64,
    ) -> Option<RulerDragHandle> {
        if !y_from_page_top_pt.is_finite() {
            return None;
        }
        let tol = 6.0 / zoom.max(MIN_ZOOM);
        let mut best_row: Option<(NodeId, f64)> = None;
        for row in &self.table_rows {
            let dist = (y_from_page_top_pt - row.bottom_pt).abs();
            if dist <= tol && best_row.is_none_or(|(_, d)| dist < d) {
                best_row = Some((row.row_id, dist));
            }
        }
        if let Some((row_id, _)) = best_row {
            return Some(RulerDragHandle::TableRowBoundary { row_id });
        }
        if (y_from_page_top_pt - self.top_margin_pt).abs() <= tol {
            return Some(RulerDragHandle::TopMargin);
        }
        let bottom_edge = self.page_height_pt - self.bottom_margin_pt;
        if (y_from_page_top_pt - bottom_edge).abs() <= tol {
            return Some(RulerDragHandle::BottomMargin);
        }
        None
    }

    /// Snaps a page-relative horizontal ruler pointer coordinate (`x_from_page_left_pt`) to the
    /// active content-area grid when `enabled` is `true` and `alt_bypass` is `false`.
    #[must_use]
    pub fn snap_pointer_x_for_grid(
        &self,
        x_from_page_left_pt: f64,
        grid_spacing_pt: f64,
        enabled: bool,
        alt_bypass: bool,
    ) -> f64 {
        if !enabled || alt_bypass || !x_from_page_left_pt.is_finite() {
            return x_from_page_left_pt;
        }
        let rel = x_from_page_left_pt - self.left_margin_pt;
        let snapped = self.left_margin_pt + snap_pt_to_grid(rel, grid_spacing_pt, true, false);
        let printable_end = (self.page_width_pt - self.right_margin_pt).max(self.left_margin_pt);
        if x_from_page_left_pt >= self.left_margin_pt && x_from_page_left_pt <= printable_end {
            snapped.clamp(self.left_margin_pt, printable_end)
        } else {
            snapped
        }
    }

    /// Snaps a horizontal pointer coordinate according to `handle` (`LeftMargin`/`RightMargin` snap
    /// relative to the page edge; content handles snap relative to `left_margin_pt`).
    #[must_use]
    pub fn snap_pointer_x_for_handle(
        &self,
        handle: RulerDragHandle,
        x_from_page_left_pt: f64,
        grid_spacing_pt: f64,
        enabled: bool,
        alt_bypass: bool,
    ) -> f64 {
        if !enabled || alt_bypass || !x_from_page_left_pt.is_finite() {
            return x_from_page_left_pt;
        }
        match handle {
            RulerDragHandle::LeftMargin | RulerDragHandle::RightMargin => {
                let snapped = snap_pt_to_grid(x_from_page_left_pt, grid_spacing_pt, true, false);
                safe_clamp_f64(snapped, 0.0, self.page_width_pt, x_from_page_left_pt)
            }
            _ => self.snap_pointer_x_for_grid(
                x_from_page_left_pt,
                grid_spacing_pt,
                enabled,
                alt_bypass,
            ),
        }
    }

    /// Snaps a vertical pointer coordinate according to `handle` (`TopMargin`/`BottomMargin` snap
    /// relative to page top; table row boundaries snap relative to `top_margin_pt`).
    #[must_use]
    pub fn snap_pointer_y_for_handle(
        &self,
        handle: RulerDragHandle,
        y_from_page_top_pt: f64,
        grid_spacing_pt: f64,
        enabled: bool,
        alt_bypass: bool,
    ) -> f64 {
        if !enabled || alt_bypass || !y_from_page_top_pt.is_finite() {
            return y_from_page_top_pt;
        }
        match handle {
            RulerDragHandle::TopMargin | RulerDragHandle::BottomMargin => {
                let snapped = snap_pt_to_grid(y_from_page_top_pt, grid_spacing_pt, true, false);
                safe_clamp_f64(snapped, 0.0, self.page_height_pt, y_from_page_top_pt)
            }
            RulerDragHandle::TableRowBoundary { .. } => {
                let rel = y_from_page_top_pt - self.top_margin_pt;
                let snapped =
                    self.top_margin_pt + snap_pt_to_grid(rel, grid_spacing_pt, true, false);
                let body_end =
                    (self.page_height_pt - self.bottom_margin_pt).max(self.top_margin_pt);
                safe_clamp_f64(snapped, self.top_margin_pt, body_end, y_from_page_top_pt)
            }
            _ => y_from_page_top_pt,
        }
    }

    pub(super) fn clamped_left_margin_pt(&self, x_pt: f64) -> f64 {
        let max_left = (self.page_width_pt - self.right_margin_pt - RULER_MIN_BODY_DIM_PT).max(0.0);
        safe_clamp_f64(x_pt, 0.0, max_left, self.left_margin_pt)
    }

    pub(super) fn clamped_right_margin_pt(&self, x_pt: f64) -> f64 {
        let max_right = (self.page_width_pt - self.left_margin_pt - RULER_MIN_BODY_DIM_PT).max(0.0);
        safe_clamp_f64(
            self.page_width_pt - x_pt,
            0.0,
            max_right,
            self.right_margin_pt,
        )
    }

    pub(super) fn clamped_top_margin_pt(&self, y_pt: f64) -> f64 {
        let max_top =
            (self.page_height_pt - self.bottom_margin_pt - RULER_MIN_BODY_DIM_PT).max(0.0);
        safe_clamp_f64(y_pt, 0.0, max_top, self.top_margin_pt)
    }

    pub(super) fn clamped_bottom_margin_pt(&self, y_pt: f64) -> f64 {
        let max_bottom =
            (self.page_height_pt - self.top_margin_pt - RULER_MIN_BODY_DIM_PT).max(0.0);
        safe_clamp_f64(
            self.page_height_pt - y_pt,
            0.0,
            max_bottom,
            self.bottom_margin_pt,
        )
    }

    pub(super) fn compute_column_drag_widths(
        &self,
        col_index: usize,
        x_pt: f64,
    ) -> Option<(f64, f64, f64)> {
        let info = self.columns.as_ref()?;
        let left_col = info.cols.get(col_index)?;
        let right_col = info.cols.get(col_index + 1)?;
        let gap = (right_col.x0_pt - left_col.x1_pt).max(0.0);
        let combined = ((right_col.x1_pt - left_col.x0_pt) - gap).max(2.0);
        let min_w = RULER_MIN_COLUMN_WIDTH_PT.min(combined * 0.5);
        let new_left = safe_clamp_f64(
            x_pt - gap * 0.5 - left_col.x0_pt,
            min_w,
            combined - min_w,
            (left_col.x1_pt - left_col.x0_pt).clamp(min_w, combined - min_w),
        );
        let divider_center_pt = left_col.x0_pt + new_left + gap * 0.5;
        Some((
            new_left,
            (combined - new_left).max(min_w),
            divider_center_pt,
        ))
    }

    pub(super) fn compute_table_col_drag(&self, col_index: usize, x_pt: f64) -> Option<(f64, f64)> {
        let tbl = self.table_columns.as_ref()?;
        if col_index >= tbl.col_widths_pt.len() {
            return None;
        }
        let col_left = tbl.left_pt + tbl.col_widths_pt[..col_index].iter().sum::<f64>();
        if col_index + 1 < tbl.col_widths_pt.len() {
            let combined =
                (tbl.col_widths_pt[col_index] + tbl.col_widths_pt[col_index + 1]).max(2.0);
            let min_w = RULER_MIN_TABLE_COL_WIDTH_PT.min(combined * 0.5);
            let new_w = safe_clamp_f64(
                x_pt - col_left,
                min_w,
                combined - min_w,
                tbl.col_widths_pt[col_index],
            );
            Some((new_w, col_left + new_w))
        } else {
            let max_w = (self.page_width_pt - col_left).max(RULER_MIN_TABLE_COL_WIDTH_PT);
            let new_w = safe_clamp_f64(
                x_pt - col_left,
                RULER_MIN_TABLE_COL_WIDTH_PT,
                max_w,
                tbl.col_widths_pt[col_index],
            );
            Some((new_w, col_left + new_w))
        }
    }

    pub(super) fn compute_table_row_drag(&self, row_id: NodeId, y_pt: f64) -> Option<(f64, f64)> {
        let row = self.table_rows.iter().find(|r| r.row_id == row_id)?;
        let max_h = (self.page_height_pt - self.bottom_margin_pt - row.top_pt)
            .clamp(RULER_MIN_TABLE_ROW_HEIGHT_PT, 1584.0);
        let cur_h = (row.bottom_pt - row.top_pt).max(RULER_MIN_TABLE_ROW_HEIGHT_PT);
        let new_h = safe_clamp_f64(
            y_pt - row.top_pt,
            RULER_MIN_TABLE_ROW_HEIGHT_PT,
            max_h,
            cur_h,
        );
        Some((new_h, row.top_pt + new_h))
    }

    /// Computes live drag readout offset (in points) for horizontal pointer X.
    #[must_use]
    pub fn drag_offset_for_pointer(
        &self,
        handle: RulerDragHandle,
        x_from_page_left_pt: f64,
    ) -> f64 {
        let max_offset = self.content_width_pt();
        match handle {
            RulerDragHandle::RightIndent => safe_clamp_f64(
                self.page_width_pt - self.right_margin_pt - x_from_page_left_pt,
                0.0,
                max_offset,
                self.right_indent_pt,
            ),
            RulerDragHandle::FirstLineIndent
            | RulerDragHandle::LeftIndent
            | RulerDragHandle::TabStop { .. } => safe_clamp_f64(
                x_from_page_left_pt - self.left_margin_pt,
                0.0,
                max_offset,
                0.0,
            ),
            RulerDragHandle::LeftMargin => self.clamped_left_margin_pt(x_from_page_left_pt),
            RulerDragHandle::RightMargin => self.clamped_right_margin_pt(x_from_page_left_pt),
            RulerDragHandle::ColumnBoundary { col_index } => self
                .compute_column_drag_widths(col_index, x_from_page_left_pt)
                .map_or(0.0, |(w, _, _)| w),
            RulerDragHandle::TableColumnBoundary { col_index, .. } => self
                .compute_table_col_drag(col_index, x_from_page_left_pt)
                .map_or(0.0, |(w, _)| w),
            RulerDragHandle::TopMargin
            | RulerDragHandle::BottomMargin
            | RulerDragHandle::TableRowBoundary { .. } => 0.0,
        }
    }

    /// Computes live page-relative X coordinate (in points) of a dragged horizontal handle.
    #[must_use]
    pub fn drag_page_pos_for_pointer(
        &self,
        handle: RulerDragHandle,
        x_from_page_left_pt: f64,
    ) -> f64 {
        let offset = self.drag_offset_for_pointer(handle, x_from_page_left_pt);
        match handle {
            RulerDragHandle::RightIndent => self.page_width_pt - self.right_margin_pt - offset,
            RulerDragHandle::FirstLineIndent
            | RulerDragHandle::LeftIndent
            | RulerDragHandle::TabStop { .. } => self.left_margin_pt + offset,
            RulerDragHandle::LeftMargin => offset,
            RulerDragHandle::RightMargin => self.page_width_pt - offset,
            RulerDragHandle::ColumnBoundary { col_index } => self
                .compute_column_drag_widths(col_index, x_from_page_left_pt)
                .map_or(x_from_page_left_pt, |(_, _, center)| center),
            RulerDragHandle::TableColumnBoundary { col_index, .. } => self
                .compute_table_col_drag(col_index, x_from_page_left_pt)
                .map_or(x_from_page_left_pt, |(_, edge)| edge),
            RulerDragHandle::TopMargin
            | RulerDragHandle::BottomMargin
            | RulerDragHandle::TableRowBoundary { .. } => x_from_page_left_pt,
        }
    }

    /// Computes live drag readout offset (in points) for vertical pointer Y.
    #[must_use]
    pub fn drag_offset_for_vertical_pointer(
        &self,
        handle: RulerDragHandle,
        y_from_page_top_pt: f64,
    ) -> f64 {
        match handle {
            RulerDragHandle::TopMargin => self.clamped_top_margin_pt(y_from_page_top_pt),
            RulerDragHandle::BottomMargin => self.clamped_bottom_margin_pt(y_from_page_top_pt),
            RulerDragHandle::TableRowBoundary { row_id } => self
                .compute_table_row_drag(row_id, y_from_page_top_pt)
                .map_or(0.0, |(h, _)| h),
            _ => 0.0,
        }
    }

    /// Computes live page-relative Y coordinate (in points) of a dragged vertical handle.
    #[must_use]
    pub fn drag_page_pos_for_vertical_pointer(
        &self,
        handle: RulerDragHandle,
        y_from_page_top_pt: f64,
    ) -> f64 {
        match handle {
            RulerDragHandle::TopMargin => self.clamped_top_margin_pt(y_from_page_top_pt),
            RulerDragHandle::BottomMargin => {
                self.page_height_pt - self.clamped_bottom_margin_pt(y_from_page_top_pt)
            }
            RulerDragHandle::TableRowBoundary { row_id } => self
                .compute_table_row_drag(row_id, y_from_page_top_pt)
                .map_or(y_from_page_top_pt, |(_, bottom)| bottom),
            _ => y_from_page_top_pt,
        }
    }

    /// Computes command JSON for `paragraph.indent` when releasing an indent drag at `x_from_page_left_pt`.
    #[must_use]
    pub fn indent_command_for_drag(
        &self,
        handle: RulerDragHandle,
        x_from_page_left_pt: f64,
    ) -> serde_json::Value {
        let max_x = (self.page_width_pt - self.right_margin_pt).max(self.left_margin_pt);
        let clamped_x = safe_clamp_f64(
            x_from_page_left_pt,
            self.left_margin_pt,
            max_x,
            self.left_margin_pt,
        );
        match handle {
            RulerDragHandle::LeftIndent => {
                let left_twips = ((clamped_x - self.left_margin_pt) * 20.0).round() as i64;
                json!({ "leftTwips": left_twips.clamp(0, 31_680) })
            }
            RulerDragHandle::FirstLineIndent => {
                let delta_pt = clamped_x - self.left_indent_marker_pt();
                if delta_pt >= 0.0 {
                    let twips = (delta_pt * 20.0).round() as i64;
                    json!({ "firstLineTwips": twips.clamp(0, 31_680) })
                } else {
                    let twips = ((-delta_pt) * 20.0).round() as i64;
                    json!({ "hangingTwips": twips.clamp(0, 31_680) })
                }
            }
            RulerDragHandle::RightIndent => {
                let right_twips = ((max_x - clamped_x) * 20.0).round() as i64;
                json!({ "rightTwips": right_twips.clamp(0, 31_680) })
            }
            _ => json!({}),
        }
    }

    /// Builds a `section.margins` command JSON payload for a margin drag release.
    #[must_use]
    pub fn margin_command_for_drag(
        &self,
        handle: RulerDragHandle,
        pointer_pt: f64,
    ) -> Option<serde_json::Value> {
        let to_twips = |pt: f64| -> i64 { ((pt * 20.0).round() as i64).clamp(0, 31_680) };
        match handle {
            RulerDragHandle::LeftMargin => {
                Some(json!({ "leftTwips": to_twips(self.clamped_left_margin_pt(pointer_pt)) }))
            }
            RulerDragHandle::RightMargin => {
                Some(json!({ "rightTwips": to_twips(self.clamped_right_margin_pt(pointer_pt)) }))
            }
            RulerDragHandle::TopMargin => {
                Some(json!({ "topTwips": to_twips(self.clamped_top_margin_pt(pointer_pt)) }))
            }
            RulerDragHandle::BottomMargin => {
                Some(json!({ "bottomTwips": to_twips(self.clamped_bottom_margin_pt(pointer_pt)) }))
            }
            _ => None,
        }
    }
}
