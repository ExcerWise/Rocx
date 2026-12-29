use super::{
    Arc, BTreeSet, CaretPosition, CaretRect, CommandError, DEFAULT_SPLIT_RATIO, DiscoveryMode,
    DocumentLayout, DocumentLifecycleState, DocumentSelection, DocumentViewMode, EditorSession,
    ExpandedSubdocState, FontRegistry, FormatId, FormatPainterState, FormatRegistry, HitTestResult,
    HitTestScope, ImeCompositionState, ImportResult, IncrementalLayoutCache,
    IncrementalLayoutStats, InitSessionArgs, LayoutOptions, MasterExpansionState, Mutex, NodeId,
    OnceLock, OoxmlPackage, PackageKind, PathBuf, Point, PrintPreviewGrid, ProofEngine,
    SandboxedDocumentLoader, SandboxedImportResult, SelectionRect, SessionConfig,
    SessionMailMergeState, SessionPolicy, SessionQueryCache, ShapedTextMeasurer, SplitViewMode,
    StoryScope, TreePackageStore, VecDeque, caret_at, compute_package_text_summary_with_method,
    extract_display_name, hit_test, is_native_editable_format, layout_document_incremental,
    next_session_document_id, selection_rects, validate_zoom,
};

impl EditorSession {
    /// Creates a blank untitled [`EditorSession`].
    pub fn new_blank(config: SessionConfig) -> Result<Self, CommandError> {
        Self::from_package(OoxmlPackage::new_blank(), None, config)
    }

    /// Creates an [`EditorSession`] around an existing [`OoxmlPackage`].
    pub fn from_package(
        package: OoxmlPackage,
        source_path: Option<PathBuf>,
        config: SessionConfig,
    ) -> Result<Self, CommandError> {
        let opened_format = match package.package_kind() {
            PackageKind::Template => FormatId::Dotx,
            PackageKind::MacroTemplate => FormatId::Dotm,
            PackageKind::Document => FormatId::Docx,
            PackageKind::MacroDocument => FormatId::Docm,
        };
        let display_name = extract_display_name(source_path.as_deref());
        Self::init_internal(InitSessionArgs {
            package,
            source_path,
            original_bytes: None,
            display_name,
            opened_format,
            lossy_source: false,
            import_warnings: Vec::new(),
            config,
        })
    }

    /// Creates an [`EditorSession`] from a [`rocx_io::ImportResult`].
    ///
    /// Lossy formats (`.pdf` and unknown custom codecs) and `.dotx` templates opened as new
    /// documents never bind `source_path` for destructive overwrite, so [`Self::requires_save_as`]
    /// returns `true`. Native formats (`.docx`, `.dotx`, `.md`, `.odt`) bind when `source_path` is set.
    pub fn from_import_result(
        result: ImportResult,
        source_path: Option<PathBuf>,
        config: SessionConfig,
    ) -> Result<Self, CommandError> {
        Self::from_import_result_with_bytes(result, source_path, None, config)
    }

    /// Creates an [`EditorSession`] from a [`SandboxedImportResult`] while retaining `original_bytes`
    /// and enforcing strict pre-decoded sandbox media/font verification.
    pub fn from_sandboxed_import_with_bytes(
        sandboxed: SandboxedImportResult,
        source_path: Option<PathBuf>,
        original_bytes: Option<Vec<u8>>,
        config: SessionConfig,
    ) -> Result<Self, CommandError> {
        let predecoded = Arc::clone(&sandboxed.predecoded_media);
        let preprobed = Arc::clone(&sandboxed.preprobed_media);
        let embedded_fonts = sandboxed.validated_embedded_fonts;
        let mut session = Self::from_import_result_with_bytes(
            sandboxed.import,
            source_path,
            original_bytes,
            config,
        )?;
        session.install_sandboxed_media_and_fonts(predecoded, preprobed, &embedded_fonts);
        Ok(session)
    }

    /// Creates an [`EditorSession`] from a [`rocx_io::ImportResult`] while retaining the untouched
    /// source file `original_bytes` so an original backup copy stays on disk while editing.
    pub fn from_import_result_with_bytes(
        result: ImportResult,
        source_path: Option<PathBuf>,
        original_bytes: Option<Vec<u8>>,
        config: SessionConfig,
    ) -> Result<Self, CommandError> {
        let display_name = extract_display_name(source_path.as_deref());
        let is_native = is_native_editable_format(&result.format);
        let is_lossy = !is_native
            || (result.lossy_source
                && matches!(
                    result.format,
                    FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
                ));
        let is_template_as_new_doc = matches!(result.format, FormatId::Dotx | FormatId::Dotm)
            && result.package.package_kind() == PackageKind::Document;

        let (bound_path, opened_format, lossy_source) = if is_lossy {
            (None, result.format, true)
        } else if is_template_as_new_doc {
            (None, FormatId::Docx, false)
        } else {
            (source_path, result.format, false)
        };

        let retained_bytes = bound_path
            .as_ref()
            .and(original_bytes)
            .map(|bytes| (bytes, opened_format.clone()));

        Self::init_internal(InitSessionArgs {
            package: result.package,
            source_path: bound_path,
            original_bytes: retained_bytes,
            display_name,
            opened_format,
            lossy_source,
            import_warnings: result.warnings,
            config,
        })
    }

    pub(super) fn init_internal(args: InitSessionArgs) -> Result<Self, CommandError> {
        let zoom = validate_zoom(args.config.zoom)?;
        let document_id = match args.config.document_id {
            Some(id) => id,
            None => next_session_document_id()?,
        };
        let mut initial_original_preserved = false;
        if let Some(handle) = &args.config.recovery {
            handle.register_document(
                document_id.clone(),
                args.display_name.clone(),
                args.config.allow_autorecover,
            )?;
            if args.source_path.is_some()
                && let Some((ref bytes, ref fmt)) = args.original_bytes
                && handle
                    .preserve_original(
                        &document_id,
                        bytes,
                        fmt.as_str(),
                        args.display_name.as_deref(),
                    )
                    .is_ok()
            {
                initial_original_preserved = true;
            }
        }

        let fonts = args
            .config
            .font_registry
            .unwrap_or_else(|| Arc::new(FontRegistry::new(args.config.discovery_mode)));
        let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
        let format_registry = args
            .config
            .format_registry
            .unwrap_or_else(|| Arc::new(FormatRegistry::with_builtin_codecs()));
        let security_providers = args
            .config
            .security_providers
            .unwrap_or_else(|| format_registry.security_providers().clone());
        let sandbox_loader = args
            .config
            .sandbox_loader
            .unwrap_or_else(|| Arc::new(SandboxedDocumentLoader::new()));

        let mut store = TreePackageStore::new(args.package);
        store.set_signature_provider(Some(Arc::clone(&security_providers.signature)));
        if fonts.mode() == DiscoveryMode::BundledAndSystem {
            let doc_fonts = rocx_store::collect_document_font_families(store.package());
            let _ = fonts.prewarm_families(&doc_fonts);
        }
        let initial_rev = store.revision();
        let main_part_id = store.package().main_part_id().clone();
        let first_para = store
            .body()
            .index()
            .paragraphs()
            .first()
            .copied()
            .unwrap_or(NodeId(0));
        let selection = DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: first_para,
                utf16_offset: 0,
            },
        );
        let word_count_method = args.config.word_count_method;
        let text_summary =
            compute_package_text_summary_with_method(store.package(), word_count_method);

        Ok(Self {
            store,
            fonts,
            measurer,
            proof: ProofEngine::with_default_packs_and_rules(),
            layout_cache: IncrementalLayoutCache::new(),
            layout: None,
            layout_revision: None,
            layout_dirty: true,
            pending_layout_change: None,
            format_registry,
            security_providers,
            recovery: args.config.recovery,
            document_id,
            locale: args.config.locale,
            direction_override: None,
            chrome_mode: args.config.chrome_mode,
            view_mode: args.config.view_mode,
            viewport_width_pt: None,
            page_spread_mode: args.config.page_spread_mode,
            hide_whitespace: args.config.hide_whitespace,
            full_screen: false,
            split_view_mode: SplitViewMode::None,
            split_view_ratio: DEFAULT_SPLIT_RATIO,
            print_preview_grid: PrintPreviewGrid::Single,
            ui_theme_preference: args.config.ui_theme_preference,
            dark_canvas: args.config.dark_canvas,
            show_gridlines: args.config.show_gridlines,
            snap_to_grid: args.config.snap_to_grid,
            show_baseline_grid: args.config.show_baseline_grid,
            show_boundaries: args.config.show_boundaries,
            grid_config: args.config.grid_config.sanitized(),
            ui_scale: args.config.ui_scale.sanitized(),
            show_style_spotlight: args.config.show_style_spotlight,
            show_language_tags: args.config.show_language_tags,
            form_design_mode: false,
            ribbon_collapsed: args.config.ribbon_collapsed,
            zoom,
            reference_datetime: args.config.reference_datetime,
            resource_limits: args.config.resource_limits,
            sandbox: args.config.sandbox,
            author: args.config.author,
            date_override: args.config.date_override,
            markup_mode: args.config.markup_mode,
            markup_filter: args.config.markup_filter,
            active_change_id: None,
            active_comment_id: None,
            viewing_mode: false,
            reviewing_pane_open: false,
            comments_pane_open: false,
            version_history_pane_open: false,
            redaction_pane_open: false,
            version_store: args.config.version_store,
            pending_compare_package: None,
            last_versioning_warning: None,
            last_signature_warning: None,
            selection,
            hf_context: None,
            ime: ImeCompositionState::inactive(),
            format_painter: FormatPainterState::default(),
            pending_run_props: None,
            pending_run_opentype: None,
            pending_run_variations: None,
            last_clipboard: None,
            lifecycle: DocumentLifecycleState {
                source_path: args.source_path,
                display_name: args.display_name,
                opened_format: args.opened_format,
                lossy_source: args.lossy_source,
                allow_autorecover: args.config.allow_autorecover,
                dirty: false,
                saved_revision: initial_rev,
                import_warnings: args.import_warnings,
            },
            redaction_marks: Vec::new(),
            suspended_redaction_marks: Vec::new(),
            next_redaction_id: 1,
            text_summary_rev: initial_rev,
            text_summary,
            word_count_method,
            cached_cascade: OnceLock::new(),
            suppress_recovery_notify: false,
            original_source_bytes: args.original_bytes,
            sibling_original_backup: None,
            original_preserved_for_edit: initial_original_preserved,
            sandbox_loader,
            predecoded_media: None,
            preprobed_media: None,
            strict_sandbox_media: false,
            policy: SessionPolicy::default(),
            audit_sink: None,
            query_cache: Mutex::new(SessionQueryCache::default()),
            master_expansion: MasterExpansionState::default(),
            master_expansion_undo: VecDeque::new(),
            master_expansion_redo: VecDeque::new(),
            last_master_history_group: None,
            mail_merge: SessionMailMergeState::default(),
            zotero_config: args.config.zotero_config,
            zotero_api_key: args.config.zotero_api_key,
            zotero_profile_dir: args.config.zotero_profile_dir,
        })
    }

    /// Ensures layout is synchronized with the active revision and returns `&DocumentLayout`.
    pub fn ensure_layout(&mut self) -> Result<&DocumentLayout, CommandError> {
        let rev = self.store.revision();
        if self.layout.is_some() && !self.layout_dirty && self.layout_revision == Some(rev) {
            return Ok(self.layout.as_deref().expect("checked is_some"));
        }
        let _ = self.ensure_layout_arc()?;
        Ok(self.layout.as_deref().expect("just assigned"))
    }

    pub(crate) fn ensure_layout_arc(&mut self) -> Result<Arc<DocumentLayout>, CommandError> {
        let rev = self.store.revision();
        if !self.layout_dirty
            && self.layout_revision == Some(rev)
            && let Some(existing) = &self.layout
        {
            return Ok(Arc::clone(existing));
        }

        let filename = self
            .lifecycle
            .source_path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str());
        let viewport_width_pt = (self.view_mode == DocumentViewMode::WebLayout)
            .then_some(self.viewport_width_pt)
            .flatten()
            .map(f64::from);
        let layout_view_mode = if self.view_mode == DocumentViewMode::PrintPreview {
            DocumentViewMode::PrintLayout
        } else {
            self.view_mode
        };
        let locked_subdoc_rel_ids = self.locked_subdoc_rel_ids();
        let opts = LayoutOptions {
            document_filename: filename,
            reference_datetime: self.reference_datetime,
            markup_mode: self.markup_mode,
            markup_filter: self.markup_filter.clone(),
            view_mode: layout_view_mode,
            viewport_width_pt,
            preprobed_media: self.preprobed_media.as_deref(),
            strict_sandbox_media: self.strict_sandbox_media,
            locked_subdoc_rel_ids,
            mail_merge_preview: self.mail_merge.preview_cache.as_ref(),
            ..LayoutOptions::default()
        };
        let doc_layout = layout_document_incremental(
            self.store.package(),
            &self.measurer,
            Some(&mut self.proof),
            &opts,
            &mut self.layout_cache,
            self.pending_layout_change.as_ref(),
        )?;
        let arc = Arc::new(doc_layout);
        self.layout = Some(Arc::clone(&arc));
        self.layout_revision = Some(rev);
        self.layout_dirty = false;
        self.pending_layout_change = None;
        Ok(arc)
    }

    pub(crate) fn print_layout_options(&self) -> LayoutOptions<'_> {
        let filename = self
            .lifecycle
            .source_path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str());
        LayoutOptions {
            document_filename: filename,
            reference_datetime: self.reference_datetime,
            markup_mode: self.markup_mode,
            markup_filter: self.markup_filter.clone(),
            view_mode: DocumentViewMode::PrintLayout,
            viewport_width_pt: None,
            preprobed_media: self.preprobed_media.as_deref(),
            strict_sandbox_media: self.strict_sandbox_media,
            locked_subdoc_rel_ids: self.locked_subdoc_rel_ids(),
            mail_merge_preview: self.mail_merge.preview_cache.as_ref(),
            ..LayoutOptions::default()
        }
    }

    /// Ensures a [`DocumentViewMode::PrintLayout`] snapshot for PDF export and print imposition
    /// without mutating or invalidating the active session view mode layout.
    pub fn ensure_print_layout_arc(&mut self) -> Result<Arc<DocumentLayout>, CommandError> {
        if matches!(
            self.view_mode,
            DocumentViewMode::PrintLayout | DocumentViewMode::PrintPreview
        ) {
            return self.ensure_layout_arc();
        }
        let opts = self.print_layout_options();
        let doc_layout =
            rocx_layout::layout_document_full(self.store.package(), &self.measurer, None, &opts)?;
        Ok(Arc::new(doc_layout))
    }

    /// Computes print-layout settled `(DocumentLayout, BTreeMap<NodeId, String>)` for `fields.updateAll`.
    pub fn collect_settled_field_values(
        &self,
    ) -> Result<(DocumentLayout, std::collections::BTreeMap<NodeId, String>), CommandError> {
        let opts = self.print_layout_options();
        Ok(rocx_layout::collect_settled_field_values(
            self.store.package(),
            &self.measurer,
            &opts,
        )?)
    }

    /// Returns the cached [`Arc<DocumentLayout>`] when already synchronized with the current revision.
    #[must_use]
    pub fn cached_layout(&self) -> Option<&Arc<DocumentLayout>> {
        if !self.layout_dirty && self.layout_revision == Some(self.store.revision()) {
            self.layout.as_ref()
        } else {
            None
        }
    }

    /// Marks cached layout stale so the next [`Self::ensure_layout`] recomputes it.
    pub fn invalidate_layout(&mut self) {
        self.layout = None;
        self.layout_dirty = true;
    }

    /// Returns incremental layout counters from the most recent layout pass, if any.
    #[must_use]
    pub const fn last_layout_stats(&self) -> Option<&IncrementalLayoutStats> {
        self.layout_cache.last_stats()
    }

    /// Resolves visual caret geometry for the current focus position.
    pub fn caret_rect(&mut self) -> Result<Option<CaretRect>, CommandError> {
        let focus = self.selection.focus();
        let layout = self.ensure_layout()?;
        Ok(caret_at(layout, &focus))
    }

    /// Resolves visual selection rectangles for the current anchor and focus positions.
    pub fn selection_rects(&mut self) -> Result<Vec<SelectionRect>, CommandError> {
        let anchor = self.selection.anchor();
        let focus = self.selection.focus();
        let layout = self.ensure_layout()?;
        Ok(selection_rects(layout, &anchor, &focus))
    }

    /// Hit-tests `point` on `page_index` under `scope` against the synchronized layout.
    pub fn hit_test(
        &mut self,
        page_index: usize,
        point: Point,
        scope: HitTestScope,
    ) -> Result<Option<HitTestResult>, CommandError> {
        let layout = self.ensure_layout()?;
        Ok(hit_test(layout, page_index, point, scope))
    }

    /// Returns `true` when master subdocuments are currently expanded inline.
    #[must_use]
    pub const fn is_master_expanded(&self) -> bool {
        self.master_expansion.expanded
    }

    /// Returns the live [`MasterExpansionState`] for this session.
    #[must_use]
    pub const fn master_expansion_state(&self) -> &MasterExpansionState {
        &self.master_expansion
    }

    /// Returns the effective lock state for subdocument `rel_id`.
    #[must_use]
    pub fn subdoc_lock_state(&self, rel_id: &str) -> bool {
        if self.master_expansion.expanded
            && let Some(entry) = self
                .master_expansion
                .entries
                .iter()
                .find(|e| e.rel_id == rel_id)
        {
            return entry.locked;
        }
        self.master_expansion
            .collapsed_locks
            .get(rel_id)
            .copied()
            .unwrap_or(false)
    }

    /// Returns the [`ExpandedSubdocState`] owning `node_id` when expanded, if any.
    #[must_use]
    pub fn owning_subdoc_for_node(&self, node_id: NodeId) -> Option<&ExpandedSubdocState> {
        let idx = self.owning_subdoc_index_for_node(node_id)?;
        self.master_expansion.entries.get(idx)
    }

    pub(crate) fn owning_subdoc_index_for_node(&self, node_id: NodeId) -> Option<usize> {
        if !self.master_expansion.expanded {
            return None;
        }
        let body_idx = self.store.body().index();
        let mut cur = Some(node_id);
        let mut steps = 0usize;
        while let Some(id) = cur {
            steps += 1;
            if steps > 1024 {
                break;
            }
            if let Some(pos) = self
                .master_expansion
                .entries
                .iter()
                .position(|e| e.owned_block_ids.contains(&id))
            {
                return Some(pos);
            }
            cur = body_idx.parent_of(id);
        }
        None
    }

    pub(crate) fn is_subdoc_boundary_break_node(&self, node_id: NodeId) -> bool {
        if !self.master_expansion.expanded {
            return false;
        }
        let body_idx = self.store.body().index();
        let mut cur = Some(node_id);
        let mut steps = 0usize;
        while let Some(id) = cur {
            steps += 1;
            if steps > 1024 {
                break;
            }
            if self
                .master_expansion
                .entries
                .iter()
                .any(|e| e.leading_break_id == Some(id) || e.trailing_break_id == Some(id))
            {
                return true;
            }
            cur = body_idx.parent_of(id);
        }
        false
    }

    pub(crate) fn selection_touches_locked_subdoc(&self) -> bool {
        if !self.master_expansion.expanded || !matches!(self.selection.story(), StoryScope::Body) {
            return false;
        }
        let ordered = self.ordered_selection();
        let start_pid = ordered.start.paragraph_id;
        let end_pid = ordered.end.paragraph_id;
        if self
            .owning_subdoc_for_node(start_pid)
            .is_some_and(|e| e.locked)
            || (end_pid != start_pid
                && self
                    .owning_subdoc_for_node(end_pid)
                    .is_some_and(|e| e.locked))
        {
            return true;
        }
        if start_pid != end_pid {
            let body_idx = self.store.body().index();
            if let (Some(s_ord), Some(e_ord)) = (
                body_idx.paragraph_ordinal(start_pid),
                body_idx.paragraph_ordinal(end_pid),
            ) {
                let (lo, hi) = if s_ord <= e_ord {
                    (s_ord, e_ord)
                } else {
                    (e_ord, s_ord)
                };
                let paras = body_idx.paragraphs();
                for &pid in &paras[lo..=hi.min(paras.len().saturating_sub(1))] {
                    if self.owning_subdoc_for_node(pid).is_some_and(|e| e.locked) {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub(crate) fn selection_crosses_subdoc_boundary(&self) -> bool {
        if !self.master_expansion.expanded || !matches!(self.selection.story(), StoryScope::Body) {
            return false;
        }
        let ordered = self.ordered_selection();
        let start_pid = ordered.start.paragraph_id;
        let end_pid = ordered.end.paragraph_id;
        if self.is_subdoc_boundary_break_node(start_pid)
            || self.is_subdoc_boundary_break_node(end_pid)
        {
            return true;
        }
        if start_pid == end_pid {
            return false;
        }
        let start_owner = self.owning_subdoc_index_for_node(start_pid);
        let end_owner = self.owning_subdoc_index_for_node(end_pid);
        if start_owner != end_owner {
            return true;
        }
        let body_idx = self.store.body().index();
        if let (Some(s_ord), Some(e_ord)) = (
            body_idx.paragraph_ordinal(start_pid),
            body_idx.paragraph_ordinal(end_pid),
        ) {
            let (lo, hi) = if s_ord <= e_ord {
                (s_ord, e_ord)
            } else {
                (e_ord, s_ord)
            };
            let paras = body_idx.paragraphs();
            for &pid in &paras[lo..=hi.min(paras.len().saturating_sub(1))] {
                if self.is_subdoc_boundary_break_node(pid)
                    || self.owning_subdoc_index_for_node(pid) != start_owner
                {
                    return true;
                }
            }
        }
        false
    }

    pub(crate) fn set_subdoc_lock_state(
        &mut self,
        rel_id: &str,
        locked: bool,
        os_read_only: Option<bool>,
    ) {
        self.master_expansion
            .collapsed_locks
            .insert(rel_id.to_owned(), locked);
        if self.master_expansion.expanded
            && let Some(entry) = self
                .master_expansion
                .entries
                .iter_mut()
                .find(|e| e.rel_id == rel_id)
        {
            entry.locked = locked;
            if let Some(ro) = os_read_only {
                entry.os_read_only = ro;
            }
        }
    }

    pub(crate) fn update_expanded_subdoc_original_package(
        &mut self,
        rel_id: &str,
        updated_pkg: OoxmlPackage,
    ) {
        if self.master_expansion.expanded
            && let Some(entry) = self
                .master_expansion
                .entries
                .iter_mut()
                .find(|e| e.rel_id == rel_id)
        {
            entry.original_package = updated_pkg;
        }
    }

    pub(crate) fn locked_subdoc_rel_ids(&self) -> BTreeSet<String> {
        if self.master_expansion.expanded {
            self.master_expansion
                .entries
                .iter()
                .filter(|e| e.locked)
                .map(|e| e.rel_id.clone())
                .collect()
        } else {
            self.master_expansion
                .collapsed_locks
                .iter()
                .filter(|(_, locked)| **locked)
                .map(|(key, _)| key.clone())
                .collect()
        }
    }
}
