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

mod blip_effects_resolves;
mod modern_compat_header;
mod probe_raster_svg;
