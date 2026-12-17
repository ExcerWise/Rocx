use super::{
    Arc, AssertUnwindSafe, BTreeMap, CompositionCheckpoint, DEFAULT_HISTORY_LIMIT, HistoryEntry,
    HistoryState, ImpactClass, ModelChange, OoxmlPackage, OoxmlSignatureProvider, PartId,
    PartIndex, RevisionId, SignatureProviderSlot, StoreRejection, StoryHistoryMode,
    TransactionContext, TransactionOptions, TransactionOrigin, TreeDocOp, TreeDocumentStore,
    catch_unwind, validate_staged_package,
};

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

    pub(super) fn transact_internal<F>(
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
                        && !super::super::TreePackageStore::is_layout_neutral_part_in_tx(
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

    pub(crate) fn map_history_packages<F>(&mut self, f: F) -> Result<(), crate::errors::StoreError>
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
