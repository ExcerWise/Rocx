#![forbid(unsafe_code)]

//! Platform-agnostic page display-list cache, tile cache keys/errors, and bounded CPU RGBA8 tile LRU cache.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use rocx_contracts::{DocumentViewMode, MarkupViewMode, RevisionId};
use rocx_fonts::FontRegistry;
use rocx_layout::DocumentLayout;
use rocx_paint_ir::painter::PaintOptions;
use rocx_paint_ir::{
    PageDisplayList, PaintError, VisualAidPaintConfig, paint_document_layout,
    paint_single_page_layout,
};
use rocx_render::{
    FontRegistryGlyphProvider, GlyphOutlineProvider, RenderError, RgbaTile, TileRequest,
    rasterize_page_tile,
};
use rocx_store::OoxmlPackage;
use thiserror::Error;

use crate::limits::TABLET_TILE_CACHE_BYTES;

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

/// Tile conversion errors between `rocx_render::RgbaTile` and surface pixel formats.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TileConversionError {
    /// Zero or oversized tile dimensions outside `(1..=MAX_TILE_EDGE_PX)`.
    #[error("invalid tile dimensions {width_px}x{height_px}")]
    InvalidDimensions {
        /// Tile width in pixels.
        width_px: u32,
        /// Tile height in pixels.
        height_px: u32,
    },
    /// Pixel byte buffer length did not match `width_px * height_px * 4`.
    #[error("pixel buffer length {actual} does not match expected {expected}")]
    LengthMismatch {
        /// Expected pixel buffer length in bytes.
        expected: usize,
        /// Actual pixel buffer length in bytes.
        actual: usize,
    },
}

/// Combined rasterization and pixel-conversion error for tile cache operations.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RenderOrTileError {
    /// Failure returned by `rocx_render::rasterize_page_tile`.
    #[error(transparent)]
    Render(#[from] RenderError),
    /// Failure converting `RgbaTile` pixels into target image pixels.
    #[error(transparent)]
    Conversion(#[from] TileConversionError),
}

/// Snapshot key identifying a `(revision, layout, paint_options)` state for [`PagePaintCache`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaintCacheKey {
    media_ptr: Option<usize>,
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
    /// Computes a [`PaintCacheKey`] from revision, layout identity, and active [`PaintOptions`].
    #[must_use]
    pub fn from_inputs(
        revision: RevisionId,
        layout: &DocumentLayout,
        options: &PaintOptions,
    ) -> Self {
        Self {
            revision,
            media_ptr: options
                .predecoded_media
                .as_ref()
                .map(|cache| Arc::as_ptr(cache) as usize),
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
    // Reserve the address while it is a key without keeping decoded images alive.
    // A weak reference also forces Arc::make_mut to detach on mutation.
    media_keepalive: Option<std::sync::Weak<rocx_paint_ir::PredecodedMediaCache>>,
    page_ptrs: Vec<usize>,
    pages: Vec<Option<Arc<PageDisplayList>>>,
    hashes: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PaintCacheContext {
    media_ptr: Option<usize>,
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
            media_ptr: key.media_ptr,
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
        self.media_keepalive = options.predecoded_media.as_ref().map(Arc::downgrade);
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
        self.media_keepalive = options.predecoded_media.as_ref().map(Arc::downgrade);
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
        self.media_keepalive = None;
        self.page_ptrs.clear();
        self.pages.clear();
        self.hashes.clear();
    }
}

/// Computes a deterministic 64-bit hash over paint settings. Media identity is tracked separately.
#[must_use]
pub fn hash_paint_options(options: &PaintOptions) -> u64 {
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
        u8::from(options.strict_predecoded_media),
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
        u8::from(options.show_comment_balloons),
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

/// Packs boolean toggles in [`VisualAidPaintConfig`] into a compact bitmask byte.
#[must_use]
pub const fn pack_visual_aids_flags(aids: &VisualAidPaintConfig) -> u8 {
    (aids.show_gridlines as u8)
        | ((aids.show_baseline_grid as u8) << 1)
        | ((aids.show_text_boundaries as u8) << 2)
        | ((aids.show_table_boundaries as u8) << 3)
        | ((aids.show_break_labels as u8) << 4)
        | ((aids.show_style_spotlight as u8) << 5)
        | ((aids.show_language_tags as u8) << 6)
}

#[derive(Debug, Clone)]
struct CachedRgbaEntry {
    tile: Arc<RgbaTile>,
    byte_size: usize,
}

/// Platform-agnostic bounded byte-budget LRU cache over rasterized CPU [`RgbaTile`] buffers.
#[derive(Debug)]
pub struct RgbaTileCache {
    max_bytes: usize,
    total_bytes: usize,
    entries: BTreeMap<TileKey, CachedRgbaEntry>,
    lru: VecDeque<TileKey>,
}

impl Default for RgbaTileCache {
    fn default() -> Self {
        Self::new()
    }
}

impl RgbaTileCache {
    /// Creates an empty [`RgbaTileCache`] using [`TABLET_TILE_CACHE_BYTES`] (`64 MiB`).
    #[must_use]
    pub fn new() -> Self {
        Self::with_max_bytes(TABLET_TILE_CACHE_BYTES)
    }

    /// Creates an empty [`RgbaTileCache`] bounded by `max_bytes`.
    #[must_use]
    pub fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            total_bytes: 0,
            entries: BTreeMap::new(),
            lru: VecDeque::new(),
        }
    }

    /// Returns a cached tile and promotes `key` to most-recently-used.
    pub fn get(&mut self, key: &TileKey) -> Option<Arc<RgbaTile>> {
        let tile = self.entries.get(key).map(|entry| Arc::clone(&entry.tile))?;
        self.touch_lru_key(*key);
        Some(tile)
    }

    /// Inserts `tile` under `key`, evicting least-recently-used entries until within `max_bytes`.
    ///
    /// Tiles whose pixel buffer alone exceeds `max_bytes` are not cached.
    pub fn insert(&mut self, key: TileKey, tile: Arc<RgbaTile>) {
        if let Some(prev) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(prev.byte_size);
            self.lru.retain(|k| k != &key);
        }

        let byte_size = tile.pixels.len();
        if byte_size > self.max_bytes {
            return;
        }

        let target = self.max_bytes.saturating_sub(byte_size);
        self.trim_to_bytes(target);

        self.total_bytes = self.total_bytes.saturating_add(byte_size);
        self.entries
            .insert(key, CachedRgbaEntry { tile, byte_size });
        self.lru.push_back(key);
    }

    /// Returns cached `key` or rasterizes `page`/`request` with `fonts`, caches it, and returns it.
    pub fn get_or_render(
        &mut self,
        key: TileKey,
        page: &PageDisplayList,
        request: &TileRequest,
        fonts: &FontRegistry,
    ) -> Result<Arc<RgbaTile>, RenderError> {
        self.get_or_render_with(key, page, request, &FontRegistryGlyphProvider(fonts))
    }

    /// Returns cached `key` or rasterizes `page`/`request` with `glyphs`, caches it, and returns it.
    pub fn get_or_render_with(
        &mut self,
        key: TileKey,
        page: &PageDisplayList,
        request: &TileRequest,
        glyphs: &dyn GlyphOutlineProvider,
    ) -> Result<Arc<RgbaTile>, RenderError> {
        if let Some(existing) = self.get(&key) {
            return Ok(existing);
        }
        let tile = Arc::new(rasterize_page_tile(page, request, glyphs)?);
        self.insert(key, Arc::clone(&tile));
        Ok(tile)
    }

    /// Evicts least-recently-used entries until [`Self::total_bytes`] `<= target_bytes`.
    pub fn trim_to_bytes(&mut self, target_bytes: usize) {
        while self.total_bytes > target_bytes {
            let Some(oldest_key) = self.lru.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&oldest_key) {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.byte_size);
            }
        }
    }

    /// Clears all cached tiles and resets [`Self::total_bytes`] to zero.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.lru.clear();
        self.total_bytes = 0;
    }

    /// Number of resident tiles in the cache.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no tiles are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Total pixel bytes currently held by cached tiles.
    #[must_use]
    pub const fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    /// Configured memory budget in bytes.
    #[must_use]
    pub const fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    fn touch_lru_key(&mut self, key: TileKey) {
        if self.lru.back() == Some(&key) {
            return;
        }
        self.lru.retain(|k| k != &key);
        self.lru.push_back(key);
    }
}

#[cfg(test)]
mod tests;
