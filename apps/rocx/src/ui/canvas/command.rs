use super::*;

impl RulerState {
    /// Builds a `section.columns` command JSON payload for dragging column gap `col_index`.
    #[must_use]
    pub fn column_command_for_drag(
        &self,
        col_index: usize,
        x_from_page_left_pt: f64,
    ) -> Option<serde_json::Value> {
        let info = self.columns.as_ref()?;
        let n = info.cols.len();
        if n < 2 || col_index + 1 >= n {
            return None;
        }
        let (new_left_pt, new_right_pt, _) =
            self.compute_column_drag_widths(col_index, x_from_page_left_pt)?;
        let mut widths_twips: Vec<i64> = info
            .cols
            .iter()
            .map(|c| (((c.x1_pt - c.x0_pt) * 20.0).round() as i64).clamp(1, 63_360))
            .collect();
        let pair_total_twips = (widths_twips[col_index] + widths_twips[col_index + 1]).max(2);
        let new_left_twips =
            ((new_left_pt * 20.0).round() as i64).clamp(1, (pair_total_twips - 1).max(1));
        let new_right_twips = (pair_total_twips - new_left_twips).clamp(1, 63_360);
        let _ = new_right_pt;
        widths_twips[col_index] = new_left_twips;
        widths_twips[col_index + 1] = new_right_twips;

        let spaces_twips: Vec<i64> = info
            .cols
            .windows(2)
            .map(|pair| {
                let gap = (pair[1].x0_pt - pair[0].x1_pt).max(0.0);
                ((gap * 20.0).round() as i64).clamp(0, 31_680)
            })
            .collect();

        let cols_json: Vec<serde_json::Value> = if info.bidi {
            (0..n)
                .rev()
                .map(|vis_idx| {
                    let mut entry = json!({ "widthTwips": widths_twips[vis_idx] });
                    if vis_idx > 0
                        && let Some(obj) = entry.as_object_mut()
                    {
                        obj.insert("spaceTwips".to_owned(), json!(spaces_twips[vis_idx - 1]));
                    }
                    entry
                })
                .collect()
        } else {
            (0..n)
                .map(|vis_idx| {
                    let mut entry = json!({ "widthTwips": widths_twips[vis_idx] });
                    if vis_idx + 1 < n
                        && let Some(obj) = entry.as_object_mut()
                    {
                        obj.insert("spaceTwips".to_owned(), json!(spaces_twips[vis_idx]));
                    }
                    entry
                })
                .collect()
        };

        let default_space_twips = ((info.default_space_pt * 20.0).round() as i64).clamp(0, 31_680);
        Some(json!({
            "count": n,
            "spaceTwips": default_space_twips,
            "equalWidth": false,
            "separator": info.separator,
            "cols": cols_json,
        }))
    }

    /// Builds a `table.columnWidths` command JSON payload for dragging table column edge `col_index`.
    #[must_use]
    pub fn table_column_command_for_drag(
        &self,
        table_id: NodeId,
        col_index: usize,
        x_from_page_left_pt: f64,
    ) -> Option<serde_json::Value> {
        let tbl = self.table_columns.as_ref()?;
        if tbl.table_id != table_id || col_index >= tbl.col_widths_pt.len() {
            return None;
        }
        let (new_w_pt, _) = self.compute_table_col_drag(col_index, x_from_page_left_pt)?;
        let mut widths_twips: Vec<i64> = tbl
            .col_widths_pt
            .iter()
            .map(|&w| ((w * 20.0).round() as i64).clamp(1, 63_360))
            .collect();
        if col_index + 1 < widths_twips.len() {
            let combined = (widths_twips[col_index] + widths_twips[col_index + 1]).max(2);
            let min_twips = 360_i64.min(combined / 2).max(1);
            let next_i = ((new_w_pt * 20.0).round() as i64)
                .clamp(min_twips, (combined - min_twips).max(min_twips));
            widths_twips[col_index] = next_i;
            widths_twips[col_index + 1] = (combined - next_i).clamp(1, 63_360);
        } else {
            widths_twips[col_index] = ((new_w_pt * 20.0).round() as i64).clamp(360, 63_360);
        }
        Some(json!({
            "tableId": table_id.0,
            "widthsTwips": widths_twips,
        }))
    }

    /// Builds a `table.rowHeight` command JSON payload (`rule: "exact"`, `>= 12 pt`) for row `row_id`.
    #[must_use]
    pub fn table_row_command_for_drag(
        &self,
        row_id: NodeId,
        y_from_page_top_pt: f64,
    ) -> Option<serde_json::Value> {
        let (new_h_pt, _) = self.compute_table_row_drag(row_id, y_from_page_top_pt)?;
        let height_twips = ((new_h_pt * 20.0).round() as i64).clamp(240, 31_680);
        Some(json!({
            "rowId": row_id.0,
            "heightTwips": height_twips,
            "rule": "exact",
        }))
    }

    /// Builds a `paragraph.tabs` payload that removes the tab stop at `index`.
    #[must_use]
    pub fn clear_tab_stop_command(&self, index: usize) -> Option<serde_json::Value> {
        let mut active: Vec<&ResolvedTabStop> = Vec::new();
        for (idx, stop) in self.tab_stops.iter().enumerate() {
            if stop.alignment == TabStopAlignment::Clear || idx == index {
                continue;
            }
            active.push(stop);
        }
        if index >= self.tab_stops.len() {
            return None;
        }
        let mut clear_twips: BTreeSet<i64> = self
            .cleared_tab_positions_twips
            .iter()
            .map(|&p| i64::from(p))
            .collect();
        let mut stops_json = Vec::with_capacity(active.len());
        for stop in active {
            let pos = (stop.position_pt * 20.0).round() as i64;
            clear_twips.insert(pos);
            stops_json.push(serde_json::json!({
                "positionTwips": pos,
                "alignment": tab_alignment_wire(stop.alignment),
                "leader": tab_leader_wire(stop.leader),
            }));
        }
        let in_force: Vec<i64> = clear_twips.into_iter().collect();
        Some(serde_json::json!({
            "stops": stops_json,
            "inForcePositionsTwips": in_force,
        }))
    }

    /// Builds a `format.tabs` / `paragraph.tabs` command JSON payload when clicking horizontal ruler at `x_from_page_left_pt`.
    #[must_use]
    pub fn tab_command_for_ruler_click(
        &self,
        x_from_page_left_pt: f64,
    ) -> Option<serde_json::Value> {
        let printable_end = self.page_width_pt - self.right_margin_pt;
        if !x_from_page_left_pt.is_finite()
            || x_from_page_left_pt < self.left_margin_pt
            || x_from_page_left_pt > printable_end
        {
            return None;
        }
        let rel_pt = x_from_page_left_pt - self.left_margin_pt;
        let target_twips = (rel_pt * 20.0).round() as i64;
        if !(0..=31_680).contains(&target_twips) {
            return None;
        }

        let toggle_tolerance_twips = 120_i64;
        let mut next_stops: Vec<(i64, &'static str, &'static str)> = Vec::new();
        let mut clear_twips: BTreeSet<i64> = self
            .cleared_tab_positions_twips
            .iter()
            .map(|&p| i64::from(p))
            .collect();
        let mut toggled_existing = false;

        for stop in &self.tab_stops {
            let pos_twips = (stop.position_pt * 20.0).round() as i64;
            if stop.alignment == TabStopAlignment::Clear {
                clear_twips.insert(pos_twips);
                continue;
            }
            if !toggled_existing && (pos_twips - target_twips).abs() <= toggle_tolerance_twips {
                toggled_existing = true;
                clear_twips.insert(pos_twips);
                continue;
            }
            next_stops.push((
                pos_twips,
                tab_alignment_wire(stop.alignment),
                tab_leader_wire(stop.leader),
            ));
        }

        if !toggled_existing {
            clear_twips.remove(&target_twips);
            next_stops.push((
                target_twips,
                ruler_tab_alignment_wire(self.active_tab_alignment),
                "none",
            ));
        }
        build_tabs_json_payload(next_stops, clear_twips)
    }

    /// Builds a `paragraph.tabs` command JSON payload when dragging or pulling off `tab_stops[index]`.
    #[must_use]
    pub fn tab_command_for_drag(
        &self,
        index: usize,
        x_from_page_left_pt: f64,
        delete: bool,
    ) -> Option<serde_json::Value> {
        let dragged = self.tab_stops.get(index)?;
        if dragged.alignment == TabStopAlignment::Clear {
            return None;
        }
        let printable_end = (self.page_width_pt - self.right_margin_pt).max(self.left_margin_pt);
        let clamped_x = safe_clamp_f64(
            x_from_page_left_pt,
            self.left_margin_pt,
            printable_end,
            self.left_margin_pt + dragged.position_pt,
        );
        let target_twips =
            (((clamped_x - self.left_margin_pt) * 20.0).round() as i64).clamp(0, 31_680);

        let mut next_stops: Vec<(i64, &'static str, &'static str)> = Vec::new();
        let mut clear_twips: BTreeSet<i64> = self
            .cleared_tab_positions_twips
            .iter()
            .map(|&p| i64::from(p))
            .collect();

        for (i, stop) in self.tab_stops.iter().enumerate() {
            let pos_twips = (stop.position_pt * 20.0).round() as i64;
            if stop.alignment == TabStopAlignment::Clear {
                clear_twips.insert(pos_twips);
                continue;
            }
            if i == index {
                if delete {
                    clear_twips.insert(pos_twips);
                } else {
                    if pos_twips != target_twips {
                        clear_twips.insert(pos_twips);
                    }
                    clear_twips.remove(&target_twips);
                    next_stops.push((
                        target_twips,
                        tab_alignment_wire(stop.alignment),
                        tab_leader_wire(stop.leader),
                    ));
                }
            } else {
                next_stops.push((
                    pos_twips,
                    tab_alignment_wire(stop.alignment),
                    tab_leader_wire(stop.leader),
                ));
            }
        }
        build_tabs_json_payload(next_stops, clear_twips)
    }

    /// Resolves `(command_id, params)` for any active [`RulerDragState`] on release.
    #[must_use]
    pub fn command_for_drag(
        &self,
        drag: &RulerDragState,
        pointer_coord_pt: f64,
    ) -> Option<(&'static str, serde_json::Value)> {
        match drag.handle {
            RulerDragHandle::FirstLineIndent
            | RulerDragHandle::LeftIndent
            | RulerDragHandle::RightIndent => Some((
                "paragraph.indent",
                self.indent_command_for_drag(drag.handle, pointer_coord_pt),
            )),
            RulerDragHandle::LeftMargin
            | RulerDragHandle::RightMargin
            | RulerDragHandle::TopMargin
            | RulerDragHandle::BottomMargin => self
                .margin_command_for_drag(drag.handle, pointer_coord_pt)
                .map(|p| ("section.margins", p)),
            RulerDragHandle::ColumnBoundary { col_index } => self
                .column_command_for_drag(col_index, pointer_coord_pt)
                .map(|p| ("section.columns", p)),
            RulerDragHandle::TableColumnBoundary {
                table_id,
                col_index,
            } => self
                .table_column_command_for_drag(table_id, col_index, pointer_coord_pt)
                .map(|p| ("table.columnWidths", p)),
            RulerDragHandle::TableRowBoundary { row_id } => self
                .table_row_command_for_drag(row_id, pointer_coord_pt)
                .map(|p| ("table.rowHeight", p)),
            RulerDragHandle::TabStop { index } => self
                .tab_command_for_drag(index, pointer_coord_pt, drag.is_pull_off_delete())
                .map(|p| ("paragraph.tabs", p)),
        }
    }

    /// Builds a [`RulerDragGuide`] for rendering dashed drag guide lines & readout tooltips over the active page.
    #[must_use]
    pub fn drag_guide_for_state(&self, drag: RulerDragState) -> RulerDragGuide {
        let axis = if drag.handle.is_vertical() {
            RulerGuideAxis::Horizontal
        } else {
            RulerGuideAxis::Vertical
        };
        let value = drag.current_offset_pt / self.unit.points_per_major_unit();
        let readout = SharedString::from(format!("{value:.2} {}", self.unit.suffix()));
        RulerDragGuide {
            page_index: self.page_index,
            axis,
            pos_pt: drag.current_page_pos_pt,
            readout,
            is_pull_off_delete: drag.is_pull_off_delete(),
        }
    }
}
