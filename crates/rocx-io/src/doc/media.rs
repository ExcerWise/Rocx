//! OLE `\x05SummaryInformation` metadata and OfficeArt inline picture extraction for binary `.doc`.

use encoding_rs::WINDOWS_1252;
use rocx_contracts::{ImportWarningKind, ResourceLimits};
use rocx_layout::MAX_IMAGE_BYTES;
use rocx_paint_ir::images::decode_raster_image;
use rocx_store::WarningCollector;

use crate::doc::cfb::{read_u16_le, read_u32_le};
use crate::doc::text::decode_utf16_slice;
use crate::limits::MAX_DOC_IMAGES;
use crate::{CancellationToken, IoError};

/// Extracted OLE SummaryInformation properties.
#[derive(Debug, Clone, Default)]
pub(crate) struct DocCoreMetadata {
    pub(crate) title: Option<String>,
    pub(crate) subject: Option<String>,
    pub(crate) author: Option<String>,
    pub(crate) keywords: Option<String>,
    pub(crate) comments: Option<String>,
}

/// Extracted inline raster image ready for `word/media/`.
#[derive(Debug, Clone)]
pub(crate) struct DocExtractedImage {
    pub(crate) ext: &'static str,
    pub(crate) mime: &'static str,
    pub(crate) bytes: Vec<u8>,
    pub(crate) width_emu: i64,
    pub(crate) height_emu: i64,
}

/// Parses `\x05SummaryInformation` property set stream into [`DocCoreMetadata`].
pub(crate) fn parse_summary_information(stream: &[u8]) -> DocCoreMetadata {
    let mut meta = DocCoreMetadata::default();
    if stream.len() < 48 || read_u16_le(stream, 0) != Some(0xFFFE) {
        return meta;
    }
    let num_sections = read_u32_le(stream, 24).unwrap_or(0);
    if num_sections == 0 {
        return meta;
    }
    let sec_offset = usize::try_from(read_u32_le(stream, 44).unwrap_or(0)).unwrap_or(usize::MAX);
    let Some(sec) = stream.get(sec_offset..) else {
        return meta;
    };
    let prop_count = read_u32_le(sec, 4).unwrap_or(0).min(64) as usize;
    let mut is_utf16 = false;
    let mut raw_props: Vec<(u32, usize)> = Vec::with_capacity(prop_count);
    for i in 0..prop_count {
        let base = 8 + i * 8;
        let Some(pid) = read_u32_le(sec, base) else {
            break;
        };
        let Some(off) = read_u32_le(sec, base + 4).map(|v| v as usize) else {
            break;
        };
        if pid == 1 && read_u32_le(sec, off) == Some(2) && read_u16_le(sec, off + 4) == Some(1200) {
            is_utf16 = true;
        }
        raw_props.push((pid, off));
    }

    for (pid, off) in raw_props {
        let Some(val_type) = read_u32_le(sec, off) else {
            continue;
        };
        let text = match val_type {
            30 => decode_ole_lpstr(&sec[off + 4..], is_utf16),
            31 => decode_ole_lpwstr(&sec[off + 4..]),
            _ => None,
        };
        let Some(cleaned) = text.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()) else {
            continue;
        };
        match pid {
            2 => meta.title = Some(cleaned),
            3 => meta.subject = Some(cleaned),
            4 => meta.author = Some(cleaned),
            5 => meta.keywords = Some(cleaned),
            6 => meta.comments = Some(cleaned),
            _ => {}
        }
    }
    meta
}

fn decode_ole_lpstr(bytes: &[u8], utf16: bool) -> Option<String> {
    let len = usize::try_from(read_u32_le(bytes, 0)?).ok()?;
    let slice = bytes.get(4..4usize.checked_add(len)?)?;
    if utf16 {
        let units: Vec<u16> = slice
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_le_bytes(*p))
            .take_while(|&u| u != 0)
            .collect();
        return Some(decode_utf16_slice(&units));
    }
    let trimmed = slice.split(|&b| b == 0).next().unwrap_or(slice);
    let (decoded, _, _) = WINDOWS_1252.decode(trimmed);
    Some(decoded.into_owned())
}

fn decode_ole_lpwstr(bytes: &[u8]) -> Option<String> {
    let cch = usize::try_from(read_u32_le(bytes, 0)?).ok()?;
    let slice = bytes.get(4..4usize.checked_add(cch.checked_mul(2)?)?)?;
    let units: Vec<u16> = slice
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_le_bytes(*p))
        .take_while(|&u| u != 0)
        .collect();
    Some(decode_utf16_slice(&units))
}

/// Extracts an inline picture from the `Data` stream at `pic_offset` (`PICF` + OfficeArt blip).
pub(crate) fn extract_inline_image(
    data_stream: &[u8],
    pic_offset: u32,
    limits: &ResourceLimits,
    image_count: usize,
    cancel: &CancellationToken,
    warnings: &mut WarningCollector,
) -> Result<Option<DocExtractedImage>, IoError> {
    cancel.check()?;
    if image_count >= MAX_DOC_IMAGES {
        return Err(IoError::LimitExceeded(format!(
            "DOC embedded image count exceeds MAX_DOC_IMAGES ({MAX_DOC_IMAGES})"
        )));
    }
    let off = usize::try_from(pic_offset).unwrap_or(usize::MAX);
    let Some(picf) = data_stream.get(off..) else {
        return Ok(None);
    };
    if picf.len() < 68 {
        return Ok(None);
    }
    let lcb = usize::try_from(read_u32_le(picf, 0).unwrap_or(0)).unwrap_or(0);
    let cb_header = usize::from(read_u16_le(picf, 4).unwrap_or(0));
    let mm = read_u16_le(picf, 6).unwrap_or(0);
    let dxa_goal = i64::from(read_u16_le(picf, 28).unwrap_or(2880).max(120));
    let dya_goal = i64::from(read_u16_le(picf, 30).unwrap_or(2160).max(120));
    let mx = i64::from(read_u16_le(picf, 32).unwrap_or(1000).max(1));
    let my = i64::from(read_u16_le(picf, 34).unwrap_or(1000).max(1));
    let width_emu = dxa_goal * 635 * mx / 1000;
    let height_emu = dya_goal * 635 * my / 1000;

    if lcb <= cb_header || lcb > picf.len() {
        return Ok(None);
    }
    let payload_end = lcb.min(picf.len());
    let payload = &picf[cb_header..payload_end];

    // OfficeArt FBSE + Blip (mm == 0x0066 or inline blip at payload).
    if let Some((ext, mime, img_bytes)) = find_embedded_raster_blip(payload) {
        let cap = limits.max_part_bytes.min(MAX_IMAGE_BYTES);
        if img_bytes.len() > cap {
            return Err(IoError::LimitExceeded(format!(
                "DOC embedded image size {} exceeds cap {cap}",
                img_bytes.len()
            )));
        }
        if decode_raster_image(&img_bytes).is_err() {
            warnings.push(rocx_contracts::ImportWarning {
                kind: ImportWarningKind::UnreadablePart,
                part: Some("Data".to_owned()),
                message: "skipped corrupted raster image in DOC Data stream".to_owned(),
            });
            return Ok(None);
        }
        return Ok(Some(DocExtractedImage {
            ext,
            mime,
            bytes: img_bytes,
            width_emu,
            height_emu,
        }));
    }

    if mm == 8 || mm == 100 || mm == 0x0066 {
        warnings.push(rocx_contracts::ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("Data".to_owned()),
            message: "omitted unsupported legacy WMF/EMF/vector picture in DOC Data stream"
                .to_owned(),
        });
    }
    Ok(None)
}

fn find_embedded_raster_blip(payload: &[u8]) -> Option<(&'static str, &'static str, Vec<u8>)> {
    // Scan bounded OfficeArt records or direct image signatures inside the PICF payload.
    let limit = payload.len().min(MAX_IMAGE_BYTES + 1024);
    let scan = &payload[..limit];
    for pos in 0..scan.len() {
        let tail = &scan[pos..];
        if tail.starts_with(b"\x89PNG\r\n\x1A\n") {
            let end = png_end_offset(tail).unwrap_or(tail.len());
            return Some(("png", "image/png", tail[..end].to_vec()));
        }
        if tail.starts_with(b"\xFF\xD8\xFF") {
            return Some(("jpg", "image/jpeg", tail.to_vec()));
        }
        if tail.starts_with(b"GIF87a") || tail.starts_with(b"GIF89a") {
            return Some(("gif", "image/gif", tail.to_vec()));
        }
        if tail.starts_with(b"BM") && tail.len() >= 14 {
            let declared = read_u32_le(tail, 2).unwrap_or(0) as usize;
            if declared >= 14 && declared <= tail.len() {
                return Some(("bmp", "image/bmp", tail[..declared].to_vec()));
            }
        }
    }
    None
}

fn png_end_offset(png: &[u8]) -> Option<usize> {
    let mut pos = 8usize;
    while pos + 12 <= png.len() {
        let len = usize::try_from(u32::from_be_bytes([
            png[pos],
            png[pos + 1],
            png[pos + 2],
            png[pos + 3],
        ]))
        .ok()?;
        let chunk_type = &png[pos + 4..pos + 8];
        let next = pos.checked_add(12)?.checked_add(len)?;
        if next > png.len() {
            return None;
        }
        if chunk_type == b"IEND" {
            return Some(next);
        }
        pos = next;
    }
    None
}
