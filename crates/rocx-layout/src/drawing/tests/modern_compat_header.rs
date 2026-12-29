use super::*;

#[test]
fn modern_compat_header_footer_and_explicit_margin_anchors_are_not_clamped_into_body() {
    let settings_pkg = crate::tests::build_test_pkg(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p/></w:body></w:document>"#,
        r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#,
        r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
                <w:compat>
                    <w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>
                </w:compat>
            </w:settings>"#,
        None,
        None,
    );
    let compat = CompatibilityProfile::from_package(&settings_pkg);

    let make_parsed =
        |rel_v: DrawingAnchorRelV, coord_v: AnchorPosCoordV, wrap_kind: DrawingWrapKind| {
            ParsedAnchoredDrawing {
                node_id: NodeId(42),
                rel_h: DrawingAnchorRelH::Margin,
                coord_h: AnchorPosCoordH::OffsetPt(10.0),
                rel_v,
                coord_v,
                behind_doc: false,
                allow_overlap: true,
                layout_in_cell: true,
                wrap_kind,
                wrap_text: DrawingWrapText::BothSides,
                wrap_dist: DrawingWrapPaddingPt::default(),
                norm_polygon: Vec::new(),
                unrotated_w_pt: 80.0,
                unrotated_h_pt: 60.0,
                rot_w_pt: 80.0,
                rot_h_pt: 60.0,
                size_rel_h: None,
                size_rel_v: None,
                effect_extent: DrawingWrapPaddingPt::default(),
                drawing: DrawingBox {
                    node_id: NodeId(42),
                    part_id: PartId::new("word/header1.xml").unwrap(),
                    embed_rel_id: None,
                    rect: Rect::new(0.0, 0.0, 80.0, 60.0),
                    rotation_deg: 0.0,
                    flip_h: false,
                    flip_v: false,
                    opacity: 1.0,
                    crop: CropRectFraction::default(),
                    vector_path: None,
                    fill_color: None,
                    stroke_color: None,
                    stroke_width_pt: 0.0,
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
            }
        };

    let base_ctx = AnchorResolveCtx {
        page_rect: Rect::new(0.0, 0.0, 595.3, 841.9),
        margin_rect: Rect::new(56.7, 85.05, 538.6, 778.1),
        col_rect: Rect::new(56.7, 85.05, 538.6, 778.1),
        anchor_para_y_pt: 100.0,
        anchor_line_y_pt: 100.0,
        anchor_char_x_pt: 56.7,
        page_index: 0,
        mirror_margins: false,
        in_header_footer: true,
    };

    // Header anchor aligned to bottom of topMargin stays inside top margin (y = 25.05..85.05).
    let hdr_anchor = make_parsed(
        DrawingAnchorRelV::TopMargin,
        AnchorPosCoordV::Align(AnchorAlignV::Bottom),
        DrawingWrapKind::Through,
    );
    let (hdr_place, _) = resolve_anchor_placement(&hdr_anchor, base_ctx, &compat);
    assert!(
        (hdr_place.rect.y0 - 25.05).abs() < 1e-4,
        "expected header anchor y0=25.05, got {}",
        hdr_place.rect.y0
    );
    assert!((hdr_place.rect.y1 - 85.05).abs() < 1e-4);

    // Footer anchor aligned to bottom of bottomMargin stays inside bottom margin.
    let ftr_anchor = make_parsed(
        DrawingAnchorRelV::BottomMargin,
        AnchorPosCoordV::Align(AnchorAlignV::Bottom),
        DrawingWrapKind::Square,
    );
    let (ftr_place, _) = resolve_anchor_placement(&ftr_anchor, base_ctx, &compat);
    assert!(
        (ftr_place.rect.y1 - 841.9).abs() < 1e-4,
        "expected footer anchor y1=841.9, got {}",
        ftr_place.rect.y1
    );

    // Body anchor with explicit TopMargin / BottomMargin / Page is not clamped into body margins.
    let body_top_ctx = AnchorResolveCtx {
        in_header_footer: false,
        ..base_ctx
    };
    let (body_top_place, _) = resolve_anchor_placement(&hdr_anchor, body_top_ctx, &compat);
    assert!((body_top_place.rect.y0 - 25.05).abs() < 1e-4);

    let body_page_anchor = make_parsed(
        DrawingAnchorRelV::Page,
        AnchorPosCoordV::OffsetPt(10.0),
        DrawingWrapKind::Square,
    );
    let (body_page_place, _) = resolve_anchor_placement(&body_page_anchor, body_top_ctx, &compat);
    assert!((body_page_place.rect.y0 - 10.0).abs() < 1e-4);

    // Margin-relative anchor with negative offset sits above margin_rect.y0 without clamping.
    let body_margin_anchor = make_parsed(
        DrawingAnchorRelV::Margin,
        AnchorPosCoordV::OffsetPt(-38.0),
        DrawingWrapKind::Square,
    );
    let (body_margin_place, _) =
        resolve_anchor_placement(&body_margin_anchor, body_top_ctx, &compat);
    assert!(
        (body_margin_place.rect.y0 - 47.05).abs() < 1e-4,
        "margin-relative anchor y0 should be margin(85.05) - 38.0 = 47.05, got {}",
        body_margin_place.rect.y0
    );

    // Body paragraph-relative wrapped anchor with negative offset STILL clamps to top margin.
    let body_para_anchor = make_parsed(
        DrawingAnchorRelV::Paragraph,
        AnchorPosCoordV::OffsetPt(-40.0),
        DrawingWrapKind::Square,
    );
    let (body_para_place, _) = resolve_anchor_placement(&body_para_anchor, body_top_ctx, &compat);
    assert!(
        (body_para_place.rect.y0 - 85.05).abs() < 1e-4,
        "paragraph-relative wrapped anchor must still clamp to margin_rect.y0"
    );
}

#[test]
fn vml_pict_textbox_resolves_anchor_and_skips_watermarks() {
    let pict_textbox = el(
        XmlNamespace::Wml,
        PrefixTag::W,
        "pict",
        Vec::new(),
        vec![el_n(
            XmlNamespace::Vml,
            PrefixTag::V,
            "shape",
            vec![
                attr(XmlNamespace::None, "id", "ShapeBox1"),
                attr(
                    XmlNamespace::None,
                    "style",
                    "position:absolute;margin-left:12pt;margin-top:-10pt;width:180pt;height:90pt;v-text-anchor:middle",
                ),
                attr(XmlNamespace::None, "fillcolor", "white [3201]"),
                attr(XmlNamespace::None, "strokecolor", "#8eaadb [1944]"),
                attr(XmlNamespace::None, "strokeweight", "1pt"),
            ],
            vec![el_n(
                XmlNamespace::Vml,
                PrefixTag::V,
                "textbox",
                vec![attr(XmlNamespace::None, "inset", "6pt,4pt,6pt,4pt")],
                vec![el_n(
                    XmlNamespace::Wml,
                    PrefixTag::W,
                    "txbxContent",
                    Vec::new(),
                    vec![el_n(
                        XmlNamespace::Wml,
                        PrefixTag::W,
                        "p",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::Wml,
                            PrefixTag::W,
                            "r",
                            Vec::new(),
                            vec![el_n(
                                XmlNamespace::Wml,
                                PrefixTag::W,
                                "t",
                                Vec::new(),
                                vec![txt_n(2, "VML Hello")],
                            )],
                        )],
                    )],
                )],
            )],
        )],
    );

    let part_id = PartId::new("word/document.xml").expect("part");
    let theme = ThemeCatalog::default();
    let mut called_tbx = false;
    let mut layout_cb = |_el: &OoxmlElement, params: super::super::TextboxLayoutParams| {
        let inner_w = params.inner_w;
        let depth = params.next_depth;
        called_tbx = true;
        assert!((inner_w - 168.0).abs() < 1e-4);
        assert_eq!(depth, 1);
        vec![crate::BlockBox::Paragraph(Arc::new(crate::ParagraphBox {
            part_id: part_id.clone(),
            paragraph_id: NodeId(10),
            style_id: None,
            rect: Rect::new(0.0, 0.0, inner_w, 20.0),
            content_rect: Rect::new(0.0, 0.0, inner_w, 20.0),
            utf16_len: 9,
            is_rtl: false,
            empty_line_height_pt: 12.0,
            empty_baseline_y_pt: 9.0,
            empty_caret_x_pt: 0.0,
            lines: Arc::from([]),
            borders: Arc::from([]),
            shadings: Arc::from([]),
            proof_spans: Arc::from([]),
            proof_squiggles: Arc::from([]),
            space_before_collapsed_pt: 0.0,
            space_after_collapsed_pt: 0.0,
            contextual_spacing_applied: false,
            keep_next: false,
            keep_lines: false,
            page_break_before: false,
            redacted: false,
            vertical_mode: rocx_fonts::VerticalLayoutMode::Horizontal,
            sdt_controls: Arc::from([]),
        }))]
    };
    let parsed = parse_anchored_drawing(
        &pict_textbox,
        &part_id,
        None,
        &theme,
        super::super::DrawingResolveOptions {
            measurer: None,
            textbox_depth: 0,
            layout_tbx: Some(&mut layout_cb),
            preprobed_media: None,
            strict_sandbox_media: false,
            ..Default::default()
        },
    )
    .expect("anchored VML pict parses");
    assert!(called_tbx);
    assert_eq!(parsed.drawing.textbox_blocks.len(), 1);
    assert_eq!(
        parsed.drawing.fill_color,
        Some(RgbColor::new(255, 255, 255))
    );
    assert_eq!(
        parsed.drawing.stroke_color,
        Some(RgbColor::new(0x8E, 0xAA, 0xDB))
    );
    assert!((parsed.drawing.stroke_width_pt - 1.0).abs() < 1e-4);
    assert_eq!(parsed.wrap_kind, DrawingWrapKind::None);
    // Middle vertical align on 90 - 4 - 4 = 82pt box with 20pt block => v_shift = 31, total y0 = 35.
    assert!((parsed.drawing.textbox_blocks[0].rect().y0 - 35.0).abs() < 1e-4);

    let watermark = el(
        XmlNamespace::Wml,
        PrefixTag::W,
        "pict",
        Vec::new(),
        vec![el_n(
            XmlNamespace::Vml,
            PrefixTag::V,
            "shape",
            vec![
                attr(XmlNamespace::None, "id", "PowerPlusWaterMarkObject1"),
                attr(
                    XmlNamespace::None,
                    "style",
                    "position:absolute;width:200pt;height:80pt",
                ),
            ],
            vec![el_n(
                XmlNamespace::Vml,
                PrefixTag::V,
                "textpath",
                vec![attr(XmlNamespace::None, "string", "CONFIDENTIAL")],
                Vec::new(),
            )],
        )],
    );
    assert!(
        parse_anchored_drawing(
            &watermark,
            &part_id,
            None,
            &theme,
            super::super::DrawingResolveOptions::default(),
        )
        .is_none()
    );
}

#[test]
fn group_shape_textbox_applies_para_left_indent_and_preserves_bold() {
    let ind = el_n(
        XmlNamespace::Wml,
        PrefixTag::W,
        "ind",
        vec![attr(XmlNamespace::Wml, "left", "1656")],
        Vec::new(),
    );
    let p_pr = el_n(
        XmlNamespace::Wml,
        PrefixTag::W,
        "pPr",
        Vec::new(),
        vec![ind],
    );
    let bold_el = el_n(XmlNamespace::Wml, PrefixTag::W, "b", Vec::new(), Vec::new());
    let r_pr = el_n(
        XmlNamespace::Wml,
        PrefixTag::W,
        "rPr",
        Vec::new(),
        vec![bold_el],
    );
    let t_el = el_n(
        XmlNamespace::Wml,
        PrefixTag::W,
        "t",
        Vec::new(),
        vec![txt_n(100, "Indented")],
    );
    let r_el = el_n(
        XmlNamespace::Wml,
        PrefixTag::W,
        "r",
        Vec::new(),
        vec![r_pr, t_el],
    );
    let p_el = el_n(
        XmlNamespace::Wml,
        PrefixTag::W,
        "p",
        Vec::new(),
        vec![p_pr, r_el],
    );
    let txbx_content = el(
        XmlNamespace::Wml,
        PrefixTag::W,
        "txbxContent",
        Vec::new(),
        vec![p_el],
    );
    let wsp = el(
        XmlNamespace::None,
        PrefixTag::Wps,
        "wsp",
        Vec::new(),
        Vec::new(),
    );
    let measurer = crate::tests::bundled_measurer();
    let part_id = PartId::new("word/document.xml").expect("part");
    let runs = super::super::extract_wsp_txbx_runs(
        &wsp,
        &txbx_content,
        Rect::new(0.0, 0.0, 480.0, 200.0),
        &part_id,
        &measurer,
    );
    assert_eq!(runs.len(), 1);
    // Default lIns=7.2pt + indentLeft=(1656/20=82.8pt) => 90.0pt.
    assert!(
        (runs[0].x_pt - 90.0).abs() < 0.5,
        "expected indented run x_pt=90.0pt, got {}",
        runs[0].x_pt
    );
    let plain_r = el_n(
        XmlNamespace::Wml,
        PrefixTag::W,
        "r",
        Vec::new(),
        vec![el_n(
            XmlNamespace::Wml,
            PrefixTag::W,
            "t",
            Vec::new(),
            vec![txt_n(101, "Plain")],
        )],
    );
    let plain_content = el(
        XmlNamespace::Wml,
        PrefixTag::W,
        "txbxContent",
        Vec::new(),
        vec![el_n(
            XmlNamespace::Wml,
            PrefixTag::W,
            "p",
            Vec::new(),
            vec![plain_r],
        )],
    );
    let plain_runs = super::super::extract_wsp_txbx_runs(
        &wsp,
        &plain_content,
        Rect::new(0.0, 0.0, 480.0, 200.0),
        &part_id,
        &measurer,
    );
    assert!(
        runs[0].font_key != plain_runs[0].font_key || runs[0].synthesis.faux_bold,
        "expected bold textbox run to differ from regular font_key or set faux_bold"
    );
}

#[test]
fn anchored_effect_extent_expands_outward_from_pos_offset() {
    let (pkg, main_part, rel_id) = pkg_with_sample_png();
    let theme = ThemeCatalog::default();
    let wrap_sq = el_n(
        XmlNamespace::Wp,
        PrefixTag::Wp,
        "wrapSquare",
        vec![attr(XmlNamespace::None, "wrapText", "bothSides")],
        Vec::new(),
    );
    let drawing = build_effect_extent_anchor(
        ("page", "posOffset"),
        ("-13970", "0"),
        ("1595755", "914400"),
        ("38100", "38100", "118745", "113030"),
        Some("114300"),
        wrap_sq,
        &rel_id,
    );
    let parsed = parse_anchored_drawing(
        &drawing,
        &main_part,
        Some(&pkg),
        &theme,
        super::super::DrawingResolveOptions::default(),
    )
    .expect("parsed anchor");

    let ctx = AnchorResolveCtx {
        page_rect: Rect::new(0.0, 0.0, 612.0, 792.0),
        margin_rect: Rect::new(36.0, 36.0, 576.0, 756.0),
        col_rect: Rect::new(36.0, 36.0, 576.0, 756.0),
        anchor_para_y_pt: 36.0,
        anchor_line_y_pt: 36.0,
        anchor_char_x_pt: 36.0,
        page_index: 0,
        mirror_margins: false,
        in_header_footer: false,
    };
    let (placement, obstacle) =
        resolve_anchor_placement(&parsed, ctx, &CompatibilityProfile::default());
    let dbox = placement.drawing.expect("drawing box");
    let obs = obstacle.expect("wrap obstacle");

    assert!(
        (dbox.rect.x0 - (-1.10)).abs() < 0.02,
        "shape box x0 should be -1.10pt, got {}",
        dbox.rect.x0
    );
    assert!(
        (dbox.rect.x1 - 124.55).abs() < 0.02,
        "shape box x1 should be 124.55pt, got {}",
        dbox.rect.x1
    );
    assert!(
        (placement.rect.x0 - (-4.10)).abs() < 0.02,
        "aabb x0 should expand outward to -4.10pt, got {}",
        placement.rect.x0
    );
    assert!(
        (placement.rect.y0 - (-3.00)).abs() < 0.02,
        "aabb y0 should expand outward to -3.00pt, got {}",
        placement.rect.y0
    );
    assert!(
        (placement.rect.x1 - 133.90).abs() < 0.02,
        "aabb x1 should be 133.90pt, got {}",
        placement.rect.x1
    );
    assert!(
        (obs.outer_rect.x1 - 142.90).abs() < 0.02,
        "wrap outer x1 should be 142.90pt (< 144pt = 36+108pt), got {}",
        obs.outer_rect.x1
    );
}

#[test]
fn anchored_effect_extent_aligned_right_bottom_aligns_shape_box_to_margin() {
    let (pkg, main_part, rel_id) = pkg_with_sample_png();
    let theme = ThemeCatalog::default();
    let wrap_none = el_n(
        XmlNamespace::Wp,
        PrefixTag::Wp,
        "wrapNone",
        Vec::new(),
        Vec::new(),
    );
    let drawing = build_effect_extent_anchor(
        ("margin", "align"),
        ("right", "bottom"),
        ("1270000", "914400"),
        ("38100", "25400", "76200", "50800"),
        None,
        wrap_none,
        &rel_id,
    );
    let parsed = parse_anchored_drawing(
        &drawing,
        &main_part,
        Some(&pkg),
        &theme,
        super::super::DrawingResolveOptions::default(),
    )
    .expect("parsed aligned anchor");

    let ctx = AnchorResolveCtx {
        page_rect: Rect::new(0.0, 0.0, 612.0, 792.0),
        margin_rect: Rect::new(72.0, 72.0, 540.0, 720.0),
        col_rect: Rect::new(72.0, 72.0, 540.0, 720.0),
        anchor_para_y_pt: 72.0,
        anchor_line_y_pt: 72.0,
        anchor_char_x_pt: 72.0,
        page_index: 0,
        mirror_margins: false,
        in_header_footer: false,
    };
    let (placement, obstacle) =
        resolve_anchor_placement(&parsed, ctx, &CompatibilityProfile::default());
    assert!(obstacle.is_none());
    let dbox = placement.drawing.expect("drawing box");

    assert!(
        (dbox.rect.x1 - 540.0).abs() < 0.02,
        "right-aligned shape x1 should align to margin 540pt, got {}",
        dbox.rect.x1
    );
    assert!(
        (dbox.rect.y1 - 720.0).abs() < 0.02,
        "bottom-aligned shape y1 should align to margin 720pt, got {}",
        dbox.rect.y1
    );
    assert!(
        (placement.rect.x1 - 546.0).abs() < 0.02,
        "aabb x1 should expand outward by 6pt to 546pt, got {}",
        placement.rect.x1
    );
    assert!(
        (placement.rect.y1 - 724.0).abs() < 0.02,
        "aabb y1 should expand outward by 4pt to 724pt, got {}",
        placement.rect.y1
    );
}

#[test]
fn scale_drawing_geometry_scales_diagram_shapes_and_composite_transforms() {
    use super::super::{CropRectFraction, scale_drawing_geometry_for_resize};
    use crate::DiagramShapeBox;
    use kurbo::{Affine, Shape as _};
    let part_id = rocx_store::OoxmlPackage::new_blank().main_part_id().clone();
    let rect = Rect::new(0.0, 0.0, 50.0, 40.0);
    let child_ex = crate::model::DrawingStyleExtras {
        composite_textbox_transform: Some(Affine::translate((10.0, 20.0)).as_coeffs()),
        ..Default::default()
    };
    let ds = DiagramShapeBox {
        rect,
        vector_path: Some(rect.to_path(0.1)),
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 0.0,
        stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
        runs: Vec::new(),
        image: None,
        shape_fill: None,
        text_warp: None,
        style_extras: Some(Arc::new(child_ex)),
    };
    let mut drawing = DrawingBox {
        node_id: rocx_contracts::NodeId(1),
        part_id,
        embed_rel_id: None,
        rect,
        rotation_deg: 0.0,
        flip_h: false,
        flip_v: false,
        opacity: 1.0,
        crop: CropRectFraction::default(),
        vector_path: Some(rect.to_path(0.1)),
        fill_color: None,
        stroke_color: None,
        stroke_width_pt: 0.0,
        textbox_blocks: Arc::from([]),
        image_effects: None,
        stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
        linked_txbx_id: None,
        linked_txbx_seq: None,
        has_overflow: false,
        diagram_shapes: Arc::from([ds]),
        attachment_card: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    };
    scale_drawing_geometry_for_resize(&mut drawing, 2.0, 3.0);
    let scaled = &drawing.diagram_shapes[0];
    assert!((scaled.rect.width() - 100.0).abs() < 1e-6);
    assert!((scaled.rect.height() - 120.0).abs() < 1e-6);
    let vp_bb = scaled.vector_path.as_ref().unwrap().bounding_box();
    assert!((vp_bb.width() - 100.0).abs() < 1e-6 && (vp_bb.height() - 120.0).abs() < 1e-6);
    let xf = scaled
        .style_extras
        .as_ref()
        .and_then(|e| e.composite_textbox_transform)
        .expect("scaled composite transform");
    assert!((xf[4] - 20.0).abs() < 1e-6 && (xf[5] - 60.0).abs() < 1e-6);
}

#[test]
fn probe_raster_dimensions_handles_valid_truncated_and_oversized_tiff() {
    let mut tiff_bytes = Cursor::new(Vec::new());
    let img = ImageBuffer::<Rgba<u8>, Vec<u8>>::from_pixel(12, 9, Rgba([10, 20, 30, 255]));
    img.write_to(&mut tiff_bytes, ImageFormat::Tiff)
        .expect("encode tiff");
    assert_eq!(probe_raster_dimensions(tiff_bytes.get_ref()), Some((12, 9)));
    assert_eq!(probe_raster_dimensions(&tiff_bytes.get_ref()[..12]), None);

    let build_ifd = |w: u32, h: u32| -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"II*\0");
        out.extend_from_slice(&8_u32.to_le_bytes());
        out.extend_from_slice(&3_u16.to_le_bytes());
        for (tag, val) in [(256_u16, w), (257_u16, h)] {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&4_u16.to_le_bytes());
            out.extend_from_slice(&1_u32.to_le_bytes());
            out.extend_from_slice(&val.to_le_bytes());
        }
        out.extend_from_slice(&259_u16.to_le_bytes());
        out.extend_from_slice(&3_u16.to_le_bytes());
        out.extend_from_slice(&1_u32.to_le_bytes());
        out.extend_from_slice(&1_u32.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out
    };
    assert_eq!(probe_raster_dimensions(&build_ifd(16_385, 4)), None);
    assert_eq!(probe_raster_dimensions(&build_ifd(8_192, 8_192)), None);
}
