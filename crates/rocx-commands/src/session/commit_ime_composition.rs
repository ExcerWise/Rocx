use super::{
    ActiveImeComposition, ActiveImeEntry, Arc, CaretDirection, CaretMoveContext, CaretMoveUnit,
    CaretPosition, CommandError, DocumentSelection, EditorSession, FontRegistry, FormatRegistry,
    HeaderFooterKind, HeaderFooterType, ImeCommitOps, ImeModelChangeSpec, LanguageToolConfig,
    MarkupViewMode, MediaProbeMap, ModelChange, NodeId, OnceLock, OoxmlPackage, OrderedSelection,
    PaintOptions, PartId, PredecodedMediaCache, ProofEngine, ProofRuleConfig,
    SandboxedDocumentLoader, SecretCredential, SecurityProviders, SelectionMark,
    ShapedTextMeasurer, StoreRejection, StoryScope, TrackedAuthoringConfig, TrackedAuthoringEngine,
    TrackedDeleteView, TransactionOptions, TreeDocOp, TreePackageStore, build_ime_model_change,
    commit_ime_ops_in_store, delete_non_collapsed_in_store,
    delete_non_collapsed_in_store_with_opts, is_valid_xml_text,
};

impl EditorSession {
    /// Begins an IME composition sequence at the current selection focus.
    pub fn begin_ime_composition(&mut self) -> Result<(), CommandError> {
        if let Some(entry) = self.ime.active_entry() {
            if self.store.is_composing(&entry.public.story) {
                return Ok(());
            }
            let _ = self.ime.take_entry();
        }
        crate::commands::ensure_selection_editable(self)?;
        let story = self.selection.story().clone();
        self.normalize_selection_in_story(&story)?;
        let selection_before = self.selection.clone();
        let pending_run_props = self.pending_run_props.take();
        let pending_run_opentype = self.pending_run_opentype.take();
        let pending_run_variations = self.pending_run_variations.take();
        let was_dirty_before =
            self.lifecycle.dirty || self.store.revision() != self.lifecycle.saved_revision;
        let ordered = self.ordered_selection();
        let is_collapsed = self.selection.is_caret_collapsed();
        let mode = self.markup_mode;
        let filter = self.markup_filter.clone();
        let tracked = self.tracked_authoring_config_opt();

        self.store.begin_composition(story.clone())?;
        let (target_para, final_start_utf16) = if is_collapsed {
            let pid = ordered.start.paragraph_id;
            let foff = self.projected_to_final_caret(
                &story,
                pid,
                usize::try_from(ordered.start.utf16_offset).unwrap_or(0),
            );
            (pid, foff)
        } else {
            let rev_before = self.store.revision();
            match delete_non_collapsed_in_store_with_opts(
                &mut self.store,
                &story,
                &ordered,
                TrackedDeleteView {
                    mode,
                    filter: &filter,
                    tracked: tracked.as_ref(),
                },
                TransactionOptions::interactive(),
            ) {
                Ok((pid, foff)) => {
                    if self.store.revision() != rev_before {
                        let mc = build_ime_model_change(ImeModelChangeSpec {
                            from_revision: rev_before,
                            to_revision: self.store.revision(),
                            story: story.clone(),
                            part_id: ordered.start.part_id.clone(),
                            paragraph_id: pid,
                            selection: None,
                            multi_para: ordered.start.paragraph_id != ordered.end.paragraph_id,
                        });
                        self.record_committed_change(&mc);
                    }
                    (pid, foff)
                }
                Err(err) => {
                    let _ = self.store.cancel_composition(story);
                    self.pending_run_props = pending_run_props;
                    self.pending_run_opentype = pending_run_opentype;
                    self.pending_run_variations = pending_run_variations;
                    return Err(err);
                }
            }
        };

        let proj_start = self.final_to_projected_offset(&story, target_para, final_start_utf16);
        let part_id = ordered.start.part_id;
        self.selection.collapse_to(CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: target_para,
            utf16_offset: proj_start,
        });
        self.ime.set_entry(ActiveImeEntry {
            public: ActiveImeComposition {
                story,
                part_id,
                paragraph_id: target_para,
                start_utf16: proj_start,
                preedit_utf16_len: 0,
                preedit_text: String::new(),
                cursor_utf16_in_preedit: 0,
                selection_before,
                was_dirty_before,
            },
            final_start_utf16,
            final_preedit_len: 0,
            pending_run_props,
            pending_run_opentype,
            pending_run_variations,
        });
        Ok(())
    }

    /// Updates the active IME preedit text span inside the open composition checkpoint.
    pub fn update_ime_composition(
        &mut self,
        preedit_text: &str,
        cursor_utf16_in_preedit: u32,
    ) -> Result<Option<ModelChange>, CommandError> {
        if !is_valid_xml_text(preedit_text) {
            return Err(StoreRejection::InvalidArgs(
                "IME preedit contains invalid XML character".to_owned(),
            )
            .into());
        }
        let Some(mut entry) = self.ime.active_entry().cloned() else {
            return Err(CommandError::BadRequest(
                "no active IME composition to update".to_owned(),
            ));
        };
        if !self.store.is_composing(&entry.public.story) {
            let _ = self.ime.take_entry();
            return Err(CommandError::BadRequest(
                "no active IME composition to update".to_owned(),
            ));
        }

        let cursor_clamped =
            DocumentSelection::snap_to_grapheme(preedit_text, cursor_utf16_in_preedit, false);
        let new_final_len = preedit_text.encode_utf16().count();
        let new_len_u16 = u32::try_from(new_final_len)
            .map_err(|_| CommandError::PayloadTooLarge("IME preedit text too large".to_owned()))?;

        let tracked = self.tracked_authoring_config_opt();
        let change = if entry.final_preedit_len > 0 || !preedit_text.is_empty() {
            if let Some(cfg) = tracked.as_ref() {
                self.apply_ime_preview_tracked(&entry, preedit_text, cfg)?
            } else {
                self.apply_ime_preview_untracked(&entry, preedit_text)?
            }
        } else {
            None
        };

        let (proj_start, proj_preedit_len, proj_caret) = self.ime_projected_coords(
            &entry,
            new_final_len,
            new_len_u16,
            cursor_clamped,
            tracked.is_some(),
        );

        entry.public.start_utf16 = proj_start;
        entry.public.preedit_utf16_len = proj_preedit_len;
        entry.public.preedit_text = preedit_text.to_owned();
        entry.public.cursor_utf16_in_preedit = cursor_clamped;
        entry.final_preedit_len = new_final_len;

        self.selection.collapse_to(CaretPosition {
            part_id: entry.public.part_id.clone(),
            paragraph_id: entry.public.paragraph_id,
            utf16_offset: proj_caret,
        });
        self.ime.set_entry(entry);
        Ok(change)
    }

    pub(super) fn apply_ime_preview_tracked(
        &mut self,
        entry: &ActiveImeEntry,
        preedit_text: &str,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<Option<ModelChange>, CommandError> {
        let rev_before = self.store.revision();
        if entry.final_preedit_len > 0 {
            TrackedAuthoringEngine::delete_range(
                &mut self.store,
                &entry.public.part_id,
                entry.public.paragraph_id,
                entry.final_start_utf16,
                entry.final_start_utf16 + entry.final_preedit_len,
                cfg,
            )?;
        }
        if !preedit_text.is_empty() {
            TrackedAuthoringEngine::insert_text(
                &mut self.store,
                &entry.public.part_id,
                entry.public.paragraph_id,
                entry.final_start_utf16,
                preedit_text,
                cfg,
            )?;
        }
        let rev_after = self.store.revision();
        if rev_after == rev_before {
            return Ok(None);
        }
        let mc = build_ime_model_change(ImeModelChangeSpec {
            from_revision: rev_before,
            to_revision: rev_after,
            story: entry.public.story.clone(),
            part_id: entry.public.part_id.clone(),
            paragraph_id: entry.public.paragraph_id,
            selection: None,
            multi_para: false,
        });
        self.record_committed_change(&mc);
        Ok(Some(mc))
    }

    pub(super) fn apply_ime_preview_untracked(
        &mut self,
        entry: &ActiveImeEntry,
        preedit_text: &str,
    ) -> Result<Option<ModelChange>, CommandError> {
        let mut ops = Vec::new();
        if entry.final_preedit_len > 0 {
            ops.push(TreeDocOp::DeleteText {
                paragraph_id: entry.public.paragraph_id,
                start: entry.final_start_utf16,
                end: entry.final_start_utf16 + entry.final_preedit_len,
            });
        }
        if !preedit_text.is_empty() {
            ops.push(TreeDocOp::InsertText {
                paragraph_id: entry.public.paragraph_id,
                offset: entry.final_start_utf16,
                text: preedit_text.to_owned(),
            });
        }
        if ops.is_empty() {
            return Ok(None);
        }
        self.sync_store_signature_provider();
        let mc = self.store.transact_story(
            entry.public.story.clone(),
            ops,
            TransactionOptions::interactive(),
        )?;
        self.record_committed_change(&mc);
        Ok(Some(mc))
    }

    pub(super) fn ime_projected_coords(
        &self,
        entry: &ActiveImeEntry,
        new_final_len: usize,
        new_len_u16: u32,
        cursor_clamped: u32,
        is_tracked: bool,
    ) -> (u32, u32, u32) {
        let story = &entry.public.story;
        let paragraph_id = entry.public.paragraph_id;
        let final_start_utf16 = entry.final_start_utf16;
        if new_len_u16 == 0 || (is_tracked && self.markup_mode == MarkupViewMode::Original) {
            let p = self.final_to_projected_offset(story, paragraph_id, final_start_utf16);
            return (p, 0, p);
        }
        let proj_end =
            self.final_to_projected_offset(story, paragraph_id, final_start_utf16 + new_final_len);
        let proj_start = proj_end.saturating_sub(new_len_u16);
        let proj_caret = proj_start.saturating_add(cursor_clamped.min(new_len_u16));
        (proj_start, new_len_u16, proj_caret)
    }

    /// Commits the active IME composition as one undo entry, optionally replacing preedit with `final_text`.
    pub fn commit_ime_composition(
        &mut self,
        final_text: Option<&str>,
    ) -> Result<Option<ModelChange>, CommandError> {
        if let Some(text) = final_text
            && !is_valid_xml_text(text)
        {
            return Err(StoreRejection::InvalidArgs(
                "IME text contains invalid XML character".to_owned(),
            )
            .into());
        }
        let Some(entry) = self.ime.take_entry() else {
            return Err(CommandError::BadRequest(
                "no active IME composition to commit".to_owned(),
            ));
        };
        if !self.store.is_composing(&entry.public.story) {
            return Err(CommandError::BadRequest(
                "no active IME composition to commit".to_owned(),
            ));
        }

        let commit_text = final_text
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| entry.public.preedit_text.clone());
        let commit_u16 = commit_text.encode_utf16().count();
        let story = entry.public.story.clone();
        let was_collapsed = entry.public.selection_before.is_caret_collapsed();

        let rev_before_cancel = self.store.revision();
        self.store.cancel_composition(story.clone())?;
        self.selection = entry.public.selection_before.clone();

        if was_collapsed && commit_text.is_empty() {
            self.pending_run_props = entry.pending_run_props;
            self.pending_run_opentype = entry.pending_run_opentype;
            self.pending_run_variations = entry.pending_run_variations;
            if self.store.revision() != rev_before_cancel {
                self.refresh_summary_and_layout(None);
                self.restore_dirty_after_rollback(entry.public.was_dirty_before);
            }
            return Ok(None);
        }

        let ordered_before = entry.public.selection_before.ordered_range();
        let part_id = ordered_before.start.part_id.clone();
        let multi_para = ordered_before.start.paragraph_id != ordered_before.end.paragraph_id;
        let tracked = self.tracked_authoring_config_opt();
        let mode = self.markup_mode;
        let filter = self.markup_filter.clone();
        let (pending, pending_ot, pending_vars) = if commit_u16 > 0 {
            (
                entry.pending_run_props.clone(),
                entry.pending_run_opentype,
                entry.pending_run_variations.clone(),
            )
        } else {
            (None, None, None)
        };
        let rev_before_commit = self.store.revision();
        let commit_res = self.with_atomic_package_undo(story.clone(), None, |store| {
            let (para_id, insert_off) = if was_collapsed {
                (ordered_before.start.paragraph_id, entry.final_start_utf16)
            } else {
                delete_non_collapsed_in_store(
                    store,
                    &story,
                    &ordered_before,
                    TrackedDeleteView {
                        mode,
                        filter: &filter,
                        tracked: tracked.as_ref(),
                    },
                )?
            };
            commit_ime_ops_in_store(
                store,
                &ImeCommitOps {
                    story: &story,
                    part_id: &part_id,
                    paragraph_id: para_id,
                    insert_off,
                    text: &commit_text,
                    pending: pending.as_deref(),
                    pending_opentype: pending_ot.as_ref(),
                    pending_variations: pending_vars.as_deref(),
                    tracked: tracked.as_ref(),
                },
            )?;
            let next_final = insert_off + commit_u16;
            let mark = SelectionMark {
                paragraph_id: para_id,
                start: next_final,
                end: next_final,
            };
            Ok(((para_id, next_final, mark), None))
        });
        let (target_para, next_final_off, post_mark) = match commit_res {
            Ok(ok) => ok,
            Err(err) => {
                self.pending_run_props = entry.pending_run_props;
                self.pending_run_opentype = entry.pending_run_opentype;
                self.pending_run_variations = entry.pending_run_variations;
                if self.store.revision() != rev_before_cancel {
                    self.refresh_summary_and_layout(None);
                    self.restore_dirty_after_rollback(entry.public.was_dirty_before);
                }
                return Err(err);
            }
        };

        self.clear_pending_run_formatting();
        let next_proj = self.final_to_projected_offset(&story, target_para, next_final_off);
        self.selection.collapse_to(CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: target_para,
            utf16_offset: next_proj,
        });
        let rev_after_commit = self.store.revision();
        if rev_after_commit == rev_before_commit {
            if rev_after_commit != rev_before_cancel {
                self.restore_dirty_after_rollback(entry.public.was_dirty_before);
            }
            return Ok(None);
        }
        Ok(Some(build_ime_model_change(ImeModelChangeSpec {
            from_revision: rev_before_commit,
            to_revision: rev_after_commit,
            story,
            part_id,
            paragraph_id: target_para,
            selection: Some(post_mark),
            multi_para,
        })))
    }

    /// Cancels the active IME composition, rolling back preedit edits and restoring selection.
    pub fn cancel_ime_composition(&mut self) -> Result<(), CommandError> {
        let Some(entry) = self.ime.take_entry() else {
            return Ok(());
        };
        if !self.store.is_composing(&entry.public.story) {
            return Ok(());
        }
        let rev_before = self.store.revision();
        self.store.cancel_composition(entry.public.story)?;
        self.selection = entry.public.selection_before;
        self.pending_run_props = entry.pending_run_props;
        self.pending_run_opentype = entry.pending_run_opentype;
        self.pending_run_variations = entry.pending_run_variations;
        if self.store.revision() != rev_before {
            self.refresh_summary_and_layout(None);
            self.restore_dirty_after_rollback(entry.public.was_dirty_before);
        }
        Ok(())
    }

    pub(super) fn restore_dirty_after_rollback(&mut self, was_dirty_before: bool) {
        if !was_dirty_before {
            self.lifecycle.dirty = false;
            self.lifecycle.saved_revision = self.store.revision();
            if let Some(handle) = &self.recovery {
                let _ = handle.mark_saved_and_clear(&self.document_id);
            }
        } else {
            self.lifecycle.dirty = true;
            self.notify_recovery_if_dirty();
        }
    }

    /// Moves the selection caret inside the active story using `unit`, `direction`, and `extend`.
    pub fn move_caret(
        &mut self,
        unit: CaretMoveUnit,
        direction: CaretDirection,
        extend: bool,
    ) -> Result<(), CommandError> {
        if unit == CaretMoveUnit::Line
            && matches!(direction, CaretDirection::Up | CaretDirection::Down)
        {
            let _ = self.ensure_layout()?;
        }
        let story = self.selection.story().clone();
        let layout_opt = self.cached_layout().cloned();
        let story_store = self.store.story_store(story)?;
        let part_id = story_store.target_part_id().clone();
        let pkg = story_store.package();
        let part = pkg
            .part(&part_id)
            .ok_or_else(|| CommandError::BadRequest(format!("missing story part `{part_id}`")))?;
        let index = story_store.index();
        let mode = self.markup_mode;
        let filter = self.markup_filter.clone();
        self.selection.move_caret_for_mode(
            CaretMoveContext {
                part,
                index,
                layout: layout_opt.as_deref(),
                package: Some(pkg),
            },
            unit,
            direction,
            extend,
            mode,
            &filter,
        )?;
        self.clear_pending_run_formatting();
        Ok(())
    }

    /// Switches the active story to `story` and collapses the selection to its first paragraph start.
    pub fn set_story_and_collapse(&mut self, story: StoryScope) -> Result<(), CommandError> {
        let story_store = self.store.story_store(story.clone())?;
        let part_id = story_store.target_part_id().clone();
        let first_para = story_store
            .index()
            .paragraphs()
            .first()
            .copied()
            .unwrap_or(NodeId(0));
        self.selection = DocumentSelection::collapsed(
            story.clone(),
            CaretPosition {
                part_id,
                paragraph_id: first_para,
                utf16_offset: 0,
            },
        );
        if !matches!(story, StoryScope::HeaderFooter { .. }) {
            self.hf_context = None;
        }
        self.clear_pending_run_formatting();
        Ok(())
    }

    /// Returns the active [`DocumentSelection`].
    #[must_use]
    pub const fn selection(&self) -> &DocumentSelection {
        &self.selection
    }

    /// Returns the explicit `(section_index, kind, hf_type)` hint when editing a Header/Footer story.
    #[must_use]
    pub const fn active_hf_context(&self) -> Option<(usize, HeaderFooterKind, HeaderFooterType)> {
        if matches!(self.selection.story(), StoryScope::HeaderFooter { .. }) {
            self.hf_context
        } else {
            None
        }
    }

    /// Updates the explicit `(section_index, kind, hf_type)` hint for Header/Footer navigation.
    pub fn set_active_hf_context(
        &mut self,
        ctx: Option<(usize, HeaderFooterKind, HeaderFooterType)>,
    ) {
        self.hf_context = ctx;
    }

    /// Replaces the active selection after normalizing endpoints against the target story part.
    pub fn set_selection(&mut self, mut selection: DocumentSelection) -> Result<(), CommandError> {
        let story_scope = selection.story().clone();
        let story_store = self.store.story_store(story_scope)?;
        let part = story_store
            .package()
            .part(story_store.target_part_id())
            .ok_or_else(|| {
                CommandError::BadRequest(format!(
                    "missing story part `{}`",
                    story_store.target_part_id()
                ))
            })?;
        selection.normalize_in_part_for_mode(
            part,
            story_store.index(),
            self.markup_mode,
            &self.markup_filter,
        );
        if !matches!(selection.story(), StoryScope::HeaderFooter { .. }) {
            self.hf_context = None;
        }
        self.selection = selection;
        self.clear_pending_run_formatting();
        Ok(())
    }

    /// Returns normalized selection endpoints ordered `start <= end` using the active story's index.
    #[must_use]
    pub fn ordered_selection(&self) -> OrderedSelection {
        if let Some(story_store) = self.store.open_story(self.selection.story()) {
            self.selection.ordered_range_in_part(story_store.index())
        } else {
            self.selection.ordered_range()
        }
    }

    /// Returns an immutable reference to the underlying [`TreePackageStore`].
    #[must_use]
    pub const fn store(&self) -> &TreePackageStore {
        &self.store
    }

    /// Returns a mutable reference to [`TreePackageStore`], marking cached layout stale.
    pub fn store_mut(&mut self) -> &mut TreePackageStore {
        self.layout = None;
        self.layout_dirty = true;
        self.pending_layout_change = None;
        self.cached_cascade = OnceLock::new();
        &mut self.store
    }

    /// Returns the synchronized [`OoxmlPackage`].
    #[must_use]
    pub const fn package(&self) -> &OoxmlPackage {
        self.store.package()
    }

    /// Returns a reference to the [`FontRegistry`].
    #[must_use]
    pub fn fonts(&self) -> &FontRegistry {
        &self.fonts
    }

    /// Returns a shared handle to the [`FontRegistry`].
    #[must_use]
    pub const fn fonts_arc(&self) -> &Arc<FontRegistry> {
        &self.fonts
    }

    /// Returns the session's [`ShapedTextMeasurer`].
    #[must_use]
    pub const fn measurer(&self) -> &ShapedTextMeasurer {
        &self.measurer
    }

    /// Returns an immutable reference to the [`ProofEngine`].
    #[must_use]
    pub const fn proof(&self) -> &ProofEngine {
        &self.proof
    }

    /// Returns a mutable reference to [`ProofEngine`] and marks layout dirty for re-proofing.
    pub fn proof_mut(&mut self) -> &mut ProofEngine {
        self.invalidate_layout();
        &mut self.proof
    }

    /// Returns the active proofing rule configuration.
    #[must_use]
    pub const fn proof_rule_config(&self) -> &ProofRuleConfig {
        self.proof.rule_config()
    }

    /// Returns the active optional LanguageTool configuration.
    #[must_use]
    pub const fn languagetool_config(&self) -> &LanguageToolConfig {
        self.proof.languagetool_config()
    }

    /// Returns the session's [`FormatRegistry`].
    #[must_use]
    pub fn format_registry(&self) -> &FormatRegistry {
        &self.format_registry
    }

    /// Returns the session's active [`SecurityProviders`].
    #[must_use]
    pub fn security_providers(&self) -> &SecurityProviders {
        &self.security_providers
    }

    /// Returns mutable access to the session's active [`SecurityProviders`].
    pub fn security_providers_mut(&mut self) -> &mut SecurityProviders {
        &mut self.security_providers
    }

    /// Replaces the session's active [`SecurityProviders`].
    pub fn set_security_providers(&mut self, providers: SecurityProviders) {
        self.security_providers = providers;
        self.sync_store_signature_provider();
    }

    pub(super) fn sync_store_signature_provider(&mut self) {
        let needs_sync = self
            .store
            .signature_provider_arc()
            .is_none_or(|cur| !Arc::ptr_eq(cur, &self.security_providers.signature));
        if needs_sync {
            self.store
                .set_signature_provider(Some(Arc::clone(&self.security_providers.signature)));
        }
    }

    /// Returns `true` when the active package contains OPC digital signatures (`_xmlsignatures/*`).
    #[must_use]
    pub fn has_digital_signatures(&self) -> bool {
        self.store.package().has_digital_signatures()
    }

    /// Lists OPC digital signature parts (`_xmlsignatures/*`) in the active package.
    #[must_use]
    pub fn list_digital_signature_parts(&self) -> Vec<PartId> {
        self.store.package().list_digital_signature_parts()
    }

    pub(super) fn is_dirty_for_save(&self) -> bool {
        self.lifecycle.dirty || self.store.revision() != self.lifecycle.saved_revision
    }

    /// Returns `true` when saving the current modified document without re-signing will invalidate
    /// existing OPC digital signatures.
    #[must_use]
    pub fn will_save_invalidate_signatures(&self) -> bool {
        self.is_dirty_for_save() && self.store.package().has_digital_signatures()
    }

    /// Returns a clear user-facing warning if saving the modified document without re-signing will
    /// invalidate existing digital signatures.
    #[must_use]
    pub fn signature_invalidation_warning(&self) -> Option<String> {
        self.will_save_invalidate_signatures().then(|| {
            "Saving edits to a digitally signed document without re-signing will invalidate existing digital signatures. Use Save As without signatures to remove them.".to_owned()
        })
    }

    /// Returns the most recent signature invalidation warning emitted during `save_*`, if any.
    #[must_use]
    pub fn last_signature_warning(&self) -> Option<&str> {
        self.last_signature_warning.as_deref()
    }

    /// Verifies `credential` against `<w:documentProtection>` using the active
    /// [`SecurityProviders::password_verifier`].
    pub fn verify_protection_password(
        &self,
        credential: &SecretCredential,
    ) -> Result<bool, CommandError> {
        rocx_store::verify_document_protection_password(
            self.store.package(),
            credential,
            Some(self.security_providers.password_verifier()),
        )
        .map_err(CommandError::Engine)
    }

    /// Returns a shared handle to the session's [`SandboxedDocumentLoader`].
    #[must_use]
    pub fn sandbox_loader(&self) -> &Arc<SandboxedDocumentLoader> {
        &self.sandbox_loader
    }

    /// Replaces the session's shared [`SandboxedDocumentLoader`].
    pub fn set_sandbox_loader(&mut self, loader: Arc<SandboxedDocumentLoader>) {
        self.sandbox_loader = loader;
    }

    /// Populates `opts` with any worker-verified pre-decoded media cache and strict sandbox mode.
    pub fn apply_sandbox_media_to_paint_options(&self, opts: &mut PaintOptions) {
        opts.predecoded_media = self.predecoded_media.clone();
        opts.strict_predecoded_media = self.strict_sandbox_media;
    }

    pub(crate) fn install_sandboxed_media_and_fonts(
        &mut self,
        predecoded: Arc<PredecodedMediaCache>,
        preprobed: Arc<MediaProbeMap>,
        embedded_fonts: &std::collections::BTreeMap<PartId, rocx_sandbox::ValidatedEmbeddedFont>,
    ) {
        self.predecoded_media = Some(predecoded);
        self.preprobed_media = Some(preprobed);
        self.strict_sandbox_media = true;
        if !embedded_fonts.is_empty() {
            let mut next_fonts = self.fonts.clone_sharing_system_fonts();
            for font in embedded_fonts.values() {
                let _ = next_fonts.register_font_bytes(
                    font.family_name.as_deref(),
                    font.sfnt_bytes.clone(),
                    0,
                );
            }
            self.fonts = Arc::new(next_fonts);
            self.measurer = ShapedTextMeasurer::new(Arc::clone(&self.fonts));
        }
    }
}
