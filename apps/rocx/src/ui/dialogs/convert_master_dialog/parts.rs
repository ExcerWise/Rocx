use super::*;

impl ConvertToMasterDialogState {
    /// Initializes conversion dialog state from a read-only snapshot of `session`.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let pkg = Arc::new(session.package().clone());
        let layout = session.cached_layout().cloned();
        let fonts = Arc::clone(session.fonts_arc());
        let source_path = session.lifecycle().source_path.clone();
        let is_already_master =
            package_has_subdocs(session.package()) || session.is_master_expanded();
        let dark_canvas = session.dark_canvas();
        Self::from_parts(
            pkg,
            layout,
            fonts,
            source_path,
            is_already_master,
            dark_canvas,
        )
    }

    /// Initializes conversion dialog state from explicit package, layout, and font snapshots.
    #[must_use]
    pub fn from_parts(
        pkg: Arc<OoxmlPackage>,
        layout: Option<Arc<DocumentLayout>>,
        fonts: Arc<FontRegistry>,
        source_path: Option<PathBuf>,
        is_already_master: bool,
        dark_canvas: bool,
    ) -> Self {
        let movable_len = count_movable_body_blocks(&pkg);
        let page_infos = layout
            .as_deref()
            .map(|l| build_page_block_index(&pkg, l))
            .unwrap_or_default();
        let assessment = assess_document_for_master_conversion_opt(&pkg, layout.as_deref());
        let page_count = layout
            .as_ref()
            .map_or(assessment.page_count, |l| l.pages.len())
            .max(1);
        let strategy = assessment.recommended_strategy;
        let fixed_interval_pages = match strategy {
            SplitStrategy::PageInterval(n) => n.clamp(1, MAX_FIXED_INTERVAL_PAGES),
            _ => DEFAULT_FIXED_INTERVAL_PAGES,
        };
        let splits = assessment.suggested_splits.clone();
        let selected_split_index = (!splits.is_empty()).then_some(0);
        let view_mode = if page_count > LARGE_DOC_BOUNDARY_DEFAULT_THRESHOLD {
            PreviewViewMode::SplitBoundaries
        } else {
            PreviewViewMode::AllPages
        };
        let target_dir = default_target_dir_string(source_path.as_deref());
        let master_filename = default_master_filename(source_path.as_deref());

        let mut state = Self {
            pkg,
            layout,
            fonts,
            source_path,
            is_already_master,
            dark_canvas,
            movable_len,
            page_count,
            page_infos,
            assessment: assessment.clone(),
            strategy,
            fixed_interval_pages,
            fixed_interval_text: fixed_interval_pages.to_string(),
            splits,
            selected_split_index,
            keep_preamble: assessment.keep_preamble_default,
            view_mode,
            go_to_page_text: "1".to_owned(),
            target_dir,
            master_filename,
            prefix: String::new(),
            folder_layout: MasterFolderLayout::SubdocsInSubfolder,
            subfolder_name: DEFAULT_SUBDOCS_SUBFOLDER.to_owned(),
            open_after_create: true,
            overwrite_existing: false,
            planned_paths: Err(String::new()),
            is_converting: false,
            validation_error: None,
            thumbnails: PageThumbnailCache::default(),
            grid_scroll_handle: UniformListScrollHandle::new(),
            boundary_scroll_handle: UniformListScrollHandle::new(),
            visible_grid_rows: Rc::new(RefCell::new(None)),
            visible_boundary_rows: Rc::new(RefCell::new(None)),
        };
        state.refresh_derived_paths();
        state
    }

    /// Switches split strategy and recomputes split segments when not `Custom`.
    pub fn select_strategy(&mut self, strategy: SplitStrategy) {
        self.strategy = strategy;
        if let SplitStrategy::PageInterval(n) = strategy {
            let clamped = n.clamp(1, MAX_FIXED_INTERVAL_PAGES);
            self.fixed_interval_pages = clamped;
            self.fixed_interval_text = clamped.to_string();
        }
        if strategy != SplitStrategy::Custom {
            self.splits =
                compute_splits_for_strategy_opt(&self.pkg, self.layout.as_deref(), strategy);
            self.selected_split_index = (!self.splits.is_empty()).then_some(0);
        }
        self.validation_error = None;
        self.refresh_derived_paths();
    }

    /// Updates fixed page interval `N` and recomputes splits under `PageInterval(N)`.
    pub fn set_fixed_interval_pages(&mut self, pages: usize) {
        let clamped = pages.clamp(1, MAX_FIXED_INTERVAL_PAGES);
        self.fixed_interval_pages = clamped;
        self.fixed_interval_text = clamped.to_string();
        self.select_strategy(SplitStrategy::PageInterval(clamped));
    }

    /// Restores the initial recommended splits, strategy, and preamble toggle.
    pub fn reset_to_suggested(&mut self) {
        self.strategy = self.assessment.recommended_strategy;
        self.fixed_interval_pages = match self.strategy {
            SplitStrategy::PageInterval(n) => n.clamp(1, MAX_FIXED_INTERVAL_PAGES),
            _ => DEFAULT_FIXED_INTERVAL_PAGES,
        };
        self.fixed_interval_text = self.fixed_interval_pages.to_string();
        self.splits = self.assessment.suggested_splits.clone();
        self.keep_preamble = self.assessment.keep_preamble_default;
        self.selected_split_index = (!self.splits.is_empty()).then_some(0);
        self.validation_error = None;
        self.refresh_derived_paths();
    }

    /// Updates `keep_preamble` without altering splits.
    pub fn set_keep_preamble(&mut self, keep: bool) {
        self.keep_preamble = keep;
        self.validation_error = None;
    }

    /// Updates `folder_layout` and keeps default subfolder names aligned when uncustomized.
    pub fn set_folder_layout(&mut self, layout: MasterFolderLayout) {
        self.folder_layout = layout;
        let trimmed = self.subfolder_name.trim();
        if layout == MasterFolderLayout::AllInSubfolder
            && (trimmed.is_empty() || trimmed == DEFAULT_SUBDOCS_SUBFOLDER)
        {
            self.subfolder_name = DEFAULT_ALL_SUBFOLDER.to_owned();
        } else if layout == MasterFolderLayout::SubdocsInSubfolder
            && (trimmed.is_empty() || trimmed == DEFAULT_ALL_SUBFOLDER)
        {
            self.subfolder_name = DEFAULT_SUBDOCS_SUBFOLDER.to_owned();
        }
        self.validation_error = None;
        self.refresh_derived_paths();
    }

    /// Recomputes live subdocument filenames and output directory paths.
    pub fn refresh_derived_paths(&mut self) {
        if self.target_dir.trim().is_empty() || self.splits.is_empty() {
            self.planned_paths = Err(String::new());
            return;
        }
        let headings: Vec<String> = self
            .splits
            .iter()
            .map(|s| s.heading_title.clone())
            .collect();
        self.planned_paths = derive_master_conversion_paths(
            Path::new(self.target_dir.trim()),
            self.folder_layout,
            self.subfolder_name.trim(),
            self.prefix.trim(),
            self.master_filename.trim(),
            &headings,
        )
        .map_err(|e| e.to_string());
    }

    /// Returns `true` when split `split_idx` can shift by `delta_pages` (`-1` or `+1`) to a valid non-continuation page.
    #[must_use]
    pub fn can_shift_split(&self, split_idx: usize, delta_pages: isize) -> bool {
        self.find_shift_target_page(split_idx, delta_pages)
            .is_some()
    }

    /// Shifts split `split_idx` backward (`delta_pages < 0`) or forward (`delta_pages > 0`) to the nearest non-continuation page.
    pub fn shift_split_by_pages(&mut self, split_idx: usize, delta_pages: isize) -> bool {
        let Some(target_page) = self.find_shift_target_page(split_idx, delta_pages) else {
            return false;
        };
        let Some(info) = self.page_infos.get(target_page) else {
            return false;
        };
        let Some(block_idx) = info.first_new_block_idx else {
            return false;
        };
        let title = info
            .heading_title
            .clone()
            .unwrap_or_else(|| extract_block_title(&self.pkg, block_idx, split_idx + 1));
        let level = info.heading_level;
        if let Some(split) = self.splits.get_mut(split_idx) {
            split.start_block_idx = block_idx;
            split.page_index = target_page;
            split.heading_title = title;
            split.heading_level = level;
        }
        self.strategy = SplitStrategy::Custom;
        self.selected_split_index = Some(split_idx);
        self.validation_error = None;
        self.refresh_derived_paths();
        true
    }

    /// Removes split `split_idx` and adjusts selection.
    pub fn remove_split(&mut self, split_idx: usize) {
        if split_idx >= self.splits.len() {
            return;
        }
        self.splits.remove(split_idx);
        self.strategy = SplitStrategy::Custom;
        self.selected_split_index = if self.splits.is_empty() {
            None
        } else {
            Some(split_idx.min(self.splits.len() - 1))
        };
        self.validation_error = None;
        self.refresh_derived_paths();
    }

    /// Toggles a split boundary at zero-based `page_index`.
    ///
    /// Returns `Ok(true)` when added, `Ok(false)` when removed, or `Err` on continuation pages / 64-subdoc cap.
    pub fn toggle_split_at_page(
        &mut self,
        page_index: usize,
        cat: &Catalog,
    ) -> Result<bool, String> {
        let Some(info) = self.page_infos.get(page_index) else {
            return Err(cat.translate("dialogs.convertMaster.continuationPageHint"));
        };
        if info.is_continuation_only {
            let msg = cat.translate("dialogs.convertMaster.continuationPageHint");
            self.validation_error = Some(msg.clone());
            return Err(msg);
        }
        let Some(block_idx) = info.first_new_block_idx else {
            let msg = cat.translate("dialogs.convertMaster.continuationPageHint");
            self.validation_error = Some(msg.clone());
            return Err(msg);
        };

        if let Some(existing_idx) = self
            .splits
            .iter()
            .position(|s| s.start_block_idx == block_idx || s.page_index == page_index)
        {
            self.remove_split(existing_idx);
            return Ok(false);
        }

        if self.splits.len() >= MAX_MASTER_SUBDOCS {
            let max_str = MAX_MASTER_SUBDOCS.to_string();
            let msg = fmt_key(
                cat,
                "dialogs.convertMaster.errorMaxSubdocs",
                &[("max", &max_str)],
            );
            self.validation_error = Some(msg.clone());
            return Err(msg);
        }

        let insert_pos = self
            .splits
            .partition_point(|s| s.start_block_idx < block_idx);
        let heading_title = info
            .heading_title
            .clone()
            .unwrap_or_else(|| extract_block_title(&self.pkg, block_idx, insert_pos + 1));
        self.splits.insert(
            insert_pos,
            SuggestedSplit {
                start_block_idx: block_idx,
                page_index,
                heading_title,
                heading_level: info.heading_level,
            },
        );
        self.strategy = SplitStrategy::Custom;
        self.selected_split_index = Some(insert_pos);
        self.validation_error = None;
        self.refresh_derived_paths();
        Ok(true)
    }

    /// Returns the split index whose `page_index` matches `page_index`, if any.
    #[must_use]
    pub fn split_index_for_page(&self, page_index: usize) -> Option<usize> {
        self.splits.iter().position(|s| s.page_index == page_index)
    }

    /// Returns 1-based `(start_page, end_page, page_count)` for subdocument `split_idx`.
    #[must_use]
    pub fn subdoc_page_range(&self, split_idx: usize) -> (usize, usize, usize) {
        let Some(split) = self.splits.get(split_idx) else {
            return (1, 1, 1);
        };
        let start_page = (split.page_index + 1).min(self.page_count);
        let end_page = if let Some(next_split) = self.splits.get(split_idx + 1) {
            let next_start = (next_split.page_index + 1).min(self.page_count);
            if next_start > start_page {
                next_start - 1
            } else {
                start_page
            }
        } else {
            self.page_count.max(start_page)
        };
        let count = end_page.saturating_sub(start_page) + 1;
        (start_page, end_page, count)
    }

    /// Returns 1-based `(start_page, end_page, page_count)` for the front matter row when preamble exists.
    #[must_use]
    pub fn front_matter_page_range(&self) -> Option<(usize, usize, usize)> {
        if !self.keep_preamble {
            return None;
        }
        let first = self.splits.first()?;
        if first.start_block_idx == 0 {
            return None;
        }
        let end_page = first.page_index.max(1).min(self.page_count);
        Some((1, end_page, end_page))
    }

    /// Returns `(prev_page_index_opt, start_page_index)` for the currently selected split boundary.
    #[must_use]
    pub fn selected_boundary_pages(&self) -> Option<(Option<usize>, usize)> {
        let idx = self.selected_split_index?;
        let split = self.splits.get(idx)?;
        let prev = (split.page_index > 0).then_some(split.page_index - 1);
        Some((prev, split.page_index))
    }

    /// Returns prioritized page indices requiring thumbnail rasterization.
    #[must_use]
    pub fn wanted_thumbnail_pages(&self) -> Vec<usize> {
        let Some(layout) = self.layout.as_ref() else {
            return Vec::new();
        };
        let total = layout.pages.len();
        if total == 0 {
            return Vec::new();
        }
        let mut wanted = Vec::new();
        let mut push_unique = |p: usize| {
            if p < total && !wanted.contains(&p) {
                wanted.push(p);
            }
        };

        if let Some((prev_opt, start_p)) = self.selected_boundary_pages() {
            if let Some(prev_p) = prev_opt {
                push_unique(prev_p);
            }
            push_unique(start_p);
        }

        match self.view_mode {
            PreviewViewMode::AllPages => {
                let row_range = self
                    .visible_grid_rows
                    .borrow()
                    .clone()
                    .unwrap_or(0..3.min(total.div_ceil(GRID_COLUMNS)));
                let start_row = row_range.start;
                let end_row = row_range.end.saturating_add(1);
                for row in start_row..end_row {
                    for col in 0..GRID_COLUMNS {
                        let page = row * GRID_COLUMNS + col;
                        if page < total {
                            push_unique(page);
                        }
                    }
                }
            }
            PreviewViewMode::SplitBoundaries => {
                let row_range = self
                    .visible_boundary_rows
                    .borrow()
                    .clone()
                    .unwrap_or(0..6.min(self.splits.len()));
                let end_row = row_range.end.saturating_add(1).min(self.splits.len());
                for idx in row_range.start..end_row {
                    if let Some(split) = self.splits.get(idx) {
                        if split.page_index > 0 {
                            push_unique(split.page_index - 1);
                        }
                        push_unique(split.page_index);
                    }
                }
            }
        }
        wanted
    }

    /// Validates conversion settings, target paths, source-file collision, and overwrite rules.
    pub fn validate(&self, cat: &Catalog) -> Result<PlannedConversionPaths, String> {
        if self.is_already_master {
            return Err(cat.translate("dialogs.convertMaster.errorAlreadyMaster"));
        }
        if self.splits.is_empty() {
            return Err(cat.translate("dialogs.convertMaster.errorNoSplits"));
        }
        if self.splits.len() > MAX_MASTER_SUBDOCS {
            let max_str = MAX_MASTER_SUBDOCS.to_string();
            return Err(fmt_key(
                cat,
                "dialogs.convertMaster.errorMaxSubdocs",
                &[("max", &max_str)],
            ));
        }
        if self.target_dir.trim().is_empty() {
            return Err(cat.translate("dialogs.convertMaster.errorFolderRequired"));
        }

        let headings: Vec<String> = self
            .splits
            .iter()
            .map(|s| s.heading_title.clone())
            .collect();
        let planned = derive_master_conversion_paths(
            Path::new(self.target_dir.trim()),
            self.folder_layout,
            self.subfolder_name.trim(),
            self.prefix.trim(),
            self.master_filename.trim(),
            &headings,
        )
        .map_err(|e| e.to_string())?;

        if let Some(source_path) = self.source_path.as_deref() {
            let collides = std::iter::once(planned.master_path.as_path())
                .chain(planned.subdocs.iter().map(|s| s.full_path.as_path()))
                .any(|candidate| paths_refer_to_same_file(source_path, candidate));
            if collides {
                return Err(cat.translate("dialogs.convertMaster.errorOriginalCollision"));
            }
        }

        if !self.overwrite_existing {
            let exists_any = planned.master_path.exists()
                || planned.subdocs.iter().any(|s| s.full_path.exists());
            if exists_any {
                return Err(cat.translate("dialogs.convertMaster.errorExists"));
            }
        }

        Ok(planned)
    }

    /// Builds JSON parameters for the `master.convertToMaster` engine command.
    #[must_use]
    pub fn to_command_params(&self) -> serde_json::Value {
        let layout_str = match self.folder_layout {
            MasterFolderLayout::SameFolder => "sameFolder",
            MasterFolderLayout::AllInSubfolder => "allInSubfolder",
            MasterFolderLayout::SubdocsInSubfolder => "subdocsInSubfolder",
        };
        let split_blocks: Vec<usize> = self.splits.iter().map(|s| s.start_block_idx).collect();
        json!({
            "targetDir": self.target_dir.trim(),
            "folderLayout": layout_str,
            "subfolderName": self.subfolder_name.trim(),
            "masterFilename": self.master_filename.trim(),
            "prefix": self.prefix.trim(),
            "splitStartBlocks": split_blocks,
            "keepPreambleInMaster": self.keep_preamble,
            "overwriteExisting": self.overwrite_existing,
        })
    }

    /// Drops all cached thumbnail textures into `drops`.
    pub fn clear_thumbnails(&mut self, drops: &mut Vec<Arc<RenderImage>>) {
        self.thumbnails.clear(drops);
    }

    pub(super) fn find_shift_target_page(
        &self,
        split_idx: usize,
        delta_pages: isize,
    ) -> Option<usize> {
        if delta_pages == 0 || self.page_infos.is_empty() {
            return None;
        }
        let split = self.splits.get(split_idx)?;
        let min_block = split_idx
            .checked_sub(1)
            .and_then(|prev| self.splits.get(prev))
            .map(|s| s.start_block_idx);
        let max_block = self.splits.get(split_idx + 1).map(|s| s.start_block_idx);

        let cur = split.page_index;
        let is_valid_page = |p: usize| -> bool {
            let Some(info) = self.page_infos.get(p) else {
                return false;
            };
            if info.is_continuation_only {
                return false;
            }
            let Some(b_idx) = info.first_new_block_idx else {
                return false;
            };
            if min_block.is_some_and(|min_b| b_idx <= min_b) {
                return false;
            }
            if max_block.is_some_and(|max_b| b_idx >= max_b) {
                return false;
            }
            true
        };

        if delta_pages < 0 {
            let start = cur.checked_sub(1)?;
            (0..=start).rev().find(|&p| is_valid_page(p))
        } else {
            let start = cur.saturating_add(1);
            (start..self.page_infos.len()).find(|&p| is_valid_page(p))
        }
    }
}
