use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IndexEntryOptionMode {
    #[default]
    CurrentPage,
    CrossReference,
    BookmarkRange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkIndexEntryDialogState {
    pub main_entry: String,
    pub sub_entry: String,
    pub option_mode: IndexEntryOptionMode,
    pub cross_ref_text: String,
    pub available_bookmarks: Vec<String>,
    pub selected_bookmark: Option<String>,
    pub bold_page: bool,
    pub italic_page: bool,
    pub validation_error: Option<String>,
}

impl Default for MarkIndexEntryDialogState {
    fn default() -> Self {
        Self {
            main_entry: String::new(),
            sub_entry: String::new(),
            option_mode: IndexEntryOptionMode::CurrentPage,
            cross_ref_text: "See ".to_owned(),
            available_bookmarks: Vec::new(),
            selected_bookmark: None,
            bold_page: false,
            italic_page: false,
            validation_error: None,
        }
    }
}

impl MarkIndexEntryDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let main_entry = selected_paragraph_snippet(session).trim().to_owned();
        let available_bookmarks = collect_document_bookmarks(session);
        let selected_bookmark = available_bookmarks.first().cloned();
        Self {
            main_entry,
            available_bookmarks,
            selected_bookmark,
            ..Self::default()
        }
    }

    pub fn to_command(&self, mark_all: bool, cat: &Catalog) -> Result<CommandRequest, String> {
        let main = self.main_entry.trim();
        if main.is_empty() {
            return Err(cat.translate("dialogs.markIndexEntry.invalidMain"));
        }
        let mut params = json!({
            "mainEntry": main,
            "bold": self.bold_page,
            "italic": self.italic_page,
            "markAll": mark_all,
        });
        let sub = self.sub_entry.trim();
        if !sub.is_empty() {
            params["subEntry"] = json!(sub);
        }
        match self.option_mode {
            IndexEntryOptionMode::CurrentPage => {}
            IndexEntryOptionMode::CrossReference => {
                let cr = self.cross_ref_text.trim();
                if cr.is_empty() || cr.eq_ignore_ascii_case("see") {
                    return Err(cat.translate("dialogs.markIndexEntry.invalidCrossRef"));
                }
                params["crossRef"] = json!(cr);
            }
            IndexEntryOptionMode::BookmarkRange => {
                let Some(ref bm) = self.selected_bookmark else {
                    return Err(cat.translate("dialogs.markIndexEntry.invalidBookmark"));
                };
                if bm.trim().is_empty() {
                    return Err(cat.translate("dialogs.markIndexEntry.invalidBookmark"));
                }
                params["rangeBookmark"] = json!(bm.trim());
            }
        }
        Ok(cmd_req("insert.markIndexEntry", params))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkTocEntryDialogState {
    pub entry_text: String,
    pub identifier: String,
    pub level: u8,
    pub validation_error: Option<String>,
}

impl Default for MarkTocEntryDialogState {
    fn default() -> Self {
        Self {
            entry_text: String::new(),
            identifier: "C".to_owned(),
            level: 1,
            validation_error: None,
        }
    }
}

impl MarkTocEntryDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let entry_text = selected_paragraph_snippet(session).trim().to_owned();
        Self {
            entry_text,
            ..Self::default()
        }
    }

    pub fn set_level(&mut self, level: u8) {
        self.level = level.clamp(1, 9);
        self.validation_error = None;
    }

    pub fn step_level(&mut self, up: bool) {
        self.level = if up {
            self.level.saturating_add(1).min(9)
        } else {
            self.level.saturating_sub(1).max(1)
        };
        self.validation_error = None;
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let text = self.entry_text.trim();
        if text.is_empty() {
            return Err(cat.translate("dialogs.markTocEntry.invalidEntry"));
        }
        let ident = self.identifier.trim();
        if ident.len() != 1 || !ident.chars().all(|c| c.is_ascii_alphabetic()) {
            return Err(cat.translate("dialogs.markTocEntry.invalidIdentifier"));
        }
        let level = self.level.clamp(1, 9);
        Ok(cmd_req(
            "insert.markTcEntry",
            json!({
                "text": text,
                "level": level,
                "identifier": ident.to_ascii_uppercase(),
            }),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertIndexPreviewRow {
    pub text: String,
    pub style_id: String,
    pub is_heading: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertIndexDialogState {
    pub columns_text: String,
    pub run_in: bool,
    pub heading_letter: bool,
    pub entries_snapshot: Vec<CollectedIndexEntry>,
    pub bookmarks_snapshot: BTreeMap<String, BookmarkPageLocation>,
    pub preview_rows: Vec<InsertIndexPreviewRow>,
    pub validation_error: Option<String>,
}

impl Default for InsertIndexDialogState {
    fn default() -> Self {
        let mut st = Self {
            columns_text: "2".to_owned(),
            run_in: false,
            heading_letter: true,
            entries_snapshot: Vec::new(),
            bookmarks_snapshot: BTreeMap::new(),
            preview_rows: Vec::new(),
            validation_error: None,
        };
        st.recompute_preview();
        st
    }
}

impl InsertIndexDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let mut st = Self::default();
        st.refresh_from_session(session);
        st
    }

    pub fn refresh_from_session(&mut self, session: &mut EditorSession) {
        if let Ok(layout) = session.ensure_print_layout_arc() {
            self.entries_snapshot = layout.index_entries.to_vec();
            self.bookmarks_snapshot = layout.bookmarks.clone();
        }
        self.validation_error = None;
        self.recompute_preview();
    }

    #[must_use]
    pub fn columns_clamped(&self) -> u8 {
        self.columns_text
            .trim()
            .parse::<u8>()
            .map_or(2, |n| n.clamp(1, 4))
    }

    pub fn recompute_preview(&mut self) {
        let spec = IndexSpec {
            columns: self.columns_clamped(),
            heading_template: self.heading_letter.then(|| "A".to_owned()),
            separator: ", ".to_owned(),
            run_in: self.run_in,
            entry_type: None,
        };
        let samples = sample_index_preview_entries();
        let src: &[CollectedIndexEntry] = if self.entries_snapshot.is_empty() {
            &samples
        } else {
            &self.entries_snapshot
        };
        let groups = build_alphabetical_index_entries(src, &spec, &self.bookmarks_snapshot);
        self.preview_rows = format_index_paragraphs(&groups, &spec)
            .into_iter()
            .take(10)
            .map(|p| InsertIndexPreviewRow {
                text: p.text,
                style_id: p.style_id,
                is_heading: p.is_heading,
            })
            .collect();
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let cols_usize = parse_bounded_usize(&self.columns_text, 1, 4, cat)?;
        let cols =
            u8::try_from(cols_usize).map_err(|_| cat.translate("dialogs.insertIndex.columns"))?;
        Ok(cmd_req(
            "insert.index",
            json!({
                "columns": cols,
                "headingLetter": self.heading_letter,
                "runIn": self.run_in,
            }),
        ))
    }
}
