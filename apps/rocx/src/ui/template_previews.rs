#![forbid(unsafe_code)]

//! Sandboxed, bounded `.dotx` first-page template thumbnail rasterizer and LRU GPU cache (`L7`).

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::{File, OpenOptions};
use std::io::{Cursor, ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::{RenderImage, Window};
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder as _, ImageFormat, ImageReader};
use rocx_commands::PathSandbox;
use rocx_contracts::{DocumentViewMode, MarkupViewMode, ResourceLimits};
use rocx_fonts::{BorrowedTextMeasurer, FontRegistry};
use rocx_io::{FormatRegistry, ImportOptions, TemplateOpenMode};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_paint_ir::paint_document_layout;
use rocx_paint_ir::painter::PaintOptions;
use rocx_render::{FontRegistryGlyphProvider, RgbaTile, TileRequest, rasterize_page_tile};
use rocx_store::OoxmlPackage;

use crate::limits::MAX_TILE_EDGE_PX;
use crate::tile_cache::rgba_tile_into_render_image;

/// Maximum resident template previews retained in [`TemplatePreviewCache`].
pub const MAX_TEMPLATE_PREVIEWS: usize = 32;

/// Maximum cached first-page PNG thumbnails retained on disk per profile.
pub const MAX_CACHED_THUMBNAIL_FILES: usize = 512;

/// Maximum PNG cache file byte length read or written (`2 MiB`).
const MAX_CACHED_THUMBNAIL_PNG_BYTES: usize = 2 * 1024 * 1024;

static THUMB_CACHE_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Target pixel width for cached document and template preview thumbnails (matches Large preview size).
pub const TEMPLATE_THUMBNAIL_WIDTH_PX: u32 = 198;

/// Target pixel height for cached document and template preview thumbnails (matches Large preview size).
pub const TEMPLATE_THUMBNAIL_HEIGHT_PX: u32 = 255;

/// Maximum `.dotx` archive byte length accepted for thumbnail previewing (`32 MiB`).
pub const MAX_TEMPLATE_PREVIEW_BYTES: usize = 32 * 1024 * 1024;

/// Deterministic cache key for a template thumbnail entry.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct TemplatePreviewKey {
    pub path: PathBuf,
    pub mtime_secs: u64,
    pub byte_len: u64,
}

impl TemplatePreviewKey {
    /// Constructs a template preview cache key.
    #[must_use]
    pub const fn new(path: PathBuf, mtime_secs: u64, byte_len: u64) -> Self {
        Self {
            path,
            mtime_secs,
            byte_len,
        }
    }
}

/// Straight RGBA8 pixel buffer rasterized from a template's first page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateThumbnailRgba {
    pub width_px: u32,
    pub height_px: u32,
    pub pixels: Vec<u8>,
}

/// Cached outcome for a template preview entry.
#[derive(Debug, Clone)]
pub enum TemplatePreviewEntry {
    Ready(Arc<RenderImage>),
    Failed,
}

/// Bounded LRU cache of Backstage template preview thumbnails (`<= MAX_TEMPLATE_PREVIEWS`).
#[derive(Debug)]
pub struct TemplatePreviewCache {
    max_entries: usize,
    entries: BTreeMap<TemplatePreviewKey, TemplatePreviewEntry>,
    lru: VecDeque<TemplatePreviewKey>,
    in_flight: BTreeSet<TemplatePreviewKey>,
    pending_texture_drops: Vec<Arc<RenderImage>>,
}

impl Default for TemplatePreviewCache {
    fn default() -> Self {
        Self::with_capacity(MAX_TEMPLATE_PREVIEWS)
    }
}

impl TemplatePreviewCache {
    /// Creates an empty cache retaining at most `max_entries` entries.
    #[must_use]
    pub fn with_capacity(max_entries: usize) -> Self {
        Self {
            max_entries,
            entries: BTreeMap::new(),
            lru: VecDeque::new(),
            in_flight: BTreeSet::new(),
            pending_texture_drops: Vec::new(),
        }
    }

    /// Number of currently cached entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the cache holds no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns `true` when `key` is resident in the cache.
    #[must_use]
    pub fn contains(&self, key: &TemplatePreviewKey) -> bool {
        self.entries.contains_key(key)
    }

    /// Returns a cloned cached entry without mutating LRU recency.
    #[must_use]
    pub fn peek(&self, key: &TemplatePreviewKey) -> Option<TemplatePreviewEntry> {
        self.entries.get(key).cloned()
    }

    /// Returns a cloned cached entry and promotes `key` to most-recently-used.
    pub fn get_and_touch(&mut self, key: &TemplatePreviewKey) -> Option<TemplatePreviewEntry> {
        let entry = self.entries.get(key)?.clone();
        self.touch_lru_key(key);
        Some(entry)
    }

    /// Marks `key` as actively generating in the background; returns `false` if already in-flight.
    pub fn mark_in_flight(&mut self, key: TemplatePreviewKey) -> bool {
        self.in_flight.insert(key)
    }

    /// Clears `key` from the in-flight set.
    pub fn clear_in_flight(&mut self, key: &TemplatePreviewKey) {
        self.in_flight.remove(key);
    }

    /// Returns `true` when `key` is actively generating in the background.
    #[must_use]
    pub fn is_in_flight(&self, key: &TemplatePreviewKey) -> bool {
        self.in_flight.contains(key)
    }

    /// Inserts a ready or failed entry, evicting LRU entries past `max_entries`.
    pub fn insert(&mut self, key: TemplatePreviewKey, entry: TemplatePreviewEntry) {
        self.in_flight.remove(&key);
        if let Some(prev) = self.entries.remove(&key) {
            self.lru.retain(|k| k != &key);
            if let TemplatePreviewEntry::Ready(img) = prev {
                self.pending_texture_drops.push(img);
            }
        }
        if self.max_entries == 0 {
            if let TemplatePreviewEntry::Ready(img) = entry {
                self.pending_texture_drops.push(img);
            }
            return;
        }
        while self.entries.len() >= self.max_entries {
            let Some(oldest) = self.lru.pop_front() else {
                break;
            };
            if let Some(TemplatePreviewEntry::Ready(evicted)) = self.entries.remove(&oldest) {
                self.pending_texture_drops.push(evicted);
            }
        }
        self.lru.push_back(key.clone());
        self.entries.insert(key, entry);
    }

    /// Clears all cached entries and queues resident GPU images for release.
    pub fn clear(&mut self) {
        self.in_flight.clear();
        self.lru.clear();
        let entries = std::mem::take(&mut self.entries);
        for (_, entry) in entries {
            if let TemplatePreviewEntry::Ready(img) = entry {
                self.pending_texture_drops.push(img);
            }
        }
    }

    /// Re-keys a resident entry from `old_key` to `new_key` without dropping its GPU texture.
    pub fn rename_key(&mut self, old_key: &TemplatePreviewKey, new_key: TemplatePreviewKey) {
        if old_key == &new_key {
            return;
        }
        let Some(entry) = self.entries.remove(old_key) else {
            return;
        };
        self.lru.retain(|k| k != old_key && k != &new_key);
        if let Some(TemplatePreviewEntry::Ready(prev)) = self.entries.remove(&new_key) {
            self.pending_texture_drops.push(prev);
        }
        self.lru.push_back(new_key.clone());
        self.entries.insert(new_key, entry);
    }

    /// Removes and returns queued evicted `RenderImage` handles for GPU release.
    #[must_use]
    pub fn take_pending_gpu_drops(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.pending_texture_drops)
    }

    /// Drops all queued evicted/stale thumbnail textures through `window.drop_image(...)`.
    pub fn drain_gpu_drops(&mut self, window: &mut Window) {
        for img in self.take_pending_gpu_drops() {
            let _ = window.drop_image(img);
        }
    }

    fn touch_lru_key(&mut self, key: &TemplatePreviewKey) {
        if self.lru.back() == Some(key) {
            return;
        }
        self.lru.retain(|k| k != key);
        self.lru.push_back(key.clone());
    }
}

fn reject_raw_symlink(path: &Path) -> Result<(), String> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(format!(
            "symbolic links are not permitted for template preview `{}`",
            path.display()
        ));
    }
    Ok(())
}

fn validate_regular_bounded_file(raw_path: &Path, resolved: &Path) -> Result<(u64, u64), String> {
    let meta = std::fs::symlink_metadata(resolved).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "symbolic links are not permitted for template preview `{}`",
            raw_path.display()
        ));
    }
    if !meta.is_file() {
        return Err(format!(
            "template preview target `{}` is not a regular file",
            raw_path.display()
        ));
    }
    let byte_len = meta.len();
    if byte_len > MAX_TEMPLATE_PREVIEW_BYTES as u64 {
        return Err(format!(
            "template `{}` exceeds {MAX_TEMPLATE_PREVIEW_BYTES} byte preview cap",
            raw_path.display()
        ));
    }
    let mtime_secs = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Ok((mtime_secs, byte_len))
}

/// Probes `(mtime_secs, byte_len)` for `path` subject to `sandbox` and symlink checks.
pub fn probe_template_preview_key(
    path: &Path,
    sandbox: &PathSandbox,
) -> Result<TemplatePreviewKey, String> {
    reject_raw_symlink(path)?;
    let resolved = sandbox.resolve_read_path(path).map_err(|e| e.to_string())?;
    let (mtime_secs, byte_len) = validate_regular_bounded_file(path, &resolved)?;
    Ok(TemplatePreviewKey::new(
        path.to_path_buf(),
        mtime_secs,
        byte_len,
    ))
}

/// Reads `.dotx` bytes for `path` enforcing `sandbox`, symlink rejection, and the `32 MiB` byte cap.
pub fn read_template_preview_bytes_sandboxed(
    path: &Path,
    sandbox: &PathSandbox,
) -> Result<(TemplatePreviewKey, Vec<u8>), String> {
    reject_raw_symlink(path)?;
    let resolved = sandbox.resolve_read_path(path).map_err(|e| e.to_string())?;
    let (mtime_secs, byte_len) = validate_regular_bounded_file(path, &resolved)?;

    let file = File::open(&resolved).map_err(|e| e.to_string())?;
    let cap_hint = usize::try_from(byte_len)
        .unwrap_or(0)
        .min(MAX_TEMPLATE_PREVIEW_BYTES);
    let mut bytes = Vec::with_capacity(cap_hint);
    let read_limit =
        u64::try_from(MAX_TEMPLATE_PREVIEW_BYTES.saturating_add(1)).unwrap_or(u64::MAX);
    file.take(read_limit)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() > MAX_TEMPLATE_PREVIEW_BYTES {
        return Err(format!(
            "template `{}` exceeds {MAX_TEMPLATE_PREVIEW_BYTES} byte preview cap",
            path.display()
        ));
    }
    let key = TemplatePreviewKey::new(path.to_path_buf(), mtime_secs, byte_len);
    Ok((key, bytes))
}

fn validate_thumbnail_inputs(
    bytes: &[u8],
    target_w_px: u32,
    target_h_px: u32,
) -> Result<ResourceLimits, String> {
    if target_w_px == 0
        || target_h_px == 0
        || target_w_px > MAX_TILE_EDGE_PX
        || target_h_px > MAX_TILE_EDGE_PX
    {
        return Err(format!(
            "invalid template thumbnail dimensions {target_w_px}x{target_h_px}"
        ));
    }
    if bytes.is_empty() {
        return Err("empty template archive".to_owned());
    }
    if bytes.len() > MAX_TEMPLATE_PREVIEW_BYTES {
        return Err(format!(
            "template archive exceeds {MAX_TEMPLATE_PREVIEW_BYTES} byte cap"
        ));
    }

    let mut limits = ResourceLimits::DEFAULT;
    limits.max_package_bytes = limits.max_package_bytes.min(MAX_TEMPLATE_PREVIEW_BYTES);
    Ok(limits)
}

fn render_package_first_page_rgba(
    pkg: &OoxmlPackage,
    fonts: &FontRegistry,
    target_w_px: u32,
    target_h_px: u32,
) -> Result<TemplateThumbnailRgba, String> {
    let measurer = BorrowedTextMeasurer::new(fonts);
    let layout_opts = LayoutOptions {
        view_mode: DocumentViewMode::PrintLayout,
        markup_mode: MarkupViewMode::NoMarkup,
        ..LayoutOptions::default()
    };
    let mut layout =
        layout_document_full(pkg, &measurer, None, &layout_opts).map_err(|e| e.to_string())?;
    if layout.pages.is_empty() {
        return Err("template contains no laid-out pages".to_owned());
    }
    if layout.pages.len() > 1 {
        layout.pages = Arc::from(&layout.pages[..1]);
    }

    let paint_opts = PaintOptions {
        include_proofing_squiggles: false,
        include_selection_highlights: Vec::new(),
        show_formatting_marks: false,
        ..PaintOptions::default()
    };
    let painted =
        paint_document_layout(&layout, pkg, fonts, &paint_opts).map_err(|e| e.to_string())?;
    let first_page = painted
        .first()
        .ok_or_else(|| "missing painted first page".to_owned())?;
    if !first_page.width_pt.is_finite()
        || !first_page.height_pt.is_finite()
        || first_page.width_pt <= 0.0
        || first_page.height_pt <= 0.0
    {
        return Err("invalid page dimensions in template".to_owned());
    }

    let scale_x = f64::from(target_w_px) / first_page.width_pt;
    let scale_y = f64::from(target_h_px) / first_page.height_pt;
    let scale = scale_x
        .min(scale_y)
        .clamp(0.02, rocx_render::MAX_SCALE_FACTOR);
    let req = TileRequest {
        scale_factor: scale,
        origin_px: (0, 0),
        width_px: target_w_px,
        height_px: target_h_px,
    };
    let mut tile = rasterize_page_tile(first_page, &req, &FontRegistryGlyphProvider(fonts))
        .map_err(|e| e.to_string())?;

    let sheet_w = ((first_page.width_pt * scale).round() as u32).clamp(1, target_w_px);
    let sheet_h = ((first_page.height_pt * scale).round() as u32).clamp(1, target_h_px);
    frame_thumbnail_sheet(&mut tile.pixels, target_w_px, target_h_px, sheet_w, sheet_h);

    Ok(TemplateThumbnailRgba {
        width_px: tile.width_px,
        height_px: tile.height_px,
        pixels: tile.pixels,
    })
}

/// Renders the first page of a `.dotx` package in `PrintLayout` into straight RGBA8 pixels.
pub fn render_template_first_page_rgba(
    bytes: &[u8],
    fonts: &FontRegistry,
    target_w_px: u32,
    target_h_px: u32,
) -> Result<TemplateThumbnailRgba, String> {
    let limits = validate_thumbnail_inputs(bytes, target_w_px, target_h_px)?;
    let (pkg, _) = OoxmlPackage::from_bytes(bytes, &limits).map_err(|e| e.to_string())?;
    render_package_first_page_rgba(&pkg, fonts, target_w_px, target_h_px)
}

/// Renders the first page of a `.docx`, `.dotx`, or supported imported document into straight RGBA8 pixels.
pub(crate) fn render_document_first_page_rgba(
    path: &Path,
    bytes: &[u8],
    fonts: &FontRegistry,
    target_w_px: u32,
    target_h_px: u32,
) -> Result<TemplateThumbnailRgba, String> {
    let limits = validate_thumbnail_inputs(bytes, target_w_px, target_h_px)?;
    let ext = path.extension().and_then(|s| s.to_str());
    if ext.is_some_and(|e| e.eq_ignore_ascii_case("docx") || e.eq_ignore_ascii_case("dotx")) {
        let (pkg, _) = OoxmlPackage::from_bytes(bytes, &limits).map_err(|e| e.to_string())?;
        return render_package_first_page_rgba(&pkg, fonts, target_w_px, target_h_px);
    }

    let registry = FormatRegistry::with_builtin_codecs();
    let opts = ImportOptions {
        limits,
        template_open_mode: TemplateOpenMode::EditTemplate,
        ..ImportOptions::default()
    };
    let imported = registry
        .import_with_auto_detect(bytes, ext, None, &opts)
        .map_err(|e| e.to_string())?;
    render_package_first_page_rgba(&imported.package, fonts, target_w_px, target_h_px)
}

fn fnv1a_128_mix(mut hash: u128, bytes: &[u8]) -> u128 {
    const FNV1A_128_PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    for &b in bytes {
        hash ^= u128::from(b);
        hash = hash.wrapping_mul(FNV1A_128_PRIME);
    }
    hash
}

fn thumbnail_cache_filename(key: &TemplatePreviewKey, width_px: u32, height_px: u32) -> String {
    const FNV1A_128_OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    let resolved_path = std::fs::canonicalize(&key.path).unwrap_or_else(|_| key.path.clone());
    let path_lossy = resolved_path.to_string_lossy();

    let mut hash = FNV1A_128_OFFSET;
    hash = fnv1a_128_mix(hash, path_lossy.as_bytes());
    hash = fnv1a_128_mix(hash, &[0xff]);
    hash = fnv1a_128_mix(hash, &key.mtime_secs.to_le_bytes());
    hash = fnv1a_128_mix(hash, &key.byte_len.to_le_bytes());
    hash = fnv1a_128_mix(hash, &width_px.to_le_bytes());
    hash = fnv1a_128_mix(hash, &height_px.to_le_bytes());
    format!("{hash:032x}_{width_px}x{height_px}.png")
}

fn ensure_cache_dir_no_symlink(cache_dir: &Path) -> Result<(), String> {
    if let Some(parent) = cache_dir.parent()
        && !parent.as_os_str().is_empty()
    {
        reject_raw_symlink(parent)?;
    }
    reject_raw_symlink(cache_dir)?;
    std::fs::create_dir_all(cache_dir).map_err(|e| e.to_string())?;
    reject_raw_symlink(cache_dir)?;
    let meta = std::fs::symlink_metadata(cache_dir).map_err(|e| e.to_string())?;
    if !meta.is_dir() {
        return Err(format!(
            "thumbnail cache path `{}` is not a directory",
            cache_dir.display()
        ));
    }
    Ok(())
}

/// Reads a cached first-page thumbnail PNG from `cache_dir` when present, non-symlink, and dimension-valid.
pub(crate) fn read_cached_thumbnail_png(
    cache_dir: &Path,
    key: &TemplatePreviewKey,
) -> Option<TemplateThumbnailRgba> {
    reject_raw_symlink(cache_dir).ok()?;
    let dir_meta = std::fs::symlink_metadata(cache_dir).ok()?;
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return None;
    }

    let file_path = cache_dir.join(thumbnail_cache_filename(
        key,
        TEMPLATE_THUMBNAIL_WIDTH_PX,
        TEMPLATE_THUMBNAIL_HEIGHT_PX,
    ));
    let meta = std::fs::symlink_metadata(&file_path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let byte_len = meta.len();
    if byte_len == 0 || byte_len > MAX_CACHED_THUMBNAIL_PNG_BYTES as u64 {
        return None;
    }

    let file = File::open(&file_path).ok()?;
    let cap_hint = usize::try_from(byte_len)
        .unwrap_or(0)
        .min(MAX_CACHED_THUMBNAIL_PNG_BYTES);
    let mut bytes = Vec::with_capacity(cap_hint);
    let read_limit =
        u64::try_from(MAX_CACHED_THUMBNAIL_PNG_BYTES.saturating_add(1)).unwrap_or(u64::MAX);
    file.take(read_limit).read_to_end(&mut bytes).ok()?;
    if bytes.is_empty() || bytes.len() > MAX_CACHED_THUMBNAIL_PNG_BYTES {
        return None;
    }

    let (w, h) = ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Png)
        .into_dimensions()
        .ok()?;
    if w != TEMPLATE_THUMBNAIL_WIDTH_PX || h != TEMPLATE_THUMBNAIL_HEIGHT_PX {
        return None;
    }

    let rgba = ImageReader::with_format(Cursor::new(&bytes), ImageFormat::Png)
        .decode()
        .ok()?
        .into_rgba8();
    if rgba.width() != TEMPLATE_THUMBNAIL_WIDTH_PX || rgba.height() != TEMPLATE_THUMBNAIL_HEIGHT_PX
    {
        return None;
    }

    Some(TemplateThumbnailRgba {
        width_px: TEMPLATE_THUMBNAIL_WIDTH_PX,
        height_px: TEMPLATE_THUMBNAIL_HEIGHT_PX,
        pixels: rgba.into_raw(),
    })
}

/// Loads a cached `.dotx` template PNG thumbnail or reads, renders, and caches it under its fresh file key.
pub(crate) fn load_or_render_template_thumbnail(
    path: &Path,
    bg_key: &TemplatePreviewKey,
    cache_dir: &Path,
    sandbox: &PathSandbox,
    fonts: &FontRegistry,
) -> Result<(TemplatePreviewKey, TemplateThumbnailRgba), String> {
    if let Some(cached) = read_cached_thumbnail_png(cache_dir, bg_key) {
        return Ok((bg_key.clone(), cached));
    }
    let (fresh_key, bytes) = read_template_preview_bytes_sandboxed(path, sandbox)?;
    if fresh_key != *bg_key
        && let Some(cached) = read_cached_thumbnail_png(cache_dir, &fresh_key)
    {
        return Ok((fresh_key, cached));
    }
    let rendered = render_template_first_page_rgba(
        &bytes,
        fonts,
        TEMPLATE_THUMBNAIL_WIDTH_PX,
        TEMPLATE_THUMBNAIL_HEIGHT_PX,
    )?;
    let _ = write_cached_thumbnail_png(cache_dir, &fresh_key, &rendered);
    Ok((fresh_key, rendered))
}

/// Loads a cached recent-document PNG thumbnail or reads, renders, and caches it under its fresh file key.
pub(crate) fn load_or_render_recent_thumbnail(
    path: &Path,
    bg_key: &TemplatePreviewKey,
    cache_dir: &Path,
    sandbox: &PathSandbox,
    fonts: &FontRegistry,
) -> Result<(TemplatePreviewKey, TemplateThumbnailRgba), String> {
    if let Some(cached) = read_cached_thumbnail_png(cache_dir, bg_key) {
        return Ok((bg_key.clone(), cached));
    }
    let (fresh_key, bytes) = read_template_preview_bytes_sandboxed(path, sandbox)?;
    if fresh_key != *bg_key
        && let Some(cached) = read_cached_thumbnail_png(cache_dir, &fresh_key)
    {
        return Ok((fresh_key, cached));
    }
    let rendered = render_document_first_page_rgba(
        path,
        &bytes,
        fonts,
        TEMPLATE_THUMBNAIL_WIDTH_PX,
        TEMPLATE_THUMBNAIL_HEIGHT_PX,
    )?;
    let _ = write_cached_thumbnail_png(cache_dir, &fresh_key, &rendered);
    Ok((fresh_key, rendered))
}

/// Atomically writes a straight-RGBA8 thumbnail PNG into `cache_dir` and evicts oldest entries past the cap.
pub(crate) fn write_cached_thumbnail_png(
    cache_dir: &Path,
    key: &TemplatePreviewKey,
    thumb: &TemplateThumbnailRgba,
) -> Result<(), String> {
    if thumb.width_px != TEMPLATE_THUMBNAIL_WIDTH_PX
        || thumb.height_px != TEMPLATE_THUMBNAIL_HEIGHT_PX
    {
        return Err(format!(
            "unexpected thumbnail cache dimensions {}x{}",
            thumb.width_px, thumb.height_px
        ));
    }
    let expected_len = (thumb.width_px as usize)
        .saturating_mul(thumb.height_px as usize)
        .saturating_mul(4);
    if thumb.pixels.len() != expected_len {
        return Err(format!(
            "thumbnail pixel buffer length {} does not match {expected_len}",
            thumb.pixels.len()
        ));
    }

    ensure_cache_dir_no_symlink(cache_dir)?;

    let mut png_bytes = Vec::new();
    PngEncoder::new(&mut png_bytes)
        .write_image(
            &thumb.pixels,
            thumb.width_px,
            thumb.height_px,
            ExtendedColorType::Rgba8,
        )
        .map_err(|e| format!("PNG encode failed: {e}"))?;
    if png_bytes.len() > MAX_CACHED_THUMBNAIL_PNG_BYTES {
        return Err(format!(
            "encoded thumbnail PNG {} bytes exceeds {MAX_CACHED_THUMBNAIL_PNG_BYTES}",
            png_bytes.len()
        ));
    }

    let target_path = cache_dir.join(thumbnail_cache_filename(
        key,
        thumb.width_px,
        thumb.height_px,
    ));
    reject_raw_symlink(&target_path)?;

    let tmp_path = loop {
        let seq = THUMB_CACHE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = cache_dir.join(format!(".thumb.{}.{}.tmp", std::process::id(), seq));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                if let Err(err) = file.write_all(&png_bytes).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = std::fs::remove_file(&candidate);
                    return Err(err.to_string());
                }
                break candidate;
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.to_string()),
        }
    };
    if let Err(err) = std::fs::rename(&tmp_path, &target_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err.to_string());
    }

    evict_oldest_cached_thumbnails(cache_dir, &target_path);
    Ok(())
}

fn evict_oldest_cached_thumbnails(cache_dir: &Path, keep_path: &Path) {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };
    let mut total_pngs: usize = 0;
    let mut evictable: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("png") {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        total_pngs += 1;
        if path != keep_path {
            let modified = meta.modified().unwrap_or(UNIX_EPOCH);
            evictable.push((modified, path));
        }
    }
    if total_pngs <= MAX_CACHED_THUMBNAIL_FILES {
        return;
    }
    let excess = total_pngs - MAX_CACHED_THUMBNAIL_FILES;
    evictable.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (_, path) in evictable.into_iter().take(excess) {
        let _ = std::fs::remove_file(path);
    }
}

fn set_pixel(pixels: &mut [u8], stride_w: u32, x: u32, y: u32, rgba: [u8; 4]) {
    let idx = ((y as usize) * (stride_w as usize) + (x as usize)) * 4;
    if let Some(slice) = pixels.get_mut(idx..idx + 4) {
        slice.copy_from_slice(&rgba);
    }
}

fn frame_thumbnail_sheet(
    pixels: &mut [u8],
    width_px: u32,
    height_px: u32,
    sheet_w: u32,
    sheet_h: u32,
) {
    const MAT_BG: [u8; 4] = [241, 245, 249, 255];
    const BORDER_RGBA: [u8; 4] = [203, 213, 225, 255];

    if sheet_w < width_px || sheet_h < height_px {
        for y in 0..height_px {
            for x in 0..width_px {
                if x >= sheet_w || y >= sheet_h {
                    set_pixel(pixels, width_px, x, y, MAT_BG);
                }
            }
        }
    }

    let max_x = sheet_w.saturating_sub(1);
    let max_y = sheet_h.saturating_sub(1);
    for x in 0..sheet_w {
        set_pixel(pixels, width_px, x, 0, BORDER_RGBA);
        set_pixel(pixels, width_px, x, max_y, BORDER_RGBA);
    }
    for y in 0..sheet_h {
        set_pixel(pixels, width_px, 0, y, BORDER_RGBA);
        set_pixel(pixels, width_px, max_x, y, BORDER_RGBA);
    }
}

/// Converts [`TemplateThumbnailRgba`] into a GPUI [`RenderImage`] (BGRA8).
pub fn template_thumbnail_into_render_image(
    thumb: TemplateThumbnailRgba,
) -> Result<Arc<RenderImage>, String> {
    let tile = RgbaTile {
        width_px: thumb.width_px,
        height_px: thumb.height_px,
        pixels: thumb.pixels,
    };
    rgba_tile_into_render_image(tile).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
