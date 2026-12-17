use super::*;

impl TablePropertiesDialogState {
    /// Returns the default table/column width unit (`cm` for Metric, `in` for Imperial).
    #[must_use]
    pub const fn unit(&self) -> LengthUnit {
        self.measurement_system.default_length_unit()
    }

    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self::from_session_with_system(session, MeasurementSystem::from_locale(session.locale()))
    }

    #[must_use]
    pub fn from_session_with_system(
        session: &EditorSession,
        measurement_system: MeasurementSystem,
    ) -> Self {
        let unit = measurement_system.default_length_unit();
        let zero_len = format_length(0.0, unit);
        let side_mar = format_length(108.0 / TWIPS_PER_PT, unit);
        let row_h_def = format_length(400.0 / TWIPS_PER_PT, unit);
        let col_w_def = format_length(2400.0 / TWIPS_PER_PT, unit);
        let dist_lr = format_length(180.0 / TWIPS_PER_PT, unit);
        let mut out = Self {
            table_width_pt_text: format_length(468.0, unit),
            table_indent_pt_text: zero_len.clone(),
            def_mar_top_text: zero_len.clone(),
            def_mar_left_text: side_mar.clone(),
            def_mar_bottom_text: zero_len.clone(),
            def_mar_right_text: side_mar.clone(),
            cell_spacing_text: zero_len.clone(),
            row_height_text: row_h_def,
            col_width_text: col_w_def.clone(),
            cell_width_text: col_w_def,
            cell_mar_top_text: zero_len.clone(),
            cell_mar_left_text: side_mar.clone(),
            cell_mar_bottom_text: zero_len.clone(),
            cell_mar_right_text: side_mar,
            pos_x_text: zero_len.clone(),
            pos_y_text: zero_len.clone(),
            pos_dist_top_text: zero_len.clone(),
            pos_dist_left_text: dist_lr.clone(),
            pos_dist_bottom_text: zero_len,
            pos_dist_right_text: dist_lr,
            measurement_system,
            ..Self::default()
        };
        let ordered = session.ordered_selection();
        let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
            return out;
        };
        let Some((tbl, cell)) =
            find_enclosing_table_and_cell(&part.root, ordered.start.paragraph_id)
        else {
            return out;
        };
        out.has_table = true;
        out.table_id = Some(tbl.id.0);
        if let Some(tbl_pr) = find_wml_child(tbl, "tblPr") {
            hydrate_table_pr_advanced(tbl_pr, unit, &mut out);
        }
        let grid_twips = read_table_grid_widths(tbl);
        out.column_count = grid_twips.len();
        out.column_widths_pt_text = grid_twips
            .iter()
            .map(|w| format_length(f64::from(*w) / TWIPS_PER_PT, unit))
            .collect::<Vec<_>>()
            .join(", ");
        out.initial_column_widths_twips = grid_twips.clone();
        out.header_row_repeat = first_table_row_is_header(tbl);

        let (row_ids, r_idx, row_elem, c_idx) = find_active_row_and_col(tbl, cell);
        out.row_ids = row_ids;
        out.selected_row_index = r_idx;
        out.selected_col_index = c_idx.min(grid_twips.len().saturating_sub(1));
        if let Some(cw) = grid_twips.get(out.selected_col_index).copied() {
            out.col_width_enabled = true;
            out.col_width_text = format_length(f64::from(cw) / TWIPS_PER_PT, unit);
        }
        if let Some(row) = row_elem
            && let Some(tr_pr) = find_wml_child(row, "trPr")
        {
            out.row_allow_break = find_wml_child(tr_pr, "cantSplit").is_none();
            out.header_row_repeat = find_wml_child(tr_pr, "tblHeader").is_some();
            if let Some(tr_h) = find_wml_child(tr_pr, "trHeight") {
                if let Some(v) = parse_attr_i32(tr_h, "val") {
                    out.row_height_enabled = true;
                    out.row_height_text = format_length(f64::from(v) / TWIPS_PER_PT, unit);
                }
                if let Some(r) = tr_h.wml_attr("hRule")
                    && matches!(r, "atLeast" | "exact")
                {
                    out.row_height_rule = r.to_owned();
                }
            }
            if let Some(rjc) = find_wml_child(tr_pr, "jc").and_then(|e| e.wml_attr("val"))
                && matches!(rjc, "left" | "center" | "right")
            {
                out.row_alignment = rjc.to_owned();
            }
        }
        if let Some(tc) = cell {
            hydrate_cell_advanced(tc, unit, &mut out);
        }
        out
    }

    pub(super) fn parse_column_widths_twips(
        &self,
        cat: &Catalog,
    ) -> Result<Option<Vec<i32>>, String> {
        let trimmed = self.column_widths_pt_text.trim();
        if self.column_count == 0 && trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.is_empty() {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        let unit = self.unit();
        let mut widths = Vec::new();
        for part in split_measurement_list(trimmed) {
            let pt = parse_bounded_length_pt(part, unit, 1.0, 1584.0, cat)?;
            widths.push((pt * TWIPS_PER_PT).round() as i32);
        }
        if self.column_count > 0 && widths.len() != self.column_count {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        if widths == self.initial_column_widths_twips {
            return Ok(None);
        }
        Ok(Some(widths))
    }

    pub(super) fn parse_width_val_and_unit(
        &self,
        enabled: bool,
        text: &str,
        unit_kind: &str,
        cat: &Catalog,
    ) -> Result<(i32, &'static str), String> {
        if !enabled {
            return Ok((0, "auto"));
        }
        if unit_kind == "pct" {
            let pct = parse_bounded_percent(text, 0.0, 100.0, cat)?;
            return Ok(((pct * 50.0).round() as i32, "pct"));
        }
        let pt = parse_bounded_length_pt(text, self.unit(), 0.0, 1584.0, cat)?;
        Ok(((pt * TWIPS_PER_PT).round() as i32, "dxa"))
    }

    pub(super) fn parse_u32_twips(
        &self,
        text: &str,
        max_pt: f64,
        cat: &Catalog,
    ) -> Result<u32, String> {
        let pt = parse_bounded_length_pt(text, self.unit(), 0.0, max_pt, cat)?;
        Ok((pt * TWIPS_PER_PT).round().max(0.0) as u32)
    }

    pub(super) fn append_advanced_table_command(
        &self,
        cmds: &mut Vec<CommandRequest>,
        cat: &Catalog,
    ) -> Result<(), String> {
        let mut adv = serde_json::Map::new();
        if let Some(tid) = self.table_id {
            adv.insert("tableId".to_owned(), json!(tid));
        }
        let (w_val, w_unit) = self.parse_width_val_and_unit(
            self.table_width_enabled,
            &self.table_width_pt_text,
            &self.table_width_unit,
            cat,
        )?;
        adv.insert("widthVal".to_owned(), json!(w_val));
        adv.insert("widthUnit".to_owned(), json!(w_unit));
        let indent_pt =
            parse_bounded_length_pt(&self.table_indent_pt_text, self.unit(), 0.0, 720.0, cat)?;
        adv.insert(
            "indentTwips".to_owned(),
            json!((indent_pt * TWIPS_PER_PT).round() as i32),
        );
        adv.insert("autoFit".to_owned(), json!(self.auto_fit));
        adv.insert(
            "defaultCellMargins".to_owned(),
            json!({
                "top": self.parse_u32_twips(&self.def_mar_top_text, 144.0, cat)?,
                "left": self.parse_u32_twips(&self.def_mar_left_text, 144.0, cat)?,
                "bottom": self.parse_u32_twips(&self.def_mar_bottom_text, 144.0, cat)?,
                "right": self.parse_u32_twips(&self.def_mar_right_text, 144.0, cat)?,
            }),
        );
        if self.cell_spacing_enabled {
            adv.insert(
                "cellSpacingTwips".to_owned(),
                json!(self.parse_u32_twips(&self.cell_spacing_text, 144.0, cat)?),
            );
        } else {
            adv.insert("cellSpacingTwips".to_owned(), Value::Null);
        }
        if self.wrap_around {
            let x_pt = parse_bounded_length_pt(&self.pos_x_text, self.unit(), -720.0, 720.0, cat)?;
            let y_pt = parse_bounded_length_pt(&self.pos_y_text, self.unit(), -720.0, 720.0, cat)?;
            adv.insert(
                "floatingPosition".to_owned(),
                json!({
                    "horzAnchor": self.pos_horz_anchor,
                    "vertAnchor": self.pos_vert_anchor,
                    "tblpX": (x_pt * TWIPS_PER_PT).round() as i32,
                    "tblpY": (y_pt * TWIPS_PER_PT).round() as i32,
                    "topFromText": self.parse_u32_twips(&self.pos_dist_top_text, 144.0, cat)?,
                    "leftFromText": self.parse_u32_twips(&self.pos_dist_left_text, 144.0, cat)?,
                    "bottomFromText": self.parse_u32_twips(&self.pos_dist_bottom_text, 144.0, cat)?,
                    "rightFromText": self.parse_u32_twips(&self.pos_dist_right_text, 144.0, cat)?,
                    "overlap": if self.pos_allow_overlap { "overlap" } else { "never" },
                }),
            );
        } else {
            adv.insert("floatingPosition".to_owned(), Value::Null);
        }
        adv.insert(
            "caption".to_owned(),
            if self.alt_title.trim().is_empty() {
                Value::Null
            } else {
                json!(self.alt_title.trim())
            },
        );
        adv.insert(
            "description".to_owned(),
            if self.alt_description.trim().is_empty() {
                Value::Null
            } else {
                json!(self.alt_description.trim())
            },
        );
        cmds.push(cmd_req("table.advancedProperties", Value::Object(adv)));
        Ok(())
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let width_pt = if self.table_width_enabled && self.table_width_unit == "dxa" {
            parse_bounded_length_pt(&self.table_width_pt_text, self.unit(), 0.0, 1584.0, cat)?
        } else {
            0.0
        };
        let width_twips = (width_pt * TWIPS_PER_PT).round() as i32;
        let fill = normalize_hex_or_auto(&self.cell_fill_hex, true, cat)?
            .unwrap_or_else(|| "clear".to_owned());
        let bdr_color = normalize_hex_or_auto(&self.border_color_hex, true, cat)?
            .unwrap_or_else(|| "auto".to_owned());
        let col_widths = self.parse_column_widths_twips(cat)?;

        let mut props = serde_json::Map::new();
        if let Some(tid) = self.table_id {
            props.insert("tableId".to_owned(), json!(tid));
        }
        props.insert("alignment".to_owned(), json!(self.table_alignment));
        if width_twips > 0 {
            props.insert("widthTwips".to_owned(), json!(width_twips));
        }
        props.insert(
            "headerRowCount".to_owned(),
            json!(usize::from(self.header_row_repeat)),
        );

        let mut cmds = vec![
            cmd_req("table.properties", Value::Object(props)),
            cmd_req("table.cellAlign", json!({ "align": self.cell_valign })),
            cmd_req("table.cellFill", json!({ "fillHex": fill })),
        ];
        if let Some(widths) = col_widths {
            let mut cw = serde_json::Map::new();
            if let Some(tid) = self.table_id {
                cw.insert("tableId".to_owned(), json!(tid));
            }
            cw.insert("widthsTwips".to_owned(), json!(widths));
            cmds.push(cmd_req("table.columnWidths", Value::Object(cw)));
        }
        if self.border_scope != TableBorderScope::Keep {
            let edges = build_table_border_edges(
                self.border_scope,
                &self.border_style,
                self.border_width_eighths,
                &bdr_color,
            );
            cmds.push(cmd_req("table.cellBorders", json!({ "borders": edges })));
        }
        if self.advanced_table_dirty {
            self.append_advanced_table_command(&mut cmds, cat)?;
        }
        if self.row_dirty {
            let mut row_p = serde_json::Map::new();
            if let Some(&rid) = self.row_ids.get(self.selected_row_index) {
                row_p.insert("rowIds".to_owned(), json!([rid]));
            }
            if self.row_height_enabled {
                let h_pt =
                    parse_bounded_length_pt(&self.row_height_text, self.unit(), 0.5, 1584.0, cat)?;
                row_p.insert(
                    "heightTwips".to_owned(),
                    json!((h_pt * TWIPS_PER_PT).round() as i32),
                );
                row_p.insert("rule".to_owned(), json!(self.row_height_rule));
            } else {
                row_p.insert("heightTwips".to_owned(), Value::Null);
            }
            row_p.insert("allowBreak".to_owned(), json!(self.row_allow_break));
            row_p.insert("isHeader".to_owned(), json!(self.header_row_repeat));
            row_p.insert("rowAlignment".to_owned(), json!(self.row_alignment));
            row_p.insert("hAlign".to_owned(), json!(self.row_h_align));
            row_p.insert("vAlign".to_owned(), json!(self.row_v_align));
            cmds.push(cmd_req("table.rowProperties", Value::Object(row_p)));
        }
        if self.col_dirty {
            let (cw_val, cw_unit) = self.parse_width_val_and_unit(
                self.col_width_enabled,
                &self.col_width_text,
                &self.col_width_unit,
                cat,
            )?;
            let mut cp = serde_json::Map::new();
            if let Some(tid) = self.table_id {
                cp.insert("tableId".to_owned(), json!(tid));
            }
            cp.insert("colIndex".to_owned(), json!(self.selected_col_index));
            cp.insert("widthVal".to_owned(), json!(cw_val));
            cp.insert("widthUnit".to_owned(), json!(cw_unit));
            cp.insert("hAlign".to_owned(), json!(self.col_h_align));
            cp.insert("vAlign".to_owned(), json!(self.col_v_align));
            cmds.push(cmd_req("table.columnProperties", Value::Object(cp)));
        }
        if self.cell_dirty {
            let (cell_w, cell_u) = self.parse_width_val_and_unit(
                self.cell_width_enabled,
                &self.cell_width_text,
                &self.cell_width_unit,
                cat,
            )?;
            let mut cep = serde_json::Map::new();
            cep.insert("widthVal".to_owned(), json!(cell_w));
            cep.insert("widthUnit".to_owned(), json!(cell_u));
            cep.insert(
                "margins".to_owned(),
                if self.cell_use_default_margins {
                    Value::Null
                } else {
                    json!({
                        "top": self.parse_u32_twips(&self.cell_mar_top_text, 144.0, cat)?,
                        "left": self.parse_u32_twips(&self.cell_mar_left_text, 144.0, cat)?,
                        "bottom": self.parse_u32_twips(&self.cell_mar_bottom_text, 144.0, cat)?,
                        "right": self.parse_u32_twips(&self.cell_mar_right_text, 144.0, cat)?,
                    })
                },
            );
            cep.insert("wrapText".to_owned(), json!(self.cell_wrap_text));
            cep.insert("hAlign".to_owned(), json!(self.cell_h_align));
            cep.insert("vAlign".to_owned(), json!(self.cell_valign));
            cmds.push(cmd_req("table.cellProperties", Value::Object(cep)));
        }
        Ok(cmds)
    }
}
