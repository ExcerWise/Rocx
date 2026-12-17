use super::*;

/// Target element categories supported by `nav.goTo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum GoToTargetKind {
    #[default]
    Page,
    Section,
    Line,
    Bookmark,
    Heading,
    Table,
    Graphic,
    Comment,
    Footnote,
    Endnote,
}

impl GoToTargetKind {
    /// All supported `Go To` targets in display order.
    pub const ALL: [Self; 10] = [
        Self::Page,
        Self::Section,
        Self::Line,
        Self::Bookmark,
        Self::Heading,
        Self::Table,
        Self::Graphic,
        Self::Comment,
        Self::Footnote,
        Self::Endnote,
    ];

    /// Canonical `kind` string expected by `nav.goTo`.
    #[must_use]
    pub const fn as_cmd_kind(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Section => "section",
            Self::Line => "line",
            Self::Bookmark => "bookmark",
            Self::Heading => "heading",
            Self::Table => "table",
            Self::Graphic => "graphic",
            Self::Comment => "comment",
            Self::Footnote => "footnote",
            Self::Endnote => "endnote",
        }
    }

    /// Localized label key for this target.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Page => "dialogs.goTo.targetPage",
            Self::Section => "dialogs.goTo.targetSection",
            Self::Line => "dialogs.goTo.targetLine",
            Self::Bookmark => "dialogs.goTo.targetBookmark",
            Self::Heading => "dialogs.goTo.targetHeading",
            Self::Table => "dialogs.goTo.targetTable",
            Self::Graphic => "dialogs.goTo.targetGraphic",
            Self::Comment => "dialogs.goTo.targetComment",
            Self::Footnote => "dialogs.goTo.targetFootnote",
            Self::Endnote => "dialogs.goTo.targetEndnote",
        }
    }

    /// Bundled Lucide icon representing this Go To target.
    #[must_use]
    pub const fn icon(self) -> IconName {
        match self {
            Self::Page => IconName::FileText,
            Self::Section => IconName::Columns2,
            Self::Line => IconName::ListOrdered,
            Self::Bookmark => IconName::Bookmark,
            Self::Heading => IconName::ListTree,
            Self::Table => IconName::Table,
            Self::Graphic => IconName::Image,
            Self::Comment => IconName::MessagesSquare,
            Self::Footnote => IconName::PanelBottomOpen,
            Self::Endnote => IconName::ListEnd,
        }
    }

    /// Returns `true` for document-defined targets that present a selectable object list.
    #[must_use]
    pub const fn uses_object_list(self) -> bool {
        !matches!(self, Self::Page | Self::Line)
    }
}

/// Selectable document entry displayed for document-defined `Go To` target kinds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoToObjectItem {
    pub label: String,
    pub detail: String,
    pub target_value: String,
    pub paragraph_id: Option<u64>,
    pub utf16_offset: Option<usize>,
}

/// Modal state backing `ActiveDialog::GoTo` (`Ctrl+G`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GoToDialogState {
    pub target_kind: GoToTargetKind,
    pub input_text: String,
    pub bookmarks: Vec<String>,
    pub objects_by_kind: std::collections::BTreeMap<GoToTargetKind, Vec<GoToObjectItem>>,
    pub selected_object_index: Option<usize>,
    pub validation_error: Option<String>,
}

impl GoToDialogState {
    pub(super) fn default_input_for_target(&self, kind: GoToTargetKind) -> String {
        if kind == GoToTargetKind::Bookmark {
            self.bookmarks.first().cloned().unwrap_or_default()
        } else {
            "1".to_owned()
        }
    }

    /// Initializes `GoToDialogState` from `session` and previously remembered per-target values.
    #[must_use]
    pub fn prepare_from_session(
        session: &EditorSession,
        remembered: &std::collections::BTreeMap<GoToTargetKind, String>,
        last_target: GoToTargetKind,
    ) -> Self {
        let mut state = Self::from_session(session);
        state.target_kind = last_target;
        state.input_text = remembered
            .get(&last_target)
            .filter(|v| !v.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| state.default_input_for_target(last_target));
        state.sync_selection_from_input();
        state
    }

    pub(super) fn sync_selection_from_input(&mut self) {
        if !self.target_kind.uses_object_list() {
            self.selected_object_index = None;
            return;
        }
        let items = self.objects_by_kind.get(&self.target_kind);
        let Some(items) = items else {
            self.selected_object_index = None;
            return;
        };
        if items.is_empty() {
            self.selected_object_index = None;
            return;
        }
        let needle = self.input_text.trim().trim_start_matches('#');
        let matched = items.iter().position(|item| item.target_value == needle);
        self.selected_object_index = matched.or(Some(0));
    }

    /// Populates selectable object lists from the document's `ObjectNavigatorModel`.
    pub fn populate_from_navigator(
        &mut self,
        nav: &crate::ui::object_navigator::ObjectNavigatorModel,
    ) {
        use crate::ui::object_navigator::NavigatorObjectKind;

        let map_cat = |cat_kind: NavigatorObjectKind| -> Vec<GoToObjectItem> {
            let Some(group) = nav.categories.iter().find(|g| g.kind == cat_kind) else {
                return Vec::new();
            };
            group
                .items
                .iter()
                .enumerate()
                .map(|(idx, item)| GoToObjectItem {
                    label: item.label.clone(),
                    detail: item.detail.clone(),
                    target_value: item
                        .bookmark_name
                        .clone()
                        .unwrap_or_else(|| (idx + 1).to_string()),
                    paragraph_id: item.target_paragraph_id.map(|id| id.0),
                    utf16_offset: None,
                })
                .collect()
        };

        self.objects_by_kind.insert(
            GoToTargetKind::Section,
            map_cat(NavigatorObjectKind::Sections),
        );
        let nav_bookmarks = map_cat(NavigatorObjectKind::Bookmarks);
        if !nav_bookmarks.is_empty() {
            self.objects_by_kind
                .insert(GoToTargetKind::Bookmark, nav_bookmarks);
        }
        self.objects_by_kind
            .insert(GoToTargetKind::Table, map_cat(NavigatorObjectKind::Tables));
        self.objects_by_kind.insert(
            GoToTargetKind::Graphic,
            map_cat(NavigatorObjectKind::Images),
        );
        self.objects_by_kind.insert(
            GoToTargetKind::Comment,
            map_cat(NavigatorObjectKind::Comments),
        );
        self.objects_by_kind.insert(
            GoToTargetKind::Footnote,
            map_cat(NavigatorObjectKind::Footnotes),
        );
        self.objects_by_kind.insert(
            GoToTargetKind::Endnote,
            map_cat(NavigatorObjectKind::Endnotes),
        );

        let headings: Vec<GoToObjectItem> = nav
            .heading_stats
            .iter()
            .enumerate()
            .map(|(idx, h)| GoToObjectItem {
                label: if h.title.is_empty() {
                    format!("Heading {}", idx + 1)
                } else {
                    h.title.clone()
                },
                detail: format!("H{}", h.level),
                target_value: (idx + 1).to_string(),
                paragraph_id: Some(h.target_paragraph_id.0),
                utf16_offset: Some(0),
            })
            .collect();
        self.objects_by_kind
            .insert(GoToTargetKind::Heading, headings);
        self.sync_selection_from_input();
    }

    /// Switches target category while persisting the outgoing value and restoring the saved one.
    pub fn switch_target(
        &mut self,
        next_kind: GoToTargetKind,
        remembered: &mut std::collections::BTreeMap<GoToTargetKind, String>,
        last_target: &mut GoToTargetKind,
    ) {
        if self.target_kind != next_kind {
            remembered.insert(self.target_kind, self.input_text.clone());
            self.target_kind = next_kind;
            *last_target = next_kind;
            self.input_text = remembered
                .get(&next_kind)
                .filter(|v| !v.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| self.default_input_for_target(next_kind));
            self.sync_selection_from_input();
        }
        self.validation_error = None;
    }

    /// Initializes `GoToDialogState` from `session` (loading sorted body bookmark names).
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let bookmarks: Vec<String> = session
            .store()
            .body()
            .index()
            .bookmarks()
            .keys()
            .cloned()
            .collect();
        let mut objects_by_kind = std::collections::BTreeMap::new();
        if !bookmarks.is_empty() {
            objects_by_kind.insert(
                GoToTargetKind::Bookmark,
                bookmarks
                    .iter()
                    .map(|name| GoToObjectItem {
                        label: name.clone(),
                        detail: String::new(),
                        target_value: name.clone(),
                        paragraph_id: None,
                        utf16_offset: None,
                    })
                    .collect(),
            );
        }
        Self {
            target_kind: GoToTargetKind::Page,
            input_text: "1".to_owned(),
            bookmarks,
            objects_by_kind,
            selected_object_index: None,
            validation_error: None,
        }
    }

    /// Builds an absolute, relative (`+N`/`-N`), selected object, or bookmark `nav.goTo` command.
    pub fn build_value_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        if self.target_kind.uses_object_list()
            && let Some(idx) = self.selected_object_index
            && let Some(item) = self
                .objects_by_kind
                .get(&self.target_kind)
                .and_then(|list| list.get(idx))
        {
            if self.target_kind == GoToTargetKind::Bookmark {
                return Ok(cmd_req(
                    "nav.goTo",
                    json!({
                        "kind": "bookmark",
                        "name": item.target_value,
                    }),
                ));
            }
            if let Some(pid) = item.paragraph_id {
                return Ok(cmd_req(
                    "nav.goTo",
                    json!({
                        "kind": self.target_kind.as_cmd_kind(),
                        "paragraphId": pid,
                        "utf16Offset": item.utf16_offset.unwrap_or(0),
                    }),
                ));
            }
            let num: u64 = item.target_value.parse().unwrap_or(1);
            return Ok(cmd_req(
                "nav.goTo",
                json!({
                    "kind": self.target_kind.as_cmd_kind(),
                    "value": num,
                }),
            ));
        }
        let trimmed = self.input_text.trim();
        if self.target_kind == GoToTargetKind::Bookmark {
            let name = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
            if name.is_empty() || name.chars().any(char::is_control) {
                return Err(cat.translate("dialogs.goTo.invalidInput"));
            }
            return Ok(cmd_req(
                "nav.goTo",
                json!({
                    "kind": "bookmark",
                    "name": name,
                }),
            ));
        }
        let Some(value) = parse_go_to_numeric_value(trimmed) else {
            return Err(cat.translate("dialogs.goTo.invalidInput"));
        };
        Ok(cmd_req(
            "nav.goTo",
            json!({
                "kind": self.target_kind.as_cmd_kind(),
                "value": value,
            }),
        ))
    }

    /// Builds a `previous` or `next` step `nav.goTo` command for `target_kind`.
    #[must_use]
    pub fn build_step_command(&self, next: bool) -> CommandRequest {
        cmd_req(
            "nav.goTo",
            json!({
                "kind": self.target_kind.as_cmd_kind(),
                "direction": if next { "next" } else { "prev" },
            }),
        )
    }
}
