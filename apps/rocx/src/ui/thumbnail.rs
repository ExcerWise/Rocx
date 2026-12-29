use super::*;

impl AppWorkspaceView {
    pub(super) fn visible_thumbnail_window(
        &self,
        total_pages: usize,
        window: &Window,
    ) -> (usize, Range<usize>) {
        let viewport_size = self.current_workspace_split_size(Some(window));
        let pane_inner_w =
            navigation_pane_inner_width_px(&self.state.chrome.pane_layout, viewport_size);
        let columns = thumbnail_columns_for_width(pane_inner_w);
        let scroll_y = (-f32::from(self.thumb_scroll_handle.offset().y)).max(0.0);
        let raw_h = f32::from(self.thumb_scroll_handle.bounds().size.height);
        let viewport_h = if raw_h > 1.0 {
            raw_h
        } else {
            DEFAULT_THUMBNAIL_VIEWPORT_HEIGHT_PX
        };
        let range = visible_thumbnail_grid_range(
            total_pages,
            scroll_y,
            viewport_h,
            THUMBNAIL_ITEM_HEIGHT_PX + THUMBNAIL_ROW_GAP_PX,
            thumbnail_overscan_rows_for_columns(columns),
            columns,
        );
        (columns, range)
    }

    pub(super) fn sync_find_and_thumbnail_caches(
        &mut self,
        doc_id: DocumentId,
        rev: RevisionId,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.chrome.is_panel_open(ActivePanel::Navigation) {
            return;
        }
        match self.nav_tab {
            NavigationTabKind::Find => self.sync_find_matches(doc_id, rev),
            NavigationTabKind::Pages => self.sync_page_thumbnails(doc_id, window, cx),
            NavigationTabKind::Headings | NavigationTabKind::Objects => {}
        }
    }

    pub(in crate::ui) fn sync_find_matches(&mut self, doc_id: DocumentId, rev: RevisionId) {
        if !self
            .state
            .chrome
            .feature_visibility
            .is_enabled(crate::feature_groups::FeatureGroup::Reviewing)
        {
            self.find_search_comments = false;
            self.dialog_host.find_replace.normalize_review_scope(false);
        }
        let q = self.find_query.clone();
        let key = (
            doc_id,
            rev,
            self.state.session.selection().story().clone(),
            q.clone(),
            self.find_match_case,
            self.find_whole_word,
            self.find_match_mode,
            self.find_search_comments,
        );
        if self.find_key.as_ref() != Some(&key) {
            let req = QuickFindRequest {
                query: &q,
                match_case: self.find_match_case,
                whole_word: self.find_whole_word,
                match_mode: self.find_match_mode,
                search_comments: self.find_search_comments,
            };
            match compute_quick_find_matches(&self.state.session, &req) {
                Ok(hits) => {
                    self.find_matches = hits;
                    self.find_error = None;
                }
                Err(err) => {
                    self.find_matches.clear();
                    self.find_error = Some(err);
                }
            }
            if self.active_find_index >= self.find_matches.len() {
                self.active_find_index = 0;
            }
            self.find_key = Some(key);
        }
    }

    pub(super) fn sync_page_thumbnails(
        &mut self,
        doc_id: DocumentId,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.thumb_doc_id.as_ref() != Some(&doc_id) {
            self.thumb_doc_id = Some(doc_id);
            self.thumb_cache.clear();
            self.thumb_debounce_task = None;
            self.thumb_debounce_generation = self.thumb_debounce_generation.wrapping_add(1);
            self.thumb_scroll_handle.set_offset(point(px(0.0), px(0.0)));
        }
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        let (_, visible_range) = self.visible_thumbnail_window(layout.pages.len(), window);
        let pkg = self.state.session.package();
        let mut paint_options = canvas_paint_options_for_package(&self.state, pkg);
        apply_redaction_preview_to_paint_options(
            &mut paint_options,
            &self.state,
            &layout,
            pkg,
            self.dialog_host.redaction.show_preview,
        );
        let rev = self.state.session.store().revision();
        self.paint_cache
            .sync_revision_arc(rev, &layout, &paint_options);
        let visible_indices: Vec<usize> = visible_range.clone().collect();
        let _ = self.paint_cache.ensure_pages_painted(
            &visible_indices,
            &layout,
            pkg,
            self.state.session.fonts(),
            &paint_options,
        );
        let show_marks = self.state.chrome.show_paragraph_marks;
        self.thumb_cache.prune_deleted_pages(layout.pages.len());
        for page_index in visible_range.clone() {
            if let Some(&list_hash) = self.paint_cache.page_hashes().get(page_index)
                && list_hash != 0
            {
                let key = ThumbnailKey::new(page_index, list_hash, show_marks);
                let _ = self.thumb_cache.get_and_touch(&key);
            }
        }
        let plans = plan_missing_thumbnails(
            visible_range,
            self.paint_cache.page_hashes(),
            &self.thumb_cache,
            show_marks,
        );
        let mut dirty_cached_jobs = Vec::new();
        for plan in plans {
            if let Some((page_list, list_hash)) = self.paint_cache.page(plan.page_index)
                && list_hash == plan.list_hash
                && let Some(page_layout) = layout.pages.get(plan.page_index)
            {
                let key = ThumbnailKey::new(plan.page_index, list_hash, show_marks);
                if self.thumb_cache.has_cached_page(plan.page_index) {
                    dirty_cached_jobs.push((key, Arc::clone(page_layout), page_list));
                } else {
                    self.spawn_thumbnail_rasterization(key, Arc::clone(page_layout), page_list, cx);
                }
            }
        }
        if dirty_cached_jobs.is_empty() {
            self.thumb_debounce_task = None;
            self.thumb_debounce_generation = self.thumb_debounce_generation.wrapping_add(1);
        } else {
            self.schedule_debounced_thumbnail_rasterization(dirty_cached_jobs, cx);
        }
    }

    pub(super) fn schedule_debounced_thumbnail_rasterization(
        &mut self,
        jobs: Vec<(
            ThumbnailKey,
            Arc<PageLayout>,
            Arc<rocx_paint_ir::PageDisplayList>,
        )>,
        cx: &mut Context<Self>,
    ) {
        const THUMBNAIL_TYPING_DEBOUNCE_MS: u64 = 180;
        self.thumb_debounce_generation = self.thumb_debounce_generation.wrapping_add(1);
        let debounce_gen = self.thumb_debounce_generation;
        self.thumb_debounce_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(THUMBNAIL_TYPING_DEBOUNCE_MS))
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    if view.thumb_debounce_generation != debounce_gen {
                        return;
                    }
                    view.thumb_debounce_task = None;
                    for (key, page_layout, page_list) in jobs {
                        if view.paint_cache.page_hashes().get(key.page_index)
                            == Some(&key.display_list_hash)
                            && key.show_formatting_marks == view.state.chrome.show_paragraph_marks
                        {
                            view.spawn_thumbnail_rasterization(key, page_layout, page_list, cx);
                        }
                    }
                });
            });
        }));
    }

    pub(super) fn spawn_thumbnail_rasterization(
        &mut self,
        key: ThumbnailKey,
        page_layout: Arc<PageLayout>,
        page_list: Arc<rocx_paint_ir::PageDisplayList>,
        cx: &mut Context<Self>,
    ) {
        if !self.thumb_cache.mark_in_flight(key) {
            return;
        }
        let (scale, width_px, height_px) = thumbnail_raster_geometry(&page_layout);
        let req = TileRequest {
            scale_factor: scale,
            origin_px: (0, 0),
            width_px,
            height_px,
        };
        let fonts = self.state.session.fonts_arc().clone();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rendered =
                        rasterize_page_tile(&page_list, &req, &FontRegistryGlyphProvider(&fonts))
                            .ok()?;
                    rgba_tile_into_render_image(rendered).ok()
                })
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    if view.thumb_cache.accept_rasterized(
                        key,
                        result,
                        view.paint_cache.page_hashes(),
                        view.state.chrome.show_paragraph_marks,
                    ) {
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    pub(super) fn build_thumbnail_items(
        &self,
        layout: Option<&DocumentLayout>,
        visible_range: Range<usize>,
    ) -> Vec<PageThumbnailItem> {
        let Some(layout) = layout else {
            return Vec::new();
        };
        build_thumbnail_items_with_hashes(
            layout,
            visible_range,
            self.paint_cache.page_hashes(),
            &self.thumb_cache,
            self.state.chrome.show_paragraph_marks,
        )
    }

    pub(super) fn make_slot_dispatcher(
        &self,
        cx: &Context<Self>,
    ) -> crate::ui::slot_widgets::SlotDispatcher {
        let weak = cx.entity().downgrade();
        Rc::new(move |slot_id, val, window, app| {
            let _ = weak.update(app, |view, cx| {
                view.activate_chrome_slot(slot_id, val, window, cx);
            });
        })
    }
}
