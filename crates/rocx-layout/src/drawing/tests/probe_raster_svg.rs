use super::*;

#[test]
fn probe_raster_and_svg_handle_valid_malformed_oversize_and_external_refs() {
    assert_eq!(probe_raster_dimensions(b""), None);
    assert_eq!(probe_raster_dimensions(b"not an image"), None);
    let png = make_png_bytes(16, 10);
    assert_eq!(probe_raster_dimensions(&png), Some((16, 10)));

    assert_eq!(probe_svg_dimensions(b""), None);
    assert_eq!(probe_svg_dimensions(b"<not-svg"), None);
    let huge = vec![b' '; MAX_SVG_BYTES + 1];
    assert_eq!(probe_svg_dimensions(&huge), None);
    let zero_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="10"/>"#;
    assert_eq!(probe_svg_dimensions(zero_svg), None);

    let clean_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48" fill="red"/></svg>"#;
    let probed = probe_svg_dimensions(clean_svg).expect("clean svg");
    assert!((probed.width_pt - 72.0).abs() < 1e-3);
    assert!((probed.height_pt - 36.0).abs() < 1e-3);
    assert_eq!(probed.rejected_external_refs, 0);

    let hostile_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><style>@import url("https://evil.example/a.css"); .x { background: url(http://evil.example/b.png); }</style><image href="https://evil.example/c.png" width="10" height="10"/></svg>"#;
    let hostile_probed = probe_svg_dimensions(hostile_svg).expect("sanitized svg");
    assert!(hostile_probed.rejected_external_refs >= 2);
    assert_eq!(
        count_external_css_refs(r#"/* skip */ @import "https://a"; background: url(#local)"#),
        1
    );
}

#[test]
fn preset_and_custom_shape_geometry_build_expected_paths() {
    let r = Rect::new(10.0, 20.0, 110.0, 80.0);
    for preset in [
        "rect",
        "roundRect",
        "ellipse",
        "triangle",
        "rightArrow",
        "leftArrow",
        "upArrow",
        "downArrow",
        "line",
        "straightConnector1",
        "customFallback",
    ] {
        let path = build_preset_bez_path(preset, r, &[]).expect("shape path");
        assert!(!path.elements().is_empty(), "empty path for {preset}");
    }

    let cust = el(
        XmlNamespace::DrawingMl,
        PrefixTag::A,
        "custGeom",
        Vec::new(),
        vec![el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "pathLst",
            Vec::new(),
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "path",
                vec![
                    attr(XmlNamespace::None, "w", "100"),
                    attr(XmlNamespace::None, "h", "50"),
                ],
                vec![
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "moveTo",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "pt",
                            vec![
                                attr(XmlNamespace::None, "x", "0"),
                                attr(XmlNamespace::None, "y", "0"),
                            ],
                            Vec::new(),
                        )],
                    ),
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "lnTo",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "pt",
                            vec![
                                attr(XmlNamespace::None, "x", "100"),
                                attr(XmlNamespace::None, "y", "50"),
                            ],
                            Vec::new(),
                        )],
                    ),
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "close",
                        Vec::new(),
                        Vec::new(),
                    ),
                ],
            )],
        )],
    );
    let cust_path = build_custom_bez_path(&cust, r).expect("custom path");
    assert_eq!(cust_path.elements().len(), 3);
    let empty_cust = el(
        XmlNamespace::DrawingMl,
        PrefixTag::A,
        "custGeom",
        Vec::new(),
        Vec::new(),
    );
    assert!(build_custom_bez_path(&empty_cust, r).is_none());
}

#[test]
fn available_segments_and_clear_y_cover_all_wrap_modes() {
    let compat = CompatibilityProfile::default();
    let poly = Arc::from(vec![
        Point::new(150.0, 100.0),
        Point::new(250.0, 100.0),
        Point::new(250.0, 200.0),
        Point::new(150.0, 200.0),
    ]);
    let mk_obs = |wrap_kind, wrap_text| WrapObstacle {
        outer_rect: Rect::new(145.0, 95.0, 255.0, 205.0),
        wrap_kind,
        wrap_text,
        dist: DrawingWrapPaddingPt {
            top: 5.0,
            right: 5.0,
            bottom: 5.0,
            left: 5.0,
        },
        polygon_pt: Arc::clone(&poly),
    };

    let none = mk_obs(DrawingWrapKind::None, DrawingWrapText::BothSides);
    assert_eq!(
        available_segments_for_band(0.0, 500.0, 110.0, 120.0, &[none], &compat),
        vec![(0.0, 500.0)]
    );
    let sq = mk_obs(DrawingWrapKind::Square, DrawingWrapText::BothSides);
    assert_eq!(
        available_segments_for_band(0.0, 500.0, 110.0, 120.0, std::slice::from_ref(&sq), &compat),
        vec![(0.0, 145.0), (255.0, 500.0)]
    );
    assert_eq!(
        available_segments_for_band(0.0, 500.0, 10.0, 20.0, &[sq], &compat),
        vec![(0.0, 500.0)]
    );
    let tb = mk_obs(DrawingWrapKind::TopAndBottom, DrawingWrapText::BothSides);
    assert!(available_segments_for_band(0.0, 500.0, 110.0, 120.0, &[tb], &compat).is_empty());

    let tight = mk_obs(DrawingWrapKind::Tight, DrawingWrapText::Left);
    assert_eq!(
        available_segments_for_band(0.0, 500.0, 110.0, 120.0, &[tight], &compat),
        vec![(0.0, 145.0)]
    );
    let through_right = mk_obs(DrawingWrapKind::Through, DrawingWrapText::Right);
    assert_eq!(
        available_segments_for_band(0.0, 500.0, 110.0, 120.0, &[through_right], &compat),
        vec![(255.0, 500.0)]
    );
    let largest = mk_obs(DrawingWrapKind::Square, DrawingWrapText::Largest);
    assert_eq!(
        available_segments_for_band(0.0, 500.0, 110.0, 120.0, &[largest], &compat),
        vec![(255.0, 500.0)]
    );
    assert_eq!(
        next_obstacle_clear_y(
            110.0,
            120.0,
            &[mk_obs(DrawingWrapKind::Square, DrawingWrapText::BothSides)]
        ),
        Some(205.0)
    );
}

#[test]
fn inline_drawing_resolves_crop_rotation_colors_and_missing_relationship() {
    let (pkg, main_part, rel_id) = pkg_with_sample_png();
    let theme = sample_theme();

    let inline_rot = build_inline_drawing(Some(("914400", "457200")), &rel_id, false);
    assert!(!drawing_is_anchored(&inline_rot));
    let resolved = resolve_inline_drawing(
        &inline_rot,
        &main_part,
        Some(&pkg),
        &theme,
        super::super::DrawingResolveOptions::default(),
    )
    .expect("resolved rotated inline");
    assert!((resolved.occupied_w_pt - 36.0).abs() < 0.2);
    assert!((resolved.occupied_h_pt - 72.0).abs() < 0.2);
    assert!((resolved.drawing.rotation_deg - 90.0).abs() < 1e-4);

    let inline_natural = build_inline_drawing(None, &rel_id, true);
    let nat = resolve_inline_drawing(
        &inline_natural,
        &main_part,
        Some(&pkg),
        &theme,
        super::super::DrawingResolveOptions {
            measurer: None,
            textbox_depth: MAX_SHAPE_TEXTBOX_DEPTH,
            layout_tbx: None,
            ..Default::default()
        },
    )
    .expect("resolved natural cropped inline");
    assert!((nat.occupied_w_pt - 18.0).abs() < 0.2);
    assert!((nat.occupied_h_pt - 9.0).abs() < 0.2);
    assert!(nat.drawing.flip_h);
    assert!(nat.drawing.flip_v);
    assert_eq!(
        nat.drawing.fill_color,
        Some(RgbColor::new(0x11, 0x22, 0x33))
    );
    assert!(nat.drawing.stroke_color.is_some());
    assert!((nat.drawing.stroke_width_pt - 1.5).abs() < 1e-4);
    assert!(nat.drawing.vector_path.is_some());

    let missing_rel = build_inline_drawing(None, "rIdMissing", false);
    let resolved_missing = resolve_inline_drawing(
        &missing_rel,
        &main_part,
        Some(&pkg),
        &theme,
        super::super::DrawingResolveOptions::default(),
    )
    .expect("missing rel still yields box");
    assert_eq!(
        resolved_missing.drawing.embed_rel_id.as_deref(),
        Some("rIdMissing")
    );
    assert_eq!(resolved_missing.occupied_w_pt, 0.0);
}

#[test]
fn anchored_drawing_placement_handles_alignments_margins_and_wraps() {
    let (pkg, main_part, rel_id) = pkg_with_sample_png();
    let theme = ThemeCatalog::default();
    let wrap_sq = el_n(
        XmlNamespace::Wp,
        PrefixTag::Wp,
        "wrapSquare",
        vec![attr(XmlNamespace::None, "wrapText", "bothSides")],
        Vec::new(),
    );
    let anchor_drawing = build_anchor_drawing(wrap_sq, &rel_id);
    assert!(drawing_is_anchored(&anchor_drawing));
    let parsed = parse_anchored_drawing(
        &anchor_drawing,
        &main_part,
        Some(&pkg),
        &theme,
        super::super::DrawingResolveOptions::default(),
    )
    .expect("parsed anchor");
    assert_eq!(parsed.rel_h, DrawingAnchorRelH::Page);
    assert_eq!(parsed.rel_v, DrawingAnchorRelV::Margin);
    assert_eq!(parsed.coord_h, AnchorPosCoordH::Align(AnchorAlignH::Center));
    assert!(parsed.behind_doc);
    assert!(!parsed.allow_overlap);

    let ctx = AnchorResolveCtx {
        page_rect: Rect::new(0.0, 0.0, 612.0, 792.0),
        margin_rect: Rect::new(72.0, 72.0, 540.0, 720.0),
        col_rect: Rect::new(72.0, 72.0, 540.0, 720.0),
        anchor_para_y_pt: 100.0,
        anchor_line_y_pt: 112.0,
        anchor_char_x_pt: 80.0,
        page_index: 0,
        mirror_margins: true,
        in_header_footer: false,
    };
    let (placement, obstacle) =
        resolve_anchor_placement(&parsed, ctx, &CompatibilityProfile::default());
    assert!(placement.behind_doc);
    assert!(obstacle.is_some());
    assert!((placement.rect.x0 - 288.0).abs() < 0.2);

    let tight_poly = el_n(
        XmlNamespace::Wp,
        PrefixTag::Wp,
        "wrapTight",
        vec![attr(XmlNamespace::None, "wrapText", "largest")],
        vec![el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "wrapPolygon",
            Vec::new(),
            vec![
                el_n(
                    XmlNamespace::Wp,
                    PrefixTag::Wp,
                    "start",
                    vec![
                        attr(XmlNamespace::None, "x", "0"),
                        attr(XmlNamespace::None, "y", "0"),
                    ],
                    Vec::new(),
                ),
                el_n(
                    XmlNamespace::Wp,
                    PrefixTag::Wp,
                    "lineTo",
                    vec![
                        attr(XmlNamespace::None, "x", "21600"),
                        attr(XmlNamespace::None, "y", "21600"),
                    ],
                    Vec::new(),
                ),
            ],
        )],
    );
    let parsed_tight = parse_anchored_drawing(
        &build_anchor_drawing(tight_poly, &rel_id),
        &main_part,
        Some(&pkg),
        &theme,
        super::super::DrawingResolveOptions::default(),
    )
    .expect("parsed tight anchor");
    assert_eq!(parsed_tight.wrap_kind, DrawingWrapKind::Tight);
    assert_eq!(parsed_tight.wrap_text, DrawingWrapText::Largest);
    assert_eq!(parsed_tight.norm_polygon.len(), 2);

    let mut alt = ParsedAnchoredDrawing {
        node_id: NodeId(9),
        rel_h: DrawingAnchorRelH::InsideMargin,
        coord_h: AnchorPosCoordH::Align(AnchorAlignH::Inside),
        rel_v: DrawingAnchorRelV::Line,
        coord_v: AnchorPosCoordV::Align(AnchorAlignV::Bottom),
        behind_doc: false,
        allow_overlap: true,
        layout_in_cell: false,
        wrap_kind: DrawingWrapKind::None,
        wrap_text: DrawingWrapText::BothSides,
        wrap_dist: DrawingWrapPaddingPt::default(),
        norm_polygon: Vec::new(),
        unrotated_w_pt: 20.0,
        unrotated_h_pt: 20.0,
        rot_w_pt: 20.0,
        rot_h_pt: 20.0,
        size_rel_h: None,
        size_rel_v: None,
        effect_extent: DrawingWrapPaddingPt::default(),
        drawing: DrawingBox {
            node_id: NodeId(9),
            part_id: main_part,
            embed_rel_id: None,
            rect: Rect::new(0.0, 0.0, 20.0, 20.0),
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: None,
            fill_color: None,
            stroke_color: Some(RgbColor::new(0, 0, 0)),
            stroke_width_pt: 1.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        },
    };
    let (alt_even, alt_obs) = resolve_anchor_placement(
        &alt,
        AnchorResolveCtx {
            page_index: 1,
            ..ctx
        },
        &CompatibilityProfile::default(),
    );
    assert!(alt_obs.is_none());
    assert!((alt_even.rect.x0 - 592.0).abs() < 1e-6);
    assert!((alt_even.rect.y0 - 700.0).abs() < 1e-6);

    alt.rel_h = DrawingAnchorRelH::OutsideMargin;
    alt.coord_h = AnchorPosCoordH::Align(AnchorAlignH::Outside);
    let (alt_odd, _) = resolve_anchor_placement(&alt, ctx, &CompatibilityProfile::default());
    assert!((alt_odd.rect.x0 - 592.0).abs() < 1e-6);
}

#[test]
fn dpi_natural_size_and_fit_to_bounds_preserve_aspect_ratios() {
    // Default 96 DPI PNG without pHYs -> 32x24 px = 24x18 pt.
    let png_96 = make_png_bytes(32, 24);
    assert_eq!(probe_raster_dpi(&png_96), (96.0, 96.0));
    let (nw, nh) = probe_image_natural_size_pt(&png_96, Some("image/png")).unwrap();
    assert!((nw - 24.0).abs() < 1e-6);
    assert!((nh - 18.0).abs() < 1e-6);

    // 300 DPI PNG via pHYs (11811 px/m).
    let png_300 = make_png_with_phys(600, 300, 11_811, 11_811, 1);
    let (dx, dy) = probe_raster_dpi(&png_300);
    assert!((dx - 300.0).abs() < 0.1);
    assert!((dy - 300.0).abs() < 0.1);
    let (w300, h300) = probe_image_natural_size_pt(&png_300, Some("image/png")).unwrap();
    assert!((w300 - 144.0).abs() < 0.2);
    assert!((h300 - 72.0).abs() < 0.2);

    // JPEG JFIF DPI (150 dpi) and dpcm (118 px/cm ~ 300 dpi).
    let jfif_dpi = make_jfif_bytes(1, 150, 150);
    assert_eq!(probe_raster_dpi(&jfif_dpi), (150.0, 150.0));
    let jfif_dpcm = make_jfif_bytes(2, 100, 100);
    assert!((probe_raster_dpi(&jfif_dpcm).0 - 254.0).abs() < 1e-6);

    // BMP pels/meter.
    let bmp_192 = make_bmp_with_ppm(7_559, 7_559);
    assert!((probe_raster_dpi(&bmp_192).0 - 192.0).abs() < 0.1);

    // SVG natural dimensions (200x100 px -> 150x75 pt).
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100"/></svg>"#;
    let (sw, sh) = probe_image_natural_size_pt(svg, Some("image/svg+xml")).unwrap();
    assert!((sw - 150.0).abs() < 1e-6);
    assert!((sh - 75.0).abs() < 1e-6);

    // Fit without upscaling keeps small image at natural size.
    let (fw_small, fh_small) = fit_image_size_to_bounds_pt(100.0, 50.0, 468.0, 648.0, false);
    assert!((fw_small - 100.0).abs() < 1e-6);
    assert!((fh_small - 50.0).abs() < 1e-6);

    // Fit with upscale_to_width scales small image up to margin width preserving 2:1 ratio.
    let (fw_up, fh_up) = fit_image_size_to_bounds_pt(100.0, 50.0, 468.0, 648.0, true);
    assert!((fw_up - 468.0).abs() < 1e-6);
    assert!((fh_up - 234.0).abs() < 1e-6);

    // Oversized wide image clamps to max_w_pt preserving ratio.
    let (fw_wide, fh_wide) = fit_image_size_to_bounds_pt(1600.0, 800.0, 468.0, 648.0, false);
    assert!((fw_wide - 468.0).abs() < 1e-6);
    assert!((fh_wide - 234.0).abs() < 1e-6);

    // Oversized tall image clamps to max_h_pt preserving ratio.
    let (fw_tall, fh_tall) = fit_image_size_to_bounds_pt(400.0, 1200.0, 468.0, 648.0, false);
    assert!((fh_tall - 648.0).abs() < 1e-6);
    assert!((fw_tall - 216.0).abs() < 1e-6);
}

#[test]
fn drawing_box_carries_blip_opacity_and_src_rect_crop() {
    let (pkg, main_part, rel_id) = pkg_with_sample_png();
    let theme = ThemeCatalog::default();
    let blip = el_n(
        XmlNamespace::DrawingMl,
        PrefixTag::A,
        "blip",
        vec![attr(XmlNamespace::Rels, "embed", &rel_id)],
        vec![el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "alphaModFix",
            vec![attr(XmlNamespace::None, "amt", "60000")],
            Vec::new(),
        )],
    );
    let pic = el_n(
        XmlNamespace::Pic,
        PrefixTag::Pic,
        "pic",
        Vec::new(),
        vec![
            el_n(
                XmlNamespace::Pic,
                PrefixTag::Pic,
                "blipFill",
                Vec::new(),
                vec![
                    blip,
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "srcRect",
                        vec![
                            attr(XmlNamespace::None, "l", "10000"),
                            attr(XmlNamespace::None, "r", "20000"),
                        ],
                        Vec::new(),
                    ),
                ],
            ),
            el_n(
                XmlNamespace::Pic,
                PrefixTag::Pic,
                "spPr",
                Vec::new(),
                Vec::new(),
            ),
        ],
    );
    let drawing = el(
        XmlNamespace::Wml,
        PrefixTag::W,
        "drawing",
        Vec::new(),
        vec![el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "inline",
            Vec::new(),
            vec![
                el_n(
                    XmlNamespace::Wp,
                    PrefixTag::Wp,
                    "extent",
                    vec![
                        attr(XmlNamespace::None, "cx", "914400"),
                        attr(XmlNamespace::None, "cy", "457200"),
                    ],
                    Vec::new(),
                ),
                el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "graphic",
                    Vec::new(),
                    vec![el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "graphicData",
                        Vec::new(),
                        vec![pic],
                    )],
                ),
            ],
        )],
    );
    let resolved = resolve_inline_drawing(
        &drawing,
        &main_part,
        Some(&pkg),
        &theme,
        super::super::DrawingResolveOptions::default(),
    )
    .unwrap();
    assert!((resolved.drawing.opacity - 0.6).abs() < 1e-4);
    assert!((resolved.drawing.crop.left - 0.1).abs() < 1e-4);
    assert!((resolved.drawing.crop.right - 0.2).abs() < 1e-4);
    assert_eq!(resolved.drawing.crop.top, 0.0);
    assert_eq!(resolved.drawing.crop.bottom, 0.0);
}

#[test]
fn all_preset_shapes_and_compat_tokens_produce_distinct_paths() {
    use rocx_contracts::ShapePresetKind;
    use std::collections::BTreeSet;

    let rect = Rect::new(0.0, 0.0, 120.0, 80.0);
    let mut seen = BTreeSet::new();
    for kind in ShapePresetKind::ALL {
        let path =
            build_preset_bez_path(kind.as_prst_str(), rect, &[]).expect("preset path must exist");
        assert!(!path.elements().is_empty(), "empty path for {:?}", kind);
        if kind != ShapePresetKind::StraightConnector1 {
            assert!(
                seen.insert(path.to_svg()),
                "duplicate geometry for {:?}",
                kind
            );
        }
    }
    assert_eq!(seen.len(), ShapePresetKind::ALL.len() - 1);
    for compat in ["straightConnector1", "snip1Rect", "wedgeRoundRectCallout"] {
        let path = build_preset_bez_path(compat, rect, &[]).expect("compat preset path must exist");
        assert!(!path.elements().is_empty(), "empty path for {compat}");
    }
    let snip = build_preset_bez_path("snip1Rect", rect, &[])
        .unwrap()
        .to_svg();
    let wround = build_preset_bez_path("wedgeRoundRectCallout", rect, &[])
        .unwrap()
        .to_svg();
    let wrect = build_preset_bez_path("wedgeRectCallout", rect, &[])
        .unwrap()
        .to_svg();
    assert!(seen.contains(&snip));
    assert!(seen.contains(&wround));
    assert_ne!(
        wround, wrect,
        "wedgeRoundRectCallout must be distinct from wedgeRectCallout"
    );
}

#[test]
fn preprobed_media_and_strict_sandbox_mode_avoid_raw_decoding() {
    use super::super::{MediaProbeMap, ProbedMediaInfo};

    let media_part = PartId::new("word/media/image1.png").unwrap();
    let main_part = PartId::new("word/document.xml").unwrap();
    let mut pkg = OoxmlPackage::new_blank();
    rocx_store::ensure_raw_part(
        &mut pkg,
        media_part.clone(),
        "image/png",
        b"not-a-valid-png-must-not-be-probed".to_vec(),
    )
    .unwrap();
    let rid = rocx_store::add_relationship(
        &mut pkg,
        Some(&main_part),
        rocx_store::REL_TYPE_IMAGE,
        "media/image1.png",
        rocx_store::TargetMode::Internal,
    )
    .unwrap();

    let blip = el_n(
        XmlNamespace::DrawingMl,
        PrefixTag::A,
        "blip",
        vec![attr(XmlNamespace::Rels, "embed", &rid)],
        Vec::new(),
    );
    let mut probe_map = MediaProbeMap::new();
    probe_map.insert(
        media_part,
        ProbedMediaInfo::Raster {
            width_px: 120,
            height_px: 60,
            dpi: None,
        },
    );
    let blip_el = blip.as_element().expect("blip element").as_ref();
    let (resolved_rid, dims_pt) = super::super::resolve_blip_and_media(
        Some(blip_el),
        &main_part,
        Some(&pkg),
        Some(&probe_map),
        true,
    );
    assert_eq!(resolved_rid.as_deref(), Some(rid.as_str()));
    let (w_pt, h_pt) = dims_pt.expect("dimensions from preprobed map");
    assert!((w_pt - 90.0).abs() < 1e-6);
    assert!((h_pt - 45.0).abs() < 1e-6);

    let empty = MediaProbeMap::new();
    let (_, missing_dims) = super::super::resolve_blip_and_media(
        Some(blip_el),
        &main_part,
        Some(&pkg),
        Some(&empty),
        true,
    );
    assert_eq!(missing_dims, None);
}
