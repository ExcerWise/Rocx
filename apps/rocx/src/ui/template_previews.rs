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
pub const MAX_CACHED_THUMBNAIL_FILES: usize = 128;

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
mod tests {
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::sync::Arc;

    use gpui_kit::RenderImage;
    use rocx_commands::PathSandbox;
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_store::{OoxmlNode, embedded_default_normal_dotx};

    use super::{
        MAX_CACHED_THUMBNAIL_FILES, MAX_TEMPLATE_PREVIEW_BYTES, MAX_TEMPLATE_PREVIEWS,
        TEMPLATE_THUMBNAIL_HEIGHT_PX, TEMPLATE_THUMBNAIL_WIDTH_PX, TemplatePreviewCache,
        TemplatePreviewEntry, TemplatePreviewKey, TemplateThumbnailRgba,
        probe_template_preview_key, read_cached_thumbnail_png,
        read_template_preview_bytes_sandboxed, render_document_first_page_rgba,
        render_template_first_page_rgba, template_thumbnail_into_render_image,
        write_cached_thumbnail_png,
    };

    fn make_test_render_image(seed: u8) -> Arc<RenderImage> {
        let pixels = vec![seed; 4 * 4 * 4];
        let buffer = image::RgbaImage::from_raw(4, 4, pixels).expect("valid rgba");
        Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
    }

    #[test]
    fn template_preview_rasterizes_normal_dotx_and_rejects_corrupt_bytes_safely() {
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let bytes = embedded_default_normal_dotx()
            .to_bytes()
            .expect("normal dotx bytes");

        let rgba = render_template_first_page_rgba(
            &bytes,
            &fonts,
            TEMPLATE_THUMBNAIL_WIDTH_PX,
            TEMPLATE_THUMBNAIL_HEIGHT_PX,
        )
        .expect("normal dotx rasterizes");

        assert_eq!(rgba.width_px, TEMPLATE_THUMBNAIL_WIDTH_PX);
        assert_eq!(rgba.height_px, TEMPLATE_THUMBNAIL_HEIGHT_PX);
        assert_eq!(
            rgba.pixels.len(),
            (TEMPLATE_THUMBNAIL_WIDTH_PX as usize) * (TEMPLATE_THUMBNAIL_HEIGHT_PX as usize) * 4
        );
        let distinct_pixels: BTreeSet<[u8; 4]> =
            rgba.pixels.as_chunks::<4>().0.iter().copied().collect();
        assert!(
            distinct_pixels.len() > 1,
            "thumbnail should contain non-uniform sheet pixels"
        );
        assert!(template_thumbnail_into_render_image(rgba).is_ok());

        assert!(
            render_template_first_page_rgba(b"", &fonts, 132, 170).is_err(),
            "empty bytes must return Err"
        );
        assert!(
            render_template_first_page_rgba(b"not-a-dotx-zip", &fonts, 132, 170).is_err(),
            "corrupt bytes must return Err"
        );
        let mut ole2_encrypted = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
        ole2_encrypted.resize(64, 0);
        assert!(
            render_template_first_page_rgba(&ole2_encrypted, &fonts, 132, 170).is_err(),
            "encrypted OLE2 container must return Err"
        );
        assert!(
            render_template_first_page_rgba(&bytes, &fonts, 0, 170).is_err(),
            "zero width must return Err"
        );

        let mut cache = TemplatePreviewCache::default();
        for i in 0..=MAX_TEMPLATE_PREVIEWS {
            let key =
                TemplatePreviewKey::new(PathBuf::from(format!("tpl-{i}.dotx")), i as u64, 100);
            cache.insert(
                key,
                TemplatePreviewEntry::Ready(make_test_render_image(i as u8)),
            );
        }
        assert_eq!(cache.len(), MAX_TEMPLATE_PREVIEWS);
        let evicted_key = TemplatePreviewKey::new(PathBuf::from("tpl-0.dotx"), 0, 100);
        assert!(!cache.contains(&evicted_key));
        assert_eq!(cache.take_pending_gpu_drops().len(), 1);

        let touch_key = TemplatePreviewKey::new(PathBuf::from("tpl-1.dotx"), 1, 100);
        assert!(cache.get_and_touch(&touch_key).is_some());
        let extra_key = TemplatePreviewKey::new(PathBuf::from("tpl-extra.dotx"), 99, 100);
        cache.insert(
            extra_key,
            TemplatePreviewEntry::Ready(make_test_render_image(99)),
        );
        assert!(
            cache.contains(&touch_key),
            "touched key must survive LRU eviction"
        );
        let second_evicted = TemplatePreviewKey::new(PathBuf::from("tpl-2.dotx"), 2, 100);
        assert!(!cache.contains(&second_evicted));
        assert_eq!(cache.take_pending_gpu_drops().len(), 1);

        cache.clear();
        assert!(cache.is_empty());
        assert_eq!(cache.take_pending_gpu_drops().len(), MAX_TEMPLATE_PREVIEWS);
    }

    #[test]
    fn template_preview_sandbox_rejects_outside_root_and_oversized_bytes() {
        let base =
            std::env::temp_dir().join(format!("rocx-tpl-preview-test-{}", std::process::id()));
        let allowed_dir = base.join("allowed");
        let outside_dir = base.join("outside");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&allowed_dir).expect("allowed dir");
        std::fs::create_dir_all(&outside_dir).expect("outside dir");

        let bytes = embedded_default_normal_dotx()
            .to_bytes()
            .expect("normal dotx bytes");
        let allowed_file = allowed_dir.join("Allowed.dotx");
        let outside_file = outside_dir.join("Outside.dotx");
        std::fs::write(&allowed_file, &bytes).expect("write allowed");
        std::fs::write(&outside_file, &bytes).expect("write outside");

        let sandbox = PathSandbox::confined(vec![allowed_dir.clone()], vec![]);
        assert!(probe_template_preview_key(&outside_file, &sandbox).is_err());
        assert!(read_template_preview_bytes_sandboxed(&outside_file, &sandbox).is_err());
        let probed = probe_template_preview_key(&allowed_file, &sandbox).expect("probe allowed");
        let (key, read_bytes) =
            read_template_preview_bytes_sandboxed(&allowed_file, &sandbox).expect("allowed read");
        assert_eq!(probed, key);
        assert_eq!(read_bytes, bytes);
        assert_eq!(key.byte_len, bytes.len() as u64);

        // Multi-page document template renders 1st page cleanly.
        let mut multi_pkg = embedded_default_normal_dotx();
        let mut session = rocx_commands::EditorSession::from_package(
            multi_pkg,
            None,
            rocx_commands::SessionConfig::default(),
        )
        .expect("session");
        for _ in 0..70 {
            let _ = session.execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.insertParagraph").expect("cmd"),
                serde_json::json!({}),
            ));
            let _ = session.execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.insertText").expect("cmd"),
                serde_json::json!({ "text": "Template line preview" }),
            ));
        }
        multi_pkg = session.package().clone();
        assert!(
            multi_pkg
                .main_part()
                .root
                .children
                .iter()
                .any(|n| matches!(n, OoxmlNode::Element(_)))
        );
        let multi_bytes = multi_pkg.to_bytes().expect("multi bytes");
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let multi_rgba =
            render_template_first_page_rgba(&multi_bytes, &fonts, 132, 170).expect("multi page");
        assert_eq!(multi_rgba.width_px, 132);
        assert_eq!(multi_rgba.height_px, 170);

        let oversized = vec![b'x'; MAX_TEMPLATE_PREVIEW_BYTES + 1];
        assert!(render_template_first_page_rgba(&oversized, &fonts, 132, 170).is_err());

        // Directory, missing file, UNC path, and sparse >32 MiB file must all fail safely.
        assert!(probe_template_preview_key(&allowed_dir, &sandbox).is_err());
        assert!(
            read_template_preview_bytes_sandboxed(&allowed_dir.join("missing.dotx"), &sandbox)
                .is_err()
        );
        let unc_path = PathBuf::from(r"\\evil-server\share\tpl.dotx");
        assert!(
            read_template_preview_bytes_sandboxed(&unc_path, &PathSandbox::unrestricted()).is_err()
        );
        let huge_file = allowed_dir.join("Huge.dotx");
        {
            let f = std::fs::File::create(&huge_file).expect("create huge");
            f.set_len((MAX_TEMPLATE_PREVIEW_BYTES as u64) + 1)
                .expect("set_len sparse");
        }
        assert!(probe_template_preview_key(&huge_file, &sandbox).is_err());
        assert!(read_template_preview_bytes_sandboxed(&huge_file, &sandbox).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn template_preview_cache_handles_zero_capacity_overwrites_failed_entries_and_landscape() {
        let mut zero_cache = TemplatePreviewCache::with_capacity(0);
        let k0 = TemplatePreviewKey::new(PathBuf::from("zero.dotx"), 1, 10);
        zero_cache.insert(
            k0.clone(),
            TemplatePreviewEntry::Ready(make_test_render_image(7)),
        );
        assert!(zero_cache.is_empty());
        assert_eq!(zero_cache.take_pending_gpu_drops().len(), 1);

        let mut cache = TemplatePreviewCache::default();
        let k_fail = TemplatePreviewKey::new(PathBuf::from("broken.dotx"), 1, 20);
        assert!(cache.mark_in_flight(k_fail.clone()));
        assert!(cache.is_in_flight(&k_fail));
        cache.clear_in_flight(&k_fail);
        assert!(!cache.is_in_flight(&k_fail));
        cache.insert(k_fail.clone(), TemplatePreviewEntry::Failed);
        assert!(matches!(
            cache.peek(&k_fail),
            Some(TemplatePreviewEntry::Failed)
        ));
        cache.insert(
            k_fail.clone(),
            TemplatePreviewEntry::Ready(make_test_render_image(1)),
        );
        assert!(cache.take_pending_gpu_drops().is_empty());
        cache.insert(
            k_fail.clone(),
            TemplatePreviewEntry::Ready(make_test_render_image(2)),
        );
        assert_eq!(cache.take_pending_gpu_drops().len(), 1);

        // Landscape page exercises mat background + aspect framing.
        let mut pkg = embedded_default_normal_dotx();
        let mut session = rocx_commands::EditorSession::from_package(
            pkg,
            None,
            rocx_commands::SessionConfig::default(),
        )
        .expect("session");
        rocx_commands::execute_slot(
            &mut session,
            "layout.orientation",
            Some(serde_json::json!("landscape")),
        )
        .expect("landscape");
        pkg = session.package().clone();
        let bytes = pkg.to_bytes().expect("landscape bytes");
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let rgba =
            render_template_first_page_rgba(&bytes, &fonts, 132, 170).expect("landscape rgba");
        assert_eq!(rgba.width_px, 132);
        assert_eq!(rgba.height_px, 170);
        let distinct: BTreeSet<[u8; 4]> = rgba.pixels.as_chunks::<4>().0.iter().copied().collect();
        assert!(
            distinct.len() >= 3,
            "landscape thumbnail must have paper, mat, and border"
        );
    }

    #[test]
    fn recent_thumbnail_disk_cache_invalidates_on_mtime_or_len_change() {
        let base = std::env::temp_dir().join(format!(
            "rocx-recent-thumb-cache-inv-{}",
            std::process::id()
        ));
        let cache_dir = base.join("cache").join("thumbnails");
        let _ = std::fs::remove_dir_all(&base);

        let pixel_count =
            (TEMPLATE_THUMBNAIL_WIDTH_PX as usize) * (TEMPLATE_THUMBNAIL_HEIGHT_PX as usize);
        let mut pixels = Vec::with_capacity(pixel_count * 4);
        for i in 0..pixel_count {
            pixels.extend_from_slice(&[(i % 251) as u8, 90, 210, 255]);
        }
        let thumb = TemplateThumbnailRgba {
            width_px: TEMPLATE_THUMBNAIL_WIDTH_PX,
            height_px: TEMPLATE_THUMBNAIL_HEIGHT_PX,
            pixels,
        };

        let doc_path = base.join("QuarterlyReport.docx");
        let key_v1 = TemplatePreviewKey::new(doc_path.clone(), 1_700_000_100, 4096);
        write_cached_thumbnail_png(&cache_dir, &key_v1, &thumb).expect("write cached png");

        let hit = read_cached_thumbnail_png(&cache_dir, &key_v1).expect("cache hit");
        assert_eq!(hit, thumb);

        let key_mtime_changed = TemplatePreviewKey::new(doc_path.clone(), 1_700_000_101, 4096);
        assert!(
            read_cached_thumbnail_png(&cache_dir, &key_mtime_changed).is_none(),
            "mtime change must invalidate cached thumbnail"
        );

        let key_len_changed = TemplatePreviewKey::new(doc_path.clone(), 1_700_000_100, 4097);
        assert!(
            read_cached_thumbnail_png(&cache_dir, &key_len_changed).is_none(),
            "byte length change must invalidate cached thumbnail"
        );

        // Bounded eviction keeps at most MAX_CACHED_THUMBNAIL_FILES PNGs on disk.
        for i in 0..=(MAX_CACHED_THUMBNAIL_FILES + 4) {
            let k = TemplatePreviewKey::new(
                base.join(format!("doc-{i}.docx")),
                1_700_000_200,
                i as u64,
            );
            write_cached_thumbnail_png(&cache_dir, &k, &thumb).expect("write eviction entry");
        }
        let png_count = std::fs::read_dir(&cache_dir)
            .expect("read cache dir")
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("png"))
            .count();
        assert!(
            png_count <= MAX_CACHED_THUMBNAIL_FILES,
            "cache count {png_count} exceeded {MAX_CACHED_THUMBNAIL_FILES}"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn cached_thumbnail_png_roundtrip_preserves_bgra_pixels() {
        let base =
            std::env::temp_dir().join(format!("rocx-recent-thumb-bgra-{}", std::process::id()));
        let cache_dir = base.join("thumbnails");
        let _ = std::fs::remove_dir_all(&base);

        let pixel_count =
            (TEMPLATE_THUMBNAIL_WIDTH_PX as usize) * (TEMPLATE_THUMBNAIL_HEIGHT_PX as usize);
        let mut pixels = Vec::with_capacity(pixel_count * 4);
        let mut expected_bgra = Vec::with_capacity(pixel_count * 4);
        for i in 0..pixel_count {
            let r = 0xD4_u8.wrapping_sub((i % 37) as u8);
            let g = 0x52_u8;
            let b = 0x1B_u8.wrapping_add((i % 29) as u8);
            let a = if i % 5 == 0 { 0x80 } else { 0xFF };
            pixels.extend_from_slice(&[r, g, b, a]);
            expected_bgra.extend_from_slice(&[b, g, r, a]);
        }
        let thumb = TemplateThumbnailRgba {
            width_px: TEMPLATE_THUMBNAIL_WIDTH_PX,
            height_px: TEMPLATE_THUMBNAIL_HEIGHT_PX,
            pixels,
        };

        let key = TemplatePreviewKey::new(base.join("ColorCheck.docx"), 1_700_000_500, 2048);
        write_cached_thumbnail_png(&cache_dir, &key, &thumb).expect("write png");
        let decoded = read_cached_thumbnail_png(&cache_dir, &key).expect("read png");
        assert_eq!(
            decoded, thumb,
            "RGBA round-trip must preserve exact channels"
        );

        let render_img = template_thumbnail_into_render_image(decoded).expect("into render image");
        let bgra_bytes = render_img.as_bytes(0).expect("render image frame 0 bytes");
        assert_eq!(
            bgra_bytes,
            expected_bgra.as_slice(),
            "GPUI RenderImage bytes must preserve BGRA order without R/B swap"
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn render_document_first_page_rgba_handles_docx_markdown_and_corrupt_bytes() {
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);

        let mut pkg = embedded_default_normal_dotx();
        let mut session = rocx_commands::EditorSession::from_package(
            pkg,
            None,
            rocx_commands::SessionConfig::default(),
        )
        .expect("session");
        let _ = session.execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").expect("cmd"),
            serde_json::json!({ "text": "Recent DOCX first page" }),
        ));
        pkg = session.package().clone();
        let docx_bytes = pkg.to_bytes().expect("docx bytes");
        let docx_thumb = render_document_first_page_rgba(
            std::path::Path::new("RecentDoc.docx"),
            &docx_bytes,
            &fonts,
            TEMPLATE_THUMBNAIL_WIDTH_PX,
            TEMPLATE_THUMBNAIL_HEIGHT_PX,
        )
        .expect("docx renders");
        assert_eq!(docx_thumb.width_px, TEMPLATE_THUMBNAIL_WIDTH_PX);
        assert_eq!(docx_thumb.height_px, TEMPLATE_THUMBNAIL_HEIGHT_PX);

        let md_bytes = b"# Quarterly Summary\n\nFirst page body text.\n";
        let md_thumb = render_document_first_page_rgba(
            std::path::Path::new("Notes.md"),
            md_bytes,
            &fonts,
            TEMPLATE_THUMBNAIL_WIDTH_PX,
            TEMPLATE_THUMBNAIL_HEIGHT_PX,
        )
        .expect("markdown renders");
        assert_eq!(md_thumb.width_px, TEMPLATE_THUMBNAIL_WIDTH_PX);
        assert_eq!(md_thumb.height_px, TEMPLATE_THUMBNAIL_HEIGHT_PX);
        let distinct_md: BTreeSet<[u8; 4]> =
            md_thumb.pixels.as_chunks::<4>().0.iter().copied().collect();
        assert!(
            distinct_md.len() > 1,
            "markdown preview must not be blank uniform"
        );

        assert!(
            render_document_first_page_rgba(
                std::path::Path::new("Corrupt.docx"),
                b"not-a-valid-zip",
                &fonts,
                TEMPLATE_THUMBNAIL_WIDTH_PX,
                TEMPLATE_THUMBNAIL_HEIGHT_PX,
            )
            .is_err(),
            "corrupt docx must return Err"
        );
        assert!(
            render_document_first_page_rgba(
                std::path::Path::new("Empty.md"),
                b"",
                &fonts,
                TEMPLATE_THUMBNAIL_WIDTH_PX,
                TEMPLATE_THUMBNAIL_HEIGHT_PX,
            )
            .is_err(),
            "empty document must return Err"
        );
        assert!(
            render_document_first_page_rgba(
                std::path::Path::new("Unknown.bin"),
                b"\x00\x01\x02\x03\xff\xfe",
                &fonts,
                TEMPLATE_THUMBNAIL_WIDTH_PX,
                TEMPLATE_THUMBNAIL_HEIGHT_PX,
            )
            .is_err(),
            "unsupported binary must return Err"
        );
    }

    #[test]
    fn recent_thumbnail_load_writes_disk_cache_under_fresh_key_when_bg_key_is_stale() {
        let base = std::env::temp_dir().join(format!(
            "rocx-recent-thumb-fresh-key-{}",
            std::process::id()
        ));
        let docs_dir = base.join("docs");
        let cache_dir = base.join("cache").join("thumbnails");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&docs_dir).expect("docs dir");

        let doc_path = docs_dir.join("ChangedDuringLoad.md");
        std::fs::write(
            &doc_path,
            "# Heading\n\nUpdated body before background read.\n",
        )
        .expect("write doc");

        let sandbox = PathSandbox::confined(vec![docs_dir], Vec::new());
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let expected_fresh_key =
            probe_template_preview_key(&doc_path, &sandbox).expect("probe fresh key");
        let stale_bg_key = TemplatePreviewKey::new(
            doc_path.clone(),
            expected_fresh_key.mtime_secs.saturating_sub(60),
            expected_fresh_key.byte_len.saturating_add(17),
        );
        assert_ne!(stale_bg_key, expected_fresh_key);

        let (returned_key, rendered) = super::load_or_render_recent_thumbnail(
            &doc_path,
            &stale_bg_key,
            &cache_dir,
            &sandbox,
            &fonts,
        )
        .expect("render and cache recent thumbnail");

        assert_eq!(returned_key, expected_fresh_key);
        assert_eq!(rendered.width_px, TEMPLATE_THUMBNAIL_WIDTH_PX);
        assert_eq!(rendered.height_px, TEMPLATE_THUMBNAIL_HEIGHT_PX);
        assert!(
            read_cached_thumbnail_png(&cache_dir, &stale_bg_key).is_none(),
            "stale bg_key must not receive the newly rendered thumbnail on disk"
        );
        let cached_under_fresh = read_cached_thumbnail_png(&cache_dir, &expected_fresh_key)
            .expect("thumbnail must be cached on disk under fresh_key");
        assert_eq!(cached_under_fresh, rendered);

        // Subsequent stale-key load still finds fresh_key's disk cache after reading metadata.
        let (reused_key, reused_thumb) = super::load_or_render_recent_thumbnail(
            &doc_path,
            &stale_bg_key,
            &cache_dir,
            &sandbox,
            &fonts,
        )
        .expect("reuse fresh_key disk cache");
        assert_eq!(reused_key, expected_fresh_key);
        assert_eq!(reused_thumb, rendered);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn template_preview_rasterizes_all_10_gallery_archetypes_across_scripts() {
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        for lang in ["en", "de", "ar", "ja", "hi", "ko"] {
            for id in rocx_store::GalleryTemplateId::ALL {
                let bytes = rocx_store::build_gallery_template_dotx_bytes(id, lang)
                    .expect("gallery template bytes");
                let rgba = render_template_first_page_rgba(
                    &bytes,
                    &fonts,
                    TEMPLATE_THUMBNAIL_WIDTH_PX,
                    TEMPLATE_THUMBNAIL_HEIGHT_PX,
                )
                .unwrap_or_else(|err| panic!("failed to rasterize `{lang}/{}`: {err}", id.slug()));
                assert_eq!(rgba.width_px, TEMPLATE_THUMBNAIL_WIDTH_PX);
                assert_eq!(rgba.height_px, TEMPLATE_THUMBNAIL_HEIGHT_PX);
                let distinct_pixels: BTreeSet<[u8; 4]> =
                    rgba.pixels.as_chunks::<4>().0.iter().copied().collect();
                assert!(
                    distinct_pixels.len() > 2,
                    "expected non-trivial rendered pixels for `{lang}/{}`",
                    id.slug()
                );
            }
        }
    }

    #[test]
    fn template_thumbnail_load_writes_and_reuses_disk_cache() {
        let base = std::env::temp_dir().join(format!(
            "rocx-tpl-thumb-disk-cache-{}",
            std::process::id()
        ));
        let tpl_dir = base.join("templates");
        let cache_dir = base.join("cache").join("thumbnails");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&tpl_dir).expect("tpl dir");

        let tpl_path = tpl_dir.join("Executive-Report.dotx");
        let bytes = rocx_store::build_gallery_template_dotx_bytes(
            rocx_store::GalleryTemplateId::ExecutiveReport,
            "en",
        )
        .expect("report bytes");
        std::fs::write(&tpl_path, &bytes).expect("write dotx");

        let sandbox = PathSandbox::confined(vec![tpl_dir], Vec::new());
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let key = probe_template_preview_key(&tpl_path, &sandbox).expect("probe key");

        let (k1, first) =
            super::load_or_render_template_thumbnail(&tpl_path, &key, &cache_dir, &sandbox, &fonts)
                .expect("render and cache template thumb");
        assert_eq!(k1, key);
        assert!(read_cached_thumbnail_png(&cache_dir, &key).is_some());

        let (k2, second) =
            super::load_or_render_template_thumbnail(&tpl_path, &key, &cache_dir, &sandbox, &fonts)
                .expect("load cached template thumb");
        assert_eq!(k2, key);
        assert_eq!(first, second);

        let _ = std::fs::remove_dir_all(&base);
    }
}
