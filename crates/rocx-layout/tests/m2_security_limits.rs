#![forbid(unsafe_code)]

//! Task 11 adversarial security & infinite-loop boundary suite for `rocx-fonts` and `rocx-layout`:
//! - Corrupted/oversized `.odttf` headers & invalid GUIDs -> typed error, zero panics
//! - Hostile SVGs (external `xlink:href`/`href`, mixed CSS `url()`, billion-laughs DTD entity bomb,
//!   recursive `<use>`) and hostile raster dimensions / malformed PNG bytes at `rocx-layout` boundary
//!   -> zero network I/O, bounded failure / fallback placeholder
//! - Cyclic `w:basedOn` (33 deep), cyclic `REF`/`PAGEREF` field chains, 20-level billion-laughs `REF`
//!   DAG bomb, table nested deeper than `MAX_TABLE_DEPTH`, and single `cantSplit` row > 2 pages tall
//!   -> bounded deterministic termination.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rocx_contracts::{EngineError, ResourceLimits};
use rocx_fonts::{
    DiscoveryMode, FontError, FontRegistry, MAX_EMBEDDED_FONT_BYTES, ShapedTextMeasurer,
    deobfuscate_odttf, parse_odttf_guid,
};
use rocx_layout::limits::{
    MAX_BOOKMARK_TEXT_BYTES, MAX_FIELD_EXPANSION_DEPTH, MAX_LAYOUT_PAGES, MAX_TABLE_DEPTH,
};
use rocx_layout::{
    BlockBox, CompatibilityProfile, InlineSpacerKind, LayoutOptions, MAX_DRAWING_EXTENT_PT,
    MAX_IMAGE_BYTES, MAX_IMAGE_DIMENSION_PX, StyleCascade, TableBox, ThemeCatalog,
    layout_document_full, probe_raster_dimensions, probe_svg_dimensions,
};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
    CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE,
    REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
    write_zip_deterministic,
};

const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";
const ASVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

struct PackagePart<'a> {
    part_path: &'a str,
    rel_id: Option<&'a str>,
    rel_type: Option<&'a str>,
    target: Option<&'a str>,
    content_type: Option<&'a str>,
    bytes: Vec<u8>,
}

fn build_pkg(
    doc_xml: &str,
    styles_xml: &str,
    settings_xml: &str,
    extras: &[PackagePart<'_>],
) -> OoxmlPackage {
    let mut ct_overrides = String::new();
    let mut doc_rels = format!(
        r#"<Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
    );
    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();

    for extra in extras {
        if let Some(ct) = extra.content_type {
            ct_overrides.push_str(&format!(
                r#"<Override PartName="/{}" ContentType="{ct}"/>"#,
                extra.part_path
            ));
        }
        if let (Some(rid), Some(rtype), Some(target)) = (extra.rel_id, extra.rel_type, extra.target)
        {
            doc_rels.push_str(&format!(
                r#"<Relationship Id="{rid}" Type="{rtype}" Target="{target}"/>"#
            ));
        }
        entries.push((extra.part_path.to_owned(), extra.bytes.clone()));
    }

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="svg" ContentType="image/svg+xml"/>{ct_overrides}<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}">{doc_rels}</Relationships>"#
    );

    entries.push(("[Content_Types].xml".to_owned(), ct.into_bytes()));
    entries.push(("_rels/.rels".to_owned(), root_rels.into_bytes()));
    entries.push((
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels_xml.into_bytes(),
    ));
    entries.push(("word/document.xml".to_owned(), doc_xml.as_bytes().to_vec()));
    entries.push(("word/styles.xml".to_owned(), styles_xml.as_bytes().to_vec()));
    entries.push((
        "word/settings.xml".to_owned(),
        settings_xml.as_bytes().to_vec(),
    ));

    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("deterministic zip");
    OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0
}

fn bundled_measurer() -> ShapedTextMeasurer {
    ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)))
}

fn default_styles() -> String {
    format!(
        r#"<w:styles xmlns:w="{WML_NS}">
            <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:name w:val="Normal"/>
                <w:pPr><w:spacing w:after="0" w:line="240" w:lineRule="auto"/></w:pPr>
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
            </w:style>
        </w:styles>"#
    )
}

fn default_settings() -> String {
    format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffff_u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn png_with_dimensions(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::from(*b"\x89PNG\r\n\x1a\n");
    out.extend_from_slice(&13_u32.to_be_bytes());
    let mut ihdr = Vec::from(*b"IHDR");
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let ihdr_crc = crc32(&ihdr);
    out.extend_from_slice(&ihdr);
    out.extend_from_slice(&ihdr_crc.to_be_bytes());

    let idat_payload = [
        0x08_u8, 0xd7, 0x63, 0x60, 0x00, 0x00, 0x00, 0x02, 0x00, 0x01,
    ];
    out.extend_from_slice(&(idat_payload.len() as u32).to_be_bytes());
    let mut idat = Vec::from(*b"IDAT");
    idat.extend_from_slice(&idat_payload);
    let idat_crc = crc32(&idat);
    out.extend_from_slice(&idat);
    out.extend_from_slice(&idat_crc.to_be_bytes());

    out.extend_from_slice(&0_u32.to_be_bytes());
    let iend = *b"IEND";
    let iend_crc = crc32(&iend);
    out.extend_from_slice(&iend);
    out.extend_from_slice(&iend_crc.to_be_bytes());
    out
}

fn max_nested_table_depth(table: &TableBox) -> usize {
    let mut deepest = 1_usize;
    for row in table.rows.iter() {
        for cell in row.cells.iter() {
            for blk in cell.blocks.iter() {
                if let BlockBox::Table(child) = blk {
                    deepest = deepest.max(1 + max_nested_table_depth(child));
                }
            }
        }
    }
    deepest
}

fn collect_drawings(layout: &rocx_layout::DocumentLayout) -> Vec<Arc<rocx_layout::DrawingBox>> {
    let mut out = Vec::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Paragraph(p) = blk {
                    for line in p.lines.iter() {
                        for sp in line.spacers.iter() {
                            if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind {
                                out.push(Arc::clone(db));
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

fn inline_pic_paragraph(id: u32, blip_inner: &str, r_embed: &str) -> String {
    format!(
        r#"<w:p><w:r><w:drawing><wp:inline>
            <wp:extent cx="914400" cy="0"/>
            <wp:docPr id="{id}" name="Hostile{id}"/>
            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture">
                <pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="P{id}"/><pic:cNvPicPr/></pic:nvPicPr>
                <pic:blipFill><a:blip r:embed="{r_embed}">{blip_inner}</a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill>
                <pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="0"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>
            </a:graphicData></a:graphic>
        </wp:inline></w:drawing></w:r></w:p>"#
    )
}

fn svg_blip_ext(svg_rid: &str) -> String {
    format!(
        r#"<a:extLst><a:ext uri="{{96DAC541-7B7A-43D3-8B79-37D633B846F1}}"><asvg:svgBlip r:embed="{svg_rid}"/></a:ext></a:extLst>"#
    )
}

fn assert_invalid_odttf_guids(valid_sample: &[u8]) {
    let invalid_guids = [
        "",
        "not-a-guid",
        "{12345678-1234-5678-90AB-CDEF01234567",
        "12345678-1234-5678-90AB-CDEF01234567}",
        "12345678-1234-5678-90AB-CDEF0123456G",
        "12345678-1234-5678-90AB",
        "{12345678-1234-5678-90AB-CDEF01234567-00}",
    ];
    for bad in invalid_guids {
        assert!(
            matches!(parse_odttf_guid(bad), Err(FontError::InvalidGuid(_))),
            "expected InvalidGuid for {bad:?}"
        );
        assert!(
            matches!(
                deobfuscate_odttf(bad, valid_sample),
                Err(FontError::InvalidGuid(_))
            ),
            "expected InvalidGuid from deobfuscate_odttf for {bad:?}"
        );
    }
}

fn assert_odttf_header_and_size_bounds(valid_guid: &str) {
    for short_len in [0_usize, 1, 16, 31] {
        let short = vec![0x11_u8; short_len];
        let err = deobfuscate_odttf(valid_guid, &short).expect_err("short ODTTF must fail");
        assert!(matches!(err, FontError::InvalidFontData(_)));
        assert!(matches!(
            EngineError::from(err),
            EngineError::SecurityViolation(_)
        ));
    }

    let mut corrupted = vec![0xDE_u8; 128];
    corrupted[0..4].copy_from_slice(b"BAD!");
    let sfnt_err = deobfuscate_odttf(valid_guid, &corrupted).expect_err("corrupt SFNT must fail");
    assert!(matches!(sfnt_err, FontError::InvalidFontData(_)));

    let oversized = vec![0_u8; MAX_EMBEDDED_FONT_BYTES + 1];
    let limit_err =
        deobfuscate_odttf(valid_guid, &oversized).expect_err("oversized ODTTF must fail");
    assert!(matches!(limit_err, FontError::ResourceLimitExceeded(_)));
    assert!(matches!(
        EngineError::from(limit_err),
        EngineError::ResourceLimitExceeded(_)
    ));

    let mut registry = FontRegistry::new(DiscoveryMode::BundledOnly);
    let initial_faces = registry.face_count();
    assert!(matches!(
        registry.register_embedded_odttf(Some("BadGuid"), "invalid-guid", &[0xA5_u8; 64], 0),
        Err(FontError::InvalidGuid(_))
    ));
    assert!(matches!(
        registry.register_embedded_odttf(Some("Truncated"), valid_guid, &[0_u8; 20], 0),
        Err(FontError::InvalidFontData(_))
    ));
    assert!(matches!(
        registry.register_embedded_odttf(Some("CorruptSfnt"), valid_guid, &corrupted, 0),
        Err(FontError::InvalidFontData(_))
    ));
    assert!(matches!(
        registry.register_embedded_odttf(Some("TooBig"), valid_guid, &oversized, 0),
        Err(FontError::ResourceLimitExceeded(_))
    ));
    assert_eq!(registry.face_count(), initial_faces);
}

#[test]
fn rejects_corrupted_oversized_odttf_headers_and_invalid_guids_with_typed_errors() {
    let valid_guid = "{12345678-1234-5678-90AB-CDEF01234567}";
    let fake_64 = vec![0xA5_u8; 64];
    assert_invalid_odttf_guids(&fake_64);
    assert_odttf_header_and_size_bounds(valid_guid);
}

fn assert_hostile_svg_and_raster_probes(
    svg_xlink_http: &[u8],
    svg_billion_laughs: &[u8],
    svg_recursive_use: &[u8],
) {
    // 1. External xlink:href over HTTPS: outer SVG dims probe safely while external ref is blocked.
    let probed_http = probe_svg_dimensions(svg_xlink_http).expect("safe outer dims");
    assert!(probed_http.rejected_external_refs >= 1);
    assert_eq!(probed_http.rendered_image_nodes, 0);

    // 2. External file:///etc/passwd URI in <image href>: blocked with zero rendered image nodes.
    let svg_file_uri = br#"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60">
        <image href="file:///etc/passwd" width="120" height="60"/>
    </svg>"#;
    let probed_file = probe_svg_dimensions(svg_file_uri).expect("safe outer dims");
    assert!(probed_file.rejected_external_refs >= 1);
    assert_eq!(probed_file.rendered_image_nodes, 0);

    // 3. Billion-laughs XML entity bomb & recursive <use> cycle: refused cleanly.
    assert!(
        probe_svg_dimensions(svg_billion_laughs).is_none(),
        "billion-laughs DTD SVG must be refused"
    );
    assert!(
        probe_svg_dimensions(svg_recursive_use).is_none(),
        "recursive <use> cycle must be rejected cleanly by usvg without stack overflow or looping"
    );

    // 4. Hostile raster dimensions & malformed PNG bytes.
    assert!(probe_raster_dimensions(&[]).is_none());
    assert!(probe_raster_dimensions(b"\x89PNG\r\n\x1a\ntruncated").is_none());
    assert!(probe_raster_dimensions(b"NOT_AN_IMAGE_FORMAT").is_none());
    assert!(probe_raster_dimensions(&png_with_dimensions(0, 16)).is_none());
    assert!(
        probe_raster_dimensions(&png_with_dimensions(MAX_IMAGE_DIMENSION_PX + 1, 16)).is_none(),
        "width > MAX_IMAGE_DIMENSION_PX must be rejected"
    );
    assert!(
        probe_raster_dimensions(&png_with_dimensions(16, MAX_IMAGE_DIMENSION_PX + 1)).is_none(),
        "height > MAX_IMAGE_DIMENSION_PX must be rejected"
    );
    assert!(
        probe_raster_dimensions(&png_with_dimensions(40_000, 40_000)).is_none(),
        "40000x40000 pixel bomb must be rejected"
    );
    let oversized_bytes = vec![0_u8; MAX_IMAGE_BYTES + 1];
    assert!(probe_raster_dimensions(&oversized_bytes).is_none());
}

#[test]
fn hostile_svgs_and_oversized_malformed_rasters_stay_offline_and_bounded_in_layout() {
    let svg_xlink_http = br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="160" height="80">
        <image xlink:href="https://evil.example/track.png" width="160" height="80"/>
        <rect width="160" height="80" fill="red"/>
    </svg>"#;
    let svg_billion_laughs = br#"<?xml version="1.0"?>
        <!DOCTYPE svg [
            <!ENTITY lol "lol">
            <!ENTITY lol1 "&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;&lol;">
            <!ENTITY lol2 "&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;&lol1;">
            <!ENTITY lol3 "&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;&lol2;">
        ]>
        <svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">
            <text>&lol3;</text>
        </svg>"#;
    let svg_recursive_use = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50">
        <defs>
            <g id="loopA"><use href="#loopB"/></g>
            <g id="loopB"><use href="#loopA"/></g>
        </defs>
        <use href="#loopA"/>
    </svg>"##;
    assert_hostile_svg_and_raster_probes(svg_xlink_http, svg_billion_laughs, svg_recursive_use);

    // End-to-end package layout embedding hostile SVGs and malformed/oversized PNGs
    // (with cy="0" to force probing during layout) completes safely with bounded placeholders.
    let bad_png = png_with_dimensions(40_000, 40_000);
    let corrupt_png = b"\x89PNG\r\n\x1a\nbad-ihdr".to_vec();
    let extras = [
        PackagePart {
            part_path: "word/media/bomb.png",
            rel_id: Some("rIdBombPng"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/bomb.png"),
            content_type: None,
            bytes: bad_png,
        },
        PackagePart {
            part_path: "word/media/corrupt.png",
            rel_id: Some("rIdCorruptPng"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/corrupt.png"),
            content_type: None,
            bytes: corrupt_png,
        },
        PackagePart {
            part_path: "word/media/xlink.svg",
            rel_id: Some("rIdSvgXlink"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/xlink.svg"),
            content_type: None,
            bytes: svg_xlink_http.to_vec(),
        },
        PackagePart {
            part_path: "word/media/laughs.svg",
            rel_id: Some("rIdSvgLaughs"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/laughs.svg"),
            content_type: None,
            bytes: svg_billion_laughs.to_vec(),
        },
        PackagePart {
            part_path: "word/media/loop.svg",
            rel_id: Some("rIdSvgLoop"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/loop.svg"),
            content_type: None,
            bytes: svg_recursive_use.to_vec(),
        },
    ];

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:asvg="{ASVG_NS}">
            <w:body>
                {}
                {}
                {}
                {}
                {}
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        inline_pic_paragraph(1, "", "rIdBombPng"),
        inline_pic_paragraph(2, "", "rIdCorruptPng"),
        inline_pic_paragraph(3, &svg_blip_ext("rIdSvgXlink"), "rIdBombPng"),
        inline_pic_paragraph(4, &svg_blip_ext("rIdSvgLaughs"), "rIdCorruptPng"),
        inline_pic_paragraph(5, &svg_blip_ext("rIdSvgLoop"), "rIdBombPng"),
    );

    let pkg = build_pkg(&doc_xml, &default_styles(), &default_settings(), &extras);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout must survive hostile embedded media");
    let drawings = collect_drawings(&layout);
    assert_eq!(drawings.len(), 5);
    for db in &drawings {
        assert!(
            db.rect.width().is_finite() && (0.0..=MAX_DRAWING_EXTENT_PT).contains(&db.rect.width())
        );
        assert!(
            db.rect.height().is_finite()
                && (0.0..=MAX_DRAWING_EXTENT_PT).contains(&db.rect.height())
        );
    }
    // Rejected media (40000x40000 PNG bomb, corrupt PNG, billion-laughs DTD SVG, cyclic <use> SVG)
    // with cy="0" collapse cleanly to bounded zero-height fallback placeholders.
    assert_eq!(drawings[0].rect.height(), 0.0);
    assert_eq!(drawings[1].rect.height(), 0.0);
    assert_eq!(drawings[3].rect.height(), 0.0);
    assert!((drawings[4].rect.width() - 72.0).abs() < 0.5);
    assert_eq!(drawings[4].rect.height(), 0.0);
    // External xlink:href SVG probes outer aspect dims safely while blocking external refs.
    assert!((drawings[2].rect.width() - 72.0).abs() < 0.5);
    assert!((drawings[2].rect.height() - 36.0).abs() < 0.5);
}

#[test]
fn mixed_svg_css_url_refs_are_blocked_offline_at_layout_probe() {
    let svg_mixed_inline_style = br##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="60">
        <defs><clipPath id="c"><rect x="0" y="0" width="60" height="60"/></clipPath></defs>
        <rect width="120" height="60" style="clip-path:url(#c); fill:url(https://evil.example/paint.svg#grad)"/>
    </svg>"##;
    let probed_inline = probe_svg_dimensions(svg_mixed_inline_style)
        .expect("outer dims probe cleanly while external CSS url() is counted");
    assert_eq!(probed_inline.rejected_external_refs, 1);
    assert_eq!(probed_inline.rendered_image_nodes, 0);
    assert!((probed_inline.width_pt - 90.0).abs() < 0.5);
    assert!((probed_inline.height_pt - 45.0).abs() < 0.5);

    let svg_style_tag_and_attrs =
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="80">
        <style>
            @import url("https://evil.example/sheet.css");
            .leak { clip-path: url('#c'); stroke: url(file:///etc/passwd); }
        </style>
        <defs><clipPath id="c"><rect x="0" y="0" width="80" height="80"/></clipPath></defs>
        <rect class="leak" width="160" height="80" fill="url('http://evil.example/remote.svg#p')"/>
    </svg>"##;
    let probed_multi = probe_svg_dimensions(svg_style_tag_and_attrs)
        .expect("outer dims probe cleanly while multi-url CSS external refs are counted");
    assert_eq!(probed_multi.rejected_external_refs, 3);
    assert_eq!(probed_multi.rendered_image_nodes, 0);

    let fallback_png = png_with_dimensions(16, 16);
    let extras = [
        PackagePart {
            part_path: "word/media/fallback.png",
            rel_id: Some("rIdFallbackPng"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/fallback.png"),
            content_type: None,
            bytes: fallback_png,
        },
        PackagePart {
            part_path: "word/media/mixed_css.svg",
            rel_id: Some("rIdMixedCssSvg"),
            rel_type: Some(REL_TYPE_IMAGE),
            target: Some("media/mixed_css.svg"),
            content_type: None,
            bytes: svg_mixed_inline_style.to_vec(),
        },
    ];
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:pic="{PIC_NS}" xmlns:asvg="{ASVG_NS}">
            <w:body>
                {}
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body>
        </w:document>"#,
        inline_pic_paragraph(10, &svg_blip_ext("rIdMixedCssSvg"), "rIdFallbackPng"),
    );
    let pkg = build_pkg(&doc_xml, &default_styles(), &default_settings(), &extras);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("layout must stay offline and bounded for mixed CSS url() SVG");
    let drawings = collect_drawings(&layout);
    assert_eq!(drawings.len(), 1);
    assert!((drawings[0].rect.width() - 72.0).abs() < 0.5);
    assert!((drawings[0].rect.height() - 36.0).abs() < 0.5);
}

#[test]
fn cyclic_based_on_33_deep_terminates_deterministically() {
    let mut style_defs = String::new();
    // 33-node cycle: Cyc0 -> Cyc1 -> ... -> Cyc32 -> Cyc0.
    for i in 0..33 {
        let next = (i + 1) % 33;
        style_defs.push_str(&format!(
            r#"<w:style w:type="paragraph" w:styleId="Cyc{i}">
                <w:name w:val="Cyc{i}"/>
                <w:basedOn w:val="Cyc{next}"/>
                <w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr>
                <w:rPr><w:sz w:val="24"/></w:rPr>
            </w:style>"#
        ));
    }
    // 35-node acyclic deep chain exceeding MAX_STYLE_CHAIN_DEPTH (32): Deep34 -> ... -> Deep0 -> Normal.
    style_defs.push_str(
        r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr></w:style>"#,
    );
    for i in 0..35 {
        let parent = if i == 0 {
            "Normal".to_owned()
        } else {
            format!("Deep{}", i - 1)
        };
        style_defs.push_str(&format!(
            r#"<w:style w:type="paragraph" w:styleId="Deep{i}">
                <w:name w:val="Deep{i}"/>
                <w:basedOn w:val="{parent}"/>
            </w:style>"#
        ));
    }
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}">{style_defs}</w:styles>"#);
    let numbering_xml = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
            <w:abstractNum w:abstractNumId="1">
                <w:numStyleLink w:val="NumLinkSelf"/>
                <w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/><w:lvlText w:val="%1."/></w:lvl>
            </w:abstractNum>
            <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
        </w:numbering>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p><w:pPr><w:pStyle w:val="Cyc0"/></w:pPr><w:r><w:t>Cycle style 33 deep</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Deep34"/></w:pPr><w:r><w:t>Deep chain 35 deep</w:t></w:r></w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );

    let extras = [PackagePart {
        part_path: "word/numbering.xml",
        rel_id: Some("rIdNum"),
        rel_type: Some(REL_TYPE_NUMBERING),
        target: Some("numbering.xml"),
        content_type: Some(CONTENT_TYPE_NUMBERING),
        bytes: numbering_xml.into_bytes(),
    }];
    let pkg = build_pkg(&doc_xml, &styles_xml, &default_settings(), &extras);

    let theme = ThemeCatalog::from_package(&pkg);
    let compat = CompatibilityProfile::from_package(&pkg);
    let cascade = StyleCascade::from_package(&pkg, &theme, &compat);
    let cyc_resolved = cascade.resolve_paragraph(Some("Cyc0"), None, None);
    assert!((cyc_resolved.default_run_style.font_size_pt - 12.0).abs() < 1e-3);
    assert_eq!(cascade.style_num_id("Cyc0"), Some("1"));
    assert_eq!(cascade.style_num_id("Deep34"), None);

    let measurer = bundled_measurer();
    let layout_a = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("cyclic basedOn layout must terminate");
    let layout_b = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("repeat layout");
    assert_eq!(layout_a.pages.len(), 1);
    assert_eq!(
        layout_a.pages[0].content_hash(),
        layout_b.pages[0].content_hash()
    );
}

#[test]
fn cyclic_ref_pageref_chains_and_deep_nested_fields_terminate_boundedly() {
    // Nested complex field chain exceeding MAX_FIELD_EXPANSION_DEPTH (16): 22 levels deep.
    let mut nested_field = String::from(
        r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF bmA </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Leaf</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#,
    );
    for idx in 0..(MAX_FIELD_EXPANSION_DEPTH + 6) {
        nested_field = format!(
            r#"<w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> REF bmB </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r>{nested_field}<w:r><w:t>N{idx}</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r>"#
        );
    }

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            <w:p>
                <w:bookmarkStart w:id="1" w:name="bmA"/>
                <w:r><w:t>A:</w:t></w:r>
                <w:fldSimple w:instr="REF bmB"><w:r><w:t>cachedB</w:t></w:r></w:fldSimple>
                <w:fldSimple w:instr="PAGEREF bmB"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                <w:fldSimple w:instr="REF bmA"><w:r><w:t>self</w:t></w:r></w:fldSimple>
                <w:bookmarkEnd w:id="1"/>
            </w:p>
            <w:p><w:r><w:br w:type="page"/></w:r></w:p>
            <w:p>
                <w:bookmarkStart w:id="2" w:name="bmB"/>
                <w:r><w:t>B:</w:t></w:r>
                <w:fldSimple w:instr="REF bmA"><w:r><w:t>cachedA</w:t></w:r></w:fldSimple>
                <w:fldSimple w:instr="PAGEREF bmA"><w:r><w:t>0</w:t></w:r></w:fldSimple>
                <w:bookmarkEnd w:id="2"/>
            </w:p>
            <w:p>{nested_field}</w:p>
            <w:p>
                <w:bookmarkStart w:id="3" w:name="bmInert"/>
                <w:fldSimple w:instr="INCLUDETEXT file:///etc/passwd"><w:r><w:t>Inert</w:t></w:r></w:fldSimple>
                <w:bookmarkEnd w:id="3"/>
            </w:p>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(&doc_xml, &default_styles(), &default_settings(), &[]);
    let measurer = bundled_measurer();

    let layout_a = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("cyclic REF/PAGEREF layout must terminate");
    let layout_b = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("repeat cyclic REF/PAGEREF layout");

    assert_eq!(layout_a.pages.len(), 2);
    assert!(layout_a.bookmarks.contains_key("bmA"));
    assert!(layout_a.bookmarks.contains_key("bmB"));
    let bm_inert = layout_a.bookmarks.get("bmInert").expect("bmInert");
    assert_eq!(bm_inert.text, "Inert");
    assert!(!bm_inert.text.contains("/etc/passwd") && !bm_inert.text.contains("root:"));
    assert_eq!(
        layout_a.pages[0].content_hash(),
        layout_b.pages[0].content_hash()
    );
    assert_eq!(
        layout_a.pages[1].content_hash(),
        layout_b.pages[1].content_hash()
    );
}

#[test]
fn billion_laughs_ref_dag_bomb_terminates_boundedly() {
    let mut dag_paragraphs = String::new();
    for level in 0..20_usize {
        let next = level + 1;
        let bm_id = level + 1;
        dag_paragraphs.push_str(&format!(
            r#"<w:p>
                <w:bookmarkStart w:id="{bm_id}" w:name="bm{level}"/>
                <w:r><w:t>L{level}:</w:t></w:r>
                <w:fldSimple w:instr="REF bm{next}"><w:r><w:t>c{next}a</w:t></w:r></w:fldSimple>
                <w:fldSimple w:instr="REF bm{next}"><w:r><w:t>c{next}b</w:t></w:r></w:fldSimple>
                <w:bookmarkEnd w:id="{bm_id}"/>
            </w:p>"#
        ));
    }
    dag_paragraphs.push_str(
        r#"<w:p>
            <w:bookmarkStart w:id="21" w:name="bm20"/>
            <w:r><w:t>LEAF_LAUGHS_PAYLOAD_0123456789ABCDEF</w:t></w:r>
            <w:bookmarkEnd w:id="21"/>
        </w:p>"#,
    );

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            {dag_paragraphs}
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(&doc_xml, &default_styles(), &default_settings(), &[]);
    let measurer = bundled_measurer();

    let started = Instant::now();
    let layout_a = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("20-level REF DAG bomb must terminate boundedly");
    let elapsed = started.elapsed();
    let layout_b = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("repeat 20-level REF DAG bomb layout");

    assert!(
        elapsed < Duration::from_secs(2),
        "20-level REF DAG bomb took {:?}, exceeding 2s bound",
        elapsed
    );
    assert!(!layout_a.pages.is_empty());
    assert!(layout_a.pages.len() < MAX_LAYOUT_PAGES);
    assert_eq!(layout_a.pages.len(), layout_b.pages.len());
    for level in 0..=20 {
        let key = format!("bm{level}");
        let bm = layout_a
            .bookmarks
            .get(&key)
            .unwrap_or_else(|| panic!("expected bookmark {key}"));
        assert!(bm.text.len() <= MAX_BOOKMARK_TEXT_BYTES);
    }
    for (a, b) in layout_a.pages.iter().zip(layout_b.pages.iter()) {
        assert_eq!(a.content_hash(), b.content_hash());
    }
}

#[test]
fn deeply_nested_table_beyond_cap_and_oversized_cant_split_row_terminate_boundedly() {
    // 1. Table nested MAX_TABLE_DEPTH + 4 (12) levels deep.
    let mut nested = String::from(
        r#"<w:tbl><w:tblGrid><w:gridCol w:w="1200"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>DeepestLeaf</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
    );
    for lvl in 0..(MAX_TABLE_DEPTH + 3) {
        nested = format!(
            r#"<w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc>{nested}<w:p><w:r><w:t>Level{lvl}</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#
        );
    }

    // 2. Single cantSplit row > 2 full US Letter pages tall (115 lines * ~13.2pt > 1500pt vs 648pt usable height).
    let mut tall_cell_paras = String::new();
    for line in 1..=115 {
        tall_cell_paras.push_str(&format!(
            r#"<w:p><w:r><w:t>Oversized cantSplit line {line} spanning more than two full pages.</w:t></w:r></w:p>"#
        ));
    }

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
            {nested}
            <w:p><w:r><w:t>Intro before oversized cantSplit row.</w:t></w:r></w:p>
            <w:tbl>
                <w:tblPr><w:tblW w:w="6000" w:type="dxa"/></w:tblPr>
                <w:tblGrid><w:gridCol w:w="6000"/></w:tblGrid>
                <w:tr>
                    <w:trPr><w:cantSplit/></w:trPr>
                    <w:tc>{tall_cell_paras}</w:tc>
                </w:tr>
            </w:tbl>
            <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
        </w:body></w:document>"#
    );
    let pkg = build_pkg(&doc_xml, &default_styles(), &default_settings(), &[]);
    let measurer = bundled_measurer();

    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("deep table + >2-page cantSplit row must terminate");

    // Nested table depth is strictly capped at MAX_TABLE_DEPTH.
    let BlockBox::Table(top_nested) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected top nested table on page 0");
    };
    let observed_depth = max_nested_table_depth(top_nested);
    assert_eq!(observed_depth, MAX_TABLE_DEPTH);

    // > 2-page cantSplit row terminates cleanly in bounded page count (>= 3, well below MAX_LAYOUT_PAGES).
    assert!(
        layout.pages.len() >= 3,
        "expected > 2 pages for 115-line cantSplit row on US Letter, got {}",
        layout.pages.len()
    );
    assert!(layout.pages.len() < MAX_LAYOUT_PAGES);
    assert!(layout.pages.len() <= 10);
}
