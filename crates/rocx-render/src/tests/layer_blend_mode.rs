use super::*;

#[test]
fn push_layer_applies_blend_mode_opacity_and_bounded_gaussian_blur() {
    use rocx_paint_ir::LayerBlendMode;

    // 1. Multiply + opacity blend test
    let mut page = PageDisplayList::new(0, 100.0, 100.0).expect("page");
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(10.0, 10.0, 60.0, 60.0),
        color: Rgba8::rgb(0, 200, 200),
    });
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Multiply,
        opacity: 1.0,
        blur_radius_pt: 0.0,
    });
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(20.0, 20.0, 70.0, 70.0),
        color: Rgba8::rgb(200, 0, 0),
    });
    page.push(DisplayCommand::PopLayer);

    let tile = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 100,
            height_px: 100,
        },
        &NoopGlyphProvider,
    )
    .expect("rasterize");
    let px = |tile: &RgbaTile, x: usize, y: usize| -> [u8; 3] {
        let i = (y * usize::from(tile.width_px as u16) + x) * 4;
        [tile.pixels[i], tile.pixels[i + 1], tile.pixels[i + 2]]
    };
    // Overlap (30, 30) multiplies cyan (0, 200, 200) * red (200, 0, 0) -> near black!
    let overlap = px(&tile, 30, 30);
    assert!(overlap[0] < 10 && overlap[1] < 10 && overlap[2] < 10);

    // 2. Gaussian blur test (both exact sigma<=12 and 3-pass box sigma=20)
    //    plus split-tile seam invariance check.
    for sigma in [4.0_f32, 20.0_f32] {
        let mut blur_page = PageDisplayList::new(0, 120.0, 120.0).expect("page");
        blur_page.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Normal,
            opacity: 0.8,
            blur_radius_pt: sigma,
        });
        blur_page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(45.0, 45.0, 75.0, 75.0),
            color: Rgba8::BLACK,
        });
        blur_page.push(DisplayCommand::PopLayer);

        let full = rasterize_page_tile(
            &blur_page,
            &TileRequest {
                scale_factor: 1.0,
                origin_px: (0, 0),
                width_px: 120,
                height_px: 120,
            },
            &NoopGlyphProvider,
        )
        .expect("full");
        // Blur halo bleeds outside [45, 75] onto (40, 60).
        assert!(px(&full, 40, 60)[0] < 252);

        // Compare right half tile [60..120] against right half of full tile.
        let right = rasterize_page_tile(
            &blur_page,
            &TileRequest {
                scale_factor: 1.0,
                origin_px: (60, 0),
                width_px: 60,
                height_px: 120,
            },
            &NoopGlyphProvider,
        )
        .expect("right");
        assert_eq!(px(&full, 62, 60), px(&right, 2, 60));
    }
}

#[test]
fn stroke_glyph_run_outlines_with_brush_and_double_border() {
    use rocx_paint_ir::{
        BrushSpread, BrushStrokeStyle, PaintBrush, PaintGradientStop, StrokeCap, StrokeDash,
        StrokeJoin, StrokedGlyphRun,
    };

    struct BoxGlyphProvider;
    impl GlyphOutlineProvider for BoxGlyphProvider {
        fn glyph_outline(
            &self,
            _font_key: u64,
            _glyph_id: u32,
            _size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            let mut p = kurbo::BezPath::new();
            p.move_to((0.0, -16.0));
            p.line_to((16.0, -16.0));
            p.line_to((16.0, 0.0));
            p.line_to((0.0, 0.0));
            p.close_path();
            Some(p)
        }
    }

    let mut page = PageDisplayList::new(0, 120.0, 80.0).expect("page");
    page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: 1,
        size_pt: 20.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 65,
                x: 20.0,
                y: 40.0,
            },
            PositionedGlyph {
                glyph_id: 66,
                x: 60.0,
                y: 40.0,
            },
        ],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(20.0, 0.0),
                end: kurbo::Point::new(80.0, 0.0),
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
            },
            width_pt: 2.5,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Double,
            custom_dash: None,
        },
    })));

    let tile = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 120,
            height_px: 80,
        },
        &BoxGlyphProvider,
    )
    .expect("rasterize");
    let px = |x: usize, y: usize| -> [u8; 3] {
        let i = (y * 120 + x) * 4;
        [tile.pixels[i], tile.pixels[i + 1], tile.pixels[i + 2]]
    };
    // Interior of glyph box remains white (stroked only, not filled).
    assert_eq!(px(28, 32), [255, 255, 255]);
    // First glyph edge is red-tinted, second glyph edge is blue-tinted.
    let left_edge = px(20, 32);
    let right_edge = px(76, 32);
    assert!(left_edge[0] > left_edge[2]);
    assert!(right_edge[2] > right_edge[0]);
    let tile_repeat = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 120,
            height_px: 80,
        },
        &BoxGlyphProvider,
    )
    .expect("repeat rasterize");
    assert_eq!(tile.pixel_hash(), tile_repeat.pixel_hash());

    // Non-rectangular circular "O" glyph outline (outer r=18 + inner hole r=8) with Double stroke:
    // bbox corners stay pure white (NOT collapsed to inset rectangles), while ring edge gets ink.
    struct CircleRingProvider;
    impl GlyphOutlineProvider for CircleRingProvider {
        fn glyph_outline(
            &self,
            _font_key: u64,
            _glyph_id: u32,
            _size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            let mut ring = kurbo::Circle::new((0.0, 0.0), 18.0).to_path(0.1);
            for el in kurbo::Circle::new((0.0, 0.0), 8.0).to_path(0.1).elements() {
                ring.push(*el);
            }
            Some(ring)
        }
    }
    let mut ring_page = PageDisplayList::new(0, 100.0, 100.0).expect("page");
    ring_page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: 2,
        size_pt: 24.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![PositionedGlyph {
            glyph_id: 79,
            x: 50.0,
            y: 50.0,
        }],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::rgb(20, 20, 180)),
            width_pt: 6.0,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Double,
            custom_dash: None,
        },
    })));
    let ring_tile = rasterize_page_tile(
        &ring_page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 100,
            height_px: 100,
        },
        &CircleRingProvider,
    )
    .expect("ring rasterize");
    let rpx = |x: usize, y: usize| -> [u8; 3] {
        let i = (y * 100 + x) * 4;
        [
            ring_tile.pixels[i],
            ring_tile.pixels[i + 1],
            ring_tile.pixels[i + 2],
        ]
    };
    // Center hole stays white, bbox corners (31,31) outside circle stay white, circle contour has blue ink.
    assert_eq!(rpx(50, 50), [255, 255, 255]);
    assert_eq!(rpx(31, 31), [255, 255, 255]);
    assert!(rpx(68, 50)[2] > rpx(68, 50)[0]);
    assert!(rpx(58, 50)[2] > rpx(58, 50)[0]);
}

#[test]
fn nested_blur_layers_preserve_split_tile_seams_and_hidpi_transforms_work() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, LayerBlendMode, PaintBrush,
        PaintFillRule, PaintGradientStop, StrokeCap, StrokeDash, StrokeJoin,
    };

    // Nested blur layers crossing tile boundary x=60.
    let mut nested = PageDisplayList::new(0, 120.0, 120.0).expect("page");
    nested.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Normal,
        opacity: 1.0,
        blur_radius_pt: 6.0,
    });
    nested.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Normal,
        opacity: 0.9,
        blur_radius_pt: 4.0,
    });
    nested.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(40.0, 40.0, 62.0, 80.0),
        color: Rgba8::BLACK,
    });
    nested.push(DisplayCommand::PopLayer);
    nested.push(DisplayCommand::PopLayer);

    let full = rasterize_page_tile(
        &nested,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 120,
            height_px: 120,
        },
        &NoopGlyphProvider,
    )
    .expect("full");
    let right = rasterize_page_tile(
        &nested,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (60, 0),
            width_px: 60,
            height_px: 120,
        },
        &NoopGlyphProvider,
    )
    .expect("right");
    let px_row = |tile: &RgbaTile, x: usize, y: usize| -> [u8; 3] {
        let i = (y * tile.width_px as usize + x) * 4;
        [tile.pixels[i], tile.pixels[i + 1], tile.pixels[i + 2]]
    };
    assert_eq!(px_row(&full, 62, 60), px_row(&right, 2, 60));
    assert_eq!(px_row(&full, 70, 60), px_row(&right, 10, 60));

    // HiDPI scale_factor=2.0 + non-identity PushTransform with FillPathBrush & StrokePathBrush.
    let mut xf_page = PageDisplayList::new(0, 100.0, 100.0).expect("page");
    let mut rect_path = kurbo::BezPath::new();
    rect_path.move_to((0.0, 0.0));
    rect_path.line_to((20.0, 0.0));
    rect_path.line_to((20.0, 20.0));
    rect_path.line_to((0.0, 20.0));
    rect_path.close_path();
    xf_page.push(DisplayCommand::PushTransform(
        kurbo::Affine::translate((30.0, 20.0)) * kurbo::Affine::rotate(0.25),
    ));
    xf_page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(0.0, 0.0),
            end: kurbo::Point::new(20.0, 0.0),
            spread: BrushSpread::Pad,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(255, 0, 0),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(0, 255, 0),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    xf_page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: rect_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::BLACK),
            width_pt: 2.0,
            miter_limit: 4.0,
            cap: StrokeCap::Square,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: None,
        },
    })));
    xf_page.push(DisplayCommand::PopTransform);

    let hidpi_a = rasterize_page_tile(
        &xf_page,
        &TileRequest {
            scale_factor: 2.0,
            origin_px: (0, 0),
            width_px: 200,
            height_px: 200,
        },
        &NoopGlyphProvider,
    )
    .expect("hidpi a");
    let hidpi_b = rasterize_page_tile(
        &xf_page,
        &TileRequest {
            scale_factor: 2.0,
            origin_px: (0, 0),
            width_px: 200,
            height_px: 200,
        },
        &NoopGlyphProvider,
    )
    .expect("hidpi b");
    assert_eq!(hidpi_a.pixel_hash(), hidpi_b.pixel_hash());
    // Translated region around (40pt, 30pt) -> pixel (80, 60) at 2x has non-white ink.
    let sample = px_row(&hidpi_a, 78, 62);
    assert!(sample != [255, 255, 255]);
}

#[test]
fn hostile_new_paint_inputs_stay_bounded_without_panic_or_oom() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
        LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, StrokeCap, StrokeDash,
        StrokeJoin,
    };

    let mut extreme_path = kurbo::BezPath::new();
    extreme_path.move_to((1e12, 1e12));
    extreme_path.line_to((2e12, 2e12));
    extreme_path.close_path();

    let mut valid_path = kurbo::BezPath::new();
    valid_path.move_to((5.0, 5.0));
    valid_path.line_to((45.0, 5.0));
    valid_path.line_to((45.0, 45.0));
    valid_path.line_to((5.0, 45.0));
    valid_path.close_path();

    let tiny_img = Arc::new(RasterImageData {
        id: 99,
        width_px: 1,
        height_px: 1,
        rgba8: Arc::from(vec![0, 0, 0, 255]),
    });

    let mut page = PageDisplayList::new(0, 64.0, 64.0).expect("page");
    // Unbalanced pop & extreme blur radii
    page.push(DisplayCommand::PopLayer);
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Overlay,
        opacity: f32::NAN,
        blur_radius_pt: 1e9,
    });
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Darken,
        opacity: 1.0,
        blur_radius_pt: f32::INFINITY,
    });
    page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
        path: extreme_path.clone(),
        fill_rule: PaintFillRule::EvenOdd,
    })));
    // Oversized pattern tile (> MAX_PATTERN_TILE_DIM_PT)
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: valid_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::Pattern {
            image: tiny_img,
            tile_width_pt: 1e9,
            tile_height_pt: 1e9,
            opacity: 1.0,
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    // Excessive stops and custom dash intervals
    let stops = vec![
        PaintGradientStop {
            offset: 0.5,
            color: Rgba8::BLACK,
        };
        1_000
    ];
    page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: valid_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(0.0, 0.0),
                end: kurbo::Point::new(50.0, 50.0),
                spread: BrushSpread::Repeat,
                stops,
                transform: kurbo::Affine::IDENTITY,
            },
            width_pt: 2.0,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: Some((vec![2.0; 256], 0.0)),
        },
    })));
    // Intentionally leave layers & clips unpopped to test Drop/pop_all_state cleanup.

    let tile = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 64,
            height_px: 64,
        },
        &NoopGlyphProvider,
    )
    .expect("bounded hostile rasterization");
    assert_eq!(tile.pixels.len(), 64 * 64 * 4);
}

#[test]
fn rasterizes_text_effects_and_wordart_deterministically_into_non_blank_pixels() {
    use super::super::FontRegistryGlyphProvider;
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, W14_NS, WML_NS, WPS_NS, write_zip_deterministic,
    };
    use std::collections::BTreeMap;

    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:wps="{WPS_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:rPr>
                            <w:sz w:val="44"/>
                            <w14:glow w14:rad="101600"><w14:srgbClr w14:val="FFB300"><w14:alpha w14:val="80000"/></w14:srgbClr></w14:glow>
                            <w14:reflection w14:stA="65000" w14:endA="0" w14:dist="12700"/>
                            <w14:textOutline w14:w="19050"><w14:solidFill><w14:srgbClr w14:val="002266"/></w14:solidFill></w14:textOutline>
                            <w14:textFill><w14:gradFill>
                                <w14:gsLst>
                                    <w14:gs w14:pos="0"><w14:srgbClr w14:val="FF2200"/></w14:gs>
                                    <w14:gs w14:pos="100000"><w14:srgbClr w14:val="0055FF"/></w14:gs>
                                </w14:gsLst>
                                <w14:lin w14:ang="0"/>
                            </w14:gradFill></w14:textFill>
                        </w:rPr><w:t>FX</w:t></w:r>
                    </w:p>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="3657600" cy="1097280"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r>
                                    <w:rPr><w:sz w:val="40"/><w14:textOutline w14:w="12700"><w14:solidFill><w14:srgbClr w14:val="116622"/></w14:solidFill></w14:textOutline></w:rPr>
                                    <w:t>ARCH</w:t>
                                </w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr><a:prstTxWarp prst="textArchUp"><a:avLst/></a:prstTxWarp></wps:bodyPr>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:p><w:r><w:drawing><wp:inline>
                        <wp:extent cx="1463040" cy="1828800"/>
                        <a:graphic><a:graphicData uri="{WPS_NS}">
                            <wps:wsp>
                                <wps:spPr><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                <wps:txbx><w:txbxContent><w:p><w:r>
                                    <w:rPr><w:sz w:val="36"/><w14:textFill><w14:solidFill><w14:srgbClr w14:val="CC1144"/></w14:solidFill></w14:textFill></w:rPr>
                                    <w:t>VW</w:t>
                                </w:r></w:p></w:txbxContent></wps:txbx>
                                <wps:bodyPr vert="vert270"><a:prstTxWarp prst="textWave1"><a:avLst/></a:prstTxWarp></wps:bodyPr>
                            </wps:wsp>
                        </a:graphicData></a:graphic>
                    </wp:inline></w:drawing></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/></w:rPr></w:style></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let mut parts = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");

    let provider = FontRegistryGlyphProvider(&fonts);
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (50, 50),
        width_px: 360,
        height_px: 360,
    };
    let t1 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 1");
    let t2 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 2");
    assert_eq!(
        t1.pixel_hash(),
        t2.pixel_hash(),
        "RGBA rasterization must be deterministic"
    );
    let colored_px = t1
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[0] < 245 || px[1] < 245 || px[2] < 245)
        .count();
    assert!(
        colored_px > 400,
        "expected substantial colored ink for glow/gradient/wordart, got {colored_px}"
    );
    // Verify vertical vert270 WordArt fills distinct reddish pixels inside its page band (y in 210..360).
    let vert_ink = t1
        .pixels
        .as_chunks::<4>()
        .0
        .as_chunks::<360>()
        .0
        .iter()
        .skip(160)
        .flatten()
        .filter(|px| px[0] > 150 && px[1] < 100)
        .count();
    assert!(
        vert_ink > 20,
        "expected reddish vertical WordArt ink inside vert270 tile band, got {vert_ink}"
    );
}

#[test]
fn rasterizes_doughnut_true_hole_and_chart_ex_deterministically() {
    use super::super::FontRegistryGlyphProvider;
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{BlockBox, InlineSpacerKind, LayoutOptions, layout_document_full};
    use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        CX_NS, CX1_NS, DRAWINGML_NS, MC_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
        REL_TYPE_CHART, REL_TYPE_CHART_EX, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };
    use std::collections::BTreeMap;

    let c_ns = "http://schemas.openxmlformats.org/drawingml/2006/chart";
    let r_ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let wp_ns = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}" xmlns:wp="{wp_ns}" xmlns:a="{DRAWINGML_NS}" xmlns:c="{c_ns}" xmlns:mc="{MC_NS}" xmlns:cx="{CX_NS}" xmlns:cx1="{CX1_NS}">
  <w:body>
    <w:p><w:r><w:drawing><wp:inline>
      <wp:extent cx="3657600" cy="2743200"/>
      <a:graphic><a:graphicData uri="{c_ns}"><c:chart r:id="rIdDoughnut"/></a:graphicData></a:graphic>
    </wp:inline></w:drawing></w:r></w:p>
    <w:p><w:r><w:drawing><wp:inline>
      <wp:extent cx="3657600" cy="2286000"/>
      <a:graphic><a:graphicData uri="{c_ns}">
        <mc:AlternateContent><mc:Choice Requires="cx1"><cx1:chart r:id="rIdFunnel"/></mc:Choice><mc:Fallback><c:chart r:id="rIdMissing"/></mc:Fallback></mc:AlternateContent>
      </a:graphicData></a:graphic>
    </wp:inline></w:drawing></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="720" w:right="720" w:bottom="720" w:left="720"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let doughnut_xml = format!(
        r#"<c:chartSpace xmlns:c="{c_ns}" xmlns:a="{DRAWINGML_NS}">
  <c:spPr><a:solidFill><a:srgbClr val="00C0B0"/></a:solidFill></c:spPr>
  <c:chart><c:plotArea>
    <c:doughnutChart><c:holeSize val="60"/>
      <c:ser><c:idx val="0"/><c:order val="0"/>
        <c:spPr><a:solidFill><a:srgbClr val="DC2828"/></a:solidFill></c:spPr>
        <c:val><c:numLit><c:ptCount val="1"/><c:pt idx="0"><c:v>100</c:v></c:pt></c:numLit></c:val>
      </c:ser>
    </c:doughnutChart>
  </c:plotArea></c:chart>
</c:chartSpace>"#
    );
    let funnel_xml = format!(
        r#"<cx:chartSpace xmlns:cx="{CX_NS}">
  <cx:chartData><cx:data id="0">
    <cx:strDim type="cat"><cx:lvl ptCount="3"><cx:pt idx="0">Top</cx:pt><cx:pt idx="1">Mid</cx:pt><cx:pt idx="2">Bot</cx:pt></cx:lvl></cx:strDim>
    <cx:numDim type="val"><cx:lvl ptCount="3"><cx:pt idx="0">100</cx:pt><cx:pt idx="1">50</cx:pt><cx:pt idx="2">20</cx:pt></cx:lvl></cx:numDim>
  </cx:data></cx:chartData>
  <cx:chart><cx:plotArea><cx:plotAreaRegion><cx:series layoutId="funnel"><cx:dataId val="0"/></cx:series></cx:plotAreaRegion></cx:plotArea></cx:chart>
</cx:chartSpace>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"/></w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/><Override PartName="/word/charts/chartEx1.xml" ContentType="application/vnd.ms-office.chartex+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdDoughnut" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/><Relationship Id="rIdFunnel" Type="{REL_TYPE_CHART_EX}" Target="charts/chartEx1.xml"/></Relationships>"#
    );
    let mut parts = BTreeMap::new();
    parts.insert("[Content_Types].xml".to_owned(), ct.into_bytes());
    parts.insert("_rels/.rels".to_owned(), root_rels.into_bytes());
    parts.insert(
        "word/_rels/document.xml.rels".to_owned(),
        doc_rels.into_bytes(),
    );
    parts.insert("word/document.xml".to_owned(), doc_xml.into_bytes());
    parts.insert("word/styles.xml".to_owned(), styles_xml.into_bytes());
    parts.insert("word/settings.xml".to_owned(), settings_xml.into_bytes());
    parts.insert(
        "word/charts/chart1.xml".to_owned(),
        doughnut_xml.into_bytes(),
    );
    parts.insert(
        "word/charts/chartEx1.xml".to_owned(),
        funnel_xml.into_bytes(),
    );
    let borrowed: Vec<(String, &[u8])> = parts
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip = write_zip_deterministic(&borrowed).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let BlockBox::Paragraph(p0) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph 0");
    };
    let db0 = p0.lines[0]
        .spacers
        .iter()
        .find_map(|sp| match &sp.kind {
            InlineSpacerKind::InlineDrawing(Some(db)) => Some(db),
            _ => None,
        })
        .expect("doughnut box");
    let ring = db0
        .diagram_shapes
        .iter()
        .find(|s| s.fill_color.is_some() && s.vector_path.is_some())
        .expect("ring");
    let cx = ring.rect.center().x.round() as usize;
    let cy = ring.rect.center().y.round() as usize;
    let ring_sample_x = (ring.rect.center().x + ring.rect.width() * 0.4).round() as usize;

    let pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let provider = FontRegistryGlyphProvider(&fonts);
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 450,
        height_px: 520,
    };
    let t1 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 1");
    let t2 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 2");
    assert_eq!(
        t1.pixel_hash(),
        t2.pixel_hash(),
        "chart rasterization must be deterministic"
    );

    let idx = (cy * 450 + cx) * 4;
    let hole_px = [t1.pixels[idx], t1.pixels[idx + 1], t1.pixels[idx + 2]];
    // Center of doughnut hole exposes teal background (G & B high, R low).
    assert!(
        hole_px[0] < 30 && hole_px[1] > 170 && hole_px[2] > 155,
        "doughnut center hole was filled: {hole_px:?}"
    );

    let r_idx = (cy * 450 + ring_sample_x) * 4;
    let ring_px = [t1.pixels[r_idx], t1.pixels[r_idx + 1], t1.pixels[r_idx + 2]];
    assert!(
        ring_px[0] > 190 && ring_px[1] < 70,
        "expected red doughnut ring at ({ring_sample_x},{cy}): {ring_px:?}"
    );
}

#[test]
fn task_4_3_omml_border_box_strikes_and_colored_runs_rasterize_deterministically() {
    use super::super::FontRegistryGlyphProvider;
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::{PaintOptions, paint_document_layout};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    const OMML_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/math";
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">
  <w:body>
    <w:p>
      <m:oMathPara>
        <m:oMath>
          <m:borderBox>
            <m:borderBoxPr>
              <m:hideTop m:val="1"/><m:hideBot m:val="1"/>
              <m:hideLeft m:val="1"/><m:hideRight m:val="1"/>
              <m:strikeBLTR m:val="1"/><m:strikeTLBR m:val="1"/>
            </m:borderBoxPr>
            <m:e>
              <m:r>
                <w:rPr><w:color w:val="CC0000"/><w:highlight w:val="yellow"/><w:sz w:val="48"/></w:rPr>
                <m:t>M</m:t>
              </m:r>
            </m:e>
          </m:borderBox>
        </m:oMath>
      </m:oMathPara>
    </w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".into(), ct.as_bytes()),
        ("_rels/.rels".into(), root_rels.as_bytes()),
        ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
        ("word/document.xml".into(), doc_xml.as_bytes()),
        (
            "word/styles.xml".into(),
            format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
        (
            "word/settings.xml".into(),
            format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes(),
        ),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));
    let layout =
        layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
    let pages =
        paint_document_layout(&layout, &pkg, &fonts, &PaintOptions::default()).expect("paint");
    let provider = FontRegistryGlyphProvider(&fonts);
    let req = TileRequest {
        scale_factor: 2.0,
        origin_px: (0, 0),
        width_px: 1224,
        height_px: 400,
    };
    let t1 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 1");
    let t2 = rasterize_page_tile(&pages[0], &req, &provider).expect("raster 2");
    assert_eq!(t1.pixel_hash(), t2.pixel_hash());

    let (chunks, _) = t1.pixels.as_chunks::<4>();
    let has_yellow = chunks
        .iter()
        .any(|px| px[0] > 230 && px[1] > 230 && px[2] < 40);
    let has_red = chunks
        .iter()
        .any(|px| px[0] > 160 && px[1] < 40 && px[2] < 40);
    let has_dark_strike = chunks
        .iter()
        .any(|px| px[0] < 40 && px[1] < 40 && px[2] < 40);
    assert!(has_yellow, "expected yellow highlight pixels");
    assert!(has_red, "expected red math glyph pixels");
    assert!(has_dark_strike, "expected dark diagonal strike pixels");
}
