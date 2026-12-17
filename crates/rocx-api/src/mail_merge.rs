//! Typed offline Mail Merge API methods on [`crate::DocxClient`].

use rocx_commands::CommandOutcome;
use rocx_store::MailMergeSettings;
use serde_json::{Map, Value, json};

use crate::client::DocxClient;
use crate::editing::path_to_utf8;
use crate::error::ApiError;
use crate::types::{
    MailMergeDataSourceInput, MailMergeExecuteParams, MailMergeExecuteResult,
    MailMergeFieldInsertParams, MailMergeStateInfo,
};

impl DocxClient {
    /// Returns the active Mail Merge `<w:mailMerge>` settings, loaded dataset metadata,
    /// and preview status (`mailMerge.getState`).
    pub fn mail_merge_state(&mut self) -> Result<MailMergeStateInfo, ApiError> {
        self.execute_typed("mailMerge.getState", json!({}))
    }

    /// Updates or clears `<w:mailMerge>` inside `word/settings.xml` (`mailMerge.setSettings`).
    ///
    /// Passing `None` strips `<w:mailMerge>` from `word/settings.xml`.
    pub fn set_mail_merge_settings(
        &mut self,
        settings: Option<&MailMergeSettings>,
    ) -> Result<MailMergeStateInfo, ApiError> {
        let payload = match settings {
            Some(s) => json!({ "settings": s }),
            None => json!({ "clear": true }),
        };
        self.execute_typed("mailMerge.setSettings", payload)
    }

    /// Loads an explicit local CSV/JSON file, inline payload, or in-memory table into the
    /// session's Mail Merge engine (`mailMerge.loadDataSource`).
    pub fn load_mail_merge_data_source(
        &mut self,
        source: &MailMergeDataSourceInput,
    ) -> Result<MailMergeStateInfo, ApiError> {
        let payload = match source {
            MailMergeDataSourceInput::File {
                path,
                format,
                delimiter,
            } => {
                let mut map = Map::new();
                map.insert("path".to_owned(), json!(path_to_utf8(path)?));
                if let Some(fmt) = format {
                    map.insert("format".to_owned(), json!(fmt));
                }
                if let Some(delim) = delimiter {
                    map.insert("delimiter".to_owned(), json!(delim));
                }
                Value::Object(map)
            }
            MailMergeDataSourceInput::Inline {
                format,
                content,
                delimiter,
            } => {
                let mut inline = Map::new();
                inline.insert("format".to_owned(), json!(format));
                inline.insert("content".to_owned(), json!(content));
                let mut map = Map::new();
                map.insert("inline".to_owned(), Value::Object(inline));
                if let Some(delim) = delimiter {
                    map.insert("delimiter".to_owned(), json!(delim));
                }
                Value::Object(map)
            }
            MailMergeDataSourceInput::Table { headers, rows } => {
                json!({
                    "table": {
                        "headers": headers,
                        "rows": rows,
                    }
                })
            }
            MailMergeDataSourceInput::Clear => json!({ "clear": true }),
        };
        self.execute_typed("mailMerge.loadDataSource", payload)
    }

    /// Switches the active zero-based Mail Merge preview record (`None` disables preview)
    /// (`mailMerge.setPreviewRecord`).
    pub fn set_mail_merge_preview_record(
        &mut self,
        record_index: Option<usize>,
    ) -> Result<MailMergeStateInfo, ApiError> {
        self.execute_typed(
            "mailMerge.setPreviewRecord",
            json!({ "recordIndex": record_index }),
        )
    }

    /// Inserts a validated Mail Merge field at the current caret/selection (`mailMerge.insertField`).
    pub fn insert_mail_merge_field(
        &mut self,
        params: &MailMergeFieldInsertParams,
    ) -> Result<CommandOutcome, ApiError> {
        let mut map = Map::new();
        map.insert("kind".to_owned(), json!(params.kind));
        if let Some(name) = &params.field_name {
            map.insert("fieldName".to_owned(), json!(name));
        }
        if let Some(before) = &params.before {
            map.insert("before".to_owned(), json!(before));
        }
        if let Some(after) = &params.after {
            map.insert("after".to_owned(), json!(after));
        }
        if params.mapped {
            map.insert("mapped".to_owned(), json!(true));
        }
        if params.vertical {
            map.insert("vertical".to_owned(), json!(true));
        }
        if let Some(fb) = &params.fallback {
            map.insert("fallback".to_owned(), json!(fb));
        }
        if let Some(e1) = &params.expr1 {
            map.insert("expr1".to_owned(), json!(e1));
        }
        if let Some(op) = &params.op {
            map.insert("op".to_owned(), json!(op));
        }
        if let Some(e2) = &params.expr2 {
            map.insert("expr2".to_owned(), json!(e2));
        }
        self.execute_json("mailMerge.insertField", Value::Object(map))
    }

    /// Executes offline batch Mail Merge against the loaded dataset (`mailMerge.execute`).
    pub fn execute_mail_merge(
        &mut self,
        params: &MailMergeExecuteParams,
    ) -> Result<MailMergeExecuteResult, ApiError> {
        let mut map = Map::new();
        map.insert("mode".to_owned(), json!(params.mode.as_str()));
        map.insert(
            "outputPath".to_owned(),
            json!(path_to_utf8(&params.output_path)?),
        );
        if let Some(limit) = params.limit {
            map.insert("limit".to_owned(), json!(limit));
        }
        if let Some(prefix) = &params.prefix {
            map.insert("prefix".to_owned(), json!(prefix));
        }
        self.execute_typed("mailMerge.execute", Value::Object(map))
    }
}

#[cfg(test)]
mod tests;
