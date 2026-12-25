//! Typed document query, selection inspection, search, and word-count facades for [`crate::DocxClient`].

use serde::Serialize;
use serde_json::{Value, json};

use crate::client::DocxClient;
use crate::error::ApiError;
use crate::types::{
    DocumentSummary, DocumentText, FindParams, FindResult, OutlineResult, ParagraphPage,
    ParagraphQueryOptions, SelectionInfo, SetSelectionParams, TablePage, TableQueryOptions,
    TextQueryOptions, WordCountMethod, WordCountStats,
};

impl DocxClient {
    /// Returns projected plain text across visible paragraphs in the target story (`doc.getText`).
    pub fn get_text(&mut self, options: TextQueryOptions) -> Result<DocumentText, ApiError> {
        let params = serialize_params(&options)?;
        self.execute_typed("doc.getText", params)
    }

    /// Returns a paginated slice of paragraphs in the target story (`doc.getParagraphs`).
    pub fn get_paragraphs(
        &mut self,
        options: ParagraphQueryOptions,
    ) -> Result<ParagraphPage, ApiError> {
        let params = serialize_params(&options)?;
        self.execute_typed("doc.getParagraphs", params)
    }

    /// Returns a paginated slice of body tables and projected cell text (`doc.getTables`).
    pub fn get_tables(&mut self, options: TableQueryOptions) -> Result<TablePage, ApiError> {
        let params = serialize_params(&options)?;
        self.execute_typed("doc.getTables", params)
    }

    /// Returns bounded heading outline entries for the main document body (`doc.getOutline`).
    pub fn get_outline(&mut self, max_entries: Option<usize>) -> Result<OutlineResult, ApiError> {
        let params = match max_entries {
            Some(max) => json!({ "maxEntries": max }),
            None => json!({}),
        };
        self.execute_typed("doc.getOutline", params)
    }

    /// Returns the active selection coordinates and bounded selected text (`doc.getSelection`).
    pub fn get_selection(&mut self) -> Result<SelectionInfo, ApiError> {
        self.execute_typed("doc.getSelection", json!({}))
    }

    /// Moves the selection to `target` with server-side non-surrogate UTF-16 boundary clamping
    /// (`doc.setSelection`).
    pub fn set_selection(&mut self, target: SetSelectionParams) -> Result<SelectionInfo, ApiError> {
        let params = serialize_params(&target)?;
        self.execute_typed("doc.setSelection", params)
    }

    /// Computes visible document and selection word, character, and paragraph counts
    /// (`doc.wordCount`).
    pub fn word_count(&mut self) -> Result<WordCountStats, ApiError> {
        self.execute_typed("doc.wordCount", json!({}))
    }

    /// Computes visible document and selection word counts with optional note inclusion and method
    /// override (`doc.wordCount`).
    pub fn word_count_with_options(
        &mut self,
        include_notes: bool,
        method: Option<WordCountMethod>,
    ) -> Result<WordCountStats, ApiError> {
        let params = match method {
            Some(m) => json!({ "includeNotes": include_notes, "method": m.as_str() }),
            None => json!({ "includeNotes": include_notes }),
        };
        self.execute_typed("doc.wordCount", params)
    }

    /// Updates the active session default [`WordCountMethod`] (`view.setWordCountMethod`).
    pub fn set_word_count_method(
        &mut self,
        method: WordCountMethod,
    ) -> Result<WordCountMethod, ApiError> {
        #[derive(serde::Deserialize)]
        struct SetMethodResponse {
            method: WordCountMethod,
        }
        let resp: SetMethodResponse = self.execute_typed(
            "view.setWordCountMethod",
            json!({ "method": method.as_str() }),
        )?;
        Ok(resp.method)
    }

    /// Searches the active story for bounded matches and optionally selects the next hit
    /// (`doc.find`).
    pub fn find(&mut self, params: FindParams) -> Result<FindResult, ApiError> {
        let json_params = serialize_params(&params)?;
        self.execute_typed("doc.find", json_params)
    }

    /// Captures a bounded structural, lifecycle, count, and outline summary of the document.
    pub fn document_summary(&mut self) -> Result<DocumentSummary, ApiError> {
        let snap = self.snapshot()?;
        let word_count = self.word_count()?;
        let paragraphs = self.get_paragraphs(ParagraphQueryOptions {
            story: None,
            offset: Some(0),
            limit: Some(0),
            include_runs: false,
        })?;
        let tables = self.get_tables(TableQueryOptions {
            offset: Some(0),
            limit: Some(0),
            max_cells_per_table: Some(0),
        })?;
        let outline = self.get_outline(None)?;
        Ok(DocumentSummary {
            document_id: snap.document_id,
            revision: snap.revision,
            dirty: snap.dirty,
            requires_save_as: snap.requires_save_as,
            source_path: snap.source_path,
            opened_format_id: snap.opened_format_id,
            lossy_source: snap.lossy_source,
            track_revisions: snap.track_revisions,
            markup_mode: snap.markup_mode,
            page_count: snap.page_count,
            paragraph_count: paragraphs.total_paragraphs,
            table_count: tables.total_tables,
            word_count,
            outline,
            can_undo: snap.can_undo,
            can_redo: snap.can_redo,
        })
    }
}

fn serialize_params<T: Serialize>(value: &T) -> Result<Value, ApiError> {
    serde_json::to_value(value).map_err(|err| {
        ApiError::InvalidArgument(format!("failed to serialize query parameters: {err}"))
    })
}

#[cfg(test)]
mod tests;
