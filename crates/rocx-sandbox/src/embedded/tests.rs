use rocx_contracts::PartId;

use super::is_image_part;

#[test]
fn is_image_part_recognizes_jxl_extensions_mime_and_magic() {
    let jxl_part = PartId::new("word/media/pic1.jxl").expect("part id");
    let bin_part = PartId::new("word/media/pic1.bin").expect("part id");

    assert!(is_image_part(&jxl_part, None, &[]));
    assert!(is_image_part(&bin_part, Some("image/jxl"), &[]));
    assert!(is_image_part(&bin_part, None, &[0xFF, 0x0A, 0x01]));
    assert!(is_image_part(
        &bin_part,
        None,
        &[
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
        ]
    ));
    assert!(!is_image_part(&bin_part, None, b"NOTJXL"));
}

#[test]
fn preserves_inert_office_ole_extensions_and_blocks_executables() {
    for ext in [
        "xls", "xlsb", "xlsm", "doc", "docm", "ppt", "pptm", "sldx", "sldm", "bin",
    ] {
        let name = format!("Microsoft_Office_1.{ext}");
        assert!(
            super::ole_extension_passthrough_reason(&name, b"PK\x03\x04inert").is_none(),
            "expected .{ext} to pass through"
        );
    }

    assert!(super::ole_extension_passthrough_reason("payload.exe", b"inert").is_some());
    assert!(super::ole_extension_passthrough_reason("script.ps1", b"inert").is_some());
    assert!(super::ole_extension_passthrough_reason("chart.xlsm", b"MZ\x90\x00").is_some());
    assert!(super::ole_extension_passthrough_reason("ole.bin", b"\x7fELF").is_some());
    assert!(super::ole_extension_passthrough_reason("shebang.xls", b"#!/bin/sh").is_some());
    assert!(super::ole_extension_passthrough_reason("empty.xls", b"").is_some());
}

#[test]
fn predecoded_media_cache_tracks_raster_and_svg_bytes_and_enforces_cap() {
    use rocx_paint_ir::{DisplayCommand, PredecodedMediaEntry, RasterImageData, kurbo};
    use std::sync::Arc;

    let small_raster = Arc::new(RasterImageData {
        id: 1,
        width_px: 4,
        height_px: 4,
        rgba8: Arc::from(vec![0u8; 64]),
    });
    let svg_entry = PredecodedMediaEntry::Svg {
        width_px: 100.0,
        height_px: 100.0,
        commands: Arc::from(vec![
            DisplayCommand::PopOpacity,
            DisplayCommand::DrawImage {
                rect: kurbo::Rect::new(0.0, 0.0, 4.0, 4.0),
                image: Arc::clone(&small_raster),
                opacity: 1.0,
            },
        ]),
    };
    assert_eq!(
        super::estimate_predecoded_entry_bytes(&svg_entry),
        128 + 128 + 64
    );

    let budget = 512usize;
    let large_chunk = Arc::new(RasterImageData {
        id: 2,
        width_px: 1,
        height_px: 1,
        rgba8: Arc::from(vec![0u8; budget - 32]),
    });
    let mut artifacts = super::SanitizedEmbeddedArtifacts::default();
    let mut used = 0usize;
    let p1 = PartId::new("word/media/image1.png").expect("p1");
    let p2 = PartId::new("word/media/image2.svg").expect("p2");

    assert!(super::try_insert_predecoded_with_budget(
        &mut artifacts,
        &mut used,
        budget,
        &p1,
        PredecodedMediaEntry::Raster {
            raster: large_chunk,
            dpi: None,
        },
    ));
    assert!(artifacts.predecoded_media.contains_key(&p1));

    // Adding the SVG (64 + 256 = 320 bytes) would exceed the budget.
    assert!(!super::try_insert_predecoded_with_budget(
        &mut artifacts,
        &mut used,
        budget,
        &p2,
        svg_entry,
    ));
    assert!(!artifacts.predecoded_media.contains_key(&p2));
}

#[test]
fn estimate_and_validate_predecoded_svg_enforce_bounds_and_reject_hostile_commands() {
    use std::sync::Arc;

    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
        DisplayCommand, LayerBlendMode, MAX_BRUSH_STOPS, MAX_LAYER_BLUR_RADIUS_PT,
        MAX_PATTERN_TILE_DIM_PT, PaintBrush, PaintFillRule, PaintGradientStop, PositionedGlyph,
        PredecodedMediaCache, PredecodedMediaEntry, RasterImageData, Rgba8, StrokeCap, StrokeDash,
        StrokeJoin, StrokedGlyphRun, kurbo,
    };

    let tile_img = Arc::new(RasterImageData {
        id: 7,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from(vec![255_u8; 16]),
    });
    let mut rect_path = kurbo::BezPath::new();
    rect_path.move_to((0.0, 0.0));
    rect_path.line_to((40.0, 0.0));
    rect_path.line_to((40.0, 40.0));
    rect_path.close_path();

    let valid_cmds = vec![
        DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: rect_path.clone(),
            fill_rule: PaintFillRule::EvenOdd,
        })),
        DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Multiply,
            opacity: 0.75,
            blur_radius_pt: 8.0,
        },
        DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: rect_path.clone(),
            fill_rule: PaintFillRule::NonZero,
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(0.0, 0.0),
                end: kurbo::Point::new(40.0, 0.0),
                spread: BrushSpread::Pad,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::BLACK,
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::WHITE,
                    },
                ],
                transform: kurbo::Affine::IDENTITY,
            },
        })),
        DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path: rect_path.clone(),
            style: BrushStrokeStyle {
                brush: PaintBrush::Pattern {
                    image: Arc::clone(&tile_img),
                    tile_width_pt: 8.0,
                    tile_height_pt: 8.0,
                    opacity: 1.0,
                    transform: kurbo::Affine::IDENTITY,
                },
                width_pt: 2.0,
                miter_limit: 4.0,
                cap: StrokeCap::Round,
                join: StrokeJoin::Round,
                dash: StrokeDash::Solid,
                custom_dash: Some((vec![3.0, 1.5], 0.0)),
            },
        })),
        DisplayCommand::PopLayer,
        DisplayCommand::PopClip,
    ];
    assert!(super::validate_predecoded_svg_commands(&valid_cmds).is_ok());

    let svg_entry = PredecodedMediaEntry::Svg {
        width_px: 40.0,
        height_px: 40.0,
        commands: Arc::from(valid_cmds),
    };
    let estimated = super::estimate_predecoded_entry_bytes(&svg_entry);
    assert!(estimated > 900);

    let mut valid_cache = PredecodedMediaCache::new();
    valid_cache.insert(PartId::new("word/media/ok.svg").expect("ok"), svg_entry);
    assert!(super::validate_predecoded_media_cache(&valid_cache).is_ok());

    // Reject excessive brush stops (> MAX_BRUSH_STOPS).
    let bad_stops = vec![
        PaintGradientStop {
            offset: 0.5,
            color: Rgba8::BLACK,
        };
        MAX_BRUSH_STOPS + 1
    ];
    assert!(
        super::validate_predecoded_svg_commands(&[DisplayCommand::FillPathBrush(Box::new(
            BrushFillPath {
                path: rect_path.clone(),
                fill_rule: PaintFillRule::NonZero,
                brush: PaintBrush::LinearGradient {
                    start: kurbo::Point::new(0.0, 0.0),
                    end: kurbo::Point::new(10.0, 0.0),
                    spread: BrushSpread::Pad,
                    stops: bad_stops,
                    transform: kurbo::Affine::IDENTITY,
                },
            }
        ))])
        .is_err()
    );

    // Reject excessive blur radius (> MAX_LAYER_BLUR_RADIUS_PT).
    assert!(
        super::validate_predecoded_svg_commands(&[
            DisplayCommand::PushLayer {
                blend_mode: LayerBlendMode::Normal,
                opacity: 1.0,
                blur_radius_pt: MAX_LAYER_BLUR_RADIUS_PT + 1.0,
            },
            DisplayCommand::PopLayer,
        ])
        .is_err()
    );

    // Reject oversized pattern tile.
    assert!(
        super::validate_predecoded_svg_commands(&[DisplayCommand::FillPathBrush(Box::new(
            BrushFillPath {
                path: rect_path.clone(),
                fill_rule: PaintFillRule::NonZero,
                brush: PaintBrush::Pattern {
                    image: tile_img,
                    tile_width_pt: MAX_PATTERN_TILE_DIM_PT + 1.0,
                    tile_height_pt: 8.0,
                    opacity: 1.0,
                    transform: kurbo::Affine::IDENTITY,
                },
            }
        ))])
        .is_err()
    );

    // Reject extreme coordinates, unbalanced push/pop, and disallowed glyph/squiggle variants.
    let mut extreme = kurbo::BezPath::new();
    extreme.move_to((1e9, 0.0));
    assert!(
        super::validate_predecoded_svg_commands(&[DisplayCommand::FillPath {
            path: extreme,
            color: Rgba8::BLACK,
        }])
        .is_err()
    );

    assert!(
        super::validate_predecoded_svg_commands(&[DisplayCommand::PushClipPath(Box::new(
            ClipPathCommand {
                path: rect_path,
                fill_rule: PaintFillRule::NonZero,
            }
        )),])
        .is_err()
    );

    assert!(
        super::validate_predecoded_svg_commands(&[DisplayCommand::StrokeGlyphRun(Box::new(
            StrokedGlyphRun {
                font_key: 1,
                size_pt: 12.0,
                synthesis_flags: 0,
                variations: Vec::new(),
                glyphs: vec![PositionedGlyph {
                    glyph_id: 1,
                    x: 0.0,
                    y: 0.0,
                }],
                stroke: BrushStrokeStyle::default(),
            }
        ))])
        .is_err()
    );

    assert!(
        super::validate_predecoded_svg_commands(&[DisplayCommand::SpellSquiggle {
            start_x: 0.0,
            end_x: 10.0,
            baseline_y: 5.0,
            color: Rgba8::BLACK,
        }])
        .is_err()
    );
}

fn minimal_rgba_tiff_4x4() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0x49, 0x49, 0x2A, 0x00]); // II + 42
    out.extend_from_slice(&8_u32.to_le_bytes()); // IFD0 offset
    let bps_offset = 134_u32; // 8 + 2 + 10*12 + 4
    let px_offset = 142_u32; // bps_offset + 8
    out.extend_from_slice(&10_u16.to_le_bytes());
    let push_ifd = |buf: &mut Vec<u8>, tag: u16, ty: u16, count: u32, val: u32| {
        buf.extend_from_slice(&tag.to_le_bytes());
        buf.extend_from_slice(&ty.to_le_bytes());
        buf.extend_from_slice(&count.to_le_bytes());
        buf.extend_from_slice(&val.to_le_bytes());
    };
    push_ifd(&mut out, 256, 4, 1, 4); // ImageWidth
    push_ifd(&mut out, 257, 4, 1, 4); // ImageLength
    push_ifd(&mut out, 258, 3, 4, bps_offset); // BitsPerSample
    push_ifd(&mut out, 259, 3, 1, 1); // Compression = None
    push_ifd(&mut out, 262, 3, 1, 2); // PhotometricInterpretation = RGB
    push_ifd(&mut out, 273, 4, 1, px_offset); // StripOffsets
    push_ifd(&mut out, 277, 3, 1, 4); // SamplesPerPixel
    push_ifd(&mut out, 278, 4, 1, 4); // RowsPerStrip
    push_ifd(&mut out, 279, 4, 1, 64); // StripByteCounts
    push_ifd(&mut out, 338, 3, 1, 2); // ExtraSamples = Unassociated alpha
    out.extend_from_slice(&0_u32.to_le_bytes()); // Next IFD = 0
    for _ in 0..4 {
        out.extend_from_slice(&8_u16.to_le_bytes());
    }
    for _ in 0..16 {
        out.extend_from_slice(&[20, 140, 220, 255]);
    }
    out
}

#[test]
fn sanitize_handles_tiff_bounds_and_native_svg_brushes() {
    use rocx_paint_ir::{DisplayCommand, PredecodedMediaEntry};

    let part_tif = PartId::new("word/media/sample.tiff").expect("part");
    let part_bin = PartId::new("word/media/raw.bin").expect("part");
    assert!(is_image_part(&part_tif, None, &[]));
    assert!(is_image_part(&part_bin, Some("image/tiff"), &[]));
    assert!(is_image_part(
        &part_bin,
        None,
        &[0x49, 0x49, 0x2A, 0x00, 8, 0, 0, 0]
    ));
    assert!(is_image_part(
        &part_bin,
        None,
        &[0x4D, 0x4D, 0x00, 0x2A, 0, 8, 0, 0]
    ));

    let tiff_bytes = minimal_rgba_tiff_4x4();
    let mut out = super::SanitizedEmbeddedArtifacts::default();
    let mut cached = 0usize;
    let mut warnings = Vec::new();
    super::sanitize_image_or_svg(
        &part_tif,
        Some("image/tiff"),
        &tiff_bytes,
        &mut out,
        &mut cached,
        &mut warnings,
    );
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert!(matches!(
        out.predecoded_media.get(&part_tif),
        Some(PredecodedMediaEntry::Raster { raster, .. }) if raster.width_px == 4 && raster.height_px == 4
    ));

    // Truncated TIFF emits warning without panicking or populating cache.
    let mut bad_out = super::SanitizedEmbeddedArtifacts::default();
    let mut bad_cached = 0usize;
    let mut bad_warnings = Vec::new();
    super::sanitize_image_or_svg(
        &part_tif,
        Some("image/tiff"),
        &[0x49, 0x49, 0x2A, 0x00, 8, 0],
        &mut bad_out,
        &mut bad_cached,
        &mut bad_warnings,
    );
    assert_eq!(bad_warnings.len(), 1);
    assert!(bad_out.predecoded_media.is_empty());

    // SVG with linearGradient, radialGradient, pattern, and sibling clipPath passes IPC validation.
    let svg_part = PartId::new("word/media/rich.svg").expect("svg part");
    let rich_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="80" height="80">
            <defs>
                <linearGradient id="lg" x1="0" y1="0" x2="80" y2="0" gradientUnits="userSpaceOnUse">
                    <stop offset="0%" stop-color="#ff0000"/>
                    <stop offset="100%" stop-color="#0000ff"/>
                </linearGradient>
                <radialGradient id="rg" cx="40" cy="40" r="20" gradientUnits="userSpaceOnUse">
                    <stop offset="0%" stop-color="#ffffff"/>
                    <stop offset="100%" stop-color="#00aa00"/>
                </radialGradient>
                <pattern id="pat" width="8" height="8" patternUnits="userSpaceOnUse">
                    <rect width="4" height="4" fill="#222222"/>
                </pattern>
                <clipPath id="cp">
                    <rect x="0" y="0" width="50" height="50"/>
                    <rect x="30" y="0" width="50" height="50"/>
                </clipPath>
            </defs>
            <g clip-path="url(#cp)">
                <rect x="0" y="0" width="80" height="40" fill="url(#lg)"/>
                <circle cx="40" cy="55" r="18" fill="url(#rg)" stroke="url(#lg)" stroke-width="2"/>
                <rect x="0" y="40" width="30" height="30" fill="url(#pat)"/>
            </g>
        </svg>"##;
    let mut svg_out = super::SanitizedEmbeddedArtifacts::default();
    let mut svg_cached = 0usize;
    let mut svg_warnings = Vec::new();
    super::sanitize_image_or_svg(
        &svg_part,
        Some("image/svg+xml"),
        rich_svg,
        &mut svg_out,
        &mut svg_cached,
        &mut svg_warnings,
    );
    assert!(
        svg_warnings.is_empty(),
        "unexpected svg warnings: {svg_warnings:?}"
    );
    assert!(matches!(
        svg_out.predecoded_media.get(&svg_part),
        Some(PredecodedMediaEntry::Svg { commands, .. }) if commands.iter().any(|c| matches!(c, DisplayCommand::FillPathBrush(_)))
    ));
}

#[test]
fn stripping_executable_or_oversized_ole_scrubs_dangling_ole_object_ref() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OLE_OFFICE_NS, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_OLE_OBJECT,
        RELS_NS, VML_NS, WML_NS, serialize_ooxml_part, write_zip_deterministic,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="bin" ContentType="application/vnd.openxmlformats-officedocument.oleObject"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/preview.png"/><Relationship Id="rId2" Type="{REL_TYPE_OLE_OBJECT}" Target="embeddings/oleObject1.bin"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:v="{VML_NS}" xmlns:o="{OLE_OFFICE_NS}"><w:body><w:p><w:r><w:object><v:shape id="_x0000_i1025"><v:imagedata r:id="rId1"/></v:shape><o:OLEObject Type="Embed" ProgID="Package" ShapeID="_x0000_i1025" r:id="rId2"/></w:object></w:r></w:p></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/media/preview.png".to_owned(), b"pngdata"),
        // Executable MZ header triggers validate_or_strip_ole.
        (
            "word/embeddings/oleObject1.bin".to_owned(),
            b"MZ\x90\x00bad",
        ),
    ])
    .unwrap();

    let (mut pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut warnings = Vec::new();
    super::sanitize_embedded_elements(&mut pkg, false, &mut warnings);

    assert!(
        warnings
            .iter()
            .any(|w| w.message.contains("Stripped unsafe embedded object"))
    );
    let ole_id = PartId::new("word/embeddings/oleObject1.bin").unwrap();
    assert!(pkg.raw_part(&ole_id).is_none());
    let doc_xml = String::from_utf8(serialize_ooxml_part(pkg.main_part()).unwrap()).unwrap();
    assert!(
        !doc_xml.contains("OLEObject"),
        "dangling o:OLEObject must be scrubbed: {doc_xml}"
    );
    assert!(
        !doc_xml.contains("rId2"),
        "dangling OLE rId2 must be scrubbed: {doc_xml}"
    );
    assert!(doc_xml.contains("imagedata") && doc_xml.contains("rId1"));
}

#[test]
fn predecode_budget_shrinks_for_large_raw_media_packages_while_preserving_probes() {
    assert_eq!(
        super::effective_predecode_budget_bytes(0),
        super::MAX_PREDECODED_MEDIA_BYTES
    );
    assert_eq!(
        super::effective_predecode_budget_bytes(64 * 1024 * 1024),
        super::MAX_PREDECODED_MEDIA_BYTES
    );
    assert_eq!(
        super::effective_predecode_budget_bytes(408 * 1024 * 1024),
        40 * 1024 * 1024
    );
    assert_eq!(
        super::effective_predecode_budget_bytes(448 * 1024 * 1024),
        0
    );
    assert_eq!(
        super::effective_predecode_budget_bytes(500 * 1024 * 1024),
        0
    );

    let part_tif = PartId::new("word/media/large_pkg.tiff").expect("part");
    let tiff_bytes = minimal_rgba_tiff_4x4();
    let mut out = super::SanitizedEmbeddedArtifacts::default();
    let mut cached = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();
    super::sanitize_image_or_svg_with_budget(
        &part_tif,
        Some("image/tiff"),
        &tiff_bytes,
        &mut out,
        &mut cached,
        0,
        &mut skipped,
        &mut warnings,
    );
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert_eq!(skipped, 1, "skipped predecode counter must increment");
    assert!(
        out.preprobed_media.contains_key(&part_tif),
        "dimensions must still be probed when predecode budget is exhausted"
    );
    assert!(
        out.predecoded_media.is_empty(),
        "predecoded cache must respect zero remaining IPC headroom"
    );
}

#[test]
fn package_wire_size_includes_xml_dom_beyond_raw_parts() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS, write_zip_deterministic,
    };

    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let mut body = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>"#);
    for i in 0..200 {
        body.push_str(&format!("<w:p><w:r><w:t>paragraph {i}</w:t></w:r></w:p>"));
    }
    body.push_str("</w:body></w:document>");
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), body.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let raw_parts_bytes: usize = pkg
        .raw_parts()
        .values()
        .fold(0usize, |acc, b| acc.saturating_add(b.len()));
    let wire_bytes = crate::protocol::postcard_serialized_len(&pkg).expect("serialize package");
    assert!(
        wire_bytes > raw_parts_bytes,
        "wire bytes ({wire_bytes}) must exceed raw parts ({raw_parts_bytes})"
    );
    let base = super::IPC_PREDECODE_HEADROOM_BYTES - wire_bytes;
    let headroom_raw = super::effective_predecode_budget_bytes(base + raw_parts_bytes);
    let headroom_wire = super::effective_predecode_budget_bytes(base + wire_bytes);
    assert!(headroom_wire < headroom_raw);
}

#[test]
fn svg_and_raster_validators_and_byte_estimators_cover_all_variants_and_bounds() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
        DisplayCommand, LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop,
        PositionedGlyph, RasterImageData, Rgba8, StrokeCap, StrokeDash, StrokeJoin,
        StrokedGlyphRun, VariableGlyphRun, kurbo,
    };
    use std::sync::Arc;

    let img = Arc::new(RasterImageData {
        id: 1,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from(vec![255u8; 16]),
    });
    let mut path = kurbo::BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((10.0, 0.0));
    path.quad_to((12.0, 5.0), (10.0, 10.0));
    path.curve_to((5.0, 12.0), (2.0, 10.0), (0.0, 10.0));
    path.close_path();

    let grad = PaintBrush::LinearGradient {
        start: kurbo::Point::new(0.0, 0.0),
        end: kurbo::Point::new(10.0, 10.0),
        spread: BrushSpread::Pad,
        stops: vec![
            PaintGradientStop {
                offset: 0.0,
                color: Rgba8::rgb(255, 0, 0),
            },
            PaintGradientStop {
                offset: 1.0,
                color: Rgba8::rgb(0, 0, 255),
            },
        ],
        transform: kurbo::Affine::IDENTITY,
    };
    let radial = PaintBrush::RadialGradient {
        center0: kurbo::Point::new(5.0, 5.0),
        radius0: 0.0,
        center1: kurbo::Point::new(5.0, 5.0),
        radius1: 5.0,
        spread: BrushSpread::Pad,
        stops: vec![PaintGradientStop {
            offset: 0.5,
            color: Rgba8::rgb(0, 255, 0),
        }],
        transform: kurbo::Affine::IDENTITY,
    };
    let pat = PaintBrush::Pattern {
        image: Arc::clone(&img),
        tile_width_pt: 4.0,
        tile_height_pt: 4.0,
        opacity: 1.0,
        transform: kurbo::Affine::IDENTITY,
    };
    assert!(super::validate::estimate_brush_bytes(&PaintBrush::Solid(Rgba8::BLACK)) > 0);
    assert!(super::validate::estimate_brush_bytes(&grad) > 96);
    assert!(super::validate::estimate_brush_bytes(&radial) > 96);
    assert!(super::validate::estimate_brush_bytes(&pat) >= 112);

    let style = BrushStrokeStyle {
        brush: grad.clone(),
        width_pt: 2.0,
        dash: StrokeDash::Solid,
        custom_dash: Some((vec![2.0, 1.0], 0.0)),
        cap: StrokeCap::Butt,
        join: StrokeJoin::Miter,
        miter_limit: 4.0,
    };
    let cmds = [
        DisplayCommand::FillPath {
            path: path.clone(),
            color: Rgba8::BLACK,
        },
        DisplayCommand::StrokePathStyled {
            path: path.clone(),
            color: Rgba8::BLACK,
            width_pt: 1.0,
            dash: StrokeDash::Solid,
        },
        DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: path.clone(),
            fill_rule: PaintFillRule::EvenOdd,
        })),
        DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: path.clone(),
            fill_rule: PaintFillRule::NonZero,
            brush: pat.clone(),
        })),
        DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path: path.clone(),
            style: style.clone(),
        })),
        DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
            font_key: 0,
            size_pt: 12.0,
            synthesis_flags: 0,
            variations: vec![(0x7767_6874, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 0.0,
                y: 0.0,
            }],
            stroke: style,
        })),
        DisplayCommand::DrawGlyphRunStyled {
            font_key: 0,
            size_pt: 12.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0,
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 0.0,
                y: 0.0,
            }],
        },
        DisplayCommand::DrawGlyphRunVariable(Box::new(VariableGlyphRun {
            font_key: 0,
            size_pt: 12.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0,
            variations: vec![(0x7767_6874, 400.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 0.0,
                y: 0.0,
            }],
        })),
        DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Normal,
            opacity: 1.0,
            blur_radius_pt: 0.0,
        },
    ];
    for cmd in &cmds {
        assert!(super::validate::estimate_command_bytes(cmd) >= 128);
    }
}

#[test]
fn svg_and_raster_validators_enforce_geometry_and_brush_bounds() {
    use rocx_paint_ir::{
        BrushSpread, PaintBrush, PaintGradientStop, RasterImageData, Rgba8, kurbo,
    };
    use std::sync::Arc;

    let img = Arc::new(RasterImageData {
        id: 1,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from(vec![255u8; 16]),
    });
    let mut path = kurbo::BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((10.0, 0.0));
    path.quad_to((12.0, 5.0), (10.0, 10.0));
    path.curve_to((5.0, 12.0), (2.0, 10.0), (0.0, 10.0));
    path.close_path();

    let grad = PaintBrush::LinearGradient {
        start: kurbo::Point::new(0.0, 0.0),
        end: kurbo::Point::new(10.0, 10.0),
        spread: BrushSpread::Pad,
        stops: vec![
            PaintGradientStop {
                offset: 0.0,
                color: Rgba8::rgb(255, 0, 0),
            },
            PaintGradientStop {
                offset: 1.0,
                color: Rgba8::rgb(0, 0, 255),
            },
        ],
        transform: kurbo::Affine::IDENTITY,
    };
    let radial = PaintBrush::RadialGradient {
        center0: kurbo::Point::new(5.0, 5.0),
        radius0: 0.0,
        center1: kurbo::Point::new(5.0, 5.0),
        radius1: 5.0,
        spread: BrushSpread::Pad,
        stops: vec![PaintGradientStop {
            offset: 0.5,
            color: Rgba8::rgb(0, 255, 0),
        }],
        transform: kurbo::Affine::IDENTITY,
    };
    let pat = PaintBrush::Pattern {
        image: Arc::clone(&img),
        tile_width_pt: 4.0,
        tile_height_pt: 4.0,
        opacity: 1.0,
        transform: kurbo::Affine::IDENTITY,
    };

    assert!(super::validate::validate_svg_coord(f64::NAN).is_err());
    assert!(super::validate::validate_svg_coord(1e12).is_err());
    assert!(super::validate::validate_svg_rect(kurbo::Rect::new(0.0, 0.0, 10.0, 10.0)).is_ok());
    assert!(super::validate::validate_svg_affine(kurbo::Affine::IDENTITY).is_ok());
    assert!(super::validate::validate_svg_path(&path).is_ok());
    assert!(super::validate::validate_svg_stroke_width(0.0).is_err());
    assert!(super::validate::validate_svg_stroke_width(f64::INFINITY).is_err());
    assert!(super::validate::validate_svg_stroke_width(2.0).is_ok());
    assert!(super::validate::validate_raster_data(&img).is_ok());
    assert!(
        super::validate::validate_raster_data(&RasterImageData {
            id: 2,
            width_px: 0,
            height_px: 4,
            rgba8: Arc::from([]),
        })
        .is_err()
    );
    assert!(
        super::validate::validate_raster_data(&RasterImageData {
            id: 3,
            width_px: 20_000,
            height_px: 2,
            rgba8: Arc::from([]),
        })
        .is_err()
    );
    assert!(
        super::validate::validate_raster_data(&RasterImageData {
            id: 4,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from([0u8; 4]),
        })
        .is_err()
    );
    assert!(super::validate::validate_brush_stops(&[]).is_err());
    assert!(
        super::validate::validate_brush_stops(&[PaintGradientStop {
            offset: 1.5,
            color: Rgba8::BLACK,
        }])
        .is_err()
    );
    assert!(super::validate::validate_svg_brush(&grad).is_ok());
    assert!(super::validate::validate_svg_brush(&radial).is_ok());
    assert!(super::validate::validate_svg_brush(&pat).is_ok());
}

#[test]
fn sanitize_embedded_fonts_av_svg_external_refs_and_ole_edge_cases() {
    use rocx_contracts::{ImportWarningKind, ResourceLimits};
    use rocx_fonts::{
        DiscoveryMode, FontRegistry, FontResolveQuery, FontWeight, MAX_EMBEDDED_FONT_BYTES,
        obfuscate_odttf,
    };
    use rocx_store::{
        CONTENT_TYPE_FONT_TABLE, OoxmlPackage, REL_TYPE_AUDIO, REL_TYPE_FONT_TABLE, RELS_NS,
        TargetMode, WML_NS, WarningCollector, add_relationship, build_ooxml_part, ensure_part,
        ensure_raw_part, read_xml_bounded,
    };

    // Retrieve a real bundled SFNT face for valid font / ODTTF testing.
    let reg = FontRegistry::new(DiscoveryMode::BundledOnly);
    let resolved = reg
        .resolve(&FontResolveQuery {
            family: "Calibri",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("bundled Calibri metric twin");
    let (sfnt_data, _) = reg.face_data(resolved.key).expect("bundled Carlito bytes");
    let sfnt_bytes = sfnt_data.as_slice();
    let guid = "{01234567-89AB-CDEF-0123-456789ABCDEF}";
    let odttf_bytes = obfuscate_odttf(guid, sfnt_bytes).expect("obfuscate odttf");

    let mut pkg = OoxmlPackage::new_blank();
    let ft_id = PartId::new("word/fontTable.xml").unwrap();
    let ft_xml = format!(
        r#"<w:fonts xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
            <w:font w:name="Carlito">
                <w:embedRegular r:id="rId1" w:fontKey="{guid}"/>
                <w:embedBold r:id="rId2" w:fontKey="BAD-GUID"/>
                <w:embedItalic r:id="rId3"/>
            </w:font>
        </w:fonts>"#
    );
    let raw_ft = read_xml_bounded(ft_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
    let ft_part = build_ooxml_part(
        ft_id.clone(),
        CONTENT_TYPE_FONT_TABLE,
        &raw_ft,
        &mut WarningCollector::new(8),
    )
    .unwrap();
    ensure_part(&mut pkg, ft_part).unwrap();
    let main_id = pkg.main_part_id().clone();
    let _ = add_relationship(
        &mut pkg,
        Some(&main_id),
        REL_TYPE_FONT_TABLE,
        "fontTable.xml",
        TargetMode::Internal,
    );

    let ok_odttf_id = PartId::new("word/fonts/font1.odttf").unwrap();
    let bad_guid_id = PartId::new("word/fonts/font2.odttf").unwrap();
    let no_guid_id = PartId::new("word/fonts/font3.odttf").unwrap();
    let plain_ttf_id = PartId::new("word/fonts/plain.ttf").unwrap();
    let corrupt_ttf_id = PartId::new("word/fonts/corrupt.ttf").unwrap();
    let oversized_ttf_id = PartId::new("word/fonts/huge.ttf").unwrap();
    ensure_raw_part(
        &mut pkg,
        ok_odttf_id.clone(),
        "application/vnd.openxmlformats-officedocument.obfuscatedFont",
        odttf_bytes.clone(),
    )
    .unwrap();
    ensure_raw_part(
        &mut pkg,
        bad_guid_id.clone(),
        "application/vnd.openxmlformats-officedocument.obfuscatedFont",
        odttf_bytes,
    )
    .unwrap();
    ensure_raw_part(
        &mut pkg,
        no_guid_id.clone(),
        "application/vnd.openxmlformats-officedocument.obfuscatedFont",
        vec![0u8; 64],
    )
    .unwrap();
    ensure_raw_part(
        &mut pkg,
        plain_ttf_id.clone(),
        "font/ttf",
        sfnt_bytes.to_vec(),
    )
    .unwrap();
    ensure_raw_part(
        &mut pkg,
        corrupt_ttf_id.clone(),
        "font/ttf",
        b"not-a-font".to_vec(),
    )
    .unwrap();
    ensure_raw_part(
        &mut pkg,
        oversized_ttf_id.clone(),
        "font/ttf",
        vec![0u8; MAX_EMBEDDED_FONT_BYTES + 1],
    )
    .unwrap();

    for (rid, target) in [
        ("rId1", "fonts/font1.odttf"),
        ("rId2", "fonts/font2.odttf"),
        ("rId3", "fonts/font3.odttf"),
    ] {
        let _ = add_relationship(
            &mut pkg,
            Some(&ft_id),
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/font",
            target,
            TargetMode::Internal,
        );
        let _ = rid;
    }

    // Audio part with executable magic disguised as .mp3 -> stripped; SVG with external URI ref -> Repair warning; corrupt SVG & raster -> warnings.
    let bad_av_id = PartId::new("word/media/clip.mp3").unwrap();
    ensure_raw_part(
        &mut pkg,
        bad_av_id.clone(),
        "audio/mpeg",
        b"MZ\x90\x00evil".to_vec(),
    )
    .unwrap();
    let _ = add_relationship(
        &mut pkg,
        Some(&main_id),
        REL_TYPE_AUDIO,
        "media/clip.mp3",
        TargetMode::Internal,
    );

    let ext_svg_id = PartId::new("word/media/ext.svg").unwrap();
    let ext_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20"><image href="https://evil.example/x.png" width="10" height="10"/><rect width="20" height="20" fill="red"/></svg>"#;
    ensure_raw_part(
        &mut pkg,
        ext_svg_id.clone(),
        "image/svg+xml",
        ext_svg.to_vec(),
    )
    .unwrap();

    let bad_svg_id = PartId::new("word/media/bad.svg").unwrap();
    ensure_raw_part(
        &mut pkg,
        bad_svg_id.clone(),
        "image/svg+xml",
        b"<svg>broken".to_vec(),
    )
    .unwrap();

    let bad_png_id = PartId::new("word/media/bad.png").unwrap();
    ensure_raw_part(
        &mut pkg,
        bad_png_id.clone(),
        "image/png",
        b"\x89PNG\r\n\x1a\nbad".to_vec(),
    )
    .unwrap();

    let mut warnings = Vec::new();
    let sanitized = super::sanitize_embedded_elements(&mut pkg, false, &mut warnings);

    assert!(
        sanitized
            .validated_embedded_fonts
            .contains_key(&ok_odttf_id)
    );
    assert!(
        sanitized
            .validated_embedded_fonts
            .contains_key(&plain_ttf_id)
    );
    assert!(
        !sanitized
            .validated_embedded_fonts
            .contains_key(&bad_guid_id)
    );
    assert!(!sanitized.validated_embedded_fonts.contains_key(&no_guid_id));
    assert!(
        !sanitized
            .validated_embedded_fonts
            .contains_key(&corrupt_ttf_id)
    );
    assert!(
        !sanitized
            .validated_embedded_fonts
            .contains_key(&oversized_ttf_id)
    );
    assert!(
        pkg.raw_part(&bad_av_id).is_none(),
        "unsafe AV must be stripped"
    );
    assert!(sanitized.predecoded_media.contains_key(&ext_svg_id));
    assert!(
        warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Repair && w.message.contains("external URI"))
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.part.as_deref() == Some("word/media/bad.svg"))
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.part.as_deref() == Some("word/media/bad.png"))
    );

    // Split multi-byte UTF-8 sequence straddling byte 512 must not break `<svg` sniffing.
    let mut split_svg = b"<svg xmlns='http://www.w3.org/2000/svg'><!-- ".to_vec();
    while split_svg.len() < 511 {
        split_svg.push(b'a');
    }
    split_svg.extend_from_slice("é".as_bytes()); // bytes 511..513 straddle 512
    split_svg.extend_from_slice(b" --></svg>");
    assert!(super::validate::is_svg_part(
        "word/media/unknown.bin",
        None,
        &split_svg
    ));

    // OLE edge cases: empty payload and oversized payload.
    assert!(super::ole_extension_passthrough_reason("obj.bin", &[]).is_some());
    assert!(super::ole_extension_passthrough_reason("obj.unknown", b"data").is_some());
    // Skip-media mode still strips unsafe AV parts.
    let mut skip_pkg = OoxmlPackage::new_blank();
    ensure_raw_part(
        &mut skip_pkg,
        bad_av_id.clone(),
        "audio/mpeg",
        b"MZ\x90\x00evil".to_vec(),
    )
    .unwrap();
    let mut skip_warnings = Vec::new();
    let _ = super::sanitize_embedded_elements(&mut skip_pkg, true, &mut skip_warnings);
    assert!(skip_pkg.raw_part(&bad_av_id).is_none());
}

fn encode_solid_rgb_bmp(w: u32, h: u32, bgr: [u8; 3]) -> Vec<u8> {
    let row_bytes = (w as usize) * 3;
    let row_stride = (row_bytes + 3) & !3;
    let pixel_bytes = row_stride * (h as usize);
    let file_size = 54 + pixel_bytes;
    let mut out = Vec::with_capacity(file_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&54_u32.to_le_bytes());
    out.extend_from_slice(&40_u32.to_le_bytes());
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&24_u16.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&2835_u32.to_le_bytes());
    out.extend_from_slice(&2835_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    let mut row = Vec::with_capacity(row_stride);
    for _ in 0..w {
        row.extend_from_slice(&bgr);
    }
    row.resize(row_stride, 0);
    for _ in 0..h {
        out.extend_from_slice(&row);
    }
    out
}

#[test]
fn adaptive_raster_scale_plan_fits_multiple_images_and_keeps_unscaled_probes() {
    use rocx_contracts::{ImportWarningKind, ResourceLimits};
    use rocx_layout::ProbedMediaInfo;
    use rocx_paint_ir::PredecodedMediaEntry;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, RELS_NS, WML_NS,
        write_zip_deterministic,
    };

    let bmp_a = encode_solid_rgb_bmp(200, 200, [200, 120, 40]);
    let bmp_b = encode_solid_rgb_bmp(200, 200, [40, 80, 200]);
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="bmp" ContentType="image/bmp"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media/a.bmp"/><Relationship Id="rId2" Type="{REL_TYPE_IMAGE}" Target="media/b.bmp"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p/></w:body></w:document>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/media/a.bmp".to_owned(), &bmp_a),
        ("word/media/b.bmp".to_owned(), &bmp_b),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut image_keys = std::collections::BTreeSet::new();
    image_keys.insert("word/media/a.bmp".to_owned());
    image_keys.insert("word/media/b.bmp".to_owned());
    let empty = std::collections::BTreeSet::new();
    let font_refs = std::collections::BTreeMap::new();

    // Each image is 200*200*4 = 160,000 bytes (320,000 total). Budget 160,000 must trigger scaling.
    let budget = 160_000_usize;
    let plan =
        super::compute_raster_display_scale(&pkg, &font_refs, &image_keys, &empty, &empty, budget);
    assert!(
        plan.scale < 0.999,
        "expected adaptive downscale, got {plan:?}"
    );

    let mut out = super::SanitizedEmbeddedArtifacts::default();
    let mut cached = 0usize;
    let mut skipped = 0usize;
    let mut warnings = Vec::new();
    for (part_name, data) in [("word/media/a.bmp", &bmp_a), ("word/media/b.bmp", &bmp_b)] {
        let part_id = PartId::new(part_name).unwrap();
        super::sanitize_image_or_svg_with_plan(
            &part_id,
            Some("image/bmp"),
            data,
            &mut out,
            &mut cached,
            budget,
            plan,
            &mut skipped,
            &mut warnings,
        );
        assert_eq!(
            out.preprobed_media.get(&part_id),
            Some(&ProbedMediaInfo::Raster {
                width_px: 200,
                height_px: 200,
                dpi: out.preprobed_media.get(&part_id).and_then(|p| match p {
                    ProbedMediaInfo::Raster { dpi, .. } => *dpi,
                    ProbedMediaInfo::Svg { .. } => None,
                }),
            }),
            "preprobed_media must keep unscaled dimensions for {part_name}"
        );
        match out.predecoded_media.get(&part_id) {
            Some(PredecodedMediaEntry::Raster { raster, .. }) => {
                assert!(raster.width_px < 200 && raster.height_px < 200);
            }
            other => panic!("expected scaled raster for {part_name}, got {other:?}"),
        }
    }
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert_eq!(skipped, 0, "all images must fit when adaptively scaled");
    assert!(cached <= budget);

    // Corrupt raster still emits UnreadablePart warning even with zero remaining budget.
    let bad_id = PartId::new("word/media/corrupt.png").unwrap();
    let mut bad_out = super::SanitizedEmbeddedArtifacts::default();
    let mut bad_cached = 0usize;
    let mut bad_skipped = 0usize;
    let mut bad_warnings = Vec::new();
    super::sanitize_image_or_svg_with_plan(
        &bad_id,
        Some("image/png"),
        b"\x89PNG\r\n\x1a\ncorrupt",
        &mut bad_out,
        &mut bad_cached,
        0,
        super::RasterScalePlan::NATIVE,
        &mut bad_skipped,
        &mut bad_warnings,
    );
    assert_eq!(bad_skipped, 0);
    assert_eq!(bad_warnings.len(), 1);
    assert_eq!(bad_warnings[0].kind, ImportWarningKind::UnreadablePart);
}
