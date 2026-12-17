use super::{
    AppendPageTilesSpec, Arc, AxisTileRangeQuery, MAX_TILE_EDGE_PX, OVERSCAN_TILES,
    PageDisplayList, PagePaintCache, PlannerPageBounds, Range, RenderImage, ResolvedVerticalClip,
    RgbaTile, ScheduledTile, TILE_PX, TileConversionError, TileKey, TileRequest,
};

/// Computes clamped HiDPI raster scale `(zoom * os_scale)` in `(0.125..=MAX_SCALE_FACTOR)`.
#[must_use]
pub fn effective_raster_scale(zoom: f64, os_scale: f32) -> f64 {
    let raw = zoom * f64::from(os_scale);
    if raw.is_finite() {
        raw.clamp(0.125, rocx_render::MAX_SCALE_FACTOR)
    } else {
        1.0
    }
}

/// Quantizes `scale` into deterministic milli-units for `TileKey`.
#[must_use]
pub fn scale_key_milli(scale: f64) -> u32 {
    (scale.clamp(0.125, rocx_render::MAX_SCALE_FACTOR) * 1000.0).round() as u32
}

pub(super) fn validate_pixel_buffer_len(
    actual_len: usize,
    width_px: u32,
    height_px: u32,
) -> Result<usize, TileConversionError> {
    if width_px == 0
        || height_px == 0
        || width_px > MAX_TILE_EDGE_PX
        || height_px > MAX_TILE_EDGE_PX
    {
        return Err(TileConversionError::InvalidDimensions {
            width_px,
            height_px,
        });
    }
    let expected = (width_px as usize)
        .checked_mul(height_px as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(TileConversionError::InvalidDimensions {
            width_px,
            height_px,
        })?;
    if actual_len != expected {
        return Err(TileConversionError::LengthMismatch {
            expected,
            actual: actual_len,
        });
    }
    Ok(expected)
}

pub(super) fn build_render_image_from_bgra(
    width_px: u32,
    height_px: u32,
    bgra: Vec<u8>,
) -> Result<Arc<RenderImage>, TileConversionError> {
    let buffer = image::RgbaImage::from_raw(width_px, height_px, bgra).ok_or(
        TileConversionError::InvalidDimensions {
            width_px,
            height_px,
        },
    )?;
    let frame = image::Frame::new(buffer);
    Ok(Arc::new(RenderImage::new(vec![frame])))
}

/// Converts straight RGBA8 pixels (`[r, g, b, a]`) into GPUI straight BGRA8 bytes (`[b, g, r, a]`).
pub fn rgba_to_bgra(
    pixels: &[u8],
    width_px: u32,
    height_px: u32,
) -> Result<Vec<u8>, TileConversionError> {
    let expected = validate_pixel_buffer_len(pixels.len(), width_px, height_px)?;
    let mut bgra = Vec::with_capacity(expected);
    for rgba in pixels.as_chunks::<4>().0 {
        bgra.extend_from_slice(&[rgba[2], rgba[1], rgba[0], rgba[3]]);
    }
    Ok(bgra)
}

/// Converts straight RGBA8 pixels into GPUI straight BGRA8 bytes in-place without allocating.
pub fn rgba_to_bgra_in_place(
    pixels: &mut [u8],
    width_px: u32,
    height_px: u32,
) -> Result<(), TileConversionError> {
    let _ = validate_pixel_buffer_len(pixels.len(), width_px, height_px)?;
    for rgba in pixels.as_chunks_mut::<4>().0 {
        rgba.swap(0, 2);
    }
    Ok(())
}

/// Converts a borrowed `RgbaTile` into a GPUI `RenderImage` (straight BGRA8).
pub fn rgba_tile_to_render_image(tile: &RgbaTile) -> Result<Arc<RenderImage>, TileConversionError> {
    let bgra = rgba_to_bgra(&tile.pixels, tile.width_px, tile.height_px)?;
    build_render_image_from_bgra(tile.width_px, tile.height_px, bgra)
}

/// Converts an owned `RgbaTile` into a GPUI `RenderImage` in-place, reusing its pixel buffer.
pub fn rgba_tile_into_render_image(
    mut tile: RgbaTile,
) -> Result<Arc<RenderImage>, TileConversionError> {
    rgba_to_bgra_in_place(&mut tile.pixels, tile.width_px, tile.height_px)?;
    build_render_image_from_bgra(tile.width_px, tile.height_px, tile.pixels)
}

/// Returns sorted unique page indices intersecting the overscan-expanded viewport rectangle.
#[must_use]
pub fn visible_page_indices_for_viewport(
    pages: &[PlannerPageBounds],
    viewport_content_rect: (f64, f64, f64, f64),
    zoom: f64,
    os_scale: f32,
) -> Vec<usize> {
    let (vx, vy, vw, vh) = viewport_content_rect;
    if pages.is_empty() || vw <= 0.0 || vh <= 0.0 || !zoom.is_finite() || zoom <= 0.0 {
        return Vec::new();
    }
    let scale_milli = scale_key_milli(effective_raster_scale(zoom, os_scale));
    let raster_scale = f64::from(scale_milli) / 1000.0;
    let tile_logical_span_px = (f64::from(TILE_PX) / raster_scale) * zoom;
    let overscan_px = tile_logical_span_px * (OVERSCAN_TILES as f64);
    let exp_x0 = vx - overscan_px;
    let exp_y0 = vy - overscan_px;
    let exp_x1 = vx + vw + overscan_px;
    let exp_y1 = vy + vh + overscan_px;

    let mut indices = Vec::new();
    for page in pages {
        let page_x1 = page.content_x_px + page.content_width_px;
        let page_y1 = page.content_y_px + page.content_height_px;
        if page_x1 > exp_x0
            && page.content_x_px < exp_x1
            && page_y1 > exp_y0
            && page.content_y_px < exp_y1
            && indices.last() != Some(&page.page_index)
        {
            indices.push(page.page_index);
        }
    }
    indices
}

/// Plans visible tiles plus a `OVERSCAN_TILES` perimeter bounded strictly to intersecting viewport
/// bounds, hashing each tile independently against `paint_cache`'s per-page display lists.
#[must_use]
pub fn plan_visible_tiles_with_paint_cache(
    pages: &[PlannerPageBounds],
    paint_cache: &PagePaintCache,
    viewport_content_rect: (f64, f64, f64, f64),
    zoom: f64,
    os_scale: f32,
) -> Vec<ScheduledTile> {
    let (vx, vy, vw, vh) = viewport_content_rect;
    if pages.is_empty() || vw <= 0.0 || vh <= 0.0 || !zoom.is_finite() || zoom <= 0.0 {
        return Vec::new();
    }

    let scale_milli = scale_key_milli(effective_raster_scale(zoom, os_scale));
    let raster_scale = f64::from(scale_milli) / 1000.0;
    let tile_logical_span_px = (f64::from(TILE_PX) / raster_scale) * zoom;
    let overscan_px = tile_logical_span_px * (OVERSCAN_TILES as f64);
    let expanded_rect = (
        vx - overscan_px,
        vy - overscan_px,
        vx + vw + overscan_px,
        vy + vh + overscan_px,
    );

    let mut out = Vec::new();
    for page in pages {
        let Some((list, _)) = paint_cache.page(page.page_index) else {
            continue;
        };
        append_page_tiles_hashed(
            page,
            &list,
            expanded_rect,
            zoom,
            raster_scale,
            scale_milli,
            &mut out,
        );
    }
    out
}

/// Plans visible tiles plus a `OVERSCAN_TILES` perimeter bounded strictly to intersecting viewport bounds.
#[must_use]
pub fn plan_visible_tiles(
    pages: &[PlannerPageBounds],
    page_hashes: &[u64],
    viewport_content_rect: (f64, f64, f64, f64),
    zoom: f64,
    os_scale: f32,
) -> Vec<ScheduledTile> {
    let (vx, vy, vw, vh) = viewport_content_rect;
    if pages.is_empty() || vw <= 0.0 || vh <= 0.0 || !zoom.is_finite() || zoom <= 0.0 {
        return Vec::new();
    }

    let scale_milli = scale_key_milli(effective_raster_scale(zoom, os_scale));
    let raster_scale = f64::from(scale_milli) / 1000.0;
    let tile_logical_span_px = (f64::from(TILE_PX) / raster_scale) * zoom;
    let overscan_px = tile_logical_span_px * (OVERSCAN_TILES as f64);
    let expanded_rect = (
        vx - overscan_px,
        vy - overscan_px,
        vx + vw + overscan_px,
        vy + vh + overscan_px,
    );

    let mut out = Vec::new();
    for page in pages {
        let Some(&content_hash) = page_hashes.get(page.page_index) else {
            continue;
        };
        append_page_tiles(
            page,
            content_hash,
            expanded_rect,
            zoom,
            raster_scale,
            scale_milli,
            &mut out,
        );
    }
    out
}

pub(super) fn resolve_vertical_clip_px(
    page: &PlannerPageBounds,
    raster_scale: f64,
    page_px_h: u32,
) -> Option<ResolvedVerticalClip> {
    if !page.height_pt.is_finite() || page.height_pt <= 0.0 {
        return None;
    }
    let vis_min_pt = if page.visible_y_min_pt.is_finite() {
        page.visible_y_min_pt.clamp(0.0, page.height_pt)
    } else {
        0.0
    };
    let vis_max_pt = if page.visible_y_max_pt.is_finite() {
        page.visible_y_max_pt.clamp(vis_min_pt, page.height_pt)
    } else {
        page.height_pt
    };
    if vis_max_pt <= vis_min_pt {
        return None;
    }
    let is_clipped = vis_min_pt > 0.0 || vis_max_pt < page.height_pt;
    let clip_px_y0 = if is_clipped {
        ((vis_min_pt * raster_scale).floor().max(0.0) as u32).min(page_px_h)
    } else {
        0
    };
    let clip_px_y1 = if is_clipped {
        ((vis_max_pt * raster_scale).ceil().max(0.0) as u32).min(page_px_h)
    } else {
        page_px_h
    };
    if clip_px_y1 <= clip_px_y0 {
        return None;
    }
    let clip_key = if is_clipped {
        (clip_px_y0, clip_px_y1)
    } else {
        (0, 0)
    };
    Some(ResolvedVerticalClip {
        vis_min_pt,
        clip_px_y0,
        clip_px_y1,
        clip_key,
    })
}

pub(super) fn append_page_tiles_hashed(
    page: &PlannerPageBounds,
    page_list: &PageDisplayList,
    expanded_rect: (f64, f64, f64, f64),
    zoom: f64,
    raster_scale: f64,
    scale_milli: u32,
    out: &mut Vec<ScheduledTile>,
) {
    append_page_tiles_inner(
        &AppendPageTilesSpec {
            page,
            fixed_hash: None,
            page_list: Some(page_list),
            expanded_rect,
            zoom,
            raster_scale,
            scale_milli,
        },
        out,
    );
}

pub(super) fn append_page_tiles(
    page: &PlannerPageBounds,
    content_hash: u64,
    expanded_rect: (f64, f64, f64, f64),
    zoom: f64,
    raster_scale: f64,
    scale_milli: u32,
    out: &mut Vec<ScheduledTile>,
) {
    append_page_tiles_inner(
        &AppendPageTilesSpec {
            page,
            fixed_hash: Some(content_hash),
            page_list: None,
            expanded_rect,
            zoom,
            raster_scale,
            scale_milli,
        },
        out,
    );
}

pub(super) fn append_page_tiles_inner(
    spec: &AppendPageTilesSpec<'_>,
    out: &mut Vec<ScheduledTile>,
) {
    let page = spec.page;
    let expanded_rect = spec.expanded_rect;
    let zoom = spec.zoom;
    let raster_scale = spec.raster_scale;
    let scale_milli = spec.scale_milli;
    let (exp_x0, exp_y0, exp_x1, exp_y1) = expanded_rect;
    let page_x1 = page.content_x_px + page.content_width_px;
    let page_y1 = page.content_y_px + page.content_height_px;
    if page_x1 <= exp_x0
        || page.content_x_px >= exp_x1
        || page_y1 <= exp_y0
        || page.content_y_px >= exp_y1
    {
        return;
    }

    if !page.width_pt.is_finite()
        || !page.height_pt.is_finite()
        || page.width_pt <= 0.0
        || page.height_pt <= 0.0
        || !raster_scale.is_finite()
        || raster_scale <= 0.0
    {
        return;
    }

    let page_px_w = (page.width_pt * raster_scale).ceil().max(1.0) as u32;
    let page_px_h = (page.height_pt * raster_scale).ceil().max(1.0) as u32;
    let Some(vclip) = resolve_vertical_clip_px(page, raster_scale, page_px_h) else {
        return;
    };

    let Some((col_start, col_end)) = visible_tile_axis_range(&AxisTileRangeQuery {
        rel_min: exp_x0 - page.content_x_px,
        rel_max: exp_x1 - page.content_x_px,
        content_span_px: page.content_width_px,
        zoom,
        raster_scale,
        page_px_span: page_px_w,
        clip_px_min: 0,
        clip_px_max: page_px_w,
    }) else {
        return;
    };
    let Some((row_start, row_end)) = visible_tile_axis_range(&AxisTileRangeQuery {
        rel_min: exp_y0 - page.content_y_px,
        rel_max: exp_y1 - page.content_y_px,
        content_span_px: page.content_height_px,
        zoom,
        raster_scale,
        page_px_span: page_px_h,
        clip_px_min: vclip.clip_px_y0,
        clip_px_max: vclip.clip_px_y1,
    }) else {
        return;
    };

    for row in row_start..=row_end {
        let raw_origin_y = u32::from(row) * TILE_PX;
        let origin_y = raw_origin_y.max(vclip.clip_px_y0);
        let end_y = (raw_origin_y + TILE_PX).min(vclip.clip_px_y1);
        let height_px = end_y.saturating_sub(origin_y);
        if height_px == 0 {
            continue;
        }
        let y0_pt = f64::from(origin_y) / raster_scale;
        let y1_pt = (f64::from(end_y) / raster_scale).min(page.height_pt);
        let screen_y_px = page.content_y_px + (y0_pt - vclip.vis_min_pt) * zoom;
        let screen_height_px = ((y1_pt - y0_pt) * zoom).max(0.0);
        for col in col_start..=col_end {
            let origin_x = u32::from(col) * TILE_PX;
            let width_px = TILE_PX.min(page_px_w.saturating_sub(origin_x));
            if width_px == 0 {
                continue;
            }
            let x0_pt = f64::from(origin_x) / raster_scale;
            let x1_pt = (f64::from(origin_x + width_px) / raster_scale).min(page.width_pt);
            let content_hash = match (spec.fixed_hash, spec.page_list) {
                (Some(h), _) => h,
                (None, Some(list)) => {
                    list.tile_content_hash(kurbo::Rect::new(x0_pt, y0_pt, x1_pt, y1_pt))
                }
                (None, None) => 0,
            };
            out.push(ScheduledTile {
                key: TileKey {
                    page_index: page.page_index,
                    content_hash,
                    scale_key_milli: scale_milli,
                    col,
                    row,
                    clip_y_band_px: vclip.clip_key,
                },
                request: TileRequest {
                    scale_factor: raster_scale,
                    origin_px: (origin_x, origin_y),
                    width_px,
                    height_px,
                },
                screen_x_px: page.content_x_px + x0_pt * zoom,
                screen_y_px,
                screen_width_px: (x1_pt - x0_pt) * zoom,
                screen_height_px,
            });
        }
    }
}

pub(super) fn visible_tile_axis_range(query: &AxisTileRangeQuery) -> Option<(u16, u16)> {
    let clamped_min = query.rel_min.max(0.0);
    let clamped_max = query.rel_max.min(query.content_span_px);
    if clamped_max <= clamped_min {
        return None;
    }
    let upper = query.clip_px_max.min(query.page_px_span);
    let px_start = query
        .clip_px_min
        .saturating_add(
            (clamped_min / query.zoom * query.raster_scale)
                .floor()
                .max(0.0) as u32,
        )
        .clamp(query.clip_px_min, upper);
    let px_end = query
        .clip_px_min
        .saturating_add(
            (clamped_max / query.zoom * query.raster_scale)
                .ceil()
                .max(0.0) as u32,
        )
        .clamp(query.clip_px_min, upper);
    if px_end <= px_start {
        return None;
    }
    let start_idx = u16::try_from(px_start / TILE_PX).ok()?;
    let end_idx = u16::try_from((px_end - 1) / TILE_PX).ok()?;
    Some((start_idx, end_idx))
}

/// Computes the clamped page-index window visible in the thumbnails sidebar plus `overscan`.
#[must_use]
pub fn visible_thumbnail_range(
    total_pages: usize,
    scroll_y_px: f32,
    viewport_h_px: f32,
    item_h_px: f32,
    overscan: usize,
) -> Range<usize> {
    visible_thumbnail_grid_range(
        total_pages,
        scroll_y_px,
        viewport_h_px,
        item_h_px,
        overscan,
        1,
    )
}

/// Computes a row-aligned clamped page-index window visible in a multi-column thumbnail grid plus
/// `overscan_rows`.
#[must_use]
pub fn visible_thumbnail_grid_range(
    total_pages: usize,
    scroll_y_px: f32,
    viewport_h_px: f32,
    row_stride_px: f32,
    overscan_rows: usize,
    columns: usize,
) -> Range<usize> {
    if total_pages == 0
        || !viewport_h_px.is_finite()
        || viewport_h_px <= 0.0
        || !row_stride_px.is_finite()
        || row_stride_px <= 0.0
    {
        return 0..0;
    }

    let cols = columns.max(1);
    let total_rows = total_pages.div_ceil(cols);
    let vh = f64::from(viewport_h_px);
    let rh = f64::from(row_stride_px);
    let total_h = (total_rows as f64) * rh;
    let max_sy = (total_h - vh).max(0.0);
    let sy = if scroll_y_px.is_finite() {
        f64::from(scroll_y_px).clamp(0.0, max_sy)
    } else {
        0.0
    };
    let rows_f = total_rows as f64;

    let first_visible_row = (sy / rh).floor().clamp(0.0, rows_f) as usize;
    let last_visible_row_excl = ((sy + vh) / rh).ceil().clamp(0.0, rows_f) as usize;

    let start_row = first_visible_row
        .saturating_sub(overscan_rows)
        .min(total_rows);
    let end_row = last_visible_row_excl
        .saturating_add(overscan_rows)
        .min(total_rows);

    let start_page = start_row.saturating_mul(cols).min(total_pages);
    let end_page = end_row.saturating_mul(cols).min(total_pages);
    if start_page >= end_page {
        end_page..end_page
    } else {
        start_page..end_page
    }
}
