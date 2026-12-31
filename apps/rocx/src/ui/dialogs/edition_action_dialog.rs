#![forbid(unsafe_code)]

//! Generic modal dialog state and renderer for edition-supplied [`EditionActionDescriptor`] forms.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::calendar::Date;
use gpui_kit::component::date_picker::{DatePicker, DatePickerEvent, DatePickerState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, AppContext as _, Context, IntoElement as _, ParentElement as _, SharedString,
    Styled as _, WeakEntity, Window, div, px,
};
use rocx_i18n::Catalog;

use crate::launcher::{
    EditionActionChrome, EditionActionCommand, EditionActionContext, EditionActionDescriptor,
    EditionActionOutcome, EditionActionResult, EditionActionResultItem, EditionFieldKind,
    EditionHooks, EditionRadioOption, EditionResultAction, EditionSelectOption,
};
use crate::profile::ProfilePaths;
use crate::state::DocumentWindowState;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, EditionActionSlot, close_active_modal,
    close_modeless_edition_dialog, error_banner, form_row, info_banner, input_adjacent_button,
    input_control_full_width, mnemonics, option_pill, render_checkbox_line,
    render_dropdown_menu_with_label, render_radio_selector, section_heading,
};

/// Default window width (in logical pixels) for [`crate::state::ActiveDialog::EditionAction`].
pub(super) const EDITION_ACTION_DIALOG_WIDTH_PX: f32 = 760.0;
/// Default window height (in logical pixels) for [`crate::state::ActiveDialog::EditionAction`].
pub(super) const EDITION_ACTION_DIALOG_HEIGHT_PX: f32 = 620.0;
/// Maximum number of reusable text/secret input slots bound for edition actions.
pub(crate) const MAX_EDITION_ACTION_TEXT_FIELDS: usize = 16;

/// Static `DialogHost::inputs` keys reserved for edition-supplied text and secret fields.
pub(crate) const EDITION_ACTION_INPUT_KEYS: [&str; MAX_EDITION_ACTION_TEXT_FIELDS] = [
    "edition.field.0",
    "edition.field.1",
    "edition.field.2",
    "edition.field.3",
    "edition.field.4",
    "edition.field.5",
    "edition.field.6",
    "edition.field.7",
    "edition.field.8",
    "edition.field.9",
    "edition.field.10",
    "edition.field.11",
    "edition.field.12",
    "edition.field.13",
    "edition.field.14",
    "edition.field.15",
];

mod batch;
mod sequence;
mod thumbnails;

/// Modal form state backing [`crate::state::ActiveDialog::EditionAction`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditionActionDialogState {
    running: Option<batch::Running>,
    batch_report: bool,
    /// Active action descriptor supplied by [`EditionHooks::ui_actions`].
    pub action: Option<EditionActionDescriptor>,
    /// Current field values keyed by [`crate::launcher::EditionActionField::id`].
    pub values: BTreeMap<String, String>,
    /// Optional recent entries for explicitly enabled text and source path fields.
    pub(crate) history: BTreeMap<String, Vec<String>>,
    thumbnails: thumbnails::State,
    sequence_drafts: BTreeMap<(String, String), String>,
    /// Validation or execution error rendered in the modal banner.
    pub validation_error: Option<String>,
    /// Last successful execution status message.
    pub result_message: Option<String>,
    /// Detailed lines returned by the last execution outcome.
    pub result_details: Vec<String>,
    /// Optional structured, selectable rows returned by the last execution outcome.
    pub result_items: Vec<EditionActionResultItem>,
    /// Currently selected row ID within [`Self::result_items`].
    pub selected_result_id: Option<String>,
    /// Active category filter chip applied to [`Self::result_items`] (`None` = all).
    pub selected_result_category: Option<String>,
}

impl EditionActionDialogState {
    /// Seeds modal state for `descriptor` with default field values and clears prior output.
    pub fn open(&mut self, descriptor: EditionActionDescriptor) {
        let mut values = BTreeMap::new();
        for field in &descriptor.fields {
            values.insert(field.id.clone(), field.default_value.clone());
        }
        self.forget_thumbnails();
        self.running = None;
        self.sequence_drafts.clear();
        self.action = Some(descriptor);
        self.values = values;
        self.history.clear();
        self.validation_error = None;
        self.clear_results();
    }

    pub(crate) fn update_history(
        &mut self,
        mut history: BTreeMap<String, Vec<String>>,
        restore: bool,
    ) {
        self.history.clear();
        let Some(action) = &self.action else { return };
        for field in &action.fields {
            let Some(entries) = history.remove(&field.id) else {
                continue;
            };
            if let EditionFieldKind::Sequence(list) = &field.kind {
                if restore {
                    let mut first = true;
                    for value in entries {
                        if let Some((preset, steps)) = list.decode(&value)
                            && !steps.is_empty()
                        {
                            if first {
                                self.values.insert(field.id.clone(), value.clone());
                                first = false;
                            }
                            self.sequence_drafts
                                .entry((field.id.clone(), list.presets[preset].value.clone()))
                                .or_insert(value);
                        }
                    }
                }
                continue;
            }
            let Some(last) = entries.first() else {
                continue;
            };
            let restore_last = match &field.kind {
                EditionFieldKind::Radio { options } => options.iter().any(|o| o.value == *last),
                EditionFieldKind::Select { options } => options.iter().any(|o| o.value == *last),
                EditionFieldKind::Checkbox => matches!(last.as_str(), "true" | "false"),
                EditionFieldKind::FileSet { .. }
                | EditionFieldKind::FilePath {
                    save_mode: false, ..
                }
                | EditionFieldKind::DirectoryPath => true,
                _ => false,
            };
            if restore && restore_last {
                self.values.insert(field.id.clone(), last.clone());
            }
            // Text entries are suggestions only. Never assign a person automatically.
            if matches!(
                field.kind,
                EditionFieldKind::Text
                    | EditionFieldKind::FileSet { .. }
                    | EditionFieldKind::DirectoryPath
                    | EditionFieldKind::FilePath {
                        save_mode: false,
                        ..
                    }
            ) {
                self.history.insert(field.id.clone(), entries);
            }
        }
    }

    fn selected_operation_label(&self) -> Option<&str> {
        let field = self
            .action
            .as_ref()?
            .fields
            .iter()
            .find(|f| f.id == "operation")?;
        let EditionFieldKind::Radio { options } = &field.kind else {
            return None;
        };
        let value = self.values.get(&field.id)?;
        options
            .iter()
            .find(|o| &o.value == value)
            .map(|o| o.label.as_str())
    }

    fn first_visible_input(&self, chrome: Option<&EditionActionChrome>) -> Option<&'static str> {
        let action = self.action.as_ref()?;
        let cmd = chrome.and_then(|c| c.find_command(active_operation_value(c, self)));
        self.text_slot_bindings()
            .into_iter()
            .find(|(_, id, _, _)| is_field_visible_in_dialog(action, &self.values, id, chrome, cmd))
            .map(|(key, _, _, _)| key)
    }

    /// Selects a row in [`Self::result_items`] if its ID is present.
    pub fn select_result_item(&mut self, id: &str) {
        if self.result_items.iter().any(|item| item.id == id) {
            self.selected_result_id = Some(id.to_owned());
        }
    }

    /// Toggles the active category filter chip (`"all"` or repeating the active key clears it).
    pub fn toggle_result_category(&mut self, category: &str) {
        if category == "all" || self.selected_result_category.as_deref() == Some(category) {
            self.selected_result_category = None;
        } else if self
            .result_items
            .iter()
            .any(|item| item.category.as_deref() == Some(category))
        {
            self.selected_result_category = Some(category.to_owned());
        }
    }

    /// Returns items matching [`Self::selected_result_category`], or all items when unfiltered.
    #[must_use]
    pub fn visible_result_items(&self) -> Vec<&EditionActionResultItem> {
        match self.selected_result_category.as_deref() {
            Some(cat) => self
                .result_items
                .iter()
                .filter(|item| item.category.as_deref() == Some(cat))
                .collect(),
            None => self.result_items.iter().collect(),
        }
    }

    /// Returns `(category_key, display_label, count)` summaries in first-seen order.
    #[must_use]
    pub fn result_category_summaries(&self) -> Vec<(String, String, usize)> {
        let mut out: Vec<(String, String, usize)> = Vec::new();
        for item in &self.result_items {
            let Some(key) = item.category.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };
            if let Some(entry) = out.iter_mut().find(|(existing, _, _)| existing == key) {
                entry.2 += 1;
            } else {
                let label = item
                    .category_label
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(key)
                    .to_owned();
                out.push((key.to_owned(), label, 1));
            }
        }
        out
    }

    /// Records `err` and clears any stale result banner, detail lines, or selectable rows.
    pub fn clear_results_on_error(&mut self, err: String) {
        self.validation_error = Some(err);
        self.clear_results();
        self.forget_thumbnails();
    }

    fn clear_results(&mut self) {
        self.batch_report = false;
        self.result_message = None;
        self.result_details.clear();
        self.result_items.clear();
        self.selected_result_id = None;
        self.selected_result_category = None;
    }

    fn apply_result_success(
        &mut self,
        outcome: &EditionActionOutcome,
        items: Vec<EditionActionResultItem>,
    ) {
        self.validation_error = None;
        self.result_message = Some(outcome.status_message.clone());
        self.result_details = outcome.details.clone();
        self.result_items = items;
        if let Some(ref sel_id) = self.selected_result_id
            && !self.result_items.iter().any(|item| &item.id == sel_id)
        {
            self.selected_result_id = None;
        }
        if let Some(ref cat) = self.selected_result_category
            && !self
                .result_items
                .iter()
                .any(|item| item.category.as_deref() == Some(cat.as_str()))
        {
            self.selected_result_category = None;
        }
    }

    /// Updates the descriptor (e.g. dynamic selector options) without clearing output or valid inputs.
    pub fn refresh_descriptor(&mut self, descriptor: EditionActionDescriptor) {
        for field in &descriptor.fields {
            let stale_choice = match &field.kind {
                EditionFieldKind::Sequence(list) => self
                    .values
                    .get(&field.id)
                    .is_some_and(|v| list.decode(v).is_none()),
                EditionFieldKind::Select { options } => self
                    .values
                    .get(&field.id)
                    .is_some_and(|current| !options.iter().any(|opt| opt.value == *current)),
                EditionFieldKind::Radio { options } => self
                    .values
                    .get(&field.id)
                    .is_some_and(|current| !options.iter().any(|opt| opt.value == *current)),
                _ => false,
            };
            if stale_choice {
                if self.sequence_action().is_some() {
                    self.clear_results();
                }
                self.values
                    .insert(field.id.clone(), field.default_value.clone());
            } else {
                self.values
                    .entry(field.id.clone())
                    .or_insert_with(|| field.default_value.clone());
            }
        }
        self.action = Some(descriptor);
    }

    /// Populate a draft only from a currently visible, edition-supplied action.
    pub(crate) fn fill_from_result(&mut self, item_id: &str, action: &EditionResultAction) -> bool {
        if !action.fill_form
            || !self
                .result_items
                .iter()
                .any(|item| item.id == item_id && item.actions.contains(action))
        {
            return false;
        }
        for (key, value) in &action.values {
            self.set_value(key, value.clone());
        }
        self.clear_results();
        true
    }

    /// Updates the field identified by `field_id` and clears stale errors.
    pub fn set_value(&mut self, field_id: &str, value: String) {
        // A previous file's inspection or another mode's results would be misleading.
        if self.values.get(field_id) != Some(&value)
            && (self.history.contains_key(field_id)
                || self.selected_operation_label().is_some()
                || self.sequence_action().is_some())
        {
            self.clear_results();
        }
        if self.values.get(field_id) != Some(&value) && self.thumbnails.invalidated_by(field_id) {
            self.forget_thumbnails();
        }
        self.values.insert(field_id.to_owned(), value);
        self.validation_error = None;
    }

    pub(super) fn forget_thumbnails(&mut self) {
        self.thumbnails.clear();
        self.values.remove("thumbnail_revision");
    }

    pub(crate) fn has_retired_thumbnails(&self) -> bool {
        self.thumbnails.has_retired()
    }

    pub(super) fn drain_thumbnails(
        &mut self,
        drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
    ) {
        drops.append(&mut self.thumbnails.retired);
    }

    fn is_text_like(kind: &EditionFieldKind) -> bool {
        matches!(
            kind,
            EditionFieldKind::Text
                | EditionFieldKind::Secret
                | EditionFieldKind::FilePath { .. }
                | EditionFieldKind::DirectoryPath
                | EditionFieldKind::FileOrDirectoryPath { .. }
                | EditionFieldKind::TextWithAction { .. }
        )
    }

    /// Updates the `slot_idx`-th text/secret/path field (matching [`EDITION_ACTION_INPUT_KEYS`]).
    pub fn set_text_slot(&mut self, slot_idx: usize, value: String) {
        let Some(action) = self.action.as_ref() else {
            return;
        };
        let target_id = action
            .fields
            .iter()
            .filter(|f| Self::is_text_like(&f.kind))
            .nth(slot_idx)
            .map(|f| f.id.clone());
        if let Some(field_id) = target_id {
            self.set_value(&field_id, value);
        }
    }

    /// Returns the ordered `(slot_key, field_id, value, placeholder)` bindings for text/secret/path fields.
    #[must_use]
    pub fn text_slot_bindings(&self) -> Vec<(&'static str, &str, &str, &str)> {
        let Some(action) = self.action.as_ref() else {
            return Vec::new();
        };
        action
            .fields
            .iter()
            .filter(|f| Self::is_text_like(&f.kind))
            .zip(EDITION_ACTION_INPUT_KEYS.iter().copied())
            .map(|(field, key)| {
                let value = self
                    .values
                    .get(&field.id)
                    .map_or(field.default_value.as_str(), String::as_str);
                (key, field.id.as_str(), value, field.placeholder.as_str())
            })
            .collect()
    }

    /// Validates required fields and returns the active [`EditionActionDescriptor::id`].
    pub fn validate(&self) -> Result<&str, String> {
        self.validate_with_chrome(None)
    }

    pub(crate) fn validate_with_chrome(
        &self,
        chrome: Option<&EditionActionChrome>,
    ) -> Result<&str, String> {
        let action = self
            .action
            .as_ref()
            .ok_or_else(|| "no active edition action".to_owned())?;
        for field in &action.fields {
            if field.required
                && is_field_visible_for_radios(action, &self.values, &field.id)
                && chrome
                    .is_none_or(|c| c.is_field_visible_for_rules(action, &self.values, &field.id))
                && self
                    .values
                    .get(&field.id)
                    .is_none_or(|val| val.trim().is_empty())
            {
                return Err(format!("'{}' is required.", field.label));
            }
        }
        Ok(action.id.as_str())
    }

    /// Validates inputs and executes the active action against `hooks`, recording outcome lines.
    pub fn execute(
        &mut self,
        hooks: &dyn EditionHooks,
        session: &mut rocx_commands::EditorSession,
        profile: &ProfilePaths,
        library: Option<&mut crate::document_library::DocumentLibraryState>,
    ) -> Result<EditionActionOutcome, String> {
        let chrome = self
            .action
            .as_ref()
            .and_then(|a| hooks.action_chrome(session, &a.id));
        let action_id = match self.validate_with_chrome(chrome.as_ref()) {
            Ok(id) => id.to_owned(),
            Err(err) => {
                self.clear_results_on_error(err.clone());
                return Err(err);
            }
        };
        let ctx = EditionActionContext {
            session,
            profile,
            values: &self.values,
        };
        let res = match library {
            Some(lib)
                if hooks
                    .library_action(ctx.session)
                    .is_some_and(|action| action.id == action_id) =>
            {
                hooks
                    .execute_library_action(ctx, &lib.selected_paths, &mut lib.edition_filter)
                    .map(|outcome| EditionActionResult {
                        outcome,
                        items: Vec::new(),
                        highlights: Vec::new(),
                        open_host_target: None,
                    })
            }
            Some(lib) if is_contextual_library_action(hooks, ctx.session, &action_id) => {
                hooks.execute_library_ui_action_result(&action_id, ctx, &lib.selected_paths)
            }
            _ => hooks.execute_ui_action_result(&action_id, ctx),
        };
        match res {
            Ok(result) => {
                self.apply_result_success(&result.outcome, result.items);
                Ok(result.outcome)
            }
            Err(err) => {
                self.clear_results_on_error(err.clone());
                Err(err)
            }
        }
    }

    /// Selects `item_id` and executes a row-level action with `overrides` merged onto a clone of
    /// current dialog values. Existing rows stay visible if the row action returns an error.
    pub fn execute_result_action(
        &mut self,
        item_id: &str,
        overrides: &BTreeMap<String, String>,
        hooks: &dyn EditionHooks,
        session: &mut rocx_commands::EditorSession,
        profile: &ProfilePaths,
    ) -> Result<EditionActionResult, String> {
        self.execute_result_action_with_library(item_id, overrides, hooks, session, profile, None)
    }

    pub(crate) fn execute_result_action_with_library(
        &mut self,
        item_id: &str,
        overrides: &BTreeMap<String, String>,
        hooks: &dyn EditionHooks,
        session: &mut rocx_commands::EditorSession,
        profile: &ProfilePaths,
        library_selected: Option<&[PathBuf]>,
    ) -> Result<EditionActionResult, String> {
        let action_id = self
            .action
            .as_ref()
            .map(|a| a.id.clone())
            .ok_or_else(|| "no active edition action".to_owned())?;
        self.select_result_item(item_id);
        let mut merged_values = self.values.clone();
        for (k, v) in overrides {
            merged_values.insert(k.clone(), v.clone());
        }
        let ctx = EditionActionContext {
            session,
            profile,
            values: &merged_values,
        };
        let res = if let Some(selected) = library_selected
            && is_contextual_library_action(hooks, ctx.session, &action_id)
        {
            hooks.execute_library_ui_action_result(&action_id, ctx, selected)
        } else {
            hooks.execute_ui_action_result(&action_id, ctx)
        };
        match res {
            Ok(result) => {
                self.apply_result_success(&result.outcome, result.items.clone());
                Ok(result)
            }
            Err(err) => {
                self.validation_error = Some(err.clone());
                Err(err)
            }
        }
    }
}

fn is_contextual_library_action(
    hooks: &dyn EditionHooks,
    session: &rocx_commands::EditorSession,
    action_id: &str,
) -> bool {
    hooks.library_metadata_action_id(session) == Some(action_id)
        || hooks.library_numbers_action_id(session) == Some(action_id)
}

/// Runs [`EditionActionDialogState::execute`] on `state` and populates its status banner.
pub(crate) fn execute_edition_action_state(
    state: &mut DocumentWindowState,
    dialog: &mut EditionActionDialogState,
) -> Result<EditionActionOutcome, String> {
    let hooks = std::sync::Arc::clone(&state.edition_hooks);
    let profile = state.profile.clone();
    let lib = &mut state.chrome.document_library;
    let outcome = dialog.execute(
        hooks.as_ref(),
        &mut state.session,
        &profile,
        lib.visible.then_some(lib),
    )?;
    if let Some(action) = &dialog.action {
        let history = hooks.ui_action_history(&state.session, &profile, &action.id);
        dialog.update_history(history, false);
    }
    // Only remember visible, non-secret search fields after successful execution.
    if let Some(action) = &dialog.action
        && let Some(chrome) = hooks.action_chrome(&state.session, &action.id)
    {
        let cmd = chrome.find_command(active_operation_value(&chrome, dialog));
        let mut changed = false;
        for field in &action.fields {
            if !matches!(field.kind, EditionFieldKind::Text)
                || !is_field_visible_in_dialog(
                    action,
                    &dialog.values,
                    &field.id,
                    Some(&chrome),
                    cmd,
                )
            {
                continue;
            }
            if let Some(value) = dialog.values.get(&field.id) {
                changed |= match field.id.as_str() {
                    "find_text"
                        if dialog
                            .values
                            .get("search_mode")
                            .is_none_or(|m| m != "preset") =>
                    {
                        state.settings.record_recent_find_query(value)
                    }
                    "replace_text" => state.settings.record_recent_replace_value(value),
                    _ => false,
                };
            }
        }
        if changed {
            let _ = state.sync_and_persist_settings();
        }
    }
    state.chrome.set_status_banner(
        crate::state::StatusBannerKind::Success,
        outcome.status_message.clone(),
    );
    Ok(outcome)
}

/// Runs a row-level action on `state` and updates the workspace status banner on success.
pub(crate) fn execute_edition_result_action_state(
    state: &mut DocumentWindowState,
    dialog: &mut EditionActionDialogState,
    item_id: &str,
    overrides: &BTreeMap<String, String>,
) -> Result<EditionActionResult, String> {
    let hooks = std::sync::Arc::clone(&state.edition_hooks);
    let profile = state.profile.clone();
    let library_selected = state
        .chrome
        .document_library
        .visible
        .then_some(state.chrome.document_library.selected_paths.as_slice());
    let result = dialog.execute_result_action_with_library(
        item_id,
        overrides,
        hooks.as_ref(),
        &mut state.session,
        &profile,
        library_selected,
    )?;
    if let Some(action) = dialog.action.as_ref() {
        let history = hooks.ui_action_history(&state.session, &profile, &action.id);
        dialog.update_history(history, false);
    }
    state.chrome.set_status_banner(
        crate::state::StatusBannerKind::Success,
        result.outcome.status_message.clone(),
    );
    Ok(result)
}

fn checkbox_is_true(raw: Option<&String>, default: &str) -> bool {
    let effective = raw.map_or(default, String::as_str).trim();
    effective.eq_ignore_ascii_case("true")
        || effective == "1"
        || effective.eq_ignore_ascii_case("yes")
}

const DROPDOWN_OPTION_THRESHOLD: usize = 3;

fn action_chrome_icon(name: &str) -> IconName {
    match name {
        "list" => IconName::List,
        "plus" => IconName::Plus,
        "minus" => IconName::Minus,
        "filter" => IconName::ListFilter,
        "reset" => IconName::ListRestart,
        "dashboard" => IconName::LayoutGrid,
        "search" => IconName::Search,
        "refresh" => IconName::RefreshCw,
        "copy" => IconName::Copy,
        "save" => IconName::Save,
        "trash" => IconName::Trash,
        "link" => IconName::Link2,
        "tree" => IconName::ListTree,
        "hash" => IconName::Hash,
        "folder" => IconName::Folder,
        "rename" => IconName::Pencil,
        "eye" => IconName::ScanEye,
        _ => IconName::CircleDot,
    }
}

fn active_operation_value<'a>(
    chrome: &'a EditionActionChrome,
    st: &'a EditionActionDialogState,
) -> &'a str {
    if let Some(val) = st.values.get(&chrome.operation_field_id) {
        return val.as_str();
    }
    st.action
        .as_ref()
        .and_then(|a| a.fields.iter().find(|f| f.id == chrome.operation_field_id))
        .map_or("", |f| f.default_value.as_str())
}

/// Returns `false` when any [`EditionFieldKind::Radio`] controls `field_id` and its selected
/// option excludes `field_id` from `visible_fields`.
pub(crate) fn is_field_visible_for_radios(
    action: &EditionActionDescriptor,
    values: &BTreeMap<String, String>,
    field_id: &str,
) -> bool {
    for field in &action.fields {
        if let EditionFieldKind::Sequence(sequence) = &field.kind {
            let controls = |step: &rocx_app_core::edition::EditionStep| {
                step.fields.iter().any(|id| id == field_id)
            };
            if sequence.steps.iter().any(controls)
                && !sequence
                    .decode(values.get(&field.id).unwrap_or(&field.default_value))
                    .is_some_and(|(_, steps)| steps.into_iter().any(controls))
            {
                return false;
            }
        }
        let EditionFieldKind::Radio { options } = &field.kind else {
            continue;
        };
        let controlled = options
            .iter()
            .any(|opt| opt.visible_fields.iter().any(|id| id == field_id));
        if !controlled {
            continue;
        }
        let active_val = values
            .get(&field.id)
            .map(String::as_str)
            .unwrap_or(field.default_value.as_str());
        let selected = options
            .iter()
            .find(|opt| opt.value == active_val)
            .or_else(|| options.first());
        if selected.is_some_and(|opt| !opt.visible_fields.iter().any(|id| id == field_id)) {
            return false;
        }
    }
    true
}

fn should_render_field(
    field_id: &str,
    chrome: Option<&EditionActionChrome>,
    active_cmd: Option<&EditionActionCommand>,
) -> bool {
    let Some(chrome) = chrome else {
        return true;
    };
    if field_id == chrome.operation_field_id {
        return false;
    }
    active_cmd.is_none_or(|cmd| cmd.visible_fields.iter().any(|id| id == field_id))
}

pub(crate) fn is_field_visible_in_dialog(
    action: &EditionActionDescriptor,
    values: &BTreeMap<String, String>,
    field_id: &str,
    chrome: Option<&EditionActionChrome>,
    active_cmd: Option<&EditionActionCommand>,
) -> bool {
    should_render_field(field_id, chrome, active_cmd)
        && is_field_visible_for_radios(action, values, field_id)
        && chrome.is_none_or(|c| c.is_field_visible_for_rules(action, values, field_id))
}

fn apply_chrome_command(
    view: &mut AppWorkspaceView,
    slot: EditionActionSlot,
    op_field: &str,
    value: &str,
    run_immediately: bool,
    win: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    view.dialog_host
        .edition_action_state_mut(slot)
        .set_value(op_field, value.to_owned());
    if run_immediately {
        view.execute_edition_action_for_slot(slot, win, cx);
    }
    cx.notify();
}

pub(crate) fn render_chrome_menu_bar(
    launch: Option<&'static str>,
    chrome: &EditionActionChrome,
    active_op: &str,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let mut bar = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .w_full()
        .pb_1()
        .border_b_1()
        .border_color(cx.theme().border);
    for menu_def in &chrome.menus {
        let items = menu_def.items.clone();
        let op_field = chrome.operation_field_id.clone();
        let active = active_op.to_owned();
        let w_menu = weak.clone();
        let btn_id = SharedString::from(format!("edition-menu-{}", menu_def.id));
        let trigger = Button::new(btn_id)
            .ghost()
            .small()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .child(menu_def.label.clone())
                    .child(lucide_15_icon(IconName::ChevronDown)),
            )
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                for item in &items {
                    if item.separator_before {
                        menu = menu.separator();
                    }
                    let is_active = item.value == active;
                    let field_id = op_field.clone();
                    let next_val = item.value.clone();
                    let run_now = item.run_immediately;
                    let w_item = w_menu.clone();
                    menu = menu.item(
                        PopupMenuItem::new(item.label.clone())
                            .checked(is_active)
                            .on_click(move |_, win, app| {
                                let field_id = field_id.clone();
                                let next_val = next_val.clone();
                                let _ = w_item.update(app, |view, app_cx| {
                                    if let Some(id) = launch {
                                        view.open_edition_action(id, win, app_cx);
                                        if !view
                                            .dialog_host
                                            .edition_action
                                            .action
                                            .as_ref()
                                            .is_some_and(|action| action.id == id)
                                        {
                                            return;
                                        }
                                    }
                                    apply_chrome_command(
                                        view, slot, &field_id, &next_val, run_now, win, app_cx,
                                    );
                                });
                            }),
                    );
                }
                menu
            });
        bar = bar.child(trigger);
    }
    bar.into_any_element()
}

fn render_chrome_toolbar(
    chrome: &EditionActionChrome,
    active_op: &str,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let mut bar = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_1()
        .w_full()
        .p_1()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary);
    for cmd in chrome.toolbar_commands() {
        let Some(short_label) = cmd.toolbar_label.as_ref() else {
            continue;
        };
        let is_active = cmd.value == active_op;
        let btn_id = SharedString::from(format!("edition-tb-{}", cmd.value));
        let op_field = chrome.operation_field_id.clone();
        let next_val = cmd.value.clone();
        let run_now = cmd.run_immediately;
        let w_btn = weak.clone();
        let mut btn = Button::new(btn_id)
            .small()
            .icon(lucide_15_icon(action_chrome_icon(&cmd.icon)))
            .label(short_label.clone())
            .tooltip(cmd.label.clone());
        btn = if is_active {
            btn.primary()
        } else {
            btn.ghost()
        };
        bar = bar.child(btn.on_click(move |_, win, app| {
            let op_field = op_field.clone();
            let next_val = next_val.clone();
            let _ = w_btn.update(app, |view, app_cx| {
                apply_chrome_command(view, slot, &op_field, &next_val, run_now, win, app_cx);
            });
        }));
    }
    bar.into_any_element()
}

fn result_tone_rgb_hex(tone: &str) -> u32 {
    match tone {
        "error" => 0xDC2626,
        "warning" => 0xD97706,
        "info" => 0x2563EB,
        _ => 0x64748B,
    }
}

pub(crate) fn reveal_result_selection_in_workspace(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let _ = view.scroll_to_selection_after_navigation();
    if let Some(ws_handle) = view.dialog_host.workspace_window_handle
        && ws_handle != window.window_handle()
    {
        super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
            let _ = ws.scroll_to_selection_after_navigation();
            ws.canvas_view.update(ws_cx, |cv, cv_cx| {
                cv.notify_ime_and_selection(ws_win, cv_cx)
            });
            ws_win.refresh();
            ws_cx.notify();
        });
    } else {
        view.canvas_view
            .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
        window.refresh();
    }
}

pub(crate) fn jump_to_result_page_in_workspace(
    view: &mut AppWorkspaceView,
    page: usize,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let Some(page_index) = page.checked_sub(1) else {
        return;
    };
    if let Some(ws_handle) = view.dialog_host.workspace_window_handle
        && ws_handle != window.window_handle()
    {
        super::run_on_workspace_window(view, cx, move |ws, ws_win, ws_cx| {
            ws.jump_to_page_index(page_index, ws_win, ws_cx);
        });
    } else {
        view.jump_to_page_index(page_index, window, cx);
    }
}

fn render_result_filter_chip(
    chip_idx: usize,
    key: String,
    label: String,
    is_selected: bool,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    use gpui_kit::{FontWeight, InteractiveElement as _, StatefulInteractiveElement as _};
    let hover_border = cx.theme().primary.opacity(0.6);
    let mut chip = h_flex()
        .id(SharedString::from(format!("edition-res-chip-{chip_idx}")))
        .flex_row_dir(cx)
        .items_center()
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .border_1()
        .cursor_pointer()
        .hover(move |s| s.border_color(hover_border));
    chip = if is_selected {
        chip.border_color(cx.theme().primary)
            .bg(cx.theme().primary.opacity(0.16))
    } else {
        chip.border_color(cx.theme().border)
            .bg(cx.theme().secondary)
    };
    let mut text = div()
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .text_color(cx.theme().foreground)
        .child(label);
    if is_selected {
        text = text.font_weight(FontWeight::SEMIBOLD);
    }
    let w_chip = weak.clone();
    chip.child(text)
        .on_click(move |_, _, app| {
            let key = key.clone();
            let _ = w_chip.update(app, |view, view_cx| {
                view.dialog_host
                    .edition_action_state_mut(slot)
                    .toggle_result_category(&key);
                view_cx.notify();
            });
        })
        .into_any_element()
}

fn render_result_summary_header(
    st: &EditionActionDialogState,
    heading: &str,
    visible_count: usize,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    use gpui_kit::FontWeight;
    let total = st.result_items.len();
    let count_text = if st.selected_result_category.is_some() {
        format!("{visible_count} of {total}")
    } else {
        format!("{total}")
    };
    let mut chips = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_1p5();
    chips = chips.child(render_result_filter_chip(
        0,
        "all".to_owned(),
        format!("All ({total})"),
        st.selected_result_category.is_none(),
        slot,
        weak,
        cx,
    ));
    for (idx, (key, label, count)) in st.result_category_summaries().into_iter().enumerate() {
        let is_selected = st.selected_result_category.as_deref() == Some(key.as_str());
        chips = chips.child(render_result_filter_chip(
            idx + 1,
            key,
            format!("{label} ({count})"),
            is_selected,
            slot,
            weak,
            cx,
        ));
    }

    v_flex()
        .w_full()
        .gap_2()
        .p_2()
        .rounded(px(6.0))
        .border_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(cx.theme().foreground)
                        .child(heading.to_owned()),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("· {count_text} shown")),
                ),
        )
        .child(chips)
        .into_any_element()
}

fn render_result_item_row(
    idx: usize,
    item: &EditionActionResultItem,
    is_selected: bool,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    use gpui_kit::{FontWeight, InteractiveElement as _, StatefulInteractiveElement as _};
    let badge_bg = gpui_kit::rgb(result_tone_rgb_hex(&item.tone));
    let hover_border = cx.theme().primary.opacity(0.5);
    let w_select = weak.clone();
    let select_id = item.id.clone();

    let mut row = v_flex()
        .id(SharedString::from(format!("edition-res-row-{idx}")))
        .w_full()
        .p_2()
        .gap_1()
        .rounded(px(4.0))
        .border_1()
        .cursor_pointer()
        .hover(move |s| s.border_color(hover_border));
    row = if is_selected {
        row.border_color(cx.theme().primary)
            .bg(cx.theme().primary.opacity(0.12))
    } else {
        row.border_color(cx.theme().border)
    };
    row = row.on_click(move |_, _, app| {
        let id = select_id.clone();
        let _ = w_select.update(app, |view, view_cx| {
            view.dialog_host
                .edition_action_state_mut(slot)
                .select_result_item(&id);
            view_cx.notify();
        });
    });

    let mut header_left = h_flex().flex_row_dir(cx).items_center().gap_1p5().min_w_0();
    if !item.badge.is_empty() {
        header_left = header_left.child(
            div()
                .flex_none()
                .px_1p5()
                .rounded(px(3.0))
                .bg(badge_bg)
                .text_color(gpui_kit::rgb(0xFFFFFF))
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .line_height(gpui_kit::relative(1.4))
                .child(item.badge.clone()),
        );
    }
    header_left = header_left.child(
        div()
            .min_w_0()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().foreground)
            .child(item.title.clone()),
    );

    let mut header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_2()
        .child(header_left);
    if !item.location.is_empty() {
        header = header.child(
            div()
                .flex_none()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(item.location.clone()),
        );
    }
    row = row.child(header);

    if !item.message.is_empty() {
        row = row.child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().foreground)
                .child(item.message.clone()),
        );
    }
    if let Some(evidence) = item.evidence.as_deref().filter(|s| !s.is_empty()) {
        row = row.child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(format!("\"{evidence}\"")),
        );
    }
    if !item.actions.is_empty() {
        let mut buttons = h_flex().flex_row_dir(cx).justify_flex_end().gap_1p5();
        for (act_idx, act) in item.actions.iter().enumerate() {
            let btn_id = SharedString::from(format!("edition-res-act-{idx}-{act_idx}"));
            let mut btn = Button::new(btn_id).small().label(act.label.clone());
            btn = if act.primary {
                btn.primary()
            } else {
                btn.outline()
            };
            let w_act = weak.clone();
            let item_id = item.id.clone();
            let act_clone: EditionResultAction = act.clone();
            buttons = buttons.child(btn.on_click(move |_, win, app| {
                app.stop_propagation();
                let item_id = item_id.clone();
                let act_clone = act_clone.clone();
                let _ = w_act.update(app, |view, app_cx| {
                    view.execute_edition_result_action_for_slot(
                        slot, &item_id, &act_clone, win, app_cx,
                    );
                });
            }));
        }
        row = row.child(buttons);
    }
    row.into_any_element()
}

fn render_result_items_section(
    st: &EditionActionDialogState,
    heading: &str,
    list_max_height_px: f32,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> Vec<AnyElement> {
    // A single confirmation needs neither a filter bar nor its own scrollbar.
    if let [item] = st.result_items.as_slice()
        && item.category.is_none()
        && !item.actions.is_empty()
    {
        return vec![render_result_item_row(0, item, true, slot, weak, cx)];
    }
    let visible = st.visible_result_items();
    let header = render_result_summary_header(st, heading, visible.len(), slot, weak, cx);
    let mut list_inner = v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(list_max_height_px))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2();
    if visible.is_empty() {
        list_inner = list_inner.child(
            div()
                .p_3()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child("No items match this filter."),
        );
    } else {
        for (idx, item) in visible.iter().enumerate() {
            let is_selected = st.selected_result_id.as_deref() == Some(item.id.as_str());
            list_inner = list_inner.child(render_result_item_row(
                idx,
                item,
                is_selected,
                slot,
                weak,
                cx,
            ));
        }
    }
    let list_box = div()
        .w_full()
        .min_w_0()
        .rounded(px(6.0))
        .border_1()
        .border_color(cx.theme().border)
        .child(list_inner)
        .into_any_element();
    vec![header, list_box]
}

fn render_detail_line(line: &str, cx: &App) -> AnyElement {
    if let Some((label, value)) = line.split_once('\t') {
        return h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .gap_4()
            .w_full()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .child(label.to_owned()),
            )
            .child(
                div()
                    .flex_none()
                    .min_w(px(36.0))
                    .flex()
                    .justify_end()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .child(value.to_owned()),
            )
            .into_any_element();
    }
    div()
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .child(line.to_owned())
        .into_any_element()
}

const ISO_DATE_FORMAT: &str = "%Y-%m-%d";

pub(crate) fn new_date_picker(
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
    on_change: impl Fn(&mut AppWorkspaceView, String, &mut Context<AppWorkspaceView>) + 'static,
) -> (gpui_kit::Entity<DatePickerState>, gpui_kit::Subscription) {
    let picker = cx.new(|cx| DatePickerState::new(window, cx).date_format(ISO_DATE_FORMAT));
    let sub = cx.subscribe_in(
        &picker,
        window,
        move |view, _, ev: &DatePickerEvent, _, cx| {
            let DatePickerEvent::Change(dt) = ev;
            let value = dt
                .format(ISO_DATE_FORMAT)
                .map(|s| s.to_string())
                .unwrap_or_default();
            on_change(view, value, cx);
        },
    );
    (picker, sub)
}

pub(crate) fn date_control(
    picker: &gpui_kit::Entity<DatePickerState>,
    placeholder: &str,
) -> AnyElement {
    DatePicker::new(picker)
        .small()
        .cleanable(true)
        .placeholder(placeholder.to_owned())
        .into_any_element()
}

fn ensure_date_picker(
    ws: &mut AppWorkspaceView,
    field_id: &str,
    initial_value: &str,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if !ws.dialog_host.date_pickers.contains_key(field_id) {
        let fid = field_id.to_owned();
        let (picker, sub) = new_date_picker(window, cx, move |view, value, cx| {
            view.dialog_host.edition_action.set_value(&fid, value);
            cx.notify();
        });
        ws.dialog_host._subs.push(sub);
        ws.dialog_host
            .date_pickers
            .insert(field_id.to_owned(), picker);
    }
    if initial_value.trim().is_empty()
        && let Some(picker) = ws.dialog_host.date_pickers.get(field_id)
    {
        picker.update(cx, |st, p_cx| st.set_date(Date::Single(None), window, p_cx));
    }
}

fn render_text_or_date_control(
    ws: &AppWorkspaceView,
    field_id: &str,
    placeholder: &str,
    input_key: &'static str,
    is_date: bool,
) -> AnyElement {
    if is_date && let Some(picker) = ws.dialog_host.date_pickers.get(field_id) {
        let current = ws
            .dialog_host
            .edition_action
            .values
            .get(field_id)
            .map(String::as_str)
            .unwrap_or("")
            .trim();
        let display_placeholder = if !current.is_empty() {
            current
        } else {
            placeholder
        };
        return date_control(picker, display_placeholder);
    }
    input_control_full_width(&ws.dialog_host, input_key)
}

#[allow(clippy::too_many_arguments)]
fn render_text_field_row(
    slot: EditionActionSlot,
    ws: &AppWorkspaceView,
    action: &EditionActionDescriptor,
    st: &EditionActionDialogState,
    field: &crate::launcher::EditionActionField,
    input_key: &'static str,
    chrome: Option<&EditionActionChrome>,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let label = if field.required {
        format!("{} *", field.label)
    } else {
        field.label.clone()
    };
    let is_date = chrome.is_some_and(|c| c.is_date_field(&field.id));
    let input_ctrl = match (&field.kind, field.id.as_str()) {
        (EditionFieldKind::Text, id)
            if matches!(id, "find_text" | "replace_text") || st.history.contains_key(id) =>
        {
            super::find_replace::edition_history_input(
                ws,
                weak.clone(),
                slot,
                input_key,
                id,
                cat,
                cx,
            )
        }
        _ => render_text_or_date_control(ws, &field.id, &field.placeholder, input_key, is_date),
    };
    let show_regex_help = matches!(field.kind, EditionFieldKind::Text)
        && chrome.is_some_and(|c| c.shows_regex_help(action, &st.values, &field.id));
    let control = if show_regex_help {
        let w_help = weak.clone();
        let help_tip = cat.translate("regexHelp.buttonTooltip");
        let help_btn =
            input_adjacent_button(SharedString::from(format!("ed-regex-help-{}", field.id)))
                .outline()
                .icon(lucide_15_icon(IconName::CircleQuestionMark))
                .tooltip(help_tip.clone())
                .accessibility_label(help_tip)
                .on_click(move |_, window, app| {
                    let _ = w_help.update(app, |view, view_cx| {
                        view.open_regex_help_window(
                            crate::ui::regex_help::RegexHelpContext::FindReplace,
                            window,
                            view_cx,
                        );
                    });
                });
        h_flex()
            .w_full()
            .gap_1()
            .items_center()
            .child(div().flex_1().min_w_0().child(input_ctrl))
            .child(help_btn)
            .into_any_element()
    } else {
        input_ctrl
    };
    form_row(label, control, cx)
}

fn render_file_or_directory_field(
    ws: &AppWorkspaceView,
    field: &crate::launcher::EditionActionField,
    input_key: &'static str,
    filters: &[(String, Vec<String>)],
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let label = if field.required {
        format!("{} *", field.label)
    } else {
        field.label.clone()
    };
    let input_ctrl =
        render_text_or_date_control(ws, &field.id, &field.placeholder, input_key, false);
    let w_file = weak.clone();
    let fid_f = field.id.clone();
    let filters_f = filters.to_vec();
    let file_btn = input_adjacent_button(SharedString::from(format!("ed-file-{}", field.id)))
        .label("File...")
        .outline()
        .on_click(move |_, win, app| {
            let _ = w_file.update(app, |view, view_cx| {
                view.open_native_edition_field_path_dialog(
                    fid_f.clone(),
                    input_key,
                    filters_f.clone(),
                    false,
                    false,
                    None,
                    win,
                    view_cx,
                );
            });
        });
    let w_dir = weak.clone();
    let fid_d = field.id.clone();
    let dir_btn = input_adjacent_button(SharedString::from(format!("ed-dir-{}", field.id)))
        .label("Folder...")
        .outline()
        .on_click(move |_, win, app| {
            let _ = w_dir.update(app, |view, view_cx| {
                view.open_native_edition_field_path_dialog(
                    fid_d.clone(),
                    input_key,
                    Vec::new(),
                    false,
                    true,
                    None,
                    win,
                    view_cx,
                );
            });
        });
    let row = h_flex()
        .w_full()
        .gap_1()
        .items_center()
        .child(div().flex_1().min_w_0().child(input_ctrl))
        .child(file_btn)
        .child(dir_btn);
    form_row(label, row.into_any_element(), cx)
}

fn render_select_control(
    field_id: &str,
    options: &[EditionSelectOption],
    active_val: &str,
    force_dropdown: bool,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    if field_id != "search_mode" && (force_dropdown || options.len() > DROPDOWN_OPTION_THRESHOLD) {
        let labels: Vec<String> = options.iter().map(|opt| opt.label.clone()).collect();
        let values: Vec<String> = options.iter().map(|opt| opt.value.clone()).collect();
        let selected_index = options.iter().position(|opt| opt.value == active_val);
        let current_label = selected_index
            .and_then(|idx| labels.get(idx))
            .or_else(|| labels.first())
            .cloned()
            .unwrap_or_default();
        let fid = field_id.to_owned();
        let w_opt = weak.clone();
        let dropdown_id = SharedString::from(format!("edition-select-{field_id}"));
        return render_dropdown_menu_with_label(
            dropdown_id,
            current_label,
            &labels,
            selected_index,
            false,
            180.0,
            move |idx, _, app| {
                if let Some(next_val) = values.get(idx) {
                    let fid_inner = fid.clone();
                    let val_inner = next_val.clone();
                    let _ = w_opt.update(app, |view, view_cx| {
                        view.dialog_host
                            .edition_action_state_mut(slot)
                            .set_value(&fid_inner, val_inner);
                        view_cx.notify();
                    });
                }
            },
            cx,
        );
    }
    let mut pills = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (opt_idx, opt) in options.iter().enumerate() {
        let selected = active_val == opt.value;
        let fid = field_id.to_owned();
        let next_val = opt.value.clone();
        let w_opt = weak.clone();
        let pill_id = SharedString::from(format!("edition-opt-{field_id}-{opt_idx}"));
        use crate::ui::slot_widgets::find_match_mode_icon;
        use rocx_commands::FindMatchMode;
        let icon = match (field_id, opt.value.as_str()) {
            ("search_mode", "plain") => Some(find_match_mode_icon(FindMatchMode::Literal)),
            ("search_mode", "regex") => Some(find_match_mode_icon(FindMatchMode::Regex)),
            ("search_mode", "wildcard") => Some(find_match_mode_icon(FindMatchMode::Wildcard)),
            ("search_mode", "preset") => Some(IconName::List),
            _ => None,
        };
        let pill = match icon {
            Some(icon) => {
                super::option_pill_with_icon(pill_id, icon, opt.label.clone(), selected, cx)
            }
            None => option_pill(pill_id, opt.label.clone(), selected, cx),
        };
        pills = pills.child(pill.on_click(move |_, _, app| {
            let fid_inner = fid.clone();
            let val_inner = next_val.clone();
            let _ = w_opt.update(app, |view, view_cx| {
                view.dialog_host
                    .edition_action_state_mut(slot)
                    .set_value(&fid_inner, val_inner);
                view_cx.notify();
            });
        }));
    }
    pills.into_any_element()
}

fn render_radio_control(
    field_id: &str,
    options: &[EditionRadioOption],
    active_val: &str,
    slot: EditionActionSlot,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let indexed: Vec<(usize, String)> = options
        .iter()
        .enumerate()
        .map(|(idx, opt)| (idx, opt.label.clone()))
        .collect();
    let selected_idx = options
        .iter()
        .position(|opt| opt.value == active_val)
        .unwrap_or(0);
    let values: Vec<String> = options.iter().map(|opt| opt.value.clone()).collect();
    let fid = field_id.to_owned();
    let w_opt = weak.clone();
    let radio_id = SharedString::from(format!("edition-radio-{field_id}"));
    render_radio_selector(
        radio_id,
        &indexed,
        selected_idx,
        true,
        move |idx, _, app| {
            if let Some(next_val) = values.get(idx) {
                let fid_inner = fid.clone();
                let val_inner = next_val.clone();
                let _ = w_opt.update(app, |view, view_cx| {
                    let st = view.dialog_host.edition_action_state_mut(slot);
                    st.set_value(&fid_inner, val_inner);
                    st.result_message = None;
                    view_cx.notify();
                });
            }
        },
        cx,
    )
}

fn render_text_with_action_field(
    ws: &AppWorkspaceView,
    field: &crate::launcher::EditionActionField,
    input_key: &'static str,
    action_label: &str,
    callback_cmd_id: &str,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let label = if field.required {
        format!("{} *", field.label)
    } else {
        field.label.clone()
    };
    let input_ctrl =
        render_text_or_date_control(ws, &field.id, &field.placeholder, input_key, false);
    let cb = callback_cmd_id.to_owned();
    let w_btn = weak.clone();
    let btn = input_adjacent_button(SharedString::from(format!("ed-act-{}", field.id)))
        .label(action_label.to_owned())
        .outline()
        .on_click(move |_, _, app| {
            let cb_inner = cb.clone();
            let _ = w_btn.update(app, |view, app_cx| {
                view.execute_edition_field_action(&cb_inner, app_cx);
            });
        });
    let row = h_flex()
        .w_full()
        .gap_1()
        .items_center()
        .child(div().flex_1().min_w_0().child(input_ctrl))
        .child(btn);
    form_row(label, row.into_any_element(), cx)
}

pub(crate) fn close_edition_action_slot(
    view: &mut AppWorkspaceView,
    slot: EditionActionSlot,
    win: &mut Window,
    app_cx: &mut Context<AppWorkspaceView>,
) {
    match slot {
        EditionActionSlot::Modal => close_active_modal(view, win, app_cx),
        EditionActionSlot::Modeless => close_modeless_edition_dialog(view, win, app_cx),
    }
}

pub(super) fn build_edition_action_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    build_edition_action_dialog_for_slot(ws, EditionActionSlot::Modal, weak, cat, cx)
}

pub(super) fn build_edition_action_dialog_for_slot(
    ws: &AppWorkspaceView,
    slot: EditionActionSlot,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = ws.dialog_host.edition_action_state(slot);
    if let Some(page) = batch::active_page(st, slot, &weak, cat, cx) {
        return page;
    }
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.extend(info_banner(st.result_message.as_deref(), cx));

    let Some(action) = st.action.as_ref() else {
        body.push(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("revisions.formattingDetails.none"))
                .into_any_element(),
        );
        let w_cancel = weak;
        let footer = super::dialog_footer_close_only(cat, cx, move |win, app| {
            let _ = w_cancel.update(app, |view, app_cx| {
                close_edition_action_slot(view, slot, win, app_cx);
            });
        });
        return (body, footer);
    };

    let chrome = ws
        .state
        .edition_hooks
        .action_chrome(&ws.state.session, &action.id);
    let active_op = chrome
        .as_ref()
        .map(|c| active_operation_value(c, st))
        .unwrap_or("");
    let active_cmd = chrome.as_ref().and_then(|c| c.find_command(active_op));

    if let Some(chrome_cfg) = chrome.as_ref().filter(|c| !c.menus.is_empty()) {
        body.push(render_chrome_menu_bar(
            None, chrome_cfg, active_op, slot, &weak, cx,
        ));
        if !chrome_cfg.toolbar_commands().is_empty() {
            body.push(render_chrome_toolbar(
                chrome_cfg, active_op, slot, &weak, cx,
            ));
        }
    }

    if !action.description.trim().is_empty() {
        body.push(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.45))
                .text_color(cx.theme().muted_foreground)
                .child(action.description.clone())
                .into_any_element(),
        );
    }

    let mut fields_col = v_flex().w_full().gap_2();
    if let Some(cmd) = active_cmd {
        fields_col = fields_col.child(section_heading(cmd.label.clone(), cx));
    }
    let path_input = |field: &crate::launcher::EditionActionField, input_key: &'static str| {
        if st.history.contains_key(&field.id) {
            super::find_replace::edition_history_input(
                ws,
                weak.clone(),
                slot,
                input_key,
                &field.id,
                cat,
                cx,
            )
        } else {
            render_text_or_date_control(ws, &field.id, &field.placeholder, input_key, false)
        }
    };
    let mut text_slot = 0usize;
    let mut visible_count = 0usize;
    for field in &action.fields {
        let is_text = EditionActionDialogState::is_text_like(&field.kind);
        let slot_key = if is_text {
            let key = EDITION_ACTION_INPUT_KEYS.get(text_slot).copied();
            text_slot += 1;
            key
        } else {
            None
        };
        if !is_field_visible_in_dialog(action, &st.values, &field.id, chrome.as_ref(), active_cmd) {
            continue;
        }
        let field_id = field.id.clone();
        match &field.kind {
            EditionFieldKind::Text | EditionFieldKind::Secret => {
                if let Some(input_key) = slot_key {
                    visible_count += 1;
                    fields_col = fields_col.child(render_text_field_row(
                        slot,
                        ws,
                        action,
                        st,
                        field,
                        input_key,
                        chrome.as_ref(),
                        &weak,
                        cat,
                        cx,
                    ));
                }
            }
            EditionFieldKind::FilePath {
                filters,
                save_mode,
                default_filename,
            } => {
                if let Some(input_key) = slot_key {
                    visible_count += 1;
                    let label = if field.required {
                        format!("{} *", field.label)
                    } else {
                        field.label.clone()
                    };
                    let input_ctrl = path_input(field, input_key);
                    let w_browse = weak.clone();
                    let fid_b = field.id.clone();
                    let filters_b = filters.clone();
                    let def_b = default_filename.clone();
                    let save_b = *save_mode;
                    let browse_btn = input_adjacent_button(SharedString::from(format!(
                        "ed-browse-{}",
                        field.id
                    )))
                    .label(cat.translate("desktop.browse"))
                    .outline()
                    .on_click(move |_, win, app| {
                        let _ = w_browse.update(app, |view, cx| {
                            view.open_native_edition_field_path_dialog(
                                fid_b.clone(),
                                input_key,
                                filters_b.clone(),
                                save_b,
                                false,
                                def_b.clone(),
                                win,
                                cx,
                            );
                        });
                    });
                    let mut row = h_flex()
                        .w_full()
                        .gap_1()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(input_ctrl))
                        .child(browse_btn);
                    if *save_mode {
                        let w_dir = weak.clone();
                        let fid_d = field.id.clone();
                        let def_d = default_filename.clone();
                        let dir_btn = input_adjacent_button(SharedString::from(format!(
                            "ed-folder-{}",
                            field.id
                        )))
                        .label("Folder...")
                        .outline()
                        .on_click(move |_, win, app| {
                            let _ = w_dir.update(app, |view, cx| {
                                view.open_native_edition_field_path_dialog(
                                    fid_d.clone(),
                                    input_key,
                                    Vec::new(),
                                    false,
                                    true,
                                    def_d.clone(),
                                    win,
                                    cx,
                                );
                            });
                        });
                        row = row.child(dir_btn);
                    }
                    fields_col = fields_col.child(form_row(label, row.into_any_element(), cx));
                }
            }
            EditionFieldKind::DirectoryPath => {
                if let Some(input_key) = slot_key {
                    visible_count += 1;
                    let label = if field.required {
                        format!("{} *", field.label)
                    } else {
                        field.label.clone()
                    };
                    let input_ctrl = path_input(field, input_key);
                    let w_dir = weak.clone();
                    let fid_d = field.id.clone();
                    let dir_btn =
                        input_adjacent_button(SharedString::from(format!("ed-dir-{}", field.id)))
                            .label(cat.translate("desktop.browse"))
                            .outline()
                            .on_click(move |_, win, app| {
                                let _ = w_dir.update(app, |view, cx| {
                                    view.open_native_edition_field_path_dialog(
                                        fid_d.clone(),
                                        input_key,
                                        Vec::new(),
                                        false,
                                        true,
                                        None,
                                        win,
                                        cx,
                                    );
                                });
                            });
                    let row = h_flex()
                        .w_full()
                        .gap_1()
                        .items_center()
                        .child(div().flex_1().min_w_0().child(input_ctrl))
                        .child(dir_btn);
                    fields_col = fields_col.child(form_row(label, row.into_any_element(), cx));
                }
            }
            EditionFieldKind::FileOrDirectoryPath { filters } => {
                if let Some(input_key) = slot_key {
                    visible_count += 1;
                    fields_col = fields_col.child(render_file_or_directory_field(
                        ws, field, input_key, filters, &weak, cx,
                    ));
                }
            }
            EditionFieldKind::TextWithAction {
                action_label,
                callback_cmd_id,
            } => {
                if let Some(input_key) = slot_key {
                    visible_count += 1;
                    fields_col = fields_col.child(render_text_with_action_field(
                        ws,
                        field,
                        input_key,
                        action_label,
                        callback_cmd_id,
                        &weak,
                        cx,
                    ));
                }
            }
            EditionFieldKind::FileSet { .. } => {
                visible_count += 1;
                fields_col = fields_col.child(batch::file_set(field, st, slot, &weak, cx));
            }
            EditionFieldKind::Sequence(list) => {
                visible_count += 1;
                fields_col =
                    fields_col.child(sequence::render(field, list, st, slot, &weak, cat, cx));
            }
            EditionFieldKind::Radio { options } => {
                visible_count += 1;
                let active_val = st
                    .values
                    .get(&field.id)
                    .map_or(field.default_value.as_str(), String::as_str);
                let control = render_radio_control(&field_id, options, active_val, slot, &weak, cx);
                fields_col = fields_col.child(form_row(field.label.clone(), control, cx));
            }
            EditionFieldKind::Checkbox => {
                visible_count += 1;
                let checked = checkbox_is_true(st.values.get(&field.id), &field.default_value);
                let w_cb = weak.clone();
                let cb_id = SharedString::from(format!("edition-cb-{}", field.id));
                fields_col = fields_col.child(render_checkbox_line(
                    cb_id,
                    field.label.clone(),
                    checked,
                    move |_, _, app| {
                        let fid = field_id.clone();
                        let next = if checked { "false" } else { "true" };
                        let _ = w_cb.update(app, |view, view_cx| {
                            view.dialog_host
                                .edition_action_state_mut(slot)
                                .set_value(&fid, next.to_owned());
                            view_cx.notify();
                        });
                    },
                ));
            }
            EditionFieldKind::Select { options } => {
                visible_count += 1;
                let active_val = st
                    .values
                    .get(&field.id)
                    .map_or(field.default_value.as_str(), String::as_str);
                let control = render_select_control(
                    &field_id,
                    options,
                    active_val,
                    chrome.is_some(),
                    slot,
                    &weak,
                    cx,
                );
                fields_col = fields_col.child(form_row(field.label.clone(), control, cx));
            }
        }
    }

    if chrome.as_ref().is_some_and(|c| !c.menus.is_empty())
        && visible_count == 0
        && st.result_details.is_empty()
        && st.result_message.is_none()
    {
        fields_col = fields_col.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child("No extra parameters are needed for this action."),
        );
    }

    let next_step = st.sequence_action();
    let has_result_items = !st.result_items.is_empty() && next_step.is_none();
    let details_heading = if has_result_items || !st.result_details.is_empty() {
        Some(
            ws.state
                .edition_hooks
                .action_details_heading(&ws.state.session, &action.id),
        )
    } else {
        None
    };

    if has_result_items && visible_count == 0 {
        body.extend(render_result_items_section(
            st,
            details_heading.unwrap_or("Results"),
            360.0,
            slot,
            &weak,
            cx,
        ));
    } else {
        if has_result_items {
            for el in render_result_items_section(
                st,
                details_heading.unwrap_or("Results"),
                330.0,
                slot,
                &weak,
                cx,
            ) {
                fields_col = fields_col.child(el);
            }
        } else if !st.result_details.is_empty() {
            fields_col =
                fields_col.child(section_heading(details_heading.unwrap_or("Details"), cx));
            let mut details_box = v_flex()
                .w_full()
                .p_2()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary);
            for line in &st.result_details {
                details_box = details_box.child(render_detail_line(line, cx));
            }
            fields_col = fields_col.child(details_box);
        }

        fields_col = fields_col.children(thumbnails::render(ws, slot, &weak, cat, cx));
        if visible_count > 0 || !st.result_details.is_empty() || has_result_items {
            body.push(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                    .overflow_y_scrollbar()
                    .child(fields_col)
                    .into_any_element(),
            );
        }
    }

    let submit_text = next_step
        .map(|(_, button)| button.label.as_str())
        .or_else(|| active_cmd.and_then(|c| c.submit_label.as_deref()))
        .or_else(|| {
            let first_mode = action.fields.iter().find(|f| f.id == "operation")?;
            (st.values.get("operation") == Some(&first_mode.default_value)
                && action
                    .fields
                    .iter()
                    .any(|f| matches!(f.kind, EditionFieldKind::Sequence(_))))
            .then_some(action.submit_label.as_str())
        })
        .or_else(|| st.selected_operation_label())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            if action.submit_label.trim().is_empty() {
                cat.translate("common.apply")
            } else {
                action.submit_label.clone()
            }
        });
    let show_mnemonics = mnemonics::current_dialog_show_mnemonics();
    let w_run = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            mnemonics::button_with_mnemonic(
                "dlg-close",
                Some('C'),
                &cat.translate("common.close"),
                show_mnemonics,
                cx,
            )
            .outline()
            .on_click(move |_, win, app| {
                let _ = w_close.update(app, |view, app_cx| {
                    close_edition_action_slot(view, slot, win, app_cx);
                });
            }),
        )
        .child(
            Button::new("dlg-edition-run")
                .primary()
                .label(submit_text)
                .on_click(move |_, win, app| {
                    let _ = w_run.update(app, |view, app_cx| {
                        view.execute_edition_action_for_slot(slot, win, app_cx);
                    });
                }),
        )
        .into_any_element();

    (body, footer)
}

pub(super) fn sync_edition_action_inputs(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let bindings: Vec<(&'static str, String, String)> = ws
        .dialog_host
        .edition_action
        .text_slot_bindings()
        .into_iter()
        .map(|(key, _, val, ph)| (key, val.to_owned(), ph.to_owned()))
        .collect();
    let dialog = &ws.dialog_host.edition_action;
    let chrome = dialog.action.as_ref().and_then(|action| {
        ws.state
            .edition_hooks
            .action_chrome(&ws.state.session, &action.id)
    });
    let first_key = dialog.first_visible_input(chrome.as_ref());
    for (key, val, ph) in bindings {
        super::sync_input_pair(ws, key, &val, &ph, window, cx);
    }
    if let Some(chrome) = chrome {
        for field_id in chrome.date_fields {
            let initial = ws
                .dialog_host
                .edition_action
                .values
                .get(&field_id)
                .cloned()
                .unwrap_or_default();
            ensure_date_picker(ws, &field_id, &initial, window, cx);
        }
    }
    first_key
}

#[cfg(test)]
mod tests;
