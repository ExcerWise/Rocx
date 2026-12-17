//! Atomic document/package stores, O(1) undo/redo, rollback, and semantic model changes.

pub mod document_store;
pub mod history;
pub mod package_store;

use rocx_contracts::{NodeId, PartId, RevisionId};
use serde::{Deserialize, Serialize};

pub use document_store::{
    TransactionContext, TreeDocumentStore, is_drawing_editable, is_paragraph_forms_protected,
};
pub use history::{DEFAULT_HISTORY_LIMIT, HistoryEntry, HistoryGroup, SelectionMark};
pub use package_store::{
    DEFAULT_MAX_EDITABLE_STORY_PARTS, TreePackageStore, scrub_privacy_metadata,
};

pub use crate::ops::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES,
    BorderEdgeName, BorderEdgeWrite, CaptionPosition, CompiledIndexParagraph,
    CompressedImageTarget, ContentControlKind, ContentControlListItem, ContentControlLock,
    ContentControlValue, DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap,
    DrawingWrapText, EquationInput, HeaderFooterKind, HeaderFooterSlotSummary, HeaderFooterType,
    HorizontalAlign, HorizontalPlacement, HorizontalRelativeFrom, ImpactClass, IndexEntrySpec,
    LegacyFormFieldKind, LegacyFormFieldSpec, LifecycleOp, ListKind, MAX_LINKED_TEXTBOX_CHAIN,
    MAX_SECTION_COLUMNS, MultilevelListLevelSpec,
    MultilevelListSpec, NoteNumberFormat, NotePosition, NoteRestartRule,
    NumberingDefinitionSummary, OoxmlProperty, PageBordersDisplay, PageBordersOffset,
    PageBordersSpec, PageBordersZOrder, PageFieldKind, PageOrientation, SectionBreakType,
    SectionColumnEntry, SectionColumnsSpec, SectionHeaderFooterSummary, SectionPageSetupSpec,
    SectionVerticalAlign, ShapeInsertSpec, ShapeSummary, ShapeTextInsets, ShapeUpdateSpec,
    ShapeVerticalAnchor, TabAlignment, TabLeader, TabStopWrite, TableAlignment, TableBorderEdge,
    TableBorderWrite, TableCellHorizontalAlignment, TableCellMarginsSpec,
    TableCellVerticalAlignment, TableFloatingPositionSpec, TableLookSpec, TableRowHeightRule,
    TableSortKey, TableSortSpec, TableWidthUnit, ThemeColorSchemeSpec, ThemeFontSchemeSpec,
    TocEntry, TrackedTableCellPropertiesSpec, TrackedTablePropertiesSpec,
    TrackedTableRowPropertiesSpec, TreeDocOp, VerticalAlign, VerticalPlacement,
    VerticalRelativeFrom, WatermarkSpec,
    list_numbering_definitions, read_drawing_effects, read_section_hf_state, read_shape_summary,
    section_anchor_paragraph,
};

/// Note stream kind addressed by [`StoryScope::NotesPart`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum NoteKind {
    /// `word/footnotes.xml`.
    Footnote,
    /// `word/endnotes.xml`.
    Endnote,
}

/// Editable story stream targeted inside [`TreePackageStore`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum StoryScope {
    /// Main document story (`word/document.xml`).
    Body,
    /// Header or footer part referenced by relationship ID `rel_id` on main document `.rels`.
    HeaderFooter {
        /// Relationship ID (`rIdN`) from `word/_rels/document.xml.rels`.
        rel_id: String,
    },
    /// Shared footnotes or endnotes part.
    NotesPart {
        /// Footnote vs endnote stream.
        note_kind: NoteKind,
    },
    /// Shared comments part (`word/comments.xml`).
    Comments,
}

/// Provenance tag attached to a committed transaction.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TransactionOrigin {
    /// Direct local user or API mutation.
    #[default]
    Local,
    /// Reconciliation committed from an editor surface projection.
    Projection,
    /// Snapshot restoration triggered by `undo`.
    Undo,
    /// Snapshot restoration triggered by `redo`.
    Redo,
    /// Remote or synchronized collaboration edit.
    Collaboration,
    /// Internal engine maintenance step.
    System,
    /// Caller-defined custom origin tag.
    Custom(String),
}

/// Options controlling history recording, grouping, origin, and selection restoration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionOptions {
    /// Provenance recorded in [`ModelChange`].
    pub origin: TransactionOrigin,
    /// Whether the transaction records an undo entry (`true` by default).
    pub records_history: bool,
    /// Intent token collapsing consecutive same-token edits into one undo entry.
    pub history_group: Option<HistoryGroup>,
    /// Optional minimum [`ImpactClass`] published in [`ModelChange`].
    pub minimum_impact: Option<ImpactClass>,
    /// Selection before the edit, restored by `undo`.
    pub selection_before: Option<SelectionMark>,
    /// Selection after the edit, restored by `redo` and emitted on commit.
    pub selection_after: Option<SelectionMark>,
}

impl Default for TransactionOptions {
    fn default() -> Self {
        Self::interactive()
    }
}

impl TransactionOptions {
    /// Default interactive options (`origin = Local`, `records_history = true`).
    #[must_use]
    pub fn interactive() -> Self {
        Self::with_history(true)
    }

    /// Interactive options with explicit history recording (`origin = Local`, `records_history`).
    #[must_use]
    pub const fn with_history(records_history: bool) -> Self {
        Self {
            origin: TransactionOrigin::Local,
            records_history,
            history_group: None,
            minimum_impact: None,
            selection_before: None,
            selection_after: None,
        }
    }
}

/// Summary published by every committed store mutation, undo, or redo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChange {
    /// Revision identifier before the change.
    pub from_revision: RevisionId,
    /// Monotonic revision identifier after the change.
    pub to_revision: RevisionId,
    /// Provenance tag.
    pub origin: TransactionOrigin,
    /// Widest layout/render impact induced by the change.
    pub impact: ImpactClass,
    /// Existing nodes modified by the transaction.
    pub dirty_nodes: Vec<NodeId>,
    /// Newly minted nodes.
    pub created_nodes: Vec<NodeId>,
    /// Deleted nodes.
    pub deleted_nodes: Vec<NodeId>,
    /// OPC parts modified by the transaction.
    pub touched_parts: Vec<PartId>,
    /// Story scope when emitted by [`TreePackageStore`].
    pub story: Option<StoryScope>,
    /// Associated caret/selection mark.
    pub selection: Option<SelectionMark>,
}

#[cfg(test)]
mod tests;
