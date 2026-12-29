use super::*;

impl AppWorkspaceView {
    pub(super) fn set_recent_preview_size(
        &mut self,
        size: DocumentPreviewSize,
        cx: &mut Context<Self>,
    ) {
        if self.state.settings.recent_preview_size != size {
            self.state.settings.recent_preview_size = size;
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    pub(super) fn set_templates_preview_size(
        &mut self,
        size: DocumentPreviewSize,
        cx: &mut Context<Self>,
    ) {
        if self.state.settings.templates_preview_size != size {
            self.state.settings.templates_preview_size = size;
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    pub(super) fn set_document_library_preview_size(
        &mut self,
        size: DocumentPreviewSize,
        cx: &mut Context<Self>,
    ) {
        if self.state.settings.document_library.preview_size != size {
            self.state.settings.document_library.preview_size = size;
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    pub(super) fn handle_library_card_click(
        &mut self,
        path: PathBuf,
        modifiers: Modifiers,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if click_count >= 2 {
            self.state
                .chrome
                .document_library
                .select_single(path.clone());
            self.document_library_open_paths(vec![path], window, cx);
            return;
        }
        if modifiers.secondary(cx) {
            self.state.chrome.document_library.toggle_select(path);
        } else if modifiers.shift {
            let model = self.build_projected_library_model();
            self.state
                .chrome
                .document_library
                .select_range(&model.visible_paths_order, &path);
        } else {
            self.state.chrome.document_library.select_single(path);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    pub(super) fn can_replace_current_window_silently(&self) -> bool {
        !self.state.is_dirty()
            && self.state.session.lifecycle().source_path.is_none()
            && rocx_commands::compute_package_text_summary(self.state.session.package()).char_count
                == 0
    }

    pub(super) fn validate_library_open_path(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> bool {
        if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            self.state.chrome.set_status_banner(
                crate::state::StatusBannerKind::Error,
                catalog(self.state.session.locale()).translate("canvas.dropReasonSymlink"),
            );
            cx.notify();
            return false;
        }
        if let Err(err) = self.state.session.sandbox().resolve_read_path(path) {
            self.state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            cx.notify();
            return false;
        }
        true
    }

    pub(super) fn document_library_open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = dialogs::multi_open_dialog::dedup_paths_preserving_order(paths);
        if paths.is_empty() {
            return;
        }
        if paths.len() == 1 {
            self.open_document_path(paths[0].clone(), window, cx);
            return;
        }
        if self.can_replace_current_window_silently() {
            let first = paths[0].clone();
            let rest = &paths[1..];
            if !rest.is_empty() {
                self.launch_paths_in_new_editors(rest);
            }
            self.open_document_path(first, window, cx);
        } else {
            self.launch_paths_in_new_editors(&paths);
            self.close_document_library(window, cx);
        }
    }

    pub(super) fn document_library_open_as_copy_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = dialogs::multi_open_dialog::dedup_paths_preserving_order(paths);
        if paths.is_empty() {
            return;
        }
        if paths.len() == 1 {
            self.open_document_as_copy_path(paths[0].clone(), window, cx);
            return;
        }
        if self.can_replace_current_window_silently() {
            let first = paths[0].clone();
            let rest = &paths[1..];
            if !rest.is_empty() {
                self.launch_copy_paths_in_new_editors(rest);
            }
            self.open_document_as_copy_path(first, window, cx);
        } else {
            self.launch_copy_paths_in_new_editors(&paths);
            self.close_document_library(window, cx);
        }
    }

    pub(super) fn open_document_as_copy_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.validate_library_open_path(&path, cx) {
            return;
        }
        self.close_backstage(window, cx);
        let action = PendingLifecycleAction::OpenAsCopy { path };
        if self.state.request_dirty_guard(action.clone()) {
            self.execute_pending_lifecycle_action(action, window, cx);
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    pub(super) fn apply_open_as_copy(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match execute_open_file_as_copy(&mut self.state, path) {
            Ok(_) => {
                self.state.chrome.clear_status_banner();
                let focus_target = dismiss_start_screen_state(&mut self.state.chrome);
                self.state.chrome.document_library.return_to_start_screen = false;
                self.reset_document_switch_caches();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                self.apply_backstage_focus(focus_target, window, cx);
            }
            Err(err) => {
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            }
        }
        cx.notify();
    }

    pub(super) fn document_library_create_master_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = dialogs::multi_open_dialog::dedup_paths_preserving_order(paths);
        if paths.len() <= 1 {
            return;
        }
        let has_docx = paths.iter().any(|p| {
            p.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("docx"))
        });
        if !has_docx {
            self.state.chrome.set_status_banner(
                crate::state::StatusBannerKind::Warning,
                catalog(self.state.session.locale())
                    .translate("documentLibrary.createMasterNoDocx"),
            );
            cx.notify();
            return;
        }
        let action = PendingLifecycleAction::CreateMasterDocument { paths };
        if self.state.request_dirty_guard(action.clone()) {
            self.execute_pending_lifecycle_action(action, window, cx);
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    pub(super) fn apply_create_master_from_library(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match dialogs::multi_open_dialog::create_master_document_from_files(&mut self.state, paths)
        {
            Ok((count, master_state)) => {
                self.dialog_host.master_document = master_state;
                self.state.chrome.backstage_open = false;
                let focus_target = dismiss_start_screen_state(&mut self.state.chrome);
                self.state.chrome.document_library.return_to_start_screen = false;
                self.reset_document_switch_caches();
                self.state.sync_chrome_from_session();
                self.state.chrome.active_dialog = ActiveDialog::MasterDocument;
                self.sync_active_dialog_to_window(window, cx);
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                self.apply_backstage_focus(focus_target, window, cx);
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Success,
                    dialogs::multi_open_dialog::format_created_master_banner(
                        self.state.session.locale(),
                        count,
                    ),
                );
            }
            Err(err) => {
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err);
            }
        }
        cx.notify();
    }

    pub(super) fn document_library_hide_paths(
        &mut self,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if hide_documents(&mut self.state.settings.document_library, &paths) > 0 {
            self.library_model = None;
            let model = self.build_projected_library_model();
            self.state
                .chrome
                .document_library
                .prune_selection_to_visible(&model.visible_paths_order);
            self.schedule_library_settings_persist(cx);
            cx.notify();
        }
    }

    pub(super) fn document_library_show_paths(
        &mut self,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        if show_documents(&mut self.state.settings.document_library, &paths) > 0 {
            self.library_model = None;
            self.schedule_library_settings_persist(cx);
            cx.notify();
        }
    }

    pub(super) fn new_from_template_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            self.state.chrome.set_status_banner(
                crate::state::StatusBannerKind::Error,
                catalog(self.state.session.locale()).translate("canvas.dropReasonSymlink"),
            );
            cx.notify();
            return;
        }
        if let Err(err) = self.state.session.sandbox().resolve_read_path(&path) {
            self.state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            cx.notify();
            return;
        }
        self.close_backstage(window, cx);
        let action = PendingLifecycleAction::NewFromTemplate { path: Some(path) };
        if self.state.request_dirty_guard(action.clone()) {
            self.execute_pending_lifecycle_action(action, window, cx);
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    pub(super) fn jump_to_heading_id(
        &mut self,
        para_id: NodeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = jump_caret_to_heading(&mut self.state.session, para_id) {
            self.state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            cx.notify();
            return;
        }
        if let Some(layout) = self.state.session.cached_layout().cloned()
            && let Some(entry) = layout
                .toc_entries
                .iter()
                .find(|e| e.target_paragraph_id == para_id)
        {
            self.scroll_to_page_index(&layout, entry.page_index);
        }
        window.refresh();
        cx.notify();
    }

    pub(super) fn jump_to_page_index(
        &mut self,
        page_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        match jump_caret_to_page(&mut self.state.session, &layout, page_index) {
            Ok(_) => self.scroll_to_page_index(&layout, page_index),
            Err(err) => self
                .state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string()),
        }
        window.refresh();
        cx.notify();
    }

    pub(super) fn jump_to_object_item(
        &mut self,
        item: NavigatorObjectItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match jump_to_navigator_object(&mut self.state.session, &item) {
            Ok(page_opt) => {
                self.state.sync_chrome_from_session();
                self.invalidate_document_caches();
                if let Some(page_idx) = page_opt
                    && let Some(layout) = self.state.session.cached_layout().cloned()
                {
                    self.scroll_to_page_index(&layout, page_idx);
                }
            }
            Err(err) => self
                .state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string()),
        }
        window.refresh();
        cx.notify();
    }

    pub(super) fn active_scroll_handle(&self) -> &ScrollHandle {
        select_split_scroll_handle(
            is_split_view_rendered(&self.state.session),
            self.state.chrome.active_split_pane,
            &self.scroll_handle,
            &self.split_scroll_handle,
        )
    }

    pub(super) fn viewport_layout_config(&self) -> ViewportLayoutConfig {
        let mode = self.state.session.view_mode();
        if mode == DocumentViewMode::PrintPreview {
            return preview_viewport_config(
                self.state.chrome.print_preview.grid,
                self.state.session.direction().is_rtl(),
            );
        }
        let spread_mode = match mode {
            DocumentViewMode::PrintLayout => self.state.session.page_spread_mode(),
            DocumentViewMode::ReadMode => {
                if self.state.session.page_spread_mode() == PageSpreadMode::BookView {
                    PageSpreadMode::BookView
                } else {
                    PageSpreadMode::SinglePage
                }
            }
            _ => PageSpreadMode::SinglePage,
        };
        ViewportLayoutConfig {
            spread_mode,
            hide_whitespace: mode == DocumentViewMode::PrintLayout
                && self.state.session.hide_whitespace(),
            is_rtl: self.state.session.direction().is_rtl(),
            forced_columns: None,
        }
    }

    pub(super) fn scroll_to_page_index(&self, layout: &DocumentLayout, page_index: usize) {
        let handle = self.active_scroll_handle();
        let raw_w = f64::from(f32::from(handle.bounds().size.width));
        let vp_w = if raw_w > 1.0 {
            (raw_w - SCROLLBAR_THICKNESS_PX).max(1.0)
        } else {
            900.0
        };
        let geom = DocumentViewportGeometry::from_layout_with_config(
            layout,
            vp_w,
            self.state.session.zoom(),
            self.last_os_scale,
            self.viewport_layout_config(),
        );
        if let Some(rect) = geom.page_screen_rect(page_index) {
            let cur_x = (-f64::from(f32::from(handle.offset().x))).max(0.0);
            let max_x = (geom.total_width_px - vp_w).max(0.0);
            let next_x = reveal_axis_offset(
                cur_x,
                vp_w,
                rect.screen_x_px,
                rect.screen_x_px + rect.screen_width_px,
                16.0,
                max_x,
            )
            .unwrap_or(cur_x);
            handle.set_offset(point(
                px(-(next_x as f32)),
                px(-(rect.screen_y_px.max(0.0) as f32)),
            ));
        }
    }

    pub(super) fn scroll_to_page_anchor_y(
        &self,
        layout: &DocumentLayout,
        page_index: usize,
        y_pt: f64,
    ) {
        let handle = self.active_scroll_handle();
        let raw_w = f64::from(f32::from(handle.bounds().size.width));
        let vp_w = if raw_w > 1.0 {
            (raw_w - SCROLLBAR_THICKNESS_PX).max(1.0)
        } else {
            900.0
        };
        let geom = DocumentViewportGeometry::from_layout_with_config(
            layout,
            vp_w,
            self.state.session.zoom(),
            self.last_os_scale,
            self.viewport_layout_config(),
        );
        if let Some(rect) = geom.page_screen_rect(page_index) {
            let safe_y_pt = if y_pt.is_finite() { y_pt.max(0.0) } else { 0.0 };
            let target_y_px = (rect.screen_y_px
                + (safe_y_pt - rect.visible_y_min_pt).max(0.0) * geom.zoom
                - 72.0)
                .max(0.0);
            let cur_x = (-f64::from(f32::from(handle.offset().x))).max(0.0);
            let max_x = (geom.total_width_px - vp_w).max(0.0);
            let next_x = reveal_axis_offset(
                cur_x,
                vp_w,
                rect.screen_x_px,
                rect.screen_x_px + rect.screen_width_px,
                16.0,
                max_x,
            )
            .unwrap_or(cur_x);
            handle.set_offset(point(px(-(next_x as f32)), px(-(target_y_px as f32))));
        }
    }

    pub(crate) fn resolve_selection_scroll_target(
        session: &mut EditorSession,
    ) -> Option<(Arc<DocumentLayout>, usize, f64)> {
        let _ = session.ensure_layout();
        let layout = session.cached_layout().cloned()?;
        if let Ok(rects) = session.selection_rects()
            && let Some(first) = rects.into_iter().next()
        {
            return Some((layout, first.page_index, first.rect.y0));
        }
        let caret = session.caret_rect().ok().flatten()?;
        Some((layout, caret.page_index, caret.top_pt))
    }

    pub(crate) fn scroll_to_selection_after_navigation(&mut self) -> Option<usize> {
        let (layout, page_index, y_pt) =
            Self::resolve_selection_scroll_target(&mut self.state.session)?;
        self.scroll_to_page_anchor_y(&layout, page_index, y_pt);
        Some(page_index)
    }

    pub(super) fn scroll_to_caret_after_navigation(&mut self) {
        let _ = self.state.session.ensure_layout();
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        if let Ok(Some(caret)) = self.state.session.caret_rect() {
            self.scroll_to_page_anchor_y(&layout, caret.page_index, caret.top_pt);
        }
    }

    pub(super) fn current_viewport_geometry(
        &self,
        layout: &DocumentLayout,
    ) -> Option<DocumentViewportGeometry> {
        let bounds = self.active_scroll_handle().bounds();
        let vp_w = f64::from(f32::from(bounds.size.width));
        let vp_h = f64::from(f32::from(bounds.size.height));
        if vp_w <= 1.0 || vp_h <= 1.0 {
            return None;
        }
        Some(DocumentViewportGeometry::from_layout_with_config(
            layout,
            vp_w,
            self.state.session.zoom(),
            self.last_os_scale,
            self.viewport_layout_config(),
        ))
    }

    /// Scrolls the document viewport minimally so the active caret stays visible.
    pub(crate) fn ensure_caret_visible(&mut self) {
        let _ = self.state.session.ensure_layout();
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        let Ok(Some(caret)) = self.state.session.caret_rect() else {
            return;
        };
        let Some(geom) = self.current_viewport_geometry(&layout) else {
            return;
        };
        let Some(page) = geom.page_screen_rect(caret.page_index) else {
            return;
        };

        let handle = self.active_scroll_handle();
        let bounds = handle.bounds();
        let vp_w = f64::from(f32::from(bounds.size.width));
        let vp_h = f64::from(f32::from(bounds.size.height));
        let offset = handle.offset();
        let cur_x = (-f64::from(f32::from(offset.x))).max(0.0);
        let cur_y = (-f64::from(f32::from(offset.y))).max(0.0);
        let max_x = (geom.total_width_px - vp_w).max(0.0);
        let max_y = (geom.total_height_px - vp_h).max(0.0);

        let top = page.screen_y_px + (caret.top_pt - page.visible_y_min_pt) * geom.zoom;
        let bottom = top + caret.height_pt * geom.zoom;
        let x = page.screen_x_px + caret.x_pt * geom.zoom;

        const CARET_MARGIN_PX: f64 = 24.0;
        let next_x = reveal_axis_offset(cur_x, vp_w, x, x + 2.0, CARET_MARGIN_PX, max_x);
        let next_y = reveal_axis_offset(cur_y, vp_h, top, bottom, CARET_MARGIN_PX, max_y);
        if next_x.is_some() || next_y.is_some() {
            let final_x = next_x.map_or(offset.x, |v| px(-(v as f32)));
            let final_y = next_y.map_or(offset.y, |v| px(-(v as f32)));
            handle.set_offset(point(final_x, final_y));
        }
    }

    /// Scrolls the viewport by one page step and moves the caret proportionally.
    pub(crate) fn page_scroll_and_move_caret(
        &mut self,
        direction: PageDirection,
        extend: bool,
    ) -> bool {
        let _ = self.state.session.ensure_layout();
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return false;
        };
        let Some(geom) = self.current_viewport_geometry(&layout) else {
            return false;
        };
        let handle = self.active_scroll_handle();
        let vp_h = f64::from(f32::from(handle.bounds().size.height));
        let offset = handle.offset();
        let cur_y = (-f64::from(f32::from(offset.y))).max(0.0);
        let max_y = (geom.total_height_px - vp_h).max(0.0);
        let new_y = page_scroll_offset(cur_y, vp_h, direction, max_y);
        let applied = new_y - cur_y;
        handle.set_offset(point(offset.x, px(-(new_y as f32))));

        if applied.abs() < 0.5 {
            self.move_caret_to_document_edge(direction, extend);
        } else {
            self.move_caret_by_page_delta(&geom, applied, extend);
        }
        true
    }

    pub(super) fn move_caret_to_document_edge(&mut self, direction: PageDirection, extend: bool) {
        let edge = match direction {
            PageDirection::Up => "start",
            PageDirection::Down => "end",
        };
        if let Ok(cmd) = CommandId::new("edit.moveCaret") {
            let _ = self.state.session.execute_command(CommandRequest::new(
                cmd,
                json!({ "unit": "document", "direction": edge, "extend": extend }),
            ));
            self.ensure_caret_visible();
        }
    }

    pub(super) fn move_caret_by_page_delta(
        &mut self,
        geom: &DocumentViewportGeometry,
        delta_y_px: f64,
        extend: bool,
    ) {
        let Ok(Some(caret)) = self.state.session.caret_rect() else {
            return;
        };
        let Some(page) = geom.page_screen_rect(caret.page_index) else {
            return;
        };
        let target_x = page.screen_x_px + caret.x_pt * geom.zoom;
        let target_y = page.screen_y_px
            + (caret.top_pt - page.visible_y_min_pt + caret.height_pt * 0.5) * geom.zoom
            + delta_y_px;
        if let Some((page_idx, page_pt)) =
            geom.window_to_nearest_page_point((0.0, 0.0), (0.0, 0.0), (target_x, target_y))
        {
            let _ = crate::ui::canvas_interaction::hit_test_and_select_at_page_point(
                &mut self.state.session,
                page_idx,
                page_pt,
                extend,
            );
        }
    }

    pub(crate) fn record_nav_find_history(&mut self) -> bool {
        let query = self.find_query.clone();
        if self
            .state
            .settings
            .recent_find_queries
            .first()
            .map(String::as_str)
            == Some(query.as_str())
        {
            return false;
        }
        if self.state.settings.record_recent_find_query(&query) {
            let _ = self.state.sync_and_persist_settings();
            true
        } else {
            false
        }
    }

    pub(crate) fn apply_nav_find_history_query_state(&mut self, query: String) {
        self.find_query = query;
        self.find_key = None;
        self.active_find_index = 0;
        self.record_nav_find_history();
    }

    pub(crate) fn select_nav_find_history_query(
        &mut self,
        query: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_nav_find_history_query_state(query.clone());
        if let Some(input) = self.find_input.clone() {
            input.update(cx, |inp, cx| inp.set_value(query, window, cx));
        }
        cx.notify();
    }

    pub(super) fn step_find_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.record_nav_find_history();
        if self.find_matches.is_empty() {
            return;
        }
        let len = self.find_matches.len() as isize;
        let next = ((self.active_find_index as isize) + delta).rem_euclid(len) as usize;
        self.jump_to_find_index(next, cx);
    }

    pub(super) fn jump_to_find_index(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.find_matches.get(idx).cloned() else {
            return;
        };
        self.record_nav_find_history();
        self.active_find_index = idx;
        if let Some(cid) = hit.comment_id.as_deref() {
            self.select_comment_and_open_pane(cid, cx);
            return;
        }
        match jump_selection_to_find_match(&mut self.state.session, &hit) {
            Ok(()) => {
                if let Some(layout) = self.state.session.cached_layout().cloned()
                    && let Ok(rects) = self.state.session.selection_rects()
                    && let Some(first) = rects.first()
                {
                    self.scroll_to_page_index(&layout, first.page_index);
                }
            }
            Err(err) => {
                self.state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
            }
        }
        cx.notify();
    }

    pub(crate) fn system_fonts_slice(&mut self, cx: &App) -> Vec<String> {
        if self.system_fonts_cache.is_none() {
            self.system_fonts_cache = Some(cx.text_system().all_font_names());
        }
        self.system_fonts_cache.clone().unwrap_or_default()
    }

    pub(super) fn sync_task5_caches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_layout_direction(cx);

        let rev = self.state.session.store().revision();
        let doc_id = self.state.session.document_id().clone();

        let rev_key = (doc_id.clone(), rev);
        let filter = self.state.settings.filter_fonts_by_language;
        let font_key = (doc_id.clone(), rev, filter);
        if self.font_catalog_key.as_ref() != Some(&font_key) {
            if self.system_fonts_cache.is_none() {
                self.system_fonts_cache = Some(cx.text_system().all_font_names());
            }
            let sys = self.system_fonts_cache.as_deref().unwrap_or(&[]);
            let doc_fonts = collect_package_font_names(self.state.session.package());
            let mut families = collect_font_family_catalog(sys, &doc_fonts);
            if filter {
                super::font_languages::filter_families(
                    self.state.session.package(),
                    &mut families,
                    &doc_fonts,
                );
            }
            self.font_catalog = Arc::from(families);
            self.font_catalog_key = Some(font_key);
        }

        if self.state.chrome.chrome_mode == ChromeMode::ModernRibbon
            || self.state.chrome.backstage_open
        {
            let visible_tab_ids = HostChromeRouter::visible_ribbon_tab_ids_for_chrome(
                &self.state.session,
                &self.state.chrome,
            );
            if !visible_tab_ids.contains(&self.state.chrome.active_ribbon_tab) {
                self.state.chrome.active_ribbon_tab = "home";
            }
        }
        let style_needs_sync = self.style_catalog_key.as_ref() != Some(&rev_key);
        let locale = self.state.session.locale();
        let pending_props = self
            .state
            .session
            .pending_run_props()
            .map(ToOwned::to_owned);
        let insp_key = (
            doc_id.clone(),
            rev,
            self.state.session.selection().anchor(),
            self.state.session.selection().focus(),
            locale,
            pending_props,
        );
        let insp_needs_sync = self.state.chrome.is_panel_open(ActivePanel::StyleInspector)
            && self.inspector_key.as_ref() != Some(&insp_key);

        let (style_picks, inspector_summary, caret_colors) = {
            let (cascade, caret_fmt) = self.caret_cache.sync(&self.state.session);
            let picks = style_needs_sync
                .then(|| collect_style_quick_picks_with_cascade(&self.state.session, cascade));
            let insp = insp_needs_sync.then(|| {
                build_style_inspector_summary_with_cascade(&self.state.session, caret_fmt)
            });
            let text_rgb = caret_fmt
                .run_style
                .color
                .map(|c| (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b));
            let highlight_rgb = crate::state::highlight_color_to_rgb(caret_fmt.run_style.highlight);
            let shading_rgb = caret_fmt
                .paragraph_style
                .shading_color
                .or(caret_fmt.run_style.shading_color)
                .map(|c| (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b));
            (picks, insp, (text_rgb, highlight_rgb, shading_rgb))
        };
        let sel = self.state.session.selection();
        let caret_sig = crate::state::CaretColorSignature {
            doc_id: doc_id.clone(),
            story: sel.story().clone(),
            anchor_paragraph_id: sel.anchor().paragraph_id,
            anchor_utf16_offset: sel.anchor().utf16_offset,
            focus_paragraph_id: sel.focus().paragraph_id,
            focus_utf16_offset: sel.focus().utf16_offset,
            is_collapsed: sel.is_collapsed(),
        };
        self.state.chrome.toolbar_color_feedback.sync_from_caret(
            caret_sig,
            caret_colors.0,
            caret_colors.1,
            caret_colors.2,
        );
        if let Some(picks) = style_picks {
            self.style_catalog = picks;
            self.style_catalog_key = Some(rev_key.clone());
        }
        if let Some(summary) = inspector_summary {
            self.inspector_summary = summary;
            self.inspector_key = Some(insp_key);
        }

        let wc_method = self.state.session.word_count_method();
        let nav_key = (doc_id.clone(), rev, wc_method);
        if self.nav_outline_key.as_ref() != Some(&nav_key) {
            let layout_opt = self.state.session.cached_layout().cloned();
            if let Some(ref layout) = layout_opt {
                self.object_navigator =
                    collect_object_navigator(&mut self.state.session, Some(layout));
                self.nav_outline = collect_navigation_outline_with_stats(
                    layout,
                    &self.object_navigator.heading_stats,
                );
                self.nav_outline_key = Some(nav_key);
            }
        }

        self.sync_word_count_cache();

        let _ = self.review_ui_cache.sync(&self.state.session);
        self.prune_stale_inline_comment_ids();
        self.sync_version_history_cache();
        self.sync_image_sidebar_for_selection(doc_id.clone(), rev, window, cx);
        self.sync_table_sidebar_for_caret(doc_id.clone(), rev);

        if !self
            .state
            .chrome
            .feature_visibility
            .is_enabled(FeatureGroup::MultiLanguage)
        {
            self.home_template_language = None;
        }
        let active_lang = self.gallery_language();
        if (self.state.chrome.backstage_open
            || self.state.chrome.start_screen.visible
            || self.state.chrome.chrome_mode == ChromeMode::ClassicMenus)
            && (!self.backstage_templates_loaded
                || self.backstage_templates_lang != Some(active_lang))
        {
            self.ensure_personal_templates_loaded();
        }
        self.sync_backstage_template_previews(window, cx);
        self.sync_start_screen_recent_previews(window, cx);

        let slider_pct = (self.state.session.zoom() * 100.0)
            .round()
            .clamp(20.0, 600.0) as f32;
        if (self.zoom_slider.read(cx).value().end() - slider_pct).abs() >= 1.0 {
            self.syncing_zoom_slider = true;
            self.zoom_slider
                .update(cx, |s, cx| s.set_value(slider_pct, window, cx));
            self.syncing_zoom_slider = false;
        }

        self.sync_find_and_thumbnail_caches(doc_id, rev, window, cx);
        self.thumb_cache.drain_gpu_drops(window);
    }

    pub(in crate::ui) fn sync_word_count_cache(&mut self) {
        let doc_id = self.state.session.document_id().clone();
        let rev = self.state.session.store().revision();
        let wc_method = self.state.session.word_count_method();
        let ordered = self.state.session.ordered_selection();
        let expanded = self.state.session.is_master_expanded();
        let sel_key = (
            doc_id.clone(),
            rev,
            wc_method,
            expanded,
            ordered.start,
            ordered.end,
        );
        if self.word_count_key.as_ref() != Some(&sel_key) {
            self.word_count = match self.word_count_doc_cache.as_ref() {
                Some((cached_doc, cached_rev, cached_method, cached_expanded, base))
                    if *cached_doc == doc_id
                        && *cached_rev == rev
                        && *cached_method == wc_method
                        && *cached_expanded == expanded =>
                {
                    compute_selection_word_count(&self.state.session, base)
                }
                _ => {
                    let full = compute_word_count(&self.state.session);
                    self.word_count_doc_cache =
                        Some((doc_id.clone(), rev, wc_method, expanded, full));
                    full
                }
            };
            self.word_count_key = Some(sel_key);
        }
    }
}
