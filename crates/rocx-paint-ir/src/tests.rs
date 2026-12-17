use rocx_contracts::EngineError;

use super::{DisplayCommand, PageDisplayList, PositionedGlyph, Rgba8};

#[test]
fn display_list_hash_is_deterministic_and_sensitive_to_changes() {
    let mut a = PageDisplayList::new(0, 612.0, 792.0).expect("valid page");
    a.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(72.0, 72.0, 540.0, 120.0),
        color: Rgba8::rgb(240, 244, 255),
    });
    a.push(DisplayCommand::SpellSquiggle {
        start_x: 72.0,
        end_x: 140.0,
        baseline_y: 100.0,
        color: Rgba8::rgb(220, 38, 38),
    });
    let mut b = a.clone();
    assert_eq!(a.content_hash(), b.content_hash());
    b.push(DisplayCommand::PopClip);
    assert_ne!(a.content_hash(), b.content_hash());
    assert!(PageDisplayList::new(0, f64::NAN, 792.0).is_err());
    assert!(PageDisplayList::new(0, 0.0, 792.0).is_err());
    assert!(PageDisplayList::new(0, 612.0, -10.0).is_err());
}

#[test]
fn tile_content_hash_is_local_to_intersecting_tile_rect() {
    let top_tile = kurbo::Rect::new(0.0, 0.0, 512.0, 512.0);
    let bottom_tile = kurbo::Rect::new(0.0, 512.0, 512.0, 792.0);

    let mut before = PageDisplayList::new(0, 612.0, 792.0).expect("valid page");
    before.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs: vec![PositionedGlyph {
            glyph_id: 10,
            x: 72.0,
            y: 90.0,
        }],
    });
    before.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs: vec![PositionedGlyph {
            glyph_id: 20,
            x: 72.0,
            y: 650.0,
        }],
    });

    let mut after_top_edit = before.clone();
    after_top_edit.commands[0] = DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::BLACK,
        glyphs: vec![
            PositionedGlyph {
                glyph_id: 10,
                x: 72.0,
                y: 90.0,
            },
            PositionedGlyph {
                glyph_id: 11,
                x: 80.0,
                y: 90.0,
            },
        ],
    };

    assert_ne!(
        before.tile_content_hash(top_tile),
        after_top_edit.tile_content_hash(top_tile)
    );
    assert_eq!(
        before.tile_content_hash(bottom_tile),
        after_top_edit.tile_content_hash(bottom_tile)
    );
}

#[test]
#[cfg(target_pointer_width = "64")]
fn per_element_display_types_stay_within_size_budget() {
    assert!(std::mem::size_of::<PositionedGlyph>() <= 16);
    assert!(std::mem::size_of::<DisplayCommand>() <= 64);
}

#[test]
fn rejects_all_invalid_page_dimensions() {
    for (w, h) in [
        (f64::NAN, 792.0),
        (612.0, f64::NAN),
        (f64::INFINITY, 792.0),
        (612.0, f64::NEG_INFINITY),
        (0.0, 792.0),
        (-0.0, 792.0),
        (612.0, 0.0),
        (-612.0, 792.0),
        (612.0, -792.0),
    ] {
        assert!(
            matches!(
                PageDisplayList::new(0, w, h),
                Err(EngineError::InvalidDimension(_))
            ),
            "expected InvalidDimension for ({w}, {h})"
        );
    }
}

#[test]
fn content_hash_covers_all_variants_and_canonicalizes_signed_zero() {
    let mut path = kurbo::BezPath::new();
    path.move_to((10.0, 20.0));
    path.line_to((30.0, 20.0));
    path.quad_to((40.0, 30.0), (50.0, 20.0));
    path.curve_to((55.0, 10.0), (65.0, 10.0), (70.0, 20.0));
    path.close_path();

    let variants = [
        DisplayCommand::FillRect {
            rect: kurbo::Rect::new(0.0, 0.0, 100.0, 50.0),
            color: Rgba8::rgb(10, 20, 30),
        },
        DisplayCommand::StrokeRect {
            rect: kurbo::Rect::new(0.0, 0.0, 100.0, 50.0),
            color: Rgba8::rgba(10, 20, 30, 128),
            width_pt: 1.5,
        },
        DisplayCommand::FillPath {
            path: path.clone(),
            color: Rgba8::rgb(40, 50, 60),
        },
        DisplayCommand::StrokePath {
            path: path.clone(),
            color: Rgba8::rgb(40, 50, 60),
            width_pt: 2.0,
        },
        DisplayCommand::DrawGlyphRun {
            font_key: 0x1234_5678_9abc_def0,
            size_pt: 11.0,
            color: Rgba8::rgb(0, 0, 0),
            glyphs: vec![
                PositionedGlyph {
                    glyph_id: 42,
                    x: 72.0,
                    y: 100.0,
                },
                PositionedGlyph {
                    glyph_id: 43,
                    x: 78.5,
                    y: 100.0,
                },
            ],
        },
        DisplayCommand::PushClip(kurbo::Rect::new(0.0, 0.0, 100.0, 100.0)),
        DisplayCommand::PopClip,
        DisplayCommand::SpellSquiggle {
            start_x: 10.0,
            end_x: 50.0,
            baseline_y: 100.0,
            color: Rgba8::rgb(220, 38, 38),
        },
    ];

    let mut base = PageDisplayList::new(0, 612.0, 792.0).expect("valid page");
    for cmd in &variants {
        base.push(cmd.clone());
    }
    let base_hash = base.content_hash();

    // Changing page metadata alters the hash.
    let mut diff_page = base.clone();
    diff_page.page_index = 1;
    assert_ne!(base_hash, diff_page.content_hash());

    // Mutating each command individually alters the hash.
    let mut diff_stroke_rect = base.clone();
    if let DisplayCommand::StrokeRect { width_pt, .. } = &mut diff_stroke_rect.commands[1] {
        *width_pt = 2.5;
    }
    assert_ne!(base_hash, diff_stroke_rect.content_hash());

    let mut diff_fill_path = base.clone();
    if let DisplayCommand::FillPath { path, .. } = &mut diff_fill_path.commands[2] {
        path.line_to((80.0, 20.0));
    }
    assert_ne!(base_hash, diff_fill_path.content_hash());

    let mut diff_stroke_path = base.clone();
    if let DisplayCommand::StrokePath { width_pt, .. } = &mut diff_stroke_path.commands[3] {
        *width_pt = 3.0;
    }
    assert_ne!(base_hash, diff_stroke_path.content_hash());

    let mut diff_glyph_run = base.clone();
    if let DisplayCommand::DrawGlyphRun { glyphs, .. } = &mut diff_glyph_run.commands[4] {
        glyphs[1].glyph_id = 99;
    }
    assert_ne!(base_hash, diff_glyph_run.content_hash());

    let mut diff_clip = base.clone();
    if let DisplayCommand::PushClip(rect) = &mut diff_clip.commands[5] {
        rect.x1 = 101.0;
    }
    assert_ne!(base_hash, diff_clip.content_hash());

    // -0.0 canonicalizes to +0.0 across both f64 and f32 fields.
    let mut pos_zero = PageDisplayList::new(0, 612.0, 792.0).expect("valid page");
    pos_zero.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(0.0, 0.0, 10.0, 10.0),
        color: Rgba8::rgb(1, 2, 3),
    });
    pos_zero.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::rgb(1, 2, 3),
        glyphs: vec![PositionedGlyph {
            glyph_id: 1,
            x: 0.0,
            y: 0.0,
        }],
    });

    let mut neg_zero = PageDisplayList::new(0, 612.0, 792.0).expect("valid page");
    neg_zero.push(DisplayCommand::FillRect {
        rect: kurbo::Rect::new(-0.0, -0.0, 10.0, 10.0),
        color: Rgba8::rgb(1, 2, 3),
    });
    neg_zero.push(DisplayCommand::DrawGlyphRun {
        font_key: 1,
        size_pt: 12.0,
        color: Rgba8::rgb(1, 2, 3),
        glyphs: vec![PositionedGlyph {
            glyph_id: 1,
            x: -0.0,
            y: -0.0,
        }],
    });

    assert_eq!(pos_zero.content_hash(), neg_zero.content_hash());
}

#[test]
fn rgba8_converts_cleanly_to_and_from_peniko() {
    let color = Rgba8::rgb(12, 34, 56);
    assert_eq!(color.a, 255);
    let peniko_color: peniko::Color = color.into();
    assert_eq!(peniko_color, color.to_peniko());
    let back: Rgba8 = peniko_color.into();
    assert_eq!(back, color);

    let semi = Rgba8::rgba(12, 34, 56, 128);
    let raw_peniko: peniko::color::Rgba8 = semi.into();
    assert_eq!(Rgba8::from(raw_peniko), semi);
}

#[test]
fn serde_round_trip_preserves_display_list_and_hash() {
    let mut path = kurbo::BezPath::new();
    path.move_to((1.0, 2.0));
    path.line_to((3.0, 4.0));
    path.close_path();

    let mut list = PageDisplayList::new(2, 595.3, 841.9).expect("valid A4 page");
    list.push(DisplayCommand::PushClip(kurbo::Rect::new(
        0.0, 0.0, 595.3, 841.9,
    )));
    list.push(DisplayCommand::FillPath {
        path,
        color: Rgba8::rgba(10, 20, 30, 200),
    });
    list.push(DisplayCommand::DrawGlyphRun {
        font_key: 77,
        size_pt: 10.5,
        color: Rgba8::rgb(0, 0, 0),
        glyphs: vec![PositionedGlyph {
            glyph_id: 5,
            x: 72.0,
            y: 72.0,
        }],
    });
    list.push(DisplayCommand::PopClip);

    let json = serde_json::to_string(&list).expect("serialize");
    let decoded: PageDisplayList = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, list);
    assert_eq!(decoded.content_hash(), list.content_hash());
}

#[test]
fn synthesis_flags_stroke_dashes_double_borders_and_errors_cover_all_branches() {
    use kurbo::Shape as _;

    use crate::StrokeDash;

    let syn_both = rocx_fonts::GlyphSynthesis {
        faux_bold: true,
        faux_italic: true,
    };
    let packed = crate::pack_synthesis_flags(syn_both);
    assert_eq!(crate::unpack_synthesis_flags(packed), syn_both);

    assert!(crate::stroke_dash_intervals(StrokeDash::Solid, 2.0).is_none());
    assert!(crate::stroke_dash_intervals(StrokeDash::Double, 2.0).is_none());
    assert_eq!(
        crate::stroke_dash_intervals(StrokeDash::Dotted, 0.0)
            .expect("dot")
            .len(),
        2
    );
    assert_eq!(
        crate::stroke_dash_intervals(StrokeDash::Dashed, 2.0)
            .expect("dash")
            .len(),
        2
    );
    assert_eq!(
        crate::stroke_dash_intervals(StrokeDash::DashDot, 2.0)
            .expect("dd")
            .len(),
        4
    );

    let mut hline = kurbo::BezPath::new();
    hline.move_to((0.0, 10.0));
    hline.line_to((100.0, 10.0));
    assert_eq!(crate::double_border_subpaths(&hline, 3.0).1.len(), 2);

    let mut closed = kurbo::Rect::new(0.0, 0.0, 40.0, 40.0).to_path(0.1);
    closed.close_path();
    assert_eq!(crate::double_border_subpaths(&closed, 3.0).1.len(), 2);

    let empty = kurbo::BezPath::new();
    assert_eq!(crate::double_border_subpaths(&empty, 3.0).1.len(), 2);

    assert!(PageDisplayList::new(0, 0.0, 792.0).is_err());
    let err = crate::PaintError::ExternalRelationshipRejected {
        part: "word/document.xml".to_owned(),
        rel_id: "rId5".to_owned(),
        target: "https://evil.example/x.png".to_owned(),
    };
    assert!(err.to_string().contains("https://evil.example"));
}

#[test]
fn variable_glyph_run_hashes_and_serializes_deterministically() {
    use crate::VariableGlyphRun;

    assert!(std::mem::size_of::<DisplayCommand>() <= 64);
    let wght = u32::from_be_bytes(*b"wght");
    let make_page = |weight_val: f32| {
        let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
        page.push(DisplayCommand::DrawGlyphRunVariable(Box::new(
            VariableGlyphRun {
                font_key: 0xDEAD_BEEF,
                size_pt: 16.0,
                color: Rgba8::BLACK,
                synthesis_flags: 0,
                variations: vec![(wght, weight_val)],
                glyphs: vec![PositionedGlyph {
                    glyph_id: 1,
                    x: 72.0,
                    y: 100.0,
                }],
            },
        )));
        page
    };

    let p400 = make_page(400.0);
    let p700 = make_page(700.0);
    assert_ne!(p400.content_hash(), p700.content_hash());

    let pos_zero = make_page(0.0);
    let neg_zero = make_page(-0.0);
    assert_eq!(pos_zero.content_hash(), neg_zero.content_hash());

    let json = serde_json::to_string(&p700).expect("serialize");
    let decoded: PageDisplayList = serde_json::from_str(&json).expect("deserialize");
    assert_eq!(decoded, p700);
    assert_eq!(decoded.content_hash(), p700.content_hash());

    let reg = rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly);
    let caps = reg.inspect_font_capabilities("Carlito");
    let caps_json = serde_json::to_string(&caps).expect("serialize FontCapabilities");
    let caps_back: rocx_fonts::FontCapabilities =
        serde_json::from_str(&caps_json).expect("deserialize FontCapabilities");
    assert_eq!(caps_back, caps);

    let custom_feat: rocx_fonts::OpenTypeFeatureInfo =
        serde_json::from_str(r#"{"tag":[122,122,122,122],"name":"Custom"}"#)
            .expect("deserialize unknown OpenTypeFeatureInfo");
    assert_eq!(custom_feat.tag, *b"zzzz");
    assert_eq!(custom_feat.name, "OpenType Feature");
}

#[test]
fn double_border_subpaths_handles_rects_triangles_and_multi_contour_glyphs() {
    use kurbo::Shape as _;

    // 1. Axis-aligned rect preserves rect.inset(+/-offset)
    let rect_path = kurbo::Rect::new(20.0, 20.0, 80.0, 60.0).to_path(0.1);
    let (sub_w, [r_outer, r_inner]) = crate::double_border_subpaths(&rect_path, 6.0);
    assert!((sub_w - 2.0).abs() < 1e-6);
    assert!((r_outer.bounding_box().x0 - 18.0).abs() < 1e-5);
    assert!((r_inner.bounding_box().x0 - 22.0).abs() < 1e-5);

    // 2. Closed triangle must offset triangle geometry (3 segments), NOT collapse to 4-corner rect.
    let mut tri = kurbo::BezPath::new();
    tri.move_to((20.0, 80.0));
    tri.line_to((50.0, 20.0));
    tri.line_to((80.0, 80.0));
    tri.close_path();
    let (_, [t_a, t_b]) = crate::double_border_subpaths(&tri, 6.0);
    assert_eq!(t_a.elements().len(), 4); // MoveTo + 2 LineTo + ClosePath
    assert_eq!(t_b.elements().len(), 4);
    assert_ne!(t_a.bounding_box(), t_b.bounding_box());

    // 3. Multi-contour circular "O" keeps two closed contours on both subpaths.
    let mut ring = kurbo::Circle::new((50.0, 50.0), 30.0).to_path(0.1);
    for el in kurbo::Circle::new((50.0, 50.0), 15.0)
        .to_path(0.1)
        .elements()
    {
        ring.push(*el);
    }
    let (_, [o_a, o_b]) = crate::double_border_subpaths(&ring, 6.0);
    let close_count_a = o_a
        .elements()
        .iter()
        .filter(|e| matches!(e, kurbo::PathEl::ClosePath))
        .count();
    let close_count_b = o_b
        .elements()
        .iter()
        .filter(|e| matches!(e, kurbo::PathEl::ClosePath))
        .count();
    assert_eq!(close_count_a, 2);
    assert_eq!(close_count_b, 2);
    assert!(o_a.elements().len() <= 2_100);
}

#[test]
fn tile_content_hash_accounts_for_blur_bleed_inside_clips_and_clip_contours() {
    use crate::{ClipPathCommand, LayerBlendMode, PaintFillRule};

    // (a) Clip pushed INSIDE a blurred PushLayer: blur halo bleeds from x=40 into tile [55..100].
    let make_clipped_blur = |fill_color: Rgba8| {
        let mut page = PageDisplayList::new(0, 120.0, 120.0).expect("page");
        page.push(DisplayCommand::PushLayer {
            blend_mode: LayerBlendMode::Normal,
            opacity: 1.0,
            blur_radius_pt: 8.0, // pad = 24pt
        });
        page.push(DisplayCommand::PushClip(kurbo::Rect::new(
            10.0, 10.0, 40.0, 60.0,
        )));
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(15.0, 15.0, 38.0, 55.0),
            color: fill_color,
        });
        page.push(DisplayCommand::PopClip);
        page.push(DisplayCommand::PopLayer);
        page
    };
    let tile_right = kurbo::Rect::new(55.0, 0.0, 120.0, 120.0);
    let p_red = make_clipped_blur(Rgba8::rgb(255, 0, 0));
    let p_blue = make_clipped_blur(Rgba8::rgb(0, 0, 255));
    assert_ne!(
        p_red.tile_content_hash(tile_right),
        p_blue.tile_content_hash(tile_right),
        "blur halo from clip inside blurred layer must reach adjacent tile"
    );

    // (b) PushClipPath with identical bounding box [10,10..90,90] but distinct contour / fill rule.
    let mut diamond = kurbo::BezPath::new();
    diamond.move_to((50.0, 10.0));
    diamond.line_to((90.0, 50.0));
    diamond.line_to((50.0, 90.0));
    diamond.line_to((10.0, 50.0));
    diamond.close_path();

    let rect_clip = kurbo::Rect::new(10.0, 10.0, 90.0, 90.0);
    let mut rect_path = kurbo::BezPath::new();
    rect_path.move_to((10.0, 10.0));
    rect_path.line_to((90.0, 10.0));
    rect_path.line_to((90.0, 90.0));
    rect_path.line_to((10.0, 90.0));
    rect_path.close_path();

    let build_page = |clip_path: kurbo::BezPath, fill_rule: PaintFillRule| {
        let mut page = PageDisplayList::new(0, 100.0, 100.0).expect("page");
        page.push(DisplayCommand::PushClipPath(Box::new(ClipPathCommand {
            path: clip_path,
            fill_rule,
        })));
        page.push(DisplayCommand::FillRect {
            rect: rect_clip,
            color: Rgba8::BLACK,
        });
        page.push(DisplayCommand::PopClip);
        page
    };
    let tile = kurbo::Rect::new(0.0, 0.0, 100.0, 100.0);
    let h_rect = build_page(rect_path.clone(), PaintFillRule::NonZero).tile_content_hash(tile);
    let h_diamond = build_page(diamond, PaintFillRule::NonZero).tile_content_hash(tile);
    let h_evenodd = build_page(rect_path, PaintFillRule::EvenOdd).tile_content_hash(tile);
    assert_ne!(h_rect, h_diamond);
    assert_ne!(h_rect, h_evenodd);
}
