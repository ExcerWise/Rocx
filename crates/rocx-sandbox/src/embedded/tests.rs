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

    let large_chunk = Arc::new(RasterImageData {
        id: 2,
        width_px: 1,
        height_px: 1,
        rgba8: Arc::from(vec![0u8; super::MAX_PREDECODED_MEDIA_BYTES - 32]),
    });
    let mut artifacts = super::SanitizedEmbeddedArtifacts::default();
    let mut used = 0usize;
    let p1 = PartId::new("word/media/image1.png").expect("p1");
    let p2 = PartId::new("word/media/image2.svg").expect("p2");

    super::try_insert_predecoded(
        &mut artifacts,
        &mut used,
        &p1,
        PredecodedMediaEntry::Raster {
            raster: large_chunk,
            dpi: None,
        },
    );
    assert!(artifacts.predecoded_media.contains_key(&p1));

    // Adding the SVG (64 + 256 = 320 bytes) would exceed MAX_PREDECODED_MEDIA_BYTES.
    super::try_insert_predecoded(&mut artifacts, &mut used, &p2, svg_entry);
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
        ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/media/preview.png".to_owned(), b"pngdata"),
        // Executable MZ header triggers validate_or_strip_ole.
        ("word/embeddings/oleObject1.bin".to_owned(), b"MZ\x90\x00bad"),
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
    assert!(!doc_xml.contains("OLEObject"), "dangling o:OLEObject must be scrubbed: {doc_xml}");
    assert!(!doc_xml.contains("rId2"), "dangling OLE rId2 must be scrubbed: {doc_xml}");
    assert!(doc_xml.contains("imagedata") && doc_xml.contains("rId1"));
}

#[test]
fn predecode_budget_shrinks_for_large_raw_media_packages_while_preserving_probes() {
    assert_eq!(
        super::effective_predecode_budget_bytes(0),
        super::MAX_PREDECODED_MEDIA_BYTES
    );
    assert_eq!(
        super::effective_predecode_budget_bytes(80 * 1024 * 1024),
        super::MAX_PREDECODED_MEDIA_BYTES
    );
    assert_eq!(
        super::effective_predecode_budget_bytes(168 * 1024 * 1024),
        40 * 1024 * 1024
    );
    assert_eq!(super::effective_predecode_budget_bytes(208 * 1024 * 1024), 0);
    assert_eq!(super::effective_predecode_budget_bytes(250 * 1024 * 1024), 0);

    let part_tif = PartId::new("word/media/large_pkg.tiff").expect("part");
    let tiff_bytes = minimal_rgba_tiff_4x4();
    let mut out = super::SanitizedEmbeddedArtifacts::default();
    let mut cached = 0usize;
    let mut warnings = Vec::new();
    super::sanitize_image_or_svg_with_budget(
        &part_tif,
        Some("image/tiff"),
        &tiff_bytes,
        &mut out,
        &mut cached,
        0,
        &mut warnings,
    );
    assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
    assert!(
        out.preprobed_media.contains_key(&part_tif),
        "dimensions must still be probed when predecode budget is exhausted"
    );
    assert!(
        out.predecoded_media.is_empty(),
        "predecoded cache must respect zero remaining IPC headroom"
    );
}
