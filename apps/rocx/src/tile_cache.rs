//! Bounded HiDPI `vello_cpu` page-tile raster cache with GPU `drop_image` LRU eviction.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use gpui_kit::{RenderImage, Window};
use rocx_contracts::{DocumentViewMode, MarkupViewMode, RevisionId};
use rocx_fonts::FontRegistry;
use rocx_layout::DocumentLayout;
use rocx_paint_ir::painter::PaintOptions;
use rocx_paint_ir::{PageDisplayList, PaintError, paint_document_layout, paint_single_page_layout};
use rocx_render::{
    FontRegistryGlyphProvider, RenderError, RgbaTile, TileRequest, rasterize_page_tile,
};
use rocx_store::OoxmlPackage;
use thiserror::Error;

use crate::limits::{MAX_TILE_CACHE_BYTES, MAX_TILE_EDGE_PX, OVERSCAN_TILES, TILE_PX};

/// Compact deterministic tile cache key (`<= 48` bytes on 64-bit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TileKey {
    /// Zero-based page index in the laid-out document.
    pub page_index: usize,
    /// Per-page `PageDisplayList::content_hash()` combined with selection/proofing state.
    pub content_hash: u64,
    /// Quantized raster scale (`round(scale * 1000)` in milli-units).
    pub scale_key_milli: u32,
    /// Tile column index inside the page raster grid.
    pub col: u16,
    /// Tile row index inside the page raster grid.
    pub row: u16,
    /// Quantized vertical clip band `(y_min_px, y_max_px)` when clipped, or `(0, 0)` for full page.
    pub clip_y_band_px: (u32, u32),
}

/// Tile conversion errors between `rocx_render::RgbaTile` and GPUI `RenderImage`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TileConversionError {
    /// Zero or oversized tile dimensions outside `(1..=MAX_TILE_EDGE_PX)`.
    #[error("invalid tile dimensions {width_px}x{height_px}")]
    InvalidDimensions { width_px: u32, height_px: u32 },
    /// Pixel byte buffer length did not match `width_px * height_px * 4`.
    #[error("pixel buffer length {actual} does not match expected {expected}")]
    LengthMismatch { expected: usize, actual: usize },
}

/// Combined rasterization and pixel-conversion error for tile cache operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RenderOrTileError {
    /// Failure returned by `rocx_render::rasterize_page_tile`.
    #[error(transparent)]
    Render(#[from] RenderError),
    /// Failure converting `RgbaTile` pixels into GPUI BGRA8 `RenderImage`.
    #[error(transparent)]
    Conversion(#[from] TileConversionError),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PaintCacheKey {
    revision: RevisionId,
    layout_ptr: usize,
    pages_ptr: usize,
    page_count: usize,
    style_cache_token: [u8; 32],
    markup_mode: MarkupViewMode,
    markup_filter_hash: u64,
    view_mode: DocumentViewMode,
    viewport_width_pt: Option<u32>,
    proofing_enabled: bool,
    show_formatting_marks: bool,
    dark_canvas: bool,
    visual_aids_flags: u8,
    grid_spacing_bits: u32,
    baseline_step_bits: u32,
    options_hash: u64,
}

impl PaintCacheKey {
    fn from_inputs(revision: RevisionId, layout: &DocumentLayout, options: &PaintOptions) -> Self {
        Self {
            revision,
            layout_ptr: std::ptr::from_ref(layout) as usize,
            pages_ptr: layout.pages.as_ptr() as usize,
            page_count: layout.pages.len(),
            style_cache_token: layout.style_cache_token,
            markup_mode: layout.markup_mode,
            markup_filter_hash: layout.markup_filter.fingerprint(),
            view_mode: layout.view_mode,
            viewport_width_pt: layout.viewport_width_pt,
            proofing_enabled: options.include_proofing_squiggles,
            show_formatting_marks: options.show_formatting_marks,
            dark_canvas: options.dark_canvas,
            visual_aids_flags: pack_visual_aids_flags(&options.visual_aids),
            grid_spacing_bits: options.visual_aids.grid_spacing_pt.to_bits(),
            baseline_step_bits: options.visual_aids.baseline_step_pt.to_bits(),
            options_hash: hash_paint_options(options),
        }
    }
}

/// Page-level display-list cache tracking per-page `content_hash` across revisions and markup views.
#[derive(Debug, Default)]
pub struct PagePaintCache {
    last_key: Option<PaintCacheKey>,
    last_ctx: Option<PaintCacheContext>,
    layout_keepalive: Option<Arc<DocumentLayout>>,
    page_ptrs: Vec<usize>,
    pages: Vec<Option<Arc<PageDisplayList>>>,
    hashes: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PaintCacheContext {
    style_cache_token: [u8; 32],
    markup_mode: MarkupViewMode,
    markup_filter_hash: u64,
    view_mode: DocumentViewMode,
    viewport_width_pt: Option<u32>,
    proofing_enabled: bool,
    show_formatting_marks: bool,
    dark_canvas: bool,
    visual_aids_flags: u8,
    grid_spacing_bits: u32,
    baseline_step_bits: u32,
    options_hash: u64,
}

impl PaintCacheContext {
    fn from_key(key: PaintCacheKey) -> Self {
        Self {
            style_cache_token: key.style_cache_token,
            markup_mode: key.markup_mode,
            markup_filter_hash: key.markup_filter_hash,
            view_mode: key.view_mode,
            viewport_width_pt: key.viewport_width_pt,
            proofing_enabled: key.proofing_enabled,
            show_formatting_marks: key.show_formatting_marks,
            dark_canvas: key.dark_canvas,
            visual_aids_flags: key.visual_aids_flags,
            grid_spacing_bits: key.grid_spacing_bits,
            baseline_step_bits: key.baseline_step_bits,
            options_hash: key.options_hash,
        }
    }
}

impl PagePaintCache {
    /// Synchronizes cache slots for `(revision, layout, options)` without eagerly painting pages.
    ///
    /// Returns `true` when the active paint key changed and cached per-page display lists were updated.
    pub fn sync_revision(
        &mut self,
        revision: RevisionId,
        layout: &DocumentLayout,
        options: &PaintOptions,
    ) -> bool {
        let key = PaintCacheKey::from_inputs(revision, layout, options);
        if self.last_key == Some(key) && self.pages.len() == layout.pages.len() {
            return false;
        }
        let ctx = PaintCacheContext::from_key(key);
        let reuse_unchanged = self.last_ctx == Some(ctx);
        let mut next_ptrs = Vec::with_capacity(layout.pages.len());
        let mut next_pages = Vec::with_capacity(layout.pages.len());
        let mut next_hashes = Vec::with_capacity(layout.pages.len());

        for (i, page) in layout.pages.iter().enumerate() {
            let ptr = Arc::as_ptr(page) as usize;
            next_ptrs.push(ptr);
            if reuse_unchanged
                && self.page_ptrs.get(i) == Some(&ptr)
                && let Some(Some(existing)) = self.pages.get(i)
                && let Some(&existing_hash) = self.hashes.get(i)
            {
                next_pages.push(Some(Arc::clone(existing)));
                next_hashes.push(existing_hash);
            } else {
                next_pages.push(None);
                next_hashes.push(0);
            }
        }

        self.last_key = Some(key);
        self.last_ctx = Some(ctx);
        self.page_ptrs = next_ptrs;
        self.pages = next_pages;
        self.hashes = next_hashes;
        true
    }

    /// Synchronizes cache slots while keeping `layout` alive across frames so `Arc<PageLayout>`
    /// pointer identity cannot be reused by allocator recycling.
    pub fn sync_revision_arc(
        &mut self,
        revision: RevisionId,
        layout: &Arc<DocumentLayout>,
        options: &PaintOptions,
    ) -> bool {
        let changed = self.sync_revision(revision, layout, options);
        self.layout_keepalive = Some(Arc::clone(layout));
        changed
    }

    /// Marks the active key dirty on an edit while retaining unchanged `PageLayout` entries for
    /// incremental reuse in [`Self::sync_revision_arc`].
    pub fn invalidate_for_edit(&mut self) {
        self.last_key = None;
    }

    /// Lazily paints only the requested `page_indices` that are not yet cached for the current key.
    pub fn ensure_pages_painted(
        &mut self,
        page_indices: &[usize],
        layout: &DocumentLayout,
        pkg: &OoxmlPackage,
        fonts: &FontRegistry,
        options: &PaintOptions,
    ) -> Result<(), PaintError> {
        for &idx in page_indices {
            if idx < layout.pages.len() && self.pages.get(idx).is_some_and(Option::is_none) {
                let list = paint_single_page_layout(layout, idx, pkg, fonts, options)?;
                self.hashes[idx] = list.content_hash();
                self.pages[idx] = Some(Arc::new(list));
            }
        }
        Ok(())
    }

    /// Ensures cached `PageDisplayList` snapshots match `revision`, layout markup state, and `options`.
    pub fn ensure_painted(
        &mut self,
        revision: RevisionId,
        layout: &DocumentLayout,
        pkg: &OoxmlPackage,
        fonts: &FontRegistry,
        options: &PaintOptions,
    ) -> Result<(), PaintError> {
        let key = PaintCacheKey::from_inputs(revision, layout, options);
        if self.last_key == Some(key)
            && self.pages.len() == layout.pages.len()
            && self.pages.iter().all(Option::is_some)
        {
            return Ok(());
        }

        let lists = paint_document_layout(layout, pkg, fonts, options)?;
        let mut next_ptrs = Vec::with_capacity(lists.len());
        let mut next_pages = Vec::with_capacity(lists.len());
        let mut next_hashes = Vec::with_capacity(lists.len());
        for (i, list) in lists.into_iter().enumerate() {
            let ptr = layout.pages.get(i).map_or(0, |p| Arc::as_ptr(p) as usize);
            next_ptrs.push(ptr);
            next_hashes.push(list.content_hash());
            next_pages.push(Some(Arc::new(list)));
        }

        self.last_key = Some(key);
        self.last_ctx = Some(PaintCacheContext::from_key(key));
        self.page_ptrs = next_ptrs;
        self.pages = next_pages;
        self.hashes = next_hashes;
        Ok(())
    }

    /// Returns cached display list and content hash for `page_index`.
    #[must_use]
    pub fn page(&self, page_index: usize) -> Option<(Arc<PageDisplayList>, u64)> {
        let list = self.pages.get(page_index)?.as_ref()?.clone();
        let hash = *self.hashes.get(page_index)?;
        Some((list, hash))
    }

    /// Returns slice of per-page content hashes aligned with `DocumentLayout::pages`.
    #[must_use]
    pub fn page_hashes(&self) -> &[u64] {
        &self.hashes
    }

    /// Number of currently cached painted pages.
    #[must_use]
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Clears cached painted display lists (forcing repaint on next render).
    pub fn clear(&mut self) {
        self.last_key = None;
        self.last_ctx = None;
        self.layout_keepalive = None;
        self.page_ptrs.clear();
        self.pages.clear();
        self.hashes.clear();
    }
}

fn hash_paint_options(options: &PaintOptions) -> u64 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    let mut h = FNV_OFFSET;
    let mut mix = |bytes: &[u8]| {
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(FNV_PRIME);
        }
    };
    mix(&[
        u8::from(options.include_proofing_squiggles),
        u8::from(options.show_formatting_marks),
        u8::from(options.dark_canvas),
        pack_visual_aids_flags(&options.visual_aids),
        u8::from(options.show_form_chrome),
        u8::from(options.form_design_mode),
    ]);
    match options.focused_sdt_id {
        Some(id) => {
            mix(&[1]);
            mix(&id.0.to_le_bytes());
        }
        None => mix(&[0]),
    }
    mix(&options.visual_aids.grid_spacing_pt.to_bits().to_le_bytes());
    mix(&options.visual_aids.baseline_step_pt.to_bits().to_le_bytes());
    mix(&[
        options.paper_color.r,
        options.paper_color.g,
        options.paper_color.b,
        options.paper_color.a,
    ]);
    mix(&[
        options.markup_mode as u8,
        u8::from(options.show_comment_highlights),
    ]);
    match &options.active_comment_id {
        Some(id) => {
            mix(&[1]);
            mix(&(id.len() as u64).to_le_bytes());
            mix(id.as_bytes());
        }
        None => mix(&[0]),
    }
    mix(&(options.include_selection_highlights.len() as u64).to_le_bytes());
    for sel in &options.include_selection_highlights {
        mix(&(sel.page_index as u64).to_le_bytes());
        mix(&sel.rect.x0.to_bits().to_le_bytes());
        mix(&sel.rect.y0.to_bits().to_le_bytes());
        mix(&sel.rect.x1.to_bits().to_le_bytes());
        mix(&sel.rect.y1.to_bits().to_le_bytes());
    }
    mix(&[u8::from(options.redaction_preview_mode)]);
    mix(&(options.redaction_rects.len() as u64).to_le_bytes());
    for (page_idx, rect, style) in &options.redaction_rects {
        mix(&(*page_idx as u64).to_le_bytes());
        mix(&rect.x0.to_bits().to_le_bytes());
        mix(&rect.y0.to_bits().to_le_bytes());
        mix(&rect.x1.to_bits().to_le_bytes());
        mix(&rect.y1.to_bits().to_le_bytes());
        mix(&[*style as u8]);
    }
    h
}

const fn pack_visual_aids_flags(aids: &rocx_paint_ir::VisualAidPaintConfig) -> u8 {
    (aids.show_gridlines as u8)
        | ((aids.show_baseline_grid as u8) << 1)
        | ((aids.show_text_boundaries as u8) << 2)
        | ((aids.show_table_boundaries as u8) << 3)
        | ((aids.show_break_labels as u8) << 4)
        | ((aids.show_style_spotlight as u8) << 5)
}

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
mod tests {
    use std::sync::Arc;

    use gpui_kit::RenderImage;
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_paint_ir::Rgba8;
    use rocx_paint_ir::painter::PaintOptions;
    use serde_json::json;

    use super::{
        PagePaintCache, PlannerPageBounds, TileCache, TileConversionError, TileKey,
        plan_visible_tiles, rgba_to_bgra, rgba_to_bgra_in_place,
    };

    fn make_synthetic_render_image(width: u32, height: u32, fill: u8) -> (Arc<RenderImage>, usize) {
        let len = (width as usize) * (height as usize) * 4;
        let bytes = vec![fill; len];
        let buffer = image::RgbaImage::from_raw(width, height, bytes).expect("valid raw buffer");
        let frame = image::Frame::new(buffer);
        (Arc::new(RenderImage::new(vec![frame])), len)
    }

    #[test]
    fn tile_plan_covers_visible_pages_and_one_overscan_ring_bounded_by_viewport() {
        let zoom = 1.0;
        let os_scale = 2.0_f32;
        let page_w = 612.0;
        let page_h = 792.0;
        let gap = 16.0;
        let mut pages = Vec::with_capacity(100);
        let mut hashes = Vec::with_capacity(100);
        for i in 0..100 {
            let y = 16.0 + (i as f64) * (page_h + gap);
            pages.push(PlannerPageBounds {
                page_index: i,
                width_pt: page_w,
                height_pt: page_h,
                content_x_px: 144.0,
                content_y_px: y,
                content_width_px: page_w * zoom,
                content_height_px: page_h * zoom,
                visible_y_min_pt: 0.0,
                visible_y_max_pt: page_h,
            });
            hashes.push(1000 + i as u64);
        }

        // Scroll around page 25 in a 100-page document (`page 25` starts at 16 + 25*808 = 20216).
        let viewport = (0.0, 20_200.0, 900.0, 820.0);
        let plan = plan_visible_tiles(&pages, &hashes, viewport, zoom, os_scale);

        assert!(!plan.is_empty(), "visible viewport must schedule tiles");
        assert!(
            plan.iter().all(|t| (24..=26).contains(&t.key.page_index)),
            "offscreen pages far from page 25 must never be rasterized"
        );
        assert!(
            plan.len() <= 36,
            "tile count must stay bounded to visible + 1 overscan ring, got {}",
            plan.len()
        );
        // Overscan ring of 1 tile below viewport top/bottom includes row 0 of page 26 when within 1 tile.
        assert!(
            plan.iter()
                .any(|t| t.key.page_index == 26 && t.key.row == 0),
            "1-tile overscan ring should preload row 0 of page 26 just below viewport"
        );
        assert!(
            !plan
                .iter()
                .any(|t| t.key.page_index == 0 || t.key.page_index == 99),
            "pages 0 and 99 must not be planned"
        );
    }

    #[test]
    fn rgba_to_bgra_swaps_red_and_blue_preserves_alpha_and_rejects_bad_len() {
        let src = [10_u8, 20, 30, 255, 1, 2, 3, 128];
        let bgra = rgba_to_bgra(&src, 2, 1).expect("matching 2x1 RGBA buffer succeeds");
        assert_eq!(bgra, [30_u8, 20, 10, 255, 3, 2, 1, 128]);

        assert_eq!(
            rgba_to_bgra(&[1, 2, 3], 1, 1),
            Err(TileConversionError::LengthMismatch {
                expected: 4,
                actual: 3
            })
        );
        assert_eq!(
            rgba_to_bgra(&src, 1, 1),
            Err(TileConversionError::LengthMismatch {
                expected: 4,
                actual: 8
            })
        );

        let mut in_place = src;
        rgba_to_bgra_in_place(&mut in_place, 2, 1).expect("in-place conversion succeeds");
        assert_eq!(in_place.as_slice(), bgra.as_slice());

        let tile = rocx_render::RgbaTile {
            width_px: 2,
            height_px: 1,
            pixels: src.to_vec(),
        };
        let owned_img =
            super::rgba_tile_into_render_image(tile).expect("owned in-place tile conversion");
        assert_eq!(owned_img.size(0).width.0, 2);
        assert_eq!(owned_img.size(0).height.0, 1);
    }

    #[test]
    fn lru_eviction_respects_max_tile_cache_bytes_and_returns_dropped_images_for_window_drop_image()
    {
        // Each 16x16 RGBA tile is 1024 bytes; budget allows 2 tiles (2048 bytes).
        let (img_a, size_a) = make_synthetic_render_image(16, 16, 11);
        let (img_b, size_b) = make_synthetic_render_image(16, 16, 22);
        let (img_c, size_c) = make_synthetic_render_image(16, 16, 33);
        let mut cache = TileCache::with_budget(size_a * 2);

        let key_a = TileKey {
            page_index: 0,
            content_hash: 1,
            scale_key_milli: 2000,
            col: 0,
            row: 0,
            clip_y_band_px: (0, 0),
        };
        let key_b = TileKey { col: 1, ..key_a };
        let key_c = TileKey { col: 2, ..key_a };

        cache.insert_image(key_a, size_a, Arc::clone(&img_a));
        cache.insert_image(key_b, size_b, Arc::clone(&img_b));
        // Touch A so B becomes least recently used.
        assert!(cache.get_and_touch(&key_a).is_some());
        cache.insert_image(key_c, size_c, Arc::clone(&img_c));

        assert!(cache.current_bytes() <= cache.max_bytes());
        assert!(cache.contains(&key_a));
        assert!(!cache.contains(&key_b));
        assert!(cache.contains(&key_c));

        let drops = cache.take_pending_gpu_drops();
        assert_eq!(drops.len(), 1);
        assert!(Arc::ptr_eq(&drops[0], &img_b));
        assert!(cache.take_pending_gpu_drops().is_empty());
    }

    #[test]
    fn dirty_revision_invalidates_changed_pages_via_content_hash_key() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Page One Unchanged" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertPageBreak").unwrap(),
                json!({}),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Page Two Original" }),
            ))
            .unwrap();

        let rev0 = session.snapshot().revision;
        let _ = session.ensure_layout().unwrap();
        let layout0 = session.cached_layout().unwrap().clone();
        assert_eq!(layout0.pages.len(), 2);

        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let opts = PaintOptions {
            include_proofing_squiggles: false,
            include_selection_highlights: Vec::new(),
            paper_color: Rgba8::WHITE,
            ..PaintOptions::default()
        };
        let mut paint_cache = PagePaintCache::default();
        paint_cache
            .ensure_painted(rev0, &layout0, session.package(), &fonts, &opts)
            .unwrap();
        let (list0, p0_hash0) = paint_cache.page(0).unwrap();
        let (_, p1_hash0) = paint_cache.page(1).unwrap();

        // Sync tile rasterization fallback produces a non-empty RenderImage cleanly.
        let scheduled = plan_visible_tiles(
            &[PlannerPageBounds {
                page_index: 0,
                width_pt: layout0.pages[0].width_pt,
                height_pt: layout0.pages[0].height_pt,
                content_x_px: 0.0,
                content_y_px: 0.0,
                content_width_px: layout0.pages[0].width_pt,
                content_height_px: layout0.pages[0].height_pt,
                visible_y_min_pt: 0.0,
                visible_y_max_pt: layout0.pages[0].height_pt,
            }],
            paint_cache.page_hashes(),
            (0.0, 0.0, 800.0, 900.0),
            1.0,
            1.0,
        );
        assert!(!scheduled.is_empty());
        let mut tile_cache = TileCache::default();
        let first_img = tile_cache
            .rasterize_sync_if_missing(&list0, &scheduled[0], &fonts)
            .expect("sync fallback rasterizes first tile cleanly");
        assert!(tile_cache.contains(&scheduled[0].key));
        assert!(Arc::ptr_eq(
            &tile_cache.get_and_touch(&scheduled[0].key).unwrap(),
            &first_img
        ));

        // Edit page 2 only; page 1 content hash must remain identical while page 2 changes.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": " Edited" }),
            ))
            .unwrap();
        let rev1 = session.snapshot().revision;
        let _ = session.ensure_layout().unwrap();
        let layout1 = session.cached_layout().unwrap().clone();
        paint_cache
            .ensure_painted(rev1, &layout1, session.package(), &fonts, &opts)
            .unwrap();
        let (_, p0_hash1) = paint_cache.page(0).unwrap();
        let (_, p1_hash1) = paint_cache.page(1).unwrap();

        assert_eq!(p0_hash0, p0_hash1, "unchanged page 0 keeps its tile key");
        assert_ne!(p1_hash0, p1_hash1, "dirty page 1 gets a new content hash");
    }

    #[test]
    fn stale_background_tile_completion_rejects_mismatched_revision_and_scale() {
        let (live_img, tile_bytes) = make_synthetic_render_image(16, 16, 10);
        let (stale_rev_img, _) = make_synthetic_render_image(16, 16, 20);
        let (stale_scale_img, _) = make_synthetic_render_image(16, 16, 30);
        let (fresh_img, _) = make_synthetic_render_image(16, 16, 40);

        // Single-tile budget ensures any erroneous insert would evict `live_key`.
        let mut cache = TileCache::with_budget(tile_bytes);
        let live_hashes = vec![777_u64];
        let live_scale = 2000_u32;

        let live_key = TileKey {
            page_index: 0,
            content_hash: 777,
            scale_key_milli: live_scale,
            col: 0,
            row: 0,
            clip_y_band_px: (0, 0),
        };
        assert!(cache.accept_rasterized_tile(
            live_key,
            tile_bytes,
            Arc::clone(&live_img),
            &live_hashes,
            live_scale,
        ));
        assert!(cache.contains(&live_key));

        let stale_rev_key = TileKey {
            content_hash: 111,
            col: 1,
            ..live_key
        };
        cache.mark_in_flight(stale_rev_key);
        assert!(!cache.accept_rasterized_tile(
            stale_rev_key,
            tile_bytes,
            stale_rev_img,
            &live_hashes,
            live_scale,
        ));
        assert!(!cache.is_in_flight(&stale_rev_key));
        assert!(!cache.contains(&stale_rev_key));
        assert!(cache.contains(&live_key));
        assert!(cache.take_pending_gpu_drops().is_empty());

        let stale_scale_key = TileKey {
            scale_key_milli: 1500,
            col: 2,
            ..live_key
        };
        cache.mark_in_flight(stale_scale_key);
        assert!(!cache.accept_rasterized_tile(
            stale_scale_key,
            tile_bytes,
            stale_scale_img,
            &live_hashes,
            live_scale,
        ));
        assert!(!cache.is_in_flight(&stale_scale_key));
        assert!(!cache.contains(&stale_scale_key));
        assert!(cache.contains(&live_key));
        assert!(cache.take_pending_gpu_drops().is_empty());

        let fresh_key = TileKey { col: 1, ..live_key };
        cache.mark_in_flight(fresh_key);
        assert!(cache.accept_rasterized_tile(
            fresh_key,
            tile_bytes,
            Arc::clone(&fresh_img),
            &live_hashes,
            live_scale,
        ));
        assert!(!cache.is_in_flight(&fresh_key));
        assert!(cache.contains(&fresh_key));
        // Evicted `live_img` cleanly queued for window.drop_image.
        assert_eq!(cache.take_pending_gpu_drops().len(), 1);
    }

    #[test]
    fn paint_cache_repaints_when_markup_filter_or_active_comment_changes_at_same_revision() {
        use std::collections::BTreeSet;

        use rocx_commands::DocumentSelection;
        use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
        use rocx_layout::CaretPosition;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, StoryScope, WarningCollector,
            build_ooxml_part, ensure_part, read_xml_bounded,
        };

        let blank = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut pkg = blank.package().clone();
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:r><w:t xml:space="preserve">Base </w:t></w:r>
                  <w:ins w:id="1" w:author="Alice" w:date="2026-11-22T00:00:00Z"><w:r><w:t>Added</w:t></w:r></w:ins>
                  <w:del w:id="2" w:author="Bob" w:date="2026-11-22T00:00:00Z"><w:r><w:delText>Removed</w:delText></w:r></w:del>
                </w:p>
              </w:body>
            </w:document>"#;
        let mut warnings = WarningCollector::new(16);
        let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::default()).unwrap();
        let part = build_ooxml_part(
            pkg.main_part_id().clone(),
            CONTENT_TYPE_DOCUMENT_MAIN,
            &raw_doc,
            &mut warnings,
        )
        .unwrap();
        ensure_part(&mut pkg, part).unwrap();
        let bytes = pkg.to_bytes().unwrap();
        let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

        let mut session =
            EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 4,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("comment.create").unwrap(),
                json!({ "text": "Comment note" }),
            ))
            .unwrap();
        let cid = session
            .active_comment_id()
            .expect("created comment id")
            .to_owned();
        session.set_active_comment_id(None);
        session.set_markup_mode(MarkupViewMode::AllMarkup);

        let rev = session.snapshot().revision;
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let mut paint_cache = PagePaintCache::default();

        let layout_all = session.ensure_layout().unwrap().clone();
        let opts_base = PaintOptions {
            include_proofing_squiggles: false,
            include_selection_highlights: Vec::new(),
            paper_color: Rgba8::WHITE,
            markup_mode: session.markup_mode(),
            show_comment_highlights: session.markup_filter().show_comments,
            active_comment_id: None,
            show_formatting_marks: false,
            dark_canvas: false,
            visual_aids: rocx_paint_ir::VisualAidPaintConfig::default(),
            ..PaintOptions::default()
        };
        paint_cache
            .ensure_painted(rev, &layout_all, session.package(), &fonts, &opts_base)
            .unwrap();
        let hashes_base = paint_cache.page_hashes().to_vec();

        // 1) Selecting active_comment_id at identical revision & layout updates display lists.
        let opts_active_comment = PaintOptions {
            active_comment_id: Some(cid),
            ..opts_base.clone()
        };
        paint_cache
            .ensure_painted(
                rev,
                &layout_all,
                session.package(),
                &fonts,
                &opts_active_comment,
            )
            .unwrap();
        let hashes_active_comment = paint_cache.page_hashes().to_vec();
        assert_ne!(
            hashes_active_comment, hashes_base,
            "active_comment_id highlight must trigger repaint at identical revision"
        );

        // 2) Hiding reviewer "Alice" via MarkupFilter at identical revision & show_comments updates display lists.
        let mut hidden = BTreeSet::new();
        hidden.insert("Alice".to_owned());
        session.set_markup_filter(MarkupFilter {
            show_insertions_deletions: true,
            show_formatting: true,
            show_comments: true,
            hidden_authors: hidden,
        });
        assert_eq!(session.snapshot().revision, rev);
        let layout_filtered = session.ensure_layout().unwrap().clone();
        paint_cache
            .ensure_painted(
                rev,
                &layout_filtered,
                session.package(),
                &fonts,
                &opts_active_comment,
            )
            .unwrap();
        let hashes_filtered = paint_cache.page_hashes().to_vec();
        assert_ne!(
            hashes_filtered, hashes_active_comment,
            "MarkupFilter reviewer change must trigger repaint at identical revision"
        );

        // 3) Switching MarkupViewMode to NoMarkup at identical revision updates display lists.
        session.set_markup_mode(MarkupViewMode::NoMarkup);
        assert_eq!(session.snapshot().revision, rev);
        let layout_no_markup = session.ensure_layout().unwrap().clone();
        let opts_no_markup = PaintOptions {
            markup_mode: session.markup_mode(),
            show_comment_highlights: session.markup_filter().show_comments,
            active_comment_id: None,
            ..opts_base
        };
        paint_cache
            .ensure_painted(
                rev,
                &layout_no_markup,
                session.package(),
                &fonts,
                &opts_no_markup,
            )
            .unwrap();
        let hashes_no_markup = paint_cache.page_hashes().to_vec();
        assert_ne!(
            hashes_no_markup, hashes_filtered,
            "MarkupViewMode change must trigger repaint at identical revision"
        );
    }

    #[test]
    fn tile_cache_key_distinguishes_formatting_marks_flag() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd"),
                json!({ "text": "Hello world" }),
            ))
            .expect("insert");
        let rev = session.snapshot().revision;
        let layout = session.ensure_layout().expect("layout").clone();

        let opts_off = PaintOptions {
            show_formatting_marks: false,
            ..PaintOptions::default()
        };
        let opts_on = PaintOptions {
            show_formatting_marks: true,
            ..PaintOptions::default()
        };

        let key_off = super::PaintCacheKey::from_inputs(rev, &layout, &opts_off);
        let key_on = super::PaintCacheKey::from_inputs(rev, &layout, &opts_on);
        assert_ne!(key_off, key_on);

        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let mut paint_cache = PagePaintCache::default();
        paint_cache
            .ensure_painted(rev, &layout, session.package(), &fonts, &opts_off)
            .expect("paint off");
        let hashes_off = paint_cache.page_hashes().to_vec();

        paint_cache
            .ensure_painted(rev, &layout, session.package(), &fonts, &opts_on)
            .expect("paint on");
        let hashes_on = paint_cache.page_hashes().to_vec();
        assert_ne!(hashes_off, hashes_on);

        let bounds = PlannerPageBounds {
            page_index: 0,
            width_pt: layout.pages[0].width_pt,
            height_pt: layout.pages[0].height_pt,
            content_x_px: 0.0,
            content_y_px: 0.0,
            content_width_px: layout.pages[0].width_pt,
            content_height_px: layout.pages[0].height_pt,
            visible_y_min_pt: 0.0,
            visible_y_max_pt: layout.pages[0].height_pt,
        };
        let tiles_off = plan_visible_tiles(
            std::slice::from_ref(&bounds),
            &hashes_off,
            (0.0, 0.0, 800.0, 800.0),
            1.0,
            1.0,
        );
        let tiles_on =
            plan_visible_tiles(&[bounds], &hashes_on, (0.0, 0.0, 800.0, 800.0), 1.0, 1.0);
        assert_ne!(tiles_off[0].key, tiles_on[0].key);

        let mut tile_cache = TileCache::with_budget(1024 * 1024);
        tile_cache
            .rasterize_sync_if_missing(
                paint_cache.page(0).map(|(dl, _)| dl).unwrap().as_ref(),
                &tiles_off[0],
                &fonts,
            )
            .expect("rasterize");
        assert!(tile_cache.contains(&tiles_off[0].key));

        paint_cache
            .ensure_painted(rev, &layout, session.package(), &fonts, &opts_on)
            .expect("repaint on");
        let refreshed_hashes = paint_cache.page_hashes().to_vec();
        tile_cache.prune_stale_pages(&refreshed_hashes);
        assert!(!tile_cache.contains(&tiles_off[0].key));
    }

    #[test]
    fn tile_cache_key_distinguishes_dark_canvas_flag() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("session");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd"),
                json!({ "text": "Dark canvas cache test" }),
            ))
            .expect("insert");
        let rev = session.snapshot().revision;
        let layout = session.ensure_layout().expect("layout").clone();

        let opts_light = PaintOptions {
            dark_canvas: false,
            ..PaintOptions::default()
        };
        let opts_dark = PaintOptions {
            dark_canvas: true,
            ..PaintOptions::default()
        };

        let key_light = super::PaintCacheKey::from_inputs(rev, &layout, &opts_light);
        let key_dark = super::PaintCacheKey::from_inputs(rev, &layout, &opts_dark);
        assert_ne!(key_light, key_dark);

        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let mut paint_cache = PagePaintCache::default();
        paint_cache
            .ensure_painted(rev, &layout, session.package(), &fonts, &opts_light)
            .expect("paint light");
        let hashes_light = paint_cache.page_hashes().to_vec();

        paint_cache
            .ensure_painted(rev, &layout, session.package(), &fonts, &opts_dark)
            .expect("paint dark");
        let hashes_dark = paint_cache.page_hashes().to_vec();
        assert_ne!(hashes_light, hashes_dark);

        let opts_spotlight = PaintOptions {
            visual_aids: rocx_paint_ir::VisualAidPaintConfig {
                show_style_spotlight: true,
                ..rocx_paint_ir::VisualAidPaintConfig::default()
            },
            ..PaintOptions::default()
        };
        assert_ne!(
            super::PaintCacheKey::from_inputs(rev, &layout, &opts_light),
            super::PaintCacheKey::from_inputs(rev, &layout, &opts_spotlight)
        );
        paint_cache
            .ensure_painted(rev, &layout, session.package(), &fonts, &opts_spotlight)
            .expect("paint spotlight");
        assert_ne!(hashes_light, paint_cache.page_hashes());
    }

    #[test]
    fn visible_thumbnail_range_covers_pages_past_32_and_clamps_to_total() {
        let total_pages = 200;
        let item_h = 184.0_f32;
        let viewport_h = 736.0_f32; // 4 visible items
        let overscan = 4_usize;
        let scroll_y_page_150 = 150.0_f32 * item_h;

        let range = super::visible_thumbnail_range(
            total_pages,
            scroll_y_page_150,
            viewport_h,
            item_h,
            overscan,
        );
        assert!(
            range.contains(&150),
            "range {range:?} must include page 150"
        );
        assert!(
            range.start >= 146 && range.end <= 158,
            "range {range:?} should center around 150..154 with overscan 4"
        );
        let visible_count = (viewport_h / item_h).ceil() as usize;
        assert!(
            range.len() <= visible_count + 2 * overscan,
            "window {} exceeded visible({visible_count}) + 2*overscan({})",
            range.len(),
            2 * overscan
        );

        // Near the end of the document, end clamps to total_pages.
        let tail_range = super::visible_thumbnail_range(
            total_pages,
            198.0_f32 * item_h,
            viewport_h,
            item_h,
            overscan,
        );
        assert_eq!(tail_range.end, total_pages);
        assert!(tail_range.contains(&199));

        // Edge cases: empty doc, non-positive sizes, negative scroll.
        assert_eq!(
            super::visible_thumbnail_range(0, 100.0, viewport_h, item_h, overscan),
            0..0
        );
        assert_eq!(
            super::visible_thumbnail_range(total_pages, 0.0, 0.0, item_h, overscan),
            0..0
        );
        assert_eq!(
            super::visible_thumbnail_range(total_pages, 0.0, viewport_h, 0.0, overscan),
            0..0
        );
        assert_eq!(
            super::visible_thumbnail_range(total_pages, -50.0, viewport_h, item_h, overscan),
            0..8
        );
    }

    #[test]
    fn visible_thumbnail_grid_range_aligns_rows_handles_partial_rows_and_clamps_scroll() {
        let row_stride = 192.0_f32;
        let viewport_h = 384.0_f32; // 2 visible rows

        // 10 pages across 3 columns -> 4 rows (row 3 has 1 page: index 9).
        let range_top = super::visible_thumbnail_grid_range(10, 0.0, viewport_h, row_stride, 0, 3);
        assert_eq!(range_top, 0..6);
        assert_eq!(range_top.start % 3, 0);

        // With overscan=1 scrolled to row 1, covers rows 0..=3 clamped to total_pages=10.
        let range_mid =
            super::visible_thumbnail_grid_range(10, row_stride, viewport_h, row_stride, 1, 3);
        assert_eq!(range_mid, 0..10);

        // Scroll past bottom after widening from 1 col to 4 cols clamps to tail rows instead of empty.
        let range_widened_bottom = super::visible_thumbnail_grid_range(
            200,
            150.0_f32 * row_stride,
            576.0,
            row_stride,
            1,
            4,
        );
        // 200 pages / 4 cols = 50 rows; 3 visible rows at bottom + 1 overscan row = rows 46..50 -> 184..200.
        assert_eq!(range_widened_bottom, 184..200);
        assert_eq!(range_widened_bottom.start % 4, 0);

        // Partial last row with 2 columns (7 pages -> 4 rows, last row has page 6).
        let range_two_col =
            super::visible_thumbnail_grid_range(7, 2.0 * row_stride, viewport_h, row_stride, 0, 2);
        assert_eq!(range_two_col, 4..7);

        // columns == 0 falls back safely to 1 column; invalid viewport/stride/zero pages yield 0..0.
        assert_eq!(
            super::visible_thumbnail_grid_range(10, 0.0, viewport_h, row_stride, 1, 0),
            0..3
        );
        assert_eq!(
            super::visible_thumbnail_grid_range(0, 0.0, viewport_h, row_stride, 1, 3),
            0..0
        );
        assert_eq!(
            super::visible_thumbnail_grid_range(10, 0.0, f32::NAN, row_stride, 1, 3),
            0..0
        );
        assert_eq!(
            super::visible_thumbnail_grid_range(10, f32::INFINITY, viewport_h, row_stride, 0, 2),
            0..4
        );
        assert_eq!(
            super::visible_thumbnail_grid_range(10, 0.0, viewport_h, -1.0, 1, 3),
            0..0
        );
    }

    #[test]
    fn thumbnail_cache_evicts_lru_beyond_64_entries() {
        assert_eq!(super::MAX_CACHED_THUMBNAILS, 64);
        let mut cache = super::ThumbnailCache::default();

        // Insert 64 entries (pages 0..64), then touch page 0 so it becomes MRU.
        for page_index in 0..64 {
            let (img, _) = make_synthetic_render_image(16, 16, page_index as u8);
            let key = super::ThumbnailKey::new(page_index, 100 + page_index as u64, false);
            cache.insert(key, img);
        }
        assert_eq!(cache.len(), 64);

        let touched_key = super::ThumbnailKey::new(0, 100, false);
        assert!(cache.get_and_touch(&touched_key).is_some());

        // Insert 16 more entries (pages 64..80); total inserted = 80.
        for page_index in 64..80 {
            let (img, _) = make_synthetic_render_image(16, 16, page_index as u8);
            let key = super::ThumbnailKey::new(page_index, 100 + page_index as u64, false);
            cache.insert(key, img);
        }

        assert!(cache.len() <= super::MAX_CACHED_THUMBNAILS);
        assert_eq!(cache.len(), 64);
        // Page 0 was touched recently so it remains resident; pages 1..=16 were evicted.
        assert!(cache.contains(&touched_key));
        for evicted_idx in 1..=16 {
            let evicted_key =
                super::ThumbnailKey::new(evicted_idx, 100 + evicted_idx as u64, false);
            assert!(
                !cache.contains(&evicted_key),
                "LRU page {evicted_idx} should have been evicted"
            );
        }
        for recent_idx in 64..80 {
            let recent_key = super::ThumbnailKey::new(recent_idx, 100 + recent_idx as u64, false);
            assert!(
                cache.contains(&recent_key),
                "MRU page {recent_idx} must remain resident"
            );
        }
        assert_eq!(cache.take_pending_gpu_drops().len(), 16);
    }

    #[test]
    fn thumbnail_cache_tracks_in_flight_and_formatting_marks_acceptance() {
        let mut cache = super::ThumbnailCache::with_capacity(4);
        assert!(cache.is_empty());
        assert_eq!(cache.max_entries(), 4);

        let key_off = super::ThumbnailKey::new(0, 111, false);
        let key_on = super::ThumbnailKey::new(0, 111, true);
        let (img_off, _) = make_synthetic_render_image(8, 8, 10);
        let (img_on, _) = make_synthetic_render_image(8, 8, 20);

        assert!(cache.mark_in_flight(key_off));
        assert!(!cache.mark_in_flight(key_off));
        assert!(cache.is_in_flight(&key_off));
        cache.clear_in_flight(&key_off);
        assert!(!cache.is_in_flight(&key_off));

        assert!(!cache.accept_rasterized(key_off, None, &[111], false));
        assert!(!cache.accept_rasterized(key_off, Some(Arc::clone(&img_off)), &[999], false));
        assert!(!cache.accept_rasterized(key_off, Some(Arc::clone(&img_off)), &[111], true));
        assert!(cache.is_empty());

        assert!(cache.accept_rasterized(key_off, Some(Arc::clone(&img_off)), &[111], false));
        assert!(cache.accept_rasterized(key_on, Some(Arc::clone(&img_on)), &[111], true));
        assert_eq!(cache.len(), 2);
        assert!(Arc::ptr_eq(&cache.peek(&key_off).unwrap(), &img_off));
        assert!(Arc::ptr_eq(&cache.peek(&key_on).unwrap(), &img_on));
    }

    #[test]
    fn thumbnail_cache_prunes_stale_clears_and_respects_zero_capacity() {
        let mut cache = super::ThumbnailCache::with_capacity(4);
        let key_off = super::ThumbnailKey::new(0, 111, false);
        let key_on = super::ThumbnailKey::new(0, 111, true);
        let (img_off, _) = make_synthetic_render_image(8, 8, 10);
        let (img_off_v2, _) = make_synthetic_render_image(8, 8, 30);
        let (img_on, _) = make_synthetic_render_image(8, 8, 20);

        cache.insert(key_off, Arc::clone(&img_off));
        cache.insert(key_on, Arc::clone(&img_on));
        cache.insert(key_off, Arc::clone(&img_off_v2));
        assert_eq!(cache.len(), 2);
        let drops = cache.take_pending_gpu_drops();
        assert_eq!(drops.len(), 1);
        assert!(Arc::ptr_eq(&drops[0], &img_off));

        cache.prune_stale(&[111], true);
        assert_eq!(cache.len(), 1);
        assert!(!cache.contains(&key_off));
        assert!(cache.contains(&key_on));
        assert_eq!(cache.take_pending_gpu_drops().len(), 1);

        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.take_pending_gpu_drops().len(), 1);

        let mut zero = super::ThumbnailCache::with_capacity(0);
        let (img_z, _) = make_synthetic_render_image(8, 8, 40);
        zero.insert(key_off, Arc::clone(&img_z));
        assert!(zero.is_empty());
        assert_eq!(zero.take_pending_gpu_drops().len(), 1);

        assert_eq!(
            super::visible_thumbnail_range(20, f32::NAN, 400.0, 100.0, 2),
            0..6
        );
        assert_eq!(
            super::visible_thumbnail_range(20, 0.0, f32::INFINITY, 100.0, 2),
            0..0
        );
    }

    #[test]
    fn thumbnail_cache_double_buffers_stale_pages_and_prunes_deleted_pages() {
        let mut cache = super::ThumbnailCache::with_capacity(8);
        let k0_v1 = super::ThumbnailKey::new(0, 100, false);
        let k0_v2 = super::ThumbnailKey::new(0, 200, false);
        let k1_v1 = super::ThumbnailKey::new(1, 300, false);
        let k2_v1 = super::ThumbnailKey::new(2, 400, false);
        let (img0_v1, _) = make_synthetic_render_image(8, 8, 1);
        let (img0_v2, _) = make_synthetic_render_image(8, 8, 2);
        let (img1, _) = make_synthetic_render_image(8, 8, 3);
        let (img2, _) = make_synthetic_render_image(8, 8, 4);

        cache.insert(k0_v1, Arc::clone(&img0_v1));
        cache.insert(k1_v1, Arc::clone(&img1));
        cache.insert(k2_v1, Arc::clone(&img2));

        // While page 0's new revision is pending, peek_or_stale serves v1 instead of None.
        assert!(cache.has_cached_page(0));
        assert!(Arc::ptr_eq(
            &cache.peek_or_stale(&k0_v2).expect("stale fallback"),
            &img0_v1
        ));

        // When page 0 v2 lands, v1 is atomically swapped out and queued for GPU drop.
        cache.insert(k0_v2, Arc::clone(&img0_v2));
        assert!(Arc::ptr_eq(
            &cache.peek_or_stale(&k0_v2).expect("exact v2"),
            &img0_v2
        ));
        let drops = cache.take_pending_gpu_drops();
        assert_eq!(drops.len(), 1);
        assert!(Arc::ptr_eq(&drops[0], &img0_v1));

        // Deleting page 2 prunes page 2 while preserving pages 0 and 1.
        cache.prune_deleted_pages(2);
        assert!(cache.has_cached_page(0));
        assert!(cache.has_cached_page(1));
        assert!(!cache.has_cached_page(2));
        assert_eq!(cache.take_pending_gpu_drops().len(), 1);
    }

    #[test]
    fn hide_whitespace_clip_band_clips_tile_planning_and_separates_cache_keys() {
        let hashes = [42_u64];
        let full_page = PlannerPageBounds {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            content_x_px: 100.0,
            content_y_px: 16.0,
            content_width_px: 612.0,
            content_height_px: 792.0,
            visible_y_min_pt: 0.0,
            visible_y_max_pt: 792.0,
        };
        let clipped_page = PlannerPageBounds {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            content_x_px: 100.0,
            content_y_px: 0.0,
            content_width_px: 612.0,
            content_height_px: 648.0,
            visible_y_min_pt: 72.0,
            visible_y_max_pt: 720.0,
        };

        let full_tiles =
            plan_visible_tiles(&[full_page], &hashes, (0.0, 0.0, 900.0, 900.0), 1.0, 1.0);
        let clipped_tiles =
            plan_visible_tiles(&[clipped_page], &hashes, (0.0, 0.0, 900.0, 900.0), 1.0, 1.0);

        assert!(!full_tiles.is_empty());
        assert!(!clipped_tiles.is_empty());
        // Row 0 of clipped page starts at raster pixel y = 72 and sits at sheet top (y = 0.0).
        let row0 = clipped_tiles
            .iter()
            .find(|t| t.key.col == 0 && t.key.row == 0)
            .expect("row 0 col 0 clipped tile");
        assert_eq!(row0.request.origin_px.1, 72);
        assert_eq!(row0.request.height_px, 440);
        assert!((row0.screen_y_px - 0.0).abs() < 1e-6);

        let row1 = clipped_tiles
            .iter()
            .find(|t| t.key.col == 0 && t.key.row == 1)
            .expect("row 1 col 0 clipped tile");
        assert_eq!(row1.request.origin_px.1, 512);
        assert_eq!(row1.request.height_px, 208);

        // Cache key must differ between full and clipped modes at identical revision/scale/col/row.
        let full_row0 = full_tiles
            .iter()
            .find(|t| t.key.col == 0 && t.key.row == 0)
            .expect("row 0 col 0 full tile");
        assert_ne!(full_row0.key, row0.key);

        // Edge cases: bottom-only clip, non-finite bounds fallback, and degenerate empty band.
        let bottom_clipped = PlannerPageBounds {
            visible_y_min_pt: 0.0,
            visible_y_max_pt: 700.0,
            content_height_px: 700.0,
            ..full_page
        };
        let bottom_tiles = plan_visible_tiles(
            &[bottom_clipped],
            &hashes,
            (0.0, 0.0, 900.0, 900.0),
            1.0,
            1.0,
        );
        assert_ne!(bottom_tiles[0].key, full_row0.key);

        let degenerate = PlannerPageBounds {
            visible_y_min_pt: 400.0,
            visible_y_max_pt: 400.0,
            content_height_px: 0.0,
            ..full_page
        };
        assert!(
            plan_visible_tiles(&[degenerate], &hashes, (0.0, 0.0, 900.0, 900.0), 1.0, 1.0)
                .is_empty()
        );

        let non_finite = PlannerPageBounds {
            visible_y_min_pt: f64::NAN,
            visible_y_max_pt: f64::INFINITY,
            ..full_page
        };
        let non_finite_tiles =
            plan_visible_tiles(&[non_finite], &hashes, (0.0, 0.0, 900.0, 900.0), 1.0, 1.0);
        assert_eq!(non_finite_tiles[0].key, full_row0.key);
    }

    #[test]
    fn resolve_vertical_clip_px_handles_non_positive_nan_and_inverted_bounds() {
        let base = PlannerPageBounds {
            page_index: 0,
            width_pt: 612.0,
            height_pt: 792.0,
            content_x_px: 0.0,
            content_y_px: 0.0,
            content_width_px: 612.0,
            content_height_px: 792.0,
            visible_y_min_pt: 72.0,
            visible_y_max_pt: 720.0,
        };

        for bad_height in [0.0, -10.0, f64::NAN, f64::INFINITY] {
            let p = PlannerPageBounds {
                height_pt: bad_height,
                ..base
            };
            assert!(super::resolve_vertical_clip_px(&p, 1.0, 1).is_none());
            assert!(
                plan_visible_tiles(&[p], &[1_u64], (0.0, 0.0, 900.0, 900.0), 1.0, 1.0).is_empty()
            );
        }

        let inverted = PlannerPageBounds {
            visible_y_min_pt: 600.0,
            visible_y_max_pt: 100.0,
            ..base
        };
        assert!(super::resolve_vertical_clip_px(&inverted, 1.0, 792).is_none());
    }

    #[test]
    fn page_paint_cache_invalidates_on_visual_aid_toggles_and_spacing_changes() {
        use rocx_paint_ir::VisualAidPaintConfig;

        let base = PaintOptions::default();
        let base_hash = super::hash_paint_options(&base);

        let with_grid = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_gridlines: true,
                ..VisualAidPaintConfig::default()
            },
            ..base.clone()
        };
        assert_ne!(super::hash_paint_options(&with_grid), base_hash);

        let with_spacing = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_gridlines: true,
                grid_spacing_pt: 24.0,
                ..VisualAidPaintConfig::default()
            },
            ..base.clone()
        };
        assert_ne!(
            super::hash_paint_options(&with_spacing),
            super::hash_paint_options(&with_grid)
        );

        let with_baseline = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_baseline_grid: true,
                baseline_step_pt: 16.0,
                ..VisualAidPaintConfig::default()
            },
            ..base.clone()
        };
        assert_ne!(super::hash_paint_options(&with_baseline), base_hash);

        let with_boundaries = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_text_boundaries: true,
                show_table_boundaries: true,
                show_break_labels: true,
                ..VisualAidPaintConfig::default()
            },
            ..base.clone()
        };
        assert_ne!(super::hash_paint_options(&with_boundaries), base_hash);

        let with_spotlight = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_style_spotlight: true,
                ..VisualAidPaintConfig::default()
            },
            ..base
        };
        assert_ne!(super::hash_paint_options(&with_spotlight), base_hash);
        assert_ne!(
            super::pack_visual_aids_flags(&with_spotlight.visual_aids),
            super::pack_visual_aids_flags(&VisualAidPaintConfig::default())
        );
    }

    #[test]
    fn hash_paint_options_differentiates_redaction_preview_and_marks() {
        let base = PaintOptions::default();
        let base_hash = super::hash_paint_options(&base);

        let with_preview = PaintOptions {
            redaction_preview_mode: true,
            ..base.clone()
        };
        assert_ne!(super::hash_paint_options(&with_preview), base_hash);

        let with_rect = PaintOptions {
            redaction_preview_mode: true,
            redaction_rects: vec![(
                0,
                kurbo::Rect::new(10.0, 10.0, 80.0, 24.0),
                rocx_contracts::RedactionStyle::Black,
            )],
            ..base
        };
        assert_ne!(super::hash_paint_options(&with_rect), base_hash);
        assert_ne!(
            super::hash_paint_options(&with_rect),
            super::hash_paint_options(&with_preview)
        );
    }

    #[test]
    fn lazy_page_paint_cache_paints_only_requested_pages() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Page 1" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertPageBreak").unwrap(),
                json!({}),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Page 2" }),
            ))
            .unwrap();
        let rev = session.store().revision();
        let layout = session.ensure_layout().expect("layout").clone();
        assert!(layout.pages.len() >= 2, "expected multi-page document");

        let mut cache = super::PagePaintCache::default();
        let opts = PaintOptions::default();
        assert!(cache.sync_revision(rev, &layout, &opts));
        assert!(!cache.sync_revision(rev, &layout, &opts));
        assert_eq!(cache.page_count(), layout.pages.len());
        assert!(cache.page(0).is_none());
        assert!(cache.page(1).is_none());

        cache
            .ensure_pages_painted(&[0], &layout, session.package(), session.fonts(), &opts)
            .expect("paint page 0");
        assert!(cache.page(0).is_some());
        assert!(cache.page(1).is_none());
        assert_ne!(cache.page_hashes()[0], 0);
        assert_eq!(cache.page_hashes()[1], 0);
    }

    #[test]
    fn tile_cache_double_buffers_stale_tiles_and_defers_gpu_drop_until_replaced() {
        use super::{ScheduledTile, rgba_tile_to_render_image};
        use rocx_render::{RgbaTile, TileRequest};

        let mut cache = TileCache::with_budget(1024 * 1024);
        let old_img = rgba_tile_to_render_image(&RgbaTile {
            width_px: 2,
            height_px: 2,
            pixels: vec![10_u8; 16],
        })
        .expect("old img");
        let new_img = rgba_tile_to_render_image(&RgbaTile {
            width_px: 2,
            height_px: 2,
            pixels: vec![20_u8; 16],
        })
        .expect("new img");

        let key_v1 = TileKey {
            page_index: 0,
            content_hash: 1001,
            scale_key_milli: 1000,
            col: 0,
            row: 0,
            clip_y_band_px: (0, 0),
        };
        let key_v2 = TileKey {
            content_hash: 2002,
            ..key_v1
        };

        cache.insert_image(key_v1, 16, Arc::clone(&old_img));
        assert!(cache.take_pending_gpu_drops().is_empty());

        // Miss on v2 returns v1 image as non-exact stale double-buffer fallback.
        let (fallback, exact) = cache.get_or_stale(&key_v2);
        assert!(!exact);
        assert!(fallback.is_some());
        assert!(cache.take_pending_gpu_drops().is_empty());

        // Record slot expectation for v2 and accept rasterization.
        let scheduled = vec![ScheduledTile {
            key: key_v2,
            request: TileRequest {
                scale_factor: 1.0,
                origin_px: (0, 0),
                width_px: 2,
                height_px: 2,
            },
            screen_x_px: 0.0,
            screen_y_px: 0.0,
            screen_width_px: 2.0,
            screen_height_px: 2.0,
        }];
        cache.record_expected_slots(&scheduled);
        assert!(cache.accept_rasterized_tile_for_slot(key_v2, 16, Arc::clone(&new_img), 1000));

        // Exact hit now returns new image, and old image was queued for GPU drop only upon replacement.
        let (hit, hit_exact) = cache.get_or_stale(&key_v2);
        assert!(hit_exact);
        assert!(hit.is_some());
        assert_eq!(cache.take_pending_gpu_drops().len(), 1);
    }
}
