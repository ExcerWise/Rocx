use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReviewUiKey {
    pub(super) doc_id: DocumentId,
    pub(super) revision: RevisionId,
    pub(super) markup_mode: MarkupViewMode,
    pub(super) markup_filter_hash: u64,
    pub(super) active_change_id: Option<RevisionChangeId>,
    pub(super) active_comment_id: Option<String>,
    pub(super) locale: Locale,
    pub(super) layout_ptr: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VersionPaneKey {
    pub(super) doc_id: DocumentId,
    pub(super) source_path: Option<PathBuf>,
    pub(super) locale: Locale,
    pub(super) can_save_named: bool,
    pub(super) can_restore: bool,
    pub(super) epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CommentBalloonCacheKey {
    pub(super) doc_id: DocumentId,
    pub(super) revision: RevisionId,
    pub(super) layout_ptr: usize,
    pub(super) viewport_width_bits: u64,
    pub(super) zoom_bits: u64,
    pub(super) scale_bits: u32,
    pub(super) markup_mode: MarkupViewMode,
    pub(super) markup_filter_hash: u64,
    pub(super) active_comment_id: Option<String>,
    pub(super) is_rtl: bool,
    pub(super) viewport_config: ViewportLayoutConfig,
}

/// Unified memoized cache for revision inventory, comment threads, side-pane models, and margin balloons.
#[derive(Debug, Default)]
pub(crate) struct ReviewUiCache {
    pub(super) inv_key: Option<(DocumentId, RevisionId)>,
    pub(super) inventory: RevisionInventory,
    pub(super) reviewers: Vec<String>,
    pub(super) author_colors: BTreeMap<String, AuthorColorIndex>,
    pub(super) comment_threads: Vec<CommentThread>,
    pub(super) ui_key: Option<ReviewUiKey>,
    pub(super) comments_model: CommentsPaneModel,
    pub(super) reviewing_model: ReviewingPaneModel,
    #[cfg(test)]
    pub(super) balloon_key: Option<CommentBalloonCacheKey>,
    #[cfg(test)]
    pub(super) comment_balloons: Vec<CanvasCommentBalloon>,
    pub(super) icon_key: Option<CommentBalloonCacheKey>,
    pub(super) comment_icons: Vec<CanvasCommentIcon>,
    #[cfg(test)]
    pub(super) scans: usize,
    #[cfg(test)]
    pub(super) model_rebuilds: usize,
    #[cfg(test)]
    pub(super) balloon_layouts: usize,
}

impl ReviewUiCache {
    /// Synchronizes cached inventory and side-pane models using `session`'s cached layout, if present.
    pub(crate) fn sync(
        &mut self,
        session: &EditorSession,
    ) -> (&[String], &BTreeMap<String, AuthorColorIndex>) {
        self.sync_with_layout(session, session.cached_layout())
    }

    /// Synchronizes cached inventory on `(DocumentId, RevisionId)` and pane models on the full UI key.
    pub(crate) fn sync_with_layout(
        &mut self,
        session: &EditorSession,
        layout: Option<&Arc<DocumentLayout>>,
    ) -> (&[String], &BTreeMap<String, AuthorColorIndex>) {
        let rev_key = (session.document_id().clone(), session.store().revision());
        if self.inv_key.as_ref() != Some(&rev_key) {
            self.rescan_inventory_and_threads(session);
            self.inv_key = Some(rev_key.clone());
            self.ui_key = None;
            #[cfg(test)]
            {
                self.balloon_key = None;
            }
            self.icon_key = None;
            #[cfg(test)]
            {
                self.scans = self.scans.saturating_add(1);
            }
        }

        let next_ui_key = ReviewUiKey {
            doc_id: rev_key.0,
            revision: rev_key.1,
            markup_mode: session.markup_mode(),
            markup_filter_hash: session.markup_filter().fingerprint(),
            active_change_id: session.active_change_id(),
            active_comment_id: session.active_comment_id().map(str::to_owned),
            locale: session.locale(),
            layout_ptr: layout.map_or(0usize, |arc| Arc::as_ptr(arc) as usize),
        };
        if self.ui_key.as_ref() != Some(&next_ui_key) {
            project_thread_anchors_from_layout(&mut self.comment_threads, layout.map(Arc::as_ref));
            self.comments_model = CommentsPaneModel::from_threads(
                session,
                &self.comment_threads,
                &self.author_colors,
            );
            self.reviewing_model = ReviewingPaneModel::from_inventory(session, &self.inventory);
            self.ui_key = Some(next_ui_key);
            #[cfg(test)]
            {
                self.model_rebuilds = self.model_rebuilds.saturating_add(1);
            }
        }
        (&self.reviewers, &self.author_colors)
    }

    /// Returns memoized laid-out margin comment balloons for `(layout, geometry)` and current view filters.
    #[cfg(test)]
    pub(crate) fn sync_balloons(
        &mut self,
        session: &EditorSession,
        layout: &Arc<DocumentLayout>,
        geometry: &DocumentViewportGeometry,
    ) -> Vec<CanvasCommentBalloon> {
        let key = CommentBalloonCacheKey {
            doc_id: session.document_id().clone(),
            revision: session.store().revision(),
            layout_ptr: Arc::as_ptr(layout) as usize,
            viewport_width_bits: geometry.total_width_px.to_bits(),
            zoom_bits: geometry.zoom.to_bits(),
            scale_bits: geometry.scale_factor.to_bits(),
            markup_mode: session.markup_mode(),
            markup_filter_hash: session.markup_filter().fingerprint(),
            active_comment_id: session.active_comment_id().map(str::to_owned),
            is_rtl: session.direction().is_rtl(),
            viewport_config: geometry.config,
        };
        if self.balloon_key.as_ref() != Some(&key) {
            let _ = self.sync_with_layout(session, Some(layout));
            let comment_anchors: Vec<(usize, PageCommentAnchor)> = layout
                .pages
                .iter()
                .flat_map(|page| {
                    page.comment_anchors
                        .iter()
                        .cloned()
                        .map(move |anchor| (page.page_index, anchor))
                })
                .collect();
            self.comment_balloons = layout_margin_comment_balloons(
                &self.comment_threads,
                &comment_anchors,
                geometry,
                session.markup_mode(),
                session.markup_filter(),
                session.active_comment_id(),
                session.direction().is_rtl(),
            );
            self.balloon_key = Some(key);
            self.balloon_layouts = self.balloon_layouts.saturating_add(1);
        }
        self.comment_balloons.clone()
    }

    /// Returns memoized right-page-border comment icons for `(layout, geometry)` and current view filters.
    pub(crate) fn sync_comment_icons(
        &mut self,
        session: &EditorSession,
        layout: &Arc<DocumentLayout>,
        geometry: &DocumentViewportGeometry,
    ) -> Vec<CanvasCommentIcon> {
        let key = CommentBalloonCacheKey {
            doc_id: session.document_id().clone(),
            revision: session.store().revision(),
            layout_ptr: Arc::as_ptr(layout) as usize,
            viewport_width_bits: geometry.total_width_px.to_bits(),
            zoom_bits: geometry.zoom.to_bits(),
            scale_bits: geometry.scale_factor.to_bits(),
            markup_mode: session.markup_mode(),
            markup_filter_hash: session.markup_filter().fingerprint(),
            active_comment_id: session.active_comment_id().map(str::to_owned),
            is_rtl: session.direction().is_rtl(),
            viewport_config: geometry.config,
        };
        if self.icon_key.as_ref() != Some(&key) {
            let _ = self.sync_with_layout(session, Some(layout));
            let comment_anchors: Vec<(usize, PageCommentAnchor)> = layout
                .pages
                .iter()
                .flat_map(|page| {
                    page.comment_anchors
                        .iter()
                        .cloned()
                        .map(move |anchor| (page.page_index, anchor))
                })
                .collect();
            self.comment_icons = layout_page_border_comment_icons(
                &self.comment_threads,
                &comment_anchors,
                geometry,
                session.markup_mode(),
                session.markup_filter(),
                session.active_comment_id(),
            );
            self.icon_key = Some(key);
        }
        self.comment_icons.clone()
    }

    pub(super) fn rescan_inventory_and_threads(&mut self, session: &EditorSession) {
        match RevisionInventory::scan(session.package()) {
            Ok(inv) => {
                let mut names: BTreeSet<String> = inv
                    .author_colors
                    .keys()
                    .filter(|name| !name.trim().is_empty())
                    .cloned()
                    .collect();
                for name in &inv.reviewers {
                    if !name.trim().is_empty() {
                        names.insert(name.clone());
                    }
                }
                self.reviewers = names.into_iter().collect();
                self.author_colors = inv.author_colors.clone();
                self.inventory = inv;
            }
            Err(_) => {
                self.inventory = RevisionInventory::default();
                self.reviewers.clear();
                self.author_colors.clear();
            }
        }
        self.comment_threads =
            CommentService::list_threads(session.package(), None).unwrap_or_default();
    }

    /// Forces a fresh `RevisionInventory`, comment-thread, model, and icon scan on the next sync.
    pub(crate) fn invalidate(&mut self) {
        self.inv_key = None;
        self.ui_key = None;
        #[cfg(test)]
        {
            self.balloon_key = None;
        }
        self.icon_key = None;
    }

    #[must_use]
    pub(crate) fn reviewers(&self) -> &[String] {
        &self.reviewers
    }

    #[must_use]
    pub(crate) fn author_colors(&self) -> &BTreeMap<String, AuthorColorIndex> {
        &self.author_colors
    }

    #[must_use]
    pub(crate) fn comment_threads(&self) -> &[CommentThread] {
        &self.comment_threads
    }

    #[must_use]
    pub(crate) const fn comments_model(&self) -> &CommentsPaneModel {
        &self.comments_model
    }

    #[must_use]
    pub(crate) const fn reviewing_model(&self) -> &ReviewingPaneModel {
        &self.reviewing_model
    }

    #[cfg(test)]
    pub(crate) const fn scan_count(&self) -> usize {
        self.scans
    }

    #[cfg(test)]
    pub(crate) const fn model_rebuild_count(&self) -> usize {
        self.model_rebuilds
    }

    #[cfg(test)]
    pub(crate) const fn balloon_layout_count(&self) -> usize {
        self.balloon_layouts
    }
}
