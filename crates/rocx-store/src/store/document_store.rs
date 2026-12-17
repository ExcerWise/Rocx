//! Atomic single-story transaction engine backed by `OoxmlPackage` + `PartIndex`.

use std::collections::BTreeMap;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use rocx_contracts::{NodeId, OoxmlSignatureProvider, PartId, RevisionId};

use crate::errors::{StoreError, StoreRejection};
use crate::ops::section::governing_section_for_paragraph;
use crate::ops::{
    CompressedImageTarget, ImpactClass, TreeDocOp, apply_tree_op_with_signature_provider,
};
use crate::package::OoxmlPackage;
use crate::package_edit::validate_package_invariants;
use crate::revision_view::{
    DocumentProtection, DocumentProtectionEdit, read_document_protection, read_tracking_settings,
};
use crate::store::history::{
    CompositionCheckpoint, DEFAULT_HISTORY_LIMIT, HistoryEntry, HistoryState, SelectionMark,
};
use crate::store::{ModelChange, TransactionOptions, TransactionOrigin};
use crate::tree::{NodeIdAllocator, PartIndex, validate_part, validate_part_delta};

/// Staged transaction handle passed to [`TreeDocumentStore::transact_with`].
pub struct TransactionContext<'a> {
    pkg: OoxmlPackage,
    index: PartIndex,
    target_part: &'a PartId,
    allocators: BTreeMap<PartId, NodeIdAllocator>,
    impact: Option<ImpactClass>,
    dirty_nodes: Vec<NodeId>,
    created_nodes: Vec<NodeId>,
    deleted_nodes: Vec<NodeId>,
    touched_parts: Vec<PartId>,
    selection_before: Option<SelectionMark>,
    selection_after: Option<SelectionMark>,
    signature_provider: Option<&'a dyn OoxmlSignatureProvider>,
}

impl TransactionContext<'_> {
    /// Applies one [`TreeDocOp`] against this store's target story part.
    pub fn apply(&mut self, op: &TreeDocOp) -> Result<(), StoreRejection> {
        let part_id = self.target_part.clone();
        self.apply_to(&part_id, op)
    }

    /// Applies one [`TreeDocOp`] against a specific modeled `part_id` in the staged package.
    pub fn apply_to(&mut self, part_id: &PartId, op: &TreeDocOp) -> Result<(), StoreRejection> {
        let tracking = read_tracking_settings(&self.pkg);
        if tracking.track_revisions && !op.is_phase2_review_or_comment_op() {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }

        let protection = read_document_protection(&self.pkg);
        check_document_protection(&self.pkg, &self.index, part_id, protection, op)?;

        let part_exists = self.pkg.part(part_id).is_some();
        if !part_exists {
            return Err(StoreRejection::NodeNotFound);
        }
        let alloc = {
            let part_ref = self.pkg.part(part_id).ok_or(StoreRejection::NodeNotFound)?;
            self.allocators
                .entry(part_id.clone())
                .or_insert_with(|| NodeIdAllocator::from_part(part_ref))
        };

        let summary = if part_id == self.target_part {
            apply_tree_op_with_signature_provider(
                &mut self.pkg,
                &mut self.index,
                part_id,
                op,
                alloc,
                self.signature_provider,
            )?
        } else {
            let part_ref = self.pkg.part(part_id).ok_or(StoreRejection::NodeNotFound)?;
            let mut working_index = PartIndex::build(part_ref);
            apply_tree_op_with_signature_provider(
                &mut self.pkg,
                &mut working_index,
                part_id,
                op,
                alloc,
                self.signature_provider,
            )?
        };

        self.impact = Some(
            self.impact
                .map_or(summary.impact, |prev| prev.max(summary.impact)),
        );
        self.dirty_nodes.extend(summary.dirty_nodes);
        self.created_nodes.extend(summary.created_nodes);
        self.deleted_nodes.extend(summary.deleted_nodes);
        for tp in summary.touched_parts {
            if !self.touched_parts.contains(&tp) {
                self.touched_parts.push(tp);
            }
        }
        Ok(())
    }

    /// Overrides the selection mark saved for undo restoration.
    pub fn set_selection_before(&mut self, selection: Option<SelectionMark>) {
        self.selection_before = selection;
    }

    /// Overrides the selection mark saved for redo restoration and emitted on commit.
    pub fn set_selection_after(&mut self, selection: Option<SelectionMark>) {
        self.selection_after = selection;
    }

    /// Returns a read-only view of the staged [`OoxmlPackage`].
    #[must_use]
    pub const fn staged_package(&self) -> &OoxmlPackage {
        &self.pkg
    }
}

#[derive(Clone, Default)]
pub(crate) struct SignatureProviderSlot(pub(crate) Option<Arc<dyn OoxmlSignatureProvider>>);

impl fmt::Debug for SignatureProviderSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SignatureProviderSlot")
            .field(&self.0.as_ref().is_some_and(|p| p.is_supported()))
            .finish()
    }
}

/// Atomic canonical tree document store for one story part inside an [`OoxmlPackage`].
#[derive(Debug, Clone)]
pub struct TreeDocumentStore {
    package: OoxmlPackage,
    target_part: PartId,
    index: Arc<PartIndex>,
    revision: RevisionId,
    history: HistoryState,
    signature_provider: SignatureProviderSlot,
}

mod transact;

mod op_target_paragraph;
pub(crate) use self::op_target_paragraph::{check_document_protection, validate_staged_package};

pub use self::op_target_paragraph::{is_drawing_editable, is_paragraph_forms_protected};

#[derive(Clone, Copy)]
enum StoryHistoryMode {
    RecordLocal,
    SkipOnCrossPart,
    ForcePackageWide,
}

#[cfg(test)]
mod tests;
