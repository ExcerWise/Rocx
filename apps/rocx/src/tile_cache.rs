//! Bounded HiDPI `vello_cpu` page-tile raster cache with GPU `drop_image` LRU eviction.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use gpui_kit::{RenderImage, Window};
#[cfg(test)]
use rocx_app_core::tile_cache::PaintCacheKey;
pub use rocx_app_core::tile_cache::{
    PagePaintCache, RenderOrTileError, RgbaTileCache, TileConversionError, TileKey,
    hash_paint_options, pack_visual_aids_flags,
};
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

mod append_page_tiles;
#[cfg(test)]
use self::append_page_tiles::resolve_vertical_clip_px;
pub use self::append_page_tiles::{
    effective_raster_scale, plan_visible_tiles, plan_visible_tiles_with_paint_cache,
    rgba_tile_into_render_image, rgba_tile_to_render_image, rgba_to_bgra, rgba_to_bgra_in_place,
    scale_key_milli, visible_page_indices_for_viewport, visible_thumbnail_grid_range,
    visible_thumbnail_range,
};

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

struct AppendPageTilesSpec<'a> {
    page: &'a PlannerPageBounds,
    fixed_hash: Option<u64>,
    page_list: Option<&'a PageDisplayList>,
    expanded_rect: (f64, f64, f64, f64),
    zoom: f64,
    raster_scale: f64,
    scale_milli: u32,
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

#[cfg(test)]
mod tests;
