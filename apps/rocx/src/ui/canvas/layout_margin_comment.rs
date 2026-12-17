use super::*;

/// Computes deterministic non-overlapping vertical margin comment cards aligned to `anchor_y_pt * zoom`.
///
/// Suppressed cleanly in [`MarkupViewMode::NoMarkup`] / [`MarkupViewMode::Original`], when
/// `!filter.show_comments`, for hidden authors, or when the viewport outer margin lacks room.
#[must_use]
pub fn layout_margin_comment_balloons(
    threads: &[CommentThread],
    anchors: &[(usize, PageCommentAnchor)],
    geometry: &DocumentViewportGeometry,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    active_comment_id: Option<&str>,
    is_rtl: bool,
) -> Vec<CanvasCommentBalloon> {
    if matches!(mode, MarkupViewMode::NoMarkup | MarkupViewMode::Original)
        || !filter.show_comments
        || threads.is_empty()
        || anchors.is_empty()
        || geometry.pages.is_empty()
    {
        return Vec::new();
    }

    let threads_by_id: BTreeMap<&str, &CommentThread> = threads
        .iter()
        .filter(|t| filter.is_author_visible(&t.root.author))
        .map(|t| (t.root.id.as_str(), t))
        .collect();
    if threads_by_id.is_empty() {
        return Vec::new();
    }

    let mut seen_ids = BTreeSet::new();
    let mut balloons = Vec::new();
    for (page_index, anchor) in anchors {
        if !anchor.anchor_y_pt.is_finite() || !seen_ids.insert(anchor.comment_id.as_str()) {
            continue;
        }
        let Some(thread) = threads_by_id.get(anchor.comment_id.as_str()).copied() else {
            continue;
        };
        let Some(page) = geometry.page_screen_rect(*page_index) else {
            continue;
        };
        let Some((card_x_px, card_width_px)) = balloon_horizontal_placement(geometry, page, is_rtl)
        else {
            continue;
        };
        let preview_text =
            collapse_and_truncate_preview(&thread.root.text, BALLOON_PREVIEW_MAX_CHARS);
        let reply_count = thread.replies.len();
        let card_height_px = compute_balloon_height_px(&preview_text, reply_count, thread.done);
        let clamped_y_pt = anchor
            .anchor_y_pt
            .clamp(page.visible_y_min_pt, page.visible_y_max_pt);
        let anchor_y_px = page.screen_y_px + (clamped_y_pt - page.visible_y_min_pt) * geometry.zoom;
        balloons.push(CanvasCommentBalloon {
            comment_id: thread.root.id.clone(),
            author: thread.root.author.clone(),
            preview_text,
            reply_count,
            resolved: thread.done,
            color_index: thread.author_color,
            active: active_comment_id == Some(thread.root.id.as_str()),
            page_index: *page_index,
            anchor_y_px,
            card_x_px,
            card_y_px: anchor_y_px,
            card_width_px,
            card_height_px,
        });
    }

    balloons.sort_by(|a, b| {
        a.page_index
            .cmp(&b.page_index)
            .then_with(|| a.anchor_y_px.total_cmp(&b.anchor_y_px))
            .then_with(|| a.comment_id.cmp(&b.comment_id))
    });
    resolve_balloon_vertical_positions(&mut balloons, geometry.total_height_px);
    balloons
}

pub(super) fn band_clear_of_other_pages(
    geometry: &DocumentViewportGeometry,
    page: &PageViewportRect,
    x: f64,
    width: f64,
) -> bool {
    let page_y0 = page.screen_y_px;
    let page_y1 = page.screen_y_px + page.screen_height_px;
    let x1 = x + width;
    !geometry.pages.iter().any(|other| {
        if other.page_index == page.page_index {
            return false;
        }
        let oy0 = other.screen_y_px;
        let oy1 = other.screen_y_px + other.screen_height_px;
        let ox0 = other.screen_x_px;
        let ox1 = other.screen_x_px + other.screen_width_px;
        oy0 < page_y1
            && oy1 > page_y0
            && ox0 < x1 + BALLOON_PAGE_GAP_PX
            && ox1 + BALLOON_PAGE_GAP_PX > x
    })
}

pub(super) fn balloon_side_placement(
    geometry: &DocumentViewportGeometry,
    page: &PageViewportRect,
    place_left: bool,
) -> Option<(f64, f64)> {
    if place_left {
        let available = page.screen_x_px - BALLOON_PAGE_GAP_PX - BALLOON_OUTER_PADDING_PX;
        if available < BALLOON_MIN_WIDTH_PX {
            return None;
        }
        let width = available.min(BALLOON_MAX_WIDTH_PX);
        let x = page.screen_x_px - BALLOON_PAGE_GAP_PX - width;
        band_clear_of_other_pages(geometry, page, x, width).then_some((x, width))
    } else {
        let page_right = page.screen_x_px + page.screen_width_px;
        let available =
            geometry.total_width_px - page_right - BALLOON_PAGE_GAP_PX - BALLOON_OUTER_PADDING_PX;
        if available < BALLOON_MIN_WIDTH_PX {
            return None;
        }
        let width = available.min(BALLOON_MAX_WIDTH_PX);
        let x = page_right + BALLOON_PAGE_GAP_PX;
        band_clear_of_other_pages(geometry, page, x, width).then_some((x, width))
    }
}

pub(super) fn balloon_horizontal_placement(
    geometry: &DocumentViewportGeometry,
    page: &PageViewportRect,
    is_rtl: bool,
) -> Option<(f64, f64)> {
    balloon_side_placement(geometry, page, is_rtl)
        .or_else(|| balloon_side_placement(geometry, page, !is_rtl))
}

pub(super) fn collapse_and_truncate_preview(raw: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut truncated = false;
    for word in raw.split_whitespace() {
        if !out.is_empty() {
            if count + 1 >= max_chars {
                truncated = true;
                break;
            }
            out.push(' ');
            count += 1;
        }
        for ch in word.chars().filter(|c| !c.is_control()) {
            if count >= max_chars {
                truncated = true;
                break;
            }
            out.push(ch);
            count += 1;
        }
        if truncated {
            break;
        }
    }
    if truncated {
        out.push('…');
    }
    out
}

pub(super) fn compute_balloon_height_px(preview: &str, reply_count: usize, resolved: bool) -> f64 {
    let mut height = 56.0;
    if preview.chars().count() > 30 {
        height += 14.0;
    }
    if reply_count > 0 || resolved {
        height += 14.0;
    }
    height
}

pub(super) fn resolve_balloon_vertical_positions(
    balloons: &mut Vec<CanvasCommentBalloon>,
    total_height_px: f64,
) {
    if balloons.is_empty() {
        return;
    }
    let min_y = BALLOON_OUTER_PADDING_PX;
    let max_bottom = (total_height_px - BALLOON_OUTER_PADDING_PX).max(min_y);

    let mut cursor_y = min_y;
    for b in balloons.iter_mut() {
        let max_y = (max_bottom - b.card_height_px).max(min_y);
        let desired = b.anchor_y_px.clamp(min_y, max_y);
        b.card_y_px = desired.max(cursor_y);
        cursor_y = b.card_y_px + b.card_height_px + BALLOON_GAP_PX;
    }

    if let Some(last) = balloons.last_mut()
        && last.card_y_px + last.card_height_px > max_bottom
    {
        last.card_y_px = (max_bottom - last.card_height_px).max(min_y);
        for idx in (0..balloons.len().saturating_sub(1)).rev() {
            let max_allowed =
                balloons[idx + 1].card_y_px - BALLOON_GAP_PX - balloons[idx].card_height_px;
            balloons[idx].card_y_px = balloons[idx].card_y_px.min(max_allowed).max(min_y);
        }
    }

    let mut next_allowed = min_y;
    balloons.retain_mut(|b| {
        let y = b.card_y_px.max(next_allowed);
        if y + b.card_height_px > max_bottom + 0.5 {
            return false;
        }
        b.card_y_px = y;
        next_allowed = y + b.card_height_px + BALLOON_GAP_PX;
        true
    });
}

/// Computes deterministic non-overlapping comment icons positioned along each page's right border.
///
/// Suppressed cleanly in [`MarkupViewMode::NoMarkup`] / [`MarkupViewMode::Original`], when
/// `!filter.show_comments`, or for hidden authors.
#[must_use]
pub fn layout_page_border_comment_icons(
    threads: &[CommentThread],
    anchors: &[(usize, PageCommentAnchor)],
    geometry: &DocumentViewportGeometry,
    mode: MarkupViewMode,
    filter: &MarkupFilter,
    active_comment_id: Option<&str>,
) -> Vec<CanvasCommentIcon> {
    if matches!(mode, MarkupViewMode::NoMarkup | MarkupViewMode::Original)
        || !filter.show_comments
        || threads.is_empty()
        || anchors.is_empty()
        || geometry.pages.is_empty()
    {
        return Vec::new();
    }

    let threads_by_id: BTreeMap<&str, &CommentThread> = threads
        .iter()
        .filter(|t| filter.is_author_visible(&t.root.author))
        .map(|t| (t.root.id.as_str(), t))
        .collect();
    if threads_by_id.is_empty() {
        return Vec::new();
    }

    let mut seen_ids = BTreeSet::new();
    let mut icons = Vec::new();
    for (page_index, anchor) in anchors {
        if !anchor.anchor_y_pt.is_finite() || !seen_ids.insert(anchor.comment_id.as_str()) {
            continue;
        }
        let Some(thread) = threads_by_id.get(anchor.comment_id.as_str()).copied() else {
            continue;
        };
        let Some(page) = geometry.page_screen_rect(*page_index) else {
            continue;
        };
        let page_right = page.screen_x_px + page.screen_width_px;
        let ideal_x = page_right - (COMMENT_BORDER_ICON_SIZE_PX * 0.5);
        let max_x =
            (geometry.total_width_px - COMMENT_BORDER_ICON_SIZE_PX - COMMENT_BORDER_ICON_GAP_PX)
                .max(0.0);
        let icon_x_px = ideal_x.min(max_x).max(page.screen_x_px);
        let clamped_y_pt = anchor
            .anchor_y_pt
            .clamp(page.visible_y_min_pt, page.visible_y_max_pt);
        let anchor_y_px = page.screen_y_px + (clamped_y_pt - page.visible_y_min_pt) * geometry.zoom;
        let icon_y_px = anchor_y_px - (COMMENT_BORDER_ICON_SIZE_PX * 0.5);
        icons.push(CanvasCommentIcon {
            comment_id: thread.root.id.clone(),
            author: thread.root.author.clone(),
            preview_text: collapse_and_truncate_preview(
                &thread.root.text,
                BALLOON_PREVIEW_MAX_CHARS,
            ),
            reply_count: thread.replies.len(),
            resolved: thread.done,
            color_index: thread.author_color,
            active: active_comment_id == Some(thread.root.id.as_str()),
            page_index: *page_index,
            anchor_y_px,
            icon_x_px,
            icon_y_px,
            icon_size_px: COMMENT_BORDER_ICON_SIZE_PX,
        });
    }

    icons.sort_by(|a, b| {
        a.page_index
            .cmp(&b.page_index)
            .then_with(|| a.anchor_y_px.total_cmp(&b.anchor_y_px))
            .then_with(|| a.comment_id.cmp(&b.comment_id))
    });
    resolve_comment_icon_vertical_positions(&mut icons, geometry);
    icons
}

pub(super) fn resolve_comment_icon_vertical_positions(
    icons: &mut [CanvasCommentIcon],
    geometry: &DocumentViewportGeometry,
) {
    let mut start = 0usize;
    while start < icons.len() {
        let page_idx = icons[start].page_index;
        let mut end = start + 1;
        while end < icons.len() && icons[end].page_index == page_idx {
            end += 1;
        }
        if let Some(page) = geometry.page_screen_rect(page_idx) {
            let min_y = page.screen_y_px + COMMENT_BORDER_ICON_GAP_PX;
            let max_bottom =
                (page.screen_y_px + page.screen_height_px - COMMENT_BORDER_ICON_GAP_PX).max(min_y);
            let slice = &mut icons[start..end];
            let mut cursor_y = min_y;
            for icon in slice.iter_mut() {
                let max_y = (max_bottom - icon.icon_size_px).max(min_y);
                let desired = icon.icon_y_px.clamp(min_y, max_y);
                icon.icon_y_px = desired.max(cursor_y);
                cursor_y = icon.icon_y_px + icon.icon_size_px + COMMENT_BORDER_ICON_GAP_PX;
            }
            if let Some(last) = slice.last_mut()
                && last.icon_y_px + last.icon_size_px > max_bottom
            {
                last.icon_y_px = (max_bottom - last.icon_size_px).max(min_y);
                for idx in (0..slice.len().saturating_sub(1)).rev() {
                    let max_allowed = slice[idx + 1].icon_y_px
                        - COMMENT_BORDER_ICON_GAP_PX
                        - slice[idx].icon_size_px;
                    slice[idx].icon_y_px = slice[idx].icon_y_px.min(max_allowed).max(min_y);
                }
            }
        }
        start = end;
    }
}

/// Returns `true` when ruler edits and pointer drags must be blocked (`ReadMode`, `PrintPreview`,
/// `Outline`, or enforced `ReadOnly` document protection).
#[must_use]
pub fn is_ruler_read_only(session: &EditorSession) -> bool {
    is_canvas_read_only(session) || session.view_mode() == DocumentViewMode::Outline
}

/// Cycles `RulerTabAlignment` along `Left -> Center -> Right -> Decimal -> Bar -> Left`.
#[must_use]
pub const fn next_ruler_tab_alignment(alignment: RulerTabAlignment) -> RulerTabAlignment {
    match alignment {
        RulerTabAlignment::Left => RulerTabAlignment::Center,
        RulerTabAlignment::Center => RulerTabAlignment::Right,
        RulerTabAlignment::Right => RulerTabAlignment::Decimal,
        RulerTabAlignment::Decimal => RulerTabAlignment::Bar,
        RulerTabAlignment::Bar => RulerTabAlignment::Left,
    }
}

/// Returns the JSON wire string expected by `"paragraph.tabs"` for `alignment`.
#[must_use]
pub const fn ruler_tab_alignment_wire(alignment: RulerTabAlignment) -> &'static str {
    match alignment {
        RulerTabAlignment::Left => "left",
        RulerTabAlignment::Center => "center",
        RulerTabAlignment::Right => "right",
        RulerTabAlignment::Decimal => "decimal",
        RulerTabAlignment::Bar => "bar",
    }
}

/// Returns the `rocx-i18n` localization key naming `alignment`.
#[must_use]
pub const fn ruler_tab_alignment_i18n_key(alignment: RulerTabAlignment) -> &'static str {
    match alignment {
        RulerTabAlignment::Left => "ruler.tabLeft",
        RulerTabAlignment::Center => "ruler.tabCenter",
        RulerTabAlignment::Right => "ruler.tabRight",
        RulerTabAlignment::Decimal => "ruler.tabDecimal",
        RulerTabAlignment::Bar => "ruler.tabBar",
    }
}

/// Maps `RulerTabAlignment` to layout `TabStopAlignment` for ruler rendering.
#[must_use]
pub const fn ruler_tab_alignment_to_stop(alignment: RulerTabAlignment) -> TabStopAlignment {
    match alignment {
        RulerTabAlignment::Left => TabStopAlignment::Left,
        RulerTabAlignment::Center => TabStopAlignment::Center,
        RulerTabAlignment::Right => TabStopAlignment::Right,
        RulerTabAlignment::Decimal => TabStopAlignment::Decimal,
        RulerTabAlignment::Bar => TabStopAlignment::Bar,
    }
}

/// Formats localized tooltip combining the active tab stop alignment name and cycler hint.
#[must_use]
pub fn ruler_tab_alignment_tooltip(cat: &Catalog, alignment: RulerTabAlignment) -> String {
    format!(
        "{} — {}",
        cat.translate(ruler_tab_alignment_i18n_key(alignment)),
        cat.translate("ruler.tabAlignmentTooltip")
    )
}

pub(super) fn safe_clamp_f64(val: f64, min: f64, max: f64, fallback: f64) -> f64 {
    let lo = if min.is_finite() { min } else { 0.0 };
    let hi = if max.is_finite() { max.max(lo) } else { lo };
    if val.is_finite() {
        val.clamp(lo, hi)
    } else if fallback.is_finite() {
        fallback.clamp(lo, hi)
    } else {
        lo
    }
}

pub(super) const fn is_continuous_view_mode(mode: DocumentViewMode) -> bool {
    matches!(mode, DocumentViewMode::WebLayout | DocumentViewMode::Draft)
}

pub(super) fn sanitize_viewport_zoom(zoom: f64) -> f64 {
    if zoom.is_finite() && zoom > 0.0 {
        zoom.clamp(0.1, 8.0)
    } else {
        1.0
    }
}

pub(super) fn sanitize_viewport_width(viewport_width_px: f64) -> f64 {
    if viewport_width_px.is_finite() && viewport_width_px > 0.0 {
        viewport_width_px
    } else {
        800.0
    }
}

pub(super) fn compute_visible_y_band(
    page: &rocx_layout::PageLayout,
    hide_whitespace: bool,
) -> (f64, f64) {
    if !page.height_pt.is_finite() || page.height_pt <= 0.0 {
        return (0.0, 0.0);
    }
    if !hide_whitespace {
        return (0.0, page.height_pt);
    }
    let raw_min = if page.content_rect.y0.is_finite() {
        page.content_rect.y0.clamp(0.0, page.height_pt)
    } else {
        0.0
    };
    let raw_max = if page.content_rect.y1.is_finite() {
        page.content_rect.y1.clamp(0.0, page.height_pt)
    } else {
        page.height_pt
    };
    if raw_max > raw_min + 1.0 {
        (raw_min, raw_max)
    } else {
        (0.0, page.height_pt)
    }
}

pub(super) fn prepare_page_metrics(
    layout: &DocumentLayout,
    zoom: f64,
    hide_ws: bool,
) -> Vec<PreparedPageMetrics> {
    layout
        .pages
        .iter()
        .map(|page| {
            let (vis_y_min_pt, vis_y_max_pt) = compute_visible_y_band(page, hide_ws);
            PreparedPageMetrics {
                page_index: page.page_index,
                display_page_number: page.display_page_number,
                width_pt: page.width_pt,
                height_pt: page.height_pt,
                screen_w: page.width_pt * zoom,
                screen_h: (vis_y_max_pt - vis_y_min_pt) * zoom,
                vis_y_min_pt,
                vis_y_max_pt,
            }
        })
        .collect()
}

pub(super) fn place_book_page(
    m: &PreparedPageMetrics,
    y: f64,
    spine_x: f64,
    is_left_slot: bool,
) -> PageViewportRect {
    let screen_x_px = if is_left_slot {
        spine_x - m.screen_w
    } else {
        spine_x + BOOK_SPINE_GAP_PX
    };
    PageViewportRect {
        page_index: m.page_index,
        width_pt: m.width_pt,
        height_pt: m.height_pt,
        screen_x_px,
        screen_y_px: y,
        screen_width_px: m.screen_w,
        screen_height_px: m.screen_h,
        visible_y_min_pt: m.vis_y_min_pt,
        visible_y_max_pt: m.vis_y_max_pt,
        is_book_left: is_left_slot,
        is_book_right: !is_left_slot,
    }
}

pub(super) fn build_book_view_pages(
    metrics: &[PreparedPageMetrics],
    safe_vp_w: f64,
    safe_zoom: f64,
    side_padding: f64,
    gap_px: f64,
    is_rtl: bool,
) -> (Vec<PageViewportRect>, f64, f64) {
    let slot_w = metrics.iter().map(|m| m.screen_w).fold(0.0_f64, f64::max);
    let spread_w = slot_w * 2.0 + BOOK_SPINE_GAP_PX;
    let total_width_px = safe_vp_w.max(spread_w + side_padding * 2.0);
    let spread_x0 = ((total_width_px - spread_w) * 0.5).max(side_padding);
    let spine_x = spread_x0 + slot_w;

    let mut pages = Vec::with_capacity(metrics.len());
    let mut cursor_y = PAGE_PADDING_TOP_PT * safe_zoom;

    let even_start = metrics
        .first()
        .is_some_and(|first| first.display_page_number.is_multiple_of(2));
    let paired_slice = if even_start {
        metrics
    } else {
        if let Some(cover) = metrics.first() {
            pages.push(place_book_page(cover, cursor_y, spine_x, is_rtl));
            cursor_y += cover.screen_h + gap_px;
        }
        metrics.get(1..).unwrap_or_default()
    };
    for pair in paired_slice.chunks(2) {
        let row_h = pair.iter().map(|m| m.screen_h).fold(0.0_f64, f64::max);
        if let Some(first) = pair.first() {
            pages.push(place_book_page(first, cursor_y, spine_x, !is_rtl));
        }
        if let Some(second) = pair.get(1) {
            pages.push(place_book_page(second, cursor_y, spine_x, is_rtl));
        }
        cursor_y += row_h + gap_px;
    }

    let total_height_px = cursor_y - gap_px + PAGE_PADDING_BOTTOM_PT * safe_zoom;
    (pages, total_width_px, total_height_px)
}

pub(super) fn plan_grid_rows(
    metrics: &[PreparedPageMetrics],
    avail_w: f64,
    gap_px: f64,
    config: ViewportLayoutConfig,
) -> Vec<Range<usize>> {
    if let Some(cols) = config.forced_columns {
        let step = cols.max(1);
        return (0..metrics.len())
            .step_by(step)
            .map(|start| start..(start + step).min(metrics.len()))
            .collect();
    }
    if config.spread_mode == PageSpreadMode::SinglePage {
        return (0..metrics.len()).map(|i| i..(i + 1)).collect();
    }
    let mut rows = Vec::new();
    let mut row_start = 0usize;
    let mut row_w = 0.0_f64;
    for (idx, m) in metrics.iter().enumerate() {
        if idx > row_start && row_w + gap_px + m.screen_w > avail_w {
            rows.push(row_start..idx);
            row_start = idx;
            row_w = m.screen_w;
        } else {
            row_w = if idx == row_start {
                m.screen_w
            } else {
                row_w + gap_px + m.screen_w
            };
        }
    }
    if row_start < metrics.len() {
        rows.push(row_start..metrics.len());
    }
    rows
}

pub(super) fn row_width_px(row: &[PreparedPageMetrics], gap_px: f64) -> f64 {
    if row.is_empty() {
        return 0.0;
    }
    let sum_w: f64 = row.iter().map(|m| m.screen_w).sum();
    sum_w + gap_px * ((row.len() - 1) as f64)
}

pub(super) fn place_grid_row(
    row: &[PreparedPageMetrics],
    row_x0: f64,
    row_w: f64,
    cursor_y: f64,
    gap_px: f64,
    is_rtl: bool,
    out: &mut Vec<PageViewportRect>,
) {
    if is_rtl {
        let mut right_edge = row_x0 + row_w;
        for m in row {
            right_edge -= m.screen_w;
            out.push(PageViewportRect {
                page_index: m.page_index,
                width_pt: m.width_pt,
                height_pt: m.height_pt,
                screen_x_px: right_edge,
                screen_y_px: cursor_y,
                screen_width_px: m.screen_w,
                screen_height_px: m.screen_h,
                visible_y_min_pt: m.vis_y_min_pt,
                visible_y_max_pt: m.vis_y_max_pt,
                is_book_left: false,
                is_book_right: false,
            });
            right_edge -= gap_px;
        }
    } else {
        let mut left_edge = row_x0;
        for m in row {
            out.push(PageViewportRect {
                page_index: m.page_index,
                width_pt: m.width_pt,
                height_pt: m.height_pt,
                screen_x_px: left_edge,
                screen_y_px: cursor_y,
                screen_width_px: m.screen_w,
                screen_height_px: m.screen_h,
                visible_y_min_pt: m.vis_y_min_pt,
                visible_y_max_pt: m.vis_y_max_pt,
                is_book_left: false,
                is_book_right: false,
            });
            left_edge += m.screen_w + gap_px;
        }
    }
}

pub(super) fn build_grid_view_pages(
    metrics: &[PreparedPageMetrics],
    safe_vp_w: f64,
    safe_zoom: f64,
    side_padding: f64,
    gap_px: f64,
    hide_ws: bool,
    config: ViewportLayoutConfig,
) -> (Vec<PageViewportRect>, f64, f64) {
    let avail_w = (safe_vp_w - side_padding * 2.0).max(0.0);
    let rows = plan_grid_rows(metrics, avail_w, gap_px, config);
    let max_row_w = rows
        .iter()
        .map(|r| row_width_px(&metrics[r.clone()], gap_px))
        .fold(0.0_f64, f64::max);
    let total_width_px = safe_vp_w.max(max_row_w + side_padding * 2.0);

    let flush_vertical = hide_ws || side_padding == 0.0;
    let top_pad = if flush_vertical {
        0.0
    } else {
        PAGE_PADDING_TOP_PT * safe_zoom
    };
    let row_gap = if flush_vertical { 0.0 } else { gap_px };
    let bottom_pad = if flush_vertical {
        0.0
    } else {
        PAGE_PADDING_BOTTOM_PT * safe_zoom
    };

    let mut pages = Vec::with_capacity(metrics.len());
    let mut cursor_y = top_pad;
    for range in rows {
        let row = &metrics[range];
        let row_w = row_width_px(row, gap_px);
        let row_h = row.iter().map(|m| m.screen_h).fold(0.0_f64, f64::max);
        let row_x0 = ((total_width_px - row_w) * 0.5).max(side_padding);
        place_grid_row(
            row,
            row_x0,
            row_w,
            cursor_y,
            gap_px,
            config.is_rtl,
            &mut pages,
        );
        cursor_y += row_h + row_gap;
    }
    let total_height_px = cursor_y - row_gap + bottom_pad;
    (pages, total_width_px, total_height_px)
}

pub(super) fn build_tabs_json_payload(
    mut next_stops: Vec<(i64, &'static str, &'static str)>,
    mut clear_twips: BTreeSet<i64>,
) -> Option<serde_json::Value> {
    next_stops.sort_by_key(|(pos, _, _)| *pos);
    for (pos, _, _) in &next_stops {
        clear_twips.remove(pos);
    }
    let stops_json: Vec<serde_json::Value> = next_stops
        .into_iter()
        .map(|(pos, align, leader)| {
            json!({
                "positionTwips": pos,
                "alignment": align,
                "leader": leader,
            })
        })
        .collect();
    let clear_vec: Vec<i64> = clear_twips.into_iter().collect();
    Some(json!({
        "stops": stops_json,
        "inForcePositionsTwips": clear_vec,
    }))
}
