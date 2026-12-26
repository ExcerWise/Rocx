#![forbid(unsafe_code)]

//! Embedded SVG brand assets, cached full-color `RenderImage` rasterization, and OS icon codecs.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock};

use gpui_kit::assets::{AllAssets as KitAssets, IconName};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    App, AssetSource, DevicePixels, RenderImage, Result as GpuiResult, SharedString, Size,
    SvgRenderer, SvgSize,
};
use image::ImageEncoder as _;
use image::codecs::png::PngEncoder;

/// Embedded light-mode wordmark logo (`docs/assets/basic-logo.svg`).
pub const BASIC_LOGO_SVG: &[u8] = include_bytes!("../../../docs/assets/basic-logo.svg");

/// Embedded dark-mode wordmark logo (`docs/assets/darkmode-basic-logo.svg`).
pub const DARKMODE_BASIC_LOGO_SVG: &[u8] =
    include_bytes!("../../../docs/assets/darkmode-basic-logo.svg");

/// Embedded square `Rocx` mark (`docs/assets/icon.svg`).
pub const ICON_SVG: &[u8] = include_bytes!("../../../docs/assets/icon.svg");

/// Asset path for the embedded light-mode `Rocx` wordmark logo.
pub const BASIC_LOGO_ASSET_PATH: &str = "rocx/basic-logo.svg";

/// Asset path for the embedded dark-mode `Rocx` wordmark logo.
pub const DARKMODE_BASIC_LOGO_ASSET_PATH: &str = "rocx/darkmode-basic-logo.svg";

/// Asset path for the embedded `Rocx` icon mark.
pub const ICON_ASSET_PATH: &str = "rocx/icon.svg";

const MAX_RASTER_EDGE_PX: u32 = 8192;
const MAX_BRAND_CACHE_ENTRIES: usize = 32;
const LOGO_VIEWBOX_WIDTH: u32 = 800;
const LOGO_VIEWBOX_HEIGHT: u32 = 320;
const ICO_SIZES_PX: [u32; 6] = [16, 32, 48, 64, 128, 256];

type LogoCacheMap = BTreeMap<(bool, u32, u32), Arc<RenderImage>>;
type IconCacheMap = BTreeMap<u32, Arc<RenderImage>>;

static LOGO_CACHE: OnceLock<Mutex<LogoCacheMap>> = OnceLock::new();
static ICON_CACHE: OnceLock<Mutex<IconCacheMap>> = OnceLock::new();

/// Error returned while rasterizing brand SVGs or encoding `.ico` / `.icns` containers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrandingError {
    message: String,
}

impl BrandingError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for BrandingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for BrandingError {}

/// Prefix for bundled Lucide icons rewritten to `1.5px` stroke width.
pub const LUCIDE_15PX_PREFIX: &str = "rocx/lucide-1.5/";

/// Returns the `RocxAssets` path for `icon` rendered at `1.5px` Lucide stroke width.
#[must_use]
pub fn lucide_icon_15px_path(icon: IconName) -> SharedString {
    let kit_path = icon.path();
    let suffix = kit_path
        .as_ref()
        .strip_prefix("icons/")
        .unwrap_or(kit_path.as_ref());
    SharedString::from(format!("{LUCIDE_15PX_PREFIX}{suffix}"))
}

fn load_lucide_15px_svg(rest: &str) -> GpuiResult<Option<Cow<'static, [u8]>>> {
    if rest.is_empty() || rest.contains("..") || rest.contains('\\') || !rest.ends_with(".svg") {
        return Ok(None);
    }
    let kit_path = format!("icons/{rest}");
    let Some(raw) = KitAssets.load(&kit_path)? else {
        return Ok(None);
    };
    let Ok(svg) = std::str::from_utf8(&raw) else {
        return Ok(Some(raw));
    };
    let rewritten = svg.replace("stroke-width=\"2\"", "stroke-width=\"1.5\"");
    Ok(Some(Cow::Owned(rewritten.into_bytes())))
}

fn has_filter_def(svg: &str, id: &str) -> bool {
    !id.is_empty()
        && svg.contains("<filter")
        && (svg.contains(&format!("id=\"{id}\"")) || svg.contains(&format!("id='{id}'")))
}

fn sanitize_brand_svg(svg_bytes: &[u8]) -> Cow<'_, [u8]> {
    const ATTR_PREFIX: &str = "filter=\"url(#";
    let Ok(svg) = std::str::from_utf8(svg_bytes) else {
        return Cow::Borrowed(svg_bytes);
    };
    if !svg.contains(ATTR_PREFIX) {
        return Cow::Borrowed(svg_bytes);
    }

    let mut out = String::with_capacity(svg.len());
    let mut cursor = 0usize;
    let mut changed = false;
    while let Some(rel_start) = svg[cursor..].find(ATTR_PREFIX) {
        let attr_start = cursor + rel_start;
        let id_start = attr_start + ATTR_PREFIX.len();
        let Some(rel_end) = svg[id_start..].find(")\"") else {
            break;
        };
        let id = &svg[id_start..id_start + rel_end];
        let attr_end = id_start + rel_end + 2;
        if has_filter_def(svg, id) {
            out.push_str(&svg[cursor..attr_end]);
        } else {
            out.push_str(&svg[cursor..attr_start]);
            changed = true;
        }
        cursor = attr_end;
    }

    if !changed {
        return Cow::Borrowed(svg_bytes);
    }
    out.push_str(&svg[cursor..]);
    Cow::Owned(out.into_bytes())
}

/// Composite GPUI asset source serving `rocx/*` brand SVGs and delegating UI icons to `gpui_kit`.
#[derive(Debug, Clone, Copy, Default)]
pub struct RocxAssets;

impl AssetSource for RocxAssets {
    fn load(&self, path: &str) -> GpuiResult<Option<Cow<'static, [u8]>>> {
        if let Some(rest) = path.strip_prefix(LUCIDE_15PX_PREFIX) {
            return load_lucide_15px_svg(rest);
        }
        match path {
            BASIC_LOGO_ASSET_PATH => Ok(Some(sanitize_brand_svg(BASIC_LOGO_SVG))),
            DARKMODE_BASIC_LOGO_ASSET_PATH => Ok(Some(sanitize_brand_svg(DARKMODE_BASIC_LOGO_SVG))),
            ICON_ASSET_PATH => Ok(Some(sanitize_brand_svg(ICON_SVG))),
            _ => KitAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> GpuiResult<Vec<SharedString>> {
        let mut entries = KitAssets.list(path)?;
        for asset in [
            BASIC_LOGO_ASSET_PATH,
            DARKMODE_BASIC_LOGO_ASSET_PATH,
            ICON_ASSET_PATH,
        ] {
            if asset.starts_with(path) {
                entries.push(SharedString::from(asset));
            }
        }
        Ok(entries)
    }
}

/// Returns `true` when the active GPUI theme is dark mode.
#[must_use]
pub fn should_use_dark_branding(cx: &App) -> bool {
    cx.theme().is_dark()
}

fn fit_aspect_size(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> Option<(i32, i32)> {
    if src_w == 0 || src_h == 0 || max_w == 0 || max_h == 0 {
        return None;
    }
    let clamped_w = max_w.min(MAX_RASTER_EDGE_PX);
    let clamped_h = max_h.min(MAX_RASTER_EDGE_PX);
    let scale =
        (f64::from(clamped_w) / f64::from(src_w)).min(f64::from(clamped_h) / f64::from(src_h));
    let fit_w = (f64::from(src_w) * scale)
        .round()
        .clamp(1.0, f64::from(MAX_RASTER_EDGE_PX)) as i32;
    let fit_h = (f64::from(src_h) * scale)
        .round()
        .clamp(1.0, f64::from(MAX_RASTER_EDGE_PX)) as i32;
    Some((fit_w, fit_h))
}

fn insert_bounded_cache_entry<K: Ord, V: Clone>(
    cache: &mut BTreeMap<K, V>,
    key: K,
    value: V,
    max_entries: usize,
) -> V {
    if let Some(existing) = cache.get(&key) {
        return existing.clone();
    }
    if max_entries == 0 {
        return value;
    }
    if cache.len() >= max_entries {
        cache.clear();
    }
    cache.insert(key, value.clone());
    value
}

/// Rasterizes and caches the full-color `Rocx` wordmark logo for `is_dark` within target bounds.
#[must_use]
pub fn render_brand_logo(
    is_dark: bool,
    target_width_px: u32,
    target_height_px: u32,
    cx: &App,
) -> Option<Arc<RenderImage>> {
    let (fit_w, fit_h) = fit_aspect_size(
        LOGO_VIEWBOX_WIDTH,
        LOGO_VIEWBOX_HEIGHT,
        target_width_px,
        target_height_px,
    )?;
    let key = (
        is_dark,
        u32::try_from(fit_w).ok()?,
        u32::try_from(fit_h).ok()?,
    );
    let cache = LOGO_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&key)
    {
        return Some(Arc::clone(cached));
    }

    let svg_bytes = if is_dark {
        DARKMODE_BASIC_LOGO_SVG
    } else {
        BASIC_LOGO_SVG
    };
    let renderer = cx.svg_renderer();
    let sanitized = sanitize_brand_svg(svg_bytes);
    let parsed = renderer.parse_svg(&sanitized).ok()?;
    let image = renderer
        .render_parsed(
            &parsed,
            SvgSize::ExactSize(Size::new(DevicePixels(fit_w), DevicePixels(fit_h))),
        )
        .ok()?;

    if let Ok(mut guard) = cache.lock() {
        return Some(insert_bounded_cache_entry(
            &mut guard,
            key,
            image,
            MAX_BRAND_CACHE_ENTRIES,
        ));
    }
    Some(image)
}

/// Rasterizes and caches the full-color `Rocx` icon mark at `size_px x size_px`.
#[must_use]
pub fn render_brand_icon(size_px: u32, cx: &App) -> Option<Arc<RenderImage>> {
    if size_px == 0 {
        return None;
    }
    let clamped = size_px.min(MAX_RASTER_EDGE_PX);
    let cache = ICON_CACHE.get_or_init(|| Mutex::new(BTreeMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(cached) = guard.get(&clamped)
    {
        return Some(Arc::clone(cached));
    }

    let edge = i32::try_from(clamped).ok()?;
    let renderer = cx.svg_renderer();
    let sanitized = sanitize_brand_svg(ICON_SVG);
    let parsed = renderer.parse_svg(&sanitized).ok()?;
    let image = renderer
        .render_parsed(
            &parsed,
            SvgSize::ExactSize(Size::new(DevicePixels(edge), DevicePixels(edge))),
        )
        .ok()?;

    if let Ok(mut guard) = cache.lock() {
        return Some(insert_bounded_cache_entry(
            &mut guard,
            clamped,
            image,
            MAX_BRAND_CACHE_ENTRIES,
        ));
    }
    Some(image)
}

/// Converts GPUI `RenderImage` straight `[B, G, R, A]` bytes into straight `[R, G, B, A]`.
pub fn bgra_to_straight_rgba(bgra: &[u8]) -> Result<Vec<u8>, BrandingError> {
    let (chunks, remainder) = bgra.as_chunks::<4>();
    if !remainder.is_empty() {
        return Err(BrandingError::new(
            "BGRA pixel buffer length is not a multiple of 4",
        ));
    }
    let mut rgba = Vec::with_capacity(bgra.len());
    for px in chunks {
        rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    Ok(rgba)
}

/// Rasterizes `docs/assets/icon.svg` via GPUI `SvgRenderer` and encodes an RGBA8 PNG frame.
pub fn rasterize_icon_png(size_px: u32) -> Result<Vec<u8>, BrandingError> {
    if size_px == 0 || size_px > MAX_RASTER_EDGE_PX {
        return Err(BrandingError::new(format!(
            "icon size {size_px} out of range 1..={MAX_RASTER_EDGE_PX}"
        )));
    }
    let edge = i32::try_from(size_px).map_err(|_| BrandingError::new("icon size overflows i32"))?;
    let renderer = SvgRenderer::new(Arc::new(RocxAssets));
    let sanitized = sanitize_brand_svg(ICON_SVG);
    let parsed = renderer
        .parse_svg(&sanitized)
        .map_err(|err| BrandingError::new(format!("failed to parse icon.svg: {err}")))?;
    let rendered = renderer
        .render_parsed(
            &parsed,
            SvgSize::ExactSize(Size::new(DevicePixels(edge), DevicePixels(edge))),
        )
        .map_err(|err| BrandingError::new(format!("failed to render icon.svg: {err}")))?;
    let bgra = rendered
        .as_bytes(0)
        .ok_or_else(|| BrandingError::new("rendered icon frame missing pixel buffer"))?;
    let rgba = bgra_to_straight_rgba(bgra)?;
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&rgba, size_px, size_px, image::ExtendedColorType::Rgba8)
        .map_err(|err| BrandingError::new(format!("PNG encoding failed: {err}")))?;
    Ok(png)
}

/// Encodes `(size_px, png_bytes)` frames into a multi-size PNG-in-ICO container.
pub fn encode_png_ico(frames: &[(u32, &[u8])]) -> Result<Vec<u8>, BrandingError> {
    let count = u16::try_from(frames.len())
        .map_err(|_| BrandingError::new("ICO frame count exceeds u16"))?;
    if count == 0 {
        return Err(BrandingError::new(
            "ICO container requires at least one frame",
        ));
    }

    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());

    let mut offset = 6usize
        .checked_add(frames.len().saturating_mul(16))
        .ok_or_else(|| BrandingError::new("ICO directory table overflow"))?;
    for (size_px, png) in frames {
        if *size_px == 0 || *size_px > 256 {
            return Err(BrandingError::new(format!(
                "ICO frame size {size_px} out of range 1..=256"
            )));
        }
        let dim = if *size_px == 256 {
            0u8
        } else {
            u8::try_from(*size_px).map_err(|_| BrandingError::new("ICO dimension overflow"))?
        };
        let len_u32 = u32::try_from(png.len())
            .map_err(|_| BrandingError::new("ICO PNG payload exceeds u32"))?;
        let off_u32 =
            u32::try_from(offset).map_err(|_| BrandingError::new("ICO offset exceeds u32"))?;

        out.push(dim);
        out.push(dim);
        out.push(0);
        out.push(0);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&len_u32.to_le_bytes());
        out.extend_from_slice(&off_u32.to_le_bytes());

        offset = offset
            .checked_add(png.len())
            .ok_or_else(|| BrandingError::new("ICO total size overflow"))?;
    }
    for (_, png) in frames {
        out.extend_from_slice(png);
    }
    Ok(out)
}

/// Encodes tagged PNG payloads into an Apple `.icns` container.
pub fn encode_icns(chunks: &[([u8; 4], &[u8])]) -> Result<Vec<u8>, BrandingError> {
    if chunks.is_empty() {
        return Err(BrandingError::new(
            "icns container requires at least one chunk",
        ));
    }
    let mut total_len = 8usize;
    for (_, payload) in chunks {
        let chunk_len = payload
            .len()
            .checked_add(8)
            .ok_or_else(|| BrandingError::new("icns chunk length overflow"))?;
        total_len = total_len
            .checked_add(chunk_len)
            .ok_or_else(|| BrandingError::new("icns total length overflow"))?;
    }
    let total_u32 = u32::try_from(total_len)
        .map_err(|_| BrandingError::new("icns total length exceeds u32"))?;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(b"icns");
    out.extend_from_slice(&total_u32.to_be_bytes());
    for (tag, payload) in chunks {
        let chunk_u32 = u32::try_from(payload.len() + 8)
            .map_err(|_| BrandingError::new("icns chunk length exceeds u32"))?;
        out.extend_from_slice(tag);
        out.extend_from_slice(&chunk_u32.to_be_bytes());
        out.extend_from_slice(payload);
    }
    Ok(out)
}

/// Deterministically generates multi-size `rocx.ico` (`16/32/48/64/128/256`) from `icon.svg`.
pub fn build_rocx_ico_bytes() -> Result<Vec<u8>, BrandingError> {
    let mut owned = Vec::with_capacity(ICO_SIZES_PX.len());
    for size_px in ICO_SIZES_PX {
        owned.push((size_px, rasterize_icon_png(size_px)?));
    }
    let refs: Vec<(u32, &[u8])> = owned
        .iter()
        .map(|(sz, bytes)| (*sz, bytes.as_slice()))
        .collect();
    encode_png_ico(&refs)
}

/// Deterministically generates `Rocx.icns` (`ic07`, `ic08`, `ic09`, `ic11`, `ic12`, `ic13`) from `icon.svg`.
pub fn build_rocx_icns_bytes() -> Result<Vec<u8>, BrandingError> {
    let png_64 = rasterize_icon_png(64)?;
    let png_128 = rasterize_icon_png(128)?;
    let png_256 = rasterize_icon_png(256)?;
    let png_512 = rasterize_icon_png(512)?;
    encode_icns(&[
        (*b"ic07", &png_128),
        (*b"ic08", &png_256),
        (*b"ic09", &png_512),
        (*b"ic11", &png_64),
        (*b"ic12", &png_128),
        (*b"ic13", &png_256),
    ])
}

#[cfg(test)]
mod tests;
