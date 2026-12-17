use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CaptionLabelKind {
    #[default]
    Figure,
    Table,
    Equation,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptionDialogState {
    pub anchor_paragraph_id: NodeId,
    pub label_kind: CaptionLabelKind,
    pub custom_label: String,
    pub caption_text: String,
    pub position_above: bool,
    pub include_chapter_number: bool,
    pub next_seq_by_label: BTreeMap<String, u32>,
    pub validation_error: Option<String>,
}

impl Default for CaptionDialogState {
    fn default() -> Self {
        Self {
            anchor_paragraph_id: NodeId(0),
            label_kind: CaptionLabelKind::Figure,
            custom_label: String::new(),
            caption_text: String::new(),
            position_above: false,
            include_chapter_number: false,
            next_seq_by_label: BTreeMap::new(),
            validation_error: None,
        }
    }
}

impl CaptionDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let anchor_paragraph_id = session.ordered_selection().start.paragraph_id;
        let mut counts: BTreeMap<String, u32> = BTreeMap::new();
        if let Ok(layout) = session.ensure_print_layout_arc() {
            for cap in layout.caption_entries.iter() {
                let entry = counts.entry(cap.label.to_ascii_lowercase()).or_insert(0);
                *entry = (*entry).max(cap.seq_value);
            }
        }
        Self {
            anchor_paragraph_id,
            next_seq_by_label: counts,
            ..Self::default()
        }
    }

    #[must_use]
    pub fn effective_label(&self) -> String {
        match self.label_kind {
            CaptionLabelKind::Figure => "Figure".to_owned(),
            CaptionLabelKind::Table => "Table".to_owned(),
            CaptionLabelKind::Equation => "Equation".to_owned(),
            CaptionLabelKind::Custom => self.custom_label.trim().to_owned(),
        }
    }

    #[must_use]
    pub fn preview_text(&self) -> String {
        let lbl = self.effective_label();
        if lbl.is_empty() {
            return String::new();
        }
        let next_seq = self
            .next_seq_by_label
            .get(&lbl.to_ascii_lowercase())
            .copied()
            .unwrap_or(0)
            .saturating_add(1);
        let num_part = if self.include_chapter_number {
            format!("1-{next_seq}")
        } else {
            next_seq.to_string()
        };
        let body = self.caption_text.trim();
        if body.is_empty() {
            format!("{lbl} {num_part}")
        } else {
            format!("{lbl} {num_part}: {body}")
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let label = self.effective_label();
        if label.is_empty() || label.contains('"') || label.contains('\\') {
            return Err(cat.translate("dialogs.caption.invalidLabel"));
        }
        let mut params = json!({
            "label": label,
            "text": self.caption_text.trim(),
            "separator": ": ",
            "position": if self.position_above { "above" } else { "below" },
            "includeChapterNumber": self.include_chapter_number,
        });
        if self.anchor_paragraph_id.0 != 0 {
            params["anchorParagraphId"] = json!(self.anchor_paragraph_id.0);
        }
        Ok(cmd_req("insert.caption", params))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableOfFiguresDialogState {
    pub available_labels: Vec<String>,
    pub selected_label: String,
    pub include_label_and_number: bool,
    pub hyperlink: bool,
    pub validation_error: Option<String>,
}

impl Default for TableOfFiguresDialogState {
    fn default() -> Self {
        Self {
            available_labels: vec![
                "Equation".to_owned(),
                "Figure".to_owned(),
                "Table".to_owned(),
            ],
            selected_label: "Figure".to_owned(),
            include_label_and_number: true,
            hyperlink: true,
            validation_error: None,
        }
    }
}

impl TableOfFiguresDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let mut labels = BTreeSet::from([
            "Equation".to_owned(),
            "Figure".to_owned(),
            "Table".to_owned(),
        ]);
        if let Ok(layout) = session.ensure_print_layout_arc() {
            for cap in layout.caption_entries.iter() {
                labels.insert(cap.label.clone());
            }
        }
        let available_labels: Vec<String> = labels.into_iter().collect();
        Self {
            available_labels,
            ..Self::default()
        }
    }

    pub fn to_command(&self) -> Result<CommandRequest, String> {
        Ok(cmd_req(
            "insert.tableOfFigures",
            json!({
                "label": self.selected_label,
                "includeLabelAndNumber": self.include_label_and_number,
                "hyperlink": self.hyperlink,
            }),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossRefTargetItem {
    pub paragraph_id: Option<u64>,
    pub note_id: Option<i64>,
    pub bookmark: Option<String>,
    pub display: String,
    pub page_number: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossReferenceDialogState {
    pub target_kind: String,
    pub insert_as: String,
    pub hyperlink: bool,
    pub targets: Vec<CrossRefTargetItem>,
    pub selected_index: Option<usize>,
    pub validation_error: Option<String>,
}

impl Default for CrossReferenceDialogState {
    fn default() -> Self {
        Self {
            target_kind: "heading".to_owned(),
            insert_as: "text".to_owned(),
            hyperlink: true,
            targets: Vec::new(),
            selected_index: None,
            validation_error: None,
        }
    }
}

impl CrossReferenceDialogState {
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let mut st = Self::default();
        st.refresh_targets(session);
        if st.targets.is_empty() {
            st.target_kind = "caption".to_owned();
            st.refresh_targets(session);
            if st.targets.is_empty() {
                st.target_kind = "heading".to_owned();
            }
        }
        st
    }

    pub fn set_target_kind(&mut self, kind: &str, session: &mut EditorSession) {
        self.target_kind = kind.to_owned();
        let valid = self.valid_insert_as_options();
        if !valid.iter().any(|(id, _)| *id == self.insert_as) {
            self.insert_as = valid
                .first()
                .map_or_else(|| "text".to_owned(), |(id, _)| (*id).to_owned());
        }
        self.refresh_targets(session);
    }

    pub fn refresh_targets(&mut self, session: &mut EditorSession) {
        self.targets.clear();
        self.selected_index = None;
        let Ok(out) = session.execute_command(cmd_req(
            "doc.crossReferenceTargets",
            json!({ "targetKind": self.target_kind }),
        )) else {
            return;
        };
        if let Some(arr) = out.data["targets"].as_array() {
            for item in arr {
                self.targets.push(CrossRefTargetItem {
                    paragraph_id: item["paragraphId"].as_u64(),
                    note_id: item["noteId"].as_i64(),
                    bookmark: item["bookmark"].as_str().map(ToOwned::to_owned),
                    display: item["display"].as_str().unwrap_or("").to_owned(),
                    page_number: item["pageNumber"].as_str().map(ToOwned::to_owned),
                });
            }
        }
        if !self.targets.is_empty() {
            self.selected_index = Some(0);
        }
    }

    #[must_use]
    pub fn valid_insert_as_options(&self) -> &'static [(&'static str, &'static str)] {
        match self.target_kind.as_str() {
            "caption" => &[
                ("text", "dialogs.crossReference.text"),
                ("labelAndNumber", "dialogs.crossReference.labelAndNumber"),
                ("pageNumber", "dialogs.crossReference.pageNumber"),
                ("aboveBelow", "dialogs.crossReference.aboveBelow"),
            ],
            "footnote" | "endnote" => &[
                ("noteNumber", "dialogs.crossReference.noteNumber"),
                ("pageNumber", "dialogs.crossReference.pageNumber"),
                ("aboveBelow", "dialogs.crossReference.aboveBelow"),
            ],
            _ => &[
                ("text", "dialogs.crossReference.text"),
                ("pageNumber", "dialogs.crossReference.pageNumber"),
                ("aboveBelow", "dialogs.crossReference.aboveBelow"),
            ],
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let Some(target) = self.selected_index.and_then(|i| self.targets.get(i)) else {
            return Err(cat.translate("dialogs.crossReference.noTarget"));
        };
        let mut params = json!({
            "targetKind": self.target_kind,
            "insertAs": self.insert_as,
            "hyperlink": self.hyperlink,
        });
        if let Some(pid) = target.paragraph_id {
            params["paragraphId"] = json!(pid);
        }
        if let Some(ref bm) = target.bookmark {
            params["bookmark"] = json!(bm);
        }
        if let Some(nid) = target.note_id {
            params["noteId"] = json!(nid);
        }
        Ok(cmd_req("insert.crossReference", params))
    }
}
