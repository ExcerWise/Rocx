//! Package-wide multi-story transaction and unified undo/redo coordinator.

use std::collections::{BTreeMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use rocx_contracts::{
    OoxmlSignatureProvider, PartId, PrivacyScrubOptions, PrivacyScrubReport, RevisionId,
};

use crate::errors::{StoreError, StoreRejection};
use crate::opc::{
    PackageKind, REL_TYPE_COMMENTS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES,
    REL_TYPE_HEADER, TargetMode,
};
use crate::ops::{ImpactClass, LifecycleOp, TreeDocOp};
use crate::package::OoxmlPackage;
use crate::package_edit::{set_main_document_content_type, strip_vba_macros};
use crate::revision_view::{
    DocumentProtectionEdit, read_document_protection, read_tracking_settings,
};
use crate::store::document_store::{
    SignatureProviderSlot, TreeDocumentStore, validate_staged_package,
};
use crate::store::history::{DEFAULT_HISTORY_LIMIT, HistoryGroup, SelectionMark};
use crate::store::{ModelChange, NoteKind, StoryScope, TransactionOptions, TransactionOrigin};
use crate::styles::StyleOp;
use crate::templates::strip_attached_template;

/// Maximum editable story stores retained simultaneously by [`TreePackageStore`].
pub const DEFAULT_MAX_EDITABLE_STORY_PARTS: usize = 64;

#[derive(Debug, Clone)]
enum PackageUndoEntry {
    Story {
        scope: StoryScope,
        group: Option<HistoryGroup>,
    },
    Package {
        snapshot: OoxmlPackage,
        story: StoryScope,
        selection_before: Option<SelectionMark>,
        selection_after: Option<SelectionMark>,
    },
}

/// Package-aware coordinator owning the main body plus lazy header/footer and notes story stores.
#[derive(Debug, Clone)]
pub struct TreePackageStore {
    package: OoxmlPackage,
    body: TreeDocumentStore,
    header_footer_stores: BTreeMap<String, TreeDocumentStore>,
    notes_stores: BTreeMap<NoteKind, TreeDocumentStore>,
    comments_store: Option<TreeDocumentStore>,
    undo_order: VecDeque<PackageUndoEntry>,
    redo_order: Vec<PackageUndoEntry>,
    revision: RevisionId,
    suppress_history: bool,
    signature_provider: SignatureProviderSlot,
}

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

    fn is_header_footer_store_active(&self, rel_id: &str, store: &TreeDocumentStore) -> bool {
        let pid = store.target_part_id();
        self.package.part(pid).is_some()
            && self
                .package
                .relationships()
                .find_by_id(Some(self.package.main_part_id()), rel_id)
                .and_then(|rel| rel.resolved_target.as_ref())
                == Some(pid)
    }

    fn story_has_history(&self, scope: &StoryScope) -> bool {
        self.undo_order
            .iter()
            .chain(self.redo_order.iter())
            .any(|entry| matches!(entry, PackageUndoEntry::Story { scope: s, .. } if s == scope))
    }

    fn resolve_story_part_id(&self, scope: &StoryScope) -> Result<PartId, StoreRejection> {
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

    fn ensure_story_open(&mut self, scope: &StoryScope) -> Result<(), StoreRejection> {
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

    fn get_story_mut(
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

    fn get_story_ref(&self, scope: &StoryScope) -> Option<&TreeDocumentStore> {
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

    fn sync_all_stores_with_package(&mut self) {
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

    fn push_undo_entry(&mut self, entry: PackageUndoEntry) {
        if DEFAULT_HISTORY_LIMIT == 0 {
            return;
        }
        while self.undo_order.len() >= DEFAULT_HISTORY_LIMIT {
            self.undo_order.pop_front();
        }
        self.undo_order.push_back(entry);
    }

    fn close_story_groups_except(&mut self, keep_coalescing: Option<&StoryScope>) {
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

    fn close_package_undo_group(&mut self) {
        if let Some(PackageUndoEntry::Story { group, .. }) = self.undo_order.back_mut() {
            *group = None;
        }
    }

    fn end_composition_for_open_store(&mut self, scope: StoryScope) {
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

    fn end_active_compositions_except(&mut self, keep_scope: Option<&StoryScope>) {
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

    fn is_neutral_metadata_sidecar_key(key: &str) -> bool {
        matches!(
            key,
            "word/people.xml" | "word/commentsids.xml" | "word/commentsextensible.xml"
        )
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

    fn apply_lifecycle_op_with_privacy_report(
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

    fn apply_package_tx<F>(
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

    fn apply_package_tx_with<T, F>(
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

/// Atomically scrubs privacy metadata on `store` via [`LifecycleOp::ScrubPrivacyMetadata`]
/// and returns the exact [`PrivacyScrubReport`] counts.
pub fn scrub_privacy_metadata(
    store: &mut TreePackageStore,
    opts: &PrivacyScrubOptions,
    tx_opts: TransactionOptions,
) -> Result<PrivacyScrubReport, StoreRejection> {
    store.scrub_privacy_metadata(opts, tx_opts)
}

struct PackageTxSummary {
    story: StoryScope,
    dirty_nodes: Vec<rocx_contracts::NodeId>,
    created_nodes: Vec<rocx_contracts::NodeId>,
    deleted_nodes: Vec<rocx_contracts::NodeId>,
    touched_parts: Vec<PartId>,
}

fn check_protection_only(pkg: &OoxmlPackage) -> Result<(), StoreRejection> {
    let protection = read_document_protection(pkg);
    if !protection.enforced || protection.edit == DocumentProtectionEdit::None {
        return Ok(());
    }
    match protection.edit {
        DocumentProtectionEdit::None => Ok(()),
        DocumentProtectionEdit::TrackedChanges => Err(StoreRejection::TrackedChangesUnsupported),
        DocumentProtectionEdit::ReadOnly
        | DocumentProtectionEdit::Comments
        | DocumentProtectionEdit::Forms => Err(StoreRejection::DocumentProtected),
    }
}

fn apply_ooxml_save_sync(
    pkg: &mut OoxmlPackage,
    target_kind: PackageKind,
    strip_vba: bool,
    strip_attached_tpl: bool,
    strip_signatures: bool,
) -> Result<(), StoreError> {
    if strip_vba {
        let _ = strip_vba_macros(pkg)?;
    }
    if strip_attached_tpl {
        strip_attached_template(pkg)?;
    }
    if strip_signatures {
        let _ = pkg.strip_digital_signatures();
    }
    if pkg.package_kind() != target_kind {
        set_main_document_content_type(pkg, target_kind)?;
    }
    Ok(())
}

fn check_document_edit_guards(pkg: &OoxmlPackage) -> Result<(), StoreRejection> {
    let tracking = read_tracking_settings(pkg);
    if tracking.track_revisions {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    check_protection_only(pkg)
}

fn check_lifecycle_guards(pkg: &OoxmlPackage, op: &LifecycleOp) -> Result<(), StoreRejection> {
    match op {
        LifecycleOp::SetDocumentProtection { .. } => Ok(()),
        LifecycleOp::ScrubPrivacyMetadata(_) => check_protection_only(pkg),
        _ => check_document_edit_guards(pkg),
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};

    use super::TreePackageStore;
    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::ops::{TreeDocOp, find_element_in_part};
    use crate::oracle::canonical_ooxml_fingerprint;
    use crate::package::OoxmlPackage;
    use crate::revision_view::project_final_paragraph_text;
    use crate::store::{HistoryGroup, NoteKind, StoryScope, TransactionOptions};

    fn build_multi_story_package() -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId4" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let header =
            format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr</w:t></w:r></w:p></w:hdr>"#);
        let footnotes = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Fn</w:t></w:r></w:p></w:footnote></w:footnotes>"#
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
            ("word/header1.xml".to_owned(), header.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
        ])
        .expect("build zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open pkg")
            .0
    }

    fn assert_body_composition_round_trip(
        store: &mut TreePackageStore,
        body_p: rocx_contracts::NodeId,
    ) {
        let group = HistoryGroup::fresh();
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 4,
                    text: "!".to_owned(),
                }],
                TransactionOptions {
                    history_group: Some(group),
                    ..TransactionOptions::interactive()
                },
            )
            .unwrap();
        let body_baseline = store.snapshot();

        store.begin_composition(StoryScope::Body).unwrap();
        assert!(store.is_composing(&StoryScope::Body));
        for (idx, ch) in ["1", "2", "3"].into_iter().enumerate() {
            store
                .transact_story(
                    StoryScope::Body,
                    [TreeDocOp::InsertText {
                        paragraph_id: body_p,
                        offset: 5 + idx,
                        text: ch.to_owned(),
                    }],
                    TransactionOptions::interactive(),
                )
                .unwrap();
        }
        assert!(store.is_composing(&StoryScope::Body));
        store.end_composition(StoryScope::Body).unwrap();
        assert!(!store.is_composing(&StoryScope::Body));

        let p_after_end = find_element_in_part(store.package().main_part(), body_p).unwrap();
        assert_eq!(project_final_paragraph_text(p_after_end), "Body!123");

        assert!(store.undo().is_some());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(body_baseline.main_part())
        );
        assert!(store.redo().is_some());
        let p_after_redo = find_element_in_part(store.package().main_part(), body_p).unwrap();
        assert_eq!(project_final_paragraph_text(p_after_redo), "Body!123");
    }

    fn assert_body_cancel_and_empty_cancel(
        store: &mut TreePackageStore,
        body_p: rocx_contracts::NodeId,
    ) {
        let rev_idle = store.revision();
        store.begin_composition(StoryScope::Body).unwrap();
        assert!(store.is_composing(&StoryScope::Body));
        store.cancel_composition(StoryScope::Body).unwrap();
        assert!(!store.is_composing(&StoryScope::Body));
        assert_eq!(store.revision(), rev_idle);

        let rev_before_cancel = store.revision();
        let pre_cancel_snap = store.snapshot();
        store.begin_composition(StoryScope::Body).unwrap();
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 8,
                    text: "TMP".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        store.cancel_composition(StoryScope::Body).unwrap();
        assert!(!store.is_composing(&StoryScope::Body));
        assert!(store.revision() > rev_before_cancel);
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(pre_cancel_snap.main_part())
        );
        assert_eq!(
            canonical_ooxml_fingerprint(store.snapshot().main_part()),
            canonical_ooxml_fingerprint(pre_cancel_snap.main_part())
        );
        assert_eq!(
            canonical_ooxml_fingerprint(store.body().package().main_part()),
            canonical_ooxml_fingerprint(pre_cancel_snap.main_part())
        );
    }

    fn assert_header_and_footnote_composition(
        store: &mut TreePackageStore,
        hdr_scope: &StoryScope,
        hdr_p: rocx_contracts::NodeId,
        fn_scope: &StoryScope,
        fn_p: rocx_contracts::NodeId,
    ) {
        let hdr_part_id = PartId::new("word/header1.xml").unwrap();
        let fn_part_id = PartId::new("word/footnotes.xml").unwrap();

        let hdr_base = store.snapshot();
        store.begin_composition(hdr_scope.clone()).unwrap();
        assert!(store.is_composing(hdr_scope));
        store
            .transact_story(
                hdr_scope.clone(),
                [TreeDocOp::InsertText {
                    paragraph_id: hdr_p,
                    offset: 3,
                    text: "A".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        store
            .transact_story(
                hdr_scope.clone(),
                [TreeDocOp::InsertText {
                    paragraph_id: hdr_p,
                    offset: 4,
                    text: "B".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        store.end_composition(hdr_scope.clone()).unwrap();
        assert!(!store.is_composing(hdr_scope));
        let hdr_elem =
            find_element_in_part(store.package().part(&hdr_part_id).unwrap(), hdr_p).unwrap();
        assert_eq!(project_final_paragraph_text(hdr_elem), "HdrAB");

        assert!(store.undo().is_some());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().part(&hdr_part_id).unwrap()),
            canonical_ooxml_fingerprint(hdr_base.part(&hdr_part_id).unwrap())
        );
        assert!(store.redo().is_some());

        let fn_base = store.snapshot();
        let rev_before_fn_cancel = store.revision();
        store.begin_composition(fn_scope.clone()).unwrap();
        assert!(store.is_composing(fn_scope));
        store
            .transact_story(
                fn_scope.clone(),
                [TreeDocOp::InsertText {
                    paragraph_id: fn_p,
                    offset: 2,
                    text: "Draft".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        store.cancel_composition(fn_scope.clone()).unwrap();
        assert!(!store.is_composing(fn_scope));
        assert!(store.revision() > rev_before_fn_cancel);
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().part(&fn_part_id).unwrap()),
            canonical_ooxml_fingerprint(fn_base.part(&fn_part_id).unwrap())
        );
        assert_eq!(
            canonical_ooxml_fingerprint(
                store
                    .open_story(fn_scope)
                    .unwrap()
                    .package()
                    .part(&fn_part_id)
                    .unwrap()
            ),
            canonical_ooxml_fingerprint(fn_base.part(&fn_part_id).unwrap())
        );
    }

    fn assert_cross_story_and_undo_while_composing(
        store: &mut TreePackageStore,
        body_p: rocx_contracts::NodeId,
        hdr_scope: &StoryScope,
        hdr_p: rocx_contracts::NodeId,
    ) {
        let base_body = store.snapshot();
        store.begin_composition(StoryScope::Body).unwrap();
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 8,
                    text: "Keep".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        // Switching composition to HeaderFooter ends Body composition cleanly before HeaderFooter starts.
        store.begin_composition(hdr_scope.clone()).unwrap();
        assert!(!store.is_composing(&StoryScope::Body));
        assert!(store.is_composing(hdr_scope));
        store
            .transact_story(
                hdr_scope.clone(),
                [TreeDocOp::InsertText {
                    paragraph_id: hdr_p,
                    offset: 5,
                    text: "Tmp".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        store.cancel_composition(hdr_scope.clone()).unwrap();
        // Body's committed composition survived HeaderFooter's cancel, and undo reverts Body's "Keep" cleanly.
        let p_mid = find_element_in_part(store.package().main_part(), body_p).unwrap();
        assert_eq!(project_final_paragraph_text(p_mid), "Body!123Keep");

        // Undo while Body has an active composition flushes and reverts that active composition.
        store.begin_composition(StoryScope::Body).unwrap();
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 12,
                    text: "Live".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert!(store.undo().is_some());
        assert!(!store.is_composing(&StoryScope::Body));
        let p_after_live_undo = find_element_in_part(store.package().main_part(), body_p).unwrap();
        assert_eq!(
            project_final_paragraph_text(p_after_live_undo),
            "Body!123Keep"
        );
        assert!(store.undo().is_some());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(base_body.main_part())
        );
    }

    #[test]
    fn package_store_ime_composition_coalesces_on_end_and_rolls_back_on_cancel() {
        let mut store = TreePackageStore::new(build_multi_story_package());
        let body_p = store.body().index().paragraphs()[0];
        let hdr_scope = StoryScope::HeaderFooter {
            rel_id: "rId3".to_owned(),
        };
        let fn_scope = StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        };
        let hdr_p = store
            .story_store(hdr_scope.clone())
            .unwrap()
            .index()
            .paragraphs()[0];
        let fn_p = store
            .story_store(fn_scope.clone())
            .unwrap()
            .index()
            .paragraphs()[1];

        assert_eq!(
            store.begin_composition(StoryScope::HeaderFooter {
                rel_id: "rId999".to_owned(),
            }),
            Err(StoreRejection::NodeNotFound)
        );
        assert!(!store.is_composing(&StoryScope::Body));

        assert_body_composition_round_trip(&mut store, body_p);
        assert_body_cancel_and_empty_cancel(&mut store, body_p);
        assert_header_and_footnote_composition(&mut store, &hdr_scope, hdr_p, &fn_scope, fn_p);
        assert_cross_story_and_undo_while_composing(&mut store, body_p, &hdr_scope, hdr_p);
    }

    #[test]
    fn with_atomic_package_undo_merges_drawing_and_text_into_single_undo_and_rolls_back_on_error() {
        const PNG_1X1: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        use crate::store::history::SelectionMark;

        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        let p0 = store.body().index().paragraphs()[0];
        let baseline_pkg = store.snapshot();
        let baseline_fp = canonical_ooxml_fingerprint(baseline_pkg.main_part());
        let sel_before = Some(SelectionMark {
            paragraph_id: p0,
            start: 0,
            end: 0,
        });
        let sel_after = Some(SelectionMark {
            paragraph_id: p0,
            start: 12,
            end: 12,
        });

        store
            .with_atomic_package_undo(StoryScope::Body, sel_before, |s| {
                s.transact_story(
                    StoryScope::Body,
                    [TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Hello ".to_owned(),
                    }],
                    TransactionOptions::with_history(false),
                )?;
                s.transact_story(
                    StoryScope::Body,
                    [TreeDocOp::InsertDrawing {
                        paragraph_id: p0,
                        offset: 6,
                        width_emu: 914_400,
                        height_emu: 914_400,
                        content_type: "image/png".to_owned(),
                        bytes: PNG_1X1.to_vec(),
                        name: "Dot".to_owned(),
                        alt_text: None,
                        anchor: None,
                    }],
                    TransactionOptions::with_history(false),
                )?;
                s.transact_story(
                    StoryScope::Body,
                    [TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 7,
                        text: "World".to_owned(),
                    }],
                    TransactionOptions::with_history(false),
                )?;
                Ok::<_, StoreRejection>(((), sel_after))
            })
            .expect("atomic multi-step paste succeeds");

        assert_eq!(store.body().index().drawings().len(), 1);
        let p_after = find_element_in_part(store.package().main_part(), p0).unwrap();
        assert_eq!(project_final_paragraph_text(p_after), "Hello \u{FFFC}World");

        // Single undo reverts drawing, media part, and both text runs together.
        let undone = store.undo().expect("one undo entry");
        assert_eq!(undone.selection, sel_before);
        assert!(!store.can_undo());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            baseline_fp
        );
        assert_eq!(store.body().index().drawings().len(), 0);
        assert!(
            !store
                .package()
                .raw_parts()
                .keys()
                .any(|k| k.as_str().starts_with("word/media/"))
        );

        // Single redo restores everything cleanly.
        let redone = store.redo().expect("one redo entry");
        assert_eq!(redone.selection, sel_after);
        assert_eq!(store.body().index().drawings().len(), 1);
        let p_redone = find_element_in_part(store.package().main_part(), p0).unwrap();
        assert_eq!(
            project_final_paragraph_text(p_redone),
            "Hello \u{FFFC}World"
        );

        // Error inside with_atomic_package_undo rolls back revision, package, and undo stack atomically.
        let rev_before_err = store.revision();
        let fp_before_err = canonical_ooxml_fingerprint(store.package().main_part());
        let err = store
            .with_atomic_package_undo(StoryScope::Body, sel_after, |s| {
                s.transact_story(
                    StoryScope::Body,
                    [TreeDocOp::InsertDrawing {
                        paragraph_id: p0,
                        offset: 0,
                        width_emu: 914_400,
                        height_emu: 914_400,
                        content_type: "image/png".to_owned(),
                        bytes: PNG_1X1.to_vec(),
                        name: "Second".to_owned(),
                        alt_text: None,
                        anchor: None,
                    }],
                    TransactionOptions::with_history(false),
                )?;
                s.transact_story(
                    StoryScope::Body,
                    [TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "FailLater".to_owned(),
                    }],
                    TransactionOptions::with_history(false),
                )?;
                Err::<((), Option<SelectionMark>), StoreRejection>(StoreRejection::InvalidArgs(
                    "simulated failure".to_owned(),
                ))
            })
            .unwrap_err();
        assert_eq!(
            err,
            StoreRejection::InvalidArgs("simulated failure".to_owned())
        );
        assert_eq!(store.revision(), rev_before_err);
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            fp_before_err
        );
        assert_eq!(store.body().index().drawings().len(), 1);
    }

    #[test]
    fn package_store_phase2_multi_story_undo_redo_and_reindexing() {
        use std::collections::BTreeSet;

        use crate::revision_view::list_comments;

        let pkg = build_multi_story_package();
        let mut store = TreePackageStore::new(pkg);
        let body_p = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;
        let hf_scope = StoryScope::HeaderFooter {
            rel_id: "rId3".to_owned(),
        };
        let fn_scope = StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        };
        store.ensure_story_open(&hf_scope).unwrap();
        store.ensure_story_open(&fn_scope).unwrap();

        let hdr_part_id = PartId::new("word/header1.xml").unwrap();
        let fn_part_id = PartId::new("word/footnotes.xml").unwrap();
        let hdr_p = store.package().part(&hdr_part_id).unwrap().root.children[0]
            .as_element()
            .unwrap()
            .id;
        let fn_p = store.package().part(&fn_part_id).unwrap().root.children[1]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .id;

        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertTrackedText {
                    paragraph_id: body_p,
                    offset: 4,
                    text: "B".to_owned(),
                    revision_id: 1,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T12:00:00Z".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        store
            .transact_story(
                hf_scope.clone(),
                [TreeDocOp::InsertTrackedText {
                    paragraph_id: hdr_p,
                    offset: 3,
                    text: "H".to_owned(),
                    revision_id: 1,
                    author: "Alice".to_owned(),
                    date: "2026-11-22T12:00:00Z".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        store
            .transact_story(
                fn_scope.clone(),
                [
                    TreeDocOp::InsertTrackedText {
                        paragraph_id: fn_p,
                        offset: 2,
                        text: "F".to_owned(),
                        revision_id: 1,
                        author: "Alice".to_owned(),
                        date: "2026-11-22T12:00:00Z".to_owned(),
                    },
                    TreeDocOp::CreateComment {
                        comment_id: "5".to_owned(),
                        para_id: "00000200".to_owned(),
                        author: "Bob".to_owned(),
                        initials: "B".to_owned(),
                        date: "2026-11-22T12:05:00Z".to_owned(),
                        text: "Footnote review".to_owned(),
                        anchor_paragraph_id: fn_p,
                        start: 0,
                        end: 3,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert_eq!(list_comments(store.package()).len(), 1);

        // Atomic cross-story AcceptRevisionIds reverts cleanly across Body, Header, and Footnotes on undo/redo.
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::AcceptRevisionIds {
                    revision_ids: BTreeSet::from(["1".to_owned()]),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), body_p).unwrap()
            ),
            "BodyB"
        );
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().part(&hdr_part_id).unwrap(), hdr_p).unwrap()
            ),
            "HdrH"
        );
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().part(&fn_part_id).unwrap(), fn_p).unwrap()
            ),
            "FnF"
        );

        // Undo AcceptRevisionIds -> all three story indexes remain valid for subsequent NodeId edits.
        store.undo().unwrap();
        assert!(crate::revision_view::paragraph_has_revision_markup(
            find_element_in_part(store.package().part(&hdr_part_id).unwrap(), hdr_p).unwrap()
        ));
        assert!(crate::revision_view::paragraph_has_revision_markup(
            find_element_in_part(store.package().part(&fn_part_id).unwrap(), fn_p).unwrap()
        ));
        assert!(
            store
                .open_story(&hf_scope)
                .unwrap()
                .index()
                .location(hdr_p)
                .is_some()
        );
        assert!(
            store
                .open_story(&fn_scope)
                .unwrap()
                .index()
                .location(fn_p)
                .is_some()
        );

        store.redo().unwrap();
        assert!(!crate::revision_view::paragraph_has_revision_markup(
            find_element_in_part(store.package().part(&hdr_part_id).unwrap(), hdr_p).unwrap()
        ));
        assert!(!crate::revision_view::paragraph_has_revision_markup(
            find_element_in_part(store.package().part(&fn_part_id).unwrap(), fn_p).unwrap()
        ));

        // Undo CreateComment + Footnote insert cleanly resets comment state across package.
        store.undo().unwrap();
        store.undo().unwrap();
        assert!(list_comments(store.package()).is_empty());
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().part(&fn_part_id).unwrap(), fn_p).unwrap()
            ),
            "Fn"
        );

        let bytes = store.snapshot().to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        crate::package_edit::validate_package_invariants(&reopened).unwrap();
    }

    #[test]
    fn package_store_delegates_signature_line_sdts_to_attached_provider() {
        use std::sync::Arc;

        use rocx_contracts::{
            CommunitySignatureProvider, EngineError, OoxmlSignatureProvider, OoxmlSignatureSummary,
            OoxmlSigningRequest, SecretCredential,
        };

        use crate::ops::sdt::{ContentControlKind, is_signature_sdt};

        struct AllowSigProvider;
        impl OoxmlSignatureProvider for AllowSigProvider {
            fn inspect_signatures(
                &self,
                _package_bytes: &[u8],
                _limits: &ResourceLimits,
            ) -> Result<OoxmlSignatureSummary, EngineError> {
                Ok(OoxmlSignatureSummary::default())
            }

            fn verify_signatures(
                &self,
                _package_bytes: &[u8],
                _limits: &ResourceLimits,
            ) -> Result<OoxmlSignatureSummary, EngineError> {
                Ok(OoxmlSignatureSummary::default())
            }

            fn sign_package(
                &self,
                package_bytes: &[u8],
                _request: &OoxmlSigningRequest,
                _credential: Option<&SecretCredential>,
                _limits: &ResourceLimits,
            ) -> Result<Vec<u8>, EngineError> {
                Ok(package_bytes.to_vec())
            }

            fn authorize_signature_line_sdt(&self) -> Result<(), EngineError> {
                Ok(())
            }
        }

        let mut store = TreePackageStore::new(OoxmlPackage::new_blank());
        let p0 = store.body().index().paragraphs()[0];
        let insert_sig = TreeDocOp::InsertContentControl {
            anchor_id: p0,
            range: None,
            kind: ContentControlKind::SignatureLine,
            alias: Some("Signer".to_owned()),
            tag: Some("sig1".to_owned()),
            lock: None,
            insert_after: false,
            placeholder: None,
            tab_index: None,
            required: false,
            validation: None,
        };

        // Community default (None or CommunitySignatureProvider) strictly rejects.
        assert_eq!(
            store.transact_story(
                StoryScope::Body,
                [insert_sig.clone()],
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidOperation(
                "digital signature content controls are not supported".to_owned()
            ))
        );
        store.set_signature_provider(Some(Arc::new(CommunitySignatureProvider)));
        assert_eq!(
            store.transact_story(
                StoryScope::Body,
                [insert_sig.clone()],
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::InvalidOperation(
                "digital signature content controls are not supported".to_owned()
            ))
        );

        // Authorized Pro provider allows inserting, modifying, and removing Signature Line SDTs.
        store.set_signature_provider(Some(Arc::new(AllowSigProvider)));
        let chg = store
            .transact_story(
                StoryScope::Body,
                [insert_sig],
                TransactionOptions::interactive(),
            )
            .expect("pro provider authorizes SignatureLine SDT insert");
        let sdt_id = chg.created_nodes[0];
        let sdt_el = find_element_in_part(store.package().main_part(), sdt_id).unwrap();
        assert!(is_signature_sdt(sdt_el));

        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::RemoveContentControl {
                    sdt_id,
                    keep_content: false,
                }],
                TransactionOptions::interactive(),
            )
            .expect("pro provider authorizes SignatureLine SDT removal");
    }
}
