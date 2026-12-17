use super::*;

/// Modal state backing [`crate::state::ActiveDialog::TableFormula`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableFormulaDialogState {
    pub formula_text: String,
    pub number_format: String,
    pub lang_tag: String,
    pub preview_result: String,
    pub preview_is_error: bool,
    pub target_cell_id: Option<rocx_contracts::NodeId>,
    pub table_id: Option<rocx_contracts::NodeId>,
    pub row_index: usize,
    pub col_index: usize,
    pub validation_error: Option<String>,
}

impl Default for TableFormulaDialogState {
    fn default() -> Self {
        Self {
            formula_text: "=SUM(ABOVE)".to_owned(),
            number_format: "General".to_owned(),
            lang_tag: "en-US".to_owned(),
            preview_result: "0".to_owned(),
            preview_is_error: false,
            target_cell_id: None,
            table_id: None,
            row_index: 0,
            col_index: 0,
            validation_error: None,
        }
    }
}

impl TableFormulaDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self {
            lang_tag: resolve_caret_formatting(session)
                .proofing_lang
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| session.locale().bcp47_tag().to_owned()),
            ..Self::default()
        };
        if let Some((tbl, cell_id)) = find_session_table_and_cell(session) {
            let grid = rocx_store::extract_table_formula_grid(tbl);
            let (row, col) = grid.cell_position(cell_id).unwrap_or((0, 0));
            st.table_id = Some(tbl.id);
            st.target_cell_id = Some(cell_id);
            st.row_index = row;
            st.col_index = col;
            if let Some((existing, pic)) = grid.cell_formula(row, col) {
                st.formula_text = rocx_store::strip_formula_picture(existing);
                st.number_format = pic.unwrap_or("General").to_owned();
            } else {
                st.formula_text = grid.suggest_default_formula(row, col).to_owned();
                st.number_format = "General".to_owned();
            }
        }
        st.refresh_preview(session);
        st
    }

    pub fn refresh_preview(&mut self, session: &EditorSession) {
        let fmt_opt = self.effective_number_format();
        let grid = self
            .table_id
            .and_then(|tid| {
                story_part_ref(session.package(), session.selection().story())
                    .and_then(|part| find_element_in_part(part, tid))
            })
            .map(rocx_store::extract_table_formula_grid)
            .unwrap_or_default();
        let res = rocx_store::evaluate_table_cell_formula(
            &grid,
            self.row_index,
            self.col_index,
            &self.formula_text,
            fmt_opt,
        );
        self.preview_is_error = res.starts_with('!');
        self.preview_result = res;
    }

    #[must_use]
    pub fn effective_number_format(&self) -> Option<&str> {
        let trimmed = self.number_format.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("General") {
            None
        } else {
            Some(trimmed)
        }
    }

    pub fn apply_function_chip(&mut self, func_name: &str, session: &EditorSession) -> String {
        let upper = func_name.trim().to_ascii_uppercase();
        let cur = self.formula_text.trim();
        let default_dir = if cur.to_ascii_uppercase().contains("LEFT") {
            "LEFT"
        } else {
            "ABOVE"
        };
        let next = if upper == "IF" {
            "=IF(A1>0, 1, 0)".to_owned()
        } else if upper == "ROUND" {
            let inner =
                extract_first_fn_inner(cur).unwrap_or_else(|| format!("SUM({default_dir})"));
            let wrapped = if matches!(
                inner.trim().to_ascii_uppercase().as_str(),
                "ABOVE" | "BELOW" | "LEFT" | "RIGHT"
            ) {
                format!("SUM({})", inner.trim())
            } else {
                inner
            };
            format!("=ROUND({wrapped}, 2)")
        } else {
            let arg = extract_first_fn_inner(cur).unwrap_or_else(|| default_dir.to_owned());
            format!("={upper}({arg})")
        };
        self.formula_text = next.clone();
        self.validation_error = None;
        self.refresh_preview(session);
        next
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let trimmed = self.formula_text.trim();
        let fmt_opt = self.effective_number_format();
        let full_check = match fmt_opt {
            Some(fmt) => {
                if fmt.contains('"') {
                    return Err(cat.translate("dialogs.tableFormula.invalidFormula"));
                }
                let base = rocx_store::strip_formula_picture(trimmed);
                format!("{base} \\# \"{fmt}\"")
            }
            None => trimmed.to_owned(),
        };
        if !trimmed.starts_with('=') || !rocx_store::is_allowed_formula_instruction(&full_check) {
            return Err(cat.translate("dialogs.tableFormula.invalidFormula"));
        }
        let mut params = serde_json::Map::new();
        params.insert("formula".to_owned(), json!(trimmed));
        if let Some(fmt) = fmt_opt {
            params.insert("numberFormat".to_owned(), json!(fmt));
        }
        if let Some(cid) = self.target_cell_id {
            params.insert("cellId".to_owned(), json!(cid.0));
        }
        Ok(cmd_req("table.formula", Value::Object(params)))
    }
}

/// One editable sort criterion row in [`TableSortDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableSortKeyState {
    pub column_index: usize,
    pub sort_type: TableSortType,
    pub direction: TableSortDirection,
}

impl Default for TableSortKeyState {
    fn default() -> Self {
        Self {
            column_index: 0,
            sort_type: TableSortType::Text,
            direction: TableSortDirection::Ascending,
        }
    }
}

/// Modal state backing [`crate::state::ActiveDialog::TableSort`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableSortDialogState {
    pub table_id: Option<NodeId>,
    pub column_count: usize,
    pub header_labels: Vec<String>,
    pub keys: [TableSortKeyState; 3],
    pub active_levels: usize,
    pub has_header_row: bool,
    pub case_sensitive: bool,
    pub validation_error: Option<String>,
}

impl Default for TableSortDialogState {
    fn default() -> Self {
        Self {
            table_id: None,
            column_count: 1,
            header_labels: Vec::new(),
            keys: [
                TableSortKeyState::default(),
                TableSortKeyState::default(),
                TableSortKeyState::default(),
            ],
            active_levels: 1,
            has_header_row: false,
            case_sensitive: false,
            validation_error: None,
        }
    }
}

impl TableSortDialogState {
    /// Hydrates sort dialog options from the enclosing table in `session`.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self::default();
        if let Some((tbl, _)) = find_session_table_and_cell(session) {
            let grid = rocx_store::extract_table_formula_grid(tbl);
            let (cols, headers) = if grid.num_cols > 0 {
                let c = grid.num_cols;
                let h = (0..c)
                    .map(|col| {
                        grid.cell_text(0, col)
                            .map_or_else(String::new, |s| s.trim().to_owned())
                    })
                    .collect();
                (c, h)
            } else {
                let c = fallback_table_col_count(tbl);
                let h = first_row_cell_texts(tbl, c);
                (c, h)
            };
            st.table_id = Some(tbl.id);
            st.column_count = cols;
            st.has_header_row = first_row_has_tbl_header(tbl);
            st.header_labels = headers;
            if cols > 1 {
                st.keys[1].column_index = 1;
            }
            if cols > 2 {
                st.keys[2].column_index = 2;
            }
        }
        st
    }

    #[must_use]
    pub fn column_label(&self, col_idx: usize, cat: &Catalog) -> String {
        if self.has_header_row
            && let Some(hdr) = self.header_labels.get(col_idx)
            && !hdr.is_empty()
        {
            return hdr.clone();
        }
        let idx_str = (col_idx + 1).to_string();
        cat.format("dialogs.tableSort.column", &[("index", &idx_str)])
            .unwrap_or_else(|_| format!("Column {idx_str}"))
    }

    pub fn add_level(&mut self) {
        if self.active_levels < 3 {
            self.active_levels += 1;
        }
    }

    pub fn remove_level(&mut self) {
        if self.active_levels > 1 {
            self.active_levels -= 1;
        }
    }

    pub fn to_command(&self, _cat: &Catalog) -> Result<CommandRequest, String> {
        let count = self.active_levels.clamp(1, 3);
        let keys_json: Vec<Value> = self.keys[..count]
            .iter()
            .map(|k| {
                let sort_type = match k.sort_type {
                    TableSortType::Text => "text",
                    TableSortType::Number => "number",
                    TableSortType::Date => "date",
                };
                let direction = match k.direction {
                    TableSortDirection::Ascending => "asc",
                    TableSortDirection::Descending => "desc",
                };
                json!({
                    "columnIndex": k.column_index.min(self.column_count.saturating_sub(1)),
                    "sortType": sort_type,
                    "direction": direction,
                })
            })
            .collect();
        let mut params = serde_json::Map::new();
        if let Some(tid) = self.table_id {
            params.insert("tableId".to_owned(), json!(tid.0));
        }
        params.insert("keys".to_owned(), Value::Array(keys_json));
        params.insert("hasHeaderRow".to_owned(), json!(self.has_header_row));
        params.insert("caseSensitive".to_owned(), json!(self.case_sensitive));
        Ok(cmd_req("table.sort", Value::Object(params)))
    }
}

/// Separator choice in [`ConvertTextTableDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConvertSeparatorKind {
    #[default]
    Tab,
    Comma,
    Paragraph,
    Other,
}

/// Modal state backing [`crate::state::ActiveDialog::ConvertTextTable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertTextTableDialogState {
    pub table_to_text: bool,
    pub table_id: Option<NodeId>,
    pub paragraph_ids: Vec<NodeId>,
    pub paragraph_texts: Vec<String>,
    pub separator_kind: ConvertSeparatorKind,
    pub custom_char_text: String,
    pub column_count_text: String,
    pub detected_rows: usize,
    pub detected_cols: usize,
    pub validation_error: Option<String>,
}

impl Default for ConvertTextTableDialogState {
    fn default() -> Self {
        Self {
            table_to_text: false,
            table_id: None,
            paragraph_ids: Vec::new(),
            paragraph_texts: Vec::new(),
            separator_kind: ConvertSeparatorKind::Tab,
            custom_char_text: ";".to_owned(),
            column_count_text: "1".to_owned(),
            detected_rows: 1,
            detected_cols: 1,
            validation_error: None,
        }
    }
}

impl ConvertTextTableDialogState {
    /// Hydrates Convert Text <-> Table modal state from `session`.
    #[must_use]
    pub fn from_session(session: &EditorSession, table_to_text: bool) -> Self {
        let mut st = Self {
            table_to_text,
            ..Self::default()
        };
        if table_to_text {
            if let Some((tbl, _)) = find_session_table_and_cell(session) {
                st.table_id = Some(tbl.id);
            }
            st.separator_kind = ConvertSeparatorKind::Tab;
            return st;
        }
        let (ids, texts) = collect_selected_paragraphs_for_dialog(session);
        let has_tab = texts.iter().any(|t| t.contains('\t'));
        let has_comma = texts.iter().any(|t| t.contains(','));
        st.separator_kind = if has_tab {
            ConvertSeparatorKind::Tab
        } else if has_comma {
            ConvertSeparatorKind::Comma
        } else {
            ConvertSeparatorKind::Paragraph
        };
        st.paragraph_ids = ids;
        st.paragraph_texts = texts;
        st.sync_auto_columns_and_preview();
        st
    }

    pub(super) fn resolve_separator(&self, cat: &Catalog) -> Result<TextTableSeparator, String> {
        match self.separator_kind {
            ConvertSeparatorKind::Tab => Ok(TextTableSeparator::Tab),
            ConvertSeparatorKind::Comma => Ok(TextTableSeparator::Comma),
            ConvertSeparatorKind::Paragraph => Ok(TextTableSeparator::Paragraph),
            ConvertSeparatorKind::Other => {
                let mut chars = self.custom_char_text.chars();
                let Some(ch) = chars.next() else {
                    return Err(cat.translate("dialogs.convertTextTable.invalidCustomChar"));
                };
                if chars.next().is_some() {
                    return Err(cat.translate("dialogs.convertTextTable.invalidCustomChar"));
                }
                let sep = TextTableSeparator::Other(ch);
                if sep.validate().is_err() {
                    return Err(cat.translate("dialogs.convertTextTable.invalidCustomChar"));
                }
                Ok(sep)
            }
        }
    }

    pub(super) fn natural_column_count(&self) -> usize {
        match self.separator_kind {
            ConvertSeparatorKind::Paragraph => 1,
            ConvertSeparatorKind::Tab => self
                .paragraph_texts
                .iter()
                .map(|t| t.split('\t').count())
                .max()
                .unwrap_or(1)
                .clamp(1, 63),
            ConvertSeparatorKind::Comma => self
                .paragraph_texts
                .iter()
                .map(|t| t.split(',').count())
                .max()
                .unwrap_or(1)
                .clamp(1, 63),
            ConvertSeparatorKind::Other => {
                let mut chars = self.custom_char_text.chars();
                let Some(ch) = chars.next().filter(|_| chars.next().is_none()) else {
                    return 1;
                };
                self.paragraph_texts
                    .iter()
                    .map(|t| t.split(ch).count())
                    .max()
                    .unwrap_or(1)
                    .clamp(1, 63)
            }
        }
    }

    /// Recomputes `column_count_text` and `(detected_rows, detected_cols)` after changing separator.
    pub fn sync_auto_columns_and_preview(&mut self) {
        let natural = self.natural_column_count();
        self.column_count_text = natural.to_string();
        self.recompute_preview();
    }

    /// Updates `(detected_rows, detected_cols)` from current separator and `column_count_text`.
    pub fn recompute_preview(&mut self) {
        let para_count = self.paragraph_texts.len().max(1);
        let explicit_cols = self
            .column_count_text
            .trim()
            .parse::<usize>()
            .ok()
            .filter(|&n| (1..=63).contains(&n));
        match self.separator_kind {
            ConvertSeparatorKind::Paragraph => {
                let cols = explicit_cols.unwrap_or(1);
                self.detected_cols = cols;
                self.detected_rows = para_count.div_ceil(cols);
            }
            _ => {
                let natural = self.natural_column_count();
                self.detected_cols = explicit_cols.unwrap_or(natural);
                self.detected_rows = para_count;
            }
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let sep = self.resolve_separator(cat)?;
        let (sep_str, custom_char) = match sep {
            TextTableSeparator::Tab => ("tab", None),
            TextTableSeparator::Comma => ("comma", None),
            TextTableSeparator::Paragraph => ("paragraph", None),
            TextTableSeparator::Other(ch) => ("other", Some(ch.to_string())),
        };
        let mut params = serde_json::Map::new();
        params.insert("separator".to_owned(), json!(sep_str));
        if let Some(ch) = custom_char {
            params.insert("customChar".to_owned(), json!(ch));
        }
        if self.table_to_text {
            if let Some(tid) = self.table_id {
                params.insert("tableId".to_owned(), json!(tid.0));
            }
            return Ok(cmd_req("table.convertTableToText", Value::Object(params)));
        }
        let cols = parse_bounded_usize(&self.column_count_text, 1, 63, cat)
            .map_err(|_| cat.translate("dialogs.convertTextTable.invalidCols"))?;
        if !self.paragraph_ids.is_empty() {
            let ids: Vec<u64> = self.paragraph_ids.iter().map(|id| id.0).collect();
            params.insert("paragraphIds".to_owned(), json!(ids));
        }
        params.insert("columnCount".to_owned(), json!(cols));
        Ok(cmd_req("table.convertTextToTable", Value::Object(params)))
    }
}
