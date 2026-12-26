use std::collections::BTreeSet;

use sha2::{Digest, Sha256};
use skrifa::raw::{TableProvider, types::Tag};
use skrifa::{FontRef, MetadataProvider};
use subsetter::GlyphRemapper;

use crate::{FontError, limits::MAX_EMBEDDED_FONT_BYTES, odttf::validate_and_xor_odttf_header};

/// OpenType `OS/2` `fsType` flag: Restricted License embedding (must not embed).
const OS2_FS_TYPE_RESTRICTED_LICENSE: u16 = 0x0002;
/// OpenType `OS/2` `fsType` flag: Preview & Print embedding.
const OS2_FS_TYPE_PREVIEW_AND_PRINT: u16 = 0x0004;
/// OpenType `OS/2` `fsType` flag: Editable embedding.
const OS2_FS_TYPE_EDITABLE: u16 = 0x0008;
/// OpenType `OS/2` `fsType` flag: No subsetting allowed (full font only).
const OS2_FS_TYPE_NO_SUBSETTING: u16 = 0x0100;
/// OpenType `OS/2` `fsType` flag: Bitmap embedding only (outlines disallowed).
const OS2_FS_TYPE_BITMAP_ONLY: u16 = 0x0200;

/// SFNT header checksum magic constant (`head.checkSumAdjustment`).
const SFNT_CHECKSUM_MAGIC: u32 = 0xB1B0_AFBA;

/// Embedding permission extracted from an OpenType `OS/2` `fsType` bitmask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontEmbedPermission {
    /// Installable, Preview & Print, or Editable embedding allowed with subsetting.
    Allowed { subsetting_allowed: bool },
    /// Restricted License (`0x0002` without permissive bits) or Bitmap-Only (`0x0200`).
    Restricted,
}

/// Prepared embedded `.odttf` payload produced by [`prepare_embedded_odttf`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedEmbeddedOdttf {
    /// Deterministic braced uppercase GUID matching ECMA-376 `w:fontKey` (`{XXXXXXXX-...}`).
    pub font_key_guid: String,
    /// XOR-obfuscated `.odttf` font bytes (verified `<= MAX_EMBEDDED_FONT_BYTES`).
    pub odttf_bytes: Vec<u8>,
    /// Whether glyph subsetting was applied (or skipped due to `No Subsetting` `0x0100`).
    pub subsetted: bool,
    /// OpenType `OS/2` `fsType` flags observed on the source face (`0` when `OS/2` absent).
    pub fs_type: u16,
}

/// Inspects OpenType `OS/2` `fsType` embedding flags for `face_index` in `sfnt`.
pub fn inspect_embed_permission(
    sfnt: &[u8],
    face_index: u32,
) -> Result<(FontEmbedPermission, u16), FontError> {
    if sfnt.len() > MAX_EMBEDDED_FONT_BYTES {
        return Err(FontError::ResourceLimitExceeded(format!(
            "font payload ({} bytes) exceeds MAX_EMBEDDED_FONT_BYTES ({MAX_EMBEDDED_FONT_BYTES})",
            sfnt.len()
        )));
    }
    let font = FontRef::from_index(sfnt, face_index)
        .map_err(|err| FontError::InvalidFontData(format!("invalid SFNT buffer: {err}")))?;
    let fs_type = font.os2().map(|os2| os2.fs_type()).unwrap_or(0);
    let has_permissive = (fs_type & (OS2_FS_TYPE_PREVIEW_AND_PRINT | OS2_FS_TYPE_EDITABLE)) != 0;
    let is_restricted_only = (fs_type & OS2_FS_TYPE_RESTRICTED_LICENSE) != 0 && !has_permissive;
    let is_bitmap_only = (fs_type & OS2_FS_TYPE_BITMAP_ONLY) != 0;
    if is_restricted_only || is_bitmap_only {
        return Ok((FontEmbedPermission::Restricted, fs_type));
    }
    let subsetting_allowed = (fs_type & OS2_FS_TYPE_NO_SUBSETTING) == 0;
    Ok((FontEmbedPermission::Allowed { subsetting_allowed }, fs_type))
}

/// Builds a deterministic braced uppercase GUID for ECMA-376 `w:fontKey`.
#[must_use]
pub fn deterministic_odttf_guid(family: &str, bold: bool, italic: bool, payload: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"Rocx-ODTTF-v1\0");
    hasher.update((family.len() as u64).to_le_bytes());
    hasher.update(family.as_bytes());
    hasher.update([u8::from(bold), u8::from(italic)]);
    hasher.update((payload.len() as u64).to_le_bytes());
    hasher.update(payload);
    let digest = hasher.finalize();
    format!(
        "{{{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        digest[0],
        digest[1],
        digest[2],
        digest[3],
        digest[4],
        digest[5],
        digest[6],
        digest[7],
        digest[8],
        digest[9],
        digest[10],
        digest[11],
        digest[12],
        digest[13],
        digest[14],
        digest[15],
    )
}

/// Validates SFNT integrity and obfuscates bytes `0..32` using ECMA-376 Part 2 §15.2.15 GUID XOR.
///
/// Enforces `32 <= sfnt.len() <= MAX_EMBEDDED_FONT_BYTES` and verifies `sfnt` parses as an SFNT
/// before XORing header bytes.
pub fn obfuscate_odttf(guid: &str, sfnt: &[u8]) -> Result<Vec<u8>, FontError> {
    FontRef::from_index(sfnt, 0).map_err(|err| {
        FontError::InvalidFontData(format!("cannot obfuscate invalid SFNT buffer: {err}"))
    })?;
    validate_and_xor_odttf_header(guid, sfnt)
}

/// Subsets an SFNT font (when permitted) to glyphs referenced by `used_chars` plus `.notdef`,
/// attaches a minimal Format 12 `cmap` subtable for Unicode reload compatibility, and obfuscates
/// the resulting `.odttf` payload under a deterministic `w:fontKey` GUID.
///
/// Returns `Ok(None)` when OpenType `OS/2` `fsType` forbids embedding (`Restricted` or
/// `BitmapOnly`). When `No Subsetting` (`0x0100`) is set, embeds the validated full SFNT face.
pub fn prepare_embedded_odttf(
    family: &str,
    bold: bool,
    italic: bool,
    sfnt: &[u8],
    face_index: u32,
    used_chars: &BTreeSet<char>,
) -> Result<Option<PreparedEmbeddedOdttf>, FontError> {
    let (perm, fs_type) = inspect_embed_permission(sfnt, face_index)?;
    let subsetting_allowed = match perm {
        FontEmbedPermission::Restricted => return Ok(None),
        FontEmbedPermission::Allowed { subsetting_allowed } => subsetting_allowed,
    };

    let (candidate_sfnt, subsetted) = if subsetting_allowed {
        if let Some(sub) = build_subset_sfnt_with_cmap(sfnt, face_index, used_chars)? {
            (sub, true)
        } else {
            (extract_standalone_sfnt(sfnt, face_index)?, false)
        }
    } else {
        (extract_standalone_sfnt(sfnt, face_index)?, false)
    };

    if candidate_sfnt.len() > MAX_EMBEDDED_FONT_BYTES {
        return Err(FontError::ResourceLimitExceeded(format!(
            "prepared embedded font ({} bytes) exceeds MAX_EMBEDDED_FONT_BYTES ({MAX_EMBEDDED_FONT_BYTES})",
            candidate_sfnt.len()
        )));
    }

    let font_key_guid = deterministic_odttf_guid(family, bold, italic, &candidate_sfnt);
    let odttf_bytes = obfuscate_odttf(&font_key_guid, &candidate_sfnt)?;
    Ok(Some(PreparedEmbeddedOdttf {
        font_key_guid,
        odttf_bytes,
        subsetted,
        fs_type,
    }))
}

fn build_subset_sfnt_with_cmap(
    sfnt: &[u8],
    face_index: u32,
    used_chars: &BTreeSet<char>,
) -> Result<Option<Vec<u8>>, FontError> {
    let font = FontRef::from_index(sfnt, face_index)
        .map_err(|err| FontError::InvalidFontData(format!("invalid SFNT buffer: {err}")))?;
    if font.table_data(Tag::new(b"CFF2")).is_some() {
        // subsetter 0.2.6 targets glyf/loca and CFF; preserve CFF2 fonts intact.
        return Ok(None);
    }
    let charmap = font.charmap();
    let mut remapper = GlyphRemapper::new();
    let mut mapped_chars: Vec<(u32, u16)> = Vec::new();
    let probe_chars: Vec<char> = if used_chars.is_empty() {
        vec![' ']
    } else {
        used_chars.iter().copied().collect()
    };

    for ch in probe_chars {
        if let Some(gid) = charmap.map(ch) {
            let Ok(old_gid) = u16::try_from(gid.to_u32()) else {
                continue;
            };
            let new_gid = remapper.remap(old_gid);
            mapped_chars.push((ch as u32, new_gid));
        }
    }

    let subset_raw = match subsetter::subset(sfnt, face_index, &remapper) {
        Ok(bytes) => bytes,
        Err(_) => return Ok(None),
    };
    let cmap_bytes = build_cmap_format12_table(&mapped_chars);
    let patched = inject_sfnt_table(&subset_raw, *b"cmap", &cmap_bytes)?;
    Ok(Some(patched))
}

/// Builds an SFNT `cmap` table with one Windows UCS-4 (`(3, 10)`) Format 12 subtable.
fn build_cmap_format12_table(entries: &[(u32, u16)]) -> Vec<u8> {
    let mut sorted = entries.to_vec();
    sorted.sort_unstable_by_key(|(cp, _)| *cp);
    sorted.dedup_by_key(|(cp, _)| *cp);

    let mut groups: Vec<(u32, u32, u32)> = Vec::new();
    for (cp, gid) in sorted {
        let gid32 = u32::from(gid);
        if let Some(last) = groups.last_mut()
            && cp == last.1 + 1
            && gid32 == last.2 + (last.1 - last.0 + 1)
        {
            last.1 = cp;
            continue;
        }
        groups.push((cp, cp, gid32));
    }

    let subtable_offset = 12u32; // version(2) + numTables(2) + encodingRecord(8)
    let subtable_len = 16u32 + (groups.len() as u32) * 12u32;
    let mut out = Vec::with_capacity((subtable_offset + subtable_len) as usize);

    // cmap header
    out.extend_from_slice(&0u16.to_be_bytes()); // version
    out.extend_from_slice(&1u16.to_be_bytes()); // numTables
    // encoding record: platformID=3 (Windows), encodingID=10 (Unicode UCS-4)
    out.extend_from_slice(&3u16.to_be_bytes());
    out.extend_from_slice(&10u16.to_be_bytes());
    out.extend_from_slice(&subtable_offset.to_be_bytes());

    // Format 12 header
    out.extend_from_slice(&12u16.to_be_bytes()); // format
    out.extend_from_slice(&0u16.to_be_bytes()); // reserved
    out.extend_from_slice(&subtable_len.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // language
    out.extend_from_slice(&(groups.len() as u32).to_be_bytes());

    for (start_cp, end_cp, start_gid) in groups {
        out.extend_from_slice(&start_cp.to_be_bytes());
        out.extend_from_slice(&end_cp.to_be_bytes());
        out.extend_from_slice(&start_gid.to_be_bytes());
    }
    out
}

fn read_be_u16(bytes: &[u8], offset: usize) -> Result<u16, FontError> {
    let slice = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| FontError::InvalidFontData("truncated SFNT u16".to_owned()))?;
    Ok(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_be_u32(bytes: &[u8], offset: usize) -> Result<u32, FontError> {
    let slice = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| FontError::InvalidFontData("truncated SFNT u32".to_owned()))?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn sfnt_checksum(data: &[u8]) -> u32 {
    let mut sum = 0u32;
    let (chunks, rem) = data.as_chunks::<4>();
    for c in chunks {
        sum = sum.wrapping_add(u32::from_be_bytes(*c));
    }
    if !rem.is_empty() {
        let mut tail = [0u8; 4];
        tail[..rem.len()].copy_from_slice(rem);
        sum = sum.wrapping_add(u32::from_be_bytes(tail));
    }
    sum
}

type SfntTableEntry<'a> = ([u8; 4], &'a [u8]);
type ParsedSfnt<'a> = (u32, Vec<SfntTableEntry<'a>>);

fn parse_sfnt_tables(sfnt: &[u8]) -> Result<ParsedSfnt<'_>, FontError> {
    if sfnt.len() < 12 {
        return Err(FontError::InvalidFontData(
            "truncated SFNT header".to_owned(),
        ));
    }
    let sfnt_version = read_be_u32(sfnt, 0)?;
    let num_tables = usize::from(read_be_u16(sfnt, 4)?);
    let dir_end = 12usize + num_tables * 16;
    if sfnt.len() < dir_end {
        return Err(FontError::InvalidFontData(
            "truncated SFNT table directory".to_owned(),
        ));
    }

    let mut tables: Vec<SfntTableEntry<'_>> = Vec::with_capacity(num_tables + 1);
    for i in 0..num_tables {
        let rec = 12 + i * 16;
        let mut tag = [0u8; 4];
        tag.copy_from_slice(&sfnt[rec..rec + 4]);
        let offset = read_be_u32(sfnt, rec + 8)? as usize;
        let length = read_be_u32(sfnt, rec + 12)? as usize;
        let end = offset
            .checked_add(length)
            .ok_or_else(|| FontError::InvalidFontData("SFNT table offset overflow".to_owned()))?;
        let data = sfnt
            .get(offset..end)
            .ok_or_else(|| FontError::InvalidFontData("SFNT table out of bounds".to_owned()))?;
        tables.push((tag, data));
    }
    Ok((sfnt_version, tables))
}

fn extract_standalone_sfnt(sfnt: &[u8], face_index: u32) -> Result<Vec<u8>, FontError> {
    if !sfnt.starts_with(b"ttcf") && face_index == 0 {
        return Ok(sfnt.to_vec());
    }
    let font = FontRef::from_index(sfnt, face_index).map_err(|err| {
        FontError::InvalidFontData(format!("invalid SFNT/TTC face {face_index}: {err}"))
    })?;
    let sfnt_version = font.table_directory.sfnt_version().to_be_bytes();
    let mut tables: Vec<SfntTableEntry<'_>> =
        Vec::with_capacity(font.table_directory.table_records().len());
    for rec in font.table_directory.table_records() {
        let tag = rec.tag().into_bytes();
        let data = font
            .table_data(rec.tag())
            .ok_or_else(|| FontError::InvalidFontData("missing SFNT table in TTC".to_owned()))?;
        tables.push((tag, data.as_bytes()));
    }
    assemble_sfnt(u32::from_be_bytes(sfnt_version), tables)
}

/// Inserts or replaces `tag` in a single-face SFNT buffer and recalculates table directory & `head` checksums.
fn inject_sfnt_table(sfnt: &[u8], new_tag: [u8; 4], payload: &[u8]) -> Result<Vec<u8>, FontError> {
    let (sfnt_version, mut tables) = parse_sfnt_tables(sfnt)?;
    if let Some((_, existing)) = tables.iter_mut().find(|(t, _)| *t == new_tag) {
        *existing = payload;
    } else {
        tables.push((new_tag, payload));
    }
    assemble_sfnt(sfnt_version, tables)
}

fn assemble_sfnt(
    sfnt_version: u32,
    mut tables: Vec<SfntTableEntry<'_>>,
) -> Result<Vec<u8>, FontError> {
    tables.sort_unstable_by_key(|(tag, _)| *tag);

    let n = u16::try_from(tables.len())
        .map_err(|_| FontError::InvalidFontData("too many SFNT tables".to_owned()))?;
    let max_pow2 = if n == 0 {
        0u16
    } else {
        1u16 << (15 - n.leading_zeros())
    };
    let search_range = max_pow2.saturating_mul(16);
    let entry_selector = if max_pow2 == 0 {
        0u16
    } else {
        max_pow2.trailing_zeros() as u16
    };
    let range_shift = n.saturating_mul(16).saturating_sub(search_range);

    let header_and_dir_len = 12 + usize::from(n) * 16;
    let mut total_len = header_and_dir_len;
    for (_, data) in &tables {
        let padded = data.len().checked_add(3).map(|v| v & !3).ok_or_else(|| {
            FontError::ResourceLimitExceeded("assembled SFNT overflow".to_owned())
        })?;
        total_len = total_len.checked_add(padded).ok_or_else(|| {
            FontError::ResourceLimitExceeded("assembled SFNT overflow".to_owned())
        })?;
        if total_len > MAX_EMBEDDED_FONT_BYTES {
            return Err(FontError::ResourceLimitExceeded(format!(
                "assembled SFNT ({total_len} bytes) exceeds MAX_EMBEDDED_FONT_BYTES ({MAX_EMBEDDED_FONT_BYTES})"
            )));
        }
    }

    let mut out = Vec::with_capacity(total_len);
    out.resize(header_and_dir_len, 0);
    out[0..4].copy_from_slice(&sfnt_version.to_be_bytes());
    out[4..6].copy_from_slice(&n.to_be_bytes());
    out[6..8].copy_from_slice(&search_range.to_be_bytes());
    out[8..10].copy_from_slice(&entry_selector.to_be_bytes());
    out[10..12].copy_from_slice(&range_shift.to_be_bytes());

    let mut head_offset = None;
    for (idx, (tag, data)) in tables.into_iter().enumerate() {
        let offset_usize = out.len();
        let offset = u32::try_from(offset_usize).map_err(|_| {
            FontError::ResourceLimitExceeded("assembled SFNT exceeds 4 GiB".to_owned())
        })?;
        let length = u32::try_from(data.len())
            .map_err(|_| FontError::ResourceLimitExceeded("SFNT table exceeds 4 GiB".to_owned()))?;
        out.extend_from_slice(data);
        if &tag == b"head" && data.len() >= 12 {
            head_offset = Some(offset_usize);
            out[offset_usize + 8..offset_usize + 12].copy_from_slice(&0u32.to_be_bytes());
        }
        let checksum = sfnt_checksum(&out[offset_usize..offset_usize + data.len()]);
        while out.len() % 4 != 0 {
            out.push(0);
        }
        let rec = 12 + idx * 16;
        out[rec..rec + 4].copy_from_slice(&tag);
        out[rec + 4..rec + 8].copy_from_slice(&checksum.to_be_bytes());
        out[rec + 8..rec + 12].copy_from_slice(&offset.to_be_bytes());
        out[rec + 12..rec + 16].copy_from_slice(&length.to_be_bytes());
    }

    if let Some(hoff) = head_offset
        && hoff + 12 <= out.len()
    {
        let total = sfnt_checksum(&out);
        let adj = SFNT_CHECKSUM_MAGIC.wrapping_sub(total);
        out[hoff + 8..hoff + 12].copy_from_slice(&adj.to_be_bytes());
    }

    Ok(out)
}

#[cfg(test)]
mod tests;
