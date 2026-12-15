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
    let has_permissive =
        (fs_type & (OS2_FS_TYPE_PREVIEW_AND_PRINT | OS2_FS_TYPE_EDITABLE)) != 0;
    let is_restricted_only =
        (fs_type & OS2_FS_TYPE_RESTRICTED_LICENSE) != 0 && !has_permissive;
    let is_bitmap_only = (fs_type & OS2_FS_TYPE_BITMAP_ONLY) != 0;
    if is_restricted_only || is_bitmap_only {
        return Ok((FontEmbedPermission::Restricted, fs_type));
    }
    let subsetting_allowed = (fs_type & OS2_FS_TYPE_NO_SUBSETTING) == 0;
    Ok((
        FontEmbedPermission::Allowed { subsetting_allowed },
        fs_type,
    ))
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

type SfntTableEntry = ([u8; 4], Vec<u8>);
type ParsedSfnt = (u32, Vec<SfntTableEntry>);

fn parse_sfnt_tables(sfnt: &[u8]) -> Result<ParsedSfnt, FontError> {
    if sfnt.len() < 12 {
        return Err(FontError::InvalidFontData("truncated SFNT header".to_owned()));
    }
    let sfnt_version = read_be_u32(sfnt, 0)?;
    let num_tables = usize::from(read_be_u16(sfnt, 4)?);
    let dir_end = 12usize + num_tables * 16;
    if sfnt.len() < dir_end {
        return Err(FontError::InvalidFontData(
            "truncated SFNT table directory".to_owned(),
        ));
    }

    let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::with_capacity(num_tables + 1);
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
        tables.push((tag, data.to_vec()));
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
    let mut tables: Vec<SfntTableEntry> =
        Vec::with_capacity(font.table_directory.table_records().len());
    for rec in font.table_directory.table_records() {
        let tag = rec.tag().into_bytes();
        let data = font
            .table_data(rec.tag())
            .ok_or_else(|| FontError::InvalidFontData("missing SFNT table in TTC".to_owned()))?;
        tables.push((tag, data.as_bytes().to_vec()));
    }
    assemble_sfnt(u32::from_be_bytes(sfnt_version), tables)
}

/// Inserts or replaces `tag` in a single-face SFNT buffer and recalculates table directory & `head` checksums.
fn inject_sfnt_table(sfnt: &[u8], new_tag: [u8; 4], payload: &[u8]) -> Result<Vec<u8>, FontError> {
    let (sfnt_version, mut tables) = parse_sfnt_tables(sfnt)?;
    if let Some((_, existing)) = tables.iter_mut().find(|(t, _)| *t == new_tag) {
        *existing = payload.to_vec();
    } else {
        tables.push((new_tag, payload.to_vec()));
    }
    assemble_sfnt(sfnt_version, tables)
}

fn assemble_sfnt(sfnt_version: u32, mut tables: Vec<SfntTableEntry>) -> Result<Vec<u8>, FontError> {
    tables.sort_unstable_by_key(|(tag, _)| *tag);

    if let Some((_, head_data)) = tables.iter_mut().find(|(t, _)| t == b"head")
        && head_data.len() >= 12
    {
        head_data[8..12].copy_from_slice(&0u32.to_be_bytes());
    }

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
    let mut out = vec![0u8; header_and_dir_len];
    out[0..4].copy_from_slice(&sfnt_version.to_be_bytes());
    out[4..6].copy_from_slice(&n.to_be_bytes());
    out[6..8].copy_from_slice(&search_range.to_be_bytes());
    out[8..10].copy_from_slice(&entry_selector.to_be_bytes());
    out[10..12].copy_from_slice(&range_shift.to_be_bytes());

    let mut head_offset = None;
    for (idx, (tag, data)) in tables.into_iter().enumerate() {
        let offset = u32::try_from(out.len()).map_err(|_| {
            FontError::ResourceLimitExceeded("assembled SFNT exceeds 4 GiB".to_owned())
        })?;
        let length = u32::try_from(data.len()).map_err(|_| {
            FontError::ResourceLimitExceeded("SFNT table exceeds 4 GiB".to_owned())
        })?;
        if &tag == b"head" {
            head_offset = Some(offset as usize);
        }
        let checksum = sfnt_checksum(&data);
        out.extend_from_slice(&data);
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
mod tests {
    use std::collections::BTreeSet;

    use skrifa::{FontRef, MetadataProvider};

    use super::{
        FontEmbedPermission, FontError, MAX_EMBEDDED_FONT_BYTES, deterministic_odttf_guid,
        inject_sfnt_table, inspect_embed_permission, obfuscate_odttf, prepare_embedded_odttf,
    };
    use crate::{DiscoveryMode, FontRegistry, FontResolveQuery, FontWeight, deobfuscate_odttf};

    fn bundled_carlito_sfnt() -> (Vec<u8>, u32) {
        let registry = FontRegistry::new(DiscoveryMode::BundledOnly);
        let resolved = registry
            .resolve(&FontResolveQuery {
                family: "Calibri",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("bundled Calibri metric twin resolves");
        let (bytes, face_index) = registry
            .font_bytes(resolved.key)
            .expect("bundled font bytes");
        (bytes.as_slice().to_vec(), face_index)
    }

    fn patch_os2_fs_type(sfnt: &[u8], new_fs_type: u16) -> Vec<u8> {
        let font = FontRef::from_index(sfnt, 0).expect("valid sfnt");
        let mut os2 = font
            .table_data(skrifa::raw::types::Tag::new(b"OS/2"))
            .expect("OS/2 present")
            .as_bytes()
            .to_vec();
        os2[8..10].copy_from_slice(&new_fs_type.to_be_bytes());
        inject_sfnt_table(sfnt, *b"OS/2", &os2).expect("inject OS/2")
    }

    #[test]
    fn subset_and_obfuscate_round_trips_and_shrinks_payload() {
        let (sfnt, face_index) = bundled_carlito_sfnt();
        let used: BTreeSet<char> = ['H', 'e', 'l', 'o', ' ', 'A'].into_iter().collect();
        let prepared = prepare_embedded_odttf("Carlito", false, false, &sfnt, face_index, &used)
            .expect("prepare ok")
            .expect("Carlito is embeddable");
        assert!(prepared.subsetted);
        assert!(
            prepared.odttf_bytes.len() < sfnt.len(),
            "subsetted font ({}) should be smaller than full font ({})",
            prepared.odttf_bytes.len(),
            sfnt.len()
        );

        let restored =
            deobfuscate_odttf(&prepared.font_key_guid, &prepared.odttf_bytes).expect("deobfuscate");
        let reloaded = FontRef::from_index(&restored, 0).expect("valid subsetted SFNT");
        let cmap = reloaded.charmap();
        for ch in used {
            assert!(cmap.map(ch).is_some(), "missing cmap entry for {ch:?}");
        }
        assert_eq!(
            prepared.font_key_guid,
            deterministic_odttf_guid("Carlito", false, false, &restored)
        );
    }

    #[test]
    fn os2_fstype_restricted_and_bitmap_only_refuse_embedding_and_no_subset_embeds_full() {
        let (sfnt, face_index) = bundled_carlito_sfnt();
        let restricted = patch_os2_fs_type(&sfnt, 0x0002);
        assert_eq!(
            inspect_embed_permission(&restricted, 0).expect("inspect").0,
            FontEmbedPermission::Restricted
        );
        let used: BTreeSet<char> = ['A'].into_iter().collect();
        assert!(
            prepare_embedded_odttf("Carlito", false, false, &restricted, face_index, &used)
                .expect("ok")
                .is_none()
        );

        let bitmap_only = patch_os2_fs_type(&sfnt, 0x0200);
        assert!(
            prepare_embedded_odttf("Carlito", false, false, &bitmap_only, 0, &used)
                .expect("ok")
                .is_none()
        );

        let no_subset = patch_os2_fs_type(&sfnt, 0x0104); // Preview&Print + No Subsetting
        let prepared = prepare_embedded_odttf("Carlito", false, false, &no_subset, 0, &used)
            .expect("ok")
            .expect("Preview&Print + NoSubsetting is embeddable");
        assert!(!prepared.subsetted);
        assert_eq!(prepared.odttf_bytes.len(), no_subset.len());
        let restored = deobfuscate_odttf(&prepared.font_key_guid, &prepared.odttf_bytes)
            .expect("deobfuscate full");
        assert_eq!(restored, no_subset);
    }

    #[test]
    fn obfuscate_rejects_invalid_and_oversized_inputs() {
        let guid = "{01234567-89AB-CDEF-0123-456789ABCDEF}";
        assert!(matches!(
            obfuscate_odttf(guid, &[0u8; 40]),
            Err(FontError::InvalidFontData(_))
        ));
        let (sfnt, _) = bundled_carlito_sfnt();
        let mut oversized = vec![0u8; MAX_EMBEDDED_FONT_BYTES + 1];
        oversized[..sfnt.len()].copy_from_slice(&sfnt);
        assert!(matches!(
            inspect_embed_permission(&oversized, 0),
            Err(FontError::ResourceLimitExceeded(_))
        ));
    }

    fn shift_sfnt_table_offsets(sfnt: &mut [u8], delta: u32) {
        let num_tables = usize::from(u16::from_be_bytes([sfnt[4], sfnt[5]]));
        for i in 0..num_tables {
            let rec = 12 + i * 16;
            let off = u32::from_be_bytes([sfnt[rec + 8], sfnt[rec + 9], sfnt[rec + 10], sfnt[rec + 11]]);
            sfnt[rec + 8..rec + 12].copy_from_slice(&(off + delta).to_be_bytes());
        }
    }

    fn build_two_face_ttc(mut face0: Vec<u8>, mut face1: Vec<u8>) -> Vec<u8> {
        let header_len = 12u32 + 8u32; // ttcf tag(4) + ver(4) + numFonts(4) + 2 offsets(8)
        let f0_off = header_len;
        while !face0.len().is_multiple_of(4) {
            face0.push(0);
        }
        let f1_off = header_len + face0.len() as u32;
        shift_sfnt_table_offsets(&mut face0, f0_off);
        shift_sfnt_table_offsets(&mut face1, f1_off);
        let mut ttc = Vec::with_capacity(header_len as usize + face0.len() + face1.len());
        ttc.extend_from_slice(b"ttcf");
        ttc.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        ttc.extend_from_slice(&2u32.to_be_bytes());
        ttc.extend_from_slice(&f0_off.to_be_bytes());
        ttc.extend_from_slice(&f1_off.to_be_bytes());
        ttc.extend_from_slice(&face0);
        ttc.extend_from_slice(&face1);
        ttc
    }

    #[test]
    fn ttc_collection_extracts_standalone_sfnt_for_requested_face_index() {
        let (base, _) = bundled_carlito_sfnt();
        let face0 = patch_os2_fs_type(&base, 0x0002); // Restricted
        let face1 = patch_os2_fs_type(&base, 0x0104); // Preview&Print + NoSubsetting
        let ttc = build_two_face_ttc(face0, face1);
        let used: BTreeSet<char> = ['A'].into_iter().collect();

        // Face 0 is restricted and refuses embedding.
        assert!(
            prepare_embedded_odttf("Carlito", false, false, &ttc, 0, &used)
                .expect("inspect face 0")
                .is_none()
        );

        // Face 1 extracts standalone single-face SFNT rather than embedding b"ttcf".
        let prepared = prepare_embedded_odttf("Carlito", false, false, &ttc, 1, &used)
            .expect("prepare face 1")
            .expect("face 1 is embeddable");
        assert!(!prepared.subsetted);
        let restored = deobfuscate_odttf(&prepared.font_key_guid, &prepared.odttf_bytes)
            .expect("deobfuscate standalone face 1");
        assert!(!restored.starts_with(b"ttcf"));
        let f = FontRef::from_index(&restored, 0).expect("standalone SFNT loads at face 0");
        assert!(f.charmap().map('A').is_some());
        assert!(FontRef::from_index(&restored, 1).is_err());
    }
}
