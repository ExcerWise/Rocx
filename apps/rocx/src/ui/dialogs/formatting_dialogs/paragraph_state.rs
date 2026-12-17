use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpecialIndentKind {
    #[default]
    None,
    FirstLine,
    Hanging,
}

/// Active left-sidebar category in the 6-tab Paragraph dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParagraphDialogTab {
    #[default]
    IndentsAndSpacing,
    LineAndPageBreaks,
    BordersAndFill,
    Font,
    Tabs,
    Paddings,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParagraphDialogState {
    pub active_tab: ParagraphDialogTab,
    pub alignment: String,
    pub outline_level: Option<u8>,
    pub initial_outline_level: Option<u8>,
    pub bidi: bool,
    pub initial_bidi: bool,
    pub line_rule: String,
    pub line_value_text: String,
    pub space_before_pt_text: String,
    pub space_after_pt_text: String,
    pub left_indent_pt_text: String,
    pub right_indent_pt_text: String,
    pub special_indent: SpecialIndentKind,
    pub special_by_pt_text: String,
    pub contextual_spacing: bool,
    pub widow_control: bool,
    pub keep_next: bool,
    pub keep_lines: bool,
    pub page_break_before: bool,
    pub initial_suppress_auto_hyphens: bool,
    pub suppress_auto_hyphens: bool,
    pub suppress_auto_hyphens_editable: bool,
    pub initial_suppress_line_numbers: bool,
    pub suppress_line_numbers: bool,
    pub suppress_line_numbers_editable: bool,
    pub initial_composer_mode: ParagraphComposerMode,
    pub composer_mode: ParagraphComposerMode,
    pub composer_editable: bool,
    pub font: FontDialogState,
    pub font_dirty: bool,
    pub borders: BordersShadingDialogState,
    pub borders_dirty: bool,
    pub tabs: TabsDialogState,
    pub tabs_dirty: bool,
    pub default_tab_stop_text: String,
    pub default_tab_stop_dirty: bool,
    pub pad_top_pt_text: String,
    pub pad_bottom_pt_text: String,
    pub pad_left_pt_text: String,
    pub pad_right_pt_text: String,
    pub paddings_dirty: bool,
    pub measurement_system: MeasurementSystem,
    pub validation_error: Option<String>,
}

impl Default for ParagraphDialogState {
    fn default() -> Self {
        Self {
            active_tab: ParagraphDialogTab::IndentsAndSpacing,
            alignment: "left".to_owned(),
            outline_level: None,
            initial_outline_level: None,
            bidi: false,
            initial_bidi: false,
            line_rule: "auto".to_owned(),
            line_value_text: "1.15".to_owned(),
            space_before_pt_text: "0 pt".to_owned(),
            space_after_pt_text: "8 pt".to_owned(),
            left_indent_pt_text: "0 cm".to_owned(),
            right_indent_pt_text: "0 cm".to_owned(),
            special_indent: SpecialIndentKind::None,
            special_by_pt_text: "1.27 cm".to_owned(),
            contextual_spacing: false,
            widow_control: true,
            keep_next: false,
            keep_lines: false,
            page_break_before: false,
            initial_suppress_auto_hyphens: false,
            suppress_auto_hyphens: false,
            suppress_auto_hyphens_editable: true,
            initial_suppress_line_numbers: false,
            suppress_line_numbers: false,
            suppress_line_numbers_editable: true,
            initial_composer_mode: ParagraphComposerMode::Greedy,
            composer_mode: ParagraphComposerMode::Greedy,
            composer_editable: true,
            font: FontDialogState::default(),
            font_dirty: false,
            borders: BordersShadingDialogState::default(),
            borders_dirty: false,
            tabs: TabsDialogState::default(),
            tabs_dirty: false,
            default_tab_stop_text: "1.27 cm".to_owned(),
            default_tab_stop_dirty: false,
            pad_top_pt_text: "0 pt".to_owned(),
            pad_bottom_pt_text: "0 pt".to_owned(),
            pad_left_pt_text: "0 pt".to_owned(),
            pad_right_pt_text: "0 pt".to_owned(),
            paddings_dirty: false,
            measurement_system: MeasurementSystem::Metric,
            validation_error: None,
        }
    }
}

impl ParagraphDialogState {
    /// Returns the active indentation measurement unit (`cm` for Metric, `in` for Imperial).
    #[must_use]
    pub const fn indent_unit(&self) -> LengthUnit {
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
        let indent_unit = measurement_system.default_length_unit();
        let caret = resolve_caret_formatting(session);
        let p = &caret.paragraph_style;
        let alignment = match p.alignment {
            ParagraphAlignment::Center => "center",
            ParagraphAlignment::Right => "right",
            ParagraphAlignment::Both => "both",
            ParagraphAlignment::Distribute => "distribute",
            _ => "left",
        }
        .to_owned();
        let outline_level = p.outline_level.filter(|&lvl| lvl < 9);
        let bidi = p.bidi();
        let (line_rule, line_val) = match p.line_spacing.rule {
            LineSpacingRule::Auto => ("auto", (p.line_spacing.value / 240.0).max(0.1)),
            LineSpacingRule::Exact => ("exact", p.line_spacing.value.max(1.0)),
            LineSpacingRule::AtLeast => ("atLeast", p.line_spacing.value.max(1.0)),
        };
        let line_value_text = if line_rule == "auto" {
            format_num_trim(line_val)
        } else {
            format_length(line_val, LengthUnit::Pt)
        };
        let (special_indent, special_by) = if p.indent_first_line_pt > 0.05 {
            (SpecialIndentKind::FirstLine, p.indent_first_line_pt)
        } else if p.indent_hanging_pt > 0.05 {
            (SpecialIndentKind::Hanging, p.indent_hanging_pt)
        } else {
            (SpecialIndentKind::None, 36.0)
        };
        let suppress_auto_hyphens = p.suppress_auto_hyphens();
        let suppress_auto_hyphens_editable = CommandId::new("paragraph.suppressAutoHyphens")
            .is_ok_and(|id| session.can_execute(&id).enabled);
        let suppress_line_numbers = p.suppress_line_numbers();
        let suppress_line_numbers_editable = CommandId::new("paragraph.suppressLineNumbers")
            .is_ok_and(|id| session.can_execute(&id).enabled);
        let composer_mode = read_paragraph_composer(session.package());
        let composer_editable = CommandId::new("doc.setParagraphComposer")
            .is_ok_and(|id| session.can_execute(&id).enabled);
        let default_tab_twips = read_default_tab_stop_twips(session.package()).unwrap_or(720);
        let pad_top = p
            .borders
            .as_ref()
            .and_then(|b| b.top.as_ref())
            .map_or(0.0, |e| e.space_pt);
        let pad_bottom = p
            .borders
            .as_ref()
            .and_then(|b| b.bottom.as_ref())
            .map_or(0.0, |e| e.space_pt);
        let pad_left = p
            .borders
            .as_ref()
            .and_then(|b| b.left.as_ref())
            .map_or(0.0, |e| e.space_pt);
        let pad_right = p
            .borders
            .as_ref()
            .and_then(|b| b.right.as_ref())
            .map_or(0.0, |e| e.space_pt);
        Self {
            active_tab: ParagraphDialogTab::IndentsAndSpacing,
            alignment,
            outline_level,
            initial_outline_level: outline_level,
            bidi,
            initial_bidi: bidi,
            line_rule: line_rule.to_owned(),
            line_value_text,
            space_before_pt_text: format_length(p.space_before_pt.max(0.0), LengthUnit::Pt),
            space_after_pt_text: format_length(p.space_after_pt.max(0.0), LengthUnit::Pt),
            left_indent_pt_text: format_length(p.indent_left_pt, indent_unit),
            right_indent_pt_text: format_length(p.indent_right_pt, indent_unit),
            special_indent,
            special_by_pt_text: format_length(special_by, indent_unit),
            contextual_spacing: p.contextual_spacing(),
            widow_control: p.widow_control(),
            keep_next: p.keep_next(),
            keep_lines: p.keep_lines(),
            page_break_before: p.page_break_before(),
            initial_suppress_auto_hyphens: suppress_auto_hyphens,
            suppress_auto_hyphens,
            suppress_auto_hyphens_editable,
            initial_suppress_line_numbers: suppress_line_numbers,
            suppress_line_numbers,
            suppress_line_numbers_editable,
            initial_composer_mode: composer_mode,
            composer_mode,
            composer_editable,
            font: FontDialogState::from_session(session),
            font_dirty: false,
            borders: BordersShadingDialogState::from_session(session),
            borders_dirty: false,
            tabs: TabsDialogState::from_session_with_system(session, measurement_system),
            tabs_dirty: false,
            default_tab_stop_text: format_length(
                f64::from(default_tab_twips.max(1)) / TWIPS_PER_PT,
                indent_unit,
            ),
            default_tab_stop_dirty: false,
            pad_top_pt_text: format_length(pad_top.max(0.0), LengthUnit::Pt),
            pad_bottom_pt_text: format_length(pad_bottom.max(0.0), LengthUnit::Pt),
            pad_left_pt_text: format_length(pad_left.max(0.0), LengthUnit::Pt),
            pad_right_pt_text: format_length(pad_right.max(0.0), LengthUnit::Pt),
            paddings_dirty: false,
            measurement_system,
            validation_error: None,
        }
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let indent_u = self.indent_unit();
        let before_pt =
            parse_bounded_length_pt(&self.space_before_pt_text, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let after_pt =
            parse_bounded_length_pt(&self.space_after_pt_text, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let left_pt =
            parse_bounded_length_pt(&self.left_indent_pt_text, indent_u, -1584.0, 1584.0, cat)?;
        let right_pt =
            parse_bounded_length_pt(&self.right_indent_pt_text, indent_u, -1584.0, 1584.0, cat)?;
        let special_pt =
            parse_bounded_length_pt(&self.special_by_pt_text, indent_u, 0.0, 1584.0, cat)?;

        let spacing_params = if self.line_rule == "auto" {
            let mult = parse_bounded_f64(&self.line_value_text, 0.05, 100.0, cat)?;
            json!({
                "multiple": mult,
                "beforePt": before_pt,
                "afterPt": after_pt,
            })
        } else {
            let pt =
                parse_bounded_length_pt(&self.line_value_text, LengthUnit::Pt, 1.0, 1584.0, cat)?;
            json!({
                "lineRule": self.line_rule,
                "line": (pt * TWIPS_PER_PT).round(),
                "beforePt": before_pt,
                "afterPt": after_pt,
            })
        };

        let left_twips = (left_pt * TWIPS_PER_PT).round() as i32;
        let right_twips = (right_pt * TWIPS_PER_PT).round() as i32;
        let special_twips = (special_pt * TWIPS_PER_PT).round() as i32;
        let indent_params = match self.special_indent {
            SpecialIndentKind::None => json!({
                "leftTwips": left_twips,
                "rightTwips": right_twips,
                "firstLineTwips": 0,
            }),
            SpecialIndentKind::FirstLine => json!({
                "leftTwips": left_twips,
                "rightTwips": right_twips,
                "firstLineTwips": special_twips,
            }),
            SpecialIndentKind::Hanging => json!({
                "leftTwips": left_twips,
                "rightTwips": right_twips,
                "hangingTwips": special_twips,
            }),
        };

        let mut cmds = vec![
            cmd_req("paragraph.align", json!({ "align": self.alignment })),
            cmd_req("paragraph.lineSpacing", spacing_params),
            cmd_req("paragraph.indent", indent_params),
            cmd_req(
                "paragraph.contextualSpacing",
                json!({ "value": self.contextual_spacing }),
            ),
            cmd_req(
                "paragraph.pagination",
                json!({
                    "widowControl": self.widow_control,
                    "keepNext": self.keep_next,
                    "keepLines": self.keep_lines,
                    "pageBreakBefore": self.page_break_before,
                }),
            ),
        ];
        self.append_conditional_paragraph_commands(&mut cmds, indent_u, cat)?;
        Ok(cmds)
    }

    pub(super) fn append_conditional_paragraph_commands(
        &self,
        cmds: &mut Vec<CommandRequest>,
        indent_u: LengthUnit,
        cat: &Catalog,
    ) -> Result<(), String> {
        if self.suppress_auto_hyphens != self.initial_suppress_auto_hyphens {
            cmds.push(cmd_req(
                "paragraph.suppressAutoHyphens",
                json!({ "suppress": self.suppress_auto_hyphens }),
            ));
        }
        if self.suppress_line_numbers != self.initial_suppress_line_numbers {
            cmds.push(cmd_req(
                "paragraph.suppressLineNumbers",
                json!({ "suppress": self.suppress_line_numbers }),
            ));
        }
        if self.outline_level != self.initial_outline_level || self.bidi != self.initial_bidi {
            let mut patch = serde_json::Map::new();
            if self.outline_level != self.initial_outline_level {
                patch.insert(
                    "outlineLevel".to_owned(),
                    match self.outline_level {
                        Some(lvl) => json!(lvl),
                        None => Value::Null,
                    },
                );
            }
            if self.bidi != self.initial_bidi {
                patch.insert("bidi".to_owned(), json!(self.bidi));
            }
            cmds.push(cmd_req("paragraph.format", Value::Object(patch)));
        }
        if self.composer_mode != self.initial_composer_mode {
            let mode_str = match self.composer_mode {
                ParagraphComposerMode::Greedy => "greedy",
                ParagraphComposerMode::MultiLine => "multiLine",
            };
            cmds.push(cmd_req(
                "doc.setParagraphComposer",
                json!({ "mode": mode_str }),
            ));
        }
        if self.borders_dirty || self.paddings_dirty {
            let spaces = [
                ("top", self.borders.top, &self.pad_top_pt_text),
                ("left", self.borders.left, &self.pad_left_pt_text),
                ("bottom", self.borders.bottom, &self.pad_bottom_pt_text),
                ("right", self.borders.right, &self.pad_right_pt_text),
            ];
            let color = normalize_hex_or_auto(&self.borders.color_hex, true, cat)?
                .unwrap_or_else(|| "auto".to_owned());
            let mut edges = Vec::with_capacity(4);
            for (name, on, text) in spaces {
                let space_pt = parse_bounded_length_pt(text, LengthUnit::Pt, 0.0, 31.0, cat)?;
                let val = if on {
                    self.borders.border_style.as_str()
                } else {
                    "none"
                };
                edges.push(json!({
                    "edge": name,
                    "val": val,
                    "sizeEighthsPt": self.borders.width_eighths_pt,
                    "spacePt": space_pt.round() as u32,
                    "color": color,
                }));
            }
            cmds.push(cmd_req("paragraph.borders", json!({ "edges": edges })));
        }
        if self.borders_dirty {
            let shading = normalize_hex_or_auto(&self.borders.shading_fill_hex, true, cat)?
                .unwrap_or_else(|| "clear".to_owned());
            cmds.push(cmd_req("paragraph.shading", json!({ "fill": shading })));
        }
        if self.font_dirty {
            cmds.extend(self.font.validate_and_commands(cat)?);
        }
        if self.tabs_dirty {
            cmds.push(self.tabs.to_command()?);
        }
        if self.default_tab_stop_dirty {
            let pt =
                parse_bounded_length_pt(&self.default_tab_stop_text, indent_u, 0.05, 1584.0, cat)?;
            let twips = (pt * TWIPS_PER_PT).round().clamp(1.0, 31_680.0) as i32;
            cmds.push(cmd_req("doc.setDefaultTabStop", json!({ "twips": twips })));
        }
        Ok(())
    }
}
