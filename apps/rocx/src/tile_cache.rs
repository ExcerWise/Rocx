//! Bounded HiDPI `vello_cpu` page-tile raster cache with GPU `drop_image` LRU eviction.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use gpui_kit::{RenderImage, Window};
pub use rocx_app_core::tile_cache::{
    PagePaintCache, RenderOrTileError, RgbaTileCache, TileConversionError, TileKey,
    hash_paint_options, pack_visual_aids_flags,
};
#[cfg(test)]
use rocx_app_core::tile_cache::PaintCacheKey;
use rocx_fonts::FontRegistry;
use rocx_paint_ir::PageDisplayList;
use rocx_render::{FontRegistryGlyphProvider, RgbaTile, TileRequest, rasterize_page_tile};

use crate::limits::{MAX_TILE_CACHE_BYTES, MAX_TILE_EDGE_PX, OVERSCAN_TILES, TILE_PX};

/// Rectangular viewport and un-scrolled content-space page geometry used by the tile planner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlannerPageBounds {
    pub page_index: usize,
    pub width_pt: f64,
    pub height_pt: f64,
    pub content_x_px: f64,
    pub content_y_px: f64,
    pub content_width_px: f64,
    pub content_height_px: f64,
    /// Top visible vertical coordinate in page points (`0.0` when unclipped).
    pub visible_y_min_pt: f64,
    /// Bottom visible vertical coordinate in page points (`height_pt` when unclipped).
    pub visible_y_max_pt: f64,
}

/// Single tile scheduled for GPU display or background rasterization.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduledTile {
    pub key: TileKey,
    pub request: TileRequest,
    pub screen_x_px: f64,
    pub screen_y_px: f64,
    pub screen_width_px: f64,
    pub screen_height_px: f64,
}

/// Slot coordinates identifying a tile position across content revisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct TileSlotKey {
    page_index: usize,
    scale_key_milli: u32,
    col: u16,
    row: u16,
    clip_y_band_px: (u32, u32),
}

impl TileSlotKey {
    const fn from_key(key: &TileKey) -> Self {
        Self {
            page_index: key.page_index,
            scale_key_milli: key.scale_key_milli,
            col: key.col,
            row: key.row,
            clip_y_band_px: key.clip_y_band_px,
        }
    }
}

/// Bounded LRU tile cache draining evicted `RenderImage` handles via `window.drop_image(...)`.
#[derive(Debug)]
pub struct TileCache {
    max_bytes: usize,
    current_bytes: usize,
    entries: BTreeMap<TileKey, CachedTileEntry>,
    lru: VecDeque<TileKey>,
    in_flight: BTreeSet<TileKey>,
    slot_latest: BTreeMap<TileSlotKey, TileKey>,
    active_slots: BTreeMap<TileSlotKey, u64>,
    pending_gpu_drops: Vec<Arc<RenderImage>>,
}

#[derive(Debug, Clone)]
struct CachedTileEntry {
    image: Arc<RenderImage>,
    byte_size: usize,
}

impl Default for TileCache {
    fn default() -> Self {
        Self::with_budget(MAX_TILE_CACHE_BYTES)
    }
}

impl TileCache {
    /// Creates an empty tile cache bounded by `max_bytes`.
    #[must_use]
    pub fn with_budget(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            current_bytes: 0,
            entries: BTreeMap::new(),
            lru: VecDeque::new(),
            in_flight: BTreeSet::new(),
            slot_latest: BTreeMap::new(),
            active_slots: BTreeMap::new(),
            pending_gpu_drops: Vec::new(),
        }
    }

    /// Total pixel bytes currently held by cached `RenderImage` tiles.
    #[must_use]
    pub const fn current_bytes(&self) -> usize {
        self.current_bytes
    }

    /// Configured memory budget in bytes.
    #[must_use]
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    /// Number of resident tiles in cache.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no tiles are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns `true` if `key` is currently resident.
    #[must_use]
    pub fn contains(&self, key: &TileKey) -> bool {
        self.entries.contains_key(key)
    }

    /// Returns cached image without altering LRU recency (useful during read-only paint closures).
    #[must_use]
    pub fn peek(&self, key: &TileKey) -> Option<Arc<RenderImage>> {
        self.entries.get(key).map(|entry| Arc::clone(&entry.image))
    }

    /// Returns cached image and marks `key` most-recently-used.
    pub fn get_and_touch(&mut self, key: &TileKey) -> Option<Arc<RenderImage>> {
        let image = self
            .entries
            .get(key)
            .map(|entry| Arc::clone(&entry.image))?;
        self.touch_lru_key(*key);
        Some(image)
    }

    /// Returns `(Some(image), true)` on an exact `key` hit, or `(Some(stale), false)` when a
    /// previous tile for the same slot is still resident as a flicker-free double-buffer fallback.
    pub fn get_or_stale(&mut self, key: &TileKey) -> (Option<Arc<RenderImage>>, bool) {
        if let Some(exact) = self.get_and_touch(key) {
            return (Some(exact), true);
        }
        let slot = TileSlotKey::from_key(key);
        let Some(stale_key) = self.slot_latest.get(&slot).copied() else {
            return (None, false);
        };
        let Some(stale_img) = self.get_and_touch(&stale_key) else {
            return (None, false);
        };
        (Some(stale_img), false)
    }

    /// Records the currently expected per-slot content hashes from a tile plan so asynchronous
    /// rasterizations can validate freshness without eager stale-tile eviction.
    pub fn record_expected_slots(&mut self, scheduled: &[ScheduledTile]) {
        for tile in scheduled {
            self.active_slots
                .insert(TileSlotKey::from_key(&tile.key), tile.key.content_hash);
        }
    }

    /// Accepts a background-rasterized tile when its `(slot, content_hash, scale)` matches the
    /// latest recorded tile plan; returns `true` when inserted.
    pub fn accept_rasterized_tile_for_slot(
        &mut self,
        key: TileKey,
        byte_size: usize,
        image: Arc<RenderImage>,
        expected_scale_milli: u32,
    ) -> bool {
        self.in_flight.remove(&key);
        let slot = TileSlotKey::from_key(&key);
        if self.active_slots.get(&slot) != Some(&key.content_hash)
            || key.scale_key_milli != expected_scale_milli
        {
            return false;
        }
        self.insert_image(key, byte_size, image);
        true
    }

    /// Accepts and caches a background-rasterized tile only when its page `content_hash` and
    /// `scale_key_milli` still match the active painted state; returns `true` when inserted.
    pub fn accept_rasterized_tile(
        &mut self,
        key: TileKey,
        byte_size: usize,
        image: Arc<RenderImage>,
        expected_page_hashes: &[u64],
        expected_scale_milli: u32,
    ) -> bool {
        self.in_flight.remove(&key);
        let revision_matches = expected_page_hashes.get(key.page_index) == Some(&key.content_hash);
        if !revision_matches || key.scale_key_milli != expected_scale_milli {
            return false;
        }
        self.insert_image(key, byte_size, image);
        true
    }

    /// Inserts a rasterized tile image and evicts superseded slot tiles / LRU entries until within `max_bytes`.
    pub fn insert_image(&mut self, key: TileKey, byte_size: usize, image: Arc<RenderImage>) {
        self.in_flight.remove(&key);
        let slot = TileSlotKey::from_key(&key);
        if let Some(prev_slot_key) = self.slot_latest.get(&slot).copied()
            && prev_slot_key != key
            && let Some(prev_slot_entry) = self.entries.remove(&prev_slot_key)
        {
            self.current_bytes = self.current_bytes.saturating_sub(prev_slot_entry.byte_size);
            self.lru.retain(|k| k != &prev_slot_key);
            self.pending_gpu_drops.push(prev_slot_entry.image);
        }
        if let Some(prev) = self.entries.remove(&key) {
            self.current_bytes = self.current_bytes.saturating_sub(prev.byte_size);
            self.lru.retain(|k| k != &key);
            self.pending_gpu_drops.push(prev.image);
        }

        if byte_size > self.max_bytes {
            self.pending_gpu_drops.push(image);
            return;
        }

        while self.current_bytes.saturating_add(byte_size) > self.max_bytes {
            let Some(oldest_key) = self.lru.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest_key) {
                self.current_bytes = self.current_bytes.saturating_sub(evicted.byte_size);
                self.pending_gpu_drops.push(evicted.image);
                let old_slot = TileSlotKey::from_key(&oldest_key);
                if self.slot_latest.get(&old_slot) == Some(&oldest_key) {
                    self.slot_latest.remove(&old_slot);
                }
            }
        }

        self.current_bytes = self.current_bytes.saturating_add(byte_size);
        self.entries
            .insert(key, CachedTileEntry { image, byte_size });
        self.slot_latest.insert(slot, key);
        self.lru.push_back(key);
    }

    /// Marks `key` as actively rasterizing on a background task; returns `false` if already in-flight.
    pub fn mark_in_flight(&mut self, key: TileKey) -> bool {
        self.in_flight.insert(key)
    }

    /// Clears `key` from the in-flight set.
    pub fn clear_in_flight(&mut self, key: &TileKey) {
        self.in_flight.remove(key);
    }

    /// Returns `true` when `key` is currently rasterizing in the background.
    #[must_use]
    pub fn is_in_flight(&self, key: &TileKey) -> bool {
        self.in_flight.contains(key)
    }

    /// Removes and returns queued evicted `RenderImage` handles for GPU release.
    #[must_use]
    pub fn take_pending_gpu_drops(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.pending_gpu_drops)
    }

    /// Drops all queued evicted/stale tile textures through `window.drop_image(...)`.
    pub fn drain_gpu_drops(&mut self, window: &mut Window) {
        for img in self.take_pending_gpu_drops() {
            let _ = window.drop_image(img);
        }
    }

    /// Drops cached entries matching `page_index` whose `content_hash` no longer matches `keep_hash`.
    pub fn invalidate_stale_page_tiles(&mut self, page_index: usize, keep_hash: u64) {
        let stale: Vec<TileKey> = self
            .entries
            .keys()
            .copied()
            .filter(|k| k.page_index == page_index && k.content_hash != keep_hash)
            .collect();
        if stale.is_empty() {
            return;
        }
        let stale_set: BTreeSet<TileKey> = stale.into_iter().collect();
        self.lru.retain(|k| !stale_set.contains(k));
        for key in stale_set {
            self.in_flight.remove(&key);
            if let Some(removed) = self.entries.remove(&key) {
                self.current_bytes = self.current_bytes.saturating_sub(removed.byte_size);
                self.pending_gpu_drops.push(removed.image);
                let slot = TileSlotKey::from_key(&key);
                if self.slot_latest.get(&slot) == Some(&key) {
                    self.slot_latest.remove(&slot);
                }
            }
        }
    }

    /// Drops cached tiles belonging to deleted pages (`page_index >= page_count`), leaving
    /// existing pages' stale tiles intact as double-buffer fallbacks until replaced.
    pub fn prune_deleted_pages(&mut self, page_count: usize) {
        self.active_slots
            .retain(|slot, _| slot.page_index < page_count);
        let deleted: Vec<TileKey> = self
            .entries
            .keys()
            .copied()
            .filter(|k| k.page_index >= page_count)
            .collect();
        if deleted.is_empty() {
            return;
        }
        let deleted_set: BTreeSet<TileKey> = deleted.into_iter().collect();
        self.lru.retain(|k| !deleted_set.contains(k));
        for key in deleted_set {
            self.in_flight.remove(&key);
            if let Some(removed) = self.entries.remove(&key) {
                self.current_bytes = self.current_bytes.saturating_sub(removed.byte_size);
                self.pending_gpu_drops.push(removed.image);
            }
            let slot = TileSlotKey::from_key(&key);
            if self.slot_latest.get(&slot) == Some(&key) {
                self.slot_latest.remove(&slot);
            }
        }
    }

    /// Drops all cached tiles whose `(page_index, content_hash)` does not match `page_hashes`.
    ///
    /// Lazily unpainted pages carry sentinel hash `0` and are retained until painted.
    pub fn prune_stale_pages(&mut self, page_hashes: &[u64]) {
        let stale: Vec<TileKey> = self
            .entries
            .keys()
            .copied()
            .filter(|k| {
                page_hashes
                    .get(k.page_index)
                    .copied()
                    .is_none_or(|h| h != 0 && h != k.content_hash)
            })
            .collect();
        if stale.is_empty() {
            return;
        }
        let stale_set: BTreeSet<TileKey> = stale.into_iter().collect();
        self.lru.retain(|k| !stale_set.contains(k));
        for key in stale_set {
            self.in_flight.remove(&key);
            if let Some(removed) = self.entries.remove(&key) {
                self.current_bytes = self.current_bytes.saturating_sub(removed.byte_size);
                self.pending_gpu_drops.push(removed.image);
                let slot = TileSlotKey::from_key(&key);
                if self.slot_latest.get(&slot) == Some(&key) {
                    self.slot_latest.remove(&slot);
                }
            }
        }
    }

    /// Clears all resident tiles and queues their `RenderImage` handles for GPU release.
    pub fn clear(&mut self) {
        self.in_flight.clear();
        self.lru.clear();
        self.slot_latest.clear();
        self.active_slots.clear();
        self.current_bytes = 0;
        let entries = std::mem::take(&mut self.entries);
        for (_, entry) in entries {
            self.pending_gpu_drops.push(entry.image);
        }
    }

    /// Rasterizes and inserts one tile synchronously (headless / smoke test fallback).
    pub fn rasterize_sync_if_missing(
        &mut self,
        page: &PageDisplayList,
        scheduled: &ScheduledTile,
        fonts: &FontRegistry,
    ) -> Result<Arc<RenderImage>, RenderOrTileError> {
        if let Some(existing) = self.get_and_touch(&scheduled.key) {
            return Ok(existing);
        }
        let tile =
            rasterize_page_tile(page, &scheduled.request, &FontRegistryGlyphProvider(fonts))?;
        let byte_size = tile.pixels.len();
        let image = rgba_tile_into_render_image(tile)?;
        self.insert_image(scheduled.key, byte_size, Arc::clone(&image));
        Ok(image)
    }

    fn touch_lru_key(&mut self, key: TileKey) {
        if self.lru.back() == Some(&key) {
            return;
        }
        self.lru.retain(|k| k != &key);
        self.lru.push_back(key);
    }
}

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

fn validate_pixel_buffer_len(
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

fn build_render_image_from_bgra(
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

struct ResolvedVerticalClip {
    vis_min_pt: f64,
    clip_px_y0: u32,
    clip_px_y1: u32,
    clip_key: (u32, u32),
}

struct AxisTileRangeQuery {
    rel_min: f64,
    rel_max: f64,
    content_span_px: f64,
    zoom: f64,
    raster_scale: f64,
    page_px_span: u32,
    clip_px_min: u32,
    clip_px_max: u32,
}

fn resolve_vertical_clip_px(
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

struct AppendPageTilesSpec<'a> {
    page: &'a PlannerPageBounds,
    fixed_hash: Option<u64>,
    page_list: Option<&'a PageDisplayList>,
    expanded_rect: (f64, f64, f64, f64),
    zoom: f64,
    raster_scale: f64,
    scale_milli: u32,
}

fn append_page_tiles_hashed(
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

fn append_page_tiles(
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

fn append_page_tiles_inner(spec: &AppendPageTilesSpec<'_>, out: &mut Vec<ScheduledTile>) {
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

fn visible_tile_axis_range(query: &AxisTileRangeQuery) -> Option<(u16, u16)> {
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

/// Maximum number of rasterized sidebar page thumbnails kept resident in [`ThumbnailCache`].
pub const MAX_CACHED_THUMBNAILS: usize = 64;

/// Deterministic cache key for a sidebar page thumbnail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThumbnailKey {
    /// Zero-based page index in the laid-out document.
    pub page_index: usize,
    /// Per-page `PageDisplayList::content_hash()`.
    pub display_list_hash: u64,
    /// Whether formatting marks (`¶`) were enabled when rasterized.
    pub show_formatting_marks: bool,
}

impl ThumbnailKey {
    /// Constructs a thumbnail cache key from page index, display-list hash, and formatting-marks state.
    #[must_use]
    pub const fn new(
        page_index: usize,
        display_list_hash: u64,
        show_formatting_marks: bool,
    ) -> Self {
        Self {
            page_index,
            display_list_hash,
            show_formatting_marks,
        }
    }
}

/// Bounded LRU cache of sidebar page thumbnails (`<= MAX_CACHED_THUMBNAILS`) with GPU drop tracking.
#[derive(Debug)]
pub struct ThumbnailCache {
    max_entries: usize,
    entries: BTreeMap<ThumbnailKey, Arc<RenderImage>>,
    lru: VecDeque<ThumbnailKey>,
    page_latest: BTreeMap<usize, ThumbnailKey>,
    in_flight: BTreeSet<ThumbnailKey>,
    pending_gpu_drops: Vec<Arc<RenderImage>>,
}

impl Default for ThumbnailCache {
    fn default() -> Self {
        Self::with_capacity(MAX_CACHED_THUMBNAILS)
    }
}

impl ThumbnailCache {
    /// Creates an empty thumbnail cache retaining at most `max_entries` resident images.
    #[must_use]
    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            max_entries,
            entries: BTreeMap::new(),
            lru: VecDeque::new(),
            page_latest: BTreeMap::new(),
            in_flight: BTreeSet::new(),
            pending_gpu_drops: Vec::new(),
        }
    }

    /// Number of currently cached thumbnail images.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no thumbnails are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Maximum resident thumbnail count before LRU eviction.
    #[must_use]
    pub const fn max_entries(&self) -> usize {
        self.max_entries
    }

    /// Returns `true` when `key` is resident in the cache.
    #[must_use]
    pub fn contains(&self, key: &ThumbnailKey) -> bool {
        self.entries.contains_key(key)
    }

    /// Returns cached thumbnail image without mutating LRU recency.
    #[must_use]
    pub fn peek(&self, key: &ThumbnailKey) -> Option<Arc<RenderImage>> {
        self.entries.get(key).map(Arc::clone)
    }

    /// Returns an exact cached thumbnail or falls back to the most recent bitmap for that page.
    #[must_use]
    pub fn peek_or_stale(&self, key: &ThumbnailKey) -> Option<Arc<RenderImage>> {
        self.entries
            .get(key)
            .or_else(|| {
                self.page_latest
                    .get(&key.page_index)
                    .and_then(|latest| self.entries.get(latest))
            })
            .map(Arc::clone)
    }

    /// Returns the most recently cached thumbnail bitmap for `page_index`, if any.
    #[must_use]
    pub fn peek_latest_for_page(&self, page_index: usize) -> Option<Arc<RenderImage>> {
        self.page_latest
            .get(&page_index)
            .and_then(|latest| self.entries.get(latest))
            .map(Arc::clone)
    }

    /// Returns `true` when any bitmap (current or stale) is currently resident for `page_index`.
    #[must_use]
    pub fn has_cached_page(&self, page_index: usize) -> bool {
        self.page_latest
            .get(&page_index)
            .is_some_and(|latest| self.entries.contains_key(latest))
    }

    /// Returns cached thumbnail image and promotes `key` to most-recently-used.
    pub fn get_and_touch(&mut self, key: &ThumbnailKey) -> Option<Arc<RenderImage>> {
        let img = self.entries.get(key).map(Arc::clone)?;
        self.touch_lru_key(*key);
        Some(img)
    }

    /// Marks `key` as actively rasterizing; returns `false` if already in-flight.
    pub fn mark_in_flight(&mut self, key: ThumbnailKey) -> bool {
        self.in_flight.insert(key)
    }

    /// Returns `true` if `key` is currently rasterizing in the background.
    #[must_use]
    pub fn is_in_flight(&self, key: &ThumbnailKey) -> bool {
        self.in_flight.contains(key)
    }

    /// Clears `key` from the in-flight set.
    pub fn clear_in_flight(&mut self, key: &ThumbnailKey) {
        self.in_flight.remove(key);
    }

    /// Inserts `image` under `key`, evicting least-recently-used entries beyond `max_entries`.
    pub fn insert(&mut self, key: ThumbnailKey, image: Arc<RenderImage>) {
        self.in_flight.remove(&key);
        if let Some(prev) = self.entries.remove(&key) {
            self.lru.retain(|k| k != &key);
            self.pending_gpu_drops.push(prev);
        }
        if let Some(&prev_latest) = self.page_latest.get(&key.page_index)
            && prev_latest != key
            && prev_latest.display_list_hash != key.display_list_hash
            && let Some(prev_img) = self.entries.remove(&prev_latest)
        {
            self.lru.retain(|k| k != &prev_latest);
            self.pending_gpu_drops.push(prev_img);
        }
        if self.max_entries == 0 {
            self.pending_gpu_drops.push(image);
            return;
        }
        while self.entries.len() >= self.max_entries {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if self.page_latest.get(&oldest.page_index) == Some(&oldest) {
                self.page_latest.remove(&oldest.page_index);
            }
            if let Some(evicted) = self.entries.remove(&oldest) {
                self.pending_gpu_drops.push(evicted);
            }
        }
        self.entries.insert(key, image);
        self.lru.push_back(key);
        self.page_latest.insert(key.page_index, key);
    }

    /// Accepts a background-rasterized thumbnail only if its hash and formatting-marks flag match active state.
    pub fn accept_rasterized(
        &mut self,
        key: ThumbnailKey,
        image: Option<Arc<RenderImage>>,
        expected_page_hashes: &[u64],
        expected_show_formatting_marks: bool,
    ) -> bool {
        self.in_flight.remove(&key);
        let Some(img) = image else {
            return false;
        };
        if key.show_formatting_marks != expected_show_formatting_marks
            || expected_page_hashes.get(key.page_index) != Some(&key.display_list_hash)
        {
            return false;
        }
        self.insert(key, img);
        true
    }

    /// Drops resident thumbnails whose hash or formatting-marks flag no longer matches active state.
    pub fn prune_stale(&mut self, page_hashes: &[u64], show_formatting_marks: bool) {
        let stale: Vec<ThumbnailKey> = self
            .entries
            .keys()
            .copied()
            .filter(|k| {
                k.show_formatting_marks != show_formatting_marks
                    || page_hashes
                        .get(k.page_index)
                        .copied()
                        .is_none_or(|h| h != 0 && h != k.display_list_hash)
            })
            .collect();
        if stale.is_empty() {
            return;
        }
        let stale_set: BTreeSet<ThumbnailKey> = stale.into_iter().collect();
        self.lru.retain(|k| !stale_set.contains(k));
        for key in stale_set {
            self.in_flight.remove(&key);
            if self.page_latest.get(&key.page_index) == Some(&key) {
                self.page_latest.remove(&key.page_index);
            }
            if let Some(old) = self.entries.remove(&key) {
                self.pending_gpu_drops.push(old);
            }
        }
    }

    /// Drops resident and in-flight thumbnails only for pages removed (`page_index >= page_count`),
    /// leaving prior bitmaps for existing pages visible until replacements finish rasterizing.
    pub fn prune_deleted_pages(&mut self, page_count: usize) {
        self.in_flight.retain(|k| k.page_index < page_count);
        self.page_latest
            .retain(|&page_idx, _| page_idx < page_count);
        let removed: Vec<ThumbnailKey> = self
            .entries
            .keys()
            .copied()
            .filter(|k| k.page_index >= page_count)
            .collect();
        if removed.is_empty() {
            return;
        }
        let removed_set: BTreeSet<ThumbnailKey> = removed.into_iter().collect();
        self.lru.retain(|k| !removed_set.contains(k));
        for key in removed_set {
            if let Some(old) = self.entries.remove(&key) {
                self.pending_gpu_drops.push(old);
            }
        }
    }

    /// Clears all cached thumbnails and queues their GPU images for release.
    pub fn clear(&mut self) {
        self.in_flight.clear();
        self.lru.clear();
        self.page_latest.clear();
        let entries = std::mem::take(&mut self.entries);
        for (_, img) in entries {
            self.pending_gpu_drops.push(img);
        }
    }

    /// Removes and returns queued evicted/stale `RenderImage` handles for GPU release.
    #[must_use]
    pub fn take_pending_gpu_drops(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.pending_gpu_drops)
    }

    /// Drops all queued evicted/stale thumbnail textures through `window.drop_image(...)`.
    pub fn drain_gpu_drops(&mut self, window: &mut Window) {
        for img in self.take_pending_gpu_drops() {
            let _ = window.drop_image(img);
        }
    }

    fn touch_lru_key(&mut self, key: ThumbnailKey) {
        if self.lru.back() == Some(&key) {
            return;
        }
        self.lru.retain(|k| k != &key);
        self.lru.push_back(key);
    }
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

#[cfg(test)]
mod tests;
