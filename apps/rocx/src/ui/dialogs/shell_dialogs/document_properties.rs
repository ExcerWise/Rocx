use super::{
    Catalog, CommandRequest, CustomPropertyType, DocumentCustomProperty, EditorSession, Value,
    cmd_req, is_session_read_only, is_valid_core_prop_text, json, json_str_field, json_usize_field,
    resolve_docprops_author, validate_custom_properties_list,
};

/// Modal state backing `ActiveDialog::DocumentProperties`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocumentPropertiesDialogState {
    pub title: String,
    pub subject: String,
    pub author: String,
    pub keywords: String,
    pub description: String,
    pub category: String,
    pub first_page_number_text: String,
    pub initial_first_page_number: Option<u32>,
    pub custom_properties: Vec<DocumentCustomProperty>,
    pub initial_custom_properties: Vec<DocumentCustomProperty>,
    pub custom_new_name: String,
    pub custom_new_type: CustomPropertyType,
    pub custom_new_value: String,
    pub created: String,
    pub modified: String,
    pub last_modified_by: String,
    pub pages: usize,
    pub words: usize,
    pub chars_with_spaces: usize,
    pub paragraphs: usize,
    pub tables: usize,
    pub images: usize,
    pub is_read_only: bool,
    pub validation_error: Option<String>,
}

impl DocumentPropertiesDialogState {
    /// Populates metadata and live document statistics via `doc.getProperties`.
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let is_read_only = is_session_read_only(session);
        let session_author = session.author().name.clone();
        let Ok(out) = session.execute_command(cmd_req("doc.getProperties", json!({}))) else {
            return Self {
                is_read_only,
                ..Self::default()
            };
        };
        let core = &out.data["core"];
        let stats = &out.data["stats"];
        let initial_first_page_number = out
            .data
            .get("firstPageNumber")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());
        let first_page_number_text =
            initial_first_page_number.map_or_else(String::new, |n| n.to_string());
        let custom_properties: Vec<DocumentCustomProperty> = out
            .data
            .get("custom")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        Self {
            title: json_str_field(core, "title"),
            subject: json_str_field(core, "subject"),
            author: resolve_docprops_author(
                json_str_field(core, "creator"),
                &session_author,
                is_read_only,
            ),
            keywords: json_str_field(core, "keywords"),
            description: json_str_field(core, "description"),
            category: json_str_field(core, "category"),
            first_page_number_text,
            initial_first_page_number,
            initial_custom_properties: custom_properties.clone(),
            custom_properties,
            custom_new_name: String::new(),
            custom_new_type: CustomPropertyType::Text,
            custom_new_value: String::new(),
            created: json_str_field(core, "created"),
            modified: json_str_field(core, "modified"),
            last_modified_by: json_str_field(core, "lastModifiedBy"),
            pages: json_usize_field(stats, "pages"),
            words: json_usize_field(stats, "words"),
            chars_with_spaces: json_usize_field(stats, "characters"),
            paragraphs: json_usize_field(stats, "paragraphs"),
            tables: json_usize_field(stats, "tables"),
            images: json_usize_field(stats, "images"),
            is_read_only,
            validation_error: None,
        }
    }

    /// Validates draft custom property inputs and appends to `custom_properties`.
    pub fn add_custom_property(&mut self, cat: &Catalog) -> bool {
        if self.is_read_only {
            self.validation_error = Some(cat.translate("dialogs.docProps.readOnlyNote"));
            return false;
        }
        let candidate = DocumentCustomProperty {
            name: self.custom_new_name.trim().to_owned(),
            prop_type: self.custom_new_type,
            value: self.custom_new_value.trim().to_owned(),
        };
        if candidate.validate().is_err()
            || self
                .custom_properties
                .iter()
                .any(|p| p.name.trim().eq_ignore_ascii_case(&candidate.name))
        {
            self.validation_error = Some(cat.translate("dialogs.docProps.customInvalid"));
            return false;
        }
        self.custom_properties.push(candidate);
        self.custom_new_name.clear();
        self.custom_new_value.clear();
        self.validation_error = None;
        true
    }

    /// Removes a custom property row at `idx` when editable.
    pub fn remove_custom_property(&mut self, idx: usize) {
        if !self.is_read_only && idx < self.custom_properties.len() {
            self.custom_properties.remove(idx);
            self.validation_error = None;
        }
    }

    /// Builds `doc.setProperties` after validating XML 1.0 safety, first page number, and custom props.
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        if self.is_read_only {
            return Err(cat.translate("dialogs.docProps.readOnlyNote"));
        }
        for field in [
            &self.title,
            &self.subject,
            &self.author,
            &self.keywords,
            &self.description,
            &self.category,
        ] {
            if !is_valid_core_prop_text(field) {
                return Err(cat.translate("dialogs.docProps.invalidField"));
            }
        }
        let trimmed_fpn = self.first_page_number_text.trim();
        let first_page_number = if trimmed_fpn.is_empty() {
            None
        } else {
            let n = trimmed_fpn
                .parse::<u32>()
                .ok()
                .filter(|&v| (1..=10_000).contains(&v))
                .ok_or_else(|| cat.translate("dialogs.validation.invalidNumber"))?;
            Some(n)
        };
        validate_custom_properties_list(&self.custom_properties)
            .map_err(|_| cat.translate("dialogs.docProps.customInvalid"))?;

        let mut payload = serde_json::Map::new();
        payload.insert("title".to_owned(), json!(self.title));
        payload.insert("subject".to_owned(), json!(self.subject));
        payload.insert("creator".to_owned(), json!(self.author));
        payload.insert("keywords".to_owned(), json!(self.keywords));
        payload.insert("description".to_owned(), json!(self.description));
        payload.insert("category".to_owned(), json!(self.category));
        if first_page_number != self.initial_first_page_number {
            payload.insert("firstPageNumber".to_owned(), json!(first_page_number));
        }
        if self.custom_properties != self.initial_custom_properties {
            payload.insert("custom".to_owned(), json!(self.custom_properties));
        }
        Ok(cmd_req("doc.setProperties", Value::Object(payload)))
    }
}
