use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatermarkDialogState {
    pub kind: String,
    pub text: String,
    pub font_family: String,
    pub color_hex: String,
    pub diagonal: bool,
    pub semitransparent: bool,
    pub picture_path: String,
    pub picture_scale_pct: String,
    pub picture_washout: bool,
    pub validation_error: Option<String>,
}

impl Default for WatermarkDialogState {
    fn default() -> Self {
        Self {
            kind: "text".to_owned(),
            text: "CONFIDENTIAL".to_owned(),
            font_family: "Calibri".to_owned(),
            color_hex: "808080".to_owned(),
            diagonal: true,
            semitransparent: true,
            picture_path: String::new(),
            picture_scale_pct: "auto".to_owned(),
            picture_washout: true,
            validation_error: None,
        }
    }
}

impl WatermarkDialogState {
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        if self.kind == "none" {
            return Ok(cmd_req("insert.watermark", json!({ "spec": "none" })));
        }
        if self.kind == "picture" {
            let path = self.picture_path.trim();
            if path.is_empty() {
                return Err(cat.translate("dialogs.watermark.noPictureSelected"));
            }
            let raw_scale = self.picture_scale_pct.trim();
            let scale_val = if raw_scale.is_empty()
                || raw_scale.eq_ignore_ascii_case("auto")
                || raw_scale.eq_ignore_ascii_case(&cat.translate("dialogs.watermark.auto"))
            {
                json!("auto")
            } else {
                let pct = parse_bounded_percent(raw_scale, 10.0, 500.0, cat)?.round() as usize;
                json!(pct)
            };
            return Ok(cmd_req(
                "insert.watermark",
                json!({
                    "spec": "picture",
                    "path": path,
                    "washout": self.picture_washout,
                    "scalePct": scale_val,
                }),
            ));
        }
        let text = self.text.trim();
        if text.is_empty() {
            return Err(cat.translate("dialogs.watermark.refused"));
        }
        let color = normalize_hex_or_auto(&self.color_hex, false, cat)?
            .unwrap_or_else(|| "808080".to_owned());
        let mut params = json!({
            "spec": "text",
            "text": text,
            "colorHex": color,
            "diagonal": self.diagonal,
            "semitransparent": self.semitransparent,
        });
        if !self.font_family.trim().is_empty()
            && let Some(obj) = params.as_object_mut()
        {
            obj.insert("fontFamily".to_owned(), json!(self.font_family.trim()));
        }
        Ok(cmd_req("insert.watermark", params))
    }
}

/// Active tab inside the inert OLE & Media insertion/properties dialog.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MediaOleTab {
    #[default]
    Ole = 0,
    Media = 1,
    Online = 2,
}

/// State backing [`crate::state::ActiveDialog::InsertMediaOle`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MediaOleDialogState {
    pub editing_node_id: Option<u64>,
    pub editing_summary: Option<EmbeddedObjectSummary>,
    pub active_tab: MediaOleTab,
    pub ole_path: String,
    pub media_path: String,
    pub poster_path: String,
    pub online_url: String,
    pub display_label: String,
    pub display_as_icon: bool,
    pub validation_error: Option<String>,
}

impl MediaOleDialogState {
    /// Initializes modal state from an existing selected `<w:object>` or media card if present,
    /// falling back to `default_tab` for fresh insertion.
    #[must_use]
    pub fn from_session(session: &EditorSession, default_tab: MediaOleTab) -> Self {
        if let Some(node_id) = session.selection().selected_drawing()
            && let Some(summary) = list_embedded_objects(session.package())
                .into_iter()
                .find(|s| s.node_id == node_id)
        {
            let active_tab = match summary.kind {
                EmbeddedObjectKind::OleObject => MediaOleTab::Ole,
                EmbeddedObjectKind::Audio | EmbeddedObjectKind::Video => MediaOleTab::Media,
                EmbeddedObjectKind::OnlineMedia => MediaOleTab::Online,
            };
            return Self {
                editing_node_id: Some(node_id.0),
                active_tab,
                online_url: summary.online_url.clone().unwrap_or_default(),
                display_label: summary.label.clone(),
                display_as_icon: summary.display_as_icon,
                editing_summary: Some(summary),
                ole_path: String::new(),
                media_path: String::new(),
                poster_path: String::new(),
                validation_error: None,
            };
        }
        Self {
            active_tab: default_tab,
            display_as_icon: true,
            ..Self::default()
        }
    }

    /// Validates draft inputs and constructs `insert.oleObject`, `insert.media`, or `media.update`.
    pub fn to_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let label = self.display_label.trim();
        match self.active_tab {
            MediaOleTab::Ole => self.ole_tab_commands(cat),
            MediaOleTab::Media => self.media_tab_commands(cat, label),
            MediaOleTab::Online => self.online_tab_commands(cat, label),
        }
    }

    pub(super) fn single_command(name: &str, params: Value) -> Result<Vec<CommandRequest>, String> {
        let cmd_id = CommandId::new(name).map_err(|e| e.to_string())?;
        Ok(vec![CommandRequest::new(cmd_id, params)])
    }

    pub(super) fn ole_tab_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let raw = self.ole_path.trim();
        if !raw.is_empty() {
            return Self::single_command(
                "insert.oleObject",
                json!({ "path": raw, "displayAsIcon": self.display_as_icon }),
            );
        }
        if let Some(existing) = &self.editing_summary
            && existing.kind == EmbeddedObjectKind::OleObject
        {
            if self.display_as_icon == existing.display_as_icon {
                return Ok(Vec::new());
            }
            return Self::single_command(
                "media.update",
                json!({
                    "nodeId": existing.node_id.0,
                    "displayAsIcon": self.display_as_icon,
                }),
            );
        }
        if self.editing_node_id.is_some() {
            return Ok(Vec::new());
        }
        Err(cat.translate("dialogs.mediaOle.selectedEmpty"))
    }

    pub(super) fn media_tab_commands(
        &self,
        cat: &Catalog,
        label: &str,
    ) -> Result<Vec<CommandRequest>, String> {
        let raw = self.media_path.trim();
        let poster = self.poster_path.trim();
        if !raw.is_empty() {
            let mut obj = serde_json::Map::new();
            obj.insert("path".to_owned(), Value::String(raw.to_owned()));
            if !label.is_empty() {
                obj.insert("label".to_owned(), Value::String(label.to_owned()));
            }
            if !poster.is_empty() {
                obj.insert("posterPath".to_owned(), Value::String(poster.to_owned()));
            }
            return Self::single_command("insert.media", Value::Object(obj));
        }
        if let Some(existing) = &self.editing_summary
            && matches!(
                existing.kind,
                EmbeddedObjectKind::Audio | EmbeddedObjectKind::Video
            )
        {
            let label_changed = label != existing.label;
            let poster_changed = !poster.is_empty();
            if !label_changed && !poster_changed {
                return Ok(Vec::new());
            }
            let mut obj = serde_json::Map::new();
            obj.insert("nodeId".to_owned(), Value::from(existing.node_id.0));
            if label_changed {
                obj.insert("label".to_owned(), Value::String(label.to_owned()));
            }
            if poster_changed {
                obj.insert("posterPath".to_owned(), Value::String(poster.to_owned()));
            }
            return Self::single_command("media.update", Value::Object(obj));
        }
        if self.editing_node_id.is_some() {
            return Ok(Vec::new());
        }
        Err(cat.translate("dialogs.mediaOle.selectedEmpty"))
    }

    pub(super) fn online_tab_commands(
        &self,
        cat: &Catalog,
        label: &str,
    ) -> Result<Vec<CommandRequest>, String> {
        let raw_url = self.online_url.trim();
        let editing_online = self
            .editing_summary
            .as_ref()
            .filter(|s| s.kind == EmbeddedObjectKind::OnlineMedia);
        if raw_url.is_empty() {
            if self.editing_node_id.is_some() && editing_online.is_none() {
                return Ok(Vec::new());
            }
            return Err(cat.translate("dialogs.mediaOle.onlineUrl"));
        }
        let clean = sanitize_online_media_url(raw_url).map_err(|e| e.to_string())?;
        if let Some(existing) = editing_online {
            if clean == existing.online_url.as_deref().unwrap_or("") && label == existing.label {
                return Ok(Vec::new());
            }
            return Self::single_command(
                "media.update",
                json!({
                    "nodeId": existing.node_id.0,
                    "url": clean,
                    "title": label,
                }),
            );
        }
        let mut obj = serde_json::Map::new();
        obj.insert("url".to_owned(), Value::String(clean));
        if !label.is_empty() {
            obj.insert("label".to_owned(), Value::String(label.to_owned()));
        }
        Self::single_command("insert.media", Value::Object(obj))
    }
}
