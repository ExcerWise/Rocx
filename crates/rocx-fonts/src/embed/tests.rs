use std::collections::BTreeSet;

use skrifa::{FontRef, MetadataProvider};

use super::{
    FontEmbedPermission, FontError, MAX_EMBEDDED_FONT_BYTES, SFNT_CHECKSUM_MAGIC,
    deterministic_odttf_guid, inject_sfnt_table, inspect_embed_permission, obfuscate_odttf,
    prepare_embedded_odttf, sfnt_checksum,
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
        let off =
            u32::from_be_bytes([sfnt[rec + 8], sfnt[rec + 9], sfnt[rec + 10], sfnt[rec + 11]]);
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

#[test]
fn inject_sfnt_table_rejects_overlapping_table_bomb_and_preserves_head_checksum() {
    // 256 overlapping table records each pointing at the same 128 KiB slice = 32 MiB > 16 MiB cap.
    let num_tables: u16 = 256;
    let payload_len: u32 = 128 * 1024;
    let dir_len = 12 + usize::from(num_tables) * 16;
    let mut bomb = vec![0u8; dir_len + payload_len as usize];
    bomb[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    bomb[4..6].copy_from_slice(&num_tables.to_be_bytes());
    for i in 0..usize::from(num_tables) {
        let rec = 12 + i * 16;
        let tag = [
            b'T',
            b'0' + (i / 100) as u8,
            b'0' + ((i / 10) % 10) as u8,
            b'0' + (i % 10) as u8,
        ];
        bomb[rec..rec + 4].copy_from_slice(&tag);
        bomb[rec + 8..rec + 12].copy_from_slice(&(dir_len as u32).to_be_bytes());
        bomb[rec + 12..rec + 16].copy_from_slice(&payload_len.to_be_bytes());
    }
    assert!(matches!(
        inject_sfnt_table(&bomb, *b"cmap", &[1, 2, 3, 4]),
        Err(FontError::ResourceLimitExceeded(_))
    ));

    // Truncated header and out-of-bounds table offset fail cleanly.
    assert!(matches!(
        inject_sfnt_table(&[0u8; 8], *b"cmap", &[1, 2, 3, 4]),
        Err(FontError::InvalidFontData(_))
    ));

    // Valid patched SFNT preserves OpenType head checkSumAdjustment invariant.
    let (sfnt, _) = bundled_carlito_sfnt();
    let patched = patch_os2_fs_type(&sfnt, 0x0004);
    assert_eq!(sfnt_checksum(&patched), SFNT_CHECKSUM_MAGIC);

    // Short (< 12-byte) malformed `head` table must not overwrite bytes of the next table (`hhea`).
    let mut short_head = vec![0u8; 12 + 16 + 8];
    short_head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    short_head[4..6].copy_from_slice(&1u16.to_be_bytes());
    short_head[12..16].copy_from_slice(b"head");
    short_head[20..24].copy_from_slice(&28u32.to_be_bytes());
    short_head[24..28].copy_from_slice(&8u32.to_be_bytes());
    short_head[28..36].copy_from_slice(&[0x11; 8]);
    let hhea_payload = [0xDE, 0xAD, 0xBE, 0xEF, 0xAA, 0xBB, 0xCC, 0xDD];
    let assembled = inject_sfnt_table(&short_head, *b"hhea", &hhea_payload)
        .expect("assemble SFNT with short head table");
    // Directory has 2 tables sorted (`head`, then `hhea`), total header+dir = 12 + 32 = 44.
    // `head` is at 44..52, `hhea` is at 52..60 and must remain intact.
    assert_eq!(&assembled[44..52], &[0x11; 8]);
    assert_eq!(&assembled[52..60], &hhea_payload);
}
