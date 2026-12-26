//! Ergonomic Zotero Reference Manager helpers on [`crate::DocxClient`].

use rocx_contracts::{ZoteroConnectionStatus, ZoteroDocumentCitationInfo, ZoteroDocumentPrefs};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::client::DocxClient;
use crate::error::ApiError;

/// Compact Zotero metadata summary for `inspect --summary --json` and programmatic clients.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZoteroDocumentSummary {
    /// `true` when `docProps/custom.xml` stores `ZOTERO_PREF_*` preferences.
    pub has_prefs: bool,
    /// Active CSL style URI/ID when preferences are present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style_id: Option<String>,
    /// Active CSL locale tag when preferences are present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    /// Total live `ADDIN ZOTERO_ITEM` citation fields across document stories.
    pub citation_count: usize,
    /// `true` when a live `ADDIN ZOTERO_BIBL` field is present.
    pub has_bibliography: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DocumentCitationsEnvelope {
    prefs: Option<ZoteroDocumentPrefs>,
    citations: Vec<ZoteroDocumentCitationInfo>,
    citation_count: usize,
    has_bibliography: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshEnvelope {
    updated_count: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UnlinkEnvelope {
    unlinked: bool,
}

impl DocxClient {
    /// Probes the configured Zotero backend status (`zotero.status`).
    pub fn zotero_status(&mut self) -> Result<ZoteroConnectionStatus, ApiError> {
        self.execute_typed("zotero.status", json!({}))
    }

    /// Returns a compact summary of Zotero preferences, citations, and bibliography presence.
    pub fn zotero_document_summary(&mut self) -> Result<ZoteroDocumentSummary, ApiError> {
        let env: DocumentCitationsEnvelope =
            self.execute_typed("zotero.listDocumentCitations", json!({}))?;
        let has_prefs = env.prefs.is_some();
        let (style_id, locale) = match env.prefs {
            Some(prefs) => (Some(prefs.style_id), Some(prefs.locale)),
            None => (None, None),
        };
        Ok(ZoteroDocumentSummary {
            has_prefs,
            style_id,
            locale,
            citation_count: env.citation_count,
            has_bibliography: env.has_bibliography,
        })
    }

    /// Lists all live Zotero citation fields across document stories (`zotero.listDocumentCitations`).
    pub fn zotero_document_citations(
        &mut self,
    ) -> Result<Vec<ZoteroDocumentCitationInfo>, ApiError> {
        let env: DocumentCitationsEnvelope =
            self.execute_typed("zotero.listDocumentCitations", json!({}))?;
        Ok(env.citations)
    }

    /// Refreshes Zotero citations and bibliography (`zotero.refresh`).
    pub fn zotero_refresh(&mut self, offline_only: bool) -> Result<usize, ApiError> {
        let env: RefreshEnvelope =
            self.execute_typed("zotero.refresh", json!({ "offlineOnly": offline_only }))?;
        Ok(env.updated_count)
    }

    /// Unlinks all Zotero fields and removes `ZOTERO_PREF_*` metadata (`zotero.unlinkCitations`).
    pub fn zotero_unlink_citations(&mut self) -> Result<bool, ApiError> {
        let env: UnlinkEnvelope = self.execute_typed("zotero.unlinkCitations", json!({}))?;
        Ok(env.unlinked)
    }
}

#[cfg(test)]
mod tests;
