use super::*;

#[test]
fn pdfa2b_clamps_repeat_spread_bounds_q_nesting_and_cleans_up_tags_on_error() {
    use std::collections::BTreeSet;

    use krilla::Document;
    use krilla::SerializeSettings;
    use krilla::configure::{Archival, ConfigurationBuilder};
    use krilla::tagging::TagTree;
    use rocx_contracts::FidelityDiagnosticKind;
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokeStyle, ClipPathCommand, GlyphRunSemantics,
        LayerBlendMode, PagePdfSemantics, PaintBrush, PaintFillRule, PaintGradientStop,
        PdfBlockRole, PdfSemanticNode, StrokeCap, StrokeDash, StrokeJoin, StrokedGlyphRun,
    };

    use crate::pdf_export::PdfComplianceProfile;
    use crate::pdf_export::fonts::{CidEmbedContext, PdfFontCache};
    use crate::pdf_export::semantic::PageTagSession;

    let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    let key = fonts
        .register_font_bytes(None, build_var_sfnt_for_pdf_test(), 0)
        .expect("register test font");

    let config = ConfigurationBuilder::new()
        .with_archival_validator(Archival::A2_B)
        .finish()
        .expect("pdfa2b config");
    let settings = SerializeSettings {
        compress_content_streams: false,
        no_device_cs: true,
        xmp_metadata: true,
        enable_tagging: true,
        configuration: config,
        ..SerializeSettings::default()
    };

    let mut page = PageDisplayList::new(0, 400.0, 400.0).expect("page");
    let mut rect_path = kurbo::BezPath::new();
    rect_path.move_to((10.0, 10.0));
    rect_path.line_to((200.0, 10.0));
    rect_path.line_to((200.0, 200.0));
    rect_path.line_to((10.0, 200.0));
    rect_path.close_path();

    // Push 30 nested clips (> 28 PDF/A-2b q/Q limit) to verify MAX_PDFA2B_STATE_DEPTH clamping.
    for _ in 0..30 {
        page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: rect_path.clone(),
            fill_rule: PaintFillRule::EvenOdd,
        })));
    }
    // Repeat spread gradient must clamp to Pad so PDF/A-2b rejects zero PostScript code.
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(10.0, 10.0),
            end: kurbo::Point::new(200.0, 10.0),
            spread: BrushSpread::Repeat,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(200, 0, 0),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(0, 0, 200),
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
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::RadialGradient {
            center0: kurbo::Point::new(100.0, 100.0),
            radius0: 5.0,
            center1: kurbo::Point::new(100.0, 100.0),
            radius1: 75.0,
            spread: BrushSpread::Reflect,
            stops: vec![
                PaintGradientStop {
                    offset: 0.0,
                    color: Rgba8::rgb(255, 200, 0),
                },
                PaintGradientStop {
                    offset: 1.0,
                    color: Rgba8::rgb(0, 128, 64),
                },
            ],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: rect_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::Pattern {
            image: tile_img,
            tile_width_pt: 8.0,
            tile_height_pt: 8.0,
            opacity: 0.5,
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    // Closed triangle double border must preserve triangular geometry.
    let mut tri = kurbo::BezPath::new();
    tri.move_to((20.0, 180.0));
    tri.line_to((80.0, 120.0));
    tri.line_to((140.0, 180.0));
    tri.close_path();
    page.push(DisplayCommand::StrokePathBrush(Box::new(
        rocx_paint_ir::BrushStrokePath {
            path: tri,
            style: BrushStrokeStyle {
                brush: PaintBrush::Solid(Rgba8::rgb(40, 40, 40)),
                width_pt: 3.0,
                miter_limit: 4.0,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
                dash: StrokeDash::Double,
                custom_dash: None,
            },
        },
    )));
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Multiply,
        opacity: 0.8,
        blur_radius_pt: 2.0,
    });
    let stroke_cmd_idx = page.commands.len();
    page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: key.0,
        size_pt: 20.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![PositionedGlyph {
            glyph_id: 1,
            x: 40.0,
            y: 80.0,
        }],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(40.0, 80.0),
                end: kurbo::Point::new(80.0, 80.0),
                spread: BrushSpread::Repeat,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::BLACK,
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::rgb(20, 40, 180),
                    },
                ],
                transform: kurbo::Affine::IDENTITY,
            },
            width_pt: 1.2,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: None,
        },
    })));
    let double_glyph_idx = page.commands.len();
    page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: key.0,
        size_pt: 20.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![PositionedGlyph {
            glyph_id: 1,
            x: 120.0,
            y: 80.0,
        }],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::BLACK),
            width_pt: 3.0,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Double,
            custom_dash: None,
        },
    })));
    page.push(DisplayCommand::PopLayer);
    for _ in 0..30 {
        page.push(DisplayCommand::PopClip);
    }

    let mut run_texts = BTreeMap::new();
    run_texts.insert(
        stroke_cmd_idx,
        GlyphRunSemantics {
            command_index: stroke_cmd_idx,
            text: Arc::from("A"),
            glyph_byte_ranges: std::iter::once(0..1).collect(),
            paragraph_id: None,
        },
    );
    run_texts.insert(
        double_glyph_idx,
        GlyphRunSemantics {
            command_index: double_glyph_idx,
            text: Arc::from("B"),
            glyph_byte_ranges: std::iter::once(0..1).collect(),
            paragraph_id: None,
        },
    );
    let page_sem = PagePdfSemantics {
        blocks: vec![PdfSemanticNode {
            source: None,
            role: PdfBlockRole::Paragraph,
            start_cmd: stroke_cmd_idx,
            end_cmd: double_glyph_idx + 1,
            alt_text: None,
            children: Vec::new(),
        }],
        run_texts,
        ..PagePdfSemantics::default()
    };

    let mut doc = Document::new_with(settings);
    let mut pdf_page =
        doc.start_page_with(super::super::validate_page_settings(&page).expect("dims").2);
    let mut image_cache = BTreeMap::new();
    let mut font_cache = PdfFontCache::default();
    let outlined = BTreeSet::new();
    let mut tag_session = PageTagSession::new_with_outlined_fonts(&page_sem, Vec::new(), &outlined);
    let diagnostics = {
        let mut surface = pdf_page.surface();
        let mut writer = PdfPageWriter::new(
            &mut surface,
            &fonts,
            &page,
            (400.0, 400.0),
            &mut image_cache,
            Some(CidEmbedContext {
                font_cache: &mut font_cache,
                outlined_fonts: &outlined,
                embed_subset_fonts: true,
            }),
            Some(&page_sem),
        )
        .with_compliance_profile(PdfComplianceProfile::PdfA2b);
        writer
            .replay_page(&page.commands, Some(&mut tag_session))
            .expect("replay pdfa2b");
        let diags = writer.take_diagnostics();
        drop(writer);
        surface.finish();
        diags
    };
    pdf_page.finish();
    let mut tag_tree = TagTree::new();
    tag_session.finish_into(&mut tag_tree);
    doc.set_tag_tree(tag_tree);
    let bytes = doc
        .finish()
        .expect("krilla PDF/A-2b validation must succeed");
    assert!(bytes.starts_with(b"%PDF-1."));
    assert!(diagnostics.entries().iter().any(|entry| entry.kind
        == FidelityDiagnosticKind::UnsupportedFillPattern
        && entry.code == "layer_blur_fallback"));
    assert!(diagnostics.entries().iter().any(|entry| {
        entry.kind == FidelityDiagnosticKind::FontOutlineFallbackUnsubsettable
            && entry.code == "double_stroke_outline"
    }));

    // Verify unwind / early Err cleanup with active open tag + clip state does not panic.
    let mut err_page = PageDisplayList::new(0, 200.0, 200.0).expect("page");
    err_page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        0.0, 0.0, 50.0, 50.0,
    )));
    err_page.push(DisplayCommand::DrawImage {
        rect: kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        image: Arc::new(RasterImageData {
            id: 505,
            width_px: 2,
            height_px: 2,
            rgba8: Arc::from(vec![0; 4]), // malformed length triggers Err
        }),
        opacity: 1.0,
    });
    let mut doc_err = Document::new();
    let mut page_err = doc_err.start_page_with(
        super::super::validate_page_settings(&err_page)
            .expect("dims")
            .2,
    );
    let err_sem = PagePdfSemantics {
        blocks: vec![PdfSemanticNode {
            source: None,
            role: PdfBlockRole::Figure,
            start_cmd: 1,
            end_cmd: 2,
            alt_text: Some(Arc::from("bad")),
            children: Vec::new(),
        }],
        ..PagePdfSemantics::default()
    };
    let mut tag_err = PageTagSession::new(&err_sem, Vec::new());
    {
        let mut surface = page_err.surface();
        let mut writer = PdfPageWriter::new(
            &mut surface,
            &fonts,
            &err_page,
            (200.0, 200.0),
            &mut image_cache,
            None,
            Some(&err_sem),
        );
        let res = writer.replay_page(&err_page.commands, Some(&mut tag_err));
        assert!(res.is_err());
        drop(writer);
        // Surface drops without finish panic because PdfPageWriter::drop balanced push/tag state.
    }
    drop(tag_err);
    drop(page_err);
}
