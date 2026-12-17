//! Zero-leak raster-only flattened PDF exporter for permanently redacted documents.

use std::panic::{AssertUnwindSafe, catch_unwind};

use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder as _};
use krilla::geom::Size;
use krilla::image::Image as KrillaImage;
use krilla::page::PageSettings;
use krilla::{Data, Document, SerializeSettings};
use rocx_contracts::{Points, RedactionPdfOptions};
use rocx_paint_ir::{MAX_IMAGE_DIMENSION_PX, MAX_RASTER_PIXELS};

use crate::cancel::CancellationToken;
use crate::error::IoError;
use crate::limits::MAX_PDF_PAGES;
use crate::pdf_export::writer::{narrow_finite_f32, panic_message};

/// Pre-rasterized straight-alpha `RGBA8` bitmap for a single page of a flattened PDF.
#[derive(Debug, Clone, PartialEq)]
pub struct FlattenedPageBitmap {
    /// Page width in typographic points (must be finite and positive).
    pub width_pt: f64,
    /// Page height in typographic points (must be finite and positive).
    pub height_pt: f64,
    /// Raster bitmap width in pixels (must be non-zero and `<= MAX_IMAGE_DIMENSION_PX`).
    pub width_px: u32,
    /// Raster bitmap height in pixels (must be non-zero and `<= MAX_IMAGE_DIMENSION_PX`).
    pub height_px: u32,
    /// Tightly packed row-major straight-alpha `RGBA8` bytes (`width_px * height_px * 4`).
    pub rgba8: Vec<u8>,
}

/// Exports pre-rasterized page bitmaps into a zero-leak raster-only PDF document.
///
/// Emits zero fonts, zero glyph runs, zero `/StructTreeRoot`, zero `/Outlines`, zero `/Annots`,
/// and strips `/Info` and XMP metadata when `opts.strip_all_metadata` is `true`.
pub fn export_flattened_redacted_pdf(
    pages: &[FlattenedPageBitmap],
    opts: &RedactionPdfOptions,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, IoError> {
    cancel.check()?;
    opts.validate()?;

    if pages.is_empty() {
        return Err(IoError::PdfExport(
            "cannot export flattened redacted PDF from zero pages".to_owned(),
        ));
    }
    if pages.len() > MAX_PDF_PAGES {
        return Err(IoError::LimitExceeded(format!(
            "flattened PDF page count {} exceeds {MAX_PDF_PAGES}",
            pages.len()
        )));
    }

    let mut validated = Vec::with_capacity(pages.len());
    for (idx, page) in pages.iter().enumerate() {
        cancel.check()?;
        validated.push(validate_flattened_page(idx, page)?);
    }

    match catch_unwind(AssertUnwindSafe(|| {
        render_flattened_pages_inner(pages, &validated, opts, cancel)
    })) {
        Ok(result) => result,
        Err(payload) => Err(IoError::PdfExport(format!(
            "flattened PDF serialization panicked: {}",
            panic_message(payload.as_ref())
        ))),
    }
}

fn validate_flattened_page(
    page_index: usize,
    page: &FlattenedPageBitmap,
) -> Result<(Size, PageSettings), IoError> {
    let width_pt = Points::new_finite(page.width_pt)
        .map_err(|err| IoError::PdfExport(err.to_string()))?
        .value();
    let height_pt = Points::new_finite(page.height_pt)
        .map_err(|err| IoError::PdfExport(err.to_string()))?
        .value();
    if width_pt <= 0.0 || height_pt <= 0.0 {
        return Err(IoError::PdfExport(format!(
            "flattened page {page_index} dimensions must be positive: width_pt={}, height_pt={}",
            page.width_pt, page.height_pt
        )));
    }

    let (Some(width_f32), Some(height_f32)) =
        (narrow_finite_f32(width_pt), narrow_finite_f32(height_pt))
    else {
        return Err(IoError::PdfExport(format!(
            "flattened page {page_index} dimensions overflow f32: width_pt={width_pt}, height_pt={height_pt}"
        )));
    };
    let size = Size::from_wh(width_f32, height_f32).ok_or_else(|| {
        IoError::PdfExport(format!(
            "flattened page {page_index} dimensions must be finite and positive: width_pt={width_pt}, height_pt={height_pt}"
        ))
    })?;
    let settings = PageSettings::from_wh(width_f32, height_f32).ok_or_else(|| {
        IoError::PdfExport(format!(
            "flattened page {page_index} settings invalid: width_pt={width_pt}, height_pt={height_pt}"
        ))
    })?;

    if page.width_px == 0 || page.height_px == 0 {
        return Err(IoError::PdfExport(format!(
            "flattened page {page_index} bitmap must have non-zero width and height"
        )));
    }
    if page.width_px > MAX_IMAGE_DIMENSION_PX || page.height_px > MAX_IMAGE_DIMENSION_PX {
        return Err(IoError::LimitExceeded(format!(
            "flattened page {page_index} dimensions {}x{} exceed max edge {MAX_IMAGE_DIMENSION_PX}",
            page.width_px, page.height_px
        )));
    }
    let pixels = u64::from(page.width_px).saturating_mul(u64::from(page.height_px));
    if pixels > MAX_RASTER_PIXELS {
        return Err(IoError::LimitExceeded(format!(
            "flattened page {page_index} pixel count {pixels} exceeds {MAX_RASTER_PIXELS}"
        )));
    }
    let expected = usize::try_from(pixels)
        .ok()
        .and_then(|p| p.checked_mul(4))
        .ok_or_else(|| {
            IoError::PdfExport(format!(
                "flattened page {page_index} RGBA8 buffer size overflow"
            ))
        })?;
    if page.rgba8.len() != expected {
        return Err(IoError::PdfExport(format!(
            "flattened page {page_index} RGBA8 byte length {} does not match {}x{} ({expected} bytes)",
            page.rgba8.len(),
            page.width_px,
            page.height_px
        )));
    }

    Ok((size, settings))
}

fn encode_rgba_to_png(page: &FlattenedPageBitmap) -> Result<Vec<u8>, IoError> {
    let mut png_bytes = Vec::new();
    PngEncoder::new(&mut png_bytes)
        .write_image(
            &page.rgba8,
            page.width_px,
            page.height_px,
            ExtendedColorType::Rgba8,
        )
        .map_err(|err| {
            IoError::PdfExport(format!(
                "failed to encode flattened page bitmap to PNG: {err}"
            ))
        })?;
    Ok(png_bytes)
}

fn render_flattened_pages_inner(
    pages: &[FlattenedPageBitmap],
    validated: &[(Size, PageSettings)],
    opts: &RedactionPdfOptions,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, IoError> {
    let settings = SerializeSettings {
        compress_content_streams: true,
        xmp_metadata: !opts.strip_all_metadata,
        enable_tagging: false,
        ..SerializeSettings::default()
    };
    let mut doc = Document::new_with(settings);

    for (page, (size, page_settings)) in pages.iter().zip(validated.iter()) {
        cancel.check()?;
        let png_bytes = encode_rgba_to_png(page)?;
        let kr_img = KrillaImage::from_png(Data::from(png_bytes), true).map_err(|msg| {
            IoError::PdfExport(format!(
                "failed to decode flattened PNG for PDF page: {msg}"
            ))
        })?;

        let mut pdf_page = doc.start_page_with(page_settings.clone());
        {
            let mut surface = pdf_page.surface();
            surface.draw_image(kr_img, *size);
            surface.finish();
        }
        pdf_page.finish();
    }

    doc.finish()
        .map_err(|err| IoError::PdfExport(format!("krilla flattened PDF error: {err:?}")))
}

#[cfg(test)]
mod tests;
