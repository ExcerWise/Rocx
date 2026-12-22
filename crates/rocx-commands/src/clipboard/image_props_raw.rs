use rocx_contracts::{ImageColorMode, ImageEffectsSpec, sanitize_hyperlink_url};
use rocx_store::xml::{RawXmlElement, RawXmlNode};
use rocx_store::{
    ADEC_NS, DECORATIVE_EXT_URI, DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap,
    DrawingWrapText, HorizontalPlacement, HorizontalRelativeFrom, ROCX_IMAGE_ADJUST_EXT_URI,
    VerticalPlacement, VerticalRelativeFrom, XmlNamespace,
};

use super::FragmentRels;
use super::image_props::{
    ClipImageProps, MAX_PROPS_WALK_DEPTH, OPACITY_SCALE_MAX, clamp_pos_offset, is_xml_bool_false,
    is_xml_bool_true, normalize_effects, normalize_valid_text, parse_align_h, parse_align_v,
    parse_pct_1000, parse_rel_from_h, parse_rel_from_v, parse_wrap_text, validate_crop,
    validate_polygon,
};

fn raw_unprefixed_attr<'a>(el: &'a RawXmlElement, name: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == name)
        .map(|a| a.value.as_ref())
}

fn raw_text_content(el: &RawXmlElement) -> String {
    let mut out = String::new();
    for child in &el.children {
        if let RawXmlNode::Text(t) = child {
            out.push_str(t);
        }
    }
    out
}

fn find_raw_elem<'a>(
    root: &'a RawXmlElement,
    local: &str,
    depth: usize,
) -> Option<&'a RawXmlElement> {
    if depth > MAX_PROPS_WALK_DEPTH {
        return None;
    }
    if root.local_name.as_ref() == local {
        return Some(root);
    }
    root.children.iter().find_map(|c| match c {
        RawXmlNode::Element(ce) => find_raw_elem(ce, local, depth + 1),
        _ => None,
    })
}

fn extract_raw_position_h(el: &RawXmlElement) -> (HorizontalRelativeFrom, HorizontalPlacement) {
    let rel = raw_unprefixed_attr(el, "relativeFrom")
        .and_then(parse_rel_from_h)
        .unwrap_or(HorizontalRelativeFrom::Column);
    let mut placement = HorizontalPlacement::OffsetEmu(0);
    for child in &el.children {
        let RawXmlNode::Element(ce) = child else {
            continue;
        };
        match ce.local_name.as_ref() {
            "align" => {
                if let Some(a) = parse_align_h(&raw_text_content(ce)) {
                    placement = HorizontalPlacement::Align(a);
                }
            }
            "posOffset" => {
                if let Some(off) = clamp_pos_offset(&raw_text_content(ce)) {
                    placement = HorizontalPlacement::OffsetEmu(off);
                }
            }
            _ => {}
        }
    }
    (rel, placement)
}

fn extract_raw_position_v(el: &RawXmlElement) -> (VerticalRelativeFrom, VerticalPlacement) {
    let rel = raw_unprefixed_attr(el, "relativeFrom")
        .and_then(parse_rel_from_v)
        .unwrap_or(VerticalRelativeFrom::Paragraph);
    let mut placement = VerticalPlacement::OffsetEmu(0);
    for child in &el.children {
        let RawXmlNode::Element(ce) = child else {
            continue;
        };
        match ce.local_name.as_ref() {
            "align" => {
                if let Some(a) = parse_align_v(&raw_text_content(ce)) {
                    placement = VerticalPlacement::Align(a);
                }
            }
            "posOffset" => {
                if let Some(off) = clamp_pos_offset(&raw_text_content(ce)) {
                    placement = VerticalPlacement::OffsetEmu(off);
                }
            }
            _ => {}
        }
    }
    (rel, placement)
}

fn extract_raw_wrap_polygon(wrap_el: &RawXmlElement) -> Option<Vec<(i64, i64)>> {
    let poly = wrap_el.children.iter().find_map(|c| match c {
        RawXmlNode::Element(e) if e.local_name.as_ref() == "wrapPolygon" => Some(e),
        _ => None,
    })?;
    let mut pts = Vec::new();
    for c in &poly.children {
        let RawXmlNode::Element(pt) = c else {
            continue;
        };
        if matches!(pt.local_name.as_ref(), "start" | "lineTo")
            && let (Some(x), Some(y)) = (
                raw_unprefixed_attr(pt, "x").and_then(|v| v.trim().parse::<i64>().ok()),
                raw_unprefixed_attr(pt, "y").and_then(|v| v.trim().parse::<i64>().ok()),
            )
        {
            pts.push((x, y));
        }
    }
    validate_polygon(pts)
}

fn extract_raw_wrap(ce: &RawXmlElement) -> Option<DrawingWrap> {
    let wrap_text = || {
        raw_unprefixed_attr(ce, "wrapText").map_or(DrawingWrapText::BothSides, parse_wrap_text)
    };
    match ce.local_name.as_ref() {
        "wrapTopAndBottom" => Some(DrawingWrap::TopAndBottom),
        "wrapSquare" => Some(DrawingWrap::Square {
            wrap_text: wrap_text(),
        }),
        "wrapTight" => Some(DrawingWrap::Tight {
            wrap_text: wrap_text(),
            polygon: extract_raw_wrap_polygon(ce),
        }),
        "wrapThrough" => Some(DrawingWrap::Through {
            wrap_text: wrap_text(),
            polygon: extract_raw_wrap_polygon(ce),
        }),
        "wrapNone" => Some(DrawingWrap::None),
        _ => None,
    }
}

fn extract_raw_anchor(drawing: &RawXmlElement) -> Option<DrawingAnchorSpec> {
    let anchor = drawing.children.iter().find_map(|c| match c {
        RawXmlNode::Element(e) if e.local_name.as_ref() == "anchor" => Some(e),
        _ => None,
    })?;
    let behind_doc = raw_unprefixed_attr(anchor, "behindDoc").is_some_and(is_xml_bool_true);
    let allow_overlap = !raw_unprefixed_attr(anchor, "allowOverlap").is_some_and(is_xml_bool_false);
    let mut relative_from_h = HorizontalRelativeFrom::Column;
    let mut horizontal = HorizontalPlacement::OffsetEmu(0);
    let mut relative_from_v = VerticalRelativeFrom::Paragraph;
    let mut vertical = VerticalPlacement::OffsetEmu(0);
    let mut wrap = DrawingWrap::None;

    for child in &anchor.children {
        let RawXmlNode::Element(ce) = child else {
            continue;
        };
        match ce.local_name.as_ref() {
            "positionH" => (relative_from_h, horizontal) = extract_raw_position_h(ce),
            "positionV" => (relative_from_v, vertical) = extract_raw_position_v(ce),
            _ => {
                if let Some(w) = extract_raw_wrap(ce) {
                    wrap = w;
                }
            }
        }
    }

    Some(DrawingAnchorSpec {
        position: DrawingPositionSpec {
            relative_from_h,
            horizontal,
            relative_from_v,
            vertical,
        },
        wrap,
        behind_doc,
        allow_overlap,
    })
}

fn extract_raw_hlink_url(container: &RawXmlElement, rels: &FragmentRels) -> Option<String> {
    let hlink = container.children.iter().find_map(|c| match c {
        RawXmlNode::Element(e)
            if e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "hlinkClick" =>
        {
            Some(e)
        }
        _ => None,
    })?;
    let rid = hlink
        .attributes
        .iter()
        .find(|a| a.namespace == XmlNamespace::Rels && a.local_name.as_ref() == "id")
        .map(|a| a.value.as_ref())?;
    let target = rels.links.get(rid)?;
    sanitize_hyperlink_url(target)
}

fn raw_has_decorative_true(el: &RawXmlElement, depth: usize) -> bool {
    if depth > MAX_PROPS_WALK_DEPTH {
        return false;
    }
    if el.namespace == XmlNamespace::DrawingMl
        && el.local_name.as_ref() == "ext"
        && raw_unprefixed_attr(el, "uri") == Some(DECORATIVE_EXT_URI)
        && el.children.iter().any(|c| {
            matches!(
                c,
                RawXmlNode::Element(dec)
                    if dec.local_name.as_ref() == "decorative"
                        && dec.namespace.as_str() == ADEC_NS
                        && raw_unprefixed_attr(dec, "val").is_some_and(is_xml_bool_true)
            )
        })
    {
        return true;
    }
    el.children.iter().any(|c| match c {
        RawXmlNode::Element(ce) => raw_has_decorative_true(ce, depth + 1),
        _ => false,
    })
}

fn extract_raw_crop(drawing: &RawXmlElement) -> Option<DrawingCrop> {
    let src_rect = find_raw_elem(drawing, "srcRect", 0)?;
    let crop = DrawingCrop {
        left: raw_unprefixed_attr(src_rect, "l")
            .and_then(parse_pct_1000)
            .unwrap_or(0),
        top: raw_unprefixed_attr(src_rect, "t")
            .and_then(parse_pct_1000)
            .unwrap_or(0),
        right: raw_unprefixed_attr(src_rect, "r")
            .and_then(parse_pct_1000)
            .unwrap_or(0),
        bottom: raw_unprefixed_attr(src_rect, "b")
            .and_then(parse_pct_1000)
            .unwrap_or(0),
    };
    validate_crop(crop)
}

fn extract_raw_transform(drawing: &RawXmlElement) -> (Option<i32>, bool, bool) {
    let Some(sp_pr) = find_raw_elem(drawing, "spPr", 0) else {
        return (None, false, false);
    };
    let Some(xfrm) = sp_pr.children.iter().find_map(|c| match c {
        RawXmlNode::Element(e) if e.local_name.as_ref() == "xfrm" => Some(e),
        _ => None,
    }) else {
        return (None, false, false);
    };
    let rot = raw_unprefixed_attr(xfrm, "rot")
        .and_then(|v| v.trim().parse::<i32>().ok())
        .filter(|&v| v != 0);
    let flip_h = raw_unprefixed_attr(xfrm, "flipH").is_some_and(is_xml_bool_true);
    let flip_v = raw_unprefixed_attr(xfrm, "flipV").is_some_and(is_xml_bool_true);
    (rot, flip_h, flip_v)
}

fn apply_raw_image_adjust_elem(
    adj: &RawXmlElement,
    out: &mut ImageEffectsSpec,
    has_custom_lum: &mut bool,
) {
    if let Some(mode) = raw_unprefixed_attr(adj, "colorMode").and_then(ImageColorMode::from_id_str)
    {
        out.color_mode = mode;
    }
    if raw_unprefixed_attr(adj, "customLum").is_some_and(is_xml_bool_true) {
        *has_custom_lum = true;
    }
    if let Some(g) = raw_unprefixed_attr(adj, "gamma")
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|g| {
            g.is_finite() && (ImageEffectsSpec::MIN_GAMMA..=ImageEffectsSpec::MAX_GAMMA).contains(g)
        })
    {
        out.gamma = g;
    }
    for (attr_name, slot) in [
        ("red", &mut out.red_offset),
        ("green", &mut out.green_offset),
        ("blue", &mut out.blue_offset),
    ] {
        if let Some(v) =
            raw_unprefixed_attr(adj, attr_name).and_then(|s| s.trim().parse::<i64>().ok())
        {
            *slot = v.clamp(
                i64::from(ImageEffectsSpec::MIN_OFFSET),
                i64::from(ImageEffectsSpec::MAX_OFFSET),
            ) as i16;
        }
    }
}

fn read_raw_image_adjust_ext(
    ext_lst: &RawXmlElement,
    out: &mut ImageEffectsSpec,
    has_custom_lum: &mut bool,
) {
    for ext_node in &ext_lst.children {
        let RawXmlNode::Element(ext) = ext_node else {
            continue;
        };
        if ext.namespace != XmlNamespace::DrawingMl
            || ext.local_name.as_ref() != "ext"
            || raw_unprefixed_attr(ext, "uri") != Some(ROCX_IMAGE_ADJUST_EXT_URI)
        {
            continue;
        }
        for adj_node in &ext.children {
            if let RawXmlNode::Element(adj) = adj_node
                && adj.local_name.as_ref() == "imageAdjust"
            {
                apply_raw_image_adjust_elem(adj, out, has_custom_lum);
            }
        }
    }
}

fn pct_to_offset_i16(raw: &str) -> Option<i16> {
    let val = parse_pct_1000(raw)?;
    Some(
        (f64::from(val) / 1000.0).round().clamp(
            f64::from(ImageEffectsSpec::MIN_OFFSET),
            f64::from(ImageEffectsSpec::MAX_OFFSET),
        ) as i16,
    )
}

fn apply_raw_blip_child(
    ce: &RawXmlElement,
    opacity: &mut Option<i32>,
    fx: &mut ImageEffectsSpec,
    has_custom_lum: &mut bool,
) {
    match ce.local_name.as_ref() {
        "alphaModFix" => {
            if let Some(amt) = raw_unprefixed_attr(ce, "amt").and_then(parse_pct_1000) {
                let clamped = amt.clamp(0, OPACITY_SCALE_MAX);
                *opacity = (clamped < OPACITY_SCALE_MAX).then_some(clamped);
            }
        }
        "grayscl" => fx.color_mode = ImageColorMode::Grayscale,
        "biLevel" => {
            fx.color_mode = ImageColorMode::BlackWhite;
            if let Some(t) = raw_unprefixed_attr(ce, "thresh").and_then(parse_pct_1000) {
                fx.bilevel_threshold = ((f64::from(t.clamp(0, 100_000)) * 255.0) / 100_000.0)
                    .round()
                    .clamp(0.0, 255.0) as u8;
            }
        }
        "hsl" => {
            if let Some(s) = raw_unprefixed_attr(ce, "sat").and_then(pct_to_offset_i16) {
                fx.saturation = s;
            }
        }
        "lum" => {
            if let Some(b) = raw_unprefixed_attr(ce, "bright").and_then(pct_to_offset_i16) {
                fx.brightness = b;
            }
            if let Some(c) = raw_unprefixed_attr(ce, "contrast").and_then(pct_to_offset_i16) {
                fx.contrast = c;
            }
        }
        "extLst" => read_raw_image_adjust_ext(ce, fx, has_custom_lum),
        _ => {}
    }
}

fn extract_raw_opacity_and_effects(
    drawing: &RawXmlElement,
) -> (Option<i32>, Option<ImageEffectsSpec>) {
    let Some(blip) = find_raw_elem(drawing, "blip", 0) else {
        return (None, None);
    };
    let mut opacity = None;
    let mut fx = ImageEffectsSpec::default();
    let mut has_custom_lum = false;

    for child in &blip.children {
        if let RawXmlNode::Element(ce) = child
            && ce.namespace == XmlNamespace::DrawingMl
        {
            apply_raw_blip_child(ce, &mut opacity, &mut fx, &mut has_custom_lum);
        }
    }

    (opacity, normalize_effects(fx, has_custom_lum))
}

/// Extracts layout, transform, visual effect, and accessibility properties from a raw OOXML `<w:drawing>`.
pub(super) fn extract_raw_drawing_props(
    drawing: &RawXmlElement,
    rels: &FragmentRels,
) -> ClipImageProps {
    let doc_pr = find_raw_elem(drawing, "docPr", 0);
    let cnv_pr = find_raw_elem(drawing, "cNvPr", 0);
    let title = doc_pr
        .and_then(|e| normalize_valid_text(raw_unprefixed_attr(e, "title")))
        .or_else(|| cnv_pr.and_then(|e| normalize_valid_text(raw_unprefixed_attr(e, "title"))));
    let hyperlink = doc_pr
        .and_then(|e| extract_raw_hlink_url(e, rels))
        .or_else(|| cnv_pr.and_then(|e| extract_raw_hlink_url(e, rels)));
    let (rotation_60k, flip_h, flip_v) = extract_raw_transform(drawing);
    let (opacity_pct_1000, effects) = extract_raw_opacity_and_effects(drawing);

    ClipImageProps {
        title,
        decorative: raw_has_decorative_true(drawing, 0),
        hyperlink,
        anchor: extract_raw_anchor(drawing),
        crop: extract_raw_crop(drawing),
        rotation_60k,
        flip_h,
        flip_v,
        opacity_pct_1000,
        effects,
    }
}
