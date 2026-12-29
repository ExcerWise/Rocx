use super::*;

impl FindReplaceDialogState {
    #[must_use]
    pub fn new(replace_mode: bool) -> Self {
        Self {
            replace_mode,
            ..Self::default()
        }
    }

    pub(crate) fn normalize_review_scope(&mut self, reviewing: bool) {
        let scope = effective_find_scope_and_options(self.scope, reviewing).0;
        if !reviewing && (scope != self.scope || !self.comment_author.is_empty()) {
            self.comment_author.clear();
            self.scope = scope;
            self.invalidate_matches();
        }
    }
    pub fn invalidate_matches(&mut self) {
        self.status_message = None;
        self.matches.clear();
        self.current_index = None;
        self.truncated = false;
        self.error_message = None;
    }

    pub fn prepare_for_dialog_open(&mut self, replace: bool, session: &EditorSession) {
        self.replace_mode = replace;
        self.invalidate_matches();
        self.status_message = None;
        self.refresh_para_styles(session);
        self.sync_texts_from_formats_if_empty();
    }

    #[must_use]
    pub fn current_match(&self) -> Option<&FindMatch> {
        self.current_index.and_then(|idx| self.matches.get(idx))
    }

    pub fn set_match_mode(&mut self, mode: FindMatchMode) {
        if self.match_mode != mode {
            self.match_mode = mode;
            self.invalidate_matches();
        }
    }

    pub fn set_scope(&mut self, scope: FindScope) {
        if self.scope != scope {
            self.scope = scope;
            self.invalidate_matches();
        }
    }

    pub fn insert_query_token(&mut self, token: &str) {
        append_syntax_token(&mut self.find_text, token);
        self.invalidate_matches();
    }

    pub fn insert_replace_token(&mut self, token: &str) {
        append_syntax_token(&mut self.replace_text, token);
    }

    pub fn set_find_font_family_text(&mut self, text: String) {
        self.find_format.font_family = trimmed_non_empty(&text);
        self.find_font_family_text = text;
        self.invalidate_matches();
    }

    pub fn set_find_font_size_text(&mut self, text: String) {
        self.find_format.font_size_pt = parse_opt_font_size_pt_silent(&text);
        self.find_font_size_text = text;
        self.invalidate_matches();
    }

    pub fn set_find_color_text(&mut self, text: String) {
        self.find_format.color_hex = parse_opt_color_silent(&text);
        self.find_color_text = text;
        self.invalidate_matches();
    }

    pub fn set_replace_font_family_text(&mut self, text: String) {
        self.replace_format.font_family = trimmed_non_empty(&text);
        self.replace_font_family_text = text;
    }

    pub fn set_replace_font_size_text(&mut self, text: String) {
        self.replace_format.font_size_pt = parse_opt_font_size_pt_silent(&text);
        self.replace_font_size_text = text;
    }

    pub fn set_replace_color_text(&mut self, text: String) {
        self.replace_format.color_hex = parse_opt_color_silent(&text);
        self.replace_color_text = text;
    }

    pub fn clear_format_filters(&mut self) {
        self.find_format = FindFormatFilter::default();
        self.replace_format = ReplaceFormatSpec::default();
        self.find_font_family_text.clear();
        self.find_font_size_text.clear();
        self.find_color_text.clear();
        self.replace_font_family_text.clear();
        self.replace_font_size_text.clear();
        self.replace_color_text.clear();
        self.invalidate_matches();
    }

    #[must_use]
    pub fn has_any_format_criteria(&self) -> bool {
        !self.find_format.is_empty()
            || !self.replace_format.is_empty()
            || !self.find_font_family_text.is_empty()
            || !self.find_font_size_text.is_empty()
            || !self.find_color_text.is_empty()
            || !self.replace_font_family_text.is_empty()
            || !self.replace_font_size_text.is_empty()
            || !self.replace_color_text.is_empty()
    }

    #[must_use]
    pub fn get_format_flag(&self, is_replace: bool, field: FormatBoolField) -> Option<bool> {
        if is_replace {
            match field {
                FormatBoolField::Bold => self.replace_format.bold,
                FormatBoolField::Italic => self.replace_format.italic,
                FormatBoolField::Underline => self.replace_format.underline,
                FormatBoolField::Strike => self.replace_format.strike,
            }
        } else {
            match field {
                FormatBoolField::Bold => self.find_format.bold,
                FormatBoolField::Italic => self.find_format.italic,
                FormatBoolField::Underline => self.find_format.underline,
                FormatBoolField::Strike => self.find_format.strike,
            }
        }
    }

    pub fn set_format_flag(&mut self, is_replace: bool, field: FormatBoolField, val: Option<bool>) {
        if is_replace {
            match field {
                FormatBoolField::Bold => self.replace_format.bold = val,
                FormatBoolField::Italic => self.replace_format.italic = val,
                FormatBoolField::Underline => self.replace_format.underline = val,
                FormatBoolField::Strike => self.replace_format.strike = val,
            }
        } else {
            match field {
                FormatBoolField::Bold => self.find_format.bold = val,
                FormatBoolField::Italic => self.find_format.italic = val,
                FormatBoolField::Underline => self.find_format.underline = val,
                FormatBoolField::Strike => self.find_format.strike = val,
            }
            self.invalidate_matches();
        }
    }

    #[must_use]
    pub fn format_para_style(&self, is_replace: bool) -> Option<&str> {
        if is_replace {
            self.replace_format.para_style_id.as_deref()
        } else {
            self.find_format.para_style_id.as_deref().or_else(|| {
                self.find_format
                    .para_style_ids
                    .as_ref()
                    .and_then(|ids| (ids.len() == 1).then(|| ids[0].as_str()))
            })
        }
    }

    #[must_use]
    pub fn is_find_para_style_selected(&self, style_id: &str) -> bool {
        self.find_format.para_style_id.as_deref() == Some(style_id)
            || self
                .find_format
                .para_style_ids
                .as_ref()
                .is_some_and(|ids| ids.iter().any(|id| id == style_id))
    }

    #[must_use]
    pub fn has_find_para_style_filter(&self) -> bool {
        self.find_format.para_style_id.is_some()
            || self
                .find_format
                .para_style_ids
                .as_ref()
                .is_some_and(|ids| !ids.is_empty())
    }

    pub fn clear_find_para_styles(&mut self) {
        self.find_format.para_style_id = None;
        self.find_format.para_style_ids = None;
        self.invalidate_matches();
    }

    pub fn toggle_find_para_style(&mut self, style_id: String) {
        let mut selected: BTreeSet<String> = self
            .find_format
            .para_style_ids
            .take()
            .unwrap_or_default()
            .into_iter()
            .collect();
        if let Some(single) = self.find_format.para_style_id.take() {
            selected.insert(single);
        }
        if !selected.remove(&style_id) {
            selected.insert(style_id);
        }
        self.find_format.para_style_ids = if selected.is_empty() {
            None
        } else {
            Some(selected.into_iter().collect())
        };
        self.invalidate_matches();
    }

    pub fn set_format_para_style(&mut self, is_replace: bool, style_id: Option<String>) {
        if is_replace {
            self.replace_format.para_style_id = style_id;
        } else {
            self.find_format.para_style_id = style_id;
            self.find_format.para_style_ids = None;
            self.invalidate_matches();
        }
    }

    pub fn refresh_para_styles(&mut self, session: &EditorSession) {
        let mut defs = list_styles(session.package());
        defs.sort_by(|a, b| {
            a.ui_priority
                .unwrap_or(999)
                .cmp(&b.ui_priority.unwrap_or(999))
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.style_id.cmp(&b.style_id))
        });
        let mut seen = BTreeSet::new();
        let mut styles: Vec<(String, String)> = defs
            .into_iter()
            .filter(|def| def.kind == StyleKind::Paragraph)
            .filter_map(|def| {
                if !seen.insert(def.style_id.clone()) {
                    return None;
                }
                let display = if def.name.trim().is_empty() {
                    def.style_id.clone()
                } else {
                    def.name
                };
                Some((def.style_id, display))
            })
            .collect();
        collect_body_para_style_ids(&session.package().main_part().root, &mut seen, &mut styles);
        self.available_para_styles = if styles.is_empty() {
            vec![("Normal".to_owned(), "Normal".to_owned())]
        } else {
            styles
        };
    }

    pub fn sync_texts_from_formats_if_empty(&mut self) {
        if self.find_font_family_text.trim().is_empty()
            && let Some(ref fam) = self.find_format.font_family
        {
            self.find_font_family_text = fam.clone();
        }
        if self.find_font_size_text.trim().is_empty()
            && let Some(sz) = self.find_format.font_size_pt
        {
            self.find_font_size_text = format_length(sz, LengthUnit::Pt);
        }
        if self.find_color_text.trim().is_empty()
            && let Some(ref color) = self.find_format.color_hex
        {
            self.find_color_text = color.clone();
        }
        if self.replace_font_family_text.trim().is_empty()
            && let Some(ref fam) = self.replace_format.font_family
        {
            self.replace_font_family_text = fam.clone();
        }
        if self.replace_font_size_text.trim().is_empty()
            && let Some(sz) = self.replace_format.font_size_pt
        {
            self.replace_font_size_text = format_length(sz, LengthUnit::Pt);
        }
        if self.replace_color_text.trim().is_empty()
            && let Some(ref color) = self.replace_format.color_hex
        {
            self.replace_color_text = color.clone();
        }
    }

    pub fn validate_format_inputs(&mut self, cat: &Catalog) -> Result<(), String> {
        if !self.find_font_family_text.trim().is_empty() {
            self.find_format.font_family = trimmed_non_empty(&self.find_font_family_text);
        }
        if !self.find_font_size_text.trim().is_empty() {
            match parse_opt_font_size_pt(&self.find_font_size_text, cat) {
                Ok(sz) => self.find_format.font_size_pt = sz,
                Err(err) => {
                    self.error_message = Some(err.clone());
                    return Err(err);
                }
            }
        }
        if !self.find_color_text.trim().is_empty() {
            match parse_opt_color(&self.find_color_text, cat) {
                Ok(col) => self.find_format.color_hex = col,
                Err(err) => {
                    self.error_message = Some(err.clone());
                    return Err(err);
                }
            }
        }
        if self.replace_mode {
            self.validate_replace_format_inputs(cat)?;
        }
        Ok(())
    }

    pub(super) fn validate_replace_format_inputs(&mut self, cat: &Catalog) -> Result<(), String> {
        if !self.replace_font_family_text.trim().is_empty() {
            self.replace_format.font_family = trimmed_non_empty(&self.replace_font_family_text);
        }
        if !self.replace_font_size_text.trim().is_empty() {
            match parse_opt_font_size_pt(&self.replace_font_size_text, cat) {
                Ok(sz) => self.replace_format.font_size_pt = sz,
                Err(err) => {
                    self.error_message = Some(err.clone());
                    return Err(err);
                }
            }
        }
        if !self.replace_color_text.trim().is_empty() {
            match parse_opt_color(&self.replace_color_text, cat) {
                Ok(col) => self.replace_format.color_hex = col,
                Err(err) => {
                    self.error_message = Some(err.clone());
                    return Err(err);
                }
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn format_summary_chips(&self, cat: &Catalog) -> Vec<String> {
        let mut chips = Vec::new();
        let find_prefix = cat.translate("findReplace.findTab");
        push_spec_chips(
            &find_prefix,
            &SpecChipSource {
                bold: self.find_format.bold,
                italic: self.find_format.italic,
                underline: self.find_format.underline,
                strike: self.find_format.strike,
                font_family: self.find_format.font_family.as_deref(),
                font_size_pt: self.find_format.font_size_pt,
                color_hex: self.find_format.color_hex.as_deref(),
                para_style_id: self.find_format.para_style_id.as_deref(),
                para_style_ids: self.find_format.para_style_ids.as_deref(),
            },
            &self.available_para_styles,
            cat,
            &mut chips,
        );
        if self.replace_mode {
            let rep_prefix = cat.translate("findReplace.replaceTab");
            push_spec_chips(
                &rep_prefix,
                &SpecChipSource {
                    bold: self.replace_format.bold,
                    italic: self.replace_format.italic,
                    underline: self.replace_format.underline,
                    strike: self.replace_format.strike,
                    font_family: self.replace_format.font_family.as_deref(),
                    font_size_pt: self.replace_format.font_size_pt,
                    color_hex: self.replace_format.color_hex.as_deref(),
                    para_style_id: self.replace_format.para_style_id.as_deref(),
                    para_style_ids: None,
                },
                &self.available_para_styles,
                cat,
                &mut chips,
            );
        }
        chips
    }

    pub(super) fn insert_common_options(&self, map: &mut Map<String, Value>) {
        map.insert("query".to_owned(), json!(self.find_text));
        map.insert("matchCase".to_owned(), json!(self.match_case));
        map.insert("wholeWord".to_owned(), json!(self.whole_word));
        map.insert("wrap".to_owned(), json!(self.wrap));
        map.insert(
            "matchMode".to_owned(),
            json!(match_mode_wire(self.match_mode)),
        );
        map.insert("scope".to_owned(), json!(scope_wire(self.scope)));
        if let Some(fmt_val) = serialize_non_empty_spec(&self.find_format) {
            map.insert("findFormat".to_owned(), fmt_val);
        }
        if matches!(
            self.scope,
            FindScope::Comments | FindScope::DocumentAndComments
        ) && let Some(author) = trimmed_non_empty(&self.comment_author)
        {
            map.insert("commentAuthor".to_owned(), json!(author));
        }
    }

    #[must_use]
    pub fn build_find_command(&self) -> CommandRequest {
        let mut map = Map::new();
        self.insert_common_options(&mut map);
        map.insert("selectMatch".to_owned(), json!(true));
        cmd_req("doc.find", Value::Object(map))
    }

    #[must_use]
    pub fn build_replace_command(&self) -> CommandRequest {
        let mut map = Map::new();
        self.insert_common_options(&mut map);
        map.insert("replacement".to_owned(), json!(self.replace_text));
        map.insert("selectNext".to_owned(), json!(true));
        if let Some(rep_val) = serialize_non_empty_spec(&self.replace_format) {
            map.insert("replaceFormat".to_owned(), rep_val);
        }
        cmd_req("doc.replace", Value::Object(map))
    }

    #[must_use]
    pub fn build_replace_all_command(&self) -> CommandRequest {
        let mut map = Map::new();
        self.insert_common_options(&mut map);
        map.insert("replacement".to_owned(), json!(self.replace_text));
        if let Some(rep_val) = serialize_non_empty_spec(&self.replace_format) {
            map.insert("replaceFormat".to_owned(), rep_val);
        }
        cmd_req("doc.replaceAll", Value::Object(map))
    }

    pub fn execute_find(
        &mut self,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<usize, String> {
        self.error_message = None;
        self.validate_format_inputs(cat)?;
        let out = match session.execute_command(self.build_find_command()) {
            Ok(out) => out,
            Err(err) => {
                let msg = err.to_string();
                self.matches.clear();
                self.current_index = None;
                self.truncated = false;
                self.error_message = Some(msg.clone());
                return Err(msg);
            }
        };
        self.matches = out
            .data
            .get("matches")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        self.truncated = out
            .data
            .get("truncated")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let cur_match: Option<FindMatch> = out
            .data
            .get("currentMatch")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok());
        self.current_index = cur_match
            .as_ref()
            .and_then(|cm| self.matches.iter().position(|m| same_find_match(m, cm)));
        if let Some(ref cm) = cur_match
            && cm.comment_id.is_some()
        {
            jump_selection_to_find_match(session, cm).map_err(|e| e.to_string())?;
        }
        if self.current_index.is_none() && !self.matches.is_empty() {
            self.current_index = Some(0);
        }
        self.update_match_status(cat);
        Ok(self.matches.len())
    }

    pub fn step_match(
        &mut self,
        session: &mut EditorSession,
        forward: bool,
        cat: &Catalog,
    ) -> Result<(), String> {
        if self.matches.is_empty() {
            let _ = self.execute_find(session, cat)?;
            return Ok(());
        }
        let len = self.matches.len();
        let next_idx = match (self.current_index, forward) {
            (None, true) => 0,
            (None, false) => len - 1,
            (Some(cur), true) => {
                if cur + 1 < len {
                    cur + 1
                } else if self.wrap {
                    0
                } else {
                    cur
                }
            }
            (Some(cur), false) => {
                if cur > 0 {
                    cur - 1
                } else if self.wrap {
                    len - 1
                } else {
                    0
                }
            }
        };
        if let Some(target) = self.matches.get(next_idx) {
            jump_selection_to_find_match(session, target).map_err(|e| e.to_string())?;
        }
        self.current_index = Some(next_idx);
        self.update_match_status(cat);
        Ok(())
    }

    pub fn execute_replace(
        &mut self,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<bool, String> {
        self.error_message = None;
        self.validate_format_inputs(cat)?;
        let out = match session.execute_command(self.build_replace_command()) {
            Ok(out) => out,
            Err(err) => {
                let msg = err.to_string();
                self.error_message = Some(msg.clone());
                return Err(msg);
            }
        };
        let replaced = out
            .data
            .get("replaced")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        let _ = self.execute_find(session, cat);
        if replaced && self.matches.is_empty() {
            self.status_message = Some(cat.translate("findReplace.replacedOne"));
        }
        Ok(replaced)
    }

    pub fn execute_replace_all(
        &mut self,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<usize, String> {
        self.error_message = None;
        self.validate_format_inputs(cat)?;
        let out = match session.execute_command(self.build_replace_all_command()) {
            Ok(out) => out,
            Err(err) => {
                let msg = err.to_string();
                self.error_message = Some(msg.clone());
                return Err(msg);
            }
        };
        let count = out
            .data
            .get("replacedCount")
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(0);
        self.matches.clear();
        self.current_index = None;
        self.truncated = false;
        self.status_message = Some(fmt_key(
            cat,
            "findReplace.replacedAll",
            &[("count", &count.to_string())],
        ));
        Ok(count)
    }

    pub(super) fn update_match_status(&mut self, cat: &Catalog) {
        if self.matches.is_empty() {
            self.status_message = Some(cat.translate("navigation.find.noResults"));
            return;
        }
        let cur = self.current_index.unwrap_or(0) + 1;
        let key = if self.truncated {
            "navigation.find.counterTruncated"
        } else {
            "navigation.find.counter"
        };
        let cur_s = cur.to_string();
        let tot_s = self.matches.len().to_string();
        self.status_message = Some(fmt_key(cat, key, &[("current", &cur_s), ("total", &tot_s)]));
    }
}
