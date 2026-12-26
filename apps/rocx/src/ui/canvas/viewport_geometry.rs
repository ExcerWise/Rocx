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

/// Anchors the document point currently at the center of a scrollable viewport across zoom changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomCenterAnchor {
    pub page_index: usize,
    pub page_pt: (f64, f64),
    pub content_ratio: (f64, f64),
    pub center_vp_px: (f64, f64),
}

/// Captures the document point (and normalized content ratio fallback) at the viewport center.
///
/// Returns `None` if either viewport dimension is non-positive or non-finite.
#[must_use]
pub fn capture_viewport_center_anchor(
    geometry: &DocumentViewportGeometry,
    viewport_origin_px: (f64, f64),
    scroll_offset_px: (f64, f64),
    viewport_size_px: (f64, f64),
) -> Option<ZoomCenterAnchor> {
    if !viewport_size_px.0.is_finite()
        || !viewport_size_px.1.is_finite()
        || viewport_size_px.0 <= 0.0
        || viewport_size_px.1 <= 0.0
    {
        return None;
    }
    let center_vp_px = (viewport_size_px.0 * 0.5, viewport_size_px.1 * 0.5);
    let center_win = (
        viewport_origin_px.0 + center_vp_px.0,
        viewport_origin_px.1 + center_vp_px.1,
    );
    let content_x = (center_vp_px.0 - scroll_offset_px.0).max(0.0);
    let content_y = (center_vp_px.1 - scroll_offset_px.1).max(0.0);
    let content_ratio = (
        (content_x / geometry.total_width_px.max(1.0)).clamp(0.0, 1.0),
        (content_y / geometry.total_height_px.max(1.0)).clamp(0.0, 1.0),
    );
    let (page_index, page_pt) = if geometry.pages.is_empty() {
        (0, (0.0, 0.0))
    } else {
        geometry
            .window_to_nearest_page_point(viewport_origin_px, scroll_offset_px, center_win)
            .unwrap_or((0, (0.0, 0.0)))
    };
    Some(ZoomCenterAnchor {
        page_index,
        page_pt,
        content_ratio,
        center_vp_px,
    })
}

/// Solves the non-negative scroll magnitude `(scroll_x, scroll_y)` keeping `anchor` centered.
///
/// Callers pass negated values (`-sx`, `-sy`) to GPUI's `ScrollHandle::set_offset`.
#[must_use]
pub fn solve_centered_scroll_offset(
    new_geometry: &DocumentViewportGeometry,
    anchor: &ZoomCenterAnchor,
    viewport_size_px: (f64, f64),
) -> (f64, f64) {
    let max_x = (new_geometry.total_width_px - viewport_size_px.0).max(0.0);
    let max_y = (new_geometry.total_height_px - viewport_size_px.1).max(0.0);
    if new_geometry.pages.is_empty() {
        let sx = (new_geometry.total_width_px * anchor.content_ratio.0 - anchor.center_vp_px.0)
            .clamp(0.0, max_x);
        let sy = (new_geometry.total_height_px * anchor.content_ratio.1 - anchor.center_vp_px.1)
            .clamp(0.0, max_y);
        return (sx, sy);
    }
    let clamped_idx = anchor.page_index.min(new_geometry.pages.len() - 1);
    let page = new_geometry
        .page_screen_rect(clamped_idx)
        .unwrap_or(&new_geometry.pages[clamped_idx]);
    let new_content_x =
        page.screen_x_px + anchor.page_pt.0.clamp(0.0, page.width_pt) * new_geometry.zoom;
    let new_content_y = page.screen_y_px
        + (anchor
            .page_pt
            .1
            .clamp(page.visible_y_min_pt, page.visible_y_max_pt)
            - page.visible_y_min_pt)
            * new_geometry.zoom;
    let sx = (new_content_x - anchor.center_vp_px.0).clamp(0.0, max_x);
    let sy = (new_content_y - anchor.center_vp_px.1).clamp(0.0, max_y);
    (sx, sy)
}

/// Returns `true` when `slot_id` modifies the document viewport zoom level.
#[must_use]
pub fn is_zoom_chrome_slot(slot_id: &str) -> bool {
    matches!(
        slot_id,
        "view.zoom"
            | "view.zoom_in"
            | "view.zoom_out"
            | "view.zoom_fit_width"
            | "view.zoom_fit_page"
            | "view.zoom_optimal"
    )
}

/// Returns `true` when `cmd_id` is a zoom command dispatched through `EditorSession`.
#[must_use]
pub fn is_zoom_command_id(cmd_id: &str) -> bool {
    matches!(
        cmd_id,
        "view.zoom_in"
            | "view.zoom_out"
            | "view.set_zoom"
            | "view.zoom_fit_width"
            | "view.zoom_fit_page"
            | "view.zoom_optimal"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_geom(
        page_count: usize,
        page_w_pt: f64,
        page_h_pt: f64,
        vp_w_px: f64,
        zoom: f64,
    ) -> DocumentViewportGeometry {
        let side_pad = 16.0 * zoom;
        let gap_px = PAGE_GAP_PT * zoom;
        let top_pad = PAGE_PADDING_TOP_PT * zoom;
        let bot_pad = PAGE_PADDING_BOTTOM_PT * zoom;
        let scaled_w = page_w_pt * zoom;
        let scaled_h = page_h_pt * zoom;
        let total_width_px = (scaled_w + side_pad * 2.0).max(vp_w_px);
        let screen_x_px = (total_width_px - scaled_w) * 0.5;
        let mut pages = Vec::with_capacity(page_count);
        let mut y = top_pad;
        for i in 0..page_count {
            pages.push(PageViewportRect {
                page_index: i,
                width_pt: page_w_pt,
                height_pt: page_h_pt,
                screen_x_px,
                screen_y_px: y,
                screen_width_px: scaled_w,
                screen_height_px: scaled_h,
                visible_y_min_pt: 0.0,
                visible_y_max_pt: page_h_pt,
                is_book_left: false,
                is_book_right: false,
            });
            y += scaled_h;
            if i + 1 < page_count {
                y += gap_px;
            }
        }
        let total_height_px = if page_count == 0 {
            PAGE_PADDING_TOP_PT + PAGE_PADDING_BOTTOM_PT
        } else {
            y + bot_pad
        };
        DocumentViewportGeometry {
            pages,
            total_width_px,
            total_height_px,
            zoom,
            scale_factor: 1.0,
            config: ViewportLayoutConfig::default(),
            view_mode: DocumentViewMode::PrintLayout,
        }
    }

    #[test]
    fn zoom_in_keeps_viewport_center_document_point_stationary() {
        let vp_origin = (40.0, 110.0);
        let vp_size = (800.0, 600.0);
        let scroll = (0.0, -250.0);
        let geom_100 = make_geom(2, 612.0, 792.0, vp_size.0, 1.0);
        let center_win = (vp_origin.0 + vp_size.0 * 0.5, vp_origin.1 + vp_size.1 * 0.5);
        let before = geom_100
            .window_to_page_point(vp_origin, scroll, center_win)
            .expect("center hits page 0");

        let anchor = capture_viewport_center_anchor(&geom_100, vp_origin, scroll, vp_size)
            .expect("valid anchor");
        assert_eq!(anchor.page_index, before.0);
        assert!((anchor.page_pt.0 - before.1.0).abs() < 1e-6);
        assert!((anchor.page_pt.1 - before.1.1).abs() < 1e-6);

        let geom_200 = make_geom(2, 612.0, 792.0, vp_size.0, 2.0);
        let (sx, sy) = solve_centered_scroll_offset(&geom_200, &anchor, vp_size);
        let after = geom_200
            .window_to_page_point(vp_origin, (-sx, -sy), center_win)
            .expect("center still hits page 0 at 200%");
        assert_eq!(after.0, before.0);
        assert!((after.1.0 - before.1.0).abs() < 1e-6);
        assert!((after.1.1 - before.1.1).abs() < 1e-6);
    }

    #[test]
    fn zoom_out_keeps_viewport_center_document_point_stationary() {
        let vp_origin = (0.0, 0.0);
        let vp_size = (800.0, 500.0);
        let geom_200 = make_geom(4, 612.0, 792.0, vp_size.0, 2.0);
        let scroll = (-220.0, -2400.0);
        let center_win = (400.0, 250.0);
        let before = geom_200
            .window_to_page_point(vp_origin, scroll, center_win)
            .expect("center hits document at 200%");

        let anchor = capture_viewport_center_anchor(&geom_200, vp_origin, scroll, vp_size)
            .expect("valid anchor");
        let geom_50 = make_geom(4, 612.0, 792.0, vp_size.0, 0.5);
        let (sx, sy) = solve_centered_scroll_offset(&geom_50, &anchor, vp_size);
        let after = geom_50
            .window_to_page_point(vp_origin, (-sx, -sy), center_win)
            .expect("center still hits same page at 50%");
        assert_eq!(after.0, before.0);
        // At 50% the page (306 px) is narrower than the viewport (800 px), so horizontal
        // scroll clamps to 0 while the vertical center point stays exact.
        assert_eq!(sx, 0.0);
        assert!((after.1.1 - before.1.1).abs() < 1e-6);

        // When zoomed out to 150% (still wider than viewport), both axes stay exact.
        let geom_150 = make_geom(4, 612.0, 792.0, vp_size.0, 1.5);
        let (sx150, sy150) = solve_centered_scroll_offset(&geom_150, &anchor, vp_size);
        let after150 = geom_150
            .window_to_page_point(vp_origin, (-sx150, -sy150), center_win)
            .expect("center still hits same page at 150%");
        assert_eq!(after150.0, before.0);
        assert!((after150.1.0 - before.1.0).abs() < 1e-6);
        assert!((after150.1.1 - before.1.1).abs() < 1e-6);
    }

    #[test]
    fn multi_page_vertical_scroll_centered_on_page_three_stays_on_page_three() {
        let vp_origin = (10.0, 50.0);
        let vp_size = (900.0, 600.0);
        let geom_100 = make_geom(5, 612.0, 792.0, vp_size.0, 1.0);
        let p2 = geom_100.page_screen_rect(2).unwrap();
        let target_content_y = p2.screen_y_px + 396.0;
        let scroll = (0.0, -(target_content_y - vp_size.1 * 0.5));
        let center_win = (vp_origin.0 + vp_size.0 * 0.5, vp_origin.1 + vp_size.1 * 0.5);

        let anchor = capture_viewport_center_anchor(&geom_100, vp_origin, scroll, vp_size)
            .expect("valid anchor on page 3");
        assert_eq!(anchor.page_index, 2);
        assert!((anchor.page_pt.1 - 396.0).abs() < 1e-6);

        let geom_175 = make_geom(5, 612.0, 792.0, vp_size.0, 1.75);
        let (sx, sy) = solve_centered_scroll_offset(&geom_175, &anchor, vp_size);
        let after = geom_175
            .window_to_page_point(vp_origin, (-sx, -sy), center_win)
            .expect("center stays on page 3");
        assert_eq!(after.0, 2);
        assert!((after.1.1 - 396.0).abs() < 1e-6);
    }

    #[test]
    fn horizontal_pan_keeps_center_x_stationary_when_wider_than_viewport() {
        let vp_origin = (0.0, 0.0);
        let vp_size = (600.0, 500.0);
        let geom_200 = make_geom(1, 612.0, 792.0, vp_size.0, 2.0);
        // Pan horizontally toward right half of wide page.
        let scroll = (-500.0, -400.0);
        let center_win = (300.0, 250.0);
        let before = geom_200
            .window_to_page_point(vp_origin, scroll, center_win)
            .expect("center hits page");
        assert!(before.1.0 > 350.0);

        let anchor = capture_viewport_center_anchor(&geom_200, vp_origin, scroll, vp_size)
            .expect("valid anchor");
        let geom_300 = make_geom(1, 612.0, 792.0, vp_size.0, 3.0);
        let (sx, sy) = solve_centered_scroll_offset(&geom_300, &anchor, vp_size);
        let after = geom_300
            .window_to_page_point(vp_origin, (-sx, -sy), center_win)
            .expect("center stays on same x");
        assert!((after.1.0 - before.1.0).abs() < 1e-6);
        assert!((after.1.1 - before.1.1).abs() < 1e-6);
    }

    #[test]
    fn solve_centered_scroll_clamps_to_all_four_edges() {
        let vp_size = (800.0, 600.0);
        let geom_zoomed = make_geom(1, 612.0, 792.0, vp_size.0, 2.0);
        let max_x = (geom_zoomed.total_width_px - vp_size.0).max(0.0);
        let max_y = (geom_zoomed.total_height_px - vp_size.1).max(0.0);

        let top_left = ZoomCenterAnchor {
            page_index: 0,
            page_pt: (0.0, 0.0),
            content_ratio: (0.0, 0.0),
            center_vp_px: (400.0, 300.0),
        };
        assert_eq!(
            solve_centered_scroll_offset(&geom_zoomed, &top_left, vp_size),
            (0.0, 0.0)
        );

        let bottom_right = ZoomCenterAnchor {
            page_index: 0,
            page_pt: (612.0, 792.0),
            content_ratio: (1.0, 1.0),
            center_vp_px: (400.0, 300.0),
        };
        assert_eq!(
            solve_centered_scroll_offset(&geom_zoomed, &bottom_right, vp_size),
            (max_x, max_y)
        );

        // Smaller than viewport clamps to (0.0, 0.0).
        let geom_tiny = make_geom(1, 612.0, 792.0, vp_size.0, 0.25);
        assert_eq!(
            solve_centered_scroll_offset(&geom_tiny, &bottom_right, vp_size),
            (0.0, 0.0)
        );
    }

    #[test]
    fn reflowed_reduced_page_count_clamps_page_index_gracefully() {
        let vp_size = (800.0, 600.0);
        let geom_two = make_geom(2, 612.0, 792.0, vp_size.0, 1.5);
        let anchor = ZoomCenterAnchor {
            page_index: 7,
            page_pt: (306.0, 396.0),
            content_ratio: (0.5, 0.8),
            center_vp_px: (400.0, 300.0),
        };
        let (sx, sy) = solve_centered_scroll_offset(&geom_two, &anchor, vp_size);
        let max_x = (geom_two.total_width_px - vp_size.0).max(0.0);
        let max_y = (geom_two.total_height_px - vp_size.1).max(0.0);
        assert!(sx >= 0.0 && sx <= max_x);
        assert!(sy >= 0.0 && sy <= max_y);
        let center_win = (vp_size.0 * 0.5, vp_size.1 * 0.5);
        let landed = geom_two
            .window_to_page_point((0.0, 0.0), (-sx, -sy), center_win)
            .expect("clamped anchor lands on last page");
        assert_eq!(landed.0, 1);
    }

    #[test]
    fn empty_pages_uses_content_ratio_fallback() {
        let vp_size = (800.0, 600.0);
        let geom_empty_100 = make_geom(0, 612.0, 792.0, vp_size.0, 1.0);
        let anchor =
            capture_viewport_center_anchor(&geom_empty_100, (0.0, 0.0), (0.0, 0.0), vp_size)
                .expect("anchor returned even with empty pages");
        assert_eq!(anchor.page_index, 0);
        assert_eq!(anchor.page_pt, (0.0, 0.0));
        assert!(anchor.content_ratio.0 > 0.0);

        let geom_empty_tall = DocumentViewportGeometry {
            pages: Vec::new(),
            total_width_px: 1600.0,
            total_height_px: 2000.0,
            zoom: 2.0,
            scale_factor: 1.0,
            config: ViewportLayoutConfig::default(),
            view_mode: DocumentViewMode::PrintLayout,
        };
        let custom_anchor = ZoomCenterAnchor {
            page_index: 0,
            page_pt: (0.0, 0.0),
            content_ratio: (0.5, 0.5),
            center_vp_px: (400.0, 300.0),
        };
        let (sx, sy) = solve_centered_scroll_offset(&geom_empty_tall, &custom_anchor, vp_size);
        assert!((sx - 400.0).abs() < 1e-6);
        assert!((sy - 700.0).abs() < 1e-6);
    }

    #[test]
    fn hide_whitespace_visible_y_min_offset_is_respected() {
        let vp_size = (800.0, 600.0);
        let mut geom = make_geom(1, 612.0, 792.0, vp_size.0, 2.0);
        geom.pages[0].visible_y_min_pt = 72.0;
        geom.pages[0].visible_y_max_pt = 720.0;
        geom.pages[0].screen_height_px = (720.0 - 72.0) * 2.0;
        geom.total_height_px = geom.pages[0].screen_y_px + geom.pages[0].screen_height_px + 48.0;

        let anchor = ZoomCenterAnchor {
            page_index: 0,
            page_pt: (306.0, 40.0), // above visible_y_min_pt -> clamps to 72.0
            content_ratio: (0.5, 0.1),
            center_vp_px: (400.0, 300.0),
        };
        let (sx, sy) = solve_centered_scroll_offset(&geom, &anchor, vp_size);
        assert_eq!(
            sx,
            (geom.pages[0].screen_x_px + 306.0 * 2.0 - 400.0)
                .clamp(0.0, (geom.total_width_px - vp_size.0).max(0.0))
        );
        // Since content_y = screen_y_px + 0.0 < 300.0, clamped to 0.0
        assert_eq!(sy, 0.0);

        let anchor_mid = ZoomCenterAnchor {
            page_index: 0,
            page_pt: (306.0, 400.0),
            content_ratio: (0.5, 0.5),
            center_vp_px: (400.0, 300.0),
        };
        let (sx2, sy2) = solve_centered_scroll_offset(&geom, &anchor_mid, vp_size);
        let after = geom
            .window_to_page_point((0.0, 0.0), (-sx2, -sy2), (400.0, 300.0))
            .expect("center maps back inside visible band");
        assert!((after.1.1 - 400.0).abs() < 1e-6);
    }

    #[test]
    fn zero_negative_or_non_finite_viewport_size_returns_none() {
        let geom = make_geom(1, 612.0, 792.0, 800.0, 1.0);
        for bad in [
            (0.0, 600.0),
            (800.0, 0.0),
            (-10.0, 600.0),
            (800.0, -1.0),
            (f64::NAN, 600.0),
            (800.0, f64::INFINITY),
            (f64::NEG_INFINITY, 600.0),
        ] {
            assert!(capture_viewport_center_anchor(&geom, (0.0, 0.0), (0.0, 0.0), bad).is_none());
        }
    }

    #[test]
    fn zoom_slot_and_command_predicates_match_expected_ids() {
        for slot in [
            "view.zoom",
            "view.zoom_in",
            "view.zoom_out",
            "view.zoom_fit_width",
            "view.zoom_fit_page",
            "view.zoom_optimal",
        ] {
            assert!(is_zoom_chrome_slot(slot), "expected slot {slot}");
        }
        for slot in ["view.printLayout", "view.singlePage", "edit.copy", ""] {
            assert!(!is_zoom_chrome_slot(slot), "unexpected slot {slot}");
        }

        for cmd in [
            "view.zoom_in",
            "view.zoom_out",
            "view.set_zoom",
            "view.zoom_fit_width",
            "view.zoom_fit_page",
            "view.zoom_optimal",
        ] {
            assert!(is_zoom_command_id(cmd), "expected command {cmd}");
        }
        for cmd in ["edit.moveCaret", "view.printPreview", "format.bold", ""] {
            assert!(!is_zoom_command_id(cmd), "unexpected command {cmd}");
        }
    }
}
