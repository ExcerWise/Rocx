#![forbid(unsafe_code)]

use std::mem::size_of;
use std::sync::Arc;

use rocx_paint_ir::{
    BrushFillPath, BrushSpread, BrushStrokePath, BrushStrokeStyle, ClipPathCommand, DisplayCommand,
    LayerBlendMode, PageDisplayList, PaintBrush, PaintFillRule, PaintGradientStop, PositionedGlyph,
    RasterImageData, Rgba8, StrokeCap, StrokeDash, StrokeJoin, StrokedGlyphRun, VariableGlyphRun,
};

#[test]
#[cfg(target_pointer_width = "64")]
fn display_command_stays_within_64_bytes() {
    assert!(
        size_of::<DisplayCommand>() <= 64,
        "DisplayCommand exceeded 64 bytes: {}",
        size_of::<DisplayCommand>()
    );
    assert!(
        size_of::<PositionedGlyph>() <= 16,
        "PositionedGlyph exceeded 16 bytes: {}",
        size_of::<PositionedGlyph>()
    );
    assert!(
        size_of::<StrokeDash>() <= 1,
        "StrokeDash exceeded 1 byte: {}",
        size_of::<StrokeDash>()
    );
    assert!(
        size_of::<RasterImageData>() <= 32,
        "RasterImageData exceeded 32 bytes: {}",
        size_of::<RasterImageData>()
    );
}

#[test]
fn serde_round_trip_covers_all_display_commands() {
    let mut path = kurbo::BezPath::new();
    path.move_to((10.0, 20.0));
    path.line_to((110.0, 20.0));
    path.close_path();

    let img = Arc::new(RasterImageData {
        id: 0x1234_5678_9abc_def0,
        width_px: 2,
        height_px: 2,
        rgba8: Arc::from([
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 128,
        ]),
    });

    let commands = vec![
        DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 612.0, 792.0),
            color: Rgba8::WHITE,
        },
        DisplayCommand::StrokePathStyled {
            path: path.clone(),
            color: Rgba8::rgb(0x11, 0x22, 0x33),
            width_pt: 1.5,
            dash: StrokeDash::Dashed,
        },
        DisplayCommand::StrokePathStyled {
            path: path.clone(),
            color: Rgba8::rgb(0x44, 0x55, 0x66),
            width_pt: 3.0,
            dash: StrokeDash::Double,
        },
        DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: path.clone(),
            fill_rule: PaintFillRule::EvenOdd,
        })),
        DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Multiply,
            opacity: 0.85,
            blur_radius_pt: 4.5,
        },
        DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: path.clone(),
            fill_rule: PaintFillRule::NonZero,
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(0.0, 0.0),
                end: kurbo::Point::new(100.0, 50.0),
                spread: BrushSpread::Reflect,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::rgb(255, 0, 0),
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::rgba(0, 0, 255, 180),
                    },
                ],
                transform: kurbo::Affine::translate((5.0, 10.0)),
            },
        })),
        DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: path.clone(),
            fill_rule: PaintFillRule::EvenOdd,
            brush: PaintBrush::RadialGradient {
                center0: kurbo::Point::new(50.0, 50.0),
                radius0: 0.0,
                center1: kurbo::Point::new(50.0, 50.0),
                radius1: 45.0,
                spread: BrushSpread::Pad,
                stops: vec![
                    PaintGradientStop {
                        offset: 0.0,
                        color: Rgba8::WHITE,
                    },
                    PaintGradientStop {
                        offset: 1.0,
                        color: Rgba8::BLACK,
                    },
                ],
                transform: kurbo::Affine::IDENTITY,
            },
        })),
        DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path,
            style: BrushStrokeStyle {
                brush: PaintBrush::Pattern {
                    image: Arc::clone(&img),
                    tile_width_pt: 8.0,
                    tile_height_pt: 8.0,
                    opacity: 0.9,
                    transform: kurbo::Affine::IDENTITY,
                },
                width_pt: 2.5,
                miter_limit: 4.0,
                cap: StrokeCap::Round,
                join: StrokeJoin::Bevel,
                dash: StrokeDash::Solid,
                custom_dash: Some((vec![6.0, 2.0, 1.0, 2.0], 0.5)),
            },
        })),
        DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
            font_key: 42,
            size_pt: 24.0,
            synthesis_flags: 0b10,
            variations: vec![(u32::from_be_bytes(*b"wght"), 600.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 9,
                x: 72.0,
                y: 120.0,
            }],
            stroke: BrushStrokeStyle {
                brush: PaintBrush::Solid(Rgba8::rgb(20, 40, 80)),
                width_pt: 1.25,
                miter_limit: 6.0,
                cap: StrokeCap::Square,
                join: StrokeJoin::Round,
                dash: StrokeDash::Dashed,
                custom_dash: None,
            },
        })),
        DisplayCommand::PopLayer,
        DisplayCommand::PopClip,
        DisplayCommand::PushTransform(kurbo::Affine::rotate(std::f64::consts::FRAC_PI_4)),
        DisplayCommand::PushOpacity(0.5),
        DisplayCommand::DrawGlyphRunStyled {
            font_key: 42,
            size_pt: 12.0,
            color: Rgba8::rgb(0, 0, 0),
            synthesis_flags: 0b11,
            glyphs: vec![PositionedGlyph {
                glyph_id: 7,
                x: 72.0,
                y: 100.0,
            }],
        },
        DisplayCommand::DrawGlyphRunVariable(Box::new(VariableGlyphRun {
            font_key: 42,
            size_pt: 12.0,
            color: Rgba8::rgb(0, 0, 0),
            synthesis_flags: 0b01,
            variations: vec![(u32::from_be_bytes(*b"wght"), 700.0)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 7,
                x: 72.0,
                y: 100.0,
            }],
        })),
        DisplayCommand::DrawImage {
            rect: kurbo::Rect::new(72.0, 120.0, 144.0, 192.0),
            image: img,
            opacity: 0.75,
        },
        DisplayCommand::PopOpacity,
        DisplayCommand::PopTransform,
        DisplayCommand::SpellSquiggle {
            start_x: 72.0,
            end_x: 120.0,
            baseline_y: 100.0,
            color: Rgba8::rgb(209, 52, 56),
        },
    ];

    let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page display list");
    for cmd in commands {
        page.push(cmd);
    }
    let json = serde_json::to_string(&page).expect("serialize PageDisplayList");
    let decoded: PageDisplayList =
        serde_json::from_str(&json).expect("deserialize PageDisplayList");

    assert_eq!(decoded, page);
    assert_eq!(decoded.content_hash(), page.content_hash());

    // Verify signed-zero (-0.0 vs +0.0) canonicalization across all new float-bearing variants.
    let make_neg_zero_page = |sign: f64, sign32: f32| {
        let mut p = kurbo::BezPath::new();
        p.move_to((sign, sign));
        p.line_to((10.0, sign));
        let img2 = Arc::new(RasterImageData {
            id: 99,
            width_px: 1,
            height_px: 1,
            rgba8: Arc::from([1, 2, 3, 255]),
        });
        let mut out = PageDisplayList::new(0, 612.0, 792.0).expect("page");
        out.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: p.clone(),
            fill_rule: PaintFillRule::NonZero,
        })));
        out.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Screen,
            opacity: 0.5 + sign32,
            blur_radius_pt: sign32,
        });
        out.push(DisplayCommand::FillPathBrush(Box::new(BrushFillPath {
            path: p.clone(),
            fill_rule: PaintFillRule::NonZero,
            brush: PaintBrush::LinearGradient {
                start: kurbo::Point::new(sign, sign),
                end: kurbo::Point::new(10.0, sign),
                spread: BrushSpread::Pad,
                stops: vec![PaintGradientStop {
                    offset: sign32,
                    color: Rgba8::BLACK,
                }],
                transform: kurbo::Affine::new([1.0, sign, sign, 1.0, sign, sign]),
            },
        })));
        out.push(DisplayCommand::StrokePathBrush(Box::new(BrushStrokePath {
            path: p.clone(),
            style: BrushStrokeStyle {
                brush: PaintBrush::RadialGradient {
                    center0: kurbo::Point::new(sign, sign),
                    radius0: sign32,
                    center1: kurbo::Point::new(5.0, sign),
                    radius1: 5.0 + sign32,
                    spread: BrushSpread::Pad,
                    stops: vec![PaintGradientStop {
                        offset: sign32,
                        color: Rgba8::WHITE,
                    }],
                    transform: kurbo::Affine::IDENTITY,
                },
                width_pt: 1.0 + sign32,
                miter_limit: 4.0 + sign32,
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
                dash: StrokeDash::Solid,
                custom_dash: Some((vec![2.0 + sign32], sign32)),
            },
        })));
        out.push(DisplayCommand::StrokeGlyphRun(Box::new(StrokedGlyphRun {
            font_key: 1,
            size_pt: 12.0 + sign32,
            synthesis_flags: 0,
            variations: vec![(u32::from_be_bytes(*b"wght"), 400.0 + sign32)],
            glyphs: vec![PositionedGlyph {
                glyph_id: 1,
                x: sign32,
                y: sign32,
            }],
            stroke: BrushStrokeStyle {
                brush: PaintBrush::Pattern {
                    image: Arc::clone(&img2),
                    tile_width_pt: 4.0 + sign,
                    tile_height_pt: 4.0 + sign,
                    opacity: 1.0 + sign32,
                    transform: kurbo::Affine::new([1.0, sign, sign, 1.0, sign, sign]),
                },
                ..BrushStrokeStyle::default()
            },
        })));
        out.push(DisplayCommand::PopLayer);
        out.push(DisplayCommand::PopClip);
        out.push(DisplayCommand::StrokePathStyled {
            path: p,
            color: Rgba8::BLACK,
            width_pt: 1.0 + sign32,
            dash: StrokeDash::Dotted,
        });
        out.push(DisplayCommand::PushTransform(kurbo::Affine::new([
            1.0, sign, sign, 1.0, sign, sign,
        ])));
        out.push(DisplayCommand::PushOpacity(sign32));
        out.push(DisplayCommand::DrawImage {
            rect: kurbo::Rect::new(sign, sign, 10.0, 10.0),
            image: img2,
            opacity: 1.0 + sign32,
        });
        out.push(DisplayCommand::PopOpacity);
        out.push(DisplayCommand::PopTransform);
        out
    };
    let pos_zero = make_neg_zero_page(0.0, 0.0);
    let neg_zero = make_neg_zero_page(-0.0, -0.0);
    assert_eq!(pos_zero.content_hash(), neg_zero.content_hash());
}
