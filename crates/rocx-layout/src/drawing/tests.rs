use std::io::Cursor;
use std::sync::Arc;

use image::{ImageBuffer, ImageFormat, Rgba};
use kurbo::{Point, Rect};
use rocx_contracts::{NodeId, PartId};
use rocx_store::{
    NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlText, PrefixTag,
    REL_TYPE_IMAGE, TargetMode, XmlNamespace, add_relationship, ensure_raw_part,
};

use super::{
    AnchorAlignH, AnchorAlignV, AnchorPosCoordH, AnchorPosCoordV, AnchorResolveCtx,
    CropRectFraction, DrawingAnchorRelH, DrawingAnchorRelV, DrawingWrapKind, DrawingWrapPaddingPt,
    DrawingWrapText, ParsedAnchoredDrawing, WrapObstacle, available_segments_for_band,
    build_custom_bez_path, build_preset_bez_path, count_external_css_refs, drawing_is_anchored,
    fit_image_size_to_bounds_pt, next_obstacle_clear_y, parse_anchored_drawing,
    probe_image_natural_size_pt, probe_raster_dimensions, probe_raster_dpi, probe_svg_dimensions,
    resolve_anchor_placement, resolve_inline_drawing,
};
use crate::compat::CompatibilityProfile;
use crate::limits::{MAX_SHAPE_TEXTBOX_DEPTH, MAX_SVG_BYTES};
use crate::model::DrawingBox;
use crate::theme::{RgbColor, ThemeCatalog};

fn make_png_bytes(w: u32, h: u32) -> Vec<u8> {
    let img = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(w, h);
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)
        .expect("encode png");
    out.into_inner()
}

fn attr(ns: XmlNamespace, name: &str, val: &str) -> OoxmlAttribute {
    OoxmlAttribute {
        namespace: ns,
        local_name: Arc::from(name),
        prefix: None,
        value: Box::from(val),
    }
}

fn el(
    ns: XmlNamespace,
    prefix: PrefixTag,
    name: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> OoxmlElement {
    OoxmlElement {
        id: NodeId(1),
        kind: NodeKind::Generic,
        prefix_tag: prefix,
        namespace: ns,
        local_name: Arc::from(name),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    }
}

fn el_n(
    ns: XmlNamespace,
    prefix: PrefixTag,
    name: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> OoxmlNode {
    OoxmlNode::Element(Arc::new(el(ns, prefix, name, attrs, children)))
}

fn txt_n(id: u64, value: &str) -> OoxmlNode {
    OoxmlNode::Text(Arc::new(OoxmlText {
        id: NodeId(id),
        value: Box::from(value),
    }))
}

fn pkg_with_sample_png() -> (OoxmlPackage, PartId, String) {
    let mut pkg = OoxmlPackage::new_blank();
    let main_part = pkg.main_part_id().clone();
    let media_part = PartId::new("word/media/image1.png").expect("media part id");
    ensure_raw_part(&mut pkg, media_part, "image/png", make_png_bytes(32, 24))
        .expect("ensure raw image part");
    let rel_id = add_relationship(
        &mut pkg,
        Some(&main_part),
        REL_TYPE_IMAGE,
        "media/image1.png",
        TargetMode::Internal,
    )
    .expect("add image rel");
    (pkg, main_part, rel_id)
}

fn sample_pic_node(rel_id: &str, styled: bool) -> OoxmlNode {
    let blip = el_n(
        XmlNamespace::DrawingMl,
        PrefixTag::A,
        "blip",
        vec![attr(XmlNamespace::Rels, "embed", rel_id)],
        Vec::new(),
    );
    let mut sp_children = vec![el_n(
        XmlNamespace::DrawingMl,
        PrefixTag::A,
        "xfrm",
        if styled {
            vec![
                attr(XmlNamespace::None, "flipH", "1"),
                attr(XmlNamespace::None, "flipV", "true"),
            ]
        } else {
            vec![attr(XmlNamespace::None, "rot", "5400000")]
        },
        Vec::new(),
    )];
    if styled {
        sp_children.push(el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "prstGeom",
            vec![attr(XmlNamespace::None, "prst", "roundRect")],
            Vec::new(),
        ));
        sp_children.push(el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "solidFill",
            Vec::new(),
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "srgbClr",
                vec![attr(XmlNamespace::None, "val", "112233")],
                Vec::new(),
            )],
        ));
        sp_children.push(el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "ln",
            vec![attr(XmlNamespace::None, "w", "19050")],
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "solidFill",
                Vec::new(),
                vec![el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "schemeClr",
                    vec![attr(XmlNamespace::None, "val", "accent1")],
                    vec![el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "tint",
                        vec![attr(XmlNamespace::None, "val", "50000")],
                        Vec::new(),
                    )],
                )],
            )],
        ));
    }

    el_n(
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
                            attr(XmlNamespace::None, "l", "25000"),
                            attr(XmlNamespace::None, "t", "50000"),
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
                sp_children,
            ),
        ],
    )
}

fn build_inline_drawing(extent: Option<(&str, &str)>, rel_id: &str, styled: bool) -> OoxmlElement {
    let mut inline_children = Vec::new();
    if let Some((cx, cy)) = extent {
        inline_children.push(el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "extent",
            vec![
                attr(XmlNamespace::None, "cx", cx),
                attr(XmlNamespace::None, "cy", cy),
            ],
            Vec::new(),
        ));
    }
    inline_children.push(el_n(
        XmlNamespace::DrawingMl,
        PrefixTag::A,
        "graphic",
        Vec::new(),
        vec![el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "graphicData",
            Vec::new(),
            vec![sample_pic_node(rel_id, styled)],
        )],
    ));
    el(
        XmlNamespace::Wml,
        PrefixTag::W,
        "drawing",
        Vec::new(),
        vec![el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "inline",
            Vec::new(),
            inline_children,
        )],
    )
}

fn build_anchor_drawing(wrap_node: OoxmlNode, rel_id: &str) -> OoxmlElement {
    el(
        XmlNamespace::Wml,
        PrefixTag::W,
        "drawing",
        Vec::new(),
        vec![el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "anchor",
            vec![
                attr(XmlNamespace::None, "behindDoc", "1"),
                attr(XmlNamespace::None, "allowOverlap", "0"),
            ],
            vec![
                el_n(
                    XmlNamespace::Wp,
                    PrefixTag::Wp,
                    "positionH",
                    vec![attr(XmlNamespace::None, "relativeFrom", "page")],
                    vec![el_n(
                        XmlNamespace::Wp,
                        PrefixTag::Wp,
                        "align",
                        Vec::new(),
                        vec![txt_n(2, "center")],
                    )],
                ),
                el_n(
                    XmlNamespace::Wp,
                    PrefixTag::Wp,
                    "positionV",
                    vec![attr(XmlNamespace::None, "relativeFrom", "margin")],
                    vec![el_n(
                        XmlNamespace::Wp,
                        PrefixTag::Wp,
                        "posOffset",
                        Vec::new(),
                        vec![txt_n(3, "127000")],
                    )],
                ),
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
                wrap_node,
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
                        vec![sample_pic_node(rel_id, false)],
                    )],
                ),
            ],
        )],
    )
}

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

fn sample_theme() -> ThemeCatalog {
    let theme_root = el(
        XmlNamespace::DrawingMl,
        PrefixTag::A,
        "theme",
        Vec::new(),
        vec![el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "themeElements",
            Vec::new(),
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "clrScheme",
                Vec::new(),
                vec![el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "accent1",
                    Vec::new(),
                    vec![el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "srgbClr",
                        vec![attr(XmlNamespace::None, "val", "4472C4")],
                        Vec::new(),
                    )],
                )],
            )],
        )],
    );
    ThemeCatalog::from_roots(Some(&theme_root), None)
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
        super::DrawingResolveOptions::default(),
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
        super::DrawingResolveOptions {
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
        super::DrawingResolveOptions::default(),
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
        super::DrawingResolveOptions::default(),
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
        super::DrawingResolveOptions::default(),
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

fn make_png_with_phys(w: u32, h: u32, x_ppm: u32, y_ppm: u32, unit: u8) -> Vec<u8> {
    let mut base = make_png_bytes(w, h);
    // Insert pHYs chunk right before IDAT.
    let idat_pos = base
        .windows(4)
        .position(|win| win == b"IDAT")
        .expect("IDAT chunk")
        - 4;
    let mut phys_data = Vec::with_capacity(9);
    phys_data.extend_from_slice(&x_ppm.to_be_bytes());
    phys_data.extend_from_slice(&y_ppm.to_be_bytes());
    phys_data.push(unit);
    let mut chunk = Vec::with_capacity(21);
    chunk.extend_from_slice(&(9u32).to_be_bytes());
    chunk.extend_from_slice(b"pHYs");
    chunk.extend_from_slice(&phys_data);
    chunk.extend_from_slice(&0u32.to_be_bytes());
    let mut out = Vec::with_capacity(base.len() + chunk.len());
    out.extend_from_slice(&base[..idat_pos]);
    out.extend_from_slice(&chunk);
    out.extend_from_slice(base.split_off(idat_pos).as_slice());
    out
}

fn make_jfif_bytes(units: u8, xd: u16, yd: u16) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0];
    out.extend_from_slice(&(16u16).to_be_bytes());
    out.extend_from_slice(b"JFIF\0");
    out.extend_from_slice(&[1, 1, units]);
    out.extend_from_slice(&xd.to_be_bytes());
    out.extend_from_slice(&yd.to_be_bytes());
    out.extend_from_slice(&[0, 0, 0xFF, 0xD9]);
    out
}

fn make_bmp_with_ppm(x_ppm: i32, y_ppm: i32) -> Vec<u8> {
    let mut out = vec![0u8; 54];
    out[0..2].copy_from_slice(b"BM");
    out[14..18].copy_from_slice(&(40u32).to_le_bytes());
    out[38..42].copy_from_slice(&x_ppm.to_le_bytes());
    out[42..46].copy_from_slice(&y_ppm.to_le_bytes());
    out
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
        super::DrawingResolveOptions::default(),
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
    use super::{MediaProbeMap, ProbedMediaInfo};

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
    let (resolved_rid, dims_pt) = super::resolve_blip_and_media(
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
    let (_, missing_dims) =
        super::resolve_blip_and_media(Some(blip_el), &main_part, Some(&pkg), Some(&empty), true);
    assert_eq!(missing_dims, None);
}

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
    let mut layout_cb = |_el: &OoxmlElement, params: super::TextboxLayoutParams| {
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
            vertical_mode: rocx_fonts::VerticalLayoutMode::Horizontal,
            sdt_controls: Arc::from([]),
        }))]
    };
    let parsed = parse_anchored_drawing(
        &pict_textbox,
        &part_id,
        None,
        &theme,
        super::DrawingResolveOptions {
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
            super::DrawingResolveOptions::default(),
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
    let runs = super::extract_wsp_txbx_runs(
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
    let plain_runs = super::extract_wsp_txbx_runs(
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

fn build_effect_extent_anchor(
    coord_spec: (&str, &str),
    coord_vals: (&str, &str),
    extent_emu: (&str, &str),
    eff_emu: (&str, &str, &str, &str),
    dist_r: Option<&str>,
    wrap_node: OoxmlNode,
    rel_id: &str,
) -> OoxmlElement {
    let (rel_from, coord_kind) = coord_spec;
    let (h_val, v_val) = coord_vals;
    let pos_h = el_n(
        XmlNamespace::Wp,
        PrefixTag::Wp,
        "positionH",
        vec![attr(XmlNamespace::None, "relativeFrom", rel_from)],
        vec![el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            coord_kind,
            Vec::new(),
            vec![txt_n(11, h_val)],
        )],
    );
    let pos_v = el_n(
        XmlNamespace::Wp,
        PrefixTag::Wp,
        "positionV",
        vec![attr(XmlNamespace::None, "relativeFrom", rel_from)],
        vec![el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            coord_kind,
            Vec::new(),
            vec![txt_n(12, v_val)],
        )],
    );
    let extent = el_n(
        XmlNamespace::Wp,
        PrefixTag::Wp,
        "extent",
        vec![
            attr(XmlNamespace::None, "cx", extent_emu.0),
            attr(XmlNamespace::None, "cy", extent_emu.1),
        ],
        Vec::new(),
    );
    let eff_ext = el_n(
        XmlNamespace::Wp,
        PrefixTag::Wp,
        "effectExtent",
        vec![
            attr(XmlNamespace::None, "l", eff_emu.0),
            attr(XmlNamespace::None, "t", eff_emu.1),
            attr(XmlNamespace::None, "r", eff_emu.2),
            attr(XmlNamespace::None, "b", eff_emu.3),
        ],
        Vec::new(),
    );
    let pic = el_n(
        XmlNamespace::Pic,
        PrefixTag::Pic,
        "pic",
        Vec::new(),
        vec![el_n(
            XmlNamespace::Pic,
            PrefixTag::Pic,
            "blipFill",
            Vec::new(),
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "blip",
                vec![attr(XmlNamespace::Rels, "embed", rel_id)],
                Vec::new(),
            )],
        )],
    );
    let graphic = el_n(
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
    );
    let anchor_attrs = dist_r
        .map(|val| vec![attr(XmlNamespace::None, "distR", val)])
        .unwrap_or_default();
    let anchor = el_n(
        XmlNamespace::Wp,
        PrefixTag::Wp,
        "anchor",
        anchor_attrs,
        vec![pos_h, pos_v, extent, eff_ext, wrap_node, graphic],
    );
    el(
        XmlNamespace::Wml,
        PrefixTag::W,
        "drawing",
        Vec::new(),
        vec![anchor],
    )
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
        super::DrawingResolveOptions::default(),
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
        super::DrawingResolveOptions::default(),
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
    use super::{CropRectFraction, scale_drawing_geometry_for_resize};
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

#[test]
fn parse_blip_effects_resolves_drawingml_and_a14_artistic_filters() {
    use rocx_contracts::ArtisticImageEffect;
    use rocx_store::{A14_NS, MC_NS};

    let theme = sample_theme();

    let a14_ns = XmlNamespace::from_uri(A14_NS);
    let blip = el_n(
        XmlNamespace::DrawingMl,
        PrefixTag::A,
        "blip",
        Vec::new(),
        vec![
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "duotone",
                Vec::new(),
                vec![
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "srgbClr",
                        vec![attr(XmlNamespace::None, "val", "000000")],
                        Vec::new(),
                    ),
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "schemeClr",
                        vec![attr(XmlNamespace::None, "val", "accent1")],
                        Vec::new(),
                    ),
                ],
            ),
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "clrChange",
                Vec::new(),
                vec![
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "clrFrom",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "srgbClr",
                            vec![attr(XmlNamespace::None, "val", "FFFFFF")],
                            Vec::new(),
                        )],
                    ),
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "clrTo",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "srgbClr",
                            vec![attr(XmlNamespace::None, "val", "000000")],
                            vec![el_n(
                                XmlNamespace::DrawingMl,
                                PrefixTag::A,
                                "alpha",
                                vec![attr(XmlNamespace::None, "val", "0")],
                                Vec::new(),
                            )],
                        )],
                    ),
                ],
            ),
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "hsl",
                vec![
                    attr(XmlNamespace::None, "hue", "5400000"),
                    attr(XmlNamespace::None, "sat", "50000"),
                    attr(XmlNamespace::None, "lum", "-20000"),
                ],
                Vec::new(),
            ),
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "tint",
                vec![
                    attr(XmlNamespace::None, "hue", "10800000"),
                    attr(XmlNamespace::None, "amt", "40000"),
                ],
                Vec::new(),
            ),
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "blur",
                vec![attr(XmlNamespace::None, "rad", "38100")],
                Vec::new(),
            ),
            el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "extLst",
                Vec::new(),
                vec![el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "ext",
                    vec![attr(
                        XmlNamespace::None,
                        "uri",
                        "{BEBA8EAE-BF5A-486C-A8C5-ECC9F3942E4B}",
                    )],
                    vec![el_n(
                        XmlNamespace::from_uri(MC_NS),
                        PrefixTag::Custom,
                        "AlternateContent",
                        Vec::new(),
                        vec![
                            el_n(
                                XmlNamespace::from_uri(MC_NS),
                                PrefixTag::Custom,
                                "Choice",
                                vec![attr(XmlNamespace::None, "Requires", "a14")],
                                vec![el_n(
                                    a14_ns.clone(),
                                    PrefixTag::Custom,
                                    "imgProps",
                                    Vec::new(),
                                    vec![el_n(
                                        a14_ns.clone(),
                                        PrefixTag::Custom,
                                        "imgLayer",
                                        Vec::new(),
                                        vec![el_n(
                                            a14_ns.clone(),
                                            PrefixTag::Custom,
                                            "imgEffect",
                                            Vec::new(),
                                            vec![el_n(
                                                a14_ns.clone(),
                                                PrefixTag::Custom,
                                                "artisticPencilSketch",
                                                vec![attr(XmlNamespace::None, "pressure", "65")],
                                                Vec::new(),
                                            )],
                                        )],
                                    )],
                                )],
                            ),
                            el_n(
                                XmlNamespace::from_uri(MC_NS),
                                PrefixTag::Custom,
                                "Fallback",
                                Vec::new(),
                                vec![el_n(
                                    a14_ns.clone(),
                                    PrefixTag::Custom,
                                    "imgEffect",
                                    Vec::new(),
                                    vec![el_n(
                                        a14_ns,
                                        PrefixTag::Custom,
                                        "artisticInvert",
                                        Vec::new(),
                                        Vec::new(),
                                    )],
                                )],
                            ),
                        ],
                    )],
                )],
            ),
        ],
    );

    let blip_el = blip.as_element().unwrap();
    let fx = super::parse_blip_effects(blip_el, &theme);
    assert_eq!(fx.duotone, Some([[0, 0, 0, 255], [0x44, 0x72, 0xC4, 255]]));
    assert_eq!(fx.color_change_from, Some([255, 255, 255, 255]));
    assert_eq!(fx.color_change_to, Some([0, 0, 0, 0]));
    assert_eq!(fx.hue_shift_deg, 90);
    assert_eq!(fx.saturation, 50);
    assert_eq!(fx.lum_shift, -20);
    assert_eq!(fx.tint_hue_deg, 180);
    assert_eq!(fx.tint_amount, 40);
    assert!((fx.blur_radius_px - 4.0).abs() < 0.01);
    assert_eq!(fx.artistic_effect, ArtisticImageEffect::PencilSketch);
    assert_eq!(fx.artistic_param, 65);
    assert!(fx.validate().is_ok());
}

#[test]
fn inkml_content_part_and_inline_ink_resolve_strokes_and_caps() {
    use rocx_store::W14_NS;

    use crate::limits::{MAX_INK_POINTS, MAX_INK_STROKES};

    let mut pkg = OoxmlPackage::new_blank();
    let main_part = pkg.main_part_id().clone();
    let ink_part = PartId::new("word/ink/ink1.xml").expect("ink part");
    let ink_xml = br##"<?xml version="1.0" encoding="UTF-8"?>
            <inkml:ink xmlns:inkml="http://www.w3.org/2003/InkML">
                <inkml:definitions>
                    <inkml:context xml:id="ctx1">
                        <inkml:inkSource xml:id="src1">
                            <inkml:traceFormat>
                                <inkml:channel name="X" type="integer" units="himetric"/>
                                <inkml:channel name="Y" type="integer" units="himetric"/>
                            </inkml:traceFormat>
                        </inkml:inkSource>
                    </inkml:context>
                    <inkml:brush xml:id="br1">
                        <inkml:brushProperty name="color" value="#CC2244"/>
                        <inkml:brushProperty name="width" value="254" units="himetric"/>
                        <inkml:brushProperty name="transparency" value="0.25"/>
                    </inkml:brush>
                </inkml:definitions>
                <inkml:trace contextRef="#ctx1" brushRef="#br1">0 0, '1270 '635, '1270 '635</inkml:trace>
            </inkml:ink>"##;
    let raw_ink = rocx_store::read_xml_bounded(ink_xml, &rocx_contracts::ResourceLimits::DEFAULT)
        .expect("parse ink xml");
    let mut ink_warnings = rocx_store::WarningCollector::new(16);
    let modeled_ink = rocx_store::build_ooxml_part(
        ink_part,
        "application/inkml+xml",
        &raw_ink,
        &mut ink_warnings,
    )
    .expect("build ink part");
    rocx_store::ensure_part(&mut pkg, modeled_ink).expect("ensure ink part");
    let rel_id = add_relationship(
        &mut pkg,
        Some(&main_part),
        "http://schemas.microsoft.com/office/2007/relationships/customXml",
        "ink/ink1.xml",
        TargetMode::Internal,
    )
    .expect("ink rel");

    let w14_ns = XmlNamespace::from_uri(W14_NS);
    let cp_node = el_n(
        w14_ns,
        PrefixTag::W14,
        "contentPart",
        vec![attr(XmlNamespace::Rels, "id", &rel_id)],
        vec![el_n(
            XmlNamespace::from_uri(W14_NS),
            PrefixTag::W14,
            "xfrm",
            Vec::new(),
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "ext",
                vec![
                    attr(XmlNamespace::None, "cx", "1270000"),
                    attr(XmlNamespace::None, "cy", "635000"),
                ],
                Vec::new(),
            )],
        )],
    );
    let mut resolved = resolve_inline_drawing(
        cp_node.as_element().unwrap(),
        &main_part,
        Some(&pkg),
        &ThemeCatalog::default(),
        super::DrawingResolveOptions::default(),
    )
    .expect("w14:contentPart resolves InkML");
    assert!((resolved.drawing.rect.width() - 100.0).abs() < 1e-6);
    assert!((resolved.drawing.rect.height() - 50.0).abs() < 1e-6);
    let ink = &resolved
        .drawing
        .style_extras
        .as_ref()
        .expect("style_extras")
        .ink_strokes;
    assert_eq!(ink.len(), 1);
    let stroke = &ink[0];
    assert_eq!(stroke.color, RgbColor::new(0xCC, 0x22, 0x44));
    assert!((stroke.alpha - 0.75).abs() < 1e-4);
    assert!((stroke.width_pt - 7.2).abs() < 0.05);
    assert_eq!(stroke.points_pt.len(), 3);
    assert!((stroke.points_pt[2].0 - 72.0).abs() < 0.1);
    assert!((stroke.points_pt[2].1 - 36.0).abs() < 0.1);

    super::scale_drawing_geometry_for_resize(&mut resolved.drawing, 2.0, 2.0);
    let scaled_ink = &resolved
        .drawing
        .style_extras
        .as_ref()
        .expect("style_extras")
        .ink_strokes;
    assert!((scaled_ink[0].points_pt[2].0 - 144.0).abs() < 0.2);

    // Inline <inkml:ink> inside <w:drawing> resolves without external part.
    let ink_ns = XmlNamespace::from_uri("http://www.w3.org/2003/InkML");
    let inline_ink_drawing = el_n(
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
                        vec![el_n(
                            ink_ns.clone(),
                            PrefixTag::Custom,
                            "ink",
                            Vec::new(),
                            vec![el_n(
                                ink_ns,
                                PrefixTag::Custom,
                                "trace",
                                Vec::new(),
                                vec![txt_n(999_001, "0 0, 72 36")],
                            )],
                        )],
                    )],
                ),
            ],
        )],
    );
    let inline_ink = resolve_inline_drawing(
        inline_ink_drawing.as_element().unwrap(),
        &main_part,
        Some(&pkg),
        &ThemeCatalog::default(),
        super::DrawingResolveOptions::default(),
    )
    .expect("inline inkml inside w:drawing resolves");
    assert_eq!(
        inline_ink
            .drawing
            .style_extras
            .as_ref()
            .expect("inline ink style_extras")
            .ink_strokes
            .len(),
        1
    );

    // Verify MAX_INK_STROKES & MAX_INK_POINTS cap enforcement on oversized InkML.
    let mut huge_xml = String::from(r#"<inkml:ink xmlns:inkml="http://www.w3.org/2003/InkML">"#);
    for i in 0..(MAX_INK_STROKES + 10) {
        huge_xml.push_str(&format!(
            "<inkml:trace>0 0, 10 10, 20 {}</inkml:trace>",
            i % 50
        ));
    }
    huge_xml.push_str("</inkml:ink>");
    let parsed =
        crate::inkml::parse_inkml_from_xml_bytes(huge_xml.as_bytes(), Some((100.0, 100.0)))
            .expect("capped inkml");
    assert!(parsed.strokes.len() <= MAX_INK_STROKES);
    let total_pts: usize = parsed.strokes.iter().map(|s| s.points_pt.len()).sum();
    assert!(total_pts <= MAX_INK_POINTS);
}
