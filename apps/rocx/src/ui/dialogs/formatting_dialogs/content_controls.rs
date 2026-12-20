use super::*;

/// Control discriminator choices inside [`ContentControlDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContentControlDialogKind {
    #[default]
    PlainText,
    RichText,
    Checkbox,
    DropDownList,
    ComboBox,
    Date,
    Picture,
}

impl ContentControlDialogKind {
    pub const ALL: [Self; 7] = [
        Self::PlainText,
        Self::RichText,
        Self::Checkbox,
        Self::DropDownList,
        Self::ComboBox,
        Self::Date,
        Self::Picture,
    ];

    #[must_use]
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::PlainText => "plainText",
            Self::RichText => "richText",
            Self::Checkbox => "checkbox",
            Self::DropDownList => "dropDownList",
            Self::ComboBox => "comboBox",
            Self::Date => "date",
            Self::Picture => "picture",
        }
    }

    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::PlainText => "dialogs.contentControl.kindPlainText",
            Self::RichText => "dialogs.contentControl.kindRichText",
            Self::Checkbox => "dialogs.contentControl.kindCheckbox",
            Self::DropDownList => "dialogs.contentControl.kindDropdown",
            Self::ComboBox => "dialogs.contentControl.kindComboBox",
            Self::Date => "dialogs.contentControl.kindDate",
            Self::Picture => "dialogs.contentControl.kindPicture",
        }
    }

    #[must_use]
    pub fn from_store_kind(kind: &ContentControlKind) -> Self {
        match kind {
            ContentControlKind::PlainText => Self::PlainText,
            ContentControlKind::RichText => Self::RichText,
            ContentControlKind::Checkbox { .. } => Self::Checkbox,
            ContentControlKind::Dropdown {
                combo_box: true, ..
            } => Self::ComboBox,
            ContentControlKind::Dropdown {
                combo_box: false, ..
            } => Self::DropDownList,
            ContentControlKind::Date { .. } => Self::Date,
            ContentControlKind::Picture => Self::Picture,
            ContentControlKind::SignatureLine => Self::PlainText,
            ContentControlKind::Group
            | ContentControlKind::Equation
            | ContentControlKind::Citation
            | ContentControlKind::Bibliography
            | ContentControlKind::DocPartObj { .. }
            | ContentControlKind::DocPartList { .. }
            | ContentControlKind::RepeatingSection { .. }
            | ContentControlKind::RepeatingSectionItem => Self::RichText,
        }
    }
}

/// Validation rule builder kind inside [`ContentControlDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ContentControlValidationKind {
    #[default]
    None,
    Email,
    Phone,
    ZipCode,
    NumberRange,
    Regex,
}

impl ContentControlValidationKind {
    pub const ALL: [Self; 6] = [
        Self::None,
        Self::Email,
        Self::Phone,
        Self::ZipCode,
        Self::NumberRange,
        Self::Regex,
    ];

    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::None => "dialogs.contentControl.ruleNone",
            Self::Email => "dialogs.contentControl.ruleEmail",
            Self::Phone => "dialogs.contentControl.rulePhone",
            Self::ZipCode => "dialogs.contentControl.ruleZipCode",
            Self::NumberRange => "dialogs.contentControl.ruleNumberRange",
            Self::Regex => "dialogs.contentControl.ruleRegex",
        }
    }
}

/// State backing [`crate::state::ActiveDialog::ContentControl`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentControlDialogState {
    pub editing_sdt_id: Option<NodeId>,
    pub kind: ContentControlDialogKind,
    pub alias: String,
    pub tag: String,
    pub placeholder: String,
    pub lock: ContentControlLock,
    pub tab_index_text: String,
    pub checked: bool,
    pub items: Vec<ContentControlListItem>,
    pub selected_item: Option<usize>,
    pub item_display_input: String,
    pub item_value_input: String,
    pub date_format: String,
    pub date_locale: String,
    pub picture_path: String,
    pub picture_alt: String,
    pub initial_picture_alt: String,
    pub required: bool,
    pub postal_country: Option<rocx_contracts::PostalCountry>,
    pub validation_kind: ContentControlValidationKind,
    pub val_min_text: String,
    pub val_max_text: String,
    pub val_pattern: String,
    pub val_message: String,
    pub sample_value: String,
    pub validation_error: Option<String>,
}

impl Default for ContentControlDialogState {
    fn default() -> Self {
        Self {
            editing_sdt_id: None,
            kind: ContentControlDialogKind::PlainText,
            alias: String::new(),
            tag: String::new(),
            placeholder: String::new(),
            lock: ContentControlLock::Unlocked,
            tab_index_text: String::new(),
            checked: false,
            items: Vec::new(),
            selected_item: None,
            item_display_input: String::new(),
            item_value_input: String::new(),
            date_format: "YYYY-MM-DD".to_owned(),
            date_locale: "en-US".to_owned(),
            picture_path: String::new(),
            picture_alt: String::new(),
            initial_picture_alt: String::new(),
            required: false,
            postal_country: None,
            validation_kind: ContentControlValidationKind::None,
            val_min_text: String::new(),
            val_max_text: String::new(),
            val_pattern: String::new(),
            val_message: String::new(),
            sample_value: String::new(),
            validation_error: None,
        }
    }
}

impl ContentControlDialogState {
    /// Populates the dialog for editing `edit_sdt_id` or inserting a new control (`None`).
    #[must_use]
    pub fn from_session(session: &EditorSession, edit_sdt_id: Option<NodeId>) -> Self {
        let mut st = Self::default();
        let Some(target_id) = edit_sdt_id else {
            return st;
        };
        let controls = list_document_content_controls(session.package());
        let Some(summary) = controls.into_iter().find(|c| c.sdt_id == target_id) else {
            return st;
        };
        st.editing_sdt_id = Some(target_id);
        st.kind = ContentControlDialogKind::from_store_kind(&summary.kind);
        st.alias = summary.alias.unwrap_or_default();
        st.tag = summary.tag.unwrap_or_default();
        st.placeholder = summary.placeholder.unwrap_or_default();
        st.lock = summary.lock;
        st.tab_index_text = summary
            .tab_index
            .map_or_else(String::new, |v| v.to_string());
        st.required = summary.required;
        st.sample_value = summary.current_value;
        match summary.kind {
            ContentControlKind::Checkbox { checked } => st.checked = checked,
            ContentControlKind::Dropdown { items, .. } => {
                if let Some(first) = items.first() {
                    st.selected_item = Some(0);
                    st.item_display_input = first.display_text.clone();
                    st.item_value_input = first.value.clone();
                }
                st.items = items;
            }
            ContentControlKind::Date { format, locale } => {
                if let Some(fmt) = format {
                    st.date_format = fmt;
                }
                if let Some(loc) = locale {
                    st.date_locale = loc;
                }
            }
            ContentControlKind::Picture => {
                let alt = summary.picture_alt.unwrap_or_default();
                st.picture_alt = alt.clone();
                st.initial_picture_alt = alt;
            }
            _ => {}
        }
        st.populate_validation_rule(summary.validation.as_ref());
        st
    }

    pub(super) fn populate_validation_rule(&mut self, rule: Option<&FormValidationRule>) {
        self.postal_country = None;
        match rule {
            Some(FormValidationRule::PostalCode(c)) => {
                self.postal_country = Some(*c);
                self.validation_kind = ContentControlValidationKind::ZipCode;
            }
            None | Some(FormValidationRule::None) => {
                self.validation_kind = ContentControlValidationKind::None;
            }
            Some(FormValidationRule::Email) => {
                self.validation_kind = ContentControlValidationKind::Email;
            }
            Some(FormValidationRule::Phone) => {
                self.validation_kind = ContentControlValidationKind::Phone;
            }
            Some(FormValidationRule::ZipCode) => {
                self.validation_kind = ContentControlValidationKind::ZipCode;
            }
            Some(FormValidationRule::NumberRange { min, max }) => {
                self.validation_kind = ContentControlValidationKind::NumberRange;
                self.val_min_text = min.map_or_else(String::new, format_num_trim);
                self.val_max_text = max.map_or_else(String::new, format_num_trim);
            }
            Some(FormValidationRule::Regex { pattern, message }) => {
                self.validation_kind = ContentControlValidationKind::Regex;
                self.val_pattern = pattern.clone();
                self.val_message = message.clone().unwrap_or_default();
            }
        }
    }

    /// Parses and validates the active [`FormValidationRule`].
    pub fn build_validation_rule(&self) -> Result<FormValidationRule, String> {
        let rule = match self.validation_kind {
            ContentControlValidationKind::None => FormValidationRule::None,
            ContentControlValidationKind::Email => FormValidationRule::Email,
            ContentControlValidationKind::Phone => FormValidationRule::Phone,
            ContentControlValidationKind::ZipCode => self
                .postal_country
                .map_or(FormValidationRule::ZipCode, FormValidationRule::PostalCode),
            ContentControlValidationKind::NumberRange => {
                let min = parse_opt_finite_f64(&self.val_min_text, "min")?;
                let max = parse_opt_finite_f64(&self.val_max_text, "max")?;
                FormValidationRule::NumberRange { min, max }
            }
            ContentControlValidationKind::Regex => FormValidationRule::Regex {
                pattern: self.val_pattern.clone(),
                message: non_empty_owned(self.val_message.trim()),
            },
        };
        rule.validate().map_err(|e| e.to_string())?;
        Ok(rule)
    }

    /// Evaluates live validation error preview against `sample_value` (or rule configuration errors).
    #[must_use]
    pub fn live_validation_error(&self) -> Option<String> {
        let rule = match self.build_validation_rule() {
            Ok(r) => r,
            Err(err) => return Some(err),
        };
        validate_form_field_value(&rule, self.required, &self.sample_value)
            .err()
            .map(|e| e.to_string())
    }

    /// Adds a new dropdown/combo-box option or updates the selected one when inputs are non-empty.
    pub fn add_or_update_item(&mut self) -> bool {
        let disp = self.item_display_input.trim();
        let val = self.item_value_input.trim();
        if disp.is_empty() && val.is_empty() {
            return false;
        }
        let item = ContentControlListItem {
            display_text: if disp.is_empty() {
                val.to_owned()
            } else {
                disp.to_owned()
            },
            value: if val.is_empty() {
                disp.to_owned()
            } else {
                val.to_owned()
            },
        };
        if let Some(idx) = self.selected_item.filter(|&i| i < self.items.len()) {
            self.items[idx] = item;
        } else {
            self.items.push(item);
            self.selected_item = Some(self.items.len() - 1);
        }
        true
    }

    /// Appends a new item explicitly without overwriting an existing selected item.
    pub fn append_new_item(&mut self) -> bool {
        self.selected_item = None;
        self.add_or_update_item()
    }

    /// Removes the selected list item, clamping `selected_item`.
    pub fn remove_selected_item(&mut self) -> bool {
        let Some(idx) = self.selected_item.filter(|&i| i < self.items.len()) else {
            return false;
        };
        self.items.remove(idx);
        self.selected_item = if self.items.is_empty() {
            None
        } else {
            Some(idx.min(self.items.len() - 1))
        };
        self.sync_item_inputs_from_selection();
        true
    }

    /// Moves the selected list item up (`-1`) or down (`+1`).
    pub fn move_selected_item(&mut self, delta: isize) -> bool {
        let Some(idx) = self.selected_item.filter(|&i| i < self.items.len()) else {
            return false;
        };
        let next = idx as isize + delta;
        if next < 0 || next >= self.items.len() as isize {
            return false;
        }
        let target = next as usize;
        self.items.swap(idx, target);
        self.selected_item = Some(target);
        true
    }

    pub(super) fn sync_item_inputs_from_selection(&mut self) {
        if let Some(item) = self.selected_item.and_then(|i| self.items.get(i)) {
            self.item_display_input = item.display_text.clone();
            self.item_value_input = item.value.clone();
        } else {
            self.item_display_input.clear();
            self.item_value_input.clear();
        }
    }

    /// Converts current dialog fields into `insert.contentControl` or `form.setProperties` commands.
    pub fn to_commands(&self, _cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let rule = self.build_validation_rule()?;
        let tab_index = parse_opt_tab_index(&self.tab_index_text)?;
        let lock_str = CONTENT_CONTROL_LOCKS
            .iter()
            .find(|(l, _, _)| *l == self.lock)
            .map_or("unlocked", |(_, s, _)| *s);

        let mut map = serde_json::Map::new();
        map.insert(
            "kind".to_owned(),
            Value::String(self.kind.as_wire_str().to_owned()),
        );
        map.insert("lock".to_owned(), Value::String(lock_str.to_owned()));
        map.insert("required".to_owned(), Value::Bool(self.required));
        map.insert("validation".to_owned(), validation_rule_to_json(&rule));

        self.insert_text_and_tab_params(&mut map, tab_index);
        self.insert_kind_specific_params(&mut map);

        let primary_cmd = if let Some(sdt_id) = self.editing_sdt_id {
            map.insert("sdtId".to_owned(), json!(sdt_id.0));
            CommandRequest::new(
                CommandId::new("form.setProperties").map_err(|e| e.to_string())?,
                Value::Object(map),
            )
        } else {
            CommandRequest::new(
                CommandId::new("insert.contentControl").map_err(|e| e.to_string())?,
                Value::Object(map),
            )
        };

        let mut cmds = vec![primary_cmd];
        self.append_picture_commands(&mut cmds)?;
        Ok(cmds)
    }

    pub(super) fn append_picture_commands(
        &self,
        cmds: &mut Vec<CommandRequest>,
    ) -> Result<(), String> {
        if self.kind != ContentControlDialogKind::Picture {
            return Ok(());
        }
        if !self.picture_path.trim().is_empty() {
            let mut pic_map = serde_json::Map::new();
            pic_map.insert("kind".to_owned(), Value::String("picture".to_owned()));
            pic_map.insert(
                "path".to_owned(),
                Value::String(self.picture_path.trim().to_owned()),
            );
            if let Some(sdt_id) = self.editing_sdt_id {
                pic_map.insert("sdtId".to_owned(), json!(sdt_id.0));
            }
            if let Some(alt) = non_empty_owned(self.picture_alt.trim()) {
                pic_map.insert("altText".to_owned(), Value::String(alt));
            }
            cmds.push(CommandRequest::new(
                CommandId::new("insert.setContentControlValue").map_err(|e| e.to_string())?,
                Value::Object(pic_map),
            ));
        } else if let Some(sdt_id) = self.editing_sdt_id
            && self.picture_alt.trim() != self.initial_picture_alt.trim()
        {
            let mut pic_map = serde_json::Map::new();
            pic_map.insert("kind".to_owned(), Value::String("picture".to_owned()));
            pic_map.insert("sdtId".to_owned(), json!(sdt_id.0));
            let alt_val =
                non_empty_owned(self.picture_alt.trim()).map_or(Value::Null, Value::String);
            pic_map.insert("altText".to_owned(), alt_val);
            cmds.push(CommandRequest::new(
                CommandId::new("insert.setContentControlValue").map_err(|e| e.to_string())?,
                Value::Object(pic_map),
            ));
        }
        Ok(())
    }

    pub(super) fn insert_text_and_tab_params(
        &self,
        map: &mut serde_json::Map<String, Value>,
        tab_index: Option<u32>,
    ) {
        let is_edit = self.editing_sdt_id.is_some();
        insert_opt_or_null_str(map, "alias", self.alias.trim(), is_edit);
        insert_opt_or_null_str(map, "tag", self.tag.trim(), is_edit);
        insert_opt_or_null_str(map, "placeholder", self.placeholder.trim(), is_edit);
        match tab_index {
            Some(v) => {
                map.insert("tabIndex".to_owned(), json!(v));
            }
            None if is_edit => {
                map.insert("tabIndex".to_owned(), Value::Null);
            }
            None => {}
        }
    }

    pub(super) fn insert_kind_specific_params(&self, map: &mut serde_json::Map<String, Value>) {
        match self.kind {
            ContentControlDialogKind::Checkbox => {
                map.insert("checked".to_owned(), Value::Bool(self.checked));
            }
            ContentControlDialogKind::DropDownList | ContentControlDialogKind::ComboBox => {
                map.insert(
                    "comboBox".to_owned(),
                    Value::Bool(self.kind == ContentControlDialogKind::ComboBox),
                );
                let items: Vec<Value> = self
                    .items
                    .iter()
                    .map(|it| {
                        json!({
                            "displayText": it.display_text,
                            "value": it.value,
                        })
                    })
                    .collect();
                map.insert("items".to_owned(), Value::Array(items));
            }
            ContentControlDialogKind::Date => {
                if let Some(fmt) = non_empty_owned(self.date_format.trim()) {
                    map.insert("format".to_owned(), Value::String(fmt));
                }
                if let Some(loc) = non_empty_owned(self.date_locale.trim()) {
                    map.insert("locale".to_owned(), Value::String(loc));
                }
            }
            ContentControlDialogKind::PlainText
            | ContentControlDialogKind::RichText
            | ContentControlDialogKind::Picture => {}
        }
    }
}
