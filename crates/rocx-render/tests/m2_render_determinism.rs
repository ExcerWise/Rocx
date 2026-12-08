#![forbid(unsafe_code)]

//! Task 11 Layer-3 HiDPI CPU rasterizer determinism suite (`rocx-render`).
//! Runs the full M2 OOXML corpus through `FontRegistry::new(DiscoveryMode::BundledOnly)` +
//! `layout_document_full` + `paint_document_layout` + `rasterize_page_tile`, verifies
//! non-blank ink on every page, checks isolated repeatability, and pins golden `RgbaTile::pixel_hash()` values.

#[path = "../../rocx-paint-ir/tests/common/m18_corpus.rs"]
mod m18_corpus;
#[path = "../../rocx-paint-ir/tests/common/m2_corpus.rs"]
mod m2_corpus;

use std::sync::Arc;

use rocx_contracts::ResourceLimits;
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
use rocx_paint_ir::{DisplayCommand, Rgba8};
use rocx_proof::ProofEngine;
use rocx_render::{FontRegistryGlyphProvider, RgbaTile, TileRequest, rasterize_page_tile};
use rocx_store::OoxmlPackage;

fn render_corpus_tiles(docx_bytes: &[u8], include_squiggles: bool) -> (Vec<bool>, Vec<RgbaTile>) {
    let pkg = OoxmlPackage::from_bytes(docx_bytes, &ResourceLimits::DEFAULT)
        .expect("open corpus docx")
        .0;
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let mut proof = ProofEngine::new();
    let layout = layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("layout corpus");
    let painted = paint_document_layout(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            include_proofing_squiggles: include_squiggles,
            include_selection_highlights: Vec::new(),
            paper_color: Rgba8::WHITE,
            ..PaintOptions::default()
        },
    )
    .expect("paint corpus");

    let has_squiggles: Vec<bool> = painted
        .iter()
        .map(|page| {
            page.commands
                .iter()
                .any(|cmd| matches!(cmd, DisplayCommand::SpellSquiggle { .. }))
        })
        .collect();

    let provider = FontRegistryGlyphProvider(&fonts);
    let tiles = painted
        .iter()
        .map(|page| {
            let width_px = page.width_pt.round() as u32;
            let height_px = page.height_pt.round() as u32;
            rasterize_page_tile(
                page,
                &TileRequest {
                    scale_factor: 1.0,
                    origin_px: (0, 0),
                    width_px,
                    height_px,
                },
                &provider,
            )
            .expect("rasterize page tile")
        })
        .collect();
    (has_squiggles, tiles)
}

fn count_non_white_pixels(tile: &RgbaTile) -> usize {
    tile.pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] != 255 || px[1] != 255 || px[2] != 255)
        .count()
}

const EXPECTED_TILE_HASHES_WITH_SQUIGGLES: [u64; 5] = [
    0x3d44_254d_952f_d850,
    0x385b_4286_2a10_0b04,
    0x2ecc_081d_2d46_1932,
    0x8591_eff5_25ea_8a15,
    0xbc86_51c2_0878_6385,
];

const EXPECTED_TILE_HASHES_NO_SQUIGGLES: [u64; 5] = [
    0x2d70_8fd3_3771_eaf4,
    0xe467_68c4_4a4d_edb2,
    0xdf92_c404_b5e9_669c,
    0xc1e3_48f3_cea6_a302,
    0x562b_ce45_563e_e479,
];

#[test]
fn m2_corpus_rasterized_tiles_are_non_blank_and_deterministic() {
    let docx_bytes = m2_corpus::build_m2_corpus_docx_bytes();

    let (sq_flags_a, tiles_a) = render_corpus_tiles(&docx_bytes, true);
    let (_sq_flags_b, tiles_b) = render_corpus_tiles(&docx_bytes, true);
    let (sq_flags_no, tiles_no_sq) = render_corpus_tiles(&docx_bytes, false);

    assert_eq!(tiles_a.len(), 5);
    assert_eq!(tiles_a.len(), tiles_b.len());
    assert_eq!(tiles_a.len(), tiles_no_sq.len());
    assert!(sq_flags_a.iter().any(|has| *has));
    assert!(sq_flags_no.iter().all(|has| !*has));

    for (idx, tile) in tiles_a.iter().enumerate() {
        assert_eq!(
            tile.pixels.len(),
            (tile.width_px as usize) * (tile.height_px as usize) * 4
        );
        let non_white = count_non_white_pixels(tile);
        assert!(
            non_white > 100,
            "rendered page {idx} must contain visible ink, got only {non_white} non-white pixels"
        );
    }

    let hashes_a: Vec<u64> = tiles_a.iter().map(RgbaTile::pixel_hash).collect();
    let hashes_b: Vec<u64> = tiles_b.iter().map(RgbaTile::pixel_hash).collect();
    let hashes_no_sq: Vec<u64> = tiles_no_sq.iter().map(RgbaTile::pixel_hash).collect();
    assert_eq!(hashes_a, hashes_b);

    for (idx, has_sq) in sq_flags_a.iter().enumerate() {
        if *has_sq {
            assert_ne!(
                hashes_a[idx], hashes_no_sq[idx],
                "page {idx} squiggle pixels must change tile pixel hash"
            );
        } else {
            assert_eq!(
                hashes_a[idx], hashes_no_sq[idx],
                "page {idx} without squiggles must keep identical tile pixel hash"
            );
        }
    }

    assert_eq!(hashes_a, EXPECTED_TILE_HASHES_WITH_SQUIGGLES);
    assert_eq!(hashes_no_sq, EXPECTED_TILE_HASHES_NO_SQUIGGLES);
}

#[test]
fn m18_all_constructs_vello_cpu_raster_determinism() {
    let filtered_docx = m18_corpus::build_m18_corpus_docx_bytes(true);
    let plain_img_docx = m18_corpus::build_m18_corpus_docx_bytes(false);

    let (_sq_a, tiles_a) = render_corpus_tiles(&filtered_docx, false);
    let (_sq_b, tiles_b) = render_corpus_tiles(&filtered_docx, false);
    let (_sq_plain, tiles_plain) = render_corpus_tiles(&plain_img_docx, false);

    assert!(
        tiles_a.len() >= 2,
        "M18 corpus must span at least 2 rendered pages, got {}",
        tiles_a.len()
    );
    assert_eq!(tiles_a.len(), tiles_b.len());
    assert_eq!(tiles_a.len(), tiles_plain.len());

    for (idx, (a, b)) in tiles_a.iter().zip(tiles_b.iter()).enumerate() {
        assert_eq!(
            a.pixels.len(),
            (a.width_px as usize) * (a.height_px as usize) * 4
        );
        let non_white = count_non_white_pixels(a);
        assert!(
            non_white > 100,
            "M18 rendered page {idx} must contain visible ink, got {non_white} pixels"
        );
        assert_eq!(
            a.pixels, b.pixels,
            "vello_cpu pixel bytes on M18 page {idx} must be deterministic across isolated runs"
        );
        assert_eq!(a.pixel_hash(), b.pixel_hash());
    }

    assert_ne!(
        tiles_a[0].pixels, tiles_plain[0].pixels,
        "Sepia + brightness/gamma image effects on page 0 must alter vello_cpu raster pixels"
    );
}

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

fn sha256_compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (idx, chunk) in block.as_chunks::<4>().0.iter().take(16).enumerate() {
        w[idx] = u32::from_be_bytes(*chunk);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ ((!e) & g);
        let temp1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let temp2 = s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(temp1);
        d = c;
        c = b;
        b = a;
        a = temp1.wrapping_add(temp2);
    }
    for (slot, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *slot = slot.wrapping_add(delta);
    }
}

fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    let bit_len = (data.len() as u64).wrapping_mul(8);
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for block in padded.as_chunks::<64>().0 {
        sha256_compress(&mut state, block);
    }
    let mut out = [0u8; 32];
    for (idx, word) in state.iter().enumerate() {
        out[idx * 4..idx * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn build_m19_hyphenation_docx_bytes(auto_hyphenate: bool) -> Vec<u8> {
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let doc_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:lang w:val="en-US"/></w:rPr><w:t xml:space="preserve">Hello internationalization electroencephalography world.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:lang w:val="de-DE"/></w:rPr><w:t xml:space="preserve">Hallo Donaudampfschifffahrt Bundesrepublik Übersetzung Welt.</w:t></w:r></w:p>
            <w:p><w:pPr><w:jc w:val="both"/></w:pPr><w:r><w:rPr><w:lang w:val="fr-FR"/></w:rPr><w:t xml:space="preserve">Bonjour développement anticonstitutionnellement extraordinaire.</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="2880" w:h="3600"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
        </w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings_body = if auto_hyphenate {
        r#"<w:autoHyphenation/><w:hyphenationZone w:val="100"/>"#
    } else {
        ""
    };
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}">{settings_body}</w:settings>"#
    );
    write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .expect("build m19 hyphenation docx")
}

fn render_with_hyphen_count(docx_bytes: &[u8]) -> (usize, Vec<[u8; 32]>, Vec<RgbaTile>) {
    use rocx_layout::{BlockBox, PositionedRunKind};

    let pkg = OoxmlPackage::from_bytes(docx_bytes, &ResourceLimits::DEFAULT)
        .expect("open m19 docx")
        .0;
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let mut proof = ProofEngine::with_bundled_packs();
    let layout = layout_document_full(&pkg, &measurer, Some(&mut proof), &LayoutOptions::default())
        .expect("layout m19 docx");

    let synthetic_hyphens = layout
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            BlockBox::Paragraph(para) => Some(para),
            _ => None,
        })
        .flat_map(|para| para.lines.iter())
        .flat_map(|line| line.runs.iter())
        .filter(|run| run.kind == PositionedRunKind::SyntheticHyphen)
        .count();

    let painted = paint_document_layout(
        &layout,
        &pkg,
        &fonts,
        &PaintOptions {
            include_proofing_squiggles: false,
            include_selection_highlights: Vec::new(),
            paper_color: Rgba8::WHITE,
            ..PaintOptions::default()
        },
    )
    .expect("paint m19 docx");

    let provider = FontRegistryGlyphProvider(&fonts);
    let tiles: Vec<RgbaTile> = painted
        .iter()
        .map(|page| {
            rasterize_page_tile(
                page,
                &TileRequest {
                    scale_factor: 1.0,
                    origin_px: (0, 0),
                    width_px: page.width_pt.round() as u32,
                    height_px: page.height_pt.round() as u32,
                },
                &provider,
            )
            .expect("rasterize m19 page")
        })
        .collect();
    let digests = tiles.iter().map(|t| sha256_bytes(&t.pixels)).collect();
    (synthetic_hyphens, digests, tiles)
}

#[test]
fn m19_hyphenated_synthetic_hyphen_vello_cpu_sha256_determinism() {
    // Self-check SHA-256 implementation against NIST FIPS 180-4 "abc" vector.
    assert_eq!(
        sha256_bytes(b"abc"),
        [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ]
    );

    let hyph_docx = build_m19_hyphenation_docx_bytes(true);
    let base_docx = build_m19_hyphenation_docx_bytes(false);

    let (hyph_count_a, hyph_sha_a, hyph_tiles_a) = render_with_hyphen_count(&hyph_docx);
    let (hyph_count_b, hyph_sha_b, hyph_tiles_b) = render_with_hyphen_count(&hyph_docx);
    let (base_count_a, base_sha_a, base_tiles_a) = render_with_hyphen_count(&base_docx);
    let (base_count_b, base_sha_b, _) = render_with_hyphen_count(&base_docx);

    assert!(
        hyph_count_a >= 3,
        "expected >= 3 synthetic hyphen runs across en-US/de-DE/fr-FR, got {hyph_count_a}"
    );
    assert_eq!(hyph_count_a, hyph_count_b);
    assert_eq!(base_count_a, 0);
    assert_eq!(base_count_b, 0);
    assert_eq!(
        hyph_sha_a, hyph_sha_b,
        "repeated bundled-only vello_cpu renders with synthetic hyphens must yield identical SHA-256 digests"
    );
    assert_eq!(
        base_sha_a, base_sha_b,
        "non-hyphenated baseline renders must remain deterministic across runs"
    );
    assert_ne!(
        hyph_sha_a[0], base_sha_a[0],
        "synthetic-hyphenated bitmap must differ visibly from non-hyphenated baseline"
    );
    for (idx, tile) in hyph_tiles_a.iter().enumerate() {
        assert!(
            count_non_white_pixels(tile) > 100,
            "blank hyphenated page {idx}"
        );
        assert_eq!(tile.pixels, hyph_tiles_b[idx].pixels);
    }
    assert!(count_non_white_pixels(&base_tiles_a[0]) > 100);
}
