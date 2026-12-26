//! Open-core edition bridge mapping [`rocx_app_core::edition::EditionHooks`] to UniFFI records
//! and providing the air-gapped `Rocx Pro` Android edition hooks behind `#[cfg(feature = "pro")]`.

use std::collections::BTreeMap;
use std::sync::Arc;

#[cfg(not(feature = "pro"))]
use rocx_app_core::edition::CommunityHooks;
use rocx_app_core::edition::{
    EditionActionCategory, EditionActionDescriptor, EditionActionField, EditionFieldKind,
    EditionHooks, EditionLicensePrompt,
};
use serde_json::Value;

use crate::error::AndroidFfiError;

/// Selectable choice item for [`AndroidEditionActionField`] when `kind` is `"select"`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionSelectOption {
    /// Machine-readable option value submitted in `values_json`.
    pub value: String,
    /// Human-readable option label displayed in Android UI selectors.
    pub label: String,
}

/// Single form field rendered inside an Android edition action sheet or dialog.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionActionField {
    /// Field identifier key submitted in `values_json`.
    pub id: String,
    /// Human-readable label shown next to the input control.
    pub label: String,
    /// Placeholder hint shown when the input field is empty.
    pub placeholder: String,
    /// Field control kind (`"text"`, `"secret"`, `"checkbox"`, or `"select"`).
    pub kind: String,
    /// Selectable choices when `kind` is `"select"`.
    pub options: Vec<AndroidEditionSelectOption>,
    /// Initial default value seeded when opening the dialog.
    pub default_value: String,
    /// `true` when non-empty input is required before submitting.
    pub required: bool,
}

/// Metadata describing an interactive edition-supplied Android UI action.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionActionDescriptor {
    /// Stable action identifier passed to [`crate::AndroidAppRuntime::execute_ui_action`].
    pub id: String,
    /// User-facing action title.
    pub label: String,
    /// Short explanatory summary shown inside the action dialog.
    pub description: String,
    /// Logical action category (`"export"`, `"security"`, or `"governance"`).
    pub category: String,
    /// Primary submit button label (for example `"Apply"` or `"Export"`).
    pub submit_label: String,
    /// Ordered parameter fields rendered inside the modal dialog.
    pub fields: Vec<AndroidEditionActionField>,
}

/// Result returned after executing an edition UI action via [`crate::AndroidAppRuntime::execute_ui_action`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionActionOutcome {
    /// Concise summary message shown in the action result banner.
    pub status_message: String,
    /// Additional verification or diagnostic detail lines.
    pub details: Vec<String>,
    /// `true` when the action reloaded the active document package and invalidated render caches.
    pub reloaded_document: bool,
}

/// Optional activation prompt descriptor surfaced in the About screen when unlicensed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionLicensePrompt {
    /// Button label shown in the About screen.
    pub button_label: String,
    /// Document picker title for selecting a `.rocxlic` artifact.
    pub file_dialog_title: String,
    /// Optional explanatory hint describing the current license state.
    pub status_hint: Option<String>,
}

/// Builds the active [`EditionHooks`] implementation for the compiled Android edition.
#[cfg(not(feature = "pro"))]
pub(crate) fn build_edition_hooks() -> Arc<dyn EditionHooks> {
    Arc::new(CommunityHooks)
}

/// Builds the active [`EditionHooks`] implementation for the compiled Android edition.
#[cfg(feature = "pro")]
pub(crate) fn build_edition_hooks() -> Arc<dyn EditionHooks> {
    Arc::new(rocx_pro_core::ProEditionHooks::from_license_startup())
}

pub(crate) fn convert_license_prompt(prompt: EditionLicensePrompt) -> AndroidEditionLicensePrompt {
    AndroidEditionLicensePrompt {
        button_label: prompt.button_label,
        file_dialog_title: prompt.file_dialog_title,
        status_hint: prompt.status_hint,
    }
}

pub(crate) fn convert_action_descriptor(
    desc: EditionActionDescriptor,
) -> AndroidEditionActionDescriptor {
    let category = match desc.category {
        EditionActionCategory::Export => "export",
        EditionActionCategory::Security => "security",
        EditionActionCategory::Governance => "governance",
    };
    AndroidEditionActionDescriptor {
        id: desc.id,
        label: desc.label,
        description: desc.description,
        category: category.to_owned(),
        submit_label: desc.submit_label,
        fields: desc.fields.into_iter().map(convert_action_field).collect(),
    }
}

fn convert_action_field(field: EditionActionField) -> AndroidEditionActionField {
    let (kind, options) = match field.kind {
        EditionFieldKind::Text
        | EditionFieldKind::FileSet { .. }
        | EditionFieldKind::FilePath { .. }
        | EditionFieldKind::DirectoryPath
        | EditionFieldKind::FileOrDirectoryPath { .. }
        | EditionFieldKind::TextWithAction { .. } => ("text", Vec::new()),
        EditionFieldKind::Secret => ("secret", Vec::new()),
        EditionFieldKind::Checkbox => ("checkbox", Vec::new()),
        EditionFieldKind::Radio { options } => (
            "select",
            options
                .into_iter()
                .map(|opt| AndroidEditionSelectOption {
                    value: opt.value,
                    label: opt.label,
                })
                .collect(),
        ),
        EditionFieldKind::Select { options }
        | EditionFieldKind::Sequence(rocx_app_core::edition::EditionSequence {
            presets: options,
            ..
        }) => (
            "select",
            options
                .into_iter()
                .map(|opt| AndroidEditionSelectOption {
                    value: opt.value,
                    label: opt.label,
                })
                .collect(),
        ),
    };
    AndroidEditionActionField {
        id: field.id,
        label: field.label,
        placeholder: field.placeholder,
        kind: kind.to_owned(),
        options,
        default_value: field.default_value,
        required: field.required,
    }
}

pub(crate) fn parse_action_values_json(
    values_json: &str,
) -> Result<BTreeMap<String, String>, AndroidFfiError> {
    let trimmed = values_json.trim();
    if trimmed.is_empty() {
        return Ok(BTreeMap::new());
    }
    let parsed: Value = serde_json::from_str(trimmed)?;
    let Value::Object(map) = parsed else {
        return Err(AndroidFfiError::invalid_input(
            "values_json must be a JSON object",
        ));
    };

    let mut out = BTreeMap::new();
    for (key, value) in map {
        match value {
            Value::String(s) => {
                out.insert(key, s);
            }
            Value::Bool(b) => {
                out.insert(key, b.to_string());
            }
            Value::Number(n) => {
                out.insert(key, n.to_string());
            }
            Value::Null => {}
            Value::Array(_) | Value::Object(_) => {
                return Err(AndroidFfiError::invalid_input(format!(
                    "action field `{key}` must be a scalar JSON value"
                )));
            }
        }
    }
    Ok(out)
}

// Preserve the historical behavior as a test-only fixture.
#[cfg(all(test, feature = "pro"))]
mod pro_impl;

#[cfg(test)]
mod tests;
