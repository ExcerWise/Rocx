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
        let entry = guard.entry(key).or_insert_with(|| Arc::clone(&image));
        return Some(Arc::clone(entry));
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
        let entry = guard.entry(clamped).or_insert_with(|| Arc::clone(&image));
        return Some(Arc::clone(entry));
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
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::Arc;

    use gpui_kit::assets::IconName;
    use gpui_kit::{AssetSource as _, DevicePixels, Size, SvgRenderer, SvgSize};

    use super::{
        BASIC_LOGO_ASSET_PATH, DARKMODE_BASIC_LOGO_ASSET_PATH, ICON_ASSET_PATH, ICON_SVG,
        RocxAssets, bgra_to_straight_rgba, build_rocx_icns_bytes, build_rocx_ico_bytes,
        fit_aspect_size,
    };

    fn asset_path(rel: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)
    }

    fn be_u32(bytes: &[u8], off: usize) -> u32 {
        u32::from_be_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
    }

    fn le_u16(bytes: &[u8], off: usize) -> u16 {
        u16::from_le_bytes([bytes[off], bytes[off + 1]])
    }

    fn le_u32(bytes: &[u8], off: usize) -> u32 {
        u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
    }

    fn assert_warm_orange_dominance(rgba: &[u8], label: &str) {
        let mut warm_orange_pixels = 0usize;
        let mut inverted_blue_pixels = 0usize;
        let (chunks, _) = rgba.as_chunks::<4>();
        for px in chunks {
            if px[3] >= 200 {
                if px[0] > px[2].saturating_add(40) {
                    warm_orange_pixels += 1;
                } else if px[2] > px[0].saturating_add(40) {
                    inverted_blue_pixels += 1;
                }
            }
        }
        assert!(
            warm_orange_pixels > 0,
            "{label}: expected opaque warm-orange pixels (R > B)"
        );
        assert!(
            warm_orange_pixels > inverted_blue_pixels * 4,
            "{label}: unexpected blue dominance (orange={warm_orange_pixels}, blue={inverted_blue_pixels})"
        );
    }

    fn verify_rocx_assets_and_svg_renderer() {
        let assets = RocxAssets;
        let light = assets
            .load(BASIC_LOGO_ASSET_PATH)
            .expect("load light logo")
            .expect("light logo present");
        let dark = assets
            .load(DARKMODE_BASIC_LOGO_ASSET_PATH)
            .expect("load dark logo")
            .expect("dark logo present");
        let icon = assets
            .load(ICON_ASSET_PATH)
            .expect("load icon")
            .expect("icon present");
        let light_str = std::str::from_utf8(&light).expect("utf8");
        assert!(light_str.contains(">R</tspan>") && light_str.contains(">ocx</tspan>"));
        assert!(light_str.contains("DOCUMENT EDITOR"));
        let dark_str = std::str::from_utf8(&dark).expect("utf8");
        assert!(
            dark_str.contains(">R</tspan>")
                && dark_str.contains(">ocx</tspan>")
                && dark_str.contains("#eeeeee")
                && dark_str.contains("DOCUMENT EDITOR")
        );
        assert!(std::str::from_utf8(&icon).expect("utf8").contains("<svg"));
        assert_eq!(fit_aspect_size(800, 320, 560, 224), Some((560, 224)));
        assert_eq!(fit_aspect_size(800, 320, 500, 250), Some((500, 200)));
        assert_eq!(fit_aspect_size(800, 320, 0, 224), None);

        let listed = assets.list("rocx/").expect("list rocx/");
        assert!(listed.iter().any(|p| p.as_ref() == BASIC_LOGO_ASSET_PATH));
        assert!(
            listed
                .iter()
                .any(|p| p.as_ref() == DARKMODE_BASIC_LOGO_ASSET_PATH)
        );
        assert!(listed.iter().any(|p| p.as_ref() == ICON_ASSET_PATH));

        for lucide_icon in [IconName::Search, IconName::Save] {
            let lucide_svg = assets
                .load(lucide_icon.path().as_ref())
                .expect("load lucide icon")
                .expect("lucide icon present");
            assert!(
                std::str::from_utf8(&lucide_svg)
                    .expect("utf8")
                    .contains("<svg")
            );
        }
        assert!(!assets.list("icons/").expect("list icons/").is_empty());

        let renderer = SvgRenderer::new(Arc::new(RocxAssets));
        let parsed_light = renderer.parse_svg(&light).expect("parse basic-logo.svg");
        let parsed_dark = renderer
            .parse_svg(&dark)
            .expect("parse darkmode-basic-logo.svg");
        let _ = renderer
            .render_parsed(
                &parsed_light,
                SvgSize::ExactSize(Size::new(DevicePixels(320), DevicePixels(128))),
            )
            .expect("render light logo");
        let _ = renderer
            .render_parsed(
                &parsed_dark,
                SvgSize::ExactSize(Size::new(DevicePixels(320), DevicePixels(128))),
            )
            .expect("render dark logo");

        let parsed_icon = renderer.parse_svg(&icon).expect("parse icon.svg");
        let rendered = renderer
            .render_parsed(
                &parsed_icon,
                SvgSize::ExactSize(Size::new(DevicePixels(64), DevicePixels(64))),
            )
            .expect("render 64x64 icon");
        assert_eq!(
            rendered.size(0),
            Size::new(DevicePixels(64), DevicePixels(64))
        );
        let rendered_rgba = bgra_to_straight_rgba(rendered.as_bytes(0).expect("rendered bytes"))
            .expect("convert BGRA to RGBA");
        assert_warm_orange_dominance(&rendered_rgba, "SvgRenderer 64px");
    }

    fn verify_ico_asset() {
        let ico_bytes = std::fs::read(asset_path("assets/rocx.ico")).expect("read rocx.ico");
        assert_eq!(
            ico_bytes,
            build_rocx_ico_bytes().expect("deterministic rocx.ico generation")
        );
        assert!(ico_bytes.len() >= 6);
        assert_eq!(le_u16(&ico_bytes, 0), 0);
        assert_eq!(le_u16(&ico_bytes, 2), 1);
        assert_eq!(le_u16(&ico_bytes, 4), 6);

        let expected_ico_sizes = [16u32, 32, 48, 64, 128, 256];
        for (idx, expected_size) in expected_ico_sizes.iter().enumerate() {
            let entry_off = 6 + idx * 16;
            let raw_w = ico_bytes[entry_off];
            let raw_h = ico_bytes[entry_off + 1];
            let w = if raw_w == 0 { 256 } else { u32::from(raw_w) };
            let h = if raw_h == 0 { 256 } else { u32::from(raw_h) };
            assert_eq!((w, h), (*expected_size, *expected_size));
            let len = usize::try_from(le_u32(&ico_bytes, entry_off + 8)).expect("len");
            let off = usize::try_from(le_u32(&ico_bytes, entry_off + 12)).expect("off");
            let payload = &ico_bytes[off..off + len];
            assert!(payload.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
            let decoded = image::load_from_memory_with_format(payload, image::ImageFormat::Png)
                .expect("decode ico png");
            assert_eq!(
                (decoded.width(), decoded.height()),
                (*expected_size, *expected_size)
            );
            assert_warm_orange_dominance(
                decoded.to_rgba8().as_raw(),
                &format!("ico {expected_size}px"),
            );
        }
    }

    fn verify_icns_asset() {
        let icns_bytes =
            std::fs::read(asset_path("assets/macos/Rocx.icns")).expect("read Rocx.icns");
        assert_eq!(
            icns_bytes,
            build_rocx_icns_bytes().expect("deterministic Rocx.icns generation")
        );
        assert!(icns_bytes.len() >= 8);
        assert_eq!(&icns_bytes[0..4], b"icns");
        assert_eq!(
            usize::try_from(be_u32(&icns_bytes, 4)).expect("u32"),
            icns_bytes.len()
        );
        let mut chunks: BTreeMap<[u8; 4], Vec<u8>> = BTreeMap::new();
        let mut cursor = 8usize;
        while cursor < icns_bytes.len() {
            let tag = [
                icns_bytes[cursor],
                icns_bytes[cursor + 1],
                icns_bytes[cursor + 2],
                icns_bytes[cursor + 3],
            ];
            let chunk_len = usize::try_from(be_u32(&icns_bytes, cursor + 4)).expect("chunk len");
            assert!(chunk_len >= 8 && cursor + chunk_len <= icns_bytes.len());
            chunks.insert(tag, icns_bytes[cursor + 8..cursor + chunk_len].to_vec());
            cursor += chunk_len;
        }
        for (tag, expected_px) in [
            (*b"ic07", 128u32),
            (*b"ic08", 256),
            (*b"ic09", 512),
            (*b"ic11", 64),
            (*b"ic12", 128),
            (*b"ic13", 256),
        ] {
            let payload = chunks.get(&tag).expect("expected icns chunk present");
            assert!(payload.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
            let decoded = image::load_from_memory_with_format(payload, image::ImageFormat::Png)
                .expect("decode icns png");
            assert_eq!(
                (decoded.width(), decoded.height()),
                (expected_px, expected_px)
            );
            assert_warm_orange_dominance(
                decoded.to_rgba8().as_raw(),
                &format!("icns {}", std::str::from_utf8(&tag).unwrap_or("?")),
            );
        }
    }

    fn verify_info_plist() {
        let plist = std::fs::read_to_string(asset_path("assets/macos/Info.plist"))
            .expect("read Info.plist")
            .replace("\r\n", "\n");
        let expected = rocx_install::templates::render_macos_info_plist(
            &rocx_install::InstallIdentity::community(env!("CARGO_PKG_VERSION")),
        );
        assert_eq!(
            plist, expected,
            "Info.plist must match rocx_install catalog"
        );
    }

    #[test]
    fn embedded_assets_parse_ico_and_icns_bytes_match_docs_icon_svg() {
        verify_rocx_assets_and_svg_renderer();
        verify_ico_asset();
        verify_icns_asset();
        verify_info_plist();
    }

    #[test]
    fn lucide_15px_icons_rewrite_stroke_width_and_parse_cleanly() {
        let assets = RocxAssets;
        let renderer = SvgRenderer::new(Arc::new(RocxAssets));
        for icon in [
            IconName::MoveHorizontal,
            IconName::Maximize2,
            IconName::ScanSearch,
            IconName::ChevronDown,
            IconName::ZoomIn,
            IconName::ZoomOut,
            IconName::SwatchBook,
            IconName::Palette,
            IconName::Type,
            IconName::ClipboardList,
            IconName::ClipboardType,
            IconName::ClipboardPaste,
            IconName::ALargeSmall,
            IconName::SquarePilcrow,
            IconName::ListIndentIncrease,
            IconName::Droplet,
            IconName::Lock,
            IconName::LockOpen,
            IconName::FileText,
            IconName::Globe,
            IconName::ScrollText,
            IconName::ListTree,
            IconName::BookOpen,
            IconName::Maximize,
            IconName::ScanEye,
            IconName::File,
            IconName::Columns2,
            IconName::BookOpenText,
            IconName::FoldVertical,
            IconName::SquareSplitVertical,
            IconName::SquareSplitHorizontal,
            IconName::RotateCcw,
            IconName::PanelLeft,
            IconName::PanelRight,
            IconName::PictureInPicture2,
            IconName::Dock,
            IconName::X,
            IconName::Table,
            IconName::Image,
            IconName::Bookmark,
            IconName::Link,
            IconName::List,
            IconName::ListOrdered,
            IconName::MessagesSquare,
            IconName::SlidersHorizontal,
            IconName::ChevronRight,
            IconName::Minus,
            IconName::Plus,
            IconName::Settings,
            IconName::TextWrap,
            IconName::Superscript,
            IconName::Subscript,
            IconName::EllipsisVertical,
            IconName::Pencil,
            IconName::FilePenLine,
            IconName::Eye,
        ] {
            let path = super::lucide_icon_15px_path(icon);
            assert!(path.as_ref().starts_with(super::LUCIDE_15PX_PREFIX));
            let bytes = assets
                .load(path.as_ref())
                .expect("load 1.5px lucide svg")
                .expect("1.5px lucide svg exists");
            let svg = std::str::from_utf8(&bytes).expect("utf8 svg");
            assert!(
                svg.contains("stroke-width=\"1.5\""),
                "missing 1.5px stroke in {path}"
            );
            assert!(
                !svg.contains("stroke-width=\"2\""),
                "leftover 2px stroke in {path}"
            );
            let parsed = renderer.parse_svg(&bytes).expect("parse 1.5px svg");
            let _ = renderer
                .render_parsed(
                    &parsed,
                    SvgSize::ExactSize(Size::new(DevicePixels(16), DevicePixels(16))),
                )
                .expect("render 1.5px svg");
        }
        assert_eq!(assets.load("rocx/lucide-1.5/../secret.svg").unwrap(), None);
        assert_eq!(assets.load("rocx/lucide-1.5/").unwrap(), None);
        assert_eq!(
            assets.load("rocx/lucide-1.5/nonexistent.txt").unwrap(),
            None
        );
    }

    #[test]
    fn sanitize_brand_svg_strips_unresolved_filters_and_preserves_defined_filters() {
        let cleaned_icon = super::sanitize_brand_svg(ICON_SVG);
        assert!(matches!(cleaned_icon, std::borrow::Cow::Owned(_)));
        let cleaned_str = std::str::from_utf8(&cleaned_icon).expect("utf8");
        assert!(!cleaned_str.contains("filter=\"url(#icon-shadow)\""));
        assert!(cleaned_str.contains("<svg"));

        let defined = br#"<svg xmlns="http://www.w3.org/2000/svg"><defs><filter id="ok"/></defs><g filter="url(#ok)"/></svg>"#;
        assert!(matches!(
            super::sanitize_brand_svg(defined),
            std::borrow::Cow::Borrowed(_)
        ));

        let plain =
            br#"<svg xmlns="http://www.w3.org/2000/svg"><rect width="10" height="10"/></svg>"#;
        assert!(matches!(
            super::sanitize_brand_svg(plain),
            std::borrow::Cow::Borrowed(_)
        ));
    }
}
