use super::{
    CancellationToken, ChromeMode, CommandError, DocumentSelection, DocumentViewMode,
    EditorSession, EngineError, ExportContext, ExportOptions, FlattenedPageBitmap,
    FontRegistryGlyphProvider, FormatId, ImportOptions, MAX_REDACTION_MARKS, MarkupFilter,
    MarkupViewMode, NodeId, OoxmlPackage, OoxmlPart, PackageKind, PaintOptions, ParagraphOffsetMap,
    PartIndex, Path, PathBuf, RedactionMark, RedactionPdfOptions, RedactionStyle, RedactionTarget,
    SavePathOutcome, SelectionMark, SnapshotInput, StoryScope, SuspendedRedactionMark, SystemTime,
    TileRequest, UNIX_EPOCH, ViewTransition, block_del_context_opt_index,
    collapse_expanded_master_package, export_flattened_redacted_pdf,
    extract_blocks_to_subdocument_package, extract_display_name, find_element_opt_index,
    inspect_save_loss_categories, is_identity_projection_mode, is_native_editable_format,
    paint_document_layout, paragraph_final_utf16_len, points_to_raster_pixels, rasterize_page_tile,
    remap_caret_endpoint, remap_paragraph_range_between_views,
    resolve_redaction_rects_for_layout_with_style, story_part, try_restore_suspended_mark,
    validate_source_display_name, write_atomic_bytes,
};

/// Describes one paragraph automatically redacted via its resolved paragraph style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleRedactedParagraph {
    /// Part containing the paragraph.
    pub part_id: rocx_contracts::PartId,
    /// Paragraph node identifier.
    pub paragraph_id: NodeId,
    /// Resolved paragraph style ID (or default style ID).
    pub style_id: String,
    /// Human-readable display name of the paragraph style.
    pub style_name: String,
    /// Short text preview snippet (empty for empty paragraphs).
    pub snippet: String,
}

impl EditorSession {
    /// Returns all active session redaction marks in deterministic insertion order.
    #[must_use]
    pub fn redaction_marks(&self) -> &[RedactionMark] {
        &self.redaction_marks
    }

    /// Lists paragraphs whose resolved paragraph style (following `basedOn`) sets `<rocx:redact/>`.
    #[must_use]
    pub fn style_redacted_paragraphs(&self) -> Vec<StyleRedactedParagraph> {
        let pkg = self.store.package();
        let styles = rocx_store::list_styles(pkg);
        if !styles.iter().any(|s| s.redact == Some(true)) {
            return Vec::new();
        }
        let by_id: std::collections::BTreeMap<&str, &rocx_store::StyleDefinition> =
            styles.iter().map(|s| (s.style_id.as_str(), s)).collect();
        let default_style_id = styles
            .iter()
            .find(|s| s.is_default && s.kind == rocx_store::StyleKind::Paragraph)
            .map(|s| s.style_id.as_str())
            .unwrap_or("Normal");

        let resolve_effective = |style_id: &str| -> (bool, String) {
            let display_name = by_id
                .get(style_id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| style_id.to_owned());
            let mut cur = Some(style_id);
            let mut seen = std::collections::BTreeSet::new();
            for _ in 0..32 {
                let Some(id) = cur.take() else {
                    break;
                };
                if !seen.insert(id) {
                    break;
                }
                let Some(def) = by_id.get(id) else {
                    break;
                };
                if let Some(redact) = def.redact {
                    return (redact, display_name);
                }
                cur = def.based_on.as_deref();
            }
            (false, display_name)
        };

        let mut out = Vec::new();
        for (part_id, part) in pkg.parts() {
            let Some(scope) = crate::commands::review::story_scope_for_part_id(pkg, part_id) else {
                continue;
            };
            if matches!(scope, StoryScope::Comments) {
                continue;
            }
            collect_style_redacted_paragraphs_in_elem(
                &part.root,
                part_id,
                default_style_id,
                &resolve_effective,
                0,
                &mut out,
            );
        }
        out
    }

    /// Returns `true` when there is at least one manual redaction mark or style-redacted paragraph.
    #[must_use]
    pub fn has_any_redactions(&self) -> bool {
        !self.redaction_marks.is_empty() || !self.style_redacted_paragraphs().is_empty()
    }

    /// Returns a deterministic fingerprint of manual redaction marks and style-redacted paragraphs.
    #[must_use]
    pub fn redaction_state_fingerprint(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let mix = |h: &mut u64, bytes: &[u8]| {
            for &b in bytes {
                *h ^= u64::from(b);
                *h = h.wrapping_mul(0x0100_0000_01b3);
            }
        };
        mix(&mut h, &(self.redaction_marks.len() as u64).to_le_bytes());
        for m in &self.redaction_marks {
            mix(&mut h, &m.id.to_le_bytes());
            mix(&mut h, &[m.style as u8]);
            match &m.target {
                RedactionTarget::ParagraphRange {
                    part_id,
                    paragraph_id,
                    utf16_start,
                    utf16_end,
                } => {
                    mix(&mut h, b"P");
                    mix(&mut h, part_id.as_str().as_bytes());
                    mix(&mut h, &paragraph_id.0.to_le_bytes());
                    mix(&mut h, &utf16_start.to_le_bytes());
                    mix(&mut h, &utf16_end.to_le_bytes());
                }
                RedactionTarget::BlockNode { part_id, node_id } => {
                    mix(&mut h, b"B");
                    mix(&mut h, part_id.as_str().as_bytes());
                    mix(&mut h, &node_id.0.to_le_bytes());
                }
                RedactionTarget::PageRect {
                    page_index,
                    x_pt,
                    y_pt,
                    width_pt,
                    height_pt,
                } => {
                    mix(&mut h, b"R");
                    mix(&mut h, &(*page_index as u64).to_le_bytes());
                    mix(&mut h, &x_pt.to_bits().to_le_bytes());
                    mix(&mut h, &y_pt.to_bits().to_le_bytes());
                    mix(&mut h, &width_pt.to_bits().to_le_bytes());
                    mix(&mut h, &height_pt.to_bits().to_le_bytes());
                }
            }
        }
        let auto = self.style_redacted_paragraphs();
        mix(&mut h, b"S");
        mix(&mut h, &(auto.len() as u64).to_le_bytes());
        for entry in &auto {
            mix(&mut h, entry.part_id.as_str().as_bytes());
            mix(&mut h, &entry.paragraph_id.0.to_le_bytes());
            mix(&mut h, entry.style_id.as_bytes());
        }
        h
    }

    pub(crate) fn add_redaction_mark(
        &mut self,
        target: RedactionTarget,
        style: RedactionStyle,
        label: Option<String>,
    ) -> Result<RedactionMark, CommandError> {
        let mut added = self.add_redaction_marks_batch(vec![(target, style, label)])?;
        added
            .pop()
            .ok_or_else(|| CommandError::InternalError("missing added redaction mark".to_owned()))
    }

    pub(crate) fn add_redaction_marks_batch(
        &mut self,
        items: Vec<(RedactionTarget, RedactionStyle, Option<String>)>,
    ) -> Result<Vec<RedactionMark>, CommandError> {
        let mut added = Vec::with_capacity(items.len());
        for (target, style, label) in items {
            if let Some(existing) = self.redaction_marks.iter_mut().find(|m| m.target == target) {
                existing.style = style;
                if label.is_some() {
                    existing.label = label;
                }
                added.push(existing.clone());
                continue;
            }
            let next_total = self
                .redaction_marks
                .len()
                .saturating_add(self.suspended_redaction_marks.len())
                .saturating_add(1);
            if next_total > MAX_REDACTION_MARKS {
                return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                    format!("redaction marks exceed maximum ({MAX_REDACTION_MARKS})"),
                )));
            }
            let id = self.next_redaction_id;
            self.next_redaction_id = self.next_redaction_id.saturating_add(1);
            let mark = RedactionMark {
                id,
                target,
                style,
                label,
            };
            self.redaction_marks.push(mark.clone());
            added.push(mark);
        }
        Ok(added)
    }

    pub(crate) fn remove_redaction_mark(&mut self, id: u64) -> bool {
        let before_active = self.redaction_marks.len();
        self.redaction_marks.retain(|m| m.id != id);
        let before_suspended = self.suspended_redaction_marks.len();
        self.suspended_redaction_marks.retain(|s| s.mark.id != id);
        self.redaction_marks.len() < before_active
            || self.suspended_redaction_marks.len() < before_suspended
    }

    pub(crate) fn clear_redaction_marks(&mut self) -> usize {
        let count = self
            .redaction_marks
            .len()
            .saturating_add(self.suspended_redaction_marks.len());
        self.redaction_marks.clear();
        self.suspended_redaction_marks.clear();
        count
    }

    /// Paints the document with active redaction overlays, rasterizes every page at `opts.dpi`,
    /// and encodes a zero-leak raster-only flattened PDF.
    pub fn build_flattened_redacted_pdf(
        &mut self,
        opts: &RedactionPdfOptions,
    ) -> Result<Vec<u8>, CommandError> {
        opts.validate()?;
        let layout = self.ensure_print_layout_arc()?;
        let redaction_rects = resolve_redaction_rects_for_layout_with_style(
            &layout,
            self.store.package().main_part_id(),
            &self.redaction_marks,
            opts.style,
        );
        let mut paint_opts = PaintOptions {
            markup_mode: self.markup_mode,
            redaction_rects,
            redaction_preview_mode: false,
            ..PaintOptions::default()
        };
        self.apply_sandbox_media_to_paint_options(&mut paint_opts);
        let display_lists =
            paint_document_layout(&layout, self.store.package(), &self.fonts, &paint_opts)
                .map_err(rocx_io::IoError::from)?;

        let scale = f64::from(opts.dpi) / 72.0;
        let glyphs = FontRegistryGlyphProvider(&self.fonts);
        let mut bitmaps = Vec::with_capacity(display_lists.len());
        for page in &display_lists {
            let width_px = points_to_raster_pixels(page.width_pt, scale)?;
            let height_px = points_to_raster_pixels(page.height_pt, scale)?;
            let req = TileRequest {
                scale_factor: scale,
                origin_px: (0, 0),
                width_px,
                height_px,
            };
            let tile = rasterize_page_tile(page, &req, &glyphs).map_err(EngineError::from)?;
            bitmaps.push(FlattenedPageBitmap {
                width_pt: page.width_pt,
                height_pt: page.height_pt,
                width_px: tile.width_px,
                height_px: tile.height_px,
                rgba8: tile.pixels,
            });
        }
        export_flattened_redacted_pdf(&bitmaps, opts, &CancellationToken::new())
            .map_err(CommandError::from)
    }

    /// Serializes the active document in an editable format (`Docx`, `Dotx`, `Docm`, `Dotm`,
    /// `Markdown`, `Odt`, `Fodt`, `Hwpx`), clears the dirty marker and advances the saved revision
    /// without touching `source_path`, and returns the serialized bytes.
    pub fn save_to_bytes(&mut self, fmt: FormatId) -> Result<Vec<u8>, CommandError> {
        self.save_to_bytes_inner(fmt, false)
    }

    /// Serializes the active document in an editable format while stripping any `_xmlsignatures/*`
    /// digital signature parts from the output bytes.
    pub fn save_to_bytes_stripping_signatures(
        &mut self,
        fmt: FormatId,
    ) -> Result<Vec<u8>, CommandError> {
        self.save_to_bytes_inner(fmt, true)
    }

    pub(super) fn save_to_bytes_inner(
        &mut self,
        fmt: FormatId,
        strip_digital_signatures: bool,
    ) -> Result<Vec<u8>, CommandError> {
        if !is_native_editable_format(&fmt) {
            return Err(CommandError::BadRequest(format!(
                "save_to_bytes supports only `docx`, `dotx`, `docm`, `dotm`, `markdown`, `odt`, `fodt`, or `hwpx`, got `{}`; use `export_to_bytes` for other formats",
                fmt.as_str()
            )));
        }
        let collapsed_master_pkg = if self.is_master_expanded()
            && matches!(
                fmt,
                FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
            ) {
            let projections = self.master_expansion.projections();
            Some(collapse_expanded_master_package(
                self.store.package(),
                &projections,
            )?)
        } else {
            None
        };
        let pkg_for_save = collapsed_master_pkg
            .as_ref()
            .unwrap_or_else(|| self.store.package());
        let had_signatures = !strip_digital_signatures && pkg_for_save.has_digital_signatures();
        let was_dirty = self.is_dirty_for_save();
        let stripped_categories = inspect_save_loss_categories(&fmt, pkg_for_save);
        let artifact = {
            let ctx = ExportContext {
                package: pkg_for_save,
                layout: None,
                fonts: Some(&self.fonts),
            };
            let export_opts = ExportOptions {
                security_providers: Some(self.security_providers.clone()),
                strip_digital_signatures,
                ..ExportOptions::default()
            };
            self.format_registry
                .export_bytes(&fmt, &ctx, &export_opts)?
        };
        let saved_fmt = fmt.clone();
        let _ = self.finalize_save_state(
            fmt,
            artifact.bytes.clone(),
            &stripped_categories,
            None,
            strip_digital_signatures,
        )?;
        self.record_signature_warning_on_save(&saved_fmt, had_signatures, was_dirty);
        Ok(artifact.bytes)
    }

    pub(crate) fn save_to_path_with_format(
        &mut self,
        path: &Path,
        fmt: FormatId,
        bind_source: bool,
    ) -> Result<PathBuf, CommandError> {
        Ok(self
            .save_to_path_with_format_detailed(path, fmt, bind_source)?
            .path)
    }

    pub(crate) fn save_to_path_with_format_detailed(
        &mut self,
        path: &Path,
        fmt: FormatId,
        bind_source: bool,
    ) -> Result<SavePathOutcome, CommandError> {
        self.save_to_path_with_format_detailed_inner(path, fmt, bind_source, false)
    }

    pub(super) fn save_to_path_with_format_detailed_inner(
        &mut self,
        path: &Path,
        fmt: FormatId,
        bind_source: bool,
        strip_digital_signatures: bool,
    ) -> Result<SavePathOutcome, CommandError> {
        let _ = self.sandbox.resolve_write_path(path)?;

        let mut prepared_dirty_subdocs: Vec<(usize, OoxmlPackage, Vec<u8>)> = Vec::new();
        let collapsed_master_pkg = if self.is_master_expanded()
            && matches!(
                fmt,
                FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
            ) {
            for (idx, entry) in self.master_expansion.entries.iter().enumerate() {
                if entry.dirty && !entry.locked {
                    let _ = self.sandbox.resolve_write_path(&entry.resolved_path)?;
                    let extracted = extract_blocks_to_subdocument_package(
                        self.store.package(),
                        &entry.owned_block_ids,
                        None,
                        Some(&entry.original_package),
                    )?;
                    let bytes = extracted.to_bytes()?;
                    prepared_dirty_subdocs.push((idx, extracted, bytes));
                }
            }
            let projections = self.master_expansion.projections();
            Some(collapse_expanded_master_package(
                self.store.package(),
                &projections,
            )?)
        } else {
            None
        };

        let pkg_for_save = collapsed_master_pkg
            .as_ref()
            .unwrap_or_else(|| self.store.package());
        let had_signatures = !strip_digital_signatures && pkg_for_save.has_digital_signatures();
        let was_dirty = self.is_dirty_for_save();
        let stripped_categories = inspect_save_loss_categories(&fmt, pkg_for_save);
        let artifact = {
            let ctx = ExportContext {
                package: pkg_for_save,
                layout: None,
                fonts: Some(&self.fonts),
            };
            let export_opts = ExportOptions {
                security_providers: Some(self.security_providers.clone()),
                strip_digital_signatures,
                ..ExportOptions::default()
            };
            self.format_registry
                .export_bytes(&fmt, &ctx, &export_opts)?
        };
        for (idx, extracted, sub_bytes) in prepared_dirty_subdocs {
            let target_path = self.master_expansion.entries[idx].resolved_path.clone();
            write_atomic_bytes(&self.sandbox, &target_path, &sub_bytes)?;
            let entry = &mut self.master_expansion.entries[idx];
            entry.original_package = extracted;
            entry.dirty = false;
        }
        let written_path =
            crate::commands::io_ops::write_document_bytes(&self.sandbox, path, &artifact.bytes)?;
        let saved_fmt = fmt.clone();
        let (synced_from_markdown, synced_from_odt) = self.finalize_save_state(
            fmt,
            artifact.bytes,
            &stripped_categories,
            Some((&written_path, bind_source)),
            strip_digital_signatures,
        )?;
        self.record_signature_warning_on_save(&saved_fmt, had_signatures, was_dirty);
        Ok(SavePathOutcome {
            path: written_path,
            stripped_categories,
            synced_from_markdown,
            synced_from_odt,
        })
    }

    pub(super) fn record_signature_warning_on_save(
        &mut self,
        fmt: &FormatId,
        had_signatures: bool,
        was_dirty: bool,
    ) {
        if had_signatures
            && was_dirty
            && matches!(
                fmt,
                FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
            )
        {
            self.last_signature_warning = Some(
                "Document was modified and saved without re-signing; existing digital signatures are now invalid."
                    .to_owned(),
            );
        } else {
            self.last_signature_warning = None;
        }
    }

    pub(super) fn finalize_save_state(
        &mut self,
        fmt: FormatId,
        artifact_bytes: Vec<u8>,
        stripped_categories: &[String],
        write_target: Option<(&Path, bool)>,
        strip_digital_signatures: bool,
    ) -> Result<(bool, bool), CommandError> {
        let saved_fmt = fmt.clone();
        let is_lossy_sync_fmt = matches!(
            fmt,
            FormatId::Markdown | FormatId::Odt | FormatId::Fodt | FormatId::Hwpx
        );
        // Capture canonical .docx bytes before any lossy re-import so auto-save never stores .md or .odt bytes.
        let version_bytes = is_lossy_sync_fmt.then(|| self.store.package().to_bytes());
        let (synced_from_markdown, synced_from_odt) =
            if is_lossy_sync_fmt && !stripped_categories.is_empty() {
                self.sync_reimported_after_lossy_save(&fmt, &artifact_bytes, write_target)?;
                (
                    fmt == FormatId::Markdown,
                    matches!(fmt, FormatId::Odt | FormatId::Fodt),
                )
            } else {
                let strip_store_sigs =
                    strip_digital_signatures && write_target.is_none_or(|(_, bind)| bind);
                self.sync_ooxml_store_on_save(&fmt, strip_store_sigs)?;
                let new_source = write_target.and_then(|(written_path, bind_source)| {
                    bind_source.then(|| (written_path.to_path_buf(), fmt))
                });
                let update_opened_fmt_only = new_source.is_none()
                    && write_target.is_none()
                    && matches!(
                        saved_fmt,
                        FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
                    );
                self.mark_explicit_save(new_source)?;
                if update_opened_fmt_only {
                    self.lifecycle.opened_format = saved_fmt.clone();
                }
                (false, false)
            };
        self.finalize_original_backup_after_save(artifact_bytes.clone(), saved_fmt);
        self.record_auto_save_after_write(version_bytes, &artifact_bytes);
        Ok((synced_from_markdown, synced_from_odt))
    }

    pub(super) fn sync_ooxml_store_on_save(
        &mut self,
        fmt: &FormatId,
        strip_signatures: bool,
    ) -> Result<(), CommandError> {
        let (target_kind, strip_vba, strip_attached_tpl) = match fmt {
            FormatId::Docx => (PackageKind::Document, true, false),
            FormatId::Dotx => (PackageKind::Template, true, true),
            FormatId::Docm => (PackageKind::MacroDocument, false, false),
            FormatId::Dotm => (PackageKind::MacroTemplate, false, true),
            _ => return Ok(()),
        };
        self.store
            .sync_ooxml_flavor_and_signatures_for_save(
                target_kind,
                strip_vba,
                strip_attached_tpl,
                strip_signatures,
            )
            .map_err(|e| CommandError::Io(rocx_io::IoError::Store(e)))
    }

    pub(super) fn sync_reimported_after_lossy_save(
        &mut self,
        fmt: &FormatId,
        exported_bytes: &[u8],
        write_target: Option<(&Path, bool)>,
    ) -> Result<(), CommandError> {
        let import_source_path = write_target
            .map(|(written_path, _)| written_path.to_path_buf())
            .or_else(|| self.lifecycle.source_path.clone());
        let reimported = self.format_registry.import_bytes(
            fmt,
            exported_bytes,
            &ImportOptions {
                limits: self.resource_limits,
                source_path: import_source_path,
                ..ImportOptions::default()
            },
        )?;
        let (bound_path, display_name) = match write_target {
            Some((written_path, bind_source)) => {
                let bound = if bind_source {
                    written_path.to_path_buf()
                } else {
                    self.lifecycle
                        .source_path
                        .clone()
                        .unwrap_or_else(|| written_path.to_path_buf())
                };
                let name = extract_display_name(Some(&bound));
                (Some(bound), name)
            }
            None => (
                self.lifecycle.source_path.clone(),
                self.lifecycle.display_name.clone(),
            ),
        };
        self.replace_loaded_document(
            reimported.package,
            bound_path,
            display_name,
            fmt.clone(),
            false,
            reimported.warnings,
        )
    }

    pub(super) fn record_auto_save_after_write(
        &mut self,
        version_bytes: Option<Result<Vec<u8>, rocx_store::StoreError>>,
        artifact_bytes: &[u8],
    ) {
        match version_bytes {
            Some(Ok(docx_bytes)) => self.record_auto_save_best_effort(&docx_bytes),
            Some(Err(err)) => {
                if self.version_store.is_some() {
                    self.last_versioning_warning = Some(err.to_string());
                }
            }
            None => self.record_auto_save_best_effort(artifact_bytes),
        }
    }

    pub(super) fn record_auto_save_best_effort(&mut self, docx_bytes: &[u8]) {
        let Some(store) = self.version_store.clone() else {
            return;
        };
        self.last_versioning_warning = None;
        let doc_key = match self.version_doc_key() {
            Ok(key) => key,
            Err(err) => {
                self.last_versioning_warning = Some(err.to_string());
                return;
            }
        };
        let source_display_name = self
            .lifecycle
            .display_name
            .as_deref()
            .filter(|name| validate_source_display_name(name).is_ok());
        let created_epoch_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        let input = SnapshotInput {
            doc_key: &doc_key,
            source_display_name,
            author: self.author.name.as_str(),
            label: None,
            created_epoch_secs,
            docx_bytes,
        };
        if let Err(err) = store.record_auto_save(&input) {
            self.last_versioning_warning = Some(err.to_string());
        }
    }

    pub(super) fn remap_selection_between_views(
        &mut self,
        from_mode: MarkupViewMode,
        from_filter: &MarkupFilter,
        to_mode: MarkupViewMode,
        to_filter: &MarkupFilter,
    ) {
        let story = self.selection.story().clone();
        let Some(part) = story_part(self.store.package(), &story) else {
            return;
        };
        let anchor = remap_caret_endpoint(
            part,
            self.selection.anchor(),
            from_mode,
            from_filter,
            to_mode,
            to_filter,
        );
        let focus = remap_caret_endpoint(
            part,
            self.selection.focus(),
            from_mode,
            from_filter,
            to_mode,
            to_filter,
        );
        let extras_cells = self.selection.table_cells().to_vec();
        let extras_drawing = self.selection.selected_drawing();
        let extras_sdt = self.selection.selected_sdt();
        let pref_x = self.selection.preferred_x_pt();
        if let Ok(mut next) = DocumentSelection::new(story, anchor, focus) {
            next.set_table_cells(extras_cells);
            next.set_selected_drawing(extras_drawing);
            next.set_selected_sdt(extras_sdt);
            next.set_preferred_x_pt(pref_x);
            self.selection = next;
        }
    }

    pub(super) fn remap_redaction_marks_between_views(&mut self, view: ViewTransition<'_>) {
        if self.redaction_marks.is_empty() && self.suspended_redaction_marks.is_empty() {
            return;
        }
        let current_rev = self.store.revision();
        let active = std::mem::take(&mut self.redaction_marks);
        let suspended = std::mem::take(&mut self.suspended_redaction_marks);
        let mut next_active = Vec::with_capacity(active.len() + suspended.len());
        let mut next_suspended = Vec::with_capacity(suspended.len());
        {
            let pkg = self.store.package();
            let body_index = self.store.body().index();
            for mut entry in suspended {
                if try_restore_suspended_mark(
                    pkg,
                    body_index,
                    current_rev,
                    view.to_mode,
                    view.to_filter,
                    &mut entry,
                ) {
                    next_active.push(entry.mark);
                } else {
                    next_suspended.push(entry);
                }
            }
            for mut mark in active {
                let original_mark = mark.clone();
                if remap_paragraph_range_between_views(pkg, body_index, &mut mark.target, &view) {
                    next_active.push(mark);
                } else {
                    next_suspended.push(SuspendedRedactionMark {
                        source_mode: view.from_mode,
                        source_filter: view.from_filter.clone(),
                        source_revision: current_rev,
                        mark: original_mark,
                    });
                }
            }
        }
        next_active.sort_by_key(|m| m.id);
        self.redaction_marks = next_active;
        self.suspended_redaction_marks = next_suspended;
    }

    pub(super) fn story_part_and_index(
        &self,
        story: &StoryScope,
    ) -> Option<(&OoxmlPart, Option<&PartIndex>)> {
        let part = story_part(self.store.package(), story)?;
        let index = matches!(story, StoryScope::Body).then(|| self.store.body().index());
        Some((part, index))
    }

    pub(super) fn map_single_offset<F>(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        off: usize,
        map_non_identity: F,
    ) -> usize
    where
        F: FnOnce(&ParagraphOffsetMap, usize) -> usize,
    {
        let Some((part, index)) = self.story_part_and_index(story) else {
            return off;
        };
        let Some(para) = find_element_opt_index(part, index, para_id) else {
            return off;
        };
        if is_identity_projection_mode(self.markup_mode) {
            let ctx = block_del_context_opt_index(
                part,
                index,
                para.id,
                self.markup_mode,
                &self.markup_filter,
            );
            if !ctx.visible {
                return 0;
            }
            return off.min(paragraph_final_utf16_len(para));
        }
        let map = ParagraphOffsetMap::build_opt_indexed(
            part,
            index,
            para,
            self.markup_mode,
            &self.markup_filter,
        );
        map_non_identity(&map, off)
    }

    pub(crate) fn projected_to_final_caret(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        proj_off: usize,
    ) -> usize {
        self.map_single_offset(story, para_id, proj_off, |map, off| {
            map.proj_to_final_insert(off)
        })
    }

    pub(crate) fn projected_to_final_before(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        proj_off: usize,
    ) -> usize {
        self.map_single_offset(story, para_id, proj_off, |map, off| {
            map.proj_to_final_before(off)
        })
    }

    pub(crate) fn projected_to_final_after(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        proj_off: usize,
    ) -> usize {
        self.map_single_offset(story, para_id, proj_off, |map, off| {
            map.proj_to_final_after(off)
        })
    }

    pub(crate) fn projected_to_final_ranges(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        proj_start: usize,
        proj_end: usize,
    ) -> Vec<(usize, usize)> {
        let Some((part, index)) = self.story_part_and_index(story) else {
            return Vec::new();
        };
        let Some(para) = find_element_opt_index(part, index, para_id) else {
            return Vec::new();
        };
        if is_identity_projection_mode(self.markup_mode) {
            let ctx = block_del_context_opt_index(
                part,
                index,
                para.id,
                self.markup_mode,
                &self.markup_filter,
            );
            if !ctx.visible {
                return Vec::new();
            }
            let total = paragraph_final_utf16_len(para);
            let s = proj_start.min(total);
            let e = proj_end.min(total);
            return if s < e { vec![(s, e)] } else { Vec::new() };
        }
        ParagraphOffsetMap::build_opt_indexed(
            part,
            index,
            para,
            self.markup_mode,
            &self.markup_filter,
        )
        .proj_to_final_ranges(proj_start, proj_end)
    }

    pub(crate) fn final_to_projected_offset(
        &self,
        story: &StoryScope,
        para_id: NodeId,
        final_off: usize,
    ) -> u32 {
        let proj =
            self.map_single_offset(story, para_id, final_off, |map, off| map.final_to_proj(off));
        u32::try_from(proj).unwrap_or(u32::MAX)
    }

    pub(crate) fn final_selection_mark(&self) -> SelectionMark {
        let ordered = self.ordered_selection();
        let story = self.selection.story();
        let start = self.projected_to_final_caret(
            story,
            ordered.start.paragraph_id,
            usize::try_from(ordered.start.utf16_offset).unwrap_or(0),
        );
        let end = if ordered.start.paragraph_id == ordered.end.paragraph_id {
            self.projected_to_final_caret(
                story,
                ordered.end.paragraph_id,
                usize::try_from(ordered.end.utf16_offset).unwrap_or(0),
            )
        } else {
            start
        };
        SelectionMark {
            paragraph_id: ordered.start.paragraph_id,
            start,
            end,
        }
    }

    /// Returns the active desktop [`ChromeMode`].
    #[must_use]
    pub const fn chrome_mode(&self) -> ChromeMode {
        self.chrome_mode
    }

    /// Switches the active desktop [`ChromeMode`].
    pub fn set_chrome_mode(&mut self, mode: ChromeMode) {
        self.chrome_mode = mode;
    }

    /// Returns the active [`DocumentViewMode`].
    #[must_use]
    pub const fn view_mode(&self) -> DocumentViewMode {
        self.view_mode
    }

    /// Switches the active [`DocumentViewMode`] and invalidates layout when changed.
    pub fn set_view_mode(&mut self, mode: DocumentViewMode) {
        if self.view_mode == mode {
            return;
        }
        self.view_mode = mode;
        self.invalidate_layout();
        self.pending_layout_change = None;
    }
}

fn collect_style_redacted_paragraphs_in_elem(
    elem: &rocx_store::OoxmlElement,
    part_id: &rocx_contracts::PartId,
    default_style_id: &str,
    resolve_effective: &dyn Fn(&str) -> (bool, String),
    depth: usize,
    out: &mut Vec<StyleRedactedParagraph>,
) {
    if depth > 256 {
        return;
    }
    if elem.kind == rocx_store::NodeKind::Paragraph || elem.is_wml("p") {
        let style_id = elem
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"))
            .and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(rocx_store::OoxmlNode::as_element)
                    .find(|e| e.is_wml("pStyle"))
            })
            .and_then(|ps| ps.wml_attr("val"))
            .unwrap_or(default_style_id);
        let (is_redacted, style_name) = resolve_effective(style_id);
        if is_redacted {
            let text = rocx_store::project_final_paragraph_text(elem);
            let trimmed = text.trim();
            let snippet = if trimmed.chars().count() > 80 {
                let mut s: String = trimmed.chars().take(79).collect();
                s.push('…');
                s
            } else {
                trimmed.to_owned()
            };
            out.push(StyleRedactedParagraph {
                part_id: part_id.clone(),
                paragraph_id: elem.id,
                style_id: style_id.to_owned(),
                style_name,
                snippet,
            });
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_style_redacted_paragraphs_in_elem(
                ce,
                part_id,
                default_style_id,
                resolve_effective,
                depth + 1,
                out,
            );
        }
    }
}
