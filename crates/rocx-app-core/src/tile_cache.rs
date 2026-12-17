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
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use rocx_commands::{CommandRequest, DocumentSelection, EditorSession, SessionConfig};
    use rocx_contracts::{CommandId, MarkupFilter, MarkupViewMode, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_layout::CaretPosition;
    use rocx_paint_ir::painter::PaintOptions;
    use rocx_paint_ir::{Rgba8, VisualAidPaintConfig};
    use rocx_render::{RgbaTile, TileRequest};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, StoryScope, WarningCollector, build_ooxml_part,
        ensure_part, read_xml_bounded,
    };
    use serde_json::json;

    use super::{
        PagePaintCache, PaintCacheKey, RgbaTileCache, TileKey, hash_paint_options,
        pack_visual_aids_flags,
    };
    use crate::limits::TABLET_TILE_CACHE_BYTES;

    fn sample_key(col: u16) -> TileKey {
        TileKey {
            page_index: 0,
            content_hash: 42,
            scale_key_milli: 1000,
            col,
            row: 0,
            clip_y_band_px: (0, 0),
        }
    }

    fn synthetic_tile(byte_len: usize, fill: u8) -> Arc<RgbaTile> {
        Arc::new(RgbaTile {
            width_px: 1,
            height_px: u32::try_from(byte_len / 4).unwrap_or(1),
            pixels: vec![fill; byte_len],
        })
    }

    #[test]
    fn rgba_tile_cache_enforces_lru_eviction_trim_and_clear() {
        let default_cache = RgbaTileCache::new();
        assert_eq!(default_cache.max_bytes(), TABLET_TILE_CACHE_BYTES);
        assert!(default_cache.is_empty());
        assert_eq!(default_cache.len(), 0);
        assert_eq!(default_cache.total_bytes(), 0);

        let mut cache = RgbaTileCache::with_max_bytes(256);
        assert_eq!(cache.max_bytes(), 256);

        let k1 = sample_key(0);
        let k2 = sample_key(1);
        let k3 = sample_key(2);

        cache.insert(k1, synthetic_tile(100, 1));
        cache.insert(k2, synthetic_tile(100, 2));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 200);

        // Touch k1 so k2 becomes least-recently-used.
        assert_eq!(cache.get(&k1).unwrap().pixels[0], 1);

        cache.insert(k3, synthetic_tile(100, 3));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 200);
        assert!(cache.get(&k2).is_none());
        assert!(cache.get(&k1).is_some());
        assert!(cache.get(&k3).is_some());

        // Replacing k1 updates byte accounting cleanly.
        cache.insert(k1, synthetic_tile(120, 9));
        assert_eq!(cache.total_bytes(), 220);
        assert_eq!(cache.get(&k1).unwrap().pixels[0], 9);

        // Oversized tile > max_bytes is ignored without corrupting existing entries.
        cache.insert(sample_key(99), synthetic_tile(512, 7));
        assert_eq!(cache.len(), 2);
        assert_eq!(cache.total_bytes(), 220);

        // Trim down to 120 bytes evicts oldest (k3).
        cache.trim_to_bytes(120);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.total_bytes(), 120);
        assert!(cache.get(&k3).is_none());
        assert!(cache.get(&k1).is_some());

        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.total_bytes(), 0);
    }

    #[test]
    fn rgba_tile_cache_get_or_render_caches_rasterized_tile() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Android tablet tile test" }),
            ))
            .unwrap();
        let rev = session.snapshot().revision;
        let layout = session.ensure_layout().unwrap().clone();
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let mut paint_cache = PagePaintCache::default();
        paint_cache
            .ensure_painted(rev, &layout, session.package(), &fonts, &PaintOptions::default())
            .unwrap();
        let (page_list, hash) = paint_cache.page(0).unwrap();

        let key = TileKey {
            page_index: 0,
            content_hash: hash,
            scale_key_milli: 1000,
            col: 0,
            row: 0,
            clip_y_band_px: (0, 0),
        };
        let req = TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 128,
            height_px: 128,
        };
        let mut cache = RgbaTileCache::with_max_bytes(1024 * 1024);
        let first = cache.get_or_render(key, &page_list, &req, &fonts).unwrap();
        assert_eq!(first.pixels.len(), 128 * 128 * 4);
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.total_bytes(), 128 * 128 * 4);

        let second = cache.get_or_render(key, &page_list, &req, &fonts).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
    }

    #[test]
    fn paint_cache_repaints_when_markup_filter_or_active_comment_changes_at_same_revision() {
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
            visual_aids: VisualAidPaintConfig::default(),
            ..PaintOptions::default()
        };
        paint_cache
            .ensure_painted(rev, &layout_all, session.package(), &fonts, &opts_base)
            .unwrap();
        let hashes_base = paint_cache.page_hashes().to_vec();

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
    fn page_paint_cache_invalidates_on_visual_aid_toggles_and_spacing_changes() {
        let base = PaintOptions::default();
        let base_hash = hash_paint_options(&base);

        let with_grid = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_gridlines: true,
                ..VisualAidPaintConfig::default()
            },
            ..base.clone()
        };
        assert_ne!(hash_paint_options(&with_grid), base_hash);

        let with_spacing = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_gridlines: true,
                grid_spacing_pt: 24.0,
                ..VisualAidPaintConfig::default()
            },
            ..base.clone()
        };
        assert_ne!(
            hash_paint_options(&with_spacing),
            hash_paint_options(&with_grid)
        );

        let with_baseline = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_baseline_grid: true,
                baseline_step_pt: 16.0,
                ..VisualAidPaintConfig::default()
            },
            ..base.clone()
        };
        assert_ne!(hash_paint_options(&with_baseline), base_hash);

        let with_boundaries = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_text_boundaries: true,
                show_table_boundaries: true,
                show_break_labels: true,
                ..VisualAidPaintConfig::default()
            },
            ..base.clone()
        };
        assert_ne!(hash_paint_options(&with_boundaries), base_hash);

        let with_spotlight = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_style_spotlight: true,
                ..VisualAidPaintConfig::default()
            },
            ..base.clone()
        };
        assert_ne!(hash_paint_options(&with_spotlight), base_hash);
        assert_ne!(
            pack_visual_aids_flags(&with_spotlight.visual_aids),
            pack_visual_aids_flags(&VisualAidPaintConfig::default())
        );

        let with_lang_tags = PaintOptions {
            visual_aids: VisualAidPaintConfig {
                show_language_tags: true,
                ..VisualAidPaintConfig::default()
            },
            ..base
        };
        assert_ne!(hash_paint_options(&with_lang_tags), base_hash);
        assert_ne!(
            pack_visual_aids_flags(&with_lang_tags.visual_aids),
            pack_visual_aids_flags(&with_spotlight.visual_aids)
        );
    }

    #[test]
    fn hash_paint_options_differentiates_redaction_preview_and_marks() {
        let base = PaintOptions::default();
        let base_hash = hash_paint_options(&base);

        let with_preview = PaintOptions {
            redaction_preview_mode: true,
            ..base.clone()
        };
        assert_ne!(hash_paint_options(&with_preview), base_hash);

        let with_rect = PaintOptions {
            redaction_preview_mode: true,
            redaction_rects: vec![(
                0,
                kurbo::Rect::new(10.0, 10.0, 80.0, 24.0),
                rocx_contracts::RedactionStyle::Black,
            )],
            ..base
        };
        assert_ne!(hash_paint_options(&with_rect), base_hash);
        assert_ne!(
            hash_paint_options(&with_rect),
            hash_paint_options(&with_preview)
        );
    }

    #[test]
    fn paint_cache_invalidates_for_strict_mode_and_media_replacement() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let revision = session.store().revision();
        let layout = session.ensure_layout().unwrap().clone();
        let mut options = PaintOptions::default();
        let mut cache = PagePaintCache::default();
        for strict in [false, true, false] {
            options.strict_predecoded_media = strict;
            assert!(cache.sync_revision(revision, &layout, &options));
            assert!(cache.page(0).is_none());
            cache
                .ensure_pages_painted(&[0], &layout, session.package(), session.fonts(), &options)
                .unwrap();
            assert!(!cache.sync_revision(revision, &layout, &options));
        }
        for media in [Some(Arc::default()), Some(Arc::default()), None] {
            options.predecoded_media = media;
            assert!(cache.sync_revision(revision, &layout, &options));
            assert!(cache.page(0).is_none());
            cache
                .ensure_painted(
                    revision,
                    &layout,
                    session.package(),
                    session.fonts(),
                    &options,
                )
                .unwrap();
            assert!(!cache.sync_revision(revision, &layout, &options));
        }
        options.predecoded_media = Some(Arc::default());
        assert!(cache.sync_revision(revision, &layout, &options));
        let media = options.predecoded_media.as_mut().unwrap();
        assert_eq!(Arc::strong_count(media), 1);
        Arc::make_mut(media).clear();
        assert!(cache.sync_revision(revision, &layout, &options));
        cache.clear();
        assert_eq!(
            Arc::weak_count(options.predecoded_media.as_ref().unwrap()),
            0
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

        let mut cache = PagePaintCache::default();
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

        let k1 = PaintCacheKey::from_inputs(rev, &layout, &opts);
        let k2 = PaintCacheKey::from_inputs(
            rev,
            &layout,
            &PaintOptions {
                dark_canvas: true,
                ..opts
            },
        );
        assert_ne!(k1, k2);
    }
}
