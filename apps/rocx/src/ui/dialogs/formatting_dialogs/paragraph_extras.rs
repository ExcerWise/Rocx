use super::*;

/// Modal state backing [`crate::state::ActiveDialog::DropCap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropCapDialogState {
    pub mode: DropCapMode,
    pub font_family: String,
    pub lines_text: String,
    pub char_count_text: String,
    pub distance_pt_text: String,
    pub validation_error: Option<String>,
}

impl Default for DropCapDialogState {
    fn default() -> Self {
        Self {
            mode: DropCapMode::None,
            font_family: String::new(),
            lines_text: DropCapSpec::DEFAULT_LINES.to_string(),
            char_count_text: DropCapSpec::MIN_CHARS.to_string(),
            distance_pt_text: format_length(0.0, LengthUnit::Pt),
            validation_error: None,
        }
    }
}

impl DropCapDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let sel = session.ordered_selection();
        let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
            return Self::default();
        };
        let target_id = sel.start.paragraph_id;
        let spec = find_element_in_part(part, target_id)
            .and_then(read_drop_cap_spec)
            .or_else(|| {
                find_preceding_sibling_para(&part.root, target_id).and_then(read_drop_cap_spec)
            });
        let Some(dc) = spec else {
            return Self::default();
        };
        Self {
            mode: dc.mode,
            font_family: dc.font_family.unwrap_or_default(),
            lines_text: dc.lines.to_string(),
            char_count_text: dc.char_count.to_string(),
            distance_pt_text: format_length(
                f64::from(dc.distance_twips) / TWIPS_PER_PT,
                LengthUnit::Pt,
            ),
            validation_error: None,
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let lines = parse_bounded_usize(
            &self.lines_text,
            usize::from(DropCapSpec::MIN_LINES),
            usize::from(DropCapSpec::MAX_LINES),
            cat,
        )?;
        let char_count = parse_bounded_usize(
            &self.char_count_text,
            usize::from(DropCapSpec::MIN_CHARS),
            usize::from(DropCapSpec::MAX_CHARS),
            cat,
        )?;
        let distance_pt =
            parse_bounded_length_pt(&self.distance_pt_text, LengthUnit::Pt, 0.0, 72.0, cat)?;
        if self.mode == DropCapMode::None {
            return Ok(cmd_req("paragraph.dropCap", json!({ "mode": "none" })));
        }
        let mode_str = match self.mode {
            DropCapMode::Dropped => "dropped",
            DropCapMode::InMargin => "inMargin",
            DropCapMode::None => "none",
        };
        let mut obj = serde_json::Map::new();
        obj.insert("mode".to_owned(), Value::String(mode_str.to_owned()));
        obj.insert("lines".to_owned(), json!(lines));
        obj.insert("charCount".to_owned(), json!(char_count));
        obj.insert("distancePt".to_owned(), json!(distance_pt));
        let trimmed_font = self.font_family.trim();
        if !trimmed_font.is_empty() {
            obj.insert(
                "fontFamily".to_owned(),
                Value::String(trimmed_font.to_owned()),
            );
        }
        Ok(cmd_req("paragraph.dropCap", Value::Object(obj)))
    }
}

/// Modal state backing [`crate::state::ActiveDialog::LineNumbers`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineNumbersDialogState {
    pub enabled: bool,
    pub restart: LineNumberRestart,
    pub start_at_text: String,
    pub count_by_text: String,
    pub from_text_pt_text: String,
    pub suppress_paragraph: bool,
    pub initial_suppress_paragraph: bool,
    pub validation_error: Option<String>,
}

impl Default for LineNumbersDialogState {
    fn default() -> Self {
        Self {
            enabled: false,
            restart: LineNumberRestart::NewPage,
            start_at_text: "1".to_owned(),
            count_by_text: "1".to_owned(),
            from_text_pt_text: format_length(18.0, LengthUnit::Pt),
            suppress_paragraph: false,
            initial_suppress_paragraph: false,
            validation_error: None,
        }
    }
}

impl LineNumbersDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let sel = session.ordered_selection();
        let anchor = matches!(session.selection().story(), StoryScope::Body)
            .then_some(sel.start.paragraph_id);
        let ln_opt = read_section_line_numbering(session.package(), anchor);
        let suppress = resolve_caret_formatting(session)
            .paragraph_style
            .suppress_line_numbers();
        match ln_opt {
            Some(ln) => Self {
                enabled: true,
                restart: ln.restart,
                start_at_text: ln.start.to_string(),
                count_by_text: ln.count_by.to_string(),
                from_text_pt_text: format_length(
                    ln.distance_twips
                        .map_or(18.0, |tw| f64::from(tw) / TWIPS_PER_PT),
                    LengthUnit::Pt,
                ),
                suppress_paragraph: suppress,
                initial_suppress_paragraph: suppress,
                validation_error: None,
            },
            None => Self {
                suppress_paragraph: suppress,
                initial_suppress_paragraph: suppress,
                ..Self::default()
            },
        }
    }

    pub fn validate_and_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let mut cmds = Vec::with_capacity(2);
        if self.enabled {
            let start = parse_bounded_usize(&self.start_at_text, 1, 32_767, cat)?;
            let count_by = parse_bounded_usize(&self.count_by_text, 1, 100, cat)?;
            let from_text_pt =
                parse_bounded_length_pt(&self.from_text_pt_text, LengthUnit::Pt, 0.0, 720.0, cat)?;
            let distance_twips = (from_text_pt * TWIPS_PER_PT).round() as i32;
            let mode = match self.restart {
                LineNumberRestart::NewPage => "restartPage",
                LineNumberRestart::NewSection => "restartSection",
                LineNumberRestart::Continuous => "continuous",
            };
            cmds.push(cmd_req(
                "layout.lineNumbers",
                json!({
                    "mode": mode,
                    "start": start,
                    "countBy": count_by,
                    "distanceTwips": distance_twips,
                }),
            ));
        } else {
            cmds.push(cmd_req("layout.lineNumbers", json!({ "mode": "none" })));
        }
        if self.suppress_paragraph != self.initial_suppress_paragraph {
            cmds.push(cmd_req(
                "paragraph.suppressLineNumbers",
                json!({ "suppress": self.suppress_paragraph }),
            ));
        }
        Ok(cmds)
    }
}
