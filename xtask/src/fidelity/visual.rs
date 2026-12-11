use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use hayro_interpret::hayro_cmap::BfString;
use hayro_interpret::hayro_syntax::Pdf;
use hayro_interpret::kurbo::{Affine, BezPath, Rect};
use hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, interpret_page,
};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

const SSIM_C1: f64 = (0.01 * 255.0) * (0.01 * 255.0);
const SSIM_C2: f64 = (0.03 * 255.0) * (0.03 * 255.0);
const PIXEL_DELTA_THRESHOLD: i16 = 12;
pub const TILE_SIZE_PX: u32 = 64;
const TILE_MIN_VARIANCE: f64 = 1e-4;
pub const PAGE_SIZE_TOLERANCE_PT: f64 = 2.0;
const MIN_NONEMPTY_BASELINE_CHARS: usize = 5;

const fn default_true() -> bool {
    true
}

/// Per-page visual and text comparison metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageComparison {
    pub page_index: usize,
    pub baseline_width: u32,
    pub baseline_height: u32,
    pub roundtrip_width: u32,
    pub roundtrip_height: u32,
    pub dimension_mismatch: bool,
    #[serde(default)]
    pub size_mismatch: bool,
    pub ssim: f64,
    #[serde(default)]
    pub worst_tile_ssim: f64,
    pub pixel_diff_pct: f64,
    pub text_similarity: f64,
    pub text_match: bool,
    #[serde(default)]
    pub zero_text_on_nonempty_baseline: bool,
    pub diff_image_rel: Option<String>,
}

/// Aggregated visual and text comparison across all PDF pages.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VisualComparison {
    pub baseline_pages: usize,
    pub roundtrip_pages: usize,
    pub page_count_match: bool,
    #[serde(default = "default_true")]
    pub page_sizes_match: bool,
    pub min_ssim: f64,
    #[serde(default)]
    pub min_worst_tile_ssim: f64,
    pub max_pixel_diff_pct: f64,
    pub min_text_similarity: f64,
    pub all_text_match: bool,
    #[serde(default)]
    pub zero_text_pages: usize,
    pub baseline_has_blank_page: bool,
    pub baseline_render_suspect: bool,
    pub pages: Vec<PageComparison>,
}

/// Parameters controlling PDF visual comparison and diff image output.
pub struct VisualCompareOptions<'a> {
    pub dpi: u32,
    pub ssim_floor: f64,
    pub worst_tile_ssim_floor: f64,
    pub save_all_diffs: bool,
    pub diff_dir: &'a Path,
    pub report_root: &'a Path,
}

/// Rasterizes all pages of `pdf_bytes` at `dpi` using `hayro`.
pub fn rasterize_pdf(pdf_bytes: &[u8], dpi: u32) -> Result<Vec<RgbaImage>, String> {
    let pdf = Pdf::new(Arc::new(pdf_bytes.to_vec()))
        .map_err(|err| format!("failed to parse PDF for rasterization: {err:?}"))?;
    let pages = pdf.pages();
    if pages.is_empty() {
        return Err("PDF contains zero pages".to_owned());
    }

    let scale = (dpi as f32) / 72.0;
    let cache = RenderCache::new();
    let interp_settings = InterpreterSettings::default();
    let render_settings = RenderSettings::default();
    let pixmap_settings = PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: WHITE,
    };

    let mut images = Vec::with_capacity(pages.len());
    for (idx, page) in pages.iter().enumerate() {
        let pixmap = render(
            page,
            &cache,
            &interp_settings,
            &render_settings,
            &pixmap_settings,
        );
        let width = u32::from(pixmap.width());
        let height = u32::from(pixmap.height());
        let straight = premul_to_straight_rgba(pixmap.data_as_u8_slice());
        let img = RgbaImage::from_raw(width, height, straight)
            .ok_or_else(|| format!("invalid raster buffer for page {}", idx + 1))?;
        images.push(img);
    }
    Ok(images)
}

/// Converts premultiplied RGBA8 pixels into straight RGBA8 bytes.
pub fn premul_to_straight_rgba(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(src.len());
    for px in src.as_chunks::<4>().0 {
        let a = px[3];
        if a == 255 || a == 0 {
            out.extend_from_slice(px);
        } else {
            let af = f32::from(a) / 255.0;
            let r = (f32::from(px[0]) / af).round().clamp(0.0, 255.0) as u8;
            let g = (f32::from(px[1]) / af).round().clamp(0.0, 255.0) as u8;
            let b = (f32::from(px[2]) / af).round().clamp(0.0, 255.0) as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    out
}

/// Extracts normalized whitespace-collapsed text per page from `pdf_bytes`.
pub fn extract_pdf_page_texts(pdf_bytes: &[u8]) -> Result<Vec<String>, String> {
    let pdf = Pdf::new(Arc::new(pdf_bytes.to_vec()))
        .map_err(|err| format!("failed to parse PDF for text extraction: {err:?}"))?;
    let cache = InterpreterCache::new();
    let settings = InterpreterSettings::default();
    let mut texts = Vec::with_capacity(pdf.pages().len());

    for page in pdf.pages().iter() {
        let (w, h) = page.render_dimensions();
        let initial_transform = Affine::new(page.initial_transform(true).as_coeffs());
        let bbox = Rect::new(0.0, 0.0, f64::from(w).max(1.0), f64::from(h).max(1.0));
        let mut ctx = Context::new(initial_transform, bbox, &cache, pdf.xref(), settings.clone());
        let mut collector = TextCollectorDevice::default();
        interpret_page(page, &mut ctx, &mut collector);
        texts.push(normalize_text(&collector.text));
    }
    Ok(texts)
}

#[derive(Default)]
struct TextCollectorDevice {
    text: String,
}

impl<'a> Device<'a> for TextCollectorDevice {
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}

    fn draw_glyph_run(
        &mut self,
        glyph_run: &hayro_interpret::font::GlyphRun<'_, 'a>,
        _: DrawProps<'a>,
        draw_mode: &DrawMode,
    ) {
        if matches!(draw_mode, DrawMode::Invisible) {
            return;
        }
        let mut run_text = String::new();
        for glyph in glyph_run.glyphs() {
            match glyph.as_unicode() {
                Some(BfString::Char(ch)) if ch != '\0' => run_text.push(ch),
                Some(BfString::String(s)) if !s.is_empty() && !s.contains('\0') => {
                    run_text.push_str(&s);
                }
                _ => {}
            }
        }
        if !run_text.trim().is_empty() {
            if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
                self.text.push(' ');
            }
            self.text.push_str(run_text.trim());
        }
    }
}

/// Collapses runs of whitespace into single spaces.
pub fn normalize_text(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Compares baseline and roundtrip PDFs visually and textually.
pub fn compare_pdfs(
    baseline_pdf: &[u8],
    roundtrip_pdf: &[u8],
    opts: &VisualCompareOptions<'_>,
) -> Result<VisualComparison, String> {
    let base_pages = rasterize_pdf(baseline_pdf, opts.dpi)?;
    let rt_pages = rasterize_pdf(roundtrip_pdf, opts.dpi)?;
    let base_texts = extract_pdf_page_texts(baseline_pdf)?;
    let rt_texts = extract_pdf_page_texts(roundtrip_pdf)?;

    compare_rendered_pages(&base_pages, &rt_pages, &base_texts, &rt_texts, opts)
}

/// Compares pre-rasterized page images and extracted page texts.
pub fn compare_rendered_pages(
    base_pages: &[RgbaImage],
    rt_pages: &[RgbaImage],
    base_texts: &[String],
    rt_texts: &[String],
    opts: &VisualCompareOptions<'_>,
) -> Result<VisualComparison, String> {
    let baseline_has_blank_page = base_pages.iter().any(is_blank_page);
    let baseline_render_suspect = base_pages.iter().enumerate().any(|(idx, img)| {
        is_blank_page(img)
            && !base_texts
                .get(idx)
                .map(|s| s.trim())
                .unwrap_or("")
                .is_empty()
    });
    let page_count_match = base_pages.len() == rt_pages.len();
    let common = base_pages.len().min(rt_pages.len());

    let mut pages = Vec::with_capacity(common);
    let mut min_ssim: f64 = if common == 0 { 0.0 } else { 1.0 };
    let mut min_worst_tile_ssim: f64 = if common == 0 { 0.0 } else { 1.0 };
    let mut max_pixel_diff_pct: f64 = 0.0;
    let mut min_text_similarity: f64 = if common == 0 { 0.0 } else { 1.0 };
    let mut all_text_match = page_count_match;
    let mut page_sizes_match = page_count_match;
    let mut zero_text_pages = 0usize;

    for idx in 0..common {
        let base_img = &base_pages[idx];
        let rt_img = &rt_pages[idx];
        let dimension_mismatch = base_img.dimensions() != rt_img.dimensions();
        let size_mismatch = is_page_size_mismatch(
            base_img.width(),
            base_img.height(),
            rt_img.width(),
            rt_img.height(),
            opts.dpi,
        );
        let (padded_a, padded_b) = pad_to_union(base_img, rt_img);
        let (ssim, worst_tile_ssim) =
            compute_ssim_and_worst_tile(&padded_a, &padded_b, TILE_SIZE_PX);
        let pixel_diff_pct = compute_pixel_diff_pct(&padded_a, &padded_b);

        let text_a = base_texts.get(idx).map(String::as_str).unwrap_or("");
        let text_b = rt_texts.get(idx).map(String::as_str).unwrap_or("");
        let norm_a = normalize_text(text_a);
        let norm_b = normalize_text(text_b);
        let text_similarity = compute_text_similarity(text_a, text_b);
        let text_match = text_a == text_b;
        let zero_text_on_nonempty_baseline = norm_a.chars().filter(|c| !c.is_whitespace()).count()
            >= MIN_NONEMPTY_BASELINE_CHARS
            && norm_b.trim().is_empty();

        min_ssim = min_ssim.min(ssim);
        min_worst_tile_ssim = min_worst_tile_ssim.min(worst_tile_ssim);
        max_pixel_diff_pct = max_pixel_diff_pct.max(pixel_diff_pct);
        min_text_similarity = min_text_similarity.min(text_similarity);
        if !text_match {
            all_text_match = false;
        }
        if size_mismatch {
            page_sizes_match = false;
        }
        if zero_text_on_nonempty_baseline {
            zero_text_pages += 1;
        }

        let need_diff_img = opts.save_all_diffs
            || dimension_mismatch
            || size_mismatch
            || ssim < opts.ssim_floor
            || worst_tile_ssim < opts.worst_tile_ssim_floor
            || zero_text_on_nonempty_baseline;
        let diff_image_rel = if need_diff_img {
            Some(write_diff_png(
                &padded_a,
                &padded_b,
                opts.diff_dir,
                opts.report_root,
                idx,
            )?)
        } else {
            None
        };

        pages.push(PageComparison {
            page_index: idx,
            baseline_width: base_img.width(),
            baseline_height: base_img.height(),
            roundtrip_width: rt_img.width(),
            roundtrip_height: rt_img.height(),
            dimension_mismatch,
            size_mismatch,
            ssim,
            worst_tile_ssim,
            pixel_diff_pct,
            text_similarity,
            text_match,
            zero_text_on_nonempty_baseline,
            diff_image_rel,
        });
    }

    Ok(VisualComparison {
        baseline_pages: base_pages.len(),
        roundtrip_pages: rt_pages.len(),
        page_count_match,
        page_sizes_match,
        min_ssim,
        min_worst_tile_ssim,
        max_pixel_diff_pct,
        min_text_similarity,
        all_text_match,
        zero_text_pages,
        baseline_has_blank_page,
        baseline_render_suspect,
        pages,
    })
}

/// Returns `true` when every pixel is pure white (`>= 250` on RGB).
pub fn is_blank_page(img: &RgbaImage) -> bool {
    !img.pixels()
        .any(|p| p[0] < 250 || p[1] < 250 || p[2] < 250)
}

/// Pads two images with white to their union dimensions `(max_w, max_h)`.
pub fn pad_to_union(a: &RgbaImage, b: &RgbaImage) -> (RgbaImage, RgbaImage) {
    if a.dimensions() == b.dimensions() {
        return (a.clone(), b.clone());
    }
    let w = a.width().max(b.width());
    let h = a.height().max(b.height());
    (pad_single(a, w, h), pad_single(b, w, h))
}

fn pad_single(src: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let mut out = RgbaImage::from_pixel(w, h, Rgba([255, 255, 255, 255]));
    for y in 0..src.height() {
        for x in 0..src.width() {
            out.put_pixel(x, y, *src.get_pixel(x, y));
        }
    }
    out
}

/// Returns `true` when rasterized page dimensions differ by more than ±2 pt at `dpi`.
pub fn is_page_size_mismatch(
    base_w: u32,
    base_h: u32,
    rt_w: u32,
    rt_h: u32,
    dpi: u32,
) -> bool {
    let max_px_delta = ((PAGE_SIZE_TOLERANCE_PT / 72.0) * f64::from(dpi.max(1))).ceil() as u32;
    base_w.abs_diff(rt_w) > max_px_delta || base_h.abs_diff(rt_h) > max_px_delta
}

/// Computes mean luminance SSIM over 8x8 blocks (`1.0` for identical images).
#[cfg(test)]
pub fn compute_ssim(a: &RgbaImage, b: &RgbaImage) -> f64 {
    compute_ssim_and_worst_tile(a, b, TILE_SIZE_PX).0
}

/// Computes worst luminance SSIM across non-uniform `tile_size x tile_size` tiles.
///
/// Returns `None` when dimensions mismatch, images are empty, or every tile is uniform.
#[cfg(test)]
pub fn compute_worst_tile_ssim(a: &RgbaImage, b: &RgbaImage, tile_size: u32) -> Option<f64> {
    let (w, h) = a.dimensions();
    if w == 0 || h == 0 || b.dimensions() != (w, h) || tile_size == 0 {
        return None;
    }
    let lum_a = to_luma(a);
    let lum_b = to_luma(b);
    worst_tile_ssim_from_luma(&lum_a, &lum_b, w, h, tile_size)
}

fn compute_ssim_and_worst_tile(a: &RgbaImage, b: &RgbaImage, tile_size: u32) -> (f64, f64) {
    let (w, h) = a.dimensions();
    if w == 0 || h == 0 || b.dimensions() != (w, h) {
        return (0.0, 0.0);
    }

    let lum_a = to_luma(a);
    let lum_b = to_luma(b);
    let ssim = compute_ssim_from_luma(&lum_a, &lum_b, w, h);
    let worst_tile = worst_tile_ssim_from_luma(&lum_a, &lum_b, w, h, tile_size).unwrap_or(ssim);
    (ssim, worst_tile)
}

fn compute_ssim_from_luma(lum_a: &[f64], lum_b: &[f64], w: u32, h: u32) -> f64 {
    let bx_count = w.div_ceil(8);
    let by_count = h.div_ceil(8);
    let mut sum_ssim = 0.0;
    let mut blocks = 0usize;

    for by in 0..by_count {
        for bx in 0..bx_count {
            let x0 = bx * 8;
            let y0 = by * 8;
            let x1 = (x0 + 8).min(w);
            let y1 = (y0 + 8).min(h);
            sum_ssim += block_ssim(lum_a, lum_b, w, x0, y0, x1, y1).2;
            blocks += 1;
        }
    }

    if blocks == 0 {
        1.0
    } else {
        (sum_ssim / (blocks as f64)).clamp(-1.0, 1.0)
    }
}

fn worst_tile_ssim_from_luma(
    lum_a: &[f64],
    lum_b: &[f64],
    w: u32,
    h: u32,
    tile_size: u32,
) -> Option<f64> {
    if tile_size == 0 || w == 0 || h == 0 {
        return None;
    }
    let tx_count = w.div_ceil(tile_size);
    let ty_count = h.div_ceil(tile_size);
    let mut worst: Option<f64> = None;

    for ty in 0..ty_count {
        for tx in 0..tx_count {
            let x0 = tx * tile_size;
            let y0 = ty * tile_size;
            let x1 = (x0 + tile_size).min(w);
            let y1 = (y0 + tile_size).min(h);
            let (var_a, var_b, ssim) = block_ssim(lum_a, lum_b, w, x0, y0, x1, y1);
            if var_a >= TILE_MIN_VARIANCE || var_b >= TILE_MIN_VARIANCE {
                worst = Some(worst.map_or(ssim, |cur| cur.min(ssim)));
            }
        }
    }

    worst.map(|v| v.clamp(-1.0, 1.0))
}

fn to_luma(img: &RgbaImage) -> Vec<f64> {
    img.pixels()
        .map(|p| 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]))
        .collect()
}

fn block_ssim(
    a: &[f64],
    b: &[f64],
    stride: u32,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
) -> (f64, f64, f64) {
    let mut n = 0.0;
    let mut sum_a = 0.0;
    let mut sum_b = 0.0;
    for y in y0..y1 {
        let row = (y * stride) as usize;
        for x in x0..x1 {
            let idx = row + x as usize;
            sum_a += a[idx];
            sum_b += b[idx];
            n += 1.0;
        }
    }
    if n == 0.0 {
        return (0.0, 0.0, 1.0);
    }
    let mu_a = sum_a / n;
    let mu_b = sum_b / n;

    let mut var_a = 0.0;
    let mut var_b = 0.0;
    let mut cov_ab = 0.0;
    for y in y0..y1 {
        let row = (y * stride) as usize;
        for x in x0..x1 {
            let idx = row + x as usize;
            let da = a[idx] - mu_a;
            let db = b[idx] - mu_b;
            var_a += da * da;
            var_b += db * db;
            cov_ab += da * db;
        }
    }
    if n > 1.0 {
        let denom = n - 1.0;
        var_a /= denom;
        var_b /= denom;
        cov_ab /= denom;
    }

    let num = (2.0 * mu_a * mu_b + SSIM_C1) * (2.0 * cov_ab + SSIM_C2);
    let den = (mu_a * mu_a + mu_b * mu_b + SSIM_C1) * (var_a + var_b + SSIM_C2);
    let ssim = if den == 0.0 { 1.0 } else { num / den };
    (var_a, var_b, ssim)
}

/// Computes the percentage (`0.0..=100.0`) of pixels differing by more than `PIXEL_DELTA_THRESHOLD`.
pub fn compute_pixel_diff_pct(a: &RgbaImage, b: &RgbaImage) -> f64 {
    if a.dimensions() != b.dimensions() || a.is_empty() {
        return 100.0;
    }
    let total = (a.width() as usize) * (a.height() as usize);
    let mut changed = 0usize;
    for (pa, pb) in a.pixels().zip(b.pixels()) {
        if pixel_max_delta(*pa, *pb) > PIXEL_DELTA_THRESHOLD {
            changed += 1;
        }
    }
    (changed as f64) * 100.0 / (total as f64)
}

fn pixel_max_delta(a: Rgba<u8>, b: Rgba<u8>) -> i16 {
    let dr = (i16::from(a[0]) - i16::from(b[0])).abs();
    let dg = (i16::from(a[1]) - i16::from(b[1])).abs();
    let db = (i16::from(a[2]) - i16::from(b[2])).abs();
    dr.max(dg).max(db)
}

/// Computes symmetric token Dice similarity (`0.0..=1.0`) between two normalized page strings.
pub fn compute_text_similarity(a: &str, b: &str) -> f64 {
    if a == b {
        return 1.0;
    }
    let tokens_a: Vec<&str> = a.split_whitespace().collect();
    let tokens_b: Vec<&str> = b.split_whitespace().collect();
    if tokens_a.is_empty() && tokens_b.is_empty() {
        return 1.0;
    }
    if tokens_a.is_empty() || tokens_b.is_empty() {
        return 0.0;
    }

    let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
    for tok in &tokens_a {
        *counts.entry(*tok).or_insert(0) += 1;
    }
    let mut matches = 0usize;
    for tok in &tokens_b {
        if let Some(c) = counts.get_mut(*tok)
            && *c > 0
        {
            *c -= 1;
            matches += 1;
        }
    }
    (2.0 * (matches as f64)) / ((tokens_a.len() + tokens_b.len()) as f64)
}

fn write_diff_png(
    a: &RgbaImage,
    b: &RgbaImage,
    diff_dir: &Path,
    report_root: &Path,
    page_idx: usize,
) -> Result<String, String> {
    fs::create_dir_all(diff_dir)
        .map_err(|err| format!("create diff dir `{}`: {err}", diff_dir.display()))?;

    let w = a.width();
    let h = a.height();
    let gap = 4u32;
    let total_w = w.saturating_mul(3).saturating_add(gap * 2);
    let mut canvas = RgbaImage::from_pixel(total_w, h, Rgba([220, 224, 230, 255]));

    for y in 0..h {
        for x in 0..w {
            let pa = *a.get_pixel(x, y);
            let pb = *b.get_pixel(x, y);
            canvas.put_pixel(x, y, pa);
            canvas.put_pixel(x + w + gap, y, pb);
            let overlay = if pixel_max_delta(pa, pb) > PIXEL_DELTA_THRESHOLD {
                Rgba([220, 32, 32, 255])
            } else {
                let l = ((u16::from(pa[0]) + u16::from(pa[1]) + u16::from(pa[2])) / 3) as u8;
                let faded = 180 + (l / 4);
                Rgba([faded, faded, faded, 255])
            };
            canvas.put_pixel(x + (w + gap) * 2, y, overlay);
        }
    }

    let file_path: PathBuf = diff_dir.join(format!("page-{}.png", page_idx + 1));
    canvas
        .save(&file_path)
        .map_err(|err| format!("save diff png `{}`: {err}", file_path.display()))?;

    let rel = file_path
        .strip_prefix(report_root)
        .unwrap_or(&file_path)
        .to_string_lossy()
        .replace('\\', "/");
    Ok(rel)
}
