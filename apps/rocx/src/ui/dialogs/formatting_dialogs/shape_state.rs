use super::*;

/// Preset fill + outline color swatch in the Insert Shape and Shape Properties dialogs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapeColorPresetSwatch {
    pub id: &'static str,
    pub label_key: &'static str,
    pub fill_hex: Option<&'static str>,
    pub stroke_hex: Option<&'static str>,
}

/// Active category section selected in [`InsertShapeDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertShapeSection {
    Recent,
    Category(ShapeTemplateCategory),
}

impl Default for InsertShapeSection {
    fn default() -> Self {
        Self::Category(ShapeTemplateCategory::Lines)
    }
}

impl InsertShapeSection {
    #[must_use]
    pub const fn default_for_recent(has_recent: bool) -> Self {
        if has_recent {
            Self::Recent
        } else {
            Self::Category(ShapeTemplateCategory::Lines)
        }
    }
}

/// Model state for [`crate::state::ActiveDialog::InsertShape`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertShapeDialogState {
    pub active_section: InsertShapeSection,
    pub template_id: String,
    pub preset: ShapePresetKind,
    pub fill_hex: Option<String>,
    pub stroke_hex: Option<String>,
    pub is_textbox: bool,
    pub head_end: Option<String>,
    pub tail_end: Option<String>,
    pub width_emu: i64,
    pub height_emu: i64,
    pub validation_error: Option<String>,
}

impl Default for InsertShapeDialogState {
    fn default() -> Self {
        Self {
            active_section: InsertShapeSection::default(),
            template_id: "rect".to_owned(),
            preset: ShapePresetKind::Rect,
            fill_hex: Some("4F81BD".to_owned()),
            stroke_hex: Some("2F5597".to_owned()),
            is_textbox: false,
            head_end: None,
            tail_end: None,
            width_emu: 1_828_800,
            height_emu: 914_400,
            validation_error: None,
        }
    }
}

impl InsertShapeDialogState {
    /// Selects a template entry from the catalog, updating preset, arrow heads, default fill, and textbox mode.
    pub fn select_template(&mut self, entry: &ShapeTemplateEntry) {
        self.template_id = entry.id.clone();
        self.preset = entry.preset_kind().unwrap_or(ShapePresetKind::Rect);
        self.head_end = entry.head_end.clone();
        self.tail_end = entry.tail_end.clone();
        self.is_textbox = entry.is_textbox;
        self.fill_hex = if entry.default_no_fill {
            None
        } else {
            Some(self.fill_hex.take().unwrap_or_else(|| "4F81BD".to_owned()))
        };
        if self.stroke_hex.is_none() {
            self.stroke_hex = Some("2F5597".to_owned());
        }
        self.validation_error = None;
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let fill = match self.fill_hex.as_deref() {
            Some(raw) => normalize_hex_or_auto(raw, false, cat)?,
            None => None,
        };
        let stroke = match self.stroke_hex.as_deref() {
            Some(raw) => normalize_hex_or_auto(raw, false, cat)?,
            None => None,
        };
        Ok(cmd_req(
            "insert.shape",
            json!({
                "preset": self.preset.as_prst_str(),
                "widthEmu": self.width_emu,
                "heightEmu": self.height_emu,
                "fillHex": fill,
                "strokeHex": stroke,
                "isTextbox": self.is_textbox,
                "headEnd": self.head_end,
                "tailEnd": self.tail_end,
            }),
        ))
    }
}

/// Model state for [`crate::state::ActiveDialog::ShapeProperties`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShapePropertiesDialogState {
    pub drawing_id: Option<u64>,
    pub preset: ShapePresetKind,
    pub no_fill: bool,
    pub fill_hex_text: String,
    pub no_stroke: bool,
    pub stroke_hex_text: String,
    pub stroke_width_pt_text: String,
    pub stroke_dash: ShapeStrokeDash,
    pub is_textbox: bool,
    pub body_text: String,
    pub initial_body_text: String,
    pub vertical_anchor: ShapeVerticalAnchor,
    pub margin_left_pt_text: String,
    pub margin_top_pt_text: String,
    pub margin_right_pt_text: String,
    pub margin_bottom_pt_text: String,
    pub linked_txbx_id: Option<u32>,
    pub linked_txbx_seq: Option<u32>,
    pub available_link_targets: Vec<(u64, String)>,
    pub selected_link_target_id: Option<u64>,
    pub unlink_requested: bool,
    pub validation_error: Option<String>,
}

impl Default for ShapePropertiesDialogState {
    fn default() -> Self {
        Self {
            drawing_id: None,
            preset: ShapePresetKind::Rect,
            no_fill: false,
            fill_hex_text: "4F81BD".to_owned(),
            no_stroke: false,
            stroke_hex_text: "2F5597".to_owned(),
            stroke_width_pt_text: format_length(1.0, LengthUnit::Pt),
            stroke_dash: ShapeStrokeDash::Solid,
            is_textbox: false,
            body_text: String::new(),
            initial_body_text: String::new(),
            vertical_anchor: ShapeVerticalAnchor::Top,
            margin_left_pt_text: format_length(7.2, LengthUnit::Pt),
            margin_top_pt_text: format_length(3.6, LengthUnit::Pt),
            margin_right_pt_text: format_length(7.2, LengthUnit::Pt),
            margin_bottom_pt_text: format_length(3.6, LengthUnit::Pt),
            linked_txbx_id: None,
            linked_txbx_seq: None,
            available_link_targets: Vec::new(),
            selected_link_target_id: None,
            unlink_requested: false,
            validation_error: None,
        }
    }
}

impl ShapePropertiesDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self::default();
        let Some(drawing_id) = session.selection().selected_drawing() else {
            return st;
        };
        let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
            return st;
        };
        let Some(summary) = read_shape_summary(session.package(), &part.part_id, drawing_id) else {
            return st;
        };
        st.drawing_id = Some(drawing_id.0);
        st.preset = summary.preset.unwrap_or(ShapePresetKind::Rect);
        match summary.fill_hex {
            Some(hex) => {
                st.no_fill = false;
                st.fill_hex_text = hex;
            }
            None => {
                st.no_fill = true;
                st.fill_hex_text = "FFFFFF".to_owned();
            }
        }
        match summary.stroke_hex {
            Some(hex) => {
                st.no_stroke = false;
                st.stroke_hex_text = hex;
            }
            None => {
                st.no_stroke = true;
                st.stroke_hex_text = "000000".to_owned();
            }
        }
        let width_pt = summary.stroke_width_emu.unwrap_or(12_700) as f64 / EMU_PER_PT;
        st.stroke_width_pt_text = format_length(width_pt, LengthUnit::Pt);
        st.stroke_dash = summary.stroke_dash;
        st.is_textbox = summary.is_textbox;
        st.body_text = summary.body_text.clone();
        st.initial_body_text = summary.body_text;
        st.vertical_anchor = summary.vertical_anchor;
        st.margin_left_pt_text = format_length(
            summary.text_insets.left_emu as f64 / EMU_PER_PT,
            LengthUnit::Pt,
        );
        st.margin_top_pt_text = format_length(
            summary.text_insets.top_emu as f64 / EMU_PER_PT,
            LengthUnit::Pt,
        );
        st.margin_right_pt_text = format_length(
            summary.text_insets.right_emu as f64 / EMU_PER_PT,
            LengthUnit::Pt,
        );
        st.margin_bottom_pt_text = format_length(
            summary.text_insets.bottom_emu as f64 / EMU_PER_PT,
            LengthUnit::Pt,
        );
        st.linked_txbx_id = summary.linked_txbx_id;
        st.linked_txbx_seq = summary.linked_txbx_seq;
        st.available_link_targets = collect_shape_link_targets(session.package(), part, drawing_id);
        st
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let fill_val = if self.no_fill {
            Value::Null
        } else {
            let hex = normalize_hex_or_auto(&self.fill_hex_text, false, cat)?
                .ok_or_else(|| cat.translate("colorPicker.invalidHex"))?;
            Value::String(hex)
        };
        let stroke_val = if self.no_stroke {
            Value::Null
        } else {
            let hex = normalize_hex_or_auto(&self.stroke_hex_text, false, cat)?
                .ok_or_else(|| cat.translate("colorPicker.invalidHex"))?;
            Value::String(hex)
        };
        let stroke_w_pt =
            parse_bounded_length_pt(&self.stroke_width_pt_text, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let ml_pt =
            parse_bounded_length_pt(&self.margin_left_pt_text, LengthUnit::Pt, 0.0, 360.0, cat)?;
        let mt_pt =
            parse_bounded_length_pt(&self.margin_top_pt_text, LengthUnit::Pt, 0.0, 360.0, cat)?;
        let mr_pt =
            parse_bounded_length_pt(&self.margin_right_pt_text, LengthUnit::Pt, 0.0, 360.0, cat)?;
        let mb_pt =
            parse_bounded_length_pt(&self.margin_bottom_pt_text, LengthUnit::Pt, 0.0, 360.0, cat)?;

        let mut style_params = serde_json::Map::new();
        if let Some(id) = self.drawing_id {
            style_params.insert("drawingId".to_owned(), json!(id));
        }
        style_params.insert("preset".to_owned(), json!(self.preset.as_prst_str()));
        style_params.insert("fillHex".to_owned(), fill_val);
        style_params.insert("strokeHex".to_owned(), stroke_val);
        style_params.insert(
            "strokeWidthEmu".to_owned(),
            json!((stroke_w_pt * EMU_PER_PT).round() as i64),
        );
        style_params.insert(
            "strokeDash".to_owned(),
            json!(self.stroke_dash.as_prst_str()),
        );
        style_params.insert(
            "verticalAnchor".to_owned(),
            json!(self.vertical_anchor.as_wml_str()),
        );
        style_params.insert(
            "textInsets".to_owned(),
            json!({
                "leftEmu": (ml_pt * EMU_PER_PT).round() as i64,
                "topEmu": (mt_pt * EMU_PER_PT).round() as i64,
                "rightEmu": (mr_pt * EMU_PER_PT).round() as i64,
                "bottomEmu": (mb_pt * EMU_PER_PT).round() as i64,
            }),
        );
        if self.body_text != self.initial_body_text {
            style_params.insert("bodyText".to_owned(), json!(self.body_text));
        }

        let mut cmds = vec![cmd_req("shape.style", Value::Object(style_params))];
        if self.unlink_requested {
            let unlink_params = match self.drawing_id {
                Some(id) => json!({ "drawingId": id }),
                None => json!({}),
            };
            cmds.push(cmd_req("shape.unlinkTextBox", unlink_params));
        } else if let (Some(src_id), Some(tgt_id)) = (self.drawing_id, self.selected_link_target_id)
        {
            cmds.push(cmd_req(
                "shape.linkTextBox",
                json!({
                    "sourceDrawingId": src_id,
                    "targetDrawingId": tgt_id,
                }),
            ));
        }
        Ok(cmds)
    }
}
