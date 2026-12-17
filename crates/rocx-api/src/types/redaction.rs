use super::{Deserialize, Serialize};

/// Page-coordinate bounding rectangle for [`RedactionTarget::PageRect`] (`redact.addRect`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionPageRect {
    /// Zero-based page index where the redaction rectangle is placed.
    pub page_index: usize,
    /// Horizontal offset from the left page edge, in points.
    pub x_pt: f64,
    /// Vertical offset from the top page edge, in points.
    pub y_pt: f64,
    /// Rectangle width in points.
    pub width_pt: f64,
    /// Rectangle height in points.
    pub height_pt: f64,
}

/// Result returned by [`crate::DocxClient::apply_redactions_to_document`] (`redact.applyToDocument`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyRedactionsResult {
    /// Number of redaction mutations applied to document nodes.
    pub applied_count: usize,
    /// Number of page-coordinate rectangle marks skipped during in-place text/node redaction.
    pub skipped_rects: usize,
    /// Number of targeted node marks skipped because they could not be removed.
    pub skipped_nodes: usize,
    /// Identifiers of nodes that could not be removed during application.
    pub unremovable_nodes: Vec<u64>,
}
