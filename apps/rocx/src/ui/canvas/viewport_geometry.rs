use super::*;

/// Viewport layout options controlling spread arrangement, Hide Whitespace, and UI direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewportLayoutConfig {
    pub spread_mode: PageSpreadMode,
    pub hide_whitespace: bool,
    pub is_rtl: bool,
    pub forced_columns: Option<usize>,
}

/// Laid-out position and size of one page inside un-scrolled document content coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageViewportRect {
    pub page_index: usize,
    pub width_pt: f64,
    pub height_pt: f64,
    pub screen_x_px: f64,
    pub screen_y_px: f64,
    pub screen_width_px: f64,
    pub screen_height_px: f64,
    /// Top visible vertical coordinate in page points (`0.0` unless Hide Whitespace is active).
    pub visible_y_min_pt: f64,
    /// Bottom visible vertical coordinate in page points (`height_pt` unless Hide Whitespace is active).
    pub visible_y_max_pt: f64,
    /// True when placed on the left side of a Book View facing spread.
    pub is_book_left: bool,
    /// True when placed on the right side of a Book View facing spread.
    pub is_book_right: bool,
}

/// Centered multi-page geometry and bidirectional `(page_index, page_pt) <-> window_pt` transforms.
#[derive(Debug, Clone, PartialEq)]
pub struct DocumentViewportGeometry {
    pub pages: Vec<PageViewportRect>,
    pub total_width_px: f64,
    pub total_height_px: f64,
    pub zoom: f64,
    pub scale_factor: f32,
    pub config: ViewportLayoutConfig,
    pub view_mode: DocumentViewMode,
}

pub(super) struct PreparedPageMetrics {
    pub(super) page_index: usize,
    pub(super) display_page_number: u32,
    pub(super) width_pt: f64,
    pub(super) height_pt: f64,
    pub(super) screen_w: f64,
    pub(super) screen_h: f64,
    pub(super) vis_y_min_pt: f64,
    pub(super) vis_y_max_pt: f64,
}

impl DocumentViewportGeometry {
    /// Computes centered vertical page flow from `layout` at `zoom` and `viewport_width_px`.
    #[must_use]
    pub fn from_layout(
        layout: &DocumentLayout,
        viewport_width_px: f64,
        zoom: f64,
        scale_factor: f32,
    ) -> Self {
        Self::from_layout_with_config(
            layout,
            viewport_width_px,
            zoom,
            scale_factor,
            ViewportLayoutConfig::default(),
        )
    }

    /// Computes 1D/2D page flow from `layout` using `config` (`SinglePage`, `MultiPage`, `BookView`, `hide_whitespace`, `is_rtl`).
    #[must_use]
    pub fn from_layout_with_config(
        layout: &DocumentLayout,
        viewport_width_px: f64,
        zoom: f64,
        scale_factor: f32,
        config: ViewportLayoutConfig,
    ) -> Self {
        let safe_zoom = sanitize_viewport_zoom(zoom);
        let safe_vp_w = sanitize_viewport_width(viewport_width_px);
        let is_continuous = is_continuous_view_mode(layout.view_mode);
        let effective_config = if is_continuous {
            ViewportLayoutConfig {
                spread_mode: PageSpreadMode::SinglePage,
                hide_whitespace: false,
                forced_columns: None,
                ..config
            }
        } else {
            config
        };
        let hide_ws = !is_continuous
            && effective_config.hide_whitespace
            && effective_config.spread_mode == PageSpreadMode::SinglePage
            && effective_config.forced_columns.unwrap_or(1) == 1;

        if layout.pages.is_empty() {
            return Self {
                pages: Vec::new(),
                total_width_px: safe_vp_w,
                total_height_px: PAGE_PADDING_TOP_PT + PAGE_PADDING_BOTTOM_PT,
                zoom: safe_zoom,
                scale_factor,
                config: effective_config,
                view_mode: layout.view_mode,
            };
        }

        let metrics = prepare_page_metrics(layout, safe_zoom, hide_ws);
        let side_padding = if layout.view_mode == DocumentViewMode::WebLayout {
            0.0
        } else {
            16.0 * safe_zoom
        };
        let gap_px = PAGE_GAP_PT * safe_zoom;

        let (pages, total_width_px, total_height_px) =
            if !is_continuous && effective_config.spread_mode == PageSpreadMode::BookView {
                build_book_view_pages(
                    &metrics,
                    safe_vp_w,
                    safe_zoom,
                    side_padding,
                    gap_px,
                    effective_config.is_rtl,
                )
            } else {
                build_grid_view_pages(
                    &metrics,
                    safe_vp_w,
                    safe_zoom,
                    side_padding,
                    gap_px,
                    hide_ws,
                    effective_config,
                )
            };

        Self {
            pages,
            total_width_px,
            total_height_px,
            zoom: safe_zoom,
            scale_factor,
            config: effective_config,
            view_mode: layout.view_mode,
        }
    }

    /// Returns `true` when Hide Whitespace vertical clipping is actively applied.
    #[must_use]
    pub const fn is_hide_whitespace_active(&self) -> bool {
        !is_continuous_view_mode(self.view_mode)
            && self.config.hide_whitespace
            && matches!(self.config.spread_mode, PageSpreadMode::SinglePage)
            && matches!(self.config.forced_columns, None | Some(1))
    }

    /// Returns `true` when page sheet drop shadows should paint (`PrintLayout` without Hide Whitespace).
    #[must_use]
    pub const fn shows_sheet_shadow(&self) -> bool {
        !self.is_hide_whitespace_active() && !is_continuous_view_mode(self.view_mode)
    }

    /// Projects viewport page rects to inputs for [`crate::tile_cache::plan_visible_tiles`].
    #[must_use]
    pub fn planner_pages(&self) -> Vec<PlannerPageBounds> {
        self.pages
            .iter()
            .map(|p| PlannerPageBounds {
                page_index: p.page_index,
                width_pt: p.width_pt,
                height_pt: p.height_pt,
                content_x_px: p.screen_x_px,
                content_y_px: p.screen_y_px,
                content_width_px: p.screen_width_px,
                content_height_px: p.screen_height_px,
                visible_y_min_pt: p.visible_y_min_pt,
                visible_y_max_pt: p.visible_y_max_pt,
            })
            .collect()
    }

    /// Returns content-space rect for `page_index`.
    #[must_use]
    pub fn page_screen_rect(&self, page_index: usize) -> Option<&PageViewportRect> {
        self.pages
            .get(page_index)
            .filter(|p| p.page_index == page_index)
            .or_else(|| self.pages.iter().find(|p| p.page_index == page_index))
    }

    /// Converts a GPUI window coordinate into `(page_index, (x_pt, y_pt))` using `viewport_origin_px` and GPUI `scroll_offset_px`.
    #[must_use]
    pub fn window_to_page_point(
        &self,
        viewport_origin_px: (f64, f64),
        scroll_offset_px: (f64, f64),
        window_pt: (f64, f64),
    ) -> Option<(usize, (f64, f64))> {
        let content_x = window_pt.0 - viewport_origin_px.0 - scroll_offset_px.0;
        let content_y = window_pt.1 - viewport_origin_px.1 - scroll_offset_px.1;
        let page = self.pages.iter().find(|p| {
            content_x >= p.screen_x_px
                && content_x <= p.screen_x_px + p.screen_width_px
                && content_y >= p.screen_y_px
                && content_y <= p.screen_y_px + p.screen_height_px
        })?;
        let x_pt = (content_x - page.screen_x_px) / self.zoom;
        let y_pt = page.visible_y_min_pt + (content_y - page.screen_y_px) / self.zoom;
        Some((page.page_index, (x_pt, y_pt)))
    }

    /// Projects a GPUI window coordinate onto `page_index`, optionally clamping to sheet bounds.
    #[must_use]
    pub fn project_window_point_to_page(
        &self,
        viewport_origin_px: (f64, f64),
        scroll_offset_px: (f64, f64),
        page_index: usize,
        window_pt: (f64, f64),
        clamp_to_page: bool,
    ) -> Option<(f64, f64)> {
        let page = self.page_screen_rect(page_index)?;
        let content_x = window_pt.0 - viewport_origin_px.0 - scroll_offset_px.0;
        let content_y = window_pt.1 - viewport_origin_px.1 - scroll_offset_px.1;
        let mut x_pt = (content_x - page.screen_x_px) / self.zoom;
        let mut y_pt = page.visible_y_min_pt + (content_y - page.screen_y_px) / self.zoom;
        if clamp_to_page {
            x_pt = x_pt.clamp(0.0, page.width_pt);
            y_pt = y_pt.clamp(page.visible_y_min_pt, page.visible_y_max_pt);
        }
        Some((x_pt, y_pt))
    }

    /// Maps `window_pt` onto the hovered page or clamps onto the 2D nearest page sheet.
    #[must_use]
    pub fn window_to_nearest_page_point(
        &self,
        viewport_origin_px: (f64, f64),
        scroll_offset_px: (f64, f64),
        window_pt: (f64, f64),
    ) -> Option<(usize, (f64, f64))> {
        if let Some(exact) =
            self.window_to_page_point(viewport_origin_px, scroll_offset_px, window_pt)
        {
            return Some(exact);
        }
        let content_x = window_pt.0 - viewport_origin_px.0 - scroll_offset_px.0;
        let content_y = window_pt.1 - viewport_origin_px.1 - scroll_offset_px.1;
        let nearest = self.pages.iter().min_by(|a, b| {
            let ax = axis_distance_to_band(content_x, a.screen_x_px, a.screen_width_px);
            let ay = axis_distance_to_band(content_y, a.screen_y_px, a.screen_height_px);
            let bx = axis_distance_to_band(content_x, b.screen_x_px, b.screen_width_px);
            let by = axis_distance_to_band(content_y, b.screen_y_px, b.screen_height_px);
            let da_sq = ax * ax + ay * ay;
            let db_sq = bx * bx + by * by;
            da_sq
                .total_cmp(&db_sq)
                .then_with(|| ay.total_cmp(&by))
                .then_with(|| a.page_index.cmp(&b.page_index))
        })?;
        let pt = self.project_window_point_to_page(
            viewport_origin_px,
            scroll_offset_px,
            nearest.page_index,
            window_pt,
            true,
        )?;
        Some((nearest.page_index, pt))
    }

    /// Converts `(page_index, (x_pt, y_pt))` back into GPUI window coordinates.
    #[must_use]
    pub fn page_to_window_point(
        &self,
        viewport_origin_px: (f64, f64),
        scroll_offset_px: (f64, f64),
        page_index: usize,
        page_pt: (f64, f64),
    ) -> Option<(f64, f64)> {
        let page = self.page_screen_rect(page_index)?;
        let wx =
            viewport_origin_px.0 + scroll_offset_px.0 + page.screen_x_px + page_pt.0 * self.zoom;
        let wy = viewport_origin_px.1
            + scroll_offset_px.1
            + page.screen_y_px
            + (page_pt.1 - page.visible_y_min_pt) * self.zoom;
        Some((wx, wy))
    }
}

/// Visual horizontal slice of one section column on the active page in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RulerSectionColumn {
    pub x0_pt: f64,
    pub x1_pt: f64,
}
