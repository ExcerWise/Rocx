use super::{
    Arc, BTreeMap, DEFAULT_HISTORY_LIMIT, DEFAULT_MAX_EDITABLE_STORY_PARTS, ImpactClass,
    LifecycleOp, ModelChange, NoteKind, OoxmlPackage, OoxmlSignatureProvider, PackageTxSummary,
    PackageUndoEntry, PartId, PrivacyScrubOptions, PrivacyScrubReport, REL_TYPE_COMMENTS,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, RevisionId,
    SignatureProviderSlot, StoreError, StoreRejection, StoryScope, TargetMode, TransactionOptions,
    TreeDocOp, TreeDocumentStore, TreePackageStore, VecDeque, check_document_edit_guards,
    check_lifecycle_guards,
};

impl TreePackageStore {
    /// Creates a new [`TreePackageStore`] around `pkg`.
    #[must_use]
    pub fn new(pkg: OoxmlPackage) -> Self {
        let body = TreeDocumentStore::new(pkg.clone());
        Self {
            package: pkg,
            body,
            header_footer_stores: BTreeMap::new(),
            notes_stores: BTreeMap::new(),
            comments_store: None,
            undo_order: VecDeque::new(),
            redo_order: Vec::new(),
            revision: RevisionId(0),
            suppress_history: false,
            signature_provider: SignatureProviderSlot::default(),
        }
    }

    /// Attaches or clears the [`OoxmlSignatureProvider`] propagated to the body and all
    /// header/footer/note story stores.
    pub fn set_signature_provider(&mut self, provider: Option<Arc<dyn OoxmlSignatureProvider>>) {
        self.signature_provider = SignatureProviderSlot(provider.clone());
        self.body.set_signature_provider(provider.clone());
        for store in self.header_footer_stores.values_mut() {
            store.set_signature_provider(provider.clone());
        }
        for store in self.notes_stores.values_mut() {
            store.set_signature_provider(provider.clone());
        }
        if let Some(store) = self.comments_store.as_mut() {
            store.set_signature_provider(provider);
        }
    }

    /// Returns the attached [`OoxmlSignatureProvider`] `Arc`, if any.
    #[must_use]
    pub fn signature_provider_arc(&self) -> Option<&Arc<dyn OoxmlSignatureProvider>> {
        self.signature_provider.0.as_ref()
    }

    /// Returns the primary body [`TreeDocumentStore`].
    #[must_use]
    pub const fn body(&self) -> &TreeDocumentStore {
        &self.body
    }

    /// Returns total number of currently opened story stores (including body).
    #[must_use]
    pub fn open_story_count(&self) -> usize {
        let active_hf = self
            .header_footer_stores
            .iter()
            .filter(|(rel_id, s)| self.is_header_footer_store_active(rel_id, s))
            .count();
        let active_notes = self
            .notes_stores
            .values()
            .filter(|s| self.package.part(s.target_part_id()).is_some())
            .count();
        let active_comments = usize::from(
            self.comments_store
                .as_ref()
                .is_some_and(|s| self.package.part(s.target_part_id()).is_some()),
        );
        1 + active_hf + active_notes + active_comments
    }

    pub(super) fn is_header_footer_store_active(
        &self,
        rel_id: &str,
        store: &TreeDocumentStore,
    ) -> bool {
        let pid = store.target_part_id();
        self.package.part(pid).is_some()
            && self
                .package
                .relationships()
                .find_by_id(Some(self.package.main_part_id()), rel_id)
                .and_then(|rel| rel.resolved_target.as_ref())
                == Some(pid)
    }

    pub(super) fn story_has_history(&self, scope: &StoryScope) -> bool {
        self.undo_order
            .iter()
            .chain(self.redo_order.iter())
            .any(|entry| matches!(entry, PackageUndoEntry::Story { scope: s, .. } if s == scope))
    }

    pub(super) fn resolve_story_part_id(
        &self,
        scope: &StoryScope,
    ) -> Result<PartId, StoreRejection> {
        let main_id = self.package.main_part_id();
        match scope {
            StoryScope::Body => Ok(main_id.clone()),
            StoryScope::HeaderFooter { rel_id } => {
                let rel = self
                    .package
                    .relationships()
                    .find_by_id(Some(main_id), rel_id)
                    .ok_or(StoreRejection::NodeNotFound)?;
                if rel.target_mode != TargetMode::Internal
                    || (rel.rel_type != REL_TYPE_HEADER && rel.rel_type != REL_TYPE_FOOTER)
                {
                    return Err(StoreRejection::InvalidArgs(format!(
                        "relationship `{rel_id}` is not a header or footer target"
                    )));
                }
                let target = rel
                    .resolved_target
                    .as_ref()
                    .ok_or(StoreRejection::NodeNotFound)?;
                if self.package.part(target).is_none() {
                    return Err(StoreRejection::NodeNotFound);
                }
                Ok(target.clone())
            }
            StoryScope::NotesPart { note_kind } => {
                let expected_rel = match note_kind {
                    NoteKind::Footnote => REL_TYPE_FOOTNOTES,
                    NoteKind::Endnote => REL_TYPE_ENDNOTES,
                };
                if let Some(rel) = self
                    .package
                    .relationships()
                    .find_by_type(Some(main_id), expected_rel)
                    && rel.target_mode == TargetMode::Internal
                    && let Some(target) = &rel.resolved_target
                    && self.package.part(target).is_some()
                {
                    return Ok(target.clone());
                }
                let fallback_name = match note_kind {
                    NoteKind::Footnote => "word/footnotes.xml",
                    NoteKind::Endnote => "word/endnotes.xml",
                };
                let fallback_id = PartId::new(fallback_name)
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
                if self.package.part(&fallback_id).is_some() {
                    Ok(fallback_id)
                } else {
                    Err(StoreRejection::NodeNotFound)
                }
            }
            StoryScope::Comments => {
                if let Some(rel) = self
                    .package
                    .relationships()
                    .find_by_type(Some(main_id), REL_TYPE_COMMENTS)
                    && rel.target_mode == TargetMode::Internal
                    && let Some(target) = &rel.resolved_target
                    && self.package.part(target).is_some()
                {
                    return Ok(target.clone());
                }
                let fallback_id = PartId::new("word/comments.xml")
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
                if self.package.part(&fallback_id).is_some() {
                    Ok(fallback_id)
                } else {
                    Err(StoreRejection::NodeNotFound)
                }
            }
        }
    }

    pub(super) fn ensure_story_open(&mut self, scope: &StoryScope) -> Result<(), StoreRejection> {
        match scope {
            StoryScope::Body => Ok(()),
            StoryScope::HeaderFooter { rel_id } => {
                let part_id = self.resolve_story_part_id(scope)?;
                if let Some(existing) = self.header_footer_stores.get_mut(rel_id) {
                    existing.switch_target_part_preserving_history(self.package.clone(), part_id);
                    return Ok(());
                }
                if self.open_story_count() >= DEFAULT_MAX_EDITABLE_STORY_PARTS {
                    return Err(StoreRejection::InvalidOperation(format!(
                        "maximum open editable story parts ({DEFAULT_MAX_EDITABLE_STORY_PARTS}) exceeded"
                    )));
                }
                let mut store = TreeDocumentStore::for_part(self.package.clone(), part_id)?;
                store.set_signature_provider(self.signature_provider.0.clone());
                self.header_footer_stores.insert(rel_id.clone(), store);
                Ok(())
            }
            StoryScope::NotesPart { note_kind } => {
                let part_id = self.resolve_story_part_id(scope)?;
                if let Some(existing) = self.notes_stores.get_mut(note_kind) {
                    existing.switch_target_part_preserving_history(self.package.clone(), part_id);
                    return Ok(());
                }
                if self.open_story_count() >= DEFAULT_MAX_EDITABLE_STORY_PARTS {
                    return Err(StoreRejection::InvalidOperation(format!(
                        "maximum open editable story parts ({DEFAULT_MAX_EDITABLE_STORY_PARTS}) exceeded"
                    )));
                }
                let mut store = TreeDocumentStore::for_part(self.package.clone(), part_id)?;
                store.set_signature_provider(self.signature_provider.0.clone());
                self.notes_stores.insert(*note_kind, store);
                Ok(())
            }
            StoryScope::Comments => {
                let part_id = self.resolve_story_part_id(scope)?;
                if let Some(existing) = self.comments_store.as_mut() {
                    existing.switch_target_part_preserving_history(self.package.clone(), part_id);
                    return Ok(());
                }
                if self.open_story_count() >= DEFAULT_MAX_EDITABLE_STORY_PARTS {
                    return Err(StoreRejection::InvalidOperation(format!(
                        "maximum open editable story parts ({DEFAULT_MAX_EDITABLE_STORY_PARTS}) exceeded"
                    )));
                }
                let mut store = TreeDocumentStore::for_part(self.package.clone(), part_id)?;
                store.set_signature_provider(self.signature_provider.0.clone());
                self.comments_store = Some(store);
                Ok(())
            }
        }
    }

    pub(super) fn get_story_mut(
        &mut self,
        scope: &StoryScope,
    ) -> Result<&mut TreeDocumentStore, StoreRejection> {
        match scope {
            StoryScope::Body => Ok(&mut self.body),
            StoryScope::HeaderFooter { rel_id } => self
                .header_footer_stores
                .get_mut(rel_id)
                .ok_or(StoreRejection::NodeNotFound),
            StoryScope::NotesPart { note_kind } => self
                .notes_stores
                .get_mut(note_kind)
                .ok_or(StoreRejection::NodeNotFound),
            StoryScope::Comments => self
                .comments_store
                .as_mut()
                .ok_or(StoreRejection::NodeNotFound),
        }
    }

    pub(super) fn get_story_ref(&self, scope: &StoryScope) -> Option<&TreeDocumentStore> {
        match scope {
            StoryScope::Body => Some(&self.body),
            StoryScope::HeaderFooter { rel_id } => self.header_footer_stores.get(rel_id),
            StoryScope::NotesPart { note_kind } => self.notes_stores.get(note_kind),
            StoryScope::Comments => self.comments_store.as_ref(),
        }
    }

    /// Opens (if needed) and returns an immutable reference to the [`TreeDocumentStore`] for `scope`.
    ///
    /// Mutations must go through [`TreePackageStore::transact_story`] so cross-part edits and
    /// package-wide undo/redo history stay synchronized.
    pub fn story_store(&mut self, scope: StoryScope) -> Result<&TreeDocumentStore, StoreRejection> {
        self.ensure_story_open(&scope)?;
        let pkg = self.package.clone();
        let store = self.get_story_mut(&scope)?;
        store.replace_package_preserving_history(pkg);
        Ok(&*store)
    }

    pub(super) fn sync_all_stores_with_package(&mut self) {
        let pkg = self.package.clone();
        self.body.replace_package_preserving_history(pkg.clone());

        let hf_keep: Vec<(String, bool)> = self
            .header_footer_stores
            .iter()
            .map(|(rel_id, store)| {
                let scope = StoryScope::HeaderFooter {
                    rel_id: rel_id.clone(),
                };
                let keep = self.is_header_footer_store_active(rel_id, store)
                    || self.story_has_history(&scope);
                (rel_id.clone(), keep)
            })
            .collect();
        for (rel_id, keep) in hf_keep {
            if keep {
                if let Some(store) = self.header_footer_stores.get_mut(&rel_id) {
                    store.replace_package_preserving_history(pkg.clone());
                }
            } else {
                self.header_footer_stores.remove(&rel_id);
            }
        }

        let notes_keep: Vec<(NoteKind, bool)> = self
            .notes_stores
            .iter()
            .map(|(&kind, store)| {
                let scope = StoryScope::NotesPart { note_kind: kind };
                let keep =
                    pkg.part(store.target_part_id()).is_some() || self.story_has_history(&scope);
                (kind, keep)
            })
            .collect();
        for (kind, keep) in notes_keep {
            if keep {
                if let Some(store) = self.notes_stores.get_mut(&kind) {
                    store.replace_package_preserving_history(pkg.clone());
                }
            } else {
                self.notes_stores.remove(&kind);
            }
        }
        let has_comments_history = self.story_has_history(&StoryScope::Comments);
        if let Some(store) = self.comments_store.as_mut() {
            let keep = pkg.part(store.target_part_id()).is_some() || has_comments_history;
            if keep {
                store.replace_package_preserving_history(pkg);
            } else {
                self.comments_store = None;
            }
        }
    }

    pub(super) fn push_undo_entry(&mut self, entry: PackageUndoEntry) {
        if DEFAULT_HISTORY_LIMIT == 0 {
            return;
        }
        while self.undo_order.len() >= DEFAULT_HISTORY_LIMIT {
            self.undo_order.pop_front();
        }
        self.undo_order.push_back(entry);
    }

    pub(super) fn close_story_groups_except(&mut self, keep_coalescing: Option<&StoryScope>) {
        if keep_coalescing != Some(&StoryScope::Body) {
            self.body.close_open_group();
        }
        for (rel_id, store) in &mut self.header_footer_stores {
            let matches_keep = matches!(
                keep_coalescing,
                Some(StoryScope::HeaderFooter { rel_id: kept }) if kept == rel_id
            );
            if !matches_keep {
                store.close_open_group();
            }
        }
        for (&kind, store) in &mut self.notes_stores {
            let matches_keep = matches!(
                keep_coalescing,
                Some(StoryScope::NotesPart { note_kind: kept }) if *kept == kind
            );
            if !matches_keep {
                store.close_open_group();
            }
        }
        if let Some(store) = self.comments_store.as_mut()
            && keep_coalescing != Some(&StoryScope::Comments)
        {
            store.close_open_group();
        }
    }

    pub(super) fn close_package_undo_group(&mut self) {
        if let Some(PackageUndoEntry::Story { group, .. }) = self.undo_order.back_mut() {
            *group = None;
        }
    }

    pub(super) fn end_composition_for_open_store(&mut self, scope: StoryScope) {
        let Ok(store) = self.get_story_mut(&scope) else {
            return;
        };
        let recorded = store.end_composition_recorded();
        if recorded {
            self.close_package_undo_group();
            self.redo_order.clear();
            self.push_undo_entry(PackageUndoEntry::Story { scope, group: None });
            self.close_story_groups_except(None);
        } else if self
            .undo_order
            .back()
            .is_some_and(|e| matches!(e, PackageUndoEntry::Story { scope: s, .. } if s == &scope))
        {
            self.close_package_undo_group();
            self.close_story_groups_except(None);
        }
    }

    pub(super) fn end_active_compositions_except(&mut self, keep_scope: Option<&StoryScope>) {
        let mut active = Vec::new();
        if self.body.is_composing() && keep_scope != Some(&StoryScope::Body) {
            active.push(StoryScope::Body);
        }
        for (rel_id, store) in &self.header_footer_stores {
            if store.is_composing() {
                let scope = StoryScope::HeaderFooter {
                    rel_id: rel_id.clone(),
                };
                if keep_scope != Some(&scope) {
                    active.push(scope);
                }
            }
        }
        for (&note_kind, store) in &self.notes_stores {
            if store.is_composing() {
                let scope = StoryScope::NotesPart { note_kind };
                if keep_scope != Some(&scope) {
                    active.push(scope);
                }
            }
        }
        if self
            .comments_store
            .as_ref()
            .is_some_and(TreeDocumentStore::is_composing)
            && keep_scope != Some(&StoryScope::Comments)
        {
            active.push(StoryScope::Comments);
        }
        for scope in active {
            self.end_composition_for_open_store(scope);
        }
    }

    /// Starts an IME/gesture composition checkpoint on `scope` that collapses until `end_composition`.
    pub fn begin_composition(&mut self, scope: StoryScope) -> Result<(), StoreRejection> {
        self.ensure_story_open(&scope)?;
        if self.is_composing(&scope) {
            return Ok(());
        }
        self.end_active_compositions_except(Some(&scope));
        self.close_package_undo_group();
        self.close_story_groups_except(None);

        let pkg = self.package.clone();
        let store = self.get_story_mut(&scope)?;
        store.replace_package_preserving_history(pkg);
        store.begin_composition();
        Ok(())
    }

    /// Commits any transactions executed on `scope` since `begin_composition` as one undo entry.
    pub fn end_composition(&mut self, scope: StoryScope) -> Result<(), StoreRejection> {
        let expected_part = self.resolve_story_part_id(&scope)?;
        let is_open_current = self.get_story_ref(&scope).is_some_and(|s| {
            matches!(scope, StoryScope::Body) || s.target_part_id() == &expected_part
        });
        if !is_open_current {
            return Ok(());
        }
        self.end_composition_for_open_store(scope);
        Ok(())
    }

    /// Rolls back any uncommitted IME composition on `scope`, re-syncs all story stores,
    /// and advances the package revision when changes were reverted.
    pub fn cancel_composition(&mut self, scope: StoryScope) -> Result<(), StoreRejection> {
        let expected_part = self.resolve_story_part_id(&scope)?;
        let is_open_current = self.get_story_ref(&scope).is_some_and(|s| {
            matches!(scope, StoryScope::Body) || s.target_part_id() == &expected_part
        });
        if !is_open_current {
            return Ok(());
        }

        let rolled_back = self.get_story_mut(&scope)?.cancel_composition_rolled_back();
        if rolled_back {
            let pkg = self
                .get_story_ref(&scope)
                .ok_or(StoreRejection::NodeNotFound)?
                .snapshot();
            self.package = pkg;
            self.sync_all_stores_with_package();
            self.revision = RevisionId(self.revision.0.saturating_add(1));
            self.body.sync_revision_at_least(self.revision);
        }
        self.close_package_undo_group();
        self.close_story_groups_except(None);
        Ok(())
    }

    /// Returns `true` while `scope` is open and has an active IME composition checkpoint.
    #[must_use]
    pub fn is_composing(&self, scope: &StoryScope) -> bool {
        self.open_story(scope)
            .is_some_and(TreeDocumentStore::is_composing)
    }

    pub(super) fn is_neutral_metadata_sidecar_key(key: &str) -> bool {
        key == "word/people.xml"
    }

    pub(crate) fn is_layout_neutral_part_in_tx(
        part_id: &PartId,
        story_part_id: &PartId,
        touched_parts: &[PartId],
    ) -> bool {
        let key = crate::opc_names::part_name_key(part_id.as_str());
        if Self::is_neutral_metadata_sidecar_key(&key) {
            return true;
        }
        if matches!(
            key.as_str(),
            "word/_rels/document.xml.rels" | "[content_types].xml"
        ) {
            let has_sidecar = touched_parts.iter().any(|p| {
                Self::is_neutral_metadata_sidecar_key(&crate::opc_names::part_name_key(p.as_str()))
            });
            let only_story_and_sidecar_support = touched_parts.iter().all(|p| {
                if p == story_part_id {
                    return true;
                }
                let p_key = crate::opc_names::part_name_key(p.as_str());
                Self::is_neutral_metadata_sidecar_key(&p_key)
                    || matches!(
                        p_key.as_str(),
                        "word/_rels/document.xml.rels" | "[content_types].xml"
                    )
            });
            return has_sidecar && only_story_and_sidecar_support;
        }
        false
    }

    /// Executes `ops` atomically against `scope` and records unified package/story history.
    pub fn transact_story<I: AsRef<[TreeDocOp]>>(
        &mut self,
        scope: StoryScope,
        ops: I,
        opts: TransactionOptions,
    ) -> Result<ModelChange, StoreRejection> {
        self.ensure_story_open(&scope)?;
        self.end_active_compositions_except(Some(&scope));
        let before_pkg = self.package.clone();
        let story_part_id = self.resolve_story_part_id(&scope)?;

        let mut effective_opts = opts;
        if self.suppress_history {
            effective_opts.records_history = false;
            effective_opts.history_group = None;
        }

        let force_package_undo = ops
            .as_ref()
            .iter()
            .any(TreeDocOp::is_package_wide_review_or_comment);
        let allow_coalesce = !force_package_undo
            && effective_opts.records_history
            && effective_opts.history_group.is_some()
            && matches!(
                self.undo_order.back(),
                Some(PackageUndoEntry::Story {
                    scope: prev_scope,
                    group: prev_group,
                }) if *prev_scope == scope && *prev_group == effective_opts.history_group
            );

        let before_selection = effective_opts.selection_before;
        let after_selection = effective_opts.selection_after;
        let records_history = effective_opts.records_history;
        let history_group = effective_opts.history_group;

        let pkg_for_story = before_pkg.clone();
        let store = self.get_story_mut(&scope)?;
        store.replace_package_preserving_history(pkg_for_story);
        let was_composing = store.is_composing();

        let mut change = store.transact_for_package_story(ops, effective_opts, allow_coalesce)?;
        let after_pkg = store.snapshot();
        let touched_layout_non_story = change.touched_parts.iter().any(|p| {
            p != &story_part_id
                && !Self::is_layout_neutral_part_in_tx(p, &story_part_id, &change.touched_parts)
        });
        let treat_as_package_wide = touched_layout_non_story || force_package_undo;

        if change.touched_parts.is_empty() && after_pkg == before_pkg {
            self.close_package_undo_group();
            self.close_story_groups_except(None);
            change.story = Some(scope);
            return Ok(change);
        }

        self.package = after_pkg;
        self.sync_all_stores_with_package();

        let from_rev = self.revision;
        self.revision = RevisionId(self.revision.0.saturating_add(1));
        self.body.sync_revision_at_least(self.revision);
        change.from_revision = from_rev;
        change.to_revision = self.revision;

        if !matches!(scope, StoryScope::Body) || touched_layout_non_story {
            change.impact = ImpactClass::Global;
        }
        change.story = Some(scope.clone());

        if records_history {
            self.redo_order.clear();
        }

        let keep_open = if records_history && !was_composing {
            if treat_as_package_wide {
                self.close_package_undo_group();
                self.push_undo_entry(PackageUndoEntry::Package {
                    snapshot: before_pkg,
                    story: scope,
                    selection_before: before_selection,
                    selection_after: after_selection,
                });
                None
            } else {
                if !allow_coalesce {
                    self.close_package_undo_group();
                    self.push_undo_entry(PackageUndoEntry::Story {
                        scope: scope.clone(),
                        group: history_group,
                    });
                }
                history_group.is_some().then_some(scope)
            }
        } else if records_history && treat_as_package_wide {
            if let Ok(story_store) = self.get_story_mut(&scope)
                && story_store.end_composition_recorded()
            {
                self.close_package_undo_group();
                self.push_undo_entry(PackageUndoEntry::Story {
                    scope: scope.clone(),
                    group: None,
                });
            }
            self.close_package_undo_group();
            self.push_undo_entry(PackageUndoEntry::Package {
                snapshot: before_pkg,
                story: scope,
                selection_before: before_selection,
                selection_after: after_selection,
            });
            None
        } else {
            if !records_history {
                self.close_package_undo_group();
            }
            None
        };
        self.close_story_groups_except(keep_open.as_ref());

        Ok(change)
    }

    /// Applies one package-wide [`LifecycleOp`] atomically and records a unified package undo entry.
    pub fn apply_lifecycle_op(
        &mut self,
        op: &LifecycleOp,
        opts: TransactionOptions,
    ) -> Result<ModelChange, StoreRejection> {
        self.apply_lifecycle_op_with_privacy_report(op, opts)
            .map(|(change, _)| change)
    }

    pub(super) fn apply_lifecycle_op_with_privacy_report(
        &mut self,
        op: &LifecycleOp,
        opts: TransactionOptions,
    ) -> Result<(ModelChange, Option<PrivacyScrubReport>), StoreRejection> {
        check_lifecycle_guards(&self.package, op)?;
        self.apply_package_tx_with(opts, "lifecycle", |staged_pkg| {
            let (summary, report) = match op {
                LifecycleOp::ScrubPrivacyMetadata(privacy_opts) => {
                    let (report, summary) =
                        crate::ops::privacy::apply_scrub_privacy_metadata_with_summary(
                            staged_pkg,
                            privacy_opts,
                        )?;
                    (summary, Some(report))
                }
                _ => (
                    crate::ops::lifecycle::apply_lifecycle_op(staged_pkg, op)?,
                    None,
                ),
            };
            Ok((
                PackageTxSummary {
                    story: summary.story,
                    dirty_nodes: summary.dirty_nodes,
                    created_nodes: summary.created_nodes,
                    deleted_nodes: summary.deleted_nodes,
                    touched_parts: summary.touched_parts,
                },
                report,
            ))
        })
    }

    /// Atomically scrubs privacy metadata via [`LifecycleOp::ScrubPrivacyMetadata`] and returns exact counts.
    pub fn scrub_privacy_metadata(
        &mut self,
        opts: &PrivacyScrubOptions,
        tx_opts: TransactionOptions,
    ) -> Result<PrivacyScrubReport, StoreRejection> {
        let (_, report) = self.apply_lifecycle_op_with_privacy_report(
            &LifecycleOp::ScrubPrivacyMetadata(*opts),
            tx_opts,
        )?;
        Ok(report.unwrap_or_default())
    }

    /// Replaces the entire active [`OoxmlPackage`] atomically inside a package transaction.
    pub fn replace_package(
        &mut self,
        next_pkg: OoxmlPackage,
        opts: TransactionOptions,
    ) -> Result<ModelChange, StoreRejection> {
        check_document_edit_guards(&self.package)?;
        next_pkg.validate_invariants().map_err(|err| match err {
            StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
            StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
            other => StoreRejection::InvalidOperation(other.to_string()),
        })?;
        self.apply_package_tx(opts, "replace_package", |staged_pkg| {
            let touched_parts: Vec<PartId> = next_pkg.parts().keys().cloned().collect();
            *staged_pkg = next_pkg;
            Ok(PackageTxSummary {
                story: StoryScope::Body,
                dirty_nodes: Vec::new(),
                created_nodes: Vec::new(),
                deleted_nodes: Vec::new(),
                touched_parts,
            })
        })
    }
}
