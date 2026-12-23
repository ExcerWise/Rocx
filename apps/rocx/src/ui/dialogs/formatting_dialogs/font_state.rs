use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontDialogTab {
    #[default]
    Font,
    AdvancedTypography,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontDialogState {
    pub active_tab: FontDialogTab,
    pub viewer_open: bool,
    pub family: String,
    pub size_pt_text: String,
    pub bold: bool,
    pub italic: bool,
    pub underline: String,
    pub strike: bool,
    pub double_strike: bool,
    pub all_caps: bool,
    pub small_caps: bool,
    pub subscript: bool,
    pub superscript: bool,
    pub letter_spacing_text: String,
    pub position_text: String,
    pub color_hex: String,
    pub clear_formatting: bool,
    pub char_scale_pct_text: String,
    pub kerning_min_pt_text: String,
    pub ligatures: Option<OpenTypeLigatures>,
    pub num_form: OpenTypeNumForm,
    pub num_spacing: OpenTypeNumSpacing,
    pub contextual_alternates: Option<bool>,
    pub stylistic_sets: u32,
    pub variation_values: Vec<FontVariationCoord>,
    pub capabilities: Option<FontCapabilities>,
    pub validation_error: Option<String>,
    pub(in super::super) initial_char_scale_pct_text: String,
    pub(in super::super) initial_kerning_min_pt_text: String,
    pub(in super::super) initial_ligatures: Option<OpenTypeLigatures>,
    pub(in super::super) initial_num_form: OpenTypeNumForm,
    pub(in super::super) initial_num_spacing: OpenTypeNumSpacing,
    pub(in super::super) initial_contextual_alternates: Option<bool>,
    pub(in super::super) initial_stylistic_sets: u32,
    pub(in super::super) initial_variation_values: Vec<FontVariationCoord>,
}

impl Default for FontDialogState {
    fn default() -> Self {
        Self {
            active_tab: FontDialogTab::Font,
            viewer_open: false,
            family: "Calibri".to_owned(),
            size_pt_text: "11 pt".to_owned(),
            bold: false,
            italic: false,
            underline: "none".to_owned(),
            strike: false,
            double_strike: false,
            all_caps: false,
            small_caps: false,
            subscript: false,
            superscript: false,
            letter_spacing_text: "0 pt".to_owned(),
            position_text: "0 pt".to_owned(),
            color_hex: "auto".to_owned(),
            clear_formatting: false,
            char_scale_pct_text: "100%".to_owned(),
            kerning_min_pt_text: "0 pt".to_owned(),
            ligatures: None,
            num_form: OpenTypeNumForm::Default,
            num_spacing: OpenTypeNumSpacing::Default,
            contextual_alternates: None,
            stylistic_sets: 0,
            variation_values: Vec::new(),
            capabilities: None,
            validation_error: None,
            initial_char_scale_pct_text: "100%".to_owned(),
            initial_kerning_min_pt_text: "0 pt".to_owned(),
            initial_ligatures: None,
            initial_num_form: OpenTypeNumForm::Default,
            initial_num_spacing: OpenTypeNumSpacing::Default,
            initial_contextual_alternates: None,
            initial_stylistic_sets: 0,
            initial_variation_values: Vec::new(),
        }
    }
}

impl FontDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let caret = resolve_caret_formatting(session);
        let underline = match caret.run_style.underline {
            UnderlineStyle::None => "none",
            UnderlineStyle::Single => "single",
            UnderlineStyle::Double => "double",
            UnderlineStyle::Thick => "thick",
            UnderlineStyle::Dotted => "dotted",
            UnderlineStyle::Dash => "dash",
            UnderlineStyle::Wave => "wave",
            _ => "single",
        }
        .to_owned();
        let color_hex = caret.run_style.color.map_or_else(
            || "auto".to_owned(),
            |c| format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b),
        );
        let all_caps = caret.run_style.is_caps();
        let small_caps = !all_caps && caret.run_style.is_small_caps();
        let char_scale_pct = caret.run_style.horizontal_scale_pct.clamp(1, 600);
        let char_scale_pct_text = format_percent(f64::from(char_scale_pct));
        let kerning_min_pt = f64::from(caret.run_style.kerning_min_pt.max(0.0));
        let kerning_min_pt_text = format_length(kerning_min_pt, LengthUnit::Pt);
        let ot = caret.run_style.opentype();
        let variation_values = caret
            .run_style
            .variations()
            .map(|v| v.to_vec())
            .unwrap_or_default();
        let capabilities = Some(
            session
                .fonts()
                .inspect_font_capabilities(&caret.font_family),
        );
        Self {
            active_tab: FontDialogTab::Font,
            viewer_open: false,
            family: caret.font_family,
            size_pt_text: format_length(f64::from(caret.font_size_pt), LengthUnit::Pt),
            bold: caret.run_style.is_bold(),
            italic: caret.run_style.is_italic(),
            underline,
            strike: caret.run_style.is_strike(),
            double_strike: caret.run_style.is_double_strike(),
            all_caps,
            small_caps,
            subscript: caret.run_style.vertical_align == VerticalAlign::Subscript,
            superscript: caret.run_style.vertical_align == VerticalAlign::Superscript,
            letter_spacing_text: format_length(
                f64::from(caret.run_style.letter_spacing_pt),
                LengthUnit::Pt,
            ),
            position_text: format_length(
                f64::from(caret.run_style.baseline_shift_pt),
                LengthUnit::Pt,
            ),
            color_hex,
            clear_formatting: false,
            initial_char_scale_pct_text: char_scale_pct_text.clone(),
            initial_kerning_min_pt_text: kerning_min_pt_text.clone(),
            initial_ligatures: ot.ligatures,
            initial_num_form: ot.num_form,
            initial_num_spacing: ot.num_spacing,
            initial_contextual_alternates: ot.contextual_alternates,
            initial_stylistic_sets: ot.stylistic_sets,
            initial_variation_values: variation_values.clone(),
            char_scale_pct_text,
            kerning_min_pt_text,
            ligatures: ot.ligatures,
            num_form: ot.num_form,
            num_spacing: ot.num_spacing,
            contextual_alternates: ot.contextual_alternates,
            stylistic_sets: ot.stylistic_sets,
            variation_values,
            capabilities,
            validation_error: None,
        }
    }

    pub fn refresh_capabilities(&mut self, session: &mut EditorSession) {
        let family = self.family.trim();
        if family.is_empty() {
            self.capabilities = None;
            return;
        }
        let Ok(cmd_id) = CommandId::new("font.capabilities") else {
            return;
        };
        if let Ok(out) =
            session.execute_command(CommandRequest::new(cmd_id, json!({ "family": family })))
            && let Ok(caps) = serde_json::from_value::<FontCapabilities>(out.data)
        {
            self.capabilities = Some(caps);
        }
    }

    pub(super) fn has_opentype_changes(&self) -> bool {
        self.ligatures != self.initial_ligatures
            || self.num_form != self.initial_num_form
            || self.num_spacing != self.initial_num_spacing
            || self.contextual_alternates != self.initial_contextual_alternates
            || self.stylistic_sets != self.initial_stylistic_sets
            || self.char_scale_pct_text != self.initial_char_scale_pct_text
            || self.kerning_min_pt_text != self.initial_kerning_min_pt_text
    }

    pub(super) fn build_open_type_command(&self, scale_pct: u16, kern_pt: f64) -> CommandRequest {
        let lig_val = match self.ligatures {
            None => Value::Null,
            Some(lig) => json!(lig.as_w14_str()),
        };
        let nf_val = match self.num_form {
            OpenTypeNumForm::Default => "default",
            OpenTypeNumForm::Lining => "lining",
            OpenTypeNumForm::OldStyle => "oldStyle",
        };
        let ns_val = match self.num_spacing {
            OpenTypeNumSpacing::Default => "default",
            OpenTypeNumSpacing::Proportional => "proportional",
            OpenTypeNumSpacing::Tabular => "tabular",
        };
        let ss_tags: Vec<String> = (1u32..=20)
            .filter(|idx| (self.stylistic_sets & (1u32 << (idx - 1))) != 0)
            .map(|idx| format!("ss{idx:02}"))
            .collect();
        cmd_req(
            "text.openType",
            json!({
                "ligatures": lig_val,
                "numForm": nf_val,
                "numSpacing": ns_val,
                "contextualAlternates": self.contextual_alternates,
                "stylisticSets": ss_tags,
                "charScalePct": scale_pct,
                "kerningMinPt": kern_pt,
            }),
        )
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        if self.clear_formatting {
            return Ok(vec![cmd_req("text.clearFormatting", json!({}))]);
        }
        let family = self.family.trim();
        if family.is_empty() || family.len() > 256 || family.chars().any(char::is_control) {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        let size_pt =
            parse_bounded_length_pt(&self.size_pt_text, LengthUnit::Pt, 1.0, 1638.0, cat)?;
        let letter_spacing_pt = parse_bounded_length_pt(
            &self.letter_spacing_text,
            LengthUnit::Pt,
            -1584.0,
            1584.0,
            cat,
        )?;
        let position_pt =
            parse_bounded_length_pt(&self.position_text, LengthUnit::Pt, -1584.0, 1584.0, cat)?;
        let scale_f64 = parse_bounded_percent(&self.char_scale_pct_text, 1.0, 600.0, cat)?;
        let scale_pct = (scale_f64.round() as u16).clamp(1, 600);
        let kern_pt =
            parse_bounded_length_pt(&self.kerning_min_pt_text, LengthUnit::Pt, 0.0, 1638.0, cat)?;
        if self.variation_values.len() > MAX_VARIATION_AXES {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        for coord in &self.variation_values {
            FontVariationCoord::new(coord.tag, coord.value)
                .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
        }
        let letter_spacing_twips = (letter_spacing_pt * TWIPS_PER_PT).round() as i32;
        let position_twips = (position_pt * TWIPS_PER_PT).round() as i32;
        let color =
            normalize_hex_or_auto(&self.color_hex, true, cat)?.unwrap_or_else(|| "auto".to_owned());
        let mut cmds = vec![
            cmd_req("text.fontFamily", json!({ "family": family })),
            cmd_req("text.fontSize", json!({ "sizePt": size_pt })),
            cmd_req("text.bold", json!({ "value": self.bold })),
            cmd_req("text.italic", json!({ "value": self.italic })),
            cmd_req("text.underline", json!({ "value": self.underline })),
            cmd_req("text.strike", json!({ "value": self.strike })),
            cmd_req("text.doubleStrike", json!({ "value": self.double_strike })),
            cmd_req("text.caps", json!({ "value": self.all_caps })),
            cmd_req(
                "text.smallCaps",
                json!({ "value": self.small_caps && !self.all_caps }),
            ),
            cmd_req(
                "text.letterSpacing",
                json!({ "twips": letter_spacing_twips }),
            ),
            cmd_req("text.position", json!({ "twips": position_twips })),
            cmd_req("text.color", json!({ "color": color })),
        ];
        if self.subscript {
            cmds.push(cmd_req("text.subscript", json!({ "value": true })));
        } else if self.superscript {
            cmds.push(cmd_req("text.superscript", json!({ "value": true })));
        } else {
            cmds.push(cmd_req("text.subscript", json!({ "value": false })));
        }
        if self.has_opentype_changes() {
            cmds.push(self.build_open_type_command(scale_pct, kern_pt));
        }
        if self.variation_values != self.initial_variation_values {
            let axes: Vec<Value> = self
                .variation_values
                .iter()
                .map(|c| json!({ "tag": c.tag_str(), "value": c.value }))
                .collect();
            cmds.push(cmd_req("text.fontVariations", json!({ "axes": axes })));
        }
        Ok(cmds)
    }
}
