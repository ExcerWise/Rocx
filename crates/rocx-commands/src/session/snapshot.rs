use std::path::{Path, PathBuf};

use rocx_contracts::SecretCredential;

use super::{
    Arc, BTreeMap, BTreeSet, CaretPosition, CommandError, DocumentSelection, DocumentViewMode,
    EditorSession, FormatId, GridConfig, MediaProbeMap, ModelChange, NodeId, NodeKind, OnceLock,
    OoxmlElement, OoxmlNode, OrderedSelection, PageSpreadMode, ParagraphOffsetMap, PartId,
    PredecodedMediaCache, PrintPreviewGrid, ResourceLimits, RevisionInventory, SelectionMark,
    SessionSnapshot, SplitViewMode, StoreRejection, StoryScope, TrackedDeleteView, TreeDocOp,
    UiScale, UiThemePreference, WordCountMethod, block_del_context_indexed,
    build_selection_delete_ops_in_store, build_sibling_backup_path, caret_at,
    compute_package_text_summary_with_method, delete_non_collapsed_in_store, find_element_in_part,
    find_element_indexed, find_element_with_index, is_identity_projection_mode,
    is_potential_media_part, is_svg_media_payload, list_comments, merge_model_changes,
    part_name_key, predecode_and_probe_media, project_paragraph_text_in_context,
    quantize_viewport_width_pt, read_sandboxed_regular_file, remove_media_key_variants, story_part,
    validate_split_ratio, validate_zoom, write_atomic_bytes,
};

impl EditorSession {
    /// Returns the quantized canvas viewport width in points (`240..=4096`), if set.
    #[must_use]
    pub const fn viewport_width_pt(&self) -> Option<u32> {
        self.viewport_width_pt
    }

    /// Updates the quantized viewport width in points (`240..=4096`) and invalidates `WebLayout`.
    pub fn set_viewport_width_pt(&mut self, width_pt: Option<f64>) {
        let quantized = quantize_viewport_width_pt(width_pt);
        if self.viewport_width_pt == quantized {
            return;
        }
        self.viewport_width_pt = quantized;
        if self.view_mode == DocumentViewMode::WebLayout {
            self.invalidate_layout();
            self.pending_layout_change = None;
        }
    }

    /// Returns the active [`PageSpreadMode`].
    #[must_use]
    pub const fn page_spread_mode(&self) -> PageSpreadMode {
        self.page_spread_mode
    }

    /// Switches the active [`PageSpreadMode`].
    pub fn set_page_spread_mode(&mut self, mode: PageSpreadMode) {
        self.page_spread_mode = mode;
    }

    /// Returns `true` when page header/footer whitespace hiding is enabled.
    #[must_use]
    pub const fn hide_whitespace(&self) -> bool {
        self.hide_whitespace
    }

    /// Updates page header/footer whitespace hiding.
    pub fn set_hide_whitespace(&mut self, hide: bool) {
        self.hide_whitespace = hide;
    }

    /// Returns `true` when full-screen mode is active.
    #[must_use]
    pub const fn full_screen(&self) -> bool {
        self.full_screen
    }

    /// Updates full-screen mode state.
    pub fn set_full_screen(&mut self, full_screen: bool) {
        self.full_screen = full_screen;
    }

    /// Returns `true` when any split-pane view is active.
    #[must_use]
    pub const fn split_view(&self) -> bool {
        self.split_view_mode.is_active()
    }

    /// Returns the active [`SplitViewMode`].
    #[must_use]
    pub const fn split_view_mode(&self) -> SplitViewMode {
        self.split_view_mode
    }

    /// Updates split-pane view state (`true` activates [`SplitViewMode::TopBottom`]).
    pub fn set_split_view(&mut self, split: bool) {
        self.split_view_mode = if split {
            SplitViewMode::TopBottom
        } else {
            SplitViewMode::None
        };
    }

    /// Switches the active [`SplitViewMode`].
    pub fn set_split_view_mode(&mut self, mode: SplitViewMode) {
        self.split_view_mode = mode;
    }

    /// Returns the split-pane ratio (`0.20..=0.80`).
    #[must_use]
    pub const fn split_view_ratio(&self) -> f64 {
        self.split_view_ratio
    }

    /// Validates and clamps the split-pane ratio (`0.20..=0.80`).
    pub fn set_split_view_ratio(&mut self, ratio: f64) -> Result<f64, CommandError> {
        let clamped = validate_split_ratio(ratio)?;
        self.split_view_ratio = clamped;
        Ok(clamped)
    }

    /// Returns the active [`PrintPreviewGrid`].
    #[must_use]
    pub const fn print_preview_grid(&self) -> PrintPreviewGrid {
        self.print_preview_grid
    }

    /// Switches the active [`PrintPreviewGrid`].
    pub fn set_print_preview_grid(&mut self, grid: PrintPreviewGrid) {
        self.print_preview_grid = grid;
    }

    /// Returns the active [`UiThemePreference`].
    #[must_use]
    pub const fn ui_theme_preference(&self) -> UiThemePreference {
        self.ui_theme_preference
    }

    /// Switches the active [`UiThemePreference`].
    pub fn set_ui_theme_preference(&mut self, pref: UiThemePreference) {
        self.ui_theme_preference = pref;
    }

    /// Returns the active default [`WordCountMethod`] for this session.
    #[must_use]
    pub const fn word_count_method(&self) -> WordCountMethod {
        self.word_count_method
    }

    /// Switches the session default [`WordCountMethod`] and refreshes cached body word totals.
    pub fn set_word_count_method(&mut self, method: WordCountMethod) {
        if self.word_count_method == method {
            return;
        }
        self.word_count_method = method;
        self.text_summary =
            compute_package_text_summary_with_method(self.store.package(), self.word_count_method);
        self.text_summary_rev = self.store.revision();
    }

    /// Returns the non-secret Zotero integration configuration for this session.
    #[must_use]
    pub const fn zotero_config(&self) -> &rocx_contracts::ZoteroConfig {
        &self.zotero_config
    }

    /// Replaces the non-secret Zotero integration configuration for this session.
    pub fn set_zotero_config(&mut self, config: rocx_contracts::ZoteroConfig) {
        self.zotero_config = config;
    }

    /// Returns the optional zeroizing Zotero Web API key for this session.
    #[must_use]
    pub const fn zotero_api_key(&self) -> Option<&SecretCredential> {
        self.zotero_api_key.as_ref()
    }

    /// Replaces or clears the optional Zotero Web API key for this session.
    pub fn set_zotero_api_key(&mut self, key: Option<SecretCredential>) {
        self.zotero_api_key = key;
    }

    /// Returns the optional profile directory holding cached CSL styles (`<profile>/csl/`).
    #[must_use]
    pub fn zotero_profile_dir(&self) -> Option<&Path> {
        self.zotero_profile_dir.as_deref()
    }

    /// Updates the optional profile directory holding cached CSL styles (`<profile>/csl/`).
    pub fn set_zotero_profile_dir(&mut self, dir: Option<PathBuf>) {
        self.zotero_profile_dir = dir;
    }
    /// Returns `true` when dark-canvas rendering is enabled.
    #[must_use]
    pub const fn dark_canvas(&self) -> bool {
        self.dark_canvas
    }

    /// Updates dark-canvas rendering preference.
    pub fn set_dark_canvas(&mut self, enabled: bool) {
        self.dark_canvas = enabled;
    }

    /// Returns `true` when page gridlines overlay is visible.
    #[must_use]
    pub const fn show_gridlines(&self) -> bool {
        self.show_gridlines
    }

    /// Updates page gridlines overlay visibility.
    pub fn set_show_gridlines(&mut self, show: bool) {
        self.show_gridlines = show;
    }

    /// Returns `true` when object drag/resize snaps to the page grid.
    #[must_use]
    pub const fn snap_to_grid(&self) -> bool {
        self.snap_to_grid
    }

    /// Updates snap-to-grid mode.
    pub fn set_snap_to_grid(&mut self, snap: bool) {
        self.snap_to_grid = snap;
    }

    /// Returns `true` when baseline grid overlay is visible.
    #[must_use]
    pub const fn show_baseline_grid(&self) -> bool {
        self.show_baseline_grid
    }

    /// Updates baseline grid overlay visibility.
    pub fn set_show_baseline_grid(&mut self, show: bool) {
        self.show_baseline_grid = show;
    }

    /// Returns `true` when page/table boundaries overlay is visible.
    #[must_use]
    pub const fn show_boundaries(&self) -> bool {
        self.show_boundaries
    }

    /// Updates page/table boundaries overlay visibility.
    pub fn set_show_boundaries(&mut self, show: bool) {
        self.show_boundaries = show;
    }

    /// Returns the active [`GridConfig`].
    #[must_use]
    pub const fn grid_config(&self) -> GridConfig {
        self.grid_config
    }

    /// Validates and updates the active [`GridConfig`].
    pub fn set_grid_config(&mut self, config: GridConfig) -> Result<GridConfig, CommandError> {
        let validated = GridConfig::new(config.grid_spacing_pt, config.baseline_step_pt)
            .map_err(|e| CommandError::BadRequest(e.to_string()))?;
        self.grid_config = validated;
        Ok(validated)
    }

    /// Returns the independent UI chrome scale multiplier (`0.75..=2.00`).
    #[must_use]
    pub const fn ui_scale(&self) -> UiScale {
        self.ui_scale
    }

    /// Validates and updates the independent UI chrome scale multiplier.
    pub fn set_ui_scale(&mut self, scale: UiScale) -> Result<UiScale, CommandError> {
        let validated =
            UiScale::new(scale.factor()).map_err(|e| CommandError::BadRequest(e.to_string()))?;
        self.ui_scale = validated;
        Ok(validated)
    }

    /// Returns `true` when Style Spotlight margin overlay is active.
    #[must_use]
    pub const fn show_style_spotlight(&self) -> bool {
        self.show_style_spotlight
    }

    /// Updates Style Spotlight margin overlay visibility.
    pub fn set_show_style_spotlight(&mut self, show: bool) {
        self.show_style_spotlight = show;
    }

    /// Returns `true` when Language Tags overlay is active.
    #[must_use]
    pub const fn show_language_tags(&self) -> bool {
        self.show_language_tags
    }

    /// Updates Language Tags overlay visibility.
    pub fn set_show_language_tags(&mut self, show: bool) {
        self.show_language_tags = show;
    }

    /// Returns all document-specific style keyboard shortcuts read from `word/customizations.xml`.
    #[must_use]
    pub fn style_shortcuts(&self) -> Vec<(String, crate::keymap::ShortcutKeyChord)> {
        rocx_store::read_style_shortcuts(self.store.package())
            .into_iter()
            .filter_map(|b| {
                crate::keymap::word_kcm_to_chord(b.kcm_primary).map(|chord| (b.style_id, chord))
            })
            .collect()
    }

    /// Looks up a document-specific style shortcut matching `chord` on `platform`.
    #[must_use]
    pub fn lookup_style_shortcut(
        &self,
        chord: &crate::keymap::ShortcutKeyChord,
        platform: crate::keymap::KeyPlatform,
    ) -> Option<String> {
        let target = chord.normalized(platform);
        self.style_shortcuts()
            .into_iter()
            .find(|(_, c)| c.normalized(platform) == target)
            .map(|(style_id, _)| style_id)
    }

    /// Returns `true` when Content Control / Form Design Mode is active.
    #[must_use]
    pub const fn form_design_mode(&self) -> bool {
        self.form_design_mode
    }

    /// Updates Content Control / Form Design Mode state.
    pub fn set_form_design_mode(&mut self, enabled: bool) {
        self.form_design_mode = enabled;
    }

    /// Returns `true` when the Modern Ribbon command strip is collapsed.
    #[must_use]
    pub const fn ribbon_collapsed(&self) -> bool {
        self.ribbon_collapsed
    }

    /// Updates Modern Ribbon collapsed strip state.
    pub fn set_ribbon_collapsed(&mut self, collapsed: bool) {
        self.ribbon_collapsed = collapsed;
    }

    /// Returns the viewport zoom multiplier.
    #[must_use]
    pub const fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Validates and updates the viewport zoom multiplier (`0.20..=6.0`).
    pub fn set_zoom(&mut self, zoom: f64) -> Result<(), CommandError> {
        self.zoom = validate_zoom(zoom)?;
        Ok(())
    }

    /// Returns configured resource limits.
    #[must_use]
    pub const fn resource_limits(&self) -> &ResourceLimits {
        &self.resource_limits
    }

    /// Returns a read-only UI snapshot reflecting revision, dirty/save-as, layout, word/char, and undo/redo state.
    #[must_use]
    pub fn snapshot(&self) -> SessionSnapshot {
        let rev = self.store.revision();
        let summary = if self.text_summary_rev == rev {
            self.text_summary
        } else {
            compute_package_text_summary_with_method(self.store.package(), self.word_count_method)
        };
        let active_layout = self.cached_layout();
        let page_count = active_layout.map_or(0, |l| l.total_pages());
        let current_page_index =
            active_layout.and_then(|l| caret_at(l, &self.selection.focus()).map(|c| c.page_index));

        SessionSnapshot {
            document_id: self.document_id.as_str().to_owned(),
            revision: rev,
            dirty: self.lifecycle.dirty || rev != self.lifecycle.saved_revision,
            requires_save_as: self.lifecycle.requires_save_as(),
            source_path: self.lifecycle.source_path.clone(),
            opened_format_id: self.lifecycle.opened_format.as_str().to_owned(),
            lossy_source: self.lifecycle.lossy_source,
            zoom: self.zoom,
            chrome_mode: self.chrome_mode,
            view_mode: self.view_mode,
            page_spread_mode: self.page_spread_mode,
            hide_whitespace: self.hide_whitespace,
            full_screen: self.full_screen,
            split_view: self.split_view_mode.is_active(),
            split_view_mode: self.split_view_mode,
            split_view_ratio: self.split_view_ratio,
            print_preview_grid: self.print_preview_grid,
            ui_theme_preference: self.ui_theme_preference,
            dark_canvas: self.dark_canvas,
            show_gridlines: self.show_gridlines,
            snap_to_grid: self.snap_to_grid,
            show_baseline_grid: self.show_baseline_grid,
            show_boundaries: self.show_boundaries,
            grid_config: self.grid_config,
            ui_scale: self.ui_scale,
            show_style_spotlight: self.show_style_spotlight,
            show_language_tags: self.show_language_tags,
            form_design_mode: self.form_design_mode,
            ribbon_collapsed: self.ribbon_collapsed,
            locale: self.locale,
            direction: self.direction(),
            selection: self.selection.clone(),
            is_composing: self
                .ime
                .active()
                .is_some_and(|a| self.store.is_composing(&a.story)),
            format_painter_active: self.format_painter.active,
            page_count,
            current_page_index,
            word_count: summary.word_count,
            word_count_method: self.word_count_method,
            char_count: summary.char_count,
            char_count_no_spaces: summary.char_count_no_spaces,
            can_undo: self.store.can_undo(),
            can_redo: self.store.can_redo(),
            track_revisions: self.is_tracked_authoring(),
            markup_mode: self.markup_mode,
            active_change_id: self.active_change_id,
            active_comment_id: self.active_comment_id.clone(),
            editor_mode: self.editor_mode(),
            reviewing_pane_open: self.reviewing_pane_open,
            comments_pane_open: self.comments_pane_open,
            version_history_pane_open: self.version_history_pane_open,
            redaction_pane_open: self.redaction_pane_open,
        }
    }

    pub(super) fn record_committed_change(&mut self, change: &ModelChange) {
        if change.from_revision == change.to_revision && change.touched_parts.is_empty() {
            return;
        }
        self.sync_sandbox_media_for_touched_parts(&change.touched_parts);
        self.invalidate_cascade_if_stale();
        if self.mail_merge.dataset.is_some() {
            self.refresh_mail_merge_preview_cache();
        }
        self.refresh_summary_and_layout(Some(change.clone()));
        let rev = self.store.revision();
        self.lifecycle.dirty = rev != self.lifecycle.saved_revision;
        if self.lifecycle.dirty {
            self.notify_recovery_if_dirty();
        }
    }

    pub(super) fn sync_missing_sandbox_media(&mut self) {
        if !self.strict_sandbox_media
            && self.predecoded_media.is_none()
            && self.preprobed_media.is_none()
        {
            return;
        }
        let media_ids: Vec<PartId> = self
            .store
            .package()
            .raw_parts()
            .keys()
            .filter(|pid| is_potential_media_part(pid, self.store.package()))
            .cloned()
            .collect();
        let active_keys: BTreeSet<String> = media_ids
            .iter()
            .map(|pid| part_name_key(pid.as_str()))
            .collect();
        if let Some(cache) = self.predecoded_media.as_mut() {
            let map = Arc::make_mut(cache);
            let stale: Vec<PartId> = map
                .keys()
                .filter(|k| !active_keys.contains(&part_name_key(k.as_str())))
                .cloned()
                .collect();
            for k in stale {
                map.remove(&k);
            }
        }
        if let Some(cache) = self.preprobed_media.as_mut() {
            let map = Arc::make_mut(cache);
            let stale: Vec<PartId> = map
                .keys()
                .filter(|k| !active_keys.contains(&part_name_key(k.as_str())))
                .cloned()
                .collect();
            for k in stale {
                map.remove(&k);
            }
        }
        for part_id in media_ids {
            let key = part_name_key(part_id.as_str());
            let already_decoded = self
                .predecoded_media
                .as_ref()
                .is_some_and(|m| m.keys().any(|k| part_name_key(k.as_str()) == key));
            if !already_decoded {
                self.sync_single_sandbox_media_part(&part_id);
            }
        }
    }

    pub(super) fn sync_sandbox_media_for_touched_parts(&mut self, touched_parts: &[PartId]) {
        if touched_parts.is_empty()
            || (!self.strict_sandbox_media
                && self.predecoded_media.is_none()
                && self.preprobed_media.is_none())
        {
            return;
        }
        for part_id in touched_parts {
            if is_potential_media_part(part_id, self.store.package()) {
                self.sync_single_sandbox_media_part(part_id);
            }
        }
    }

    pub(super) fn sync_single_sandbox_media_part(&mut self, part_id: &PartId) {
        let key = part_name_key(part_id.as_str());
        let Some(bytes) = self.store.package().raw_part(part_id) else {
            if let Some(cache) = self.predecoded_media.as_mut() {
                remove_media_key_variants(Arc::make_mut(cache), &key);
            }
            if let Some(cache) = self.preprobed_media.as_mut() {
                remove_media_key_variants(Arc::make_mut(cache), &key);
            }
            return;
        };
        let is_svg = is_svg_media_payload(part_id, self.store.package(), bytes);
        let (decoded_entry, probed_entry) = predecode_and_probe_media(bytes, is_svg);
        if let Some(entry) = decoded_entry {
            let cache = self
                .predecoded_media
                .get_or_insert_with(|| Arc::new(PredecodedMediaCache::new()));
            let map = Arc::make_mut(cache);
            remove_media_key_variants(map, &key);
            map.insert(part_id.clone(), entry);
        }
        if let Some(info) = probed_entry {
            let cache = self
                .preprobed_media
                .get_or_insert_with(|| Arc::new(MediaProbeMap::new()));
            let map = Arc::make_mut(cache);
            remove_media_key_variants(map, &key);
            map.insert(part_id.clone(), info);
        }
    }

    /// Looks up `id` in `story`, using `PartIndex` path navigation when `story` is open.
    #[must_use]
    pub fn find_story_element(&self, story: &StoryScope, id: NodeId) -> Option<&OoxmlElement> {
        let part = story_part(self.store.package(), story)?;
        if let Some(open) = self.store.open_story(story)
            && let Some(found) = find_element_indexed(part, open.index(), id)
        {
            return Some(found.as_ref());
        }
        find_element_in_part(part, id)
    }

    /// Looks up `id` in `part_id`, using `PartIndex` when `part_id` corresponds to an open story.
    #[must_use]
    pub fn find_part_element(&self, part_id: &PartId, id: NodeId) -> Option<&OoxmlElement> {
        let pkg = self.store.package();
        let part = pkg.part(part_id)?;
        if part_id == pkg.main_part_id() {
            return find_element_indexed(part, self.store.body().index(), id)
                .map(Arc::as_ref)
                .or_else(|| find_element_in_part(part, id));
        }
        let active_story = self.selection.story();
        if let Some((active_pid, _)) = crate::commands::story_part_and_id(pkg, active_story)
            && &active_pid == part_id
            && let Some(open) = self.store.open_story(active_story)
            && let Some(found) = find_element_indexed(part, open.index(), id)
        {
            return Some(found.as_ref());
        }
        find_element_in_part(part, id)
    }

    /// Returns `true` if `story` exists and contains at least one paragraph (`w:p`).
    #[must_use]
    pub fn story_has_any_paragraph(&self, story: &StoryScope) -> bool {
        if let Some(open) = self.store.open_story(story) {
            return !open.index().paragraphs().is_empty();
        }
        fn has_para(elem: &OoxmlElement) -> bool {
            elem.kind == NodeKind::Paragraph
                || elem
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|ce| has_para(ce))
        }
        story_part(self.store.package(), story).is_some_and(|part| has_para(&part.root))
    }

    pub(crate) fn cached_revision_inventory(&self) -> Result<Arc<RevisionInventory>, CommandError> {
        let rev = self.store.revision();
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            if let Some(inv) = &qc.revision_inventory {
                return Ok(Arc::clone(inv));
            }
        }
        let inv = Arc::new(RevisionInventory::scan(self.store.package())?);
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            qc.revision_inventory = Some(Arc::clone(&inv));
        }
        Ok(inv)
    }

    pub(crate) fn cached_has_comments(&self) -> bool {
        let rev = self.store.revision();
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            if let Some(has) = qc.has_comments {
                return has;
            }
        }
        let has = !list_comments(self.store.package()).is_empty();
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            qc.has_comments = Some(has);
        }
        has
    }

    pub(crate) fn cached_has_any_picture_drawing(&self) -> bool {
        let rev = self.store.revision();
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            if let Some(has) = qc.has_any_picture_drawing {
                return has;
            }
        }
        let has = crate::commands::structure::package_has_any_picture_drawing(self.store.package());
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            qc.has_any_picture_drawing = Some(has);
        }
        has
    }

    pub(crate) fn cached_style_heading_fallbacks(&self) -> Arc<BTreeMap<String, u8>> {
        let rev = self.store.revision();
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            if let Some(map) = &qc.style_heading_fallbacks {
                return Arc::clone(map);
            }
        }
        let map = Arc::new(crate::commands::outline::build_style_heading_fallbacks(
            self.store.package(),
        ));
        if let Ok(mut qc) = self.query_cache.lock() {
            qc.sync_revision(rev);
            qc.style_heading_fallbacks = Some(Arc::clone(&map));
        }
        map
    }

    pub(super) fn refresh_summary_and_layout(&mut self, change: Option<ModelChange>) {
        let rev = self.store.revision();
        self.text_summary =
            compute_package_text_summary_with_method(self.store.package(), self.word_count_method);
        self.text_summary_rev = rev;
        self.layout = None;
        self.layout_dirty = true;
        if let Some(mc) = change {
            self.pending_layout_change =
                Some(merge_model_changes(self.pending_layout_change.take(), mc));
        } else {
            self.pending_layout_change = None;
            self.cached_cascade = OnceLock::new();
        }
    }

    pub(super) fn finalize_original_backup_after_save(
        &mut self,
        saved_bytes: Vec<u8>,
        saved_fmt: FormatId,
    ) {
        if let Some(backup_path) = self.sibling_original_backup.take() {
            let _ = std::fs::remove_file(backup_path);
        }
        self.original_preserved_for_edit = false;
        if self.lifecycle.source_path.is_some() {
            self.original_source_bytes = Some((saved_bytes, saved_fmt));
        } else {
            self.original_source_bytes = None;
        }
    }

    pub(super) fn ensure_original_backup_on_edit(&mut self) {
        if self.original_preserved_for_edit {
            return;
        }
        let Some(source_path) = self.lifecycle.source_path.clone() else {
            return;
        };
        if self.original_source_bytes.is_none()
            && let Ok((_resolved, bytes)) = read_sandboxed_regular_file(
                &self.sandbox,
                &source_path,
                self.resource_limits.max_package_bytes,
            )
        {
            self.original_source_bytes = Some((bytes, self.lifecycle.opened_format.clone()));
        }
        let Some((ref orig_bytes, ref orig_fmt)) = self.original_source_bytes else {
            return;
        };

        if let Some(handle) = &self.recovery {
            if handle
                .preserve_original(
                    &self.document_id,
                    orig_bytes,
                    orig_fmt.as_str(),
                    self.lifecycle.display_name.as_deref(),
                )
                .is_ok()
            {
                self.original_preserved_for_edit = true;
            }
            return;
        }

        if let Some(backup_path) = build_sibling_backup_path(&source_path)
            && self.sandbox.resolve_write_path(&backup_path).is_ok()
            && let Ok(written) = write_atomic_bytes(&self.sandbox, &backup_path, orig_bytes)
        {
            self.sibling_original_backup = Some(written);
            self.original_preserved_for_edit = true;
        }
    }

    pub(super) fn notify_recovery_if_dirty(&mut self) {
        if !self.suppress_recovery_notify {
            self.ensure_original_backup_on_edit();
        }
        if !self.suppress_recovery_notify
            && self.lifecycle.allow_autorecover
            && let Some(handle) = &self.recovery
        {
            let _ = handle.notify_dirty(
                &self.document_id,
                self.store.revision(),
                self.store.package(),
            );
        }
    }

    pub(super) fn sync_ime_after_store_mutation(&mut self, mutated_story: Option<&StoryScope>) {
        let Some(active) = self.ime.active() else {
            return;
        };
        if !self.store.is_composing(&active.story) {
            let _ = self.ime.take_entry();
        } else if mutated_story == Some(&active.story) {
            let story = active.story.clone();
            let _ = self.ime.take_entry();
            let _ = self.store.end_composition(story);
        }
    }

    pub(super) fn normalize_selection_in_story(
        &mut self,
        story: &StoryScope,
    ) -> Result<(), CommandError> {
        let story_store = self.store.story_store(story.clone())?;
        let part_id = story_store.target_part_id();
        let part = story_store
            .package()
            .part(part_id)
            .ok_or_else(|| CommandError::BadRequest(format!("missing story part `{part_id}`")))?;
        self.selection.normalize_in_part_for_mode(
            part,
            story_store.index(),
            self.markup_mode,
            &self.markup_filter,
        );
        Ok(())
    }

    pub(super) fn build_selection_delete_ops(
        &mut self,
        story: &StoryScope,
        ordered: &OrderedSelection,
    ) -> Result<Vec<TreeDocOp>, CommandError> {
        build_selection_delete_ops_in_store(
            &mut self.store,
            story,
            ordered,
            self.markup_mode,
            &self.markup_filter,
        )
    }

    pub(crate) fn delete_non_collapsed_for_current_mode(
        &mut self,
        story: &StoryScope,
        ordered: &OrderedSelection,
    ) -> Result<(NodeId, u32), CommandError> {
        if matches!(story, StoryScope::Body) && self.selection_touches_locked_subdoc() {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
        if matches!(story, StoryScope::Body) && self.selection_crosses_subdoc_boundary() {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "cannot delete selection across a subdocument boundary".to_owned(),
            )));
        }
        let mode = self.markup_mode;
        let filter = self.markup_filter.clone();
        let tracked = self.tracked_authoring_config_opt();
        let selection_before = Some(self.final_selection_mark());
        let (target_para, final_off) =
            self.with_atomic_package_undo(story.clone(), selection_before, |store| {
                let view = TrackedDeleteView {
                    mode,
                    filter: &filter,
                    tracked: tracked.as_ref(),
                };
                let (pid, foff) = delete_non_collapsed_in_store(store, story, ordered, view)?;
                let mark = SelectionMark {
                    paragraph_id: pid,
                    start: foff,
                    end: foff,
                };
                Ok(((pid, foff), Some(mark)))
            })?;
        let proj_off = self.final_to_projected_offset(story, target_para, final_off);
        Ok((target_para, proj_off))
    }

    pub(super) fn apply_change_selection(&mut self, change: &ModelChange) {
        let target_story = change.story.clone().unwrap_or(StoryScope::Body);
        if let Some(mark) = change.selection
            && let Some(sel) = self.resolve_selection_mark_in_story(target_story, mark)
        {
            self.selection = sel;
            return;
        }

        let current_story = self.selection.story().clone();
        if self.normalize_selection_in_story(&current_story).is_ok() {
            return;
        }
        let _ = self.set_story_and_collapse(StoryScope::Body);
    }

    pub(super) fn resolve_selection_mark_in_story(
        &mut self,
        target_story: StoryScope,
        mark: SelectionMark,
    ) -> Option<DocumentSelection> {
        let mode = self.markup_mode;
        let filter = &self.markup_filter;
        let story_store = self.store.story_store(target_story.clone()).ok()?;
        let part_id = story_store.target_part_id().clone();
        let part = story_store.package().part(&part_id)?;
        let index = story_store.index();
        index.paragraph_ordinal(mark.paragraph_id)?;
        let (text, s_raw, e_raw) = find_element_with_index(part, index, mark.paragraph_id)
            .map_or_else(
                || {
                    (
                        String::new(),
                        u32::try_from(mark.start).unwrap_or(u32::MAX),
                        u32::try_from(mark.end).unwrap_or(u32::MAX),
                    )
                },
                |para| {
                    let ctx = block_del_context_indexed(part, index, para.id, mode, filter);
                    let proj = project_paragraph_text_in_context(para, mode, filter, ctx);
                    if is_identity_projection_mode(mode) {
                        let (s, e) = if ctx.visible {
                            (
                                u32::try_from(mark.start).unwrap_or(u32::MAX),
                                u32::try_from(mark.end).unwrap_or(u32::MAX),
                            )
                        } else {
                            (0, 0)
                        };
                        return (proj, s, e);
                    }
                    let map = ParagraphOffsetMap::build_with_del_context(para, mode, filter, ctx);
                    let s = u32::try_from(map.final_to_proj(mark.start)).unwrap_or(u32::MAX);
                    let e = u32::try_from(map.final_to_proj(mark.end)).unwrap_or(u32::MAX);
                    (proj, s, e)
                },
            );
        let s = DocumentSelection::snap_to_grapheme(&text, s_raw, false);
        let e = DocumentSelection::snap_to_grapheme(&text, e_raw, false);
        DocumentSelection::new(
            target_story,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: mark.paragraph_id,
                utf16_offset: s,
            },
            CaretPosition {
                part_id,
                paragraph_id: mark.paragraph_id,
                utf16_offset: e,
            },
        )
        .ok()
    }
}
