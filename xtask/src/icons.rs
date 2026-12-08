#![forbid(unsafe_code)]

//! Pure-`std` extraction of verified PNG icon frames (`16..=512`) from `rocx.ico` and `Rocx.icns`.

use std::collections::BTreeMap;
use std::path::Path;

const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Extracts `(size_px, png_bytes)` frames from `rocx.ico` (`16..=256`) and `Rocx.icns` (`512`).
pub fn extract_hicolor_png_frames(
    ico_path: &Path,
    icns_path: &Path,
) -> Result<BTreeMap<u32, Vec<u8>>, String> {
    let ico_bytes = std::fs::read(ico_path)
        .map_err(|e| format!("failed to read `{}`: {e}", ico_path.display()))?;
    let icns_bytes = std::fs::read(icns_path)
        .map_err(|e| format!("failed to read `{}`: {e}", icns_path.display()))?;

    let mut frames = parse_ico_png_frames(&ico_bytes)?;
    if let Some(png_512) = extract_icns_chunk(&icns_bytes, *b"ic09")? {
        validate_png_dimensions(&png_512, 512)?;
        frames.insert(512, png_512);
    }
    Ok(frames)
}

fn parse_ico_png_frames(bytes: &[u8]) -> Result<BTreeMap<u32, Vec<u8>>, String> {
    if bytes.len() < 6 || bytes[0..4] != [0, 0, 1, 0] {
        return Err("invalid ICO header".to_owned());
    }
    let count = usize::from(u16::from_le_bytes([bytes[4], bytes[5]]));
    let table_end = 6usize
        .checked_add(count.saturating_mul(16))
        .ok_or_else(|| "ICO directory overflow".to_owned())?;
    if count == 0 || table_end > bytes.len() {
        return Err("truncated ICO entry table".to_owned());
    }

    let mut out = BTreeMap::new();
    for idx in 0..count {
        let entry = &bytes[6 + idx * 16..6 + (idx + 1) * 16];
        let size_px = if entry[0] == 0 {
            256u32
        } else {
            u32::from(entry[0])
        };
        let len = usize::try_from(u32::from_le_bytes([
            entry[8], entry[9], entry[10], entry[11],
        ]))
        .map_err(|_| "ICO entry length overflow".to_owned())?;
        let off = usize::try_from(u32::from_le_bytes([
            entry[12], entry[13], entry[14], entry[15],
        ]))
        .map_err(|_| "ICO entry offset overflow".to_owned())?;
        let end = off
            .checked_add(len)
            .ok_or_else(|| "ICO payload end overflow".to_owned())?;
        let payload = bytes
            .get(off..end)
            .ok_or_else(|| "ICO payload out of bounds".to_owned())?;
        validate_png_dimensions(payload, size_px)?;
        out.insert(size_px, payload.to_vec());
    }
    Ok(out)
}

fn extract_icns_chunk(bytes: &[u8], target_tag: [u8; 4]) -> Result<Option<Vec<u8>>, String> {
    if bytes.len() < 8 || &bytes[0..4] != b"icns" {
        return Err("invalid icns header".to_owned());
    }
    let mut cursor = 8usize;
    while cursor + 8 <= bytes.len() {
        let tag = [
            bytes[cursor],
            bytes[cursor + 1],
            bytes[cursor + 2],
            bytes[cursor + 3],
        ];
        let chunk_len = usize::try_from(u32::from_be_bytes([
            bytes[cursor + 4],
            bytes[cursor + 5],
            bytes[cursor + 6],
            bytes[cursor + 7],
        ]))
        .map_err(|_| "icns chunk length overflow".to_owned())?;
        if chunk_len < 8 || cursor + chunk_len > bytes.len() {
            return Err("truncated icns chunk".to_owned());
        }
        if tag == target_tag {
            return Ok(Some(bytes[cursor + 8..cursor + chunk_len].to_vec()));
        }
        cursor += chunk_len;
    }
    Ok(None)
}

fn validate_png_dimensions(payload: &[u8], expected_px: u32) -> Result<(), String> {
    if payload.len() < 24 || !payload.starts_with(&PNG_MAGIC) || &payload[12..16] != b"IHDR" {
        return Err("icon frame is not a valid PNG".to_owned());
    }
    let w = u32::from_be_bytes([payload[16], payload[17], payload[18], payload[19]]);
    let h = u32::from_be_bytes([payload[20], payload[21], payload[22], payload[23]]);
    if w != expected_px || h != expected_px {
        return Err(format!(
            "icon frame dimensions {w}x{h} do not match expected {expected_px}x{expected_px}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::extract_hicolor_png_frames;

    #[test]
    fn extracts_all_seven_verified_png_icon_sizes_from_repo_assets() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let root = manifest_dir.parent().unwrap();
        let core_root = if root.join("vendor").join("rocx").is_dir() {
            root.join("vendor").join("rocx")
        } else {
            root.to_path_buf()
        };
        let ico = core_root
            .join("apps")
            .join("rocx")
            .join("assets")
            .join("rocx.ico");
        let icns = core_root
            .join("apps")
            .join("rocx")
            .join("assets")
            .join("macos")
            .join("Rocx.icns");

        let frames = extract_hicolor_png_frames(&ico, &icns).expect("extract png frames");
        let sizes: Vec<u32> = frames.keys().copied().collect();
        assert_eq!(sizes, vec![16, 32, 48, 64, 128, 256, 512]);
        for bytes in frames.values() {
            assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        }
    }
}
