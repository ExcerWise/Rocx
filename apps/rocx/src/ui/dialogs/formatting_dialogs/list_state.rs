use super::*;

/// Modal state backing [`crate::state::ActiveDialog::MultilevelList`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultilevelListDialogState {
    pub selected_preset: String,
    pub active_level: u8,
    pub levels: [MultilevelListLevelSpec; 9],
    pub available_styles: Vec<String>,
    pub list_style_name: String,
    pub loaded_style_id: Option<String>,
    pub loaded_style_name: String,
    pub apply_to_selection: bool,
    pub start_at_text: String,
    pub lvl_text_input: String,
    pub left_indent_pt_text: String,
    pub hanging_indent_pt_text: String,
    pub validation_error: Option<String>,
}

impl Default for MultilevelListDialogState {
    fn default() -> Self {
        let levels = default_multilevel_levels("decimalOutline");
        let lvl0 = &levels[0];
        let available_styles = (1..=9).map(|n| format!("Heading{n}")).collect();
        Self {
            selected_preset: "decimalOutline".to_owned(),
            active_level: 0,
            start_at_text: lvl0.start.to_string(),
            lvl_text_input: lvl0.lvl_text.clone(),
            left_indent_pt_text: format_length(
                f64::from(lvl0.indent_left_twips) / TWIPS_PER_PT,
                LengthUnit::Pt,
            ),
            hanging_indent_pt_text: format_length(
                f64::from(lvl0.hanging_twips) / TWIPS_PER_PT,
                LengthUnit::Pt,
            ),
            levels,
            available_styles,
            list_style_name: String::new(),
            loaded_style_id: None,
            loaded_style_name: String::new(),
            apply_to_selection: true,
            validation_error: None,
        }
    }
}

impl MultilevelListDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self::default();
        let mut style_ids: BTreeSet<String> = (1..=9).map(|n| format!("Heading{n}")).collect();
        for s in list_styles(session.package()) {
            if s.kind == StyleKind::Paragraph {
                style_ids.insert(s.style_id);
            }
        }
        st.available_styles = style_ids.into_iter().collect();

        let caret_num_id = {
            let story = session.selection().story();
            let ordered = session.ordered_selection();
            story_part_ref(session.package(), story)
                .and_then(|part| find_element_in_part(part, ordered.start.paragraph_id))
                .and_then(|para| {
                    let cascade = rocx_layout::StyleCascade::from_package(
                        session.package(),
                        &rocx_layout::ThemeCatalog::from_package(session.package()),
                        &rocx_layout::CompatibilityProfile::from_package(session.package()),
                    );
                    let ppr = find_wml_child(para, "pPr");
                    let style_id = ppr
                        .and_then(|p| find_wml_child(p, "pStyle"))
                        .and_then(|s| s.wml_attr("val"));
                    let resolved = cascade.resolve_paragraph(style_id, ppr, None);
                    resolved
                        .num_id
                        .as_deref()
                        .map(|nid| (nid.to_owned(), resolved.ilvl.unwrap_or(0)))
                })
        };
        if let Some((num_id, ilvl)) = caret_num_id
            && let Some(def) = list_numbering_definitions(session.package())
                .into_iter()
                .find(|d| d.num_id == num_id)
        {
            for lvl in def.levels {
                if let Some(slot) = st.levels.get_mut(usize::from(lvl.ilvl)) {
                    *slot = lvl;
                }
            }
            st.selected_preset = "custom".to_owned();
            st.active_level = ilvl.min(8);
            if let Some(style_id) = def.style_id {
                let display = def.name.unwrap_or_else(|| style_id.clone());
                st.list_style_name = display.clone();
                st.loaded_style_name = display;
                st.loaded_style_id = Some(style_id);
            }
            st.sync_inputs_from_active_level();
        }
        st
    }

    pub fn sync_inputs_from_active_level(&mut self) {
        let lvl = &self.levels[usize::from(self.active_level.min(8))];
        self.start_at_text = lvl.start.to_string();
        self.lvl_text_input = lvl.lvl_text.clone();
        self.left_indent_pt_text = format_length(
            f64::from(lvl.indent_left_twips) / TWIPS_PER_PT,
            LengthUnit::Pt,
        );
        self.hanging_indent_pt_text =
            format_length(f64::from(lvl.hanging_twips) / TWIPS_PER_PT, LengthUnit::Pt);
    }

    pub fn flush_active_level_inputs(&mut self) {
        let idx = usize::from(self.active_level.min(8));
        if let Ok(start) = self.start_at_text.trim().parse::<u32>() {
            self.levels[idx].start = start.min(999_999);
        }
        self.levels[idx].lvl_text = self.lvl_text_input.chars().take(64).collect();
        if let Ok(left_pt) = eval_length_pt(&self.left_indent_pt_text, LengthUnit::Pt) {
            self.levels[idx].indent_left_twips =
                (left_pt.clamp(0.0, 1584.0) * TWIPS_PER_PT).round() as i32;
        }
        if let Ok(hang_pt) = eval_length_pt(&self.hanging_indent_pt_text, LengthUnit::Pt) {
            self.levels[idx].hanging_twips =
                (hang_pt.clamp(0.0, 1584.0) * TWIPS_PER_PT).round() as i32;
        }
    }

    pub fn apply_preset(&mut self, preset_id: &str) {
        self.selected_preset = preset_id.to_owned();
        self.levels = default_multilevel_levels(preset_id);
        self.apply_to_selection = !matches!(preset_id, "headingChapter" | "chapterPrefix");
        self.sync_inputs_from_active_level();
        self.validation_error = None;
    }

    pub fn select_level(&mut self, next_level: u8) {
        self.flush_active_level_inputs();
        self.active_level = next_level.min(8);
        self.sync_inputs_from_active_level();
        self.validation_error = None;
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let mut cloned = self.clone();
        let start = parse_bounded_usize(&self.start_at_text, 0, 999_999, cat)? as u32;
        let left_pt =
            parse_bounded_length_pt(&self.left_indent_pt_text, LengthUnit::Pt, 0.0, 1584.0, cat)?;
        let hang_pt = parse_bounded_length_pt(
            &self.hanging_indent_pt_text,
            LengthUnit::Pt,
            0.0,
            1584.0,
            cat,
        )?;
        if self.lvl_text_input.chars().count() > 64 {
            return Err(cat.translate("dialogs.invalidNumber"));
        }
        let idx = usize::from(cloned.active_level.min(8));
        cloned.levels[idx].start = start;
        cloned.levels[idx].lvl_text = self.lvl_text_input.clone();
        cloned.levels[idx].indent_left_twips = (left_pt * TWIPS_PER_PT).round() as i32;
        cloned.levels[idx].hanging_twips = (hang_pt * TWIPS_PER_PT).round() as i32;

        let levels_json: Vec<Value> = cloned
            .levels
            .iter()
            .map(|l| {
                json!({
                    "ilvl": l.ilvl,
                    "start": l.start,
                    "numFmt": l.num_fmt,
                    "lvlText": l.lvl_text,
                    "lvlJc": l.lvl_jc,
                    "suff": l.suff,
                    "isLgl": l.is_lgl,
                    "lvlRestart": l.lvl_restart,
                    "linkedStyleId": l.linked_style_id,
                    "indentLeftTwips": l.indent_left_twips,
                    "hangingTwips": l.hanging_twips,
                })
            })
            .collect();
        let mut payload = serde_json::Map::new();
        payload.insert("levels".to_owned(), Value::Array(levels_json));
        payload.insert("initialLevel".to_owned(), json!(cloned.active_level));
        payload.insert(
            "applyToSelection".to_owned(),
            json!(cloned.apply_to_selection),
        );
        let trimmed_name = cloned.list_style_name.trim();
        if !trimmed_name.is_empty() {
            payload.insert("name".to_owned(), Value::String(trimmed_name.to_owned()));
            let style_id = if trimmed_name == cloned.loaded_style_name.trim() {
                cloned
                    .loaded_style_id
                    .clone()
                    .or_else(|| derive_style_id_from_name(trimmed_name))
            } else {
                derive_style_id_from_name(trimmed_name)
            };
            if let Some(sid) = style_id {
                payload.insert("styleId".to_owned(), Value::String(sid));
            }
        }
        Ok(cmd_req("list.multilevel", Value::Object(payload)))
    }
}
