use super::*;

#[test]
fn rejects_synthetic_draw_image_exceeding_limits_and_bounds_cache() {
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 32,
        height_px: 32,
    };
    let rect = kurbo::Rect::new(0.0, 0.0, 16.0, 16.0);

    // 1. Pixel count > MAX_RASTER_PIXELS (12_000 x 12_000 = 144_000_000 > 134_217_728).
    let mut over_pixels_page = PageDisplayList::new(0, 64.0, 64.0).unwrap();
    over_pixels_page.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 1001,
            width_px: 12_000,
            height_px: 12_000,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        rasterize_page_tile(&over_pixels_page, &req, &NoopGlyphProvider),
        Err(RenderError::ImageLimitExceeded(_))
    ));

    // 2. Single dimension > MAX_IMAGE_DIMENSION_PX.
    let mut over_dim_page = PageDisplayList::new(0, 64.0, 64.0).unwrap();
    over_dim_page.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 1002,
            width_px: MAX_IMAGE_DIMENSION_PX + 1,
            height_px: 1,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        rasterize_page_tile(&over_dim_page, &req, &NoopGlyphProvider),
        Err(RenderError::ImageLimitExceeded(_))
    ));

    // 3. Zero dimensions and RGBA8 length mismatch.
    let mut zero_dim_page = PageDisplayList::new(0, 64.0, 64.0).unwrap();
    zero_dim_page.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 1003,
            width_px: 0,
            height_px: 4,
            rgba8: Arc::from([]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        rasterize_page_tile(&zero_dim_page, &req, &NoopGlyphProvider),
        Err(RenderError::InvalidDimensions(_))
    ));

    let mut bad_len_page = PageDisplayList::new(0, 64.0, 64.0).unwrap();
    bad_len_page.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 1004,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        rasterize_page_tile(&bad_len_page, &req, &NoopGlyphProvider),
        Err(RenderError::InvalidDimensions(_))
    ));

    // 4. Exceeding MAX_CACHED_IMAGES (1_024) distinct images succeeds cleanly.
    let mut many_page = PageDisplayList::new(0, 64.0, 64.0).unwrap();
    for idx in 1_u64..=1_030 {
        many_page.push(DisplayCommand::DrawImage {
            rect,
            image: Arc::new(RasterImageData {
                id: idx,
                width_px: 1,
                height_px: 1,
                rgba8: Arc::from([10, 20, 30, 255]),
            }),
            opacity: 1.0,
        });
    }
    let tile = rasterize_page_tile(&many_page, &req, &NoopGlyphProvider)
        .expect("many distinct images render cleanly under cache cap");
    assert_eq!(tile.pixels.len(), 32 * 32 * 4);
}

#[test]
fn vello_cpu_rasterizes_markup_change_bars_and_highlights_deterministically() {
    use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
    use rocx_store::{
        CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_COMMENTS, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::super::FontRegistryGlyphProvider;

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:commentRangeStart w:id="1"/>
                  <w:r><w:t xml:space="preserve">Base </w:t></w:r>
                  <w:ins w:id="10" w:author="Alice"><w:r><w:t xml:space="preserve">inserted </w:t></w:r></w:ins>
                  <w:del w:id="11" w:author="Bob"><w:r><w:delText>deleted</w:delText></w:r></w:del>
                  <w:commentRangeEnd w:id="1"/>
                  <w:r><w:commentReference w:id="1"/></w:r>
                </w:p>
              </w:body>
            </w:document>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}">
              <w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>Check</w:t></w:r></w:p></w:comment>
            </w:comments>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal">
                <w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="22"/></w:rPr>
              </w:style>
            </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdComments" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/></Relationships>"#
    );
    let entries = [
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
    ];
    let zip = write_zip_deterministic(&entries).expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("open pkg")
        .0;

    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));

    let no_layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::NoMarkup,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("no markup layout");
    let all_layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .expect("all markup layout");

    let no_pages =
        paint_document_layout(&no_layout, &pkg, &fonts, &PaintOptions::default()).expect("no");
    let all_pages = paint_document_layout(
        &all_layout,
        &pkg,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            show_comment_highlights: true,
            active_comment_id: Some("1".to_owned()),
            ..PaintOptions::default()
        },
    )
    .expect("all");

    let width_px = all_pages[0].width_pt.round() as u32;
    let height_px = all_pages[0].height_pt.round() as u32;
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px,
        height_px,
    };
    let provider = FontRegistryGlyphProvider(&fonts);
    let tile_no = rasterize_page_tile(&no_pages[0], &req, &provider).expect("raster no");
    let tile_all_1 = rasterize_page_tile(&all_pages[0], &req, &provider).expect("raster all 1");
    let tile_all_2 = rasterize_page_tile(&all_pages[0], &req, &provider).expect("raster all 2");

    assert_eq!(tile_all_1.pixel_hash(), tile_all_2.pixel_hash());
    assert_eq!(tile_all_1.pixels, tile_all_2.pixels);
    assert_ne!(tile_no.pixel_hash(), tile_all_1.pixel_hash());

    let margin_limit_px = (all_layout.pages[0].content_rect.x0.floor() as usize).saturating_sub(2);
    let mut all_margin_non_white = 0usize;
    let mut no_margin_non_white = 0usize;
    for y in 0..height_px as usize {
        for x in 0..margin_limit_px {
            let idx = (y * width_px as usize + x) * 4;
            if tile_all_1.pixels[idx..idx + 4] != [255, 255, 255, 255] {
                all_margin_non_white += 1;
            }
            if tile_no.pixels[idx..idx + 4] != [255, 255, 255, 255] {
                no_margin_non_white += 1;
            }
        }
    }
    assert!(
        all_margin_non_white > 0,
        "expected non-white change-bar pixels in outer left margin"
    );
    assert_eq!(
        no_margin_non_white, 0,
        "NoMarkup outer left margin must remain pure white"
    );
}

#[test]
fn rasterizes_table_cell_revisions_with_all_markup_overlays() {
    use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{LayoutOptions, layout_document_full};
    use rocx_paint_ir::painter::{PaintOptions, paint_document_layout};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS, write_zip_deterministic,
    };

    use super::super::FontRegistryGlyphProvider;

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:tcPr><w:cellIns w:id="1" w:author="Alice"/></w:tcPr><w:p><w:r><w:t>Ins</w:t></w:r></w:p></w:tc>
                        <w:tc><w:tcPr><w:cellDel w:id="2" w:author="Bob"/></w:tcPr><w:p><w:r><w:delText>Del</w:delText></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
            </w:body></w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(Arc::clone(&fonts));

    let no_layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).unwrap();
    let all_layout = layout_document_full(
        &pkg,
        &measurer,
        None,
        &LayoutOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: MarkupFilter::default(),
            ..LayoutOptions::default()
        },
    )
    .unwrap();
    let no_pages =
        paint_document_layout(&no_layout, &pkg, &fonts, &PaintOptions::default()).unwrap();
    let all_pages = paint_document_layout(
        &all_layout,
        &pkg,
        &fonts,
        &PaintOptions {
            markup_mode: MarkupViewMode::AllMarkup,
            ..PaintOptions::default()
        },
    )
    .unwrap();

    let width_px = all_pages[0].width_pt.round() as u32;
    let height_px = all_pages[0].height_pt.round() as u32;
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px,
        height_px,
    };
    let provider = FontRegistryGlyphProvider(&fonts);
    let tile_no = rasterize_page_tile(&no_pages[0], &req, &provider).unwrap();
    let tile_all = rasterize_page_tile(&all_pages[0], &req, &provider).unwrap();
    assert_ne!(tile_no.pixel_hash(), tile_all.pixel_hash());
}

#[test]
fn variable_glyph_run_rasterizes_deterministically() {
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_paint_ir::{VariableGlyphRun, kurbo::Shape as _};

    use crate::FontRegistryGlyphProvider;

    let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = fonts
        .register_font_bytes(None, build_var_sfnt_for_render_test(), 0)
        .expect("register var font");
    let provider = FontRegistryGlyphProvider(&fonts);
    let wght = u32::from_be_bytes(*b"wght");

    let outline_400 = provider
        .glyph_outline_variable(key.0, 1, 24.0, 0, &[(wght, 400.0)])
        .expect("outline 400");
    let outline_700 = provider
        .glyph_outline_variable(key.0, 1, 24.0, 0, &[(wght, 700.0)])
        .expect("outline 700");
    assert!(outline_700.bounding_box().x1 > outline_400.bounding_box().x1);

    let make_tile = |weight_val: f32| {
        let mut page = PageDisplayList::new(0, 120.0, 120.0).expect("page");
        page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key: key.0,
                size_pt: 24.0,
                color: Rgba8::BLACK,
                synthesis_flags: 0,
                variations: vec![(wght, weight_val)],
                glyphs: vec![PositionedGlyph {
                    glyph_id: 1,
                    x: 20.0,
                    y: 80.0,
                }],
            },
        )));
        let req = TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 120,
            height_px: 120,
        };
        rasterize_page_tile(&page, &req, &provider).expect("rasterize")
    };

    let tile_400_a = make_tile(400.0);
    let tile_400_b = make_tile(400.0);
    let tile_700 = make_tile(700.0);
    assert_eq!(tile_400_a.pixel_hash(), tile_400_b.pixel_hash());
    assert_ne!(tile_400_a.pixel_hash(), tile_700.pixel_hash());

    assert!(
        NoopGlyphProvider
            .glyph_outline_variable(key.0, 1, 24.0, 0, &[(wght, 700.0)])
            .is_none()
    );
    let mut styled_page = PageDisplayList::new(0, 120.0, 120.0).expect("page");
    styled_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 24.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0b11,
            variations: vec![(wght, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 20.0,
                y: 80.0,
            }],
        },
    )));
    styled_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 0.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0,
            variations: vec![(wght, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 20.0,
                y: 80.0,
            }],
        },
    )));
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 120,
        height_px: 120,
    };
    let styled_tile = rasterize_page_tile(&styled_page, &req, &provider).expect("styled tile");
    assert_ne!(styled_tile.pixel_hash(), tile_700.pixel_hash());
}

#[test]
fn tile_culling_skips_offscreen_glyphs_caches_outlines_and_keeps_rotated_runs() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingProvider(AtomicUsize);
    impl super::super::GlyphOutlineProvider for CountingProvider {
        fn glyph_outline(
            &self,
            _font_key: u64,
            _glyph_id: u32,
            _size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            self.0.fetch_add(1, Ordering::Relaxed);
            let mut p = kurbo::BezPath::new();
            p.move_to((0.0, 0.0));
            p.line_to((8.0, 0.0));
            p.line_to((8.0, 8.0));
            p.line_to((0.0, 8.0));
            p.close_path();
            Some(p)
        }
    }

    let mut page = PageDisplayList::new(0, 600.0, 800.0).expect("page");
    let mut glyphs = Vec::new();
    // 20 identical visible glyphs at y=20 inside tile [0..100, 0..100].
    for i in 0..20 {
        glyphs.push(PositionedGlyph {
            glyph_id: 7,
            x: 5.0 + (i as f32) * 3.0,
            y: 20.0,
        });
    }
    // Offscreen glyphs far below tile [0..100, 0..100] with distinct glyph_ids.
    for i in 0..30 {
        glyphs.push(PositionedGlyph {
            glyph_id: 100 + i,
            x: 20.0,
            y: 500.0 + (i as f32) * 4.0,
        });
    }
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs,
    });

    let provider = CountingProvider(AtomicUsize::new(0));
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 100,
        height_px: 100,
    };
    let tile = rasterize_page_tile(&page, &req, &provider).expect("rasterize");
    assert_eq!(
        provider.0.load(Ordering::Relaxed),
        1,
        "off-tile glyph_ids must be culled and repeated in-tile glyph_id must hit cache"
    );
    assert!(tile.pixels.as_chunks::<4>().0.iter().any(|px| px[0] < 255));

    // Under PushTransform rotation, culling is bypassed so transformed glyphs near edge draw.
    let mut rot_page = PageDisplayList::new(0, 600.0, 800.0).expect("rot page");
    rot_page.push(DisplayCommand::PushTransform(kurbo::Affine::translate((
        50.0, -450.0,
    ))));
    rot_page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs: vec![PositionedGlyph {
            glyph_id: 200,
            x: 10.0,
            y: 480.0,
        }],
    });
    rot_page.push(DisplayCommand::PopTransform);
    let rot_provider = CountingProvider(AtomicUsize::new(0));
    let rot_tile = rasterize_page_tile(&rot_page, &req, &rot_provider).expect("rot tile");
    assert_eq!(rot_provider.0.load(Ordering::Relaxed), 1);
    assert!(
        rot_tile
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] < 255)
    );
}

#[test]
fn renders_rotated_btlr_and_upright_vertical_columns_to_distinct_ink_regions() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingProvider(AtomicUsize);
    impl super::super::GlyphOutlineProvider for CountingProvider {
        fn glyph_outline(
            &self,
            _font_key: u64,
            _glyph_id: u32,
            _size_pt: f32,
        ) -> Option<kurbo::BezPath> {
            self.0.fetch_add(1, Ordering::Relaxed);
            let mut p = kurbo::BezPath::new();
            p.move_to((0.0, 0.0));
            p.line_to((8.0, 0.0));
            p.line_to((8.0, 8.0));
            p.line_to((0.0, 8.0));
            p.close_path();
            Some(p)
        }
    }

    let mut page = PageDisplayList::new(0, 200.0, 200.0).expect("page");
    // Left column: rotated -90 deg CCW (`btLr`-style) advancing upward from (40, 120).
    page.push(DisplayCommand::PushTransform(
        kurbo::Affine::translate((40.0, 120.0))
            * kurbo::Affine::rotate(-std::f64::consts::FRAC_PI_2),
    ));
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 210,
                x: 0.0,
                y: 0.0,
            },
            PositionedGlyph {
                glyph_id: 211,
                x: 12.0,
                y: 0.0,
            },
        ],
    });
    page.push(DisplayCommand::PopTransform);
    // Right column: upright vertical glyphs stacked downward around x=140, y=30..60.
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 212,
                x: 140.0,
                y: 35.0,
            },
            PositionedGlyph {
                glyph_id: 213,
                x: 140.0,
                y: 55.0,
            },
        ],
    });

    let provider = CountingProvider(AtomicUsize::new(0));
    let req = TileRequest {
        scale_factor: 1.0,
        origin_px: (0, 0),
        width_px: 200,
        height_px: 200,
    };
    let tile = rasterize_page_tile(&page, &req, &provider).expect("rasterize");
    assert_eq!(provider.0.load(Ordering::Relaxed), 4);
    let has_ink_in = |x0: usize, x1: usize, y0: usize, y1: usize| -> bool {
        (y0..y1).any(|y| {
            (x0..x1).any(|x| {
                let off = (y * 200 + x) * 4;
                tile.pixels[off] < 255 || tile.pixels[off + 1] < 255 || tile.pixels[off + 2] < 255
            })
        })
    };
    assert!(
        has_ink_in(30, 55, 95, 130),
        "expected ink in rotated btLr vertical column region"
    );
    assert!(
        has_ink_in(135, 160, 20, 65),
        "expected ink in upright vertical column region"
    );
}

#[test]
fn push_clip_path_honors_even_odd_and_nonzero_winding_rules() {
    use rocx_paint_ir::{ClipPathCommand, PaintFillRule};

    let mut clip_path = kurbo::BezPath::new();
    // Two concentric clockwise squares.
    clip_path.move_to((20.0, 20.0));
    clip_path.line_to((80.0, 20.0));
    clip_path.line_to((80.0, 80.0));
    clip_path.line_to((20.0, 80.0));
    clip_path.close_path();
    clip_path.move_to((35.0, 35.0));
    clip_path.line_to((65.0, 35.0));
    clip_path.line_to((65.0, 65.0));
    clip_path.line_to((35.0, 65.0));
    clip_path.close_path();

    let render_with_rule = |rule: PaintFillRule| -> RgbaTile {
        let mut page = PageDisplayList::new(0, 100.0, 100.0).expect("page");
        page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: clip_path.clone(),
            fill_rule: rule,
        })));
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 100.0, 100.0),
            color: Rgba8::rgb(200, 40, 40),
        });
        page.push(DisplayCommand::PopClip);
        rasterize_page_tile(
            &page,
            &TileRequest {
                scale_factor: 1.0,
                origin_px: (0, 0),
                width_px: 100,
                height_px: 100,
            },
            &NoopGlyphProvider,
        )
        .expect("rasterize")
    };

    let even_odd = render_with_rule(PaintFillRule::EvenOdd);
    let non_zero = render_with_rule(PaintFillRule::NonZero);
    assert_ne!(even_odd.pixel_hash(), non_zero.pixel_hash());

    let px = |tile: &RgbaTile, x: usize, y: usize| -> [u8; 4] {
        let i = (y * 100 + x) * 4;
        [
            tile.pixels[i],
            tile.pixels[i + 1],
            tile.pixels[i + 2],
            tile.pixels[i + 3],
        ]
    };
    // Outer ring (x=25, y=25) is filled in both.
    assert_eq!(px(&even_odd, 25, 25), [200, 40, 40, 255]);
    assert_eq!(px(&non_zero, 25, 25), [200, 40, 40, 255]);
    // Inner square (x=50, y=50) stays white in EvenOdd, red in NonZero.
    assert_eq!(px(&even_odd, 50, 50), [255, 255, 255, 255]);
    assert_eq!(px(&non_zero, 50, 50), [200, 40, 40, 255]);
}

#[test]
fn fill_and_stroke_path_brush_render_gradients_and_tiled_patterns() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, PaintBrush, PaintFillRule,
        PaintGradientStop, StrokeCap, StrokeDash, StrokeJoin,
    };

    let mut rect_path = kurbo::BezPath::new();
    rect_path.move_to((10.0, 10.0));
    rect_path.line_to((110.0, 10.0));
    rect_path.line_to((110.0, 50.0));
    rect_path.line_to((10.0, 50.0));
    rect_path.close_path();

    let mut page = PageDisplayList::new(0, 160.0, 160.0).expect("page");
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(10.0, 0.0),
            end: kurbo::Point::new(110.0, 0.0),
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
    })));

    // Radial gradient circle at (40, 100)
    let circle = kurbo::Circle::new((40.0, 100.0), 25.0).to_path(0.1);
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: circle.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::RadialGradient {
            center0: kurbo::Point::new(40.0, 100.0),
            radius0: 0.0,
            center1: kurbo::Point::new(40.0, 100.0),
            radius1: 25.0,
            spread: BrushSpread::Pad,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(0, 255, 0),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(255, 255, 0),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));

    // Pattern brush tiled 2x2 pixels over a 40x40 path
    let pat_pixels = Arc::from(vec![
        0_u8, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255,
    ]);
    let pat_img = Arc::new(RasterImageData {
        id: 42,
        width_px: 2,
        height_px: 2,
        rgba8: pat_pixels,
    });
    let mut pat_path = kurbo::BezPath::new();
    pat_path.move_to((90.0, 80.0));
    pat_path.line_to((130.0, 80.0));
    pat_path.line_to((130.0, 120.0));
    pat_path.line_to((90.0, 120.0));
    pat_path.close_path();
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: pat_path,
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::Pattern {
            image: pat_img,
            tile_width_pt: 8.0,
            tile_height_pt: 8.0,
            opacity: 1.0,
            transform: kurbo::Affine::translate((90.0, 80.0)),
        },
    })));

    // Brushed stroke outline around gradient rect
    page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: rect_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::rgb(20, 20, 20)),
            width_pt: 3.0,
            miter_limit: 4.0,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            dash: StrokeDash::Dashed,
            custom_dash: None,
        },
    })));

    let tile = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 160,
            height_px: 160,
        },
        &NoopGlyphProvider,
    )
    .expect("rasterize");
    let px = |x: usize, y: usize| -> [u8; 3] {
        let i = (y * 160 + x) * 4;
        [tile.pixels[i], tile.pixels[i + 1], tile.pixels[i + 2]]
    };
    // Linear gradient shifts from red on left to blue on right.
    assert!(px(20, 30)[0] > px(20, 30)[2]);
    assert!(px(100, 30)[2] > px(100, 30)[0]);
    // Radial gradient center is greenish.
    assert!(px(40, 100)[1] > 200);
    // Pattern tile repeats alternating black & white quadrants under bilinear sampling.
    assert!(px(92, 82)[0] < 80);
    assert!(px(96, 82)[0] > 175);
    assert!(px(100, 82)[0] < 80);
    assert!(px(92, 86)[0] > 175);
    let tile_repeat = rasterize_page_tile(
        &page,
        &TileRequest {
            scale_factor: 1.0,
            origin_px: (0, 0),
            width_px: 160,
            height_px: 160,
        },
        &NoopGlyphProvider,
    )
    .expect("repeat rasterize");
    assert_eq!(tile.pixel_hash(), tile_repeat.pixel_hash());
}
