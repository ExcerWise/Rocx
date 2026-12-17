use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HyperlinkDialogState {
    pub text: String,
    pub url: String,
    pub anchor: String,
    pub tooltip: String,
    pub validation_error: Option<String>,
}

impl HyperlinkDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self {
            text: selected_paragraph_snippet(session),
            url: String::new(),
            anchor: String::new(),
            tooltip: String::new(),
            validation_error: None,
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let raw_url = self.url.trim();
        let raw_anchor = self.anchor.trim();
        let (url_opt, anchor_opt) = if !raw_url.is_empty() {
            match InsertSpecialDialogsState::validate_hyperlink_url(raw_url, cat)? {
                Some(SafeClickLink::ExternalUrl(u)) => (Some(u), non_empty_owned(raw_anchor)),
                Some(SafeClickLink::InternalBookmark(bm)) => (None, Some(bm)),
                None => return Err(cat.translate("hyperlink.unsafeScheme")),
            }
        } else if !raw_anchor.is_empty() {
            let clean = raw_anchor.strip_prefix('#').unwrap_or(raw_anchor);
            if clean.is_empty() || clean.chars().any(char::is_control) {
                return Err(cat.translate("hyperlink.unsafeScheme"));
            }
            (None, Some(clean.to_owned()))
        } else {
            return Err(cat.translate("hyperlinkPopup.refused"));
        };

        let mut params = serde_json::Map::new();
        if let Some(u) = url_opt {
            params.insert("url".to_owned(), json!(u));
        }
        if let Some(a) = anchor_opt {
            params.insert("anchor".to_owned(), json!(a));
        }
        if !self.text.trim().is_empty() {
            params.insert("text".to_owned(), json!(self.text.trim()));
        }
        if !self.tooltip.trim().is_empty() {
            params.insert("tooltip".to_owned(), json!(self.tooltip.trim()));
        }
        Ok(cmd_req("insert.hyperlink", Value::Object(params)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BookmarkDialogState {
    pub name: String,
    pub existing: Vec<String>,
    pub selected: Option<String>,
    pub validation_error: Option<String>,
}

impl BookmarkDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let existing = collect_document_bookmarks(session);
        let selected = existing.first().cloned();
        Self {
            name: String::new(),
            existing,
            selected,
            validation_error: None,
        }
    }

    /// Returns whether the bookmark name is non-empty after trimming.
    #[must_use]
    pub fn can_add(&self) -> bool {
        !self.name.trim().is_empty()
    }

    pub fn validate_name(&self, cat: &Catalog) -> Result<String, String> {
        let trimmed = self.name.trim();
        if trimmed.is_empty() {
            return Err(cat.translate("dialogs.bookmark.nameEmpty"));
        }
        if trimmed.chars().count() > 40 {
            return Err(cat.translate("dialogs.bookmark.nameTooLong"));
        }
        let mut chars = trimmed.chars();
        if !chars.next().is_some_and(char::is_alphabetic) {
            return Err(cat.translate("dialogs.bookmark.nameInvalidStart"));
        }
        if !chars.all(|c| c.is_alphanumeric() || c == '_') {
            return Err(cat.translate("dialogs.bookmark.nameInvalidCharacter"));
        }
        Ok(trimmed.to_owned())
    }

    pub fn add_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let name = self.validate_name(cat)?;
        Ok(cmd_req("insert.bookmark", json!({ "name": name })))
    }

    #[must_use]
    pub fn delete_command(&self) -> Option<CommandRequest> {
        let target = self
            .selected
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.name.trim());
        if target.is_empty() {
            None
        } else {
            Some(cmd_req("insert.deleteBookmark", json!({ "name": target })))
        }
    }
}
