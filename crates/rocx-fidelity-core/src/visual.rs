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
const LINE_Y_CLUSTER_TOLERANCE_PT: f64 = 2.5;
const MIN_UNIQUE_LINE_NON_WS_CHARS: usize = 12;
const MAX_SHIFT_SAMPLES: usize = 5;
const MAX_SAMPLE_TEXT_CHARS: usize = 80;

const fn default_true() -> bool {
    true
}

/// Extracted horizontal text line bounding coordinates on one PDF page (points).
#[derive(Debug, Clone, PartialEq)]
pub struct PositionedLine {
    pub page_index: usize,
    pub min_x_pt: f64,
    pub max_x_pt: f64,
    pub y_pt: f64,
    pub text: String,
}

/// Diagnostic sample reporting a uniquely matched line whose horizontal alignment shifted.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineXShiftSample {
    pub text: String,
    pub baseline_page: usize,
    pub roundtrip_page: usize,
    pub baseline_x_pt: f64,
    pub roundtrip_x_pt: f64,
    pub effective_shift_pt: f64,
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
    #[serde(default)]
    pub max_line_x_shift_pt: f64,
    #[serde(default)]
    pub shifted_line_count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shifted_line_samples: Vec<LineXShiftSample>,
    pub pages: Vec<PageComparison>,
}

/// Parameters controlling PDF visual comparison and diff image output.
pub struct VisualCompareOptions<'a> {
    pub dpi: u32,
    pub ssim_floor: f64,
    pub worst_tile_ssim_floor: f64,
    pub max_x_shift_pt: f64,
    pub save_all_diffs: bool,
    pub diff_dir: &'a Path,
    pub report_root: &'a Path,
}

const MAX_RASTERIZED_PDF_BYTES: usize = 2 * 1024 * 1024 * 1024;

fn charge_raster_budget(
    total_bytes: &mut usize,
    width: u32,
    height: u32,
    page_idx: usize,
) -> Result<(), String> {
    let page_bytes = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| format!("raster buffer size overflow on page {}", page_idx + 1))?;
    let next = total_bytes
        .checked_add(page_bytes)
        .ok_or_else(|| format!("raster memory budget overflow on page {}", page_idx + 1))?;
    if next > MAX_RASTERIZED_PDF_BYTES {
        return Err(format!(
            "rasterized PDF exceeds {MAX_RASTERIZED_PDF_BYTES}-byte memory budget at page {}",
            page_idx + 1
        ));
    }
    *total_bytes = next;
    Ok(())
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
    let mut est_bytes = 0_usize;
    for (idx, page) in pages.iter().enumerate() {
        let (w_pt, h_pt) = page.render_dimensions();
        let est_w = (w_pt * scale).ceil().clamp(0.0, f32::from(u16::MAX)) as u32;
        let est_h = (h_pt * scale).ceil().clamp(0.0, f32::from(u16::MAX)) as u32;
        charge_raster_budget(&mut est_bytes, est_w, est_h, idx)?;
    }

    let cache = RenderCache::new();
    let interp_settings = InterpreterSettings::default();
    let render_settings = RenderSettings::default();
    let pixmap_settings = PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: WHITE,
    };

    let mut total_bytes = 0_usize;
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
        charge_raster_budget(&mut total_bytes, width, height, idx)?;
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

/// Extracts normalized page texts and positioned horizontal text lines from `pdf_bytes`.
pub fn extract_pdf_page_texts_and_lines(
    pdf_bytes: &[u8],
) -> Result<(Vec<String>, Vec<PositionedLine>), String> {
    let pdf = Pdf::new(Arc::new(pdf_bytes.to_vec()))
        .map_err(|err| format!("failed to parse PDF for text extraction: {err:?}"))?;
    let cache = InterpreterCache::new();
    let settings = InterpreterSettings::default();
    let mut texts = Vec::with_capacity(pdf.pages().len());
    let mut lines = Vec::new();

    for (page_index, page) in pdf.pages().iter().enumerate() {
        let (w, h) = page.render_dimensions();
        let initial_transform = Affine::new(page.initial_transform(true).as_coeffs());
        let bbox = Rect::new(0.0, 0.0, f64::from(w).max(1.0), f64::from(h).max(1.0));
        let mut ctx = Context::new(
            initial_transform,
            bbox,
            &cache,
            pdf.xref(),
            settings.clone(),
        );
        let mut collector = TextCollectorDevice::default();
        interpret_page(page, &mut ctx, &mut collector);
        texts.push(normalize_text(&collector.text));
        lines.extend(cluster_page_fragments(page_index, collector.fragments));
    }
    Ok((texts, lines))
}

#[derive(Debug, Clone)]
struct GlyphLineFragment {
    min_x_pt: f64,
    max_x_pt: f64,
    y_pt: f64,
    text: String,
}

#[derive(Default)]
struct TextCollectorDevice {
    text: String,
    fragments: Vec<GlyphLineFragment>,
}

#[derive(Default)]
struct FragAccumulator {
    text: String,
    min_x: f64,
    max_x: f64,
    y_sum: f64,
    count: usize,
}

impl FragAccumulator {
    fn reset(&mut self) {
        self.min_x = f64::INFINITY;
        self.max_x = f64::NEG_INFINITY;
        self.y_sum = 0.0;
        self.count = 0;
    }

    fn flush(&mut self, out: &mut Vec<GlyphLineFragment>) {
        if self.count > 0 {
            push_fragment(
                out,
                &mut self.text,
                self.min_x,
                self.max_x,
                self.y_sum / (self.count as f64),
            );
            self.reset();
        }
    }

    fn push_piece(&mut self, piece: &str, xf: Affine, out: &mut Vec<GlyphLineFragment>) {
        if !is_horizontal_glyph_transform(&xf) {
            return;
        }
        let pos = xf.translation();
        if !pos.x.is_finite() || !pos.y.is_finite() {
            return;
        }
        if !piece.trim().is_empty() {
            if self.count > 0
                && (pos.y - (self.y_sum / (self.count as f64))).abs() > LINE_Y_CLUSTER_TOLERANCE_PT
            {
                self.flush(out);
            }
            self.min_x = self.min_x.min(pos.x);
            self.max_x = self.max_x.max(pos.x);
            self.y_sum += pos.y;
            self.count += 1;
            self.text.push_str(piece);
        } else if !self.text.is_empty() {
            self.text.push_str(piece);
        }
    }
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
        props: DrawProps<'a>,
        draw_mode: &DrawMode,
    ) {
        if matches!(draw_mode, DrawMode::Invisible) {
            return;
        }
        let mut run_text = String::new();
        let mut frag = FragAccumulator {
            min_x: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            ..FragAccumulator::default()
        };

        for glyph in glyph_run.glyphs() {
            let mut ch_buf = [0u8; 4];
            let owned: Option<String>;
            let piece: &str = match glyph.as_unicode() {
                Some(BfString::Char(ch)) if ch != '\0' => ch.encode_utf8(&mut ch_buf),
                Some(BfString::String(s)) if !s.is_empty() && !s.contains('\0') => {
                    owned = Some(s);
                    owned.as_deref().unwrap_or("")
                }
                _ => continue,
            };
            run_text.push_str(piece);
            frag.push_piece(
                piece,
                props.transform * glyph.transform(),
                &mut self.fragments,
            );
        }
        frag.flush(&mut self.fragments);
        if !run_text.trim().is_empty() {
            if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
                self.text.push(' ');
            }
            self.text.push_str(run_text.trim());
        }
    }
}

fn is_horizontal_glyph_transform(xf: &Affine) -> bool {
    let [a, b, c, d, _, _] = xf.as_coeffs();
    b.abs() <= a.abs().max(1e-9) * 0.25 && c.abs() <= d.abs().max(1e-9) * 0.25
}

fn push_fragment(
    out: &mut Vec<GlyphLineFragment>,
    frag_text: &mut String,
    min_x_pt: f64,
    max_x_pt: f64,
    y_pt: f64,
) {
    let trimmed = frag_text.trim();
    if !trimmed.is_empty() && min_x_pt.is_finite() && max_x_pt.is_finite() {
        out.push(GlyphLineFragment {
            min_x_pt,
            max_x_pt: max_x_pt.max(min_x_pt),
            y_pt,
            text: trimmed.to_owned(),
        });
    }
    frag_text.clear();
}

fn cluster_page_fragments(
    page_index: usize,
    fragments: Vec<GlyphLineFragment>,
) -> Vec<PositionedLine> {
    struct Band {
        y_sum: f64,
        count: usize,
        frags: Vec<GlyphLineFragment>,
    }

    let mut bands: Vec<Band> = Vec::new();
    for frag in fragments {
        if let Some(band) = bands.iter_mut().find(|b| {
            (frag.y_pt - (b.y_sum / (b.count as f64))).abs() <= LINE_Y_CLUSTER_TOLERANCE_PT
        }) {
            band.y_sum += frag.y_pt;
            band.count += 1;
            band.frags.push(frag);
        } else {
            bands.push(Band {
                y_sum: frag.y_pt,
                count: 1,
                frags: vec![frag],
            });
        }
    }

    let mut lines = Vec::with_capacity(bands.len());
    for mut band in bands {
        band.frags.sort_by(|a, b| a.min_x_pt.total_cmp(&b.min_x_pt));
        let mut combined = String::new();
        let mut min_x = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        for frag in &band.frags {
            min_x = min_x.min(frag.min_x_pt);
            max_x = max_x.max(frag.max_x_pt);
            if !combined.is_empty() {
                combined.push(' ');
            }
            combined.push_str(&frag.text);
        }
        let normalized = normalize_text(&combined);
        if !normalized.is_empty() {
            lines.push(PositionedLine {
                page_index,
                min_x_pt: min_x,
                max_x_pt: max_x,
                y_pt: band.y_sum / (band.count as f64),
                text: normalized,
            });
        }
    }
    lines
}

/// Detects horizontal alignment shifts across uniquely occurring lines (`>= 12` non-whitespace chars),
/// matching lines across page boundaries so page-count offsets do not mask indent bugs.
pub fn compute_line_x_shifts(
    base_lines: &[PositionedLine],
    rt_lines: &[PositionedLine],
    threshold_pt: f64,
) -> (f64, usize, Vec<LineXShiftSample>) {
    use std::collections::HashMap;

    let mut base_unique: HashMap<&str, Option<&PositionedLine>> = HashMap::new();
    for line in base_lines {
        let non_ws = line.text.chars().filter(|c| !c.is_whitespace()).count();
        if non_ws < MIN_UNIQUE_LINE_NON_WS_CHARS {
            continue;
        }
        base_unique
            .entry(line.text.as_str())
            .and_modify(|slot| *slot = None)
            .or_insert(Some(line));
    }

    let mut rt_unique: HashMap<&str, Option<&PositionedLine>> = HashMap::new();
    for line in rt_lines {
        let non_ws = line.text.chars().filter(|c| !c.is_whitespace()).count();
        if non_ws < MIN_UNIQUE_LINE_NON_WS_CHARS {
            continue;
        }
        rt_unique
            .entry(line.text.as_str())
            .and_modify(|slot| *slot = None)
            .or_insert(Some(line));
    }

    let mut max_shift = 0.0f64;
    let mut shifted_count = 0usize;
    let mut samples = Vec::new();

    for (text, base_opt) in &base_unique {
        let Some(base) = base_opt else {
            continue;
        };
        let Some(Some(rt)) = rt_unique.get(text) else {
            continue;
        };
        let dx0 = (rt.min_x_pt - base.min_x_pt).abs();
        let base_mid = (base.min_x_pt + base.max_x_pt) * 0.5;
        let rt_mid = (rt.min_x_pt + rt.max_x_pt) * 0.5;
        let dmid = (rt_mid - base_mid).abs();
        let dx1 = (rt.max_x_pt - base.max_x_pt).abs();
        let effective_shift = dx0.min(dmid).min(dx1);
        max_shift = max_shift.max(effective_shift);
        if effective_shift > threshold_pt {
            shifted_count += 1;
            let sample_text: String = text.chars().take(MAX_SAMPLE_TEXT_CHARS).collect();
            samples.push(LineXShiftSample {
                text: sample_text,
                baseline_page: base.page_index + 1,
                roundtrip_page: rt.page_index + 1,
                baseline_x_pt: base.min_x_pt,
                roundtrip_x_pt: rt.min_x_pt,
                effective_shift_pt: effective_shift,
            });
        }
    }

    samples.sort_by(|a, b| {
        b.effective_shift_pt
            .total_cmp(&a.effective_shift_pt)
            .then_with(|| a.baseline_page.cmp(&b.baseline_page))
            .then_with(|| a.text.cmp(&b.text))
    });
    samples.truncate(MAX_SHIFT_SAMPLES);
    (max_shift, shifted_count, samples)
}

/// Collapses runs of whitespace into single spaces.
pub fn normalize_text(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Extracts all normalized text across every page of `pdf_bytes` joined by single spaces.
pub fn extract_pdf_all_text(pdf_bytes: &[u8]) -> Result<String, String> {
    let (texts, _) = extract_pdf_page_texts_and_lines(pdf_bytes)?;
    let joined = texts
        .into_iter()
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    Ok(normalize_text(&joined))
}

/// Pre-rasterized baseline PDF pages, extracted text, and positioned lines cached per fixture.
#[derive(Debug, Clone)]
pub struct RenderedBaseline {
    pub pages: Vec<RgbaImage>,
    pub texts: Vec<String>,
    pub lines: Vec<PositionedLine>,
}

/// Rasterizes `baseline_pdf` and extracts its page texts and line coordinates once.
pub fn prepare_baseline_pdf(baseline_pdf: &[u8], dpi: u32) -> Result<RenderedBaseline, String> {
    let pages = rasterize_pdf(baseline_pdf, dpi)?;
    let (texts, lines) = extract_pdf_page_texts_and_lines(baseline_pdf)?;
    Ok(RenderedBaseline {
        pages,
        texts,
        lines,
    })
}

/// Compares baseline and roundtrip PDFs visually and textually.
pub fn compare_pdfs(
    baseline_pdf: &[u8],
    roundtrip_pdf: &[u8],
    opts: &VisualCompareOptions<'_>,
) -> Result<VisualComparison, String> {
    let base = prepare_baseline_pdf(baseline_pdf, opts.dpi)?;
    compare_pdf_against_baseline(&base, roundtrip_pdf, opts, None)
}

/// Compares a cached [`RenderedBaseline`] against `roundtrip_pdf`, enforcing an optional diff PNG budget.
pub fn compare_pdf_against_baseline(
    base: &RenderedBaseline,
    roundtrip_pdf: &[u8],
    opts: &VisualCompareOptions<'_>,
    remaining_diff_budget: Option<&mut usize>,
) -> Result<VisualComparison, String> {
    let rt_pages = rasterize_pdf(roundtrip_pdf, opts.dpi)?;
    let (rt_texts, rt_lines) = extract_pdf_page_texts_and_lines(roundtrip_pdf)?;

    let mut visual = compare_rendered_pages_with_budget(
        &base.pages,
        &rt_pages,
        &base.texts,
        &rt_texts,
        opts,
        remaining_diff_budget,
    )?;
    let (max_shift, shifted_count, samples) =
        compute_line_x_shifts(&base.lines, &rt_lines, opts.max_x_shift_pt);
    visual.max_line_x_shift_pt = max_shift;
    visual.shifted_line_count = shifted_count;
    visual.shifted_line_samples = samples;
    Ok(visual)
}

/// Compares pre-rasterized page images and extracted page texts.
pub fn compare_rendered_pages(
    base_pages: &[RgbaImage],
    rt_pages: &[RgbaImage],
    base_texts: &[String],
    rt_texts: &[String],
    opts: &VisualCompareOptions<'_>,
) -> Result<VisualComparison, String> {
    compare_rendered_pages_with_budget(base_pages, rt_pages, base_texts, rt_texts, opts, None)
}

pub fn compare_rendered_pages_with_budget(
    base_pages: &[RgbaImage],
    rt_pages: &[RgbaImage],
    base_texts: &[String],
    rt_texts: &[String],
    opts: &VisualCompareOptions<'_>,
    mut remaining_diff_budget: Option<&mut usize>,
) -> Result<VisualComparison, String> {
    let baseline_has_blank_page = base_pages.iter().any(is_blank_page);
    let mut nonempty_text_pages = 0usize;
    let mut blank_nonempty_text_pages = 0usize;
    for (idx, img) in base_pages.iter().enumerate() {
        let has_text = !base_texts
            .get(idx)
            .map(|s| s.trim())
            .unwrap_or("")
            .is_empty();
        if has_text {
            nonempty_text_pages += 1;
            if is_blank_page(img) {
                blank_nonempty_text_pages += 1;
            }
        }
    }
    let baseline_render_suspect =
        nonempty_text_pages > 0 && blank_nonempty_text_pages == nonempty_text_pages;
    let page_count_match = base_pages.len() == rt_pages.len();
    let common = base_pages.len().min(rt_pages.len());

    let mut pages = Vec::with_capacity(common);
    let mut min_ssim: f64 = if common == 0 { 0.0 } else { 1.0 };
    let mut min_worst_tile_ssim: f64 = if common == 0 { 0.0 } else { 1.0 };
    let mut max_pixel_diff_pct: f64 = 0.0;
    let mut min_text_similarity: f64 = if common == 0 { 0.0 } else { 1.0 };
    let mut all_text_match = page_count_match;
    let mut page_sizes_match = common > 0;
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
        let can_write_diff = match remaining_diff_budget.as_deref_mut() {
            Some(budget) if *budget > 0 => {
                if need_diff_img {
                    *budget -= 1;
                    true
                } else {
                    false
                }
            }
            Some(_) => false,
            None => need_diff_img,
        };
        let diff_image_rel = if can_write_diff {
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
        max_line_x_shift_pt: 0.0,
        shifted_line_count: 0,
        shifted_line_samples: Vec::new(),
        pages,
    })
}

/// Returns `true` when every pixel is pure white (`>= 250` on RGB).
pub fn is_blank_page(img: &RgbaImage) -> bool {
    !img.pixels().any(|p| p[0] < 250 || p[1] < 250 || p[2] < 250)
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
pub fn is_page_size_mismatch(base_w: u32, base_h: u32, rt_w: u32, rt_h: u32, dpi: u32) -> bool {
    let max_px_delta = ((PAGE_SIZE_TOLERANCE_PT / 72.0) * f64::from(dpi.max(1))).ceil() as u32;
    base_w.abs_diff(rt_w) > max_px_delta || base_h.abs_diff(rt_h) > max_px_delta
}

/// Computes mean luminance SSIM over 8x8 blocks (`1.0` for identical images).
pub fn compute_ssim(a: &RgbaImage, b: &RgbaImage) -> f64 {
    compute_ssim_and_worst_tile(a, b, TILE_SIZE_PX).0
}

/// Computes worst luminance SSIM across non-uniform `tile_size x tile_size` tiles.
///
/// Returns `None` when dimensions mismatch, images are empty, or every tile is uniform.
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

#[cfg(test)]
mod tests;
