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

impl TreeDocumentStore {
    /// Constructs a store targeting the main document part of `pkg`.
    #[must_use]
    pub fn new(pkg: OoxmlPackage) -> Self {
        let target_part = pkg.main_part_id().clone();
        let index = Arc::new(PartIndex::build(pkg.main_part()));
        Self {
            package: pkg,
            target_part,
            index,
            revision: RevisionId(0),
            history: HistoryState::new(DEFAULT_HISTORY_LIMIT),
            signature_provider: SignatureProviderSlot::default(),
        }
    }

    /// Constructs a store targeting a specific modeled `target_part` inside `pkg`.
    pub fn for_part(pkg: OoxmlPackage, target_part: PartId) -> Result<Self, StoreRejection> {
        Self::with_history_limit(pkg, target_part, DEFAULT_HISTORY_LIMIT)
    }

    /// Constructs a store for `target_part` with an explicit undo retention limit.
    pub(crate) fn with_history_limit(
        pkg: OoxmlPackage,
        target_part: PartId,
        history_limit: usize,
    ) -> Result<Self, StoreRejection> {
        let part = pkg.part(&target_part).ok_or(StoreRejection::NodeNotFound)?;
        let index = Arc::new(PartIndex::build(part));
        Ok(Self {
            package: pkg,
            target_part,
            index,
            revision: RevisionId(0),
            history: HistoryState::new(history_limit),
            signature_provider: SignatureProviderSlot::default(),
        })
    }

    /// Attaches or clears the optional [`OoxmlSignatureProvider`] used to authorize
    /// Signature Line SDT authoring and mutations inside transactions.
    pub fn set_signature_provider(&mut self, provider: Option<Arc<dyn OoxmlSignatureProvider>>) {
        self.signature_provider = SignatureProviderSlot(provider);
    }

    /// Returns the attached [`OoxmlSignatureProvider`], if any.
    #[must_use]
    pub fn signature_provider(&self) -> Option<&dyn OoxmlSignatureProvider> {
        self.signature_provider.0.as_deref()
    }

    /// Returns the target story [`PartId`] owned by this store.
    #[must_use]
    pub const fn target_part_id(&self) -> &PartId {
        &self.target_part
    }

    /// Returns a reference to the active [`OoxmlPackage`].
    #[must_use]
    pub const fn package(&self) -> &OoxmlPackage {
        &self.package
    }

    /// Returns an O(1) `Arc`-cloned snapshot of the active [`OoxmlPackage`].
    #[must_use]
    pub fn snapshot(&self) -> OoxmlPackage {
        self.package.clone()
    }

    /// Returns the monotonic [`RevisionId`] of the current state.
    #[must_use]
    pub const fn revision(&self) -> RevisionId {
        self.revision
    }

    /// Returns the active [`PartIndex`] for this store's target story part.
    #[must_use]
    pub fn index(&self) -> &PartIndex {
        &self.index
    }

    /// Applies `ops` atomically with default [`TransactionOptions`].
    pub fn transact<I: AsRef<[TreeDocOp]>>(
        &mut self,
        ops: I,
    ) -> Result<ModelChange, StoreRejection> {
        self.transact_with_options(ops, TransactionOptions::default())
    }

    /// Applies `ops` atomically with explicit `opts`.
    pub fn transact_with_options<I: AsRef<[TreeDocOp]>>(
        &mut self,
        ops: I,
        opts: TransactionOptions,
    ) -> Result<ModelChange, StoreRejection> {
        let ops_slice = ops.as_ref();
        self.transact_with(opts, |ctx| {
            for op in ops_slice {
                ctx.apply(op)?;
            }
            Ok(())
        })
    }

    /// Runs a staged transaction closure inside a `catch_unwind` rollback boundary.
    pub fn transact_with<F>(
        &mut self,
        opts: TransactionOptions,
        f: F,
    ) -> Result<ModelChange, StoreRejection>
    where
        F: FnOnce(&mut TransactionContext<'_>) -> Result<(), StoreRejection>,
    {
        self.transact_internal(opts, StoryHistoryMode::RecordLocal, true, f)
    }

    pub(crate) fn transact_for_package_story<I: AsRef<[TreeDocOp]>>(
        &mut self,
        ops: I,
        opts: TransactionOptions,
        allow_coalesce_with_previous: bool,
    ) -> Result<ModelChange, StoreRejection> {
        let ops_slice = ops.as_ref();
        let mode = if ops_slice
            .iter()
            .any(TreeDocOp::is_package_wide_review_or_comment)
        {
            StoryHistoryMode::ForcePackageWide
        } else {
            StoryHistoryMode::SkipOnCrossPart
        };
        self.transact_internal(opts, mode, allow_coalesce_with_previous, |ctx| {
            for op in ops_slice {
                ctx.apply(op)?;
            }
            Ok(())
        })
    }

    fn transact_internal<F>(
        &mut self,
        opts: TransactionOptions,
        history_mode: StoryHistoryMode,
        allow_coalesce_with_previous: bool,
        f: F,
    ) -> Result<ModelChange, StoreRejection>
    where
        F: FnOnce(&mut TransactionContext<'_>) -> Result<(), StoreRejection>,
    {
        let mut ctx = TransactionContext {
            pkg: self.package.clone(),
            index: (*self.index).clone(),
            target_part: &self.target_part,
            allocators: BTreeMap::new(),
            impact: None,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
            selection_before: opts.selection_before,
            selection_after: opts.selection_after,
            signature_provider: self.signature_provider.0.as_deref(),
        };

        let result = catch_unwind(AssertUnwindSafe(|| {
            f(&mut ctx)?;
            validate_staged_package(&self.package, &ctx.pkg, &ctx.touched_parts)
        }));

        match result {
            Err(_) => Err(StoreRejection::InvalidOperation(
                "transaction panicked and rolled back atomically".to_owned(),
            )),
            Ok(Err(rejection)) => Err(rejection),
            Ok(Ok(())) => {
                if ctx.touched_parts.is_empty() && ctx.pkg == self.package {
                    self.history.close_open_group();
                    return Ok(ModelChange {
                        from_revision: self.revision,
                        to_revision: self.revision,
                        origin: opts.origin,
                        impact: opts.minimum_impact.unwrap_or(ImpactClass::TextLocal),
                        dirty_nodes: Vec::new(),
                        created_nodes: Vec::new(),
                        deleted_nodes: Vec::new(),
                        touched_parts: Vec::new(),
                        story: None,
                        selection: ctx.selection_after,
                    });
                }

                let from_rev = self.revision;
                let to_rev = RevisionId(self.revision.0.saturating_add(1));
                let touched_non_story = ctx.touched_parts.iter().any(|p| {
                    p != &self.target_part
                        && !super::TreePackageStore::is_layout_neutral_part_in_tx(
                            p,
                            &self.target_part,
                            &ctx.touched_parts,
                        )
                });
                let skip_story_history = matches!(history_mode, StoryHistoryMode::ForcePackageWide)
                    || (matches!(history_mode, StoryHistoryMode::SkipOnCrossPart)
                        && touched_non_story);
                if skip_story_history {
                    self.history.close_open_group();
                    if opts.records_history {
                        self.history.clear_redo();
                    }
                } else {
                    if !allow_coalesce_with_previous {
                        self.history.close_open_group();
                    }
                    let before_entry = HistoryEntry {
                        package: self.package.clone(),
                        index: Arc::clone(&self.index),
                        target_part: self.target_part.clone(),
                        revision: from_rev,
                        selection_before: ctx.selection_before,
                        selection_after: ctx.selection_after,
                        group: opts.history_group,
                    };
                    self.history
                        .record_commit(before_entry, opts.records_history);
                }

                let final_index = if let Some(target_in_pkg) = ctx.pkg.part(&self.target_part) {
                    if ctx.touched_parts.contains(&self.target_part) {
                        Arc::new(ctx.index)
                    } else if Arc::ptr_eq(&target_in_pkg.root, &self.package.main_part().root) {
                        Arc::clone(&self.index)
                    } else {
                        Arc::new(PartIndex::build(target_in_pkg))
                    }
                } else {
                    Arc::clone(&self.index)
                };

                self.package = ctx.pkg;
                self.index = final_index;
                self.revision = to_rev;

                let base_impact = ctx.impact.unwrap_or(ImpactClass::TextLocal);
                let impact = opts
                    .minimum_impact
                    .map_or(base_impact, |min| base_impact.max(min));

                Ok(ModelChange {
                    from_revision: from_rev,
                    to_revision: to_rev,
                    origin: opts.origin,
                    impact,
                    dirty_nodes: ctx.dirty_nodes,
                    created_nodes: ctx.created_nodes,
                    deleted_nodes: ctx.deleted_nodes,
                    touched_parts: ctx.touched_parts,
                    story: None,
                    selection: ctx.selection_after,
                })
            }
        }
    }

    /// Undoes the newest history entry, if available.
    pub fn undo(&mut self) -> Option<ModelChange> {
        let entry = self.history.pop_undo_push_redo(
            self.package.clone(),
            Arc::clone(&self.index),
            self.target_part.clone(),
            self.revision,
        )?;
        let from_rev = self.revision;
        let to_rev = RevisionId(self.revision.0.saturating_add(1));
        self.package = entry.package;
        self.target_part = entry.target_part;
        self.index = entry.index;
        self.revision = to_rev;

        Some(ModelChange {
            from_revision: from_rev,
            to_revision: to_rev,
            origin: TransactionOrigin::Undo,
            impact: ImpactClass::Global,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![self.target_part.clone()],
            story: None,
            selection: entry.selection_before,
        })
    }

    /// Redoes the most recently undone entry, if available.
    pub fn redo(&mut self) -> Option<ModelChange> {
        let entry = self.history.pop_redo_push_undo(
            self.package.clone(),
            Arc::clone(&self.index),
            self.target_part.clone(),
            self.revision,
        )?;
        let from_rev = self.revision;
        let to_rev = RevisionId(self.revision.0.saturating_add(1));
        self.package = entry.package;
        self.target_part = entry.target_part;
        self.index = entry.index;
        self.revision = to_rev;

        Some(ModelChange {
            from_revision: from_rev,
            to_revision: to_rev,
            origin: TransactionOrigin::Redo,
            impact: ImpactClass::Global,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![self.target_part.clone()],
            story: None,
            selection: entry.selection_after,
        })
    }

    /// Starts an IME/gesture composition checkpoint that collapses until `end_composition`.
    pub fn begin_composition(&mut self) {
        self.history.begin_composition(CompositionCheckpoint {
            before_package: self.package.clone(),
            before_index: Arc::clone(&self.index),
            before_target_part: self.target_part.clone(),
            before_revision: self.revision,
            selection_before: None,
            selection_after: None,
            has_changes: false,
        });
    }

    /// Commits any transactions executed since `begin_composition` as a single undo entry.
    pub fn end_composition(&mut self) {
        let _ = self.end_composition_recorded();
    }

    pub(crate) fn end_composition_recorded(&mut self) -> bool {
        self.history.end_composition_recorded()
    }

    /// Rolls back `package` and `index` to the pre-composition snapshot without pushing undo.
    pub fn cancel_composition(&mut self) {
        let _ = self.cancel_composition_rolled_back();
    }

    pub(crate) fn cancel_composition_rolled_back(&mut self) -> bool {
        if let Some(comp) = self.history.cancel_composition() {
            self.package = comp.before_package;
            self.target_part = comp.before_target_part;
            self.index = comp.before_index;
            self.revision = RevisionId(self.revision.0.saturating_add(1));
            true
        } else {
            false
        }
    }

    /// Returns `true` when at least one undo entry is available.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// Returns `true` when at least one redo entry is available.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// Synchronizes an updated package state into this story store (for coordinator sync).
    pub(crate) fn replace_package_preserving_history(&mut self, pkg: OoxmlPackage) {
        if let Some(part) = pkg.part(&self.target_part) {
            let need_reindex = self
                .package
                .part(&self.target_part)
                .is_none_or(|prev| !Arc::ptr_eq(&prev.root, &part.root));
            if need_reindex {
                self.index = Arc::new(PartIndex::build(part));
            }
        }
        self.package = pkg;
    }

    /// Switches target story part when a `rel_id` is reused after deletion, preserving history.
    pub(crate) fn switch_target_part_preserving_history(
        &mut self,
        pkg: OoxmlPackage,
        target_part: PartId,
    ) {
        if self.target_part != target_part {
            self.target_part = target_part;
            if let Some(part) = pkg.part(&self.target_part) {
                self.index = Arc::new(PartIndex::build(part));
            }
        }
        self.replace_package_preserving_history(pkg);
    }

    pub(crate) fn close_open_group(&mut self) {
        self.history.close_open_group();
    }

    pub(crate) fn sync_revision_at_least(&mut self, min_rev: RevisionId) {
        if self.revision < min_rev {
            self.revision = min_rev;
        }
    }

    pub(crate) fn map_history_packages<F>(
        &mut self,
        f: F,
    ) -> Result<(), crate::errors::StoreError>
    where
        F: FnMut(&mut OoxmlPackage) -> Result<(), crate::errors::StoreError>,
    {
        self.history.map_packages(f)
    }

    #[must_use]
    pub(crate) const fn is_composing(&self) -> bool {
        self.history.is_composing()
    }
}

#[derive(Clone, Copy)]
enum StoryHistoryMode {
    RecordLocal,
    SkipOnCrossPart,
    ForcePackageWide,
}

fn map_store_err_to_rejection(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

pub(crate) fn validate_staged_package(
    prev_pkg: &OoxmlPackage,
    next_pkg: &OoxmlPackage,
    touched_parts: &[PartId],
) -> Result<(), StoreRejection> {
    for part_id in touched_parts {
        let Some(next_part) = next_pkg.part(part_id) else {
            continue;
        };
        let res = match prev_pkg.part(part_id) {
            Some(prev_part) => validate_part_delta(prev_part, next_part),
            None => validate_part(next_part),
        };
        res.map_err(map_store_err_to_rejection)?;
    }
    validate_package_invariants(next_pkg).map_err(map_store_err_to_rejection)
}

/// Returns `true` when `op` is permitted under `<w:documentProtection w:edit="forms"/>`.
#[must_use]
pub(crate) const fn is_forms_exempt_op(op: &TreeDocOp) -> bool {
    matches!(
        op,
        TreeDocOp::SetContentControlValue { .. }
            | TreeDocOp::SetLegacyCheckbox { .. }
            | TreeDocOp::SetLegacyDropdown { .. }
            | TreeDocOp::SetTextFormFieldDefault { .. }
    )
}

fn owning_paragraph_id(index: &PartIndex, mut node_id: NodeId) -> NodeId {
    for _ in 0..1024 {
        if index.paragraph_ordinal(node_id).is_some() {
            return node_id;
        }
        let Some(parent) = index.parent_of(node_id) else {
            break;
        };
        node_id = parent;
    }
    node_id
}

fn op_target_paragraph_id(index: &PartIndex, op: &TreeDocOp) -> Option<NodeId> {
    match op {
        TreeDocOp::InsertText { paragraph_id, .. }
        | TreeDocOp::DeleteText { paragraph_id, .. }
        | TreeDocOp::InsertTab { paragraph_id, .. }
        | TreeDocOp::InsertHardBreak { paragraph_id, .. }
        | TreeDocOp::InsertPageBreak { paragraph_id, .. }
        | TreeDocOp::SplitParagraph { paragraph_id, .. }
        | TreeDocOp::SetRunProperties { paragraph_id, .. }
        | TreeDocOp::SetRunLanguage { paragraph_id, .. }
        | TreeDocOp::SetRunTypography { paragraph_id, .. }
        | TreeDocOp::SetEmphasisMark { paragraph_id, .. }
        | TreeDocOp::InsertRuby { paragraph_id, .. }
        | TreeDocOp::UpdateRuby { paragraph_id, .. }
        | TreeDocOp::RemoveRuby { paragraph_id, .. }
        | TreeDocOp::SetParagraphProperties { paragraph_id, .. }
        | TreeDocOp::SetParagraphMarkProperties { paragraph_id, .. }
        | TreeDocOp::ClearParagraphMarkTypography { paragraph_id }
        | TreeDocOp::SetParagraphTabStops { paragraph_id, .. }
        | TreeDocOp::SetParagraphBorders { paragraph_id, .. }
        | TreeDocOp::SetDropCap { paragraph_id, .. }
        | TreeDocOp::SetListLevel { paragraph_id, .. }
        | TreeDocOp::SetListNumbering { paragraph_id, .. }
        | TreeDocOp::SetSectionMark { paragraph_id, .. }
        | TreeDocOp::InsertHyperlink { paragraph_id, .. }
        | TreeDocOp::InsertBookmark { paragraph_id, .. }
        | TreeDocOp::InsertPageField { paragraph_id, .. }
        | TreeDocOp::InsertComplexField { paragraph_id, .. }
        | TreeDocOp::InsertTcEntry { paragraph_id, .. }
        | TreeDocOp::InsertXeEntry { paragraph_id, .. }
        | TreeDocOp::InsertCitation { paragraph_id, .. }
        | TreeDocOp::InsertEquation { paragraph_id, .. }
        | TreeDocOp::InsertDrawing { paragraph_id, .. }
        | TreeDocOp::InsertShape { paragraph_id, .. }
        | TreeDocOp::InsertSmartArt { paragraph_id, .. }
        | TreeDocOp::InsertBarcode { paragraph_id, .. }
        | TreeDocOp::InsertOleObject { paragraph_id, .. }
        | TreeDocOp::InsertEmbeddedMedia { paragraph_id, .. }
        | TreeDocOp::InsertLegacyFormField { paragraph_id, .. } => Some(*paragraph_id),
        TreeDocOp::JoinParagraphs { first_id, .. } => Some(*first_id),
        TreeDocOp::DeleteBlock { block_id } => Some(*block_id),
        TreeDocOp::SetSectionProperties {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::SetSectionExtendedProperties {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::SetSectionLineNumbering {
            anchor_paragraph_id,
            ..
        } => *anchor_paragraph_id,
        TreeDocOp::SetSectionPageSetup(setup) => setup.anchor_paragraph_id,
        TreeDocOp::ReplaceStoryBlocks { story_root_id, .. } => Some(*story_root_id),
        TreeDocOp::InsertTable {
            anchor_block_id, ..
        }
        | TreeDocOp::InsertToc {
            anchor_block_id, ..
        } => Some(*anchor_block_id),
        TreeDocOp::InsertCaption {
            anchor_paragraph_id,
            ..
        } => Some(*anchor_paragraph_id),
        TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id,
            ..
        }
        | TreeDocOp::InsertIndex {
            insert_after_paragraph_id,
            ..
        }
        | TreeDocOp::InsertBibliography {
            insert_after_paragraph_id,
            ..
        } => *insert_after_paragraph_id,
        TreeDocOp::InsertTableRow { table_id, .. }
        | TreeDocOp::InsertTableColumn { table_id, .. }
        | TreeDocOp::DeleteTableColumn { table_id, .. }
        | TreeDocOp::MergeTableCells { table_id, .. }
        | TreeDocOp::SetTableColumnWidths { table_id, .. }
        | TreeDocOp::SetTableProperties { table_id, .. }
        | TreeDocOp::SetTableLookAndOptions { table_id, .. }
        | TreeDocOp::SetTableBidiVisual { table_id, .. }
        | TreeDocOp::SetTableColumnProperties { table_id, .. }
        | TreeDocOp::SortTableRows { table_id, .. }
        | TreeDocOp::ConvertTableToText { table_id, .. } => Some(*table_id),
        TreeDocOp::ConvertTextToTable { paragraph_ids, .. } => paragraph_ids.first().copied(),
        TreeDocOp::DeleteTableRow { row_id } | TreeDocOp::SetTableRowHeight { row_id, .. } => {
            Some(*row_id)
        }
        TreeDocOp::SetTableRowProperties { row_ids, .. } => row_ids.first().copied(),
        TreeDocOp::SplitTableCell { cell_id, .. } => Some(*cell_id),
        TreeDocOp::SetTableCellBorders { cell_ids, .. }
        | TreeDocOp::SetTableCellFill { cell_ids, .. }
        | TreeDocOp::SetTableCellVerticalAlignment { cell_ids, .. }
        | TreeDocOp::SetTableCellProperties { cell_ids, .. } => cell_ids.first().copied(),
        TreeDocOp::SetHyperlinkTarget { hyperlink_id, .. }
        | TreeDocOp::RemoveHyperlink { hyperlink_id } => Some(*hyperlink_id),
        TreeDocOp::DeleteBookmark { name } => index.bookmark(name),
        TreeDocOp::SetFieldResult { field_start_id, .. } => Some(*field_start_id),
        TreeDocOp::RefreshFieldResults { .. } | TreeDocOp::SetDocVariable { .. } => None,
        TreeDocOp::SetTableCellFormula { cell_id, .. } => Some(*cell_id),
        TreeDocOp::RefreshTableFormulas { table_id } => Some(*table_id),
        TreeDocOp::ReplaceTocResult { toc_id, .. }
        | TreeDocOp::RemoveToc { toc_id }
        | TreeDocOp::RewriteTocPageNumbers { toc_id, .. } => Some(*toc_id),
        TreeDocOp::ReplaceIndexResult { index_id, .. } | TreeDocOp::RemoveIndex { index_id } => {
            Some(*index_id)
        }
        TreeDocOp::ReplaceBibliographyResult {
            bibliography_id, ..
        } => Some(*bibliography_id),
        TreeDocOp::UpdateEquation { equation_id, .. }
        | TreeDocOp::RemoveEquation { equation_id } => {
            Some(owning_paragraph_id(index, *equation_id))
        }
        TreeDocOp::SetLegacyCheckbox { fld_char_id, .. }
        | TreeDocOp::SetLegacyDropdown { fld_char_id, .. }
        | TreeDocOp::SetTextFormFieldDefault { fld_char_id, .. } => Some(*fld_char_id),
        TreeDocOp::InsertContentControl { anchor_id, .. } => Some(*anchor_id),
        TreeDocOp::SetContentControlValue { sdt_id, .. }
        | TreeDocOp::SetContentControlProperties { sdt_id, .. }
        | TreeDocOp::RemoveContentControl { sdt_id, .. } => Some(*sdt_id),
        TreeDocOp::InsertRepeatingSectionItem {
            repeating_section_id,
            ..
        } => Some(*repeating_section_id),
        TreeDocOp::DuplicateRepeatingSectionItem { item_sdt_id, .. }
        | TreeDocOp::RemoveRepeatingSectionItem { item_sdt_id }
        | TreeDocOp::ReorderRepeatingSectionItem { item_sdt_id, .. } => Some(*item_sdt_id),
        TreeDocOp::ReplaceDrawingResource { drawing_id, .. }
        | TreeDocOp::DeleteDrawing { drawing_id }
        | TreeDocOp::ResizeDrawing { drawing_id, .. }
        | TreeDocOp::CropDrawing { drawing_id, .. }
        | TreeDocOp::PositionDrawing { drawing_id, .. }
        | TreeDocOp::SetDrawingWrap { drawing_id, .. }
        | TreeDocOp::SetDrawingMetadata { drawing_id, .. }
        | TreeDocOp::TransformDrawing { drawing_id, .. }
        | TreeDocOp::SetDrawingOpacity { drawing_id, .. }
        | TreeDocOp::SetDrawingBehindDoc { drawing_id, .. }
        | TreeDocOp::SetDrawingEffects { drawing_id, .. }
        | TreeDocOp::UpdateShapeStyle { drawing_id, .. }
        | TreeDocOp::UnlinkTextBox { drawing_id }
        | TreeDocOp::UpdateSmartArt { drawing_id, .. }
        | TreeDocOp::UpdateBarcode { drawing_id, .. }
        | TreeDocOp::UpdateChartSeries { drawing_id, .. }
        | TreeDocOp::SetChartTitle { drawing_id, .. }
        | TreeDocOp::SetChartType { drawing_id, .. }
        | TreeDocOp::SetChartLegend { drawing_id, .. }
        | TreeDocOp::SetChartAxisBounds { drawing_id, .. } => Some(*drawing_id),
        TreeDocOp::DeleteEmbeddedObject { node_id }
        | TreeDocOp::UpdateEmbeddedObject { node_id, .. } => Some(*node_id),
        TreeDocOp::LinkTextBoxes {
            source_drawing_id, ..
        } => Some(*source_drawing_id),
        TreeDocOp::CompressDrawingImages { .. } | TreeDocOp::SetDocumentLanguage { .. } => None,
        TreeDocOp::InsertTrackedText { paragraph_id, .. }
        | TreeDocOp::DeleteTrackedRange { paragraph_id, .. }
        | TreeDocOp::SplitParagraphTracked { paragraph_id, .. }
        | TreeDocOp::SetRunPropertiesTracked { paragraph_id, .. }
        | TreeDocOp::SetParagraphPropertiesTracked { paragraph_id, .. } => Some(*paragraph_id),
        TreeDocOp::MoveTrackedRange {
            source_paragraph_id, ..
        } => Some(*source_paragraph_id),
        TreeDocOp::InsertTableRowTracked { table_id, .. }
        | TreeDocOp::MergeTableCellsTracked { table_id, .. }
        | TreeDocOp::SetTablePropertiesTracked { table_id, .. }
        | TreeDocOp::SetTableColumnWidthsTracked { table_id, .. } => Some(*table_id),
        TreeDocOp::DeleteTableRowTracked { row_id, .. }
        | TreeDocOp::InsertTableCellTracked { row_id, .. } => Some(*row_id),
        TreeDocOp::SetTableRowPropertiesTracked { row_ids, .. } => row_ids.first().copied(),
        TreeDocOp::DeleteTableCellTracked { cell_id, .. } => Some(*cell_id),
        TreeDocOp::SetTableCellPropertiesTracked { cell_ids, .. } => cell_ids.first().copied(),
        TreeDocOp::JoinParagraphsTracked {
            first_paragraph_id, ..
        } => Some(*first_paragraph_id),
        TreeDocOp::CreateComment {
            anchor_paragraph_id,
            ..
        }
        | TreeDocOp::CreateRichComment {
            anchor_paragraph_id,
            ..
        } => Some(*anchor_paragraph_id),
        TreeDocOp::MoveBodyBlockRange { .. }
        | TreeDocOp::SetTrackRevisions { .. }
        | TreeDocOp::AcceptRevisionIds { .. }
        | TreeDocOp::RejectRevisionIds { .. }
        | TreeDocOp::ReplyToComment { .. }
        | TreeDocOp::EditCommentText { .. }
        | TreeDocOp::SetCommentDone { .. }
        | TreeDocOp::DeleteCommentThread { .. }
        | TreeDocOp::ReplyToRichComment { .. }
        | TreeDocOp::EditRichComment { .. }
        | TreeDocOp::SetCommentTask { .. }
        | TreeDocOp::AddCommentReaction { .. }
        | TreeDocOp::RemoveCommentReaction { .. }
        | TreeDocOp::SetSectionPageNumberStart { .. } => None,
    }
}

fn section_disables_forms_protection(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    node_id: NodeId,
) -> bool {
    if part_id != pkg.main_part_id() {
        return false;
    }
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    let Some(sect) = governing_section_for_paragraph(part, index, node_id) else {
        return false;
    };
    crate::revision_view::read_section_form_protection(&sect) == Some(false)
}

/// Returns `true` when enforced `<w:documentProtection w:edit="forms"/>` protects `paragraph_id`.
#[must_use]
pub fn is_paragraph_forms_protected(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    paragraph_id: NodeId,
) -> bool {
    let prot = read_document_protection(pkg);
    if !prot.enforced || prot.edit != DocumentProtectionEdit::Forms {
        return false;
    }
    !section_disables_forms_protection(pkg, part_id, index, paragraph_id)
}

/// Returns `true` when `drawing_id` in `part_id` is editable under document protection, tracking, and SDT locks.
#[must_use]
pub fn is_drawing_editable(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    drawing_id: NodeId,
) -> bool {
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    if read_tracking_settings(pkg).track_revisions {
        return false;
    }
    let prot = read_document_protection(pkg);
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::None => {}
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::TrackedChanges => return false,
            DocumentProtectionEdit::Forms => {
                if !section_disables_forms_protection(pkg, part_id, index, drawing_id) {
                    return false;
                }
            }
        }
    }
    crate::ops::require_editable_drawing(part, index, drawing_id).is_ok()
}

fn compress_batch_unprotected_for_forms(
    pkg: &OoxmlPackage,
    target_part: &PartId,
    index: &PartIndex,
    targets: &[CompressedImageTarget],
) -> bool {
    if targets.is_empty() {
        return false;
    }
    let main_id = pkg.main_part_id();
    let mut main_idx_owned = None;
    for target in targets {
        let eff_part = target.part_id.as_ref().unwrap_or(target_part);
        if eff_part != main_id {
            return false;
        }
        let eff_index = if eff_part == target_part {
            index
        } else {
            let Some(main_part) = pkg.part(main_id) else {
                return false;
            };
            main_idx_owned.get_or_insert_with(|| PartIndex::build(main_part))
        };
        if !section_disables_forms_protection(pkg, eff_part, eff_index, target.drawing_id) {
            return false;
        }
    }
    true
}

/// Enforces `word/settings.xml` `<w:documentProtection>` rules cleanly before op application.
pub(crate) fn check_document_protection(
    pkg: &OoxmlPackage,
    index: &PartIndex,
    target_part: &PartId,
    protection: DocumentProtection,
    op: &TreeDocOp,
) -> Result<(), StoreRejection> {
    if !protection.enforced || protection.edit == DocumentProtectionEdit::None {
        return Ok(());
    }
    match protection.edit {
        DocumentProtectionEdit::None => Ok(()),
        DocumentProtectionEdit::ReadOnly => Err(StoreRejection::DocumentProtected),
        DocumentProtectionEdit::Comments => {
            let is_comments_part = pkg
                .part(target_part)
                .is_some_and(|p| p.root.is_wml("comments"));
            if op.is_comment_op()
                || (is_comments_part
                    && !matches!(
                        op,
                        TreeDocOp::AcceptRevisionIds { .. }
                            | TreeDocOp::RejectRevisionIds { .. }
                            | TreeDocOp::SetTrackRevisions { .. }
                    ))
            {
                Ok(())
            } else {
                Err(StoreRejection::DocumentProtected)
            }
        }
        DocumentProtectionEdit::TrackedChanges => {
            if op.is_tracked_authoring_op()
                || op.is_comment_op()
                || matches!(op, TreeDocOp::SetTrackRevisions { enabled: true })
            {
                Ok(())
            } else if op.is_phase2_review_or_comment_op() {
                Err(StoreRejection::DocumentProtected)
            } else {
                Err(StoreRejection::TrackedChangesUnsupported)
            }
        }
        DocumentProtectionEdit::Forms => {
            if is_forms_exempt_op(op) {
                return Ok(());
            }
            if let TreeDocOp::SetDocumentLanguage { .. } = op {
                if index
                    .paragraphs()
                    .iter()
                    .all(|&pid| section_disables_forms_protection(pkg, target_part, index, pid))
                {
                    return Ok(());
                }
                return Err(StoreRejection::DocumentProtected);
            }
            if let TreeDocOp::CompressDrawingImages { targets } = op {
                if compress_batch_unprotected_for_forms(pkg, target_part, index, targets) {
                    return Ok(());
                }
                return Err(StoreRejection::DocumentProtected);
            }
            if let Some(part) = pkg.part(target_part)
                && let Some(drawing_ids) =
                    crate::ops::linked_txbx_affected_drawing_ids(part, index, op)
            {
                if !drawing_ids.is_empty()
                    && drawing_ids
                        .iter()
                        .all(|&id| section_disables_forms_protection(pkg, target_part, index, id))
                {
                    return Ok(());
                }
                return Err(StoreRejection::DocumentProtected);
            }
            if let Some(pid) = op_target_paragraph_id(index, op)
                && section_disables_forms_protection(pkg, target_part, index, pid)
            {
                return Ok(());
            }
            Err(StoreRejection::DocumentProtected)
        }
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ResourceLimits;

    use super::TreeDocumentStore;
    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::ops::TreeDocOp;
    use crate::package::OoxmlPackage;

    #[test]
    fn governing_section_form_prot_disables_forms_lock_for_paragraphs_in_that_section() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        // Section 1 has NO formProt=0 (protected); Section 2 has trailing <w:formProt w:val="0"/> on body sectPr (unprotected).
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec1ParaA</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Sec1Mark</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec2Para</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut store = TreeDocumentStore::new(pkg);
        let sec1_p = store.index().paragraphs()[0];
        let sec2_p = store.index().paragraphs()[2];

        assert_eq!(
            store.transact([TreeDocOp::InsertText {
                paragraph_id: sec1_p,
                offset: 0,
                text: "X".to_owned(),
            }]),
            Err(StoreRejection::DocumentProtected)
        );
        store
            .transact([TreeDocOp::InsertText {
                paragraph_id: sec2_p,
                offset: 0,
                text: "Open ".to_owned(),
            }])
            .expect("section governed by <w:formProt w:val=\"0\"/> permits edits");
    }

    #[test]
    fn multi_section_forms_protection_governs_textbox_paragraphs_by_anchor_section() {
        use crate::namespaces::{DRAWINGML_NS, WP_NS, WPS_NS};

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        let txbx_drawing = |id: u32, text: &str| {
            format!(
                r#"<w:drawing><wp:anchor><wp:extent cx="914400" cy="914400"/><wp:docPr id="{id}" name="Box{id}"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing>"#
            )
        };
        // Case 1: Sec 1 protected (no formProt=0) holds a textbox; Sec 2 unprotected (<w:formProt w:val="0"/>).
        let doc_sec1_locked = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr></w:p>
                <w:p><w:r><w:t>Sec2</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#,
            txbx_drawing(1, "LockedBoxText")
        );
        let bytes1 = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_sec1_locked.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg1, _) = OoxmlPackage::from_bytes(&bytes1, &ResourceLimits::DEFAULT).unwrap();
        let mut store1 = TreeDocumentStore::new(pkg1);
        let box_p1 = store1.index().paragraphs()[1];
        assert!(super::is_paragraph_forms_protected(
            store1.package(),
            store1.package().main_part_id(),
            store1.index(),
            box_p1
        ));
        assert_eq!(
            store1.transact([TreeDocOp::InsertText {
                paragraph_id: box_p1,
                offset: 0,
                text: "Bypass".to_owned(),
            }]),
            Err(StoreRejection::DocumentProtected)
        );

        // Case 2: Sec 1 unprotected (<w:formProt w:val="0"/>) holds a textbox; Sec 2 protected.
        let doc_sec1_open = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Sec2Locked</w:t></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#,
            txbx_drawing(2, "OpenBoxText")
        );
        let bytes2 = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_sec1_open.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg2, _) = OoxmlPackage::from_bytes(&bytes2, &ResourceLimits::DEFAULT).unwrap();
        let mut store2 = TreeDocumentStore::new(pkg2);
        let box_p2 = store2.index().paragraphs()[1];
        assert!(!super::is_paragraph_forms_protected(
            store2.package(),
            store2.package().main_part_id(),
            store2.index(),
            box_p2
        ));
        store2
            .transact([TreeDocOp::InsertText {
                paragraph_id: box_p2,
                offset: 0,
                text: "Ok ".to_owned(),
            }])
            .expect("open section textbox paragraph must remain editable");
    }

    #[test]
    fn compress_drawing_images_enforces_forms_protection_on_all_targets_and_headers() {
        use rocx_contracts::PartId;

        use super::is_drawing_editable;
        use crate::namespaces::{WML_NS, XmlNamespace};
        use crate::opc::{CONTENT_TYPE_HEADER, REL_TYPE_HEADER, REL_TYPE_IMAGE};
        use crate::ops::CompressedImageTarget;
        use crate::tree::{NodeKind, OoxmlElement, PartIndex};

        fn collect_drawings(root: &OoxmlElement) -> Vec<rocx_contracts::NodeId> {
            let mut out = Vec::new();
            let mut stack = vec![root];
            while let Some(el) = stack.pop() {
                if el.kind == NodeKind::Drawing {
                    out.push(el.id);
                }
                for child in el.children.iter().rev() {
                    if let Some(ch_el) = child.as_element() {
                        stack.push(ch_el);
                    }
                }
            }
            out
        }

        const PNG_1X1: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
        ];
        const JPEG_ALT: &[u8] = &[
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0xFF, 0xD9,
        ];

        let drawing_xml = |id: u32, rid: &str| {
            format!(
                r#"<w:drawing xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="{id}" name="Pic{id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Pic{id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#
            )
        };
        let r_ns = XmlNamespace::Rels.as_str();
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/><Relationship Id="rIdImg2" Type="{REL_TYPE_IMAGE}" Target="media/img2.png"/></Relationships>"#
        );
        let hdr_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdHImg" Type="{REL_TYPE_IMAGE}" Target="media/hdr.png"/></Relationships>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr></w:p>
                <w:p><w:r>{}</w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/><w:headerReference w:type="default" r:id="rIdHdr"/></w:sectPr>
            </w:body></w:document>"#,
            drawing_xml(1, "rIdImg1"),
            drawing_xml(2, "rIdImg2"),
        );
        let hdr_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:p><w:r>{}</w:r></w:p></w:hdr>"#,
            drawing_xml(3, "rIdHImg"),
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            (
                "word/_rels/header1.xml.rels".to_owned(),
                hdr_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/media/img1.png".to_owned(), PNG_1X1),
            ("word/media/img2.png".to_owned(), PNG_1X1),
            ("word/media/hdr.png".to_owned(), PNG_1X1),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut store = TreeDocumentStore::new(pkg);

        let main_id = store.package().main_part_id().clone();
        let body_drawings = collect_drawings(&store.package().main_part().root);
        let d_prot = body_drawings[0];
        let d_open = body_drawings[1];

        let hdr_id = PartId::new("word/header1.xml").unwrap();
        let hdr_part = store.package().part(&hdr_id).unwrap();
        let hdr_idx = PartIndex::build(hdr_part);
        let d_hdr = collect_drawings(&hdr_part.root)[0];

        assert!(!is_drawing_editable(
            store.package(),
            &main_id,
            store.index(),
            d_prot
        ));
        assert!(is_drawing_editable(
            store.package(),
            &main_id,
            store.index(),
            d_open
        ));
        assert!(!is_drawing_editable(
            store.package(),
            &hdr_id,
            &hdr_idx,
            d_hdr
        ));

        // Mixed batch [open, protected] or [open, header] MUST reject cleanly.
        assert_eq!(
            store.transact([TreeDocOp::CompressDrawingImages {
                targets: vec![
                    CompressedImageTarget {
                        part_id: None,
                        drawing_id: d_open,
                        content_type: "image/jpeg".to_owned(),
                        bytes: JPEG_ALT.to_vec(),
                        reset_crop: false,
                    },
                    CompressedImageTarget {
                        part_id: None,
                        drawing_id: d_prot,
                        content_type: "image/jpeg".to_owned(),
                        bytes: JPEG_ALT.to_vec(),
                        reset_crop: false,
                    },
                ],
            }]),
            Err(StoreRejection::DocumentProtected)
        );
        assert_eq!(
            store.transact([TreeDocOp::CompressDrawingImages {
                targets: vec![
                    CompressedImageTarget {
                        part_id: None,
                        drawing_id: d_open,
                        content_type: "image/jpeg".to_owned(),
                        bytes: JPEG_ALT.to_vec(),
                        reset_crop: false,
                    },
                    CompressedImageTarget {
                        part_id: Some(hdr_id),
                        drawing_id: d_hdr,
                        content_type: "image/jpeg".to_owned(),
                        bytes: JPEG_ALT.to_vec(),
                        reset_crop: false,
                    },
                ],
            }]),
            Err(StoreRejection::DocumentProtected)
        );
        assert_eq!(
            store.transact([TreeDocOp::CompressDrawingImages {
                targets: Vec::new()
            }]),
            Err(StoreRejection::DocumentProtected)
        );

        // Open-section-only target succeeds cleanly.
        store
            .transact([TreeDocOp::CompressDrawingImages {
                targets: vec![CompressedImageTarget {
                    part_id: None,
                    drawing_id: d_open,
                    content_type: "image/jpeg".to_owned(),
                    bytes: JPEG_ALT.to_vec(),
                    reset_crop: false,
                }],
            }])
            .expect("open-section-only drawing batch succeeds under forms lock");
    }

    #[test]
    fn forms_protected_linked_textbox_chain_enforces_section_protection_across_siblings() {
        use rocx_contracts::{NodeId, ShapePresetKind, ShapeStrokeDash};

        use crate::namespaces::{DRAWINGML_NS as A_NS, WP_NS, WPS_NS};
        use crate::ops::{
            ShapeInsertSpec, ShapeUpdateSpec, ShapeVerticalAnchor, read_shape_summary,
        };
        use crate::tree::{NodeKind, OoxmlElement, OoxmlNode};

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        // Sec 1 (protected): holds head(id=9) and open-candidate drawing? Sec 2 (formProt=0): holds open boxes.
        let inline_tx = |id: u32, inner: &str| {
            format!(
                r#"<w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="457200"/><wp:docPr id="{id}" name="B{id}"/><a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>{inner}<wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
            )
        };
        // Chain 9 spans Sec1 (protected head H9) -> Sec2 (unprotected follower F9).
        // Chain 8 spans Sec2 (unprotected head H8) -> Sec1 (protected follower F8).
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}"><w:body>
                <w:p>{}</w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr>{}</w:p>
                <w:p>{}</w:p>
                <w:p>{}</w:p>
                <w:p/>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#,
            inline_tx(
                1,
                r#"<wps:txbx id="9"><w:txbxContent><w:p><w:r><w:t>ProtHead9</w:t></w:r></w:p></w:txbxContent></wps:txbx>"#
            ),
            inline_tx(2, r#"<wps:linkedTxbx id="8" seq="1"/>"#),
            inline_tx(3, r#"<wps:linkedTxbx id="9" seq="1"/>"#),
            inline_tx(
                4,
                r#"<wps:txbx id="8"><w:txbxContent><w:p><w:r><w:t>OpenHead8</w:t></w:r></w:p></w:txbxContent></wps:txbx>"#
            ),
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let main_part = pkg.main_part_id().clone();
        let mut store = TreeDocumentStore::new(pkg);
        let mut drawings = Vec::<NodeId>::new();
        fn gather(e: &OoxmlElement, out: &mut Vec<NodeId>) {
            if e.kind == NodeKind::Drawing {
                out.push(e.id);
            }
            for ch in &e.children {
                if let OoxmlNode::Element(ce) = ch {
                    gather(ce, out);
                }
            }
        }
        gather(&store.package().main_part().root, &mut drawings);
        assert_eq!(drawings.len(), 4);
        let (prot_head_9, _prot_f_8, open_f_9, open_head_8) =
            (drawings[0], drawings[1], drawings[2], drawings[3]);

        // Unprotected follower F9 updating body_text routes to protected H9 -> DocumentProtected!
        assert_eq!(
            store.transact([TreeDocOp::UpdateShapeStyle {
                drawing_id: open_f_9,
                update: ShapeUpdateSpec {
                    body_text: Some("Bypass Attempt".to_owned()),
                    ..ShapeUpdateSpec::default()
                },
            }]),
            Err(StoreRejection::DocumentProtected)
        );
        // Unlinking open follower F9 would strip id from protected head H9 -> DocumentProtected!
        assert_eq!(
            store.transact([TreeDocOp::UnlinkTextBox {
                drawing_id: open_f_9,
            }]),
            Err(StoreRejection::DocumentProtected)
        );
        // Unlinking open head H8 would mutate protected follower F8 -> DocumentProtected!
        assert_eq!(
            store.transact([TreeDocOp::UnlinkTextBox {
                drawing_id: open_head_8,
            }]),
            Err(StoreRejection::DocumentProtected)
        );

        // Create an open box in Sec2 and verify linking it FROM open follower F9 (whose head H9 is protected) rejects!
        let sec2_p = store.index().paragraphs().last().copied().unwrap();
        let open_extra = store
            .transact([TreeDocOp::InsertShape {
                paragraph_id: sec2_p,
                offset: 0,
                spec: ShapeInsertSpec {
                    preset: ShapePresetKind::Rect,
                    width_emu: 914_400,
                    height_emu: 457_200,
                    name: "Extra".to_owned(),
                    alt_text: None,
                    fill_hex: None,
                    stroke_hex: None,
                    stroke_width_emu: 0,
                    stroke_dash: ShapeStrokeDash::Solid,
                    is_textbox: true,
                    body_text: None,
                    vertical_anchor: ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }])
            .unwrap()
            .created_nodes
            .into_iter()
            .find(|&id| {
                crate::ops::find_element_in_part(store.package().main_part(), id)
                    .is_some_and(|e| e.kind == NodeKind::Drawing)
            })
            .unwrap();
        assert_eq!(
            store.transact([TreeDocOp::LinkTextBoxes {
                source_drawing_id: open_f_9,
                target_drawing_id: open_extra,
            }]),
            Err(StoreRejection::DocumentProtected)
        );
        assert_eq!(
            read_shape_summary(store.package(), &main_part, prot_head_9)
                .unwrap()
                .body_text,
            "ProtHead9"
        );
    }

    #[test]
    fn barcode_ops_enforce_forms_protection_per_section() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec1Locked</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Break</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec2Open</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut store = TreeDocumentStore::new(pkg);
        let sec1_p = store.index().paragraphs()[0];
        let sec2_p = store.index().paragraphs()[2];

        let spec = crate::barcode::BarcodeSpec::default();
        assert_eq!(
            store.transact([TreeDocOp::InsertBarcode {
                paragraph_id: sec1_p,
                offset: 0,
                spec: spec.clone(),
                anchor: None,
            }]),
            Err(StoreRejection::DocumentProtected)
        );

        let chg = store
            .transact([TreeDocOp::InsertBarcode {
                paragraph_id: sec2_p,
                offset: 0,
                spec: spec.clone(),
                anchor: None,
            }])
            .expect("InsertBarcode allowed in unprotected section");
        let did = chg.created_nodes[0];
        assert!(crate::is_drawing_editable(
            store.package(),
            store.target_part_id(),
            store.index(),
            did
        ));

        let upd = crate::barcode::BarcodeSpec {
            payload: "OPEN-EDIT".to_owned(),
            ..spec
        };
        store
            .transact([TreeDocOp::UpdateBarcode {
                drawing_id: did,
                spec: upd,
            }])
            .expect("UpdateBarcode allowed in unprotected section");
    }
}
