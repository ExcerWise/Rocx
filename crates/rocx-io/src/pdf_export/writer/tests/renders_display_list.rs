use super::*;

#[test]
fn renders_display_list_to_valid_pdf_bytes() {
    let blank_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    let blank_bytes = render_with_bundled(&[blank_page]).expect("build blank pdf");

    let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(72.0, 72.0, 540.0, 144.0),
        color: Rgba8::rgb(30, 64, 175),
    });
    let bytes = render_with_bundled(&[page.clone()]).expect("build pdf");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
    assert_ne!(bytes, blank_bytes);

    let page2 = PageDisplayList::new(1, 595.3, 841.9).unwrap();
    let multi_bytes = render_with_bundled(&[page, page2]).expect("build multipage pdf");
    assert!(multi_bytes.starts_with(b"%PDF-1."));
    assert!(multi_bytes.windows(5).any(|w| w == b"%%EOF"));
    assert!(multi_bytes.len() > bytes.len());
}

#[test]
fn renders_all_vector_commands_clips_and_squiggles_to_pdf() {
    let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(36.0, 36.0, 576.0, 756.0),
        color: Rgba8::rgba(20, 120, 40, 200),
        width_pt: 2.0,
    });

    let mut path = kurbo::BezPath::new();
    path.move_to((72.0, 200.0));
    path.line_to((200.0, 200.0));
    path.quad_to((240.0, 240.0), (200.0, 280.0));
    path.curve_to((160.0, 300.0), (120.0, 300.0), (72.0, 280.0));
    path.close_path();

    page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        50.0, 150.0, 400.0, 400.0,
    )));
    page.push(DisplayCommand::FillPath {
        path: path.clone(),
        color: Rgba8::rgb(180, 40, 140),
    });
    page.push(DisplayCommand::StrokePath {
        path,
        color: Rgba8::rgb(10, 20, 30),
        width_pt: 1.5,
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 72.0,
        end_x: 180.0,
        baseline_y: 350.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::rgb(0, 0, 0),
        glyphs: vec![PositionedGlyph {
            glyph_id: 42,
            x: 72.0,
            y: 340.0,
        }],
    });
    page.push(DisplayCommand::PopClip);

    let bytes = render_with_bundled(&[page]).expect("build vector pdf");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
}

#[test]
fn skips_malformed_paths_clips_and_rejects_empty_or_invalid_pages() {
    assert!(matches!(
        render_with_bundled(&[]),
        Err(IoError::PdfExport(_))
    ));

    let mut invalid_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    invalid_page.width_pt = f64::NAN;
    assert!(matches!(
        render_with_bundled(&[invalid_page]),
        Err(IoError::PdfExport(_))
    ));

    let mut huge_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    huge_page.width_pt = f64::MAX;
    assert!(matches!(
        render_with_bundled(&[huge_page]),
        Err(IoError::PdfExport(_))
    ));

    let mut leading_line_to = kurbo::BezPath::new();
    leading_line_to.move_to((0.0, 0.0));
    leading_line_to.line_to((10.0, 10.0));
    leading_line_to.elements_mut()[0] = kurbo::PathEl::LineTo(kurbo::Point::new(5.0, 5.0));

    let mut nan_path = kurbo::BezPath::new();
    nan_path.move_to((0.0, f64::NAN));
    nan_path.line_to((10.0, 10.0));

    let mut page = PageDisplayList::new(0, 200.0, 200.0).unwrap();
    page.push(DisplayCommand::PopClip);
    page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        f64::NAN,
        0.0,
        50.0,
        50.0,
    )));
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(f64::INFINITY, 0.0, 10.0, 10.0),
        color: Rgba8::rgb(0, 0, 0),
    });
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0),
        color: Rgba8::rgb(0, 0, 0),
        width_pt: 0.0,
    });
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0),
        color: Rgba8::rgb(0, 0, 0),
        width_pt: f64::NAN,
    });
    page.push(DisplayCommand::FillPath {
        path: leading_line_to,
        color: Rgba8::rgb(200, 0, 0),
    });
    page.push(DisplayCommand::StrokePath {
        path: nan_path,
        color: Rgba8::rgb(0, 200, 0),
        width_pt: 1.0,
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: -1e20,
        end_x: 1e20,
        baseline_y: 100.0,
        color: Rgba8::rgb(220, 38, 38),
    });

    let bytes = render_with_bundled(&[page]).expect("safely build pdf");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));

    let mut wide_page = PageDisplayList::new(0, 100_000.0, 200.0).unwrap();
    wide_page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        0.0, 0.0, 100_000.0, 200.0,
    )));
    wide_page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        f64::NAN,
        0.0,
        10.0,
        10.0,
    )));
    wide_page.push(DisplayCommand::PopClip);
    wide_page.push(DisplayCommand::SpellSquiggle {
        start_x: 0.0,
        end_x: 100_000.0,
        baseline_y: 100.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    wide_page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 1e39, 10.0),
        color: Rgba8::rgb(0, 0, 0),
    });
    wide_page.push(DisplayCommand::PopClip);

    let wide_bytes = render_with_bundled(&[wide_page]).expect("safely build wide pdf");
    assert!(wide_bytes.starts_with(b"%PDF-1."));
    assert!(wide_bytes.windows(5).any(|w| w == b"%%EOF"));
}

#[test]
fn skips_f32_overflowing_1e40_coordinates_without_panicking_or_inf() {
    let mut overflow_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    overflow_page.width_pt = 1e40;
    assert!(matches!(
        render_with_bundled(&[overflow_page]),
        Err(IoError::PdfExport(_))
    ));

    let blank_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    let blank_bytes = render_with_bundled(&[blank_page]).expect("blank pdf");

    let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 1e40, 100.0),
        color: Rgba8::rgb(255, 0, 0),
    });
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(10.0, 10.0, 100.0, 100.0),
        color: Rgba8::rgb(0, 255, 0),
        width_pt: 1e40,
    });

    let mut overflow_path = kurbo::BezPath::new();
    overflow_path.move_to((0.0, 0.0));
    overflow_path.line_to((1e40, 50.0));
    overflow_path.line_to((50.0, -1e40));
    overflow_path.close_path();
    page.push(DisplayCommand::FillPath {
        path: overflow_path.clone(),
        color: Rgba8::rgb(0, 0, 255),
    });
    page.push(DisplayCommand::StrokePath {
        path: overflow_path,
        color: Rgba8::rgb(0, 0, 255),
        width_pt: 2.0,
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 10.0,
        end_x: 1e40,
        baseline_y: 120.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: -1e40,
        end_x: 200.0,
        baseline_y: 140.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 10.0,
        end_x: 200.0,
        baseline_y: 1e40,
        color: Rgba8::rgb(220, 38, 38),
    });

    let bytes = render_with_bundled(&[page]).expect("1e40 commands safely skipped");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
    assert_eq!(bytes, blank_bytes);
    assert!(!bytes.windows(3).any(|w| w == b"inf" || w == b"NaN"));
}

#[test]
fn unwinds_active_clips_and_tags_on_panic_before_surface_drop() {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut doc = krilla::Document::new();
        let settings = krilla::page::PageSettings::from_wh(612.0, 792.0).unwrap();
        let mut pdf_page = doc.start_page_with(settings);
        let mut surface = pdf_page.surface();
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let mut image_cache = BTreeMap::new();
        let page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
        let mut writer = PdfPageWriter::new(
            &mut surface,
            &fonts,
            &page,
            (612.0, 792.0),
            &mut image_cache,
            None,
            None,
        );
        writer
            .replay_command(&DisplayCommand::PushClip(kurbo::Rect::new(
                10.0, 10.0, 100.0, 100.0,
            )))
            .expect("push outer clip");
        writer
            .replay_command(&DisplayCommand::PushClip(kurbo::Rect::new(
                20.0, 20.0, 80.0, 80.0,
            )))
            .expect("push inner clip");
        assert_eq!(writer.push_stack.len(), 2);
        writer
            .surface
            .start_tagged(krilla::tagging::ContentTag::Other);
        writer.active_surface_tag = true;
        panic!("simulated krilla panic while clips and tags are active");
    }));

    let payload = result.expect_err("catch_unwind must catch simulated panic without aborting");
    assert_eq!(
        panic_message(payload.as_ref()),
        "simulated krilla panic while clips and tags are active"
    );
}

#[test]
fn rejects_synthetic_draw_image_exceeding_limits_and_bounds_cache() {
    let rect = kurbo::Rect::new(72.0, 72.0, 144.0, 144.0);

    const { assert!(12_000 <= MAX_IMAGE_DIMENSION_PX) };
    const { assert!(12_000_u64 * 12_000_u64 > rocx_paint_ir::MAX_RASTER_PIXELS) };
    let mut over_pixels = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    over_pixels.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 2001,
            width_px: 12_000,
            height_px: 12_000,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        render_with_bundled(&[over_pixels]),
        Err(IoError::PdfExport(_))
    ));

    let mut over_dim = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    over_dim.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 2002,
            width_px: MAX_IMAGE_DIMENSION_PX + 1,
            height_px: 1,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        render_with_bundled(&[over_dim]),
        Err(IoError::PdfExport(_))
    ));

    let mut zero_dim = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    zero_dim.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 2003,
            width_px: 0,
            height_px: 4,
            rgba8: Arc::from([]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        render_with_bundled(&[zero_dim]),
        Err(IoError::PdfExport(_))
    ));

    let mut bad_len = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    bad_len.push(DisplayCommand::DrawImage {
        rect,
        image: Arc::new(RasterImageData {
            id: 2004,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from([255_u8; 4]),
        }),
        opacity: 1.0,
    });
    assert!(matches!(
        render_with_bundled(&[bad_len]),
        Err(IoError::PdfExport(_))
    ));

    let mut many_page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    for idx in 1_u64..=600 {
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
    let pdf_bytes = render_with_bundled(&[many_page])
        .expect("many distinct images render cleanly under cache cap");
    assert!(pdf_bytes.starts_with(b"%PDF-1."));
    assert!(pdf_bytes.windows(5).any(|w| w == b"%%EOF"));
}

#[test]
fn variable_glyph_run_exports_to_pdf_deterministically() {
    use rocx_fonts::DiscoveryMode;
    use rocx_paint_ir::VariableGlyphRun;

    use super::super::validate_page_complexity;
    use crate::limits::MAX_PDF_GLYPHS_PER_PAGE;
    use crate::pdf_export::export_display_lists_to_pdf;

    let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = fonts
        .register_font_bytes(None, build_var_sfnt_for_pdf_test(), 0)
        .expect("register var font");
    let wght = u32::from_be_bytes(*b"wght");

    let make_page = |weight_val: f32, glyph_count: usize| {
        let mut page = PageDisplayList::new(0, 300.0, 300.0).expect("page");
        page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key: key.0,
                size_pt: 24.0,
                color: Rgba8::BLACK,
                synthesis_flags: 0,
                variations: vec![(wght, weight_val)],
                glyphs: vec![
                    PositionedGlyph {
                        glyph_id: 1,
                        x: 36.0,
                        y: 120.0,
                    };
                    glyph_count
                ],
            },
        )));
        page
    };

    let over_cap = make_page(400.0, MAX_PDF_GLYPHS_PER_PAGE + 1);
    assert!(matches!(
        validate_page_complexity(&over_cap),
        Err(IoError::LimitExceeded(_))
    ));

    let p400 = make_page(400.0, 1);
    let p700 = make_page(700.0, 1);
    validate_page_complexity(&p400).expect("within complexity cap");

    let pdf_400_a =
        export_display_lists_to_pdf(std::slice::from_ref(&p400), &fonts).expect("pdf 400 a");
    let pdf_400_b = export_display_lists_to_pdf(&[p400], &fonts).expect("pdf 400 b");
    let pdf_700 = export_display_lists_to_pdf(&[p700], &fonts).expect("pdf 700");

    assert!(pdf_400_a.starts_with(b"%PDF-1."));
    assert_eq!(pdf_400_a, pdf_400_b);
    assert_ne!(pdf_400_a, pdf_700);

    let mut edge_page = PageDisplayList::new(0, 300.0, 300.0).expect("page");
    edge_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 24.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0b11,
            variations: vec![(wght, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 36.0,
                y: 120.0,
            }],
        },
    )));
    edge_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 0.0,
            color: Rgba8::BLACK,
            synthesis_flags: 0,
            variations: vec![(wght, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 36.0,
                y: 120.0,
            }],
        },
    )));
    edge_page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: key.0,
            size_pt: 24.0,
            color: Rgba8::TRANSPARENT,
            synthesis_flags: 0,
            variations: vec![(wght, 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: 36.0,
                y: 120.0,
            }],
        },
    )));
    let pdf_edge = export_display_lists_to_pdf(&[edge_page], &fonts).expect("edge pdf");
    assert!(pdf_edge.starts_with(b"%PDF-1."));
    assert_ne!(pdf_edge, pdf_700);
}

#[test]
fn emits_clip_path_brush_layers_and_stroked_glyphs_into_pdf() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
        LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, StrokeCap, StrokeDash,
        StrokeJoin, StrokedGlyphRun,
    };

    let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = fonts
        .register_font_bytes(None, build_var_sfnt_for_pdf_test(), 0)
        .expect("register var font");
    let mut page = PageDisplayList::new(0, 400.0, 400.0).expect("page");

    let mut clip_path = kurbo::BezPath::new();
    clip_path.move_to((20.0, 20.0));
    clip_path.line_to((300.0, 20.0));
    clip_path.line_to((300.0, 300.0));
    clip_path.line_to((20.0, 300.0));
    clip_path.close_path();

    page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
        path: clip_path.clone(),
        fill_rule: PaintFillRule::EvenOdd,
    })));
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Multiply,
        opacity: 0.75,
        blur_radius_pt: 4.0,
    });
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: clip_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(20.0, 20.0),
            end: kurbo::Point::new(300.0, 20.0),
            spread: BrushSpread::Repeat,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(220, 38, 38),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(37, 99, 235),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: clip_path.clone(),
        fill_rule: PaintFillRule::EvenOdd,
        brush: PaintBrush::RadialGradient {
            center0: kurbo::Point::new(100.0, 100.0),
            radius0: 5.0,
            center1: kurbo::Point::new(100.0, 100.0),
            radius1: 80.0,
            spread: BrushSpread::Reflect,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgba(255, 255, 0, 200),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(0, 128, 0),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    let tile_img = Arc::new(RasterImageData {
        id: 77,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from(vec![
            255, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 255,
        ]),
    });
    page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: clip_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::Pattern {
                image: tile_img,
                tile_width_pt: 8.0,
                tile_height_pt: 8.0,
                opacity: 0.5,
                transform: kurbo::Affine::IDENTITY,
            },
            width_pt: 3.0,
            miter_limit: 4.0,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            dash: StrokeDash::Solid,
            custom_dash: Some((vec![4.0, 2.0], 1.0)),
        },
    })));
    page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: key.0,
        size_pt: 24.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![PositionedGlyph {
            glyph_id: 1,
            x: 40.0,
            y: 80.0,
        }],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::rgb(10, 20, 30)),
            width_pt: 1.5,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: None,
        },
    })));
    page.push(DisplayCommand::PopLayer);
    page.push(DisplayCommand::PopClip);

    let bytes = export_display_lists_to_pdf(&[page], &fonts).expect("export complex pdf");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(bytes.windows(5).any(|w| w == b"%%EOF"));
    assert!(bytes.windows(8).any(|w| w == b"/Shading"));
    assert!(bytes.windows(8).any(|w| w == b"/Pattern"));
}

#[test]
fn hostile_pdf_brush_and_nesting_inputs_stay_bounded_and_unbalanced_pops_clean_up() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
        LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, StrokeCap, StrokeDash,
        StrokeJoin,
    };

    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut page = PageDisplayList::new(0, 200.0, 200.0).expect("page");
    let mut rect_path = kurbo::BezPath::new();
    rect_path.move_to((10.0, 10.0));
    rect_path.line_to((80.0, 10.0));
    rect_path.line_to((80.0, 80.0));
    rect_path.line_to((10.0, 80.0));
    rect_path.close_path();

    // Deeply nested clips + layers + hostile singular gradient + extreme coords
    for _ in 0..35 {
        page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: rect_path.clone(),
            fill_rule: PaintFillRule::NonZero,
        })));
        page.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Overlay,
            opacity: f32::NAN,
            blur_radius_pt: 1e8,
        });
    }
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::EvenOdd,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(0.0, 0.0),
            end: kurbo::Point::new(100.0, 0.0),
            spread: BrushSpread::Repeat,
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
            transform: kurbo::Affine::scale_non_uniform(0.0, 1.0),
        },
    })));
    let tiny_img = Arc::new(RasterImageData {
        id: 91,
        width_px: 1,
        height_px: 1,
        rgba8: Arc::from(vec![0, 0, 0, 255]),
    });
    page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: rect_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::Pattern {
                image: tiny_img,
                tile_width_pt: 1e9,
                tile_height_pt: 1e9,
                opacity: 1.0,
                transform: kurbo::Affine::IDENTITY,
            },
            width_pt: 2.0,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: Some((vec![0.0; 128], f32::NAN)),
        },
    })));
    // Leave clips/layers unpopped to verify Drop/pop_all_state prevents krilla finish panics.
    let bytes = export_display_lists_to_pdf(&[page], &fonts).expect("bounded pdf export");
    assert!(bytes.starts_with(b"%PDF-1."));
}

#[test]
fn photographic_opaque_image_exports_as_compact_jpeg_in_pdf() {
    use crate::pdf_export::export_display_lists_to_pdf;

    let (w, h) = (300_u32, 300_u32);
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            rgba.push(((x * 3 + y) % 256) as u8);
            rgba.push(((y * 5 + x * 2) % 256) as u8);
            rgba.push((((x ^ y) * 7) % 256) as u8);
            rgba.push(255);
        }
    }
    let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut page = PageDisplayList::new(0, 400.0, 400.0).expect("page");
    page.push(DisplayCommand::DrawImage {
        rect: kurbo::Rect::new(20.0, 20.0, 320.0, 320.0),
        image: Arc::new(RasterImageData {
            id: 9001,
            width_px: w,
            height_px: h,
            rgba8: Arc::from(rgba),
        }),
        opacity: 1.0,
    });
    let pdf_bytes = export_display_lists_to_pdf(&[page], &fonts).expect("export jpeg pdf");
    assert!(
        pdf_bytes.windows(10).any(|win| win == b"/DCTDecode"),
        "expected /DCTDecode JPEG stream in exported PDF"
    );
    assert!(
        pdf_bytes.len() < 120_000,
        "expected compact JPEG PDF, got {} bytes",
        pdf_bytes.len()
    );
}
