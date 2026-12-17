use std::sync::Arc;

use rocx_contracts::PrintColorMode;
use rocx_paint_ir::kurbo::Shape as _;
use rocx_paint_ir::{
    DisplayCommand, PageDisplayList, PositionedGlyph, RasterImageData, Rgba8, StrokeDash,
    VariableGlyphRun, kurbo,
};

use super::apply_print_color_mode;

#[test]
fn print_color_mode_converts_vectors_and_raster_images_via_bt709() {
    let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    // 0: White paper backdrop
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
        color: Rgba8::WHITE,
    });
    // 1: Decorative colored fill (200, 100, 50, 200) -> luma (2126*200 + 7152*100 + 722*50)/10000 = 117
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(72.0, 72.0, 240.0, 144.0),
        color: Rgba8::rgba(200, 100, 50, 200),
    });
    // 2: Thin border rect
    page.push(DisplayCommand::StrokeRect {
        rect: kurbo::Rect::new(72.0, 72.0, 240.0, 144.0),
        color: Rgba8::rgb(40, 120, 220),
        width_pt: 1.0,
    });
    // 3: Colored FillPath
    let mut path = kurbo::BezPath::new();
    path.move_to((100.0, 200.0));
    path.line_to((200.0, 200.0));
    path.line_to((150.0, 260.0));
    path.close_path();
    page.push(DisplayCommand::FillPath {
        path: path.clone(),
        color: Rgba8::rgb(10, 180, 90),
    });
    // 4: Styled path stroke
    page.push(DisplayCommand::StrokePathStyled {
        path,
        color: Rgba8::rgb(0, 128, 255),
        width_pt: 1.0,
        dash: StrokeDash::Dashed,
    });
    // 5: Colored glyph run
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::rgb(180, 40, 20),
        glyphs: vec![PositionedGlyph {
            glyph_id: 42,
            x: 80.0,
            y: 110.0,
        }],
    });
    // 6: Styled semi-transparent glyph run
    page.push(DisplayCommand::DrawGlyphRunStyled {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::rgba(20, 80, 200, 150),
        synthesis_flags: 1,
        glyphs: vec![PositionedGlyph {
            glyph_id: 43,
            x: 90.0,
            y: 110.0,
        }],
    });
    // 7: Transparent glyph run (a == 0 preserved in BlackTextOnly)
    page.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::rgba(200, 50, 50, 0),
        glyphs: vec![PositionedGlyph {
            glyph_id: 44,
            x: 100.0,
            y: 110.0,
        }],
    });
    // 8: Variable glyph run
    page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
        VariableGlyphRun {
            font_key: 1,
            size_pt: 12.0,
            color: Rgba8::rgb(100, 150, 200),
            synthesis_flags: 0,
            variations: vec![],
            glyphs: vec![PositionedGlyph {
                glyph_id: 45,
                x: 110.0,
                y: 110.0,
            }],
        },
    )));
    // 9: Raster image (red opaque + green half-alpha)
    let orig_img = Arc::new(RasterImageData {
        id: 77,
        width_px: 2,
        height_px: 1,
        rgba8: Arc::from(vec![255, 0, 0, 255, 0, 255, 0, 128]),
    });
    page.push(DisplayCommand::DrawImage {
        rect: kurbo::Rect::new(72.0, 300.0, 172.0, 350.0),
        image: Arc::clone(&orig_img),
        opacity: 1.0,
    });

    let pages = [page];

    // 1. Color mode is exact bit-identity.
    let color_out = apply_print_color_mode(&pages, PrintColorMode::Color);
    assert_eq!(color_out, pages);
    assert_eq!(color_out[0].content_hash(), pages[0].content_hash());

    // 2. Grayscale converts vectors & images via BT.709 integer luminance, preserving alpha.
    let gray_out = apply_print_color_mode(&pages, PrintColorMode::Grayscale);
    assert_eq!(gray_out.len(), 1);
    match &gray_out[0].commands[1] {
        DisplayCommand::FillRect { color, .. } => {
            assert_eq!(*color, Rgba8::rgba(117, 117, 117, 200));
        }
        other => panic!("expected FillRect, got {other:?}"),
    }
    match &gray_out[0].commands[5] {
        DisplayCommand::DrawGlyphRun { color, .. } => {
            // (2126*180 + 7152*40 + 722*20) / 10000 = 683200 / 10000 = 68
            assert_eq!(*color, Rgba8::rgb(68, 68, 68));
        }
        other => panic!("expected DrawGlyphRun, got {other:?}"),
    }
    match &gray_out[0].commands[9] {
        DisplayCommand::DrawImage { image, .. } => {
            assert_ne!(image.id, orig_img.id);
            assert_eq!(image.rgba8.as_ref(), &[54, 54, 54, 255, 182, 182, 182, 128]);
        }
        other => panic!("expected DrawImage, got {other:?}"),
    }

    // 3. BlackTextOnly forces glyphs to #000000 (preserving a==0), drops colored fills,
    //    retains white paper and grayscale borders/images.
    let black_out = apply_print_color_mode(&pages, PrintColorMode::BlackTextOnly);
    assert_eq!(black_out.len(), 1);
    assert!(matches!(
        black_out[0].commands.first(),
        Some(DisplayCommand::FillRect { color, .. }) if *color == Rgba8::WHITE
    ));
    assert!(
        !black_out[0].commands.iter().any(|cmd| matches!(
            cmd,
            DisplayCommand::FillRect { color, .. } | DisplayCommand::FillPath { color, .. }
            if *color != Rgba8::WHITE
        )),
        "BlackTextOnly must suppress decorative colored fills/shading"
    );
    assert!(
        black_out[0].commands.iter().any(|cmd| matches!(
            cmd,
            DisplayCommand::StrokeRect { color, .. }
                if color.r == color.g && color.g == color.b
        )),
        "BlackTextOnly must retain borders in grayscale"
    );
    let glyph_colors: Vec<Rgba8> = black_out[0]
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::DrawGlyphRun { color, .. }
            | DisplayCommand::DrawGlyphRunStyled { color, .. } => Some(*color),
            DisplayCommand::DrawGlyphRunVariable(run) => Some(run.color),
            _ => None,
        })
        .collect();
    assert_eq!(glyph_colors.len(), 4);
    assert_eq!(glyph_colors[0], Rgba8::rgb(0, 0, 0));
    assert_eq!(glyph_colors[1], Rgba8::rgb(0, 0, 0));
    assert_eq!(glyph_colors[2].a, 0);
    assert_eq!(glyph_colors[3], Rgba8::rgb(0, 0, 0));
    let img_cmd = black_out[0]
        .commands
        .iter()
        .find_map(|cmd| match cmd {
            DisplayCommand::DrawImage { image, .. } => Some(image),
            _ => None,
        })
        .expect("image retained");
    assert_eq!(
        img_cmd.rgba8.as_ref(),
        &[54, 54, 54, 255, 182, 182, 182, 128]
    );
}

#[test]
fn grayscale_caches_shared_images_preserves_state_and_handles_empty_input() {
    assert!(apply_print_color_mode(&[], PrintColorMode::Grayscale).is_empty());

    let shared = Arc::new(RasterImageData {
        id: 42,
        width_px: 1,
        height_px: 1,
        rgba8: Arc::from(vec![0, 0, 255, 200]),
    });
    let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    page.push(DisplayCommand::PushClip(kurbo::Rect::new(
        0.0, 0.0, 300.0, 300.0,
    )));
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(10.0, 50.0, 200.0, 51.0),
        color: Rgba8::rgb(0, 0, 255),
    });
    page.push(DisplayCommand::StrokePath {
        path: kurbo::Rect::new(10.0, 10.0, 50.0, 50.0).to_path(0.1),
        color: Rgba8::rgb(10, 20, 30),
        width_pt: 1.0,
    });
    page.push(DisplayCommand::SpellSquiggle {
        start_x: 10.0,
        end_x: 40.0,
        baseline_y: 20.0,
        color: Rgba8::rgb(255, 0, 0),
    });
    page.push(DisplayCommand::DrawImage {
        rect: kurbo::Rect::new(10.0, 60.0, 20.0, 70.0),
        image: Arc::clone(&shared),
        opacity: 1.0,
    });
    page.push(DisplayCommand::DrawImage {
        rect: kurbo::Rect::new(30.0, 60.0, 40.0, 70.0),
        image: shared,
        opacity: 0.8,
    });
    page.push(DisplayCommand::PopClip);

    let gray = apply_print_color_mode(std::slice::from_ref(&page), PrintColorMode::Grayscale);
    let imgs: Vec<&Arc<RasterImageData>> = gray[0]
        .commands
        .iter()
        .filter_map(|cmd| match cmd {
            DisplayCommand::DrawImage { image, .. } => Some(image),
            _ => None,
        })
        .collect();
    assert_eq!(imgs.len(), 2);
    assert!(Arc::ptr_eq(imgs[0], imgs[1]));
    // (722 * 255) / 10000 = 184110 / 10000 = 18
    assert_eq!(imgs[0].rgba8.as_ref(), &[18, 18, 18, 200]);

    let black = apply_print_color_mode(&[page], PrintColorMode::BlackTextOnly);
    // Thin 1pt horizontal rule retained in grayscale.
    assert!(black[0].commands.iter().any(|cmd| matches!(
        cmd,
        DisplayCommand::FillRect { color, .. } if *color == Rgba8::rgb(18, 18, 18)
    )));
}

#[test]
fn black_text_only_preserves_bullets_small_marks_and_dark_squares_while_dropping_shading() {
    let mut page = PageDisplayList::new(0, 612.0, 792.0).unwrap();
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
        color: Rgba8::WHITE,
    });
    // Large decorative yellow shading rect -> suppressed.
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(72.0, 72.0, 300.0, 180.0),
        color: Rgba8::rgb(255, 240, 150),
    });
    // Large colored FillPath -> suppressed.
    let mut big_path = kurbo::BezPath::new();
    big_path.move_to((100.0, 200.0));
    big_path.line_to((220.0, 200.0));
    big_path.line_to((160.0, 280.0));
    big_path.close_path();
    page.push(DisplayCommand::FillPath {
        path: big_path,
        color: Rgba8::rgb(20, 160, 220),
    });
    // Black bullet FillPath (6x6 pt) -> retained as black.
    page.push(DisplayCommand::FillPath {
        path: kurbo::Circle::new((80.0, 100.0), 3.0).to_path(0.1),
        color: Rgba8::rgb(20, 20, 20),
    });
    // Small colored bullet FillPath (8x8 pt) -> retained as black.
    page.push(DisplayCommand::FillPath {
        path: kurbo::Circle::new((80.0, 120.0), 4.0).to_path(0.1),
        color: Rgba8::rgb(0, 112, 192),
    });
    // Dark QR/checkbox square FillRect (10x10 pt) -> retained as black.
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(90.0, 140.0, 100.0, 150.0),
        color: Rgba8::rgb(15, 15, 15),
    });
    // Thin 1pt rule -> retained in grayscale.
    page.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(72.0, 160.0, 200.0, 161.0),
        color: Rgba8::rgb(0, 0, 255),
    });

    let black = apply_print_color_mode(&[page], PrintColorMode::BlackTextOnly);
    let cmds = &black[0].commands;
    assert_eq!(
            cmds.iter()
                .filter(|c| matches!(c, DisplayCommand::FillPath { color, .. } if *color == Rgba8::rgb(0, 0, 0)))
                .count(),
            2,
            "both small bullet FillPaths must be preserved in black while large colored FillPath is dropped"
        );
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::FillRect { rect, color }
            if rect.width() == 10.0 && *color == Rgba8::rgb(0, 0, 0)
    )));
    assert!(!cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::FillRect { rect, .. } if rect.width() == 228.0
    )));
    assert!(cmds.iter().any(|c| matches!(
        c,
        DisplayCommand::FillRect { rect, color }
            if (rect.height() - 1.0).abs() < 0.01 && *color == Rgba8::rgb(18, 18, 18)
    )));
}

#[test]
fn color_modes_handle_brush_fills_strokes_layers_clips_and_stroked_glyphs() {
    use rocx_paint_ir::{
        BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand,
        LayerBlendMode, PaintBrush, PaintFillRule, PaintGradientStop, StrokeCap, StrokeJoin,
        StrokedGlyphRun,
    };

    let mut big_path = kurbo::BezPath::new();
    big_path.move_to((20.0, 20.0));
    big_path.line_to((220.0, 20.0));
    big_path.line_to((220.0, 140.0));
    big_path.line_to((20.0, 140.0));
    big_path.close_path();

    let pat_img = Arc::new(RasterImageData {
        id: 71,
        width_px: 1,
        height_px: 1,
        rgba8: Arc::from(vec![255_u8, 0, 0, 255]),
    });

    let mut page = PageDisplayList::new(0, 300.0, 300.0).expect("page");
    page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
        path: big_path.clone(),
        fill_rule: PaintFillRule::EvenOdd,
    })));
    page.push(DisplayCommand::PushLayer {
        blend_mode: LayerBlendMode::Multiply,
        opacity: 0.9,
        blur_radius_pt: 2.0,
    });
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: big_path.clone(),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::LinearGradient {
            start: kurbo::Point::new(20.0, 0.0),
            end: kurbo::Point::new(220.0, 0.0),
            spread: BrushSpread::Pad,
            stops: vec![PaintGradientStop {
                offset: 0.0,
                color: Rgba8::rgb(255, 0, 0),
            }],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    page.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
        path: kurbo::Circle::new((50.0, 50.0), 4.0).to_path(0.1),
        fill_rule: PaintFillRule::NonZero,
        brush: PaintBrush::RadialGradient {
            center0: kurbo::Point::new(50.0, 50.0),
            radius0: 0.0,
            center1: kurbo::Point::new(50.0, 50.0),
            radius1: 4.0,
            spread: BrushSpread::Pad,
            stops: vec![PaintGradientStop {
                offset: 0.0,
                color: Rgba8::rgb(0, 128, 255),
            }],
            transform: kurbo::Affine::IDENTITY,
        },
    })));
    page.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
        path: big_path,
        style: BrushStrokeStyle {
            brush: PaintBrush::Pattern {
                image: pat_img,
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
            custom_dash: None,
        },
    })));
    page.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
        font_key: 1,
        size_pt: 18.0,
        synthesis_flags: 0,
        variations: Vec::new(),
        glyphs: vec![PositionedGlyph {
            glyph_id: 65,
            x: 40.0,
            y: 80.0,
        }],
        stroke: BrushStrokeStyle {
            brush: PaintBrush::Solid(Rgba8::rgb(10, 120, 220)),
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

    let gray = apply_print_color_mode(std::slice::from_ref(&page), PrintColorMode::Grayscale);
    assert!(matches!(
        &gray[0].commands[2],
        DisplayCommand::FillPathBrush(f)
            if matches!(&f.brush, PaintBrush::LinearGradient { stops, .. } if stops[0].color == Rgba8::rgb(54, 54, 54))
    ));
    assert!(matches!(
        &gray[0].commands[4],
        DisplayCommand::StrokePathBrush(s)
            if matches!(&s.style.brush, PaintBrush::Pattern { image, .. } if image.rgba8.as_ref() == [54, 54, 54, 255])
    ));
    assert!(matches!(
        &gray[0].commands[5],
        DisplayCommand::StrokeGlyphRun(r)
            if matches!(r.stroke.brush, PaintBrush::Solid(c) if c.r == c.g && c.g == c.b)
    ));

    let black = apply_print_color_mode(&[page], PrintColorMode::BlackTextOnly);
    // Large gradient FillPathBrush was suppressed; small mark & StrokeGlyphRun kept as solid black.
    assert_eq!(black[0].commands.len(), 7);
    assert!(matches!(
        &black[0].commands[2],
        DisplayCommand::FillPathBrush(f)
            if matches!(f.brush, PaintBrush::Solid(Rgba8::BLACK))
    ));
    assert!(matches!(
        &black[0].commands[4],
        DisplayCommand::StrokeGlyphRun(r)
            if matches!(r.stroke.brush, PaintBrush::Solid(Rgba8::BLACK))
    ));
}
