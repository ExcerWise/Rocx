use super::{
    Arc, AssertUnwindSafe, ImpactClass, ModelChange, OoxmlPackage, PackageKind, PackageTxSummary,
    PackageUndoEntry, RevisionId, SelectionMark, StoreError, StoreRejection, StoryScope, StyleOp,
    TransactionOptions, TransactionOrigin, TreeDocumentStore, TreePackageStore,
    apply_ooxml_save_sync, catch_unwind, check_document_edit_guards, validate_staged_package,
};

impl TreePackageStore {
    /// Synchronizes the active package and all retained undo/redo snapshots to the saved OOXML
    /// flavor (`target_kind`, optional VBA stripping, optional `<w:attachedTemplate>` stripping)
    /// without discarding undo/redo history or story indices.
    pub fn sync_ooxml_flavor_for_save(
        &mut self,
        target_kind: PackageKind,
        strip_vba: bool,
        strip_attached_tpl: bool,
    ) -> Result<(), StoreError> {
        self.sync_ooxml_flavor_and_signatures_for_save(
            target_kind,
            strip_vba,
            strip_attached_tpl,
            false,
        )
    }

    /// Synchronizes the active package and all retained undo/redo snapshots to the saved OOXML
    /// flavor (`target_kind`, optional VBA stripping, optional `<w:attachedTemplate>` stripping,
    /// and optional OPC digital signature stripping) without discarding undo/redo history.
    pub fn sync_ooxml_flavor_and_signatures_for_save(
        &mut self,
        target_kind: PackageKind,
        strip_vba: bool,
        strip_attached_tpl: bool,
        strip_signatures: bool,
    ) -> Result<(), StoreError> {
        let mut next_pkg = self.package.clone();
        apply_ooxml_save_sync(
            &mut next_pkg,
            target_kind,
            strip_vba,
            strip_attached_tpl,
            strip_signatures,
        )?;
        self.package = next_pkg;
        self.body.map_history_packages(|pkg| {
            apply_ooxml_save_sync(
                pkg,
                target_kind,
                strip_vba,
                strip_attached_tpl,
                strip_signatures,
            )
        })?;
        for store in self.header_footer_stores.values_mut() {
            store.map_history_packages(|pkg| {
                apply_ooxml_save_sync(
                    pkg,
                    target_kind,
                    strip_vba,
                    strip_attached_tpl,
                    strip_signatures,
                )
            })?;
        }
        for store in self.notes_stores.values_mut() {
            store.map_history_packages(|pkg| {
                apply_ooxml_save_sync(
                    pkg,
                    target_kind,
                    strip_vba,
                    strip_attached_tpl,
                    strip_signatures,
                )
            })?;
        }
        if let Some(store) = self.comments_store.as_mut() {
            store.map_history_packages(|pkg| {
                apply_ooxml_save_sync(
                    pkg,
                    target_kind,
                    strip_vba,
                    strip_attached_tpl,
                    strip_signatures,
                )
            })?;
        }
        for entry in &mut self.undo_order {
            if let PackageUndoEntry::Package { snapshot, .. } = entry {
                apply_ooxml_save_sync(
                    snapshot,
                    target_kind,
                    strip_vba,
                    strip_attached_tpl,
                    strip_signatures,
                )?;
            }
        }
        for entry in &mut self.redo_order {
            if let PackageUndoEntry::Package { snapshot, .. } = entry {
                apply_ooxml_save_sync(
                    snapshot,
                    target_kind,
                    strip_vba,
                    strip_attached_tpl,
                    strip_signatures,
                )?;
            }
        }
        self.sync_all_stores_with_package();
        Ok(())
    }

    /// Applies one [`StyleOp`] atomically against `word/styles.xml` (and re-keyed references),
    /// recording a unified package undo entry and emitting [`ImpactClass::Global`].
    pub fn apply_style_op(&mut self, op: StyleOp) -> Result<ModelChange, StoreRejection> {
        self.apply_style_op_with_options(op, TransactionOptions::interactive())
    }

    /// Applies one [`StyleOp`] atomically with explicit [`TransactionOptions`].
    pub fn apply_style_op_with_options(
        &mut self,
        op: StyleOp,
        opts: TransactionOptions,
    ) -> Result<ModelChange, StoreRejection> {
        check_document_edit_guards(&self.package)?;
        self.apply_package_tx(opts, "style", |staged_pkg| {
            let summary = crate::styles::ops::apply_style_op(staged_pkg, op)?;
            Ok(PackageTxSummary {
                story: StoryScope::Body,
                dirty_nodes: summary.dirty_nodes,
                created_nodes: summary.created_nodes,
                deleted_nodes: summary.deleted_nodes,
                touched_parts: summary.touched_parts,
            })
        })
    }

    pub(super) fn apply_package_tx<F>(
        &mut self,
        opts: TransactionOptions,
        label: &str,
        run: F,
    ) -> Result<ModelChange, StoreRejection>
    where
        F: FnOnce(&mut OoxmlPackage) -> Result<PackageTxSummary, StoreRejection>,
    {
        self.apply_package_tx_with(opts, label, |staged_pkg| Ok((run(staged_pkg)?, ())))
            .map(|(change, ())| change)
    }

    pub(super) fn apply_package_tx_with<T, F>(
        &mut self,
        opts: TransactionOptions,
        label: &str,
        run: F,
    ) -> Result<(ModelChange, T), StoreRejection>
    where
        F: FnOnce(&mut OoxmlPackage) -> Result<(PackageTxSummary, T), StoreRejection>,
    {
        self.end_active_compositions_except(None);
        let before_pkg = self.package.clone();
        let mut staged_pkg = before_pkg.clone();
        let result = catch_unwind(AssertUnwindSafe(|| {
            let (summary, value) = run(&mut staged_pkg)?;
            validate_staged_package(&before_pkg, &staged_pkg, &summary.touched_parts)?;
            Ok::<_, StoreRejection>((summary, value))
        }));

        let (summary, value) = match result {
            Err(_) => {
                return Err(StoreRejection::InvalidOperation(format!(
                    "{label} transaction panicked and rolled back atomically"
                )));
            }
            Ok(Err(rejection)) => return Err(rejection),
            Ok(Ok(pair)) => pair,
        };

        if summary.touched_parts.is_empty() && staged_pkg == before_pkg {
            if let Some(PackageUndoEntry::Story { group, .. }) = self.undo_order.back_mut() {
                *group = None;
            }
            self.close_story_groups_except(None);
            return Ok((
                ModelChange {
                    from_revision: self.revision,
                    to_revision: self.revision,
                    origin: opts.origin,
                    impact: ImpactClass::Global,
                    dirty_nodes: Vec::new(),
                    created_nodes: Vec::new(),
                    deleted_nodes: Vec::new(),
                    touched_parts: Vec::new(),
                    story: Some(summary.story),
                    selection: opts.selection_after,
                },
                value,
            ));
        }

        self.package = staged_pkg;
        let from_rev = self.revision;
        let to_rev = RevisionId(self.revision.0.saturating_add(1));
        self.revision = to_rev;
        self.body.sync_revision_at_least(to_rev);

        if opts.records_history && !self.suppress_history {
            self.redo_order.clear();
            if let Some(PackageUndoEntry::Story { group, .. }) = self.undo_order.back_mut() {
                *group = None;
            }
            self.push_undo_entry(PackageUndoEntry::Package {
                snapshot: before_pkg,
                story: summary.story.clone(),
                selection_before: opts.selection_before,
                selection_after: opts.selection_after,
            });
        }
        self.sync_all_stores_with_package();
        self.close_story_groups_except(None);

        Ok((
            ModelChange {
                from_revision: from_rev,
                to_revision: to_rev,
                origin: opts.origin,
                impact: ImpactClass::Global,
                dirty_nodes: summary.dirty_nodes,
                created_nodes: summary.created_nodes,
                deleted_nodes: summary.deleted_nodes,
                touched_parts: summary.touched_parts,
                story: Some(summary.story),
                selection: opts.selection_after,
            },
            value,
        ))
    }

    /// Executes `f` as a single atomic package undo/redo entry, rolling back `*self` on error or panic.
    ///
    /// Flushes any active compositions and open coalescing groups before checkpointing. Inner
    /// sub-transactions should pass `TransactionOptions::with_history(false)` (and nested history
    /// pushes are suppressed for the duration of `f`). If the package revision advances on `Ok`,
    /// one unified package undo entry is pushed onto `undo_order` and `redo_order` is cleared.
    pub fn with_atomic_package_undo<T, E, F>(
        &mut self,
        story: StoryScope,
        selection_before: Option<SelectionMark>,
        f: F,
    ) -> Result<T, E>
    where
        E: From<StoreRejection>,
        F: FnOnce(&mut Self) -> Result<(T, Option<SelectionMark>), E>,
    {
        let prev_suppress = self.suppress_history;
        if !prev_suppress {
            self.end_active_compositions_except(None);
            self.close_package_undo_group();
            self.close_story_groups_except(None);
        }
        let before_self = self.clone();
        let before_pkg = self.snapshot();
        let from_rev = self.revision;

        self.suppress_history = true;
        let result = catch_unwind(AssertUnwindSafe(|| f(self)));
        match result {
            Err(_) => {
                *self = before_self;
                Err(E::from(StoreRejection::InvalidOperation(
                    "atomic package transaction panicked and rolled back atomically".to_owned(),
                )))
            }
            Ok(Err(err)) => {
                *self = before_self;
                Err(err)
            }
            Ok(Ok((value, selection_after))) => {
                self.suppress_history = prev_suppress;
                if !prev_suppress && self.revision != from_rev {
                    self.end_active_compositions_except(None);
                    self.close_package_undo_group();
                    self.close_story_groups_except(None);
                    self.redo_order.clear();
                    self.push_undo_entry(PackageUndoEntry::Package {
                        snapshot: before_pkg,
                        story,
                        selection_before,
                        selection_after,
                    });
                }
                Ok(value)
            }
        }
    }

    /// Undoes the most recent story or package-level mutation across the package.
    pub fn undo(&mut self) -> Option<ModelChange> {
        self.end_active_compositions_except(None);
        let entry = self.undo_order.pop_back()?;
        let from_rev = self.revision;
        let to_rev = RevisionId(self.revision.0.saturating_add(1));

        match entry {
            PackageUndoEntry::Story { scope, .. } => {
                let store = self.get_story_mut(&scope).ok()?;
                let mut change = store.undo()?;
                self.package = store.snapshot();
                self.sync_all_stores_with_package();
                self.revision = to_rev;
                change.from_revision = from_rev;
                change.to_revision = to_rev;
                change.origin = TransactionOrigin::Undo;
                change.impact = ImpactClass::Global;
                change.story = Some(scope.clone());
                self.redo_order
                    .push(PackageUndoEntry::Story { scope, group: None });
                Some(change)
            }
            PackageUndoEntry::Package {
                snapshot,
                story,
                selection_before,
                selection_after,
            } => {
                let redo_snapshot = self.package.clone();
                self.package = snapshot;
                self.sync_all_stores_with_package();
                self.revision = to_rev;
                self.redo_order.push(PackageUndoEntry::Package {
                    snapshot: redo_snapshot,
                    story: story.clone(),
                    selection_before,
                    selection_after,
                });
                Some(ModelChange {
                    from_revision: from_rev,
                    to_revision: to_rev,
                    origin: TransactionOrigin::Undo,
                    impact: ImpactClass::Global,
                    dirty_nodes: Vec::new(),
                    created_nodes: Vec::new(),
                    deleted_nodes: Vec::new(),
                    touched_parts: self.package.parts().keys().cloned().collect(),
                    story: Some(story),
                    selection: selection_before,
                })
            }
        }
    }

    /// Redoes the most recently undone story or package-level mutation across the package.
    pub fn redo(&mut self) -> Option<ModelChange> {
        self.end_active_compositions_except(None);
        let entry = self.redo_order.pop()?;
        let from_rev = self.revision;
        let to_rev = RevisionId(self.revision.0.saturating_add(1));

        match entry {
            PackageUndoEntry::Story { scope, .. } => {
                let store = self.get_story_mut(&scope).ok()?;
                let mut change = store.redo()?;
                self.package = store.snapshot();
                self.sync_all_stores_with_package();
                self.revision = to_rev;
                change.from_revision = from_rev;
                change.to_revision = to_rev;
                change.origin = TransactionOrigin::Redo;
                change.impact = ImpactClass::Global;
                change.story = Some(scope.clone());
                self.push_undo_entry(PackageUndoEntry::Story { scope, group: None });
                Some(change)
            }
            PackageUndoEntry::Package {
                snapshot,
                story,
                selection_before,
                selection_after,
            } => {
                let undo_snapshot = self.package.clone();
                self.package = snapshot;
                self.sync_all_stores_with_package();
                self.revision = to_rev;
                self.push_undo_entry(PackageUndoEntry::Package {
                    snapshot: undo_snapshot,
                    story: story.clone(),
                    selection_before,
                    selection_after,
                });
                Some(ModelChange {
                    from_revision: from_rev,
                    to_revision: to_rev,
                    origin: TransactionOrigin::Redo,
                    impact: ImpactClass::Global,
                    dirty_nodes: Vec::new(),
                    created_nodes: Vec::new(),
                    deleted_nodes: Vec::new(),
                    touched_parts: self.package.parts().keys().cloned().collect(),
                    story: Some(story),
                    selection: selection_after,
                })
            }
        }
    }

    /// Returns `true` when any coordinated undo entry is available.
    #[must_use]
    pub fn can_undo(&self) -> bool {
        !self.undo_order.is_empty()
    }

    /// Returns `true` when any coordinated redo entry is available.
    #[must_use]
    pub fn can_redo(&self) -> bool {
        !self.redo_order.is_empty()
    }

    /// Returns the synchronized [`OoxmlPackage`].
    #[must_use]
    pub const fn package(&self) -> &OoxmlPackage {
        &self.package
    }

    /// Returns an O(1) `Arc`-cloned [`OoxmlPackage`] snapshot reflecting all open stories.
    #[must_use]
    pub fn snapshot(&self) -> OoxmlPackage {
        let mut out = self.package.clone();
        let main_part_id = out.main_part_id().clone();
        if let Some(body_part) = self.body.package().part(&main_part_id)
            && !Arc::ptr_eq(&body_part.root, &out.main_part().root)
        {
            Arc::make_mut(&mut out.parts).insert(main_part_id, body_part.clone());
        }
        for store in self.header_footer_stores.values() {
            let pid = store.target_part_id();
            if let Some(p) = store.package().part(pid) {
                Arc::make_mut(&mut out.parts).insert(pid.clone(), p.clone());
            }
        }
        for store in self.notes_stores.values() {
            let pid = store.target_part_id();
            if let Some(p) = store.package().part(pid) {
                Arc::make_mut(&mut out.parts).insert(pid.clone(), p.clone());
            }
        }
        if let Some(store) = self.comments_store.as_ref() {
            let pid = store.target_part_id();
            if let Some(p) = store.package().part(pid) {
                Arc::make_mut(&mut out.parts).insert(pid.clone(), p.clone());
            }
        }
        out
    }

    /// Returns the monotonic package revision identifier.
    #[must_use]
    pub const fn revision(&self) -> RevisionId {
        self.revision
    }

    /// Returns an immutable reference to a currently open story store, if present.
    #[must_use]
    pub fn open_story(&self, scope: &StoryScope) -> Option<&TreeDocumentStore> {
        let store = self.get_story_ref(scope)?;
        if matches!(scope, StoryScope::Body) {
            return Some(store);
        }
        let active_part = self.resolve_story_part_id(scope).ok()?;
        (store.target_part_id() == &active_part).then_some(store)
    }
}
