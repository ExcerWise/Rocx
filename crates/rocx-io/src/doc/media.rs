//! OLE `\x05SummaryInformation` metadata and OfficeArt inline picture extraction for binary `.doc`.

use std::io::Read;

use encoding_rs::WINDOWS_1252;
use flate2::read::ZlibDecoder;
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

const WMF_PLACEABLE_MAGIC: u32 = 0x9AC6_CDD7;
const EMF_SIGNATURE: u32 = 0x464D_4520; // " EMF" in little-endian
const MAX_ODRAW_SCAN_DEPTH: usize = 8;

type ExtractedBlip = (&'static str, &'static str, Vec<u8>);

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
    let dxa_goal = i64::from(read_u16_le(picf, 28).filter(|&v| v > 0).unwrap_or(2880));
    let dya_goal = i64::from(read_u16_le(picf, 30).filter(|&v| v > 0).unwrap_or(2160));
    let mx = i64::from(read_u16_le(picf, 32).unwrap_or(1000).max(1));
    let my = i64::from(read_u16_le(picf, 34).unwrap_or(1000).max(1));
    let crop_l = i64::from(read_u16_le(picf, 36).unwrap_or(0) as i16);
    let crop_t = i64::from(read_u16_le(picf, 38).unwrap_or(0) as i16);
    let crop_r = i64::from(read_u16_le(picf, 40).unwrap_or(0) as i16);
    let crop_b = i64::from(read_u16_le(picf, 42).unwrap_or(0) as i16);
    let eff_w = (dxa_goal - crop_l - crop_r).max(1);
    let eff_h = (dya_goal - crop_t - crop_b).max(1);
    let width_emu = (eff_w * 635 * mx / 1000).max(635);
    let height_emu = (eff_h * 635 * my / 1000).max(635);

    if lcb <= cb_header || lcb > picf.len() {
        return Ok(None);
    }
    let payload_end = lcb.min(picf.len());
    let payload = &picf[cb_header..payload_end];
    let cap = limits.max_part_bytes.min(MAX_IMAGE_BYTES);

    // OfficeArt FBSE + Blip (mm == 0x0066 or inline blip at payload).
    if let Some(blip) = find_embedded_raster_blip(payload) {
        return validate_extracted_image(
            blip, width_emu, height_emu, cap, "raster", warnings,
        );
    }

    if let Some(meta_blip) = find_embedded_metafile_blip(payload, mm, cap)? {
        return validate_extracted_image(
            meta_blip, width_emu, height_emu, cap, "metafile", warnings,
        );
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

fn validate_extracted_image(
    (ext, mime, img_bytes): ExtractedBlip,
    width_emu: i64,
    height_emu: i64,
    cap: usize,
    kind_label: &str,
    warnings: &mut WarningCollector,
) -> Result<Option<DocExtractedImage>, IoError> {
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
            message: format!("skipped corrupted {kind_label} image in DOC Data stream"),
        });
        return Ok(None);
    }
    Ok(Some(DocExtractedImage {
        ext,
        mime,
        bytes: img_bytes,
        width_emu,
        height_emu,
    }))
}

fn find_embedded_metafile_blip(
    payload: &[u8],
    mm: u16,
    cap: usize,
) -> Result<Option<ExtractedBlip>, IoError> {
    // MM_SHAPEFILE (0x0066) may prepend a 1-byte cch + cch filename bytes before OfficeArt records.
    if mm == 0x0066 && !payload.is_empty() {
        let skip = 1usize.saturating_add(usize::from(payload[0]));
        if let Some(rest) = payload.get(skip..)
            && let Some(found) = scan_odraw_metafile(rest, cap, 0)?
        {
            return Ok(Some(found));
        }
    }
    if let Some(found) = scan_odraw_metafile(payload, cap, 0)? {
        return Ok(Some(found));
    }
    // Legacy non-OfficeArt metafiles (e.g. mm == 7 / mm == 8) place WMF/EMF directly in payload.
    if is_wmf_header(payload) {
        if payload.len() > cap {
            return Err(IoError::LimitExceeded(format!(
                "DOC metafile payload size {} exceeds cap {cap}",
                payload.len()
            )));
        }
        return Ok(Some(("wmf", "image/x-wmf", payload.to_vec())));
    }
    if is_emf_header(payload) {
        if payload.len() > cap {
            return Err(IoError::LimitExceeded(format!(
                "DOC metafile payload size {} exceeds cap {cap}",
                payload.len()
            )));
        }
        return Ok(Some(("emf", "image/x-emf", payload.to_vec())));
    }
    Ok(None)
}

fn scan_odraw_metafile(
    buf: &[u8],
    cap: usize,
    depth: usize,
) -> Result<Option<ExtractedBlip>, IoError> {
    if depth > MAX_ODRAW_SCAN_DEPTH {
        return Ok(None);
    }
    let mut pos = 0usize;
    while pos + 8 <= buf.len() {
        let ver_inst = read_u16_le(buf, pos).unwrap_or(0);
        let rec_type = read_u16_le(buf, pos + 2).unwrap_or(0);
        let rec_len = usize::try_from(read_u32_le(buf, pos + 4).unwrap_or(0)).unwrap_or(usize::MAX);
        let Some(body_end) = pos.checked_add(8).and_then(|s| s.checked_add(rec_len)) else {
            break;
        };
        if body_end > buf.len() {
            break;
        }
        let body = &buf[pos + 8..body_end];
        let ver = ver_inst & 0x000F;
        let inst = ver_inst >> 4;
        if ver == 0x000F {
            if let Some(found) = scan_odraw_metafile(body, cap, depth + 1)? {
                return Ok(Some(found));
            }
        } else if rec_type == 0xF007 && body.len() >= 36 {
            let cb_name = usize::from(body[33]);
            if let Some(embedded) = body.get(36 + cb_name..)
                && let Some(found) = scan_odraw_metafile(embedded, cap, depth + 1)?
            {
                return Ok(Some(found));
            }
        } else if matches!(rec_type, 0xF01A | 0xF01B)
            && let Some(found) = decode_odraw_metafile_blip(rec_type, inst, body, cap)?
        {
            return Ok(Some(found));
        }
        pos = body_end;
    }
    Ok(None)
}

fn decode_odraw_metafile_blip(
    rec_type: u16,
    inst: u16,
    body: &[u8],
    cap: usize,
) -> Result<Option<ExtractedBlip>, IoError> {
    let has_uid2 = (rec_type == 0xF01A && inst == 0x03D5) || (rec_type == 0xF01B && inst == 0x0217);
    let hdr_off = if has_uid2 { 32 } else { 16 };
    if body.len() < hdr_off + 34 {
        return Ok(None);
    }
    let hdr = &body[hdr_off..];
    let cb = usize::try_from(read_u32_le(hdr, 0).unwrap_or(0)).unwrap_or(usize::MAX);
    if cb > cap {
        return Err(IoError::LimitExceeded(format!(
            "DOC metafile uncompressed size {cb} exceeds cap {cap}"
        )));
    }
    let l = read_u32_le(hdr, 4).unwrap_or(0) as i32;
    let t = read_u32_le(hdr, 8).unwrap_or(0) as i32;
    let r = read_u32_le(hdr, 12).unwrap_or(0) as i32;
    let b = read_u32_le(hdr, 16).unwrap_or(0) as i32;
    let pt_w = read_u32_le(hdr, 20).unwrap_or(0) as i32;
    let cb_save = usize::try_from(read_u32_le(hdr, 28).unwrap_or(0)).unwrap_or(usize::MAX);
    let compression = hdr[32];

    let mut raw = &hdr[34..];
    if cb_save > 0 && cb_save <= raw.len() {
        raw = &raw[..cb_save];
    }
    let Some(out) = decompress_metafile_payload(raw, compression, cap)? else {
        return Ok(None);
    };

    if rec_type == 0xF01B {
        let final_bytes = if !out.starts_with(&WMF_PLACEABLE_MAGIC.to_le_bytes())
            && is_standard_wmf_header(&out)
            && r > l
            && b > t
        {
            wrap_aldus_placeable_wmf(&out, (l, t, r, b), pt_w)
        } else {
            out
        };
        return Ok(Some(("wmf", "image/x-wmf", final_bytes)));
    }
    Ok(Some(("emf", "image/x-emf", out)))
}

fn decompress_metafile_payload(
    raw: &[u8],
    compression: u8,
    cap: usize,
) -> Result<Option<Vec<u8>>, IoError> {
    if compression == 0x00 {
        let mut decoder = ZlibDecoder::new(raw).take((cap as u64).saturating_add(1));
        let mut out = Vec::new();
        if decoder.read_to_end(&mut out).is_err() {
            return Ok(None);
        }
        if out.len() > cap {
            return Err(IoError::LimitExceeded(format!(
                "DOC metafile decompressed payload exceeds cap {cap}"
            )));
        }
        return Ok(Some(out));
    }
    if compression == 0xFE {
        if raw.len() > cap {
            return Err(IoError::LimitExceeded(format!(
                "DOC metafile payload size {} exceeds cap {cap}",
                raw.len()
            )));
        }
        return Ok(Some(raw.to_vec()));
    }
    Ok(None)
}

fn wrap_aldus_placeable_wmf(raw_wmf: &[u8], bounds: (i32, i32, i32, i32), pt_w: i32) -> Vec<u8> {
    let min_i16 = i32::from(i16::MIN);
    let max_i16 = i32::from(i16::MAX);
    let l16 = bounds.0.clamp(min_i16, max_i16) as i16;
    let t16 = bounds.1.clamp(min_i16, max_i16) as i16;
    let r16 = bounds.2.clamp(min_i16, max_i16) as i16;
    let b16 = bounds.3.clamp(min_i16, max_i16) as i16;
    let inch: u16 = if pt_w > 0 {
        ((f64::from(bounds.2 - bounds.0) * 914_400.0) / f64::from(pt_w))
            .round()
            .clamp(1.0, 65_535.0) as u16
    } else {
        96
    };

    let mut hdr = [0u8; 22];
    hdr[0..4].copy_from_slice(&WMF_PLACEABLE_MAGIC.to_le_bytes());
    hdr[6..8].copy_from_slice(&l16.to_le_bytes());
    hdr[8..10].copy_from_slice(&t16.to_le_bytes());
    hdr[10..12].copy_from_slice(&r16.to_le_bytes());
    hdr[12..14].copy_from_slice(&b16.to_le_bytes());
    hdr[14..16].copy_from_slice(&inch.to_le_bytes());
    let mut checksum = 0u16;
    for chunk in hdr[0..20].as_chunks::<2>().0 {
        checksum ^= u16::from_le_bytes(*chunk);
    }
    hdr[20..22].copy_from_slice(&checksum.to_le_bytes());

    let mut wrapped = Vec::with_capacity(22 + raw_wmf.len());
    wrapped.extend_from_slice(&hdr);
    wrapped.extend_from_slice(raw_wmf);
    wrapped
}

fn is_standard_wmf_header(bytes: &[u8]) -> bool {
    if bytes.len() < 18 {
        return false;
    }
    let mtype = read_u16_le(bytes, 0).unwrap_or(0);
    let hdr_words = read_u16_le(bytes, 2).unwrap_or(0);
    let version = read_u16_le(bytes, 4).unwrap_or(0);
    matches!(mtype, 1 | 2) && hdr_words == 9 && matches!(version, 0x0100 | 0x0300)
}

fn is_wmf_header(bytes: &[u8]) -> bool {
    bytes.starts_with(&WMF_PLACEABLE_MAGIC.to_le_bytes()) || is_standard_wmf_header(bytes)
}

fn is_emf_header(bytes: &[u8]) -> bool {
    bytes.len() >= 88
        && read_u32_le(bytes, 0) == Some(1)
        && read_u32_le(bytes, 4).is_some_and(|sz| sz >= 88)
        && read_u32_le(bytes, 40) == Some(EMF_SIGNATURE)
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

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use rocx_contracts::{ImportWarningKind, ResourceLimits};
    use rocx_store::WarningCollector;

    use super::extract_inline_image;
    use crate::CancellationToken;

    fn minimal_std_wmf() -> Vec<u8> {
        let mut out = Vec::with_capacity(24);
        out.extend_from_slice(&1u16.to_le_bytes()); // memory metafile
        out.extend_from_slice(&9u16.to_le_bytes()); // header size in words
        out.extend_from_slice(&0x0300u16.to_le_bytes());
        out.extend_from_slice(&12u32.to_le_bytes()); // total words (24 bytes)
        out.extend_from_slice(&0u16.to_le_bytes()); // num objects
        out.extend_from_slice(&3u32.to_le_bytes()); // max record words
        out.extend_from_slice(&0u16.to_le_bytes()); // num params
        // META_EOF
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    fn minimal_emf() -> Vec<u8> {
        let mut out = vec![0u8; 108];
        out[0..4].copy_from_slice(&1u32.to_le_bytes()); // EMR_HEADER
        out[4..8].copy_from_slice(&88u32.to_le_bytes());
        out[8..12].copy_from_slice(&0i32.to_le_bytes());
        out[12..16].copy_from_slice(&0i32.to_le_bytes());
        out[16..20].copy_from_slice(&100i32.to_le_bytes());
        out[20..24].copy_from_slice(&50i32.to_le_bytes());
        out[24..28].copy_from_slice(&0i32.to_le_bytes());
        out[28..32].copy_from_slice(&0i32.to_le_bytes());
        out[32..36].copy_from_slice(&2540i32.to_le_bytes());
        out[36..40].copy_from_slice(&1270i32.to_le_bytes());
        out[40..44].copy_from_slice(&0x464D_4520u32.to_le_bytes());
        out[44..48].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        out[48..52].copy_from_slice(&108u32.to_le_bytes());
        out[52..56].copy_from_slice(&2u32.to_le_bytes());
        out[56..58].copy_from_slice(&1u16.to_le_bytes());
        // EMR_EOF (type 14, size 20)
        out[88..92].copy_from_slice(&14u32.to_le_bytes());
        out[92..96].copy_from_slice(&20u32.to_le_bytes());
        out[96..100].copy_from_slice(&0u32.to_le_bytes());
        out[100..104].copy_from_slice(&16u32.to_le_bytes());
        out[104..108].copy_from_slice(&20u32.to_le_bytes());
        out
    }

    fn zlib_compress(data: &[u8]) -> Vec<u8> {
        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    fn build_odraw_metafile_blip(
        rec_type: u16,
        inst: u16,
        cb_declared: u32,
        bounds: (i32, i32, i32, i32),
        pt_w: i32,
        compression: u8,
        raw_payload: &[u8],
    ) -> Vec<u8> {
        let has_uid2 = (rec_type == 0xF01A && inst == 0x03D5) || (rec_type == 0xF01B && inst == 0x0217);
        let mut body = vec![0xAAu8; if has_uid2 { 32 } else { 16 }];
        body.extend_from_slice(&cb_declared.to_le_bytes());
        body.extend_from_slice(&bounds.0.to_le_bytes());
        body.extend_from_slice(&bounds.1.to_le_bytes());
        body.extend_from_slice(&bounds.2.to_le_bytes());
        body.extend_from_slice(&bounds.3.to_le_bytes());
        body.extend_from_slice(&pt_w.to_le_bytes());
        body.extend_from_slice(&914_400i32.to_le_bytes());
        body.extend_from_slice(&u32::try_from(raw_payload.len()).unwrap().to_le_bytes());
        body.push(compression);
        body.push(254); // filter = NONE
        body.extend_from_slice(raw_payload);

        let mut rec = Vec::with_capacity(8 + body.len());
        let ver_inst = inst << 4;
        rec.extend_from_slice(&ver_inst.to_le_bytes());
        rec.extend_from_slice(&rec_type.to_le_bytes());
        rec.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
        rec.extend_from_slice(&body);
        rec
    }

    fn wrap_fbse(blip_record: &[u8]) -> Vec<u8> {
        let mut body = vec![0u8; 36];
        body[0] = 3; // WMF
        body[33] = 0; // cbName
        body.extend_from_slice(blip_record);
        let mut rec = Vec::with_capacity(8 + body.len());
        let ver_inst = (3u16 << 4) | 2;
        rec.extend_from_slice(&ver_inst.to_le_bytes());
        rec.extend_from_slice(&0xF007u16.to_le_bytes());
        rec.extend_from_slice(&u32::try_from(body.len()).unwrap().to_le_bytes());
        rec.extend_from_slice(&body);
        rec
    }

    fn wrap_picf(mm: u16, dxa: u16, dya: u16, crop: (i16, i16, i16, i16), payload: &[u8]) -> Vec<u8> {
        let lcb = 68usize + payload.len();
        let mut picf = vec![0u8; lcb];
        picf[0..4].copy_from_slice(&u32::try_from(lcb).unwrap().to_le_bytes());
        picf[4..6].copy_from_slice(&68u16.to_le_bytes());
        picf[6..8].copy_from_slice(&mm.to_le_bytes());
        picf[28..30].copy_from_slice(&dxa.to_le_bytes());
        picf[30..32].copy_from_slice(&dya.to_le_bytes());
        picf[32..34].copy_from_slice(&1000u16.to_le_bytes());
        picf[34..36].copy_from_slice(&1000u16.to_le_bytes());
        picf[36..38].copy_from_slice(&crop.0.to_le_bytes());
        picf[38..40].copy_from_slice(&crop.1.to_le_bytes());
        picf[40..42].copy_from_slice(&crop.2.to_le_bytes());
        picf[42..44].copy_from_slice(&crop.3.to_le_bytes());
        picf[68..].copy_from_slice(payload);
        picf
    }

    #[test]
    fn extracts_compressed_wmf_from_fbse_and_wraps_placeable_header() {
        let raw_wmf = minimal_std_wmf();
        let compressed = zlib_compress(&raw_wmf);
        let blip = build_odraw_metafile_blip(
            0xF01B,
            0x0216,
            u32::try_from(raw_wmf.len()).unwrap(),
            (0, 0, 592, 24),
            5_638_680,
            0x00,
            &compressed,
        );
        let picf = wrap_picf(100, 8880, 360, (0, 0, 0, 0), &wrap_fbse(&blip));
        let mut warnings = WarningCollector::new(16);
        let img = extract_inline_image(
            &picf,
            0,
            &ResourceLimits::default(),
            0,
            &CancellationToken::new(),
            &mut warnings,
        )
        .unwrap()
        .expect("WMF extracted");

        assert_eq!(img.ext, "wmf");
        assert_eq!(img.mime, "image/x-wmf");
        assert!(img.bytes.starts_with(&0x9AC6_CDD7u32.to_le_bytes()));
        assert_eq!(img.width_emu, 8880 * 635);
        assert_eq!(img.height_emu, 360 * 635);
        assert!(warnings.is_empty());
    }

    #[test]
    fn extracts_uncompressed_wmf_with_uid2_and_applies_picf_crop() {
        let raw_wmf = minimal_std_wmf();
        let blip = build_odraw_metafile_blip(
            0xF01B,
            0x0217,
            u32::try_from(raw_wmf.len()).unwrap(),
            (0, 0, 200, 100),
            914_400,
            0xFE,
            &raw_wmf,
        );
        let picf = wrap_picf(100, 2000, 1000, (100, 50, 200, 150), &blip);
        let mut warnings = WarningCollector::new(16);
        let img = extract_inline_image(
            &picf,
            0,
            &ResourceLimits::default(),
            0,
            &CancellationToken::new(),
            &mut warnings,
        )
        .unwrap()
        .expect("uncompressed WMF with uid2 extracted");

        assert_eq!(img.ext, "wmf");
        assert_eq!(img.width_emu, 1700 * 635);
        assert_eq!(img.height_emu, 800 * 635);
    }

    #[test]
    fn extracts_compressed_emf_variants_and_prefixed_mm_shapefile() {
        let raw_emf = minimal_emf();
        let compressed = zlib_compress(&raw_emf);
        for inst in [0x03D4u16, 0x03D5u16] {
            let blip = build_odraw_metafile_blip(
                0xF01A,
                inst,
                u32::try_from(raw_emf.len()).unwrap(),
                (0, 0, 100, 50),
                914_400,
                0x00,
                &compressed,
            );
            let fbse = wrap_fbse(&blip);
            let mut payload = vec![4u8, b'a', b'.', b'b', b'm'];
            payload.extend_from_slice(&fbse);
            let picf = wrap_picf(0x0066, 2880, 1440, (0, 0, 0, 0), &payload);
            let mut warnings = WarningCollector::new(16);
            let img = extract_inline_image(
                &picf,
                0,
                &ResourceLimits::default(),
                0,
                &CancellationToken::new(),
                &mut warnings,
            )
            .unwrap()
            .expect("EMF extracted");
            assert_eq!(img.ext, "emf");
            assert_eq!(img.mime, "image/x-emf");
            assert_eq!(img.bytes, raw_emf);
        }
    }

    #[test]
    fn extracts_legacy_raw_wmf_and_rejects_oversized_or_corrupt_metafile() {
        let raw_wmf = minimal_std_wmf();
        let picf_legacy = wrap_picf(8, 1440, 720, (0, 0, 0, 0), &raw_wmf);
        let mut warnings = WarningCollector::new(16);
        let img = extract_inline_image(
            &picf_legacy,
            0,
            &ResourceLimits::default(),
            0,
            &CancellationToken::new(),
            &mut warnings,
        )
        .unwrap()
        .expect("legacy mm=8 WMF extracted");
        assert_eq!(img.ext, "wmf");

        // Declared cb exceeding limit triggers LimitExceeded (zip-bomb guard).
        let blip_bomb = build_odraw_metafile_blip(
            0xF01B,
            0x0216,
            256 * 1024 * 1024,
            (0, 0, 10, 10),
            914_400,
            0x00,
            &zlib_compress(&raw_wmf),
        );
        let picf_bomb = wrap_picf(100, 1000, 1000, (0, 0, 0, 0), &blip_bomb);
        let err = extract_inline_image(
            &picf_bomb,
            0,
            &ResourceLimits::default(),
            0,
            &CancellationToken::new(),
            &mut warnings,
        )
        .unwrap_err();
        assert!(matches!(err, crate::IoError::LimitExceeded(_)));

        // Decompressed bytes exceeding cap even when declared cb <= cap triggers LimitExceeded.
        let limits_small = ResourceLimits {
            max_part_bytes: 128,
            ..ResourceLimits::default()
        };
        let blip_sneaky_bomb = build_odraw_metafile_blip(
            0xF01B,
            0x0216,
            64,
            (0, 0, 10, 10),
            914_400,
            0x00,
            &zlib_compress(&vec![0u8; 512]),
        );
        let picf_sneaky_bomb = wrap_picf(100, 1000, 1000, (0, 0, 0, 0), &blip_sneaky_bomb);
        let err_decomp = extract_inline_image(
            &picf_sneaky_bomb,
            0,
            &limits_small,
            0,
            &CancellationToken::new(),
            &mut warnings,
        )
        .unwrap_err();
        assert!(matches!(err_decomp, crate::IoError::LimitExceeded(_)));

        // Corrupt WMF header triggers UnreadablePart warning and omits the broken picture.
        let mut bad_wmf = raw_wmf;
        bad_wmf[2] = 1; // hdr_words = 1 (invalid) after valid magic wrapper
        let mut bad_placeable = vec![
            0xD7, 0xCD, 0xC6, 0x9A, 0, 0, 0, 0, 0, 0, 10, 0, 10, 0, 96, 0, 0, 0, 0, 0, 0, 0,
        ];
        bad_placeable.extend_from_slice(&bad_wmf);
        let picf_corrupt = wrap_picf(8, 1000, 1000, (0, 0, 0, 0), &bad_placeable);
        let mut cwarn = WarningCollector::new(16);
        assert!(
            extract_inline_image(
                &picf_corrupt,
                0,
                &ResourceLimits::default(),
                0,
                &CancellationToken::new(),
                &mut cwarn,
            )
            .unwrap()
            .is_none()
        );
        assert!(
            cwarn
                .into_warnings()
                .iter()
                .any(|w| w.kind == ImportWarningKind::UnreadablePart)
        );
    }
}
