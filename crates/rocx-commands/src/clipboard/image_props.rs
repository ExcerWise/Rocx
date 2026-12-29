use std::fmt::Write as _;

use rocx_contracts::{ImageColorMode, ImageEffectsSpec, NodeId, PartId, sanitize_hyperlink_url};
use rocx_store::{
    ADEC_NS, DECORATIVE_EXT_URI, DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap,
    DrawingWrapText, HorizontalAlign, HorizontalPlacement, HorizontalRelativeFrom, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, ROCX_EXT_NS, ROCX_IMAGE_ADJUST_EXT_URI, TargetMode,
    TreeDocOp, VerticalAlign, VerticalPlacement, VerticalRelativeFrom, XmlNamespace,
    is_valid_xml_text, read_drawing_decorative, read_drawing_effects,
};

use super::rpr_inline_css::push_bounded_str;
use super::{ClipImage, CommandError, OoxmlExportRels, escape_html_attr};

const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";
const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
const PIC_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/picture";

const ST_COORDINATE_MIN: i64 = -27_273_042_329_600;
const ST_COORDINATE_MAX: i64 = 27_273_042_316_900;
const WRAP_POLYGON_MIN_POINTS: usize = 3;
const WRAP_POLYGON_MAX_POINTS: usize = 512;
pub(super) const OPACITY_SCALE_MAX: i32 = 100_000;
const CROP_SCALE_MAX: i32 = 100_000;
pub(super) const MAX_PROPS_WALK_DEPTH: usize = 16;

/// Image layout, transform, visual effect, and accessibility properties preserved across copy/paste.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct ClipImageProps {
    pub(super) title: Option<String>,
    pub(super) decorative: bool,
    pub(super) hyperlink: Option<String>,
    pub(super) anchor: Option<DrawingAnchorSpec>,
    pub(super) crop: Option<DrawingCrop>,
    pub(super) rotation_60k: Option<i32>,
    pub(super) flip_h: bool,
    pub(super) flip_v: bool,
    pub(super) opacity_pct_1000: Option<i32>,
    pub(super) effects: Option<ImageEffectsSpec>,
}

// ---------- Shared parsers & validators ----------

pub(super) fn parse_rel_from_h(raw: &str) -> Option<HorizontalRelativeFrom> {
    match raw.trim() {
        "margin" => Some(HorizontalRelativeFrom::Margin),
        "page" => Some(HorizontalRelativeFrom::Page),
        "column" => Some(HorizontalRelativeFrom::Column),
        "character" => Some(HorizontalRelativeFrom::Character),
        "leftMargin" => Some(HorizontalRelativeFrom::LeftMargin),
        "rightMargin" => Some(HorizontalRelativeFrom::RightMargin),
        "insideMargin" => Some(HorizontalRelativeFrom::InsideMargin),
        "outsideMargin" => Some(HorizontalRelativeFrom::OutsideMargin),
        _ => None,
    }
}

pub(super) fn parse_rel_from_v(raw: &str) -> Option<VerticalRelativeFrom> {
    match raw.trim() {
        "margin" => Some(VerticalRelativeFrom::Margin),
        "page" => Some(VerticalRelativeFrom::Page),
        "paragraph" => Some(VerticalRelativeFrom::Paragraph),
        "line" => Some(VerticalRelativeFrom::Line),
        "topMargin" => Some(VerticalRelativeFrom::TopMargin),
        "bottomMargin" => Some(VerticalRelativeFrom::BottomMargin),
        "insideMargin" => Some(VerticalRelativeFrom::InsideMargin),
        "outsideMargin" => Some(VerticalRelativeFrom::OutsideMargin),
        _ => None,
    }
}

pub(super) fn parse_align_h(raw: &str) -> Option<HorizontalAlign> {
    match raw.trim() {
        "left" => Some(HorizontalAlign::Left),
        "right" => Some(HorizontalAlign::Right),
        "center" => Some(HorizontalAlign::Center),
        "inside" => Some(HorizontalAlign::Inside),
        "outside" => Some(HorizontalAlign::Outside),
        _ => None,
    }
}

pub(super) fn parse_align_v(raw: &str) -> Option<VerticalAlign> {
    match raw.trim() {
        "top" => Some(VerticalAlign::Top),
        "bottom" => Some(VerticalAlign::Bottom),
        "center" => Some(VerticalAlign::Center),
        "inside" => Some(VerticalAlign::Inside),
        "outside" => Some(VerticalAlign::Outside),
        _ => None,
    }
}

pub(super) fn parse_wrap_text(raw: &str) -> DrawingWrapText {
    match raw.trim() {
        "left" => DrawingWrapText::Left,
        "right" => DrawingWrapText::Right,
        "largest" => DrawingWrapText::Largest,
        _ => DrawingWrapText::BothSides,
    }
}

pub(super) fn clamp_pos_offset(raw: &str) -> Option<i64> {
    let val = raw.trim().parse::<i64>().ok()?;
    Some(val.clamp(i64::from(i32::MIN), i64::from(i32::MAX)))
}

pub(super) fn validate_polygon(pts: Vec<(i64, i64)>) -> Option<Vec<(i64, i64)>> {
    if !(WRAP_POLYGON_MIN_POINTS..=WRAP_POLYGON_MAX_POINTS).contains(&pts.len()) {
        return None;
    }
    if pts.iter().any(|&(x, y)| {
        !(ST_COORDINATE_MIN..=ST_COORDINATE_MAX).contains(&x)
            || !(ST_COORDINATE_MIN..=ST_COORDINATE_MAX).contains(&y)
    }) {
        return None;
    }
    Some(pts)
}

pub(super) fn validate_crop(crop: DrawingCrop) -> Option<DrawingCrop> {
    for val in [crop.left, crop.top, crop.right, crop.bottom] {
        if !(0..=CROP_SCALE_MAX).contains(&val) {
            return None;
        }
    }
    if crop.left.saturating_add(crop.right) >= CROP_SCALE_MAX
        || crop.top.saturating_add(crop.bottom) >= CROP_SCALE_MAX
    {
        return None;
    }
    if crop.left == 0 && crop.top == 0 && crop.right == 0 && crop.bottom == 0 {
        return None;
    }
    Some(crop)
}

pub(super) fn parse_pct_1000(raw: &str) -> Option<i32> {
    let trimmed = raw.trim();
    if let Some(pct_str) = trimmed.strip_suffix('%') {
        let val = pct_str.trim().parse::<f64>().ok()?;
        if !val.is_finite() {
            return None;
        }
        return Some((val * 1000.0).round().clamp(-100_000.0, 100_000.0) as i32);
    }
    trimmed
        .parse::<i64>()
        .ok()
        .map(|v| v.clamp(-100_000, 100_000) as i32)
}

pub(super) fn is_xml_bool_true(raw: &str) -> bool {
    matches!(raw.trim(), "1" | "true" | "TRUE")
}

pub(super) fn is_xml_bool_false(raw: &str) -> bool {
    matches!(raw.trim(), "0" | "false" | "FALSE")
}

pub(super) fn normalize_valid_text(raw: Option<&str>) -> Option<String> {
    raw.filter(|s| !s.is_empty() && is_valid_xml_text(s))
        .map(ToOwned::to_owned)
}

pub(super) fn normalize_effects(
    fx: ImageEffectsSpec,
    has_custom_lum: bool,
) -> Option<ImageEffectsSpec> {
    let mut out = fx;
    if out.color_mode == ImageColorMode::Normal
        && out.brightness == 70
        && out.contrast == -70
        && !has_custom_lum
    {
        out.color_mode = ImageColorMode::Washout;
    }
    if out.color_mode == ImageColorMode::Washout && !has_custom_lum {
        out.brightness = 0;
        out.contrast = 0;
    }
    (!out.is_identity() && out.validate().is_ok()).then_some(out)
}

// ---------- OOXML tree extraction ----------

fn ooxml_text_content(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        if let OoxmlNode::Text(t) = child {
            out.push_str(&t.value);
        }
    }
    out
}

fn extract_ooxml_position_h(elem: &OoxmlElement) -> (HorizontalRelativeFrom, HorizontalPlacement) {
    let rel = elem
        .attr(&XmlNamespace::None, "relativeFrom")
        .and_then(parse_rel_from_h)
        .unwrap_or(HorizontalRelativeFrom::Column);
    let mut placement = HorizontalPlacement::OffsetEmu(0);
    for child in elem.children.iter().filter_map(OoxmlNode::as_element) {
        match child.local_name.as_ref() {
            "align" => {
                if let Some(a) = parse_align_h(&ooxml_text_content(child)) {
                    placement = HorizontalPlacement::Align(a);
                }
            }
            "posOffset" => {
                if let Some(off) = clamp_pos_offset(&ooxml_text_content(child)) {
                    placement = HorizontalPlacement::OffsetEmu(off);
                }
            }
            _ => {}
        }
    }
    (rel, placement)
}

fn extract_ooxml_position_v(elem: &OoxmlElement) -> (VerticalRelativeFrom, VerticalPlacement) {
    let rel = elem
        .attr(&XmlNamespace::None, "relativeFrom")
        .and_then(parse_rel_from_v)
        .unwrap_or(VerticalRelativeFrom::Paragraph);
    let mut placement = VerticalPlacement::OffsetEmu(0);
    for child in elem.children.iter().filter_map(OoxmlNode::as_element) {
        match child.local_name.as_ref() {
            "align" => {
                if let Some(a) = parse_align_v(&ooxml_text_content(child)) {
                    placement = VerticalPlacement::Align(a);
                }
            }
            "posOffset" => {
                if let Some(off) = clamp_pos_offset(&ooxml_text_content(child)) {
                    placement = VerticalPlacement::OffsetEmu(off);
                }
            }
            _ => {}
        }
    }
    (rel, placement)
}

fn extract_ooxml_wrap_polygon(wrap_elem: &OoxmlElement) -> Option<Vec<(i64, i64)>> {
    let poly = wrap_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.local_name.as_ref() == "wrapPolygon")?;
    let mut pts = Vec::new();
    for pt in poly.children.iter().filter_map(OoxmlNode::as_element) {
        if matches!(pt.local_name.as_ref(), "start" | "lineTo")
            && let (Some(x), Some(y)) = (
                pt.attr(&XmlNamespace::None, "x")
                    .and_then(|v| v.trim().parse::<i64>().ok()),
                pt.attr(&XmlNamespace::None, "y")
                    .and_then(|v| v.trim().parse::<i64>().ok()),
            )
        {
            pts.push((x, y));
        }
    }
    validate_polygon(pts)
}

fn extract_ooxml_anchor(drawing: &OoxmlElement) -> Option<DrawingAnchorSpec> {
    let anchor = drawing
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::AnchoredDrawing || e.local_name.as_ref() == "anchor")?;
    let behind_doc = anchor
        .attr(&XmlNamespace::None, "behindDoc")
        .is_some_and(is_xml_bool_true);
    let allow_overlap = !anchor
        .attr(&XmlNamespace::None, "allowOverlap")
        .is_some_and(is_xml_bool_false);
    let mut relative_from_h = HorizontalRelativeFrom::Column;
    let mut horizontal = HorizontalPlacement::OffsetEmu(0);
    let mut relative_from_v = VerticalRelativeFrom::Paragraph;
    let mut vertical = VerticalPlacement::OffsetEmu(0);
    let mut wrap = DrawingWrap::None;

    for child in anchor.children.iter().filter_map(OoxmlNode::as_element) {
        match child.local_name.as_ref() {
            "positionH" => (relative_from_h, horizontal) = extract_ooxml_position_h(child),
            "positionV" => (relative_from_v, vertical) = extract_ooxml_position_v(child),
            "wrapTopAndBottom" => wrap = DrawingWrap::TopAndBottom,
            "wrapSquare" => {
                let wrap_text = child
                    .attr(&XmlNamespace::None, "wrapText")
                    .map_or(DrawingWrapText::BothSides, parse_wrap_text);
                wrap = DrawingWrap::Square { wrap_text };
            }
            "wrapTight" => {
                let wrap_text = child
                    .attr(&XmlNamespace::None, "wrapText")
                    .map_or(DrawingWrapText::BothSides, parse_wrap_text);
                wrap = DrawingWrap::Tight {
                    wrap_text,
                    polygon: extract_ooxml_wrap_polygon(child),
                };
            }
            "wrapThrough" => {
                let wrap_text = child
                    .attr(&XmlNamespace::None, "wrapText")
                    .map_or(DrawingWrapText::BothSides, parse_wrap_text);
                wrap = DrawingWrap::Through {
                    wrap_text,
                    polygon: extract_ooxml_wrap_polygon(child),
                };
            }
            "wrapNone" => wrap = DrawingWrap::None,
            _ => {}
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

fn find_ooxml_elem<'a>(
    root: &'a OoxmlElement,
    local: &str,
    depth: usize,
) -> Option<&'a OoxmlElement> {
    if depth > MAX_PROPS_WALK_DEPTH {
        return None;
    }
    if root.local_name.as_ref() == local {
        return Some(root);
    }
    root.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find_map(|c| find_ooxml_elem(c, local, depth + 1))
}

fn extract_ooxml_hlink_url(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    container: &OoxmlElement,
) -> Option<String> {
    let hlink = container
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| {
            e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "hlinkClick"
        })?;
    let rid = hlink.attr(&XmlNamespace::Rels, "id")?;
    let rel = pkg.relationships().find_by_id(Some(part_id), rid)?;
    if rel.target_mode != TargetMode::External {
        return None;
    }
    sanitize_hyperlink_url(&rel.raw_target)
}

fn extract_ooxml_crop(drawing: &OoxmlElement) -> Option<DrawingCrop> {
    let src_rect = find_ooxml_elem(drawing, "srcRect", 0)?;
    let crop = DrawingCrop {
        left: src_rect
            .attr(&XmlNamespace::None, "l")
            .and_then(parse_pct_1000)
            .unwrap_or(0),
        top: src_rect
            .attr(&XmlNamespace::None, "t")
            .and_then(parse_pct_1000)
            .unwrap_or(0),
        right: src_rect
            .attr(&XmlNamespace::None, "r")
            .and_then(parse_pct_1000)
            .unwrap_or(0),
        bottom: src_rect
            .attr(&XmlNamespace::None, "b")
            .and_then(parse_pct_1000)
            .unwrap_or(0),
    };
    validate_crop(crop)
}

fn extract_ooxml_transform(drawing: &OoxmlElement) -> (Option<i32>, bool, bool) {
    let Some(sp_pr) = find_ooxml_elem(drawing, "spPr", 0) else {
        return (None, false, false);
    };
    let Some(xfrm) = sp_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.local_name.as_ref() == "xfrm")
    else {
        return (None, false, false);
    };
    let rot = xfrm
        .attr(&XmlNamespace::None, "rot")
        .and_then(|v| v.trim().parse::<i32>().ok())
        .filter(|&v| v != 0);
    let flip_h = xfrm
        .attr(&XmlNamespace::None, "flipH")
        .is_some_and(is_xml_bool_true);
    let flip_v = xfrm
        .attr(&XmlNamespace::None, "flipV")
        .is_some_and(is_xml_bool_true);
    (rot, flip_h, flip_v)
}

fn extract_ooxml_opacity(drawing: &OoxmlElement) -> Option<i32> {
    let blip = find_ooxml_elem(drawing, "blip", 0)?;
    let alpha = blip
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| {
            e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "alphaModFix"
        })?;
    let amt = alpha
        .attr(&XmlNamespace::None, "amt")
        .and_then(parse_pct_1000)?
        .clamp(0, OPACITY_SCALE_MAX);
    (amt < OPACITY_SCALE_MAX).then_some(amt)
}

/// Extracts layout, transform, visual effect, and accessibility properties from an OOXML `<w:drawing>`.
pub(super) fn extract_ooxml_drawing_props(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing: &OoxmlElement,
) -> ClipImageProps {
    let doc_pr = find_ooxml_elem(drawing, "docPr", 0);
    let cnv_pr = find_ooxml_elem(drawing, "cNvPr", 0);
    let title = doc_pr
        .and_then(|e| normalize_valid_text(e.attr(&XmlNamespace::None, "title")))
        .or_else(|| {
            cnv_pr.and_then(|e| normalize_valid_text(e.attr(&XmlNamespace::None, "title")))
        });
    let hyperlink = doc_pr
        .and_then(|e| extract_ooxml_hlink_url(pkg, part_id, e))
        .or_else(|| cnv_pr.and_then(|e| extract_ooxml_hlink_url(pkg, part_id, e)));
    let (rotation_60k, flip_h, flip_v) = extract_ooxml_transform(drawing);
    let fx = read_drawing_effects(drawing);
    let effects = (!fx.is_identity() && fx.validate().is_ok()).then_some(fx);

    ClipImageProps {
        title,
        decorative: read_drawing_decorative(drawing),
        hyperlink,
        anchor: extract_ooxml_anchor(drawing),
        crop: extract_ooxml_crop(drawing),
        rotation_60k,
        flip_h,
        flip_v,
        opacity_pct_1000: extract_ooxml_opacity(drawing),
        effects,
    }
}

// ---------- OOXML fragment serialization ----------

fn write_wrap_polygon(polygon: Option<&[(i64, i64)]>, out: &mut String) {
    const DEFAULT_POLY: [(i64, i64); 5] =
        [(0, 0), (0, 21_600), (21_600, 21_600), (21_600, 0), (0, 0)];
    let pts = polygon.unwrap_or(&DEFAULT_POLY);
    out.push_str("<wp:wrapPolygon edited=\"0\">");
    for (idx, &(x, y)) in pts.iter().enumerate() {
        let tag = if idx == 0 { "start" } else { "lineTo" };
        let _ = write!(out, "<wp:{tag} x=\"{x}\" y=\"{y}\"/>");
    }
    out.push_str("</wp:wrapPolygon>");
}

fn write_wrap_xml(wrap: &DrawingWrap, out: &mut String) {
    match wrap {
        DrawingWrap::Inline | DrawingWrap::None => out.push_str("<wp:wrapNone/>"),
        DrawingWrap::TopAndBottom => out.push_str("<wp:wrapTopAndBottom/>"),
        DrawingWrap::Square { wrap_text } => {
            let _ = write!(
                out,
                "<wp:wrapSquare wrapText=\"{}\"/>",
                wrap_text.as_wml_str()
            );
        }
        DrawingWrap::Tight { wrap_text, polygon } => {
            let _ = write!(
                out,
                "<wp:wrapTight wrapText=\"{}\">",
                wrap_text.as_wml_str()
            );
            write_wrap_polygon(polygon.as_deref(), out);
            out.push_str("</wp:wrapTight>");
        }
        DrawingWrap::Through { wrap_text, polygon } => {
            let _ = write!(
                out,
                "<wp:wrapThrough wrapText=\"{}\">",
                wrap_text.as_wml_str()
            );
            write_wrap_polygon(polygon.as_deref(), out);
            out.push_str("</wp:wrapThrough>");
        }
    }
}

fn write_blip_effects_xml(effects: &ImageEffectsSpec, out: &mut String) {
    match effects.color_mode {
        ImageColorMode::BlackWhite => {
            let thresh =
                ((u32::from(effects.bilevel_threshold) * 100_000 + 127) / 255).min(100_000);
            let _ = write!(out, "<a:biLevel thresh=\"{thresh}\"/>");
        }
        ImageColorMode::Grayscale => out.push_str("<a:grayscl/>"),
        _ => {}
    }
    if effects.saturation != 0 {
        let _ = write!(
            out,
            "<a:hsl sat=\"{}\"/>",
            i32::from(effects.saturation) * 1_000
        );
    }
    if effects.brightness != 0
        || effects.contrast != 0
        || effects.color_mode == ImageColorMode::Washout
    {
        let (bright_val, contrast_val) = if effects.color_mode == ImageColorMode::Washout
            && effects.brightness == 0
            && effects.contrast == 0
        {
            (70_000, -70_000)
        } else {
            (
                i32::from(effects.brightness) * 1_000,
                i32::from(effects.contrast) * 1_000,
            )
        };
        out.push_str("<a:lum");
        if bright_val != 0 {
            let _ = write!(out, " bright=\"{bright_val}\"");
        }
        if contrast_val != 0 {
            let _ = write!(out, " contrast=\"{contrast_val}\"");
        }
        out.push_str("/>");
    }
}

fn write_blip_adjust_ext_xml(effects: &ImageEffectsSpec, out: &mut String) {
    let mut attrs = String::new();
    if matches!(
        effects.color_mode,
        ImageColorMode::Washout | ImageColorMode::Sepia | ImageColorMode::Invert
    ) {
        let _ = write!(attrs, " colorMode=\"{}\"", effects.color_mode.as_id_str());
    }
    if (effects.color_mode == ImageColorMode::Washout
        && (effects.brightness != 0 || effects.contrast != 0))
        || (effects.color_mode == ImageColorMode::Normal
            && effects.brightness == 70
            && effects.contrast == -70)
    {
        attrs.push_str(" customLum=\"1\"");
    }
    if (effects.gamma - ImageEffectsSpec::DEFAULT_GAMMA).abs() >= 1e-6 {
        let _ = write!(attrs, " gamma=\"{}\"", effects.gamma);
    }
    if effects.red_offset != 0 {
        let _ = write!(attrs, " red=\"{}\"", effects.red_offset);
    }
    if effects.green_offset != 0 {
        let _ = write!(attrs, " green=\"{}\"", effects.green_offset);
    }
    if effects.blue_offset != 0 {
        let _ = write!(attrs, " blue=\"{}\"", effects.blue_offset);
    }
    if !attrs.is_empty() {
        let _ = write!(
            out,
            "<a:extLst><a:ext uri=\"{ROCX_IMAGE_ADJUST_EXT_URI}\"><rocx:imageAdjust xmlns:rocx=\"{ROCX_EXT_NS}\"{attrs}/></a:ext></a:extLst>"
        );
    }
}

fn build_doc_pr_xml(
    img: &ClipImage,
    name_attr: &str,
    hlink_rid: Option<&str>,
) -> Result<String, CommandError> {
    let mut xml = format!("<wp:docPr id=\"1\" name=\"{name_attr}\"");
    if let Some(d) = img.alt_text.as_deref() {
        let _ = write!(xml, " descr=\"{}\"", escape_html_attr(d)?);
    }
    if let Some(t) = img.props.title.as_deref() {
        let _ = write!(xml, " title=\"{}\"", escape_html_attr(t)?);
    }
    if hlink_rid.is_none() && !img.props.decorative {
        xml.push_str("/>");
        return Ok(xml);
    }
    xml.push('>');
    if let Some(rid) = hlink_rid {
        let _ = write!(xml, "<a:hlinkClick xmlns:a=\"{A_NS}\" r:id=\"{rid}\"/>");
    }
    if img.props.decorative {
        let _ = write!(
            xml,
            "<a:extLst xmlns:a=\"{A_NS}\"><a:ext uri=\"{DECORATIVE_EXT_URI}\"><adec:decorative xmlns:adec=\"{ADEC_NS}\" val=\"1\"/></a:ext></a:extLst>"
        );
    }
    xml.push_str("</wp:docPr>");
    Ok(xml)
}

fn build_graphic_xml(img: &ClipImage, name_attr: &str, img_rid: &str) -> String {
    let mut blip_inner = String::new();
    let active_fx = img
        .props
        .effects
        .filter(|fx| !fx.is_identity() && fx.validate().is_ok());
    if let Some(fx) = &active_fx {
        write_blip_effects_xml(fx, &mut blip_inner);
    }
    if let Some(amt) = img.props.opacity_pct_1000
        && amt < OPACITY_SCALE_MAX
    {
        let _ = write!(blip_inner, "<a:alphaModFix amt=\"{amt}\"/>");
    }
    if let Some(fx) = &active_fx {
        write_blip_adjust_ext_xml(fx, &mut blip_inner);
    }
    let blip_xml = if blip_inner.is_empty() {
        format!("<a:blip r:embed=\"{img_rid}\"/>")
    } else {
        format!("<a:blip r:embed=\"{img_rid}\">{blip_inner}</a:blip>")
    };

    let src_rect_xml = match img.props.crop.and_then(validate_crop) {
        Some(c) => format!(
            "<a:srcRect l=\"{}\" t=\"{}\" r=\"{}\" b=\"{}\"/>",
            c.left, c.top, c.right, c.bottom
        ),
        None => String::new(),
    };

    let mut xfrm_attrs = String::new();
    if let Some(rot) = img.props.rotation_60k.filter(|&v| v != 0) {
        let _ = write!(xfrm_attrs, " rot=\"{rot}\"");
    }
    if img.props.flip_h {
        xfrm_attrs.push_str(" flipH=\"1\"");
    }
    if img.props.flip_v {
        xfrm_attrs.push_str(" flipV=\"1\"");
    }

    format!(
        "<a:graphic xmlns:a=\"{A_NS}\"><a:graphicData uri=\"{PIC_NS}\"><pic:pic xmlns:pic=\"{PIC_NS}\"><pic:nvPicPr><pic:cNvPr id=\"1\" name=\"{name_attr}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill>{blip_xml}{src_rect_xml}<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm{xfrm_attrs}><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>",
        img.width_emu, img.height_emu
    )
}

/// Serializes `img` as a `<w:r><w:drawing>...</w:drawing></w:r>` OOXML fragment preserving all properties.
pub(super) fn render_wml_drawing_image(
    img: &ClipImage,
    rels: &mut OoxmlExportRels,
    out: &mut String,
) -> Result<(), CommandError> {
    let img_rid = rels.alloc_image(img, out.len())?;
    let hlink_rid = match img
        .props
        .hyperlink
        .as_deref()
        .and_then(sanitize_hyperlink_url)
    {
        Some(safe) => Some(rels.alloc_hyperlink(&safe)?),
        None => None,
    };
    let name_attr = escape_html_attr(&img.name)?;
    let doc_pr_xml = build_doc_pr_xml(img, &name_attr, hlink_rid.as_deref())?;
    let graphic_xml = build_graphic_xml(img, &name_attr, &img_rid);
    let extent_xml = format!(
        "<wp:extent cx=\"{}\" cy=\"{}\"/>",
        img.width_emu, img.height_emu
    );

    let xml = if let Some(anchor) = &img.props.anchor {
        let behind = if anchor.behind_doc { "1" } else { "0" };
        let overlap = if anchor.allow_overlap { "1" } else { "0" };
        let pos_h = match anchor.position.horizontal {
            HorizontalPlacement::Align(a) => format!("<wp:align>{}</wp:align>", a.as_wml_str()),
            HorizontalPlacement::OffsetEmu(o) => format!("<wp:posOffset>{o}</wp:posOffset>"),
        };
        let pos_v = match anchor.position.vertical {
            VerticalPlacement::Align(a) => format!("<wp:align>{}</wp:align>", a.as_wml_str()),
            VerticalPlacement::OffsetEmu(o) => format!("<wp:posOffset>{o}</wp:posOffset>"),
        };
        let mut wrap_xml = String::new();
        write_wrap_xml(&anchor.wrap, &mut wrap_xml);
        format!(
            "<w:r><w:drawing><wp:anchor xmlns:wp=\"{WP_NS}\" distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\" simplePos=\"0\" relativeHeight=\"251658240\" behindDoc=\"{behind}\" locked=\"0\" layoutInCell=\"1\" allowOverlap=\"{overlap}\"><wp:simplePos x=\"0\" y=\"0\"/><wp:positionH relativeFrom=\"{}\">{pos_h}</wp:positionH><wp:positionV relativeFrom=\"{}\">{pos_v}</wp:positionV>{extent_xml}{wrap_xml}{doc_pr_xml}{graphic_xml}</wp:anchor></w:drawing></w:r>",
            anchor.position.relative_from_h.as_wml_str(),
            anchor.position.relative_from_v.as_wml_str()
        )
    } else {
        format!(
            "<w:r><w:drawing><wp:inline xmlns:wp=\"{WP_NS}\">{extent_xml}{doc_pr_xml}{graphic_xml}</wp:inline></w:drawing></w:r>"
        )
    };
    push_bounded_str(out, &xml)
}

// ---------- Paste post-insert ops ----------

/// Builds follow-up store ops restoring crop, transform, opacity, effects, and metadata on `drawing_id`.
pub(super) fn build_image_post_insert_ops(
    drawing_id: NodeId,
    props: &ClipImageProps,
) -> Vec<TreeDocOp> {
    let mut ops = Vec::new();
    if let Some(crop) = props.crop.and_then(validate_crop) {
        ops.push(TreeDocOp::CropDrawing { drawing_id, crop });
    }
    if props.rotation_60k.is_some_and(|v| v != 0) || props.flip_h || props.flip_v {
        ops.push(TreeDocOp::TransformDrawing {
            drawing_id,
            rotation_60k: props.rotation_60k.filter(|&v| v != 0),
            flip_h: props.flip_h.then_some(true),
            flip_v: props.flip_v.then_some(true),
        });
    }
    if let Some(amt) = props.opacity_pct_1000
        && amt < OPACITY_SCALE_MAX
    {
        ops.push(TreeDocOp::SetDrawingOpacity {
            drawing_id,
            opacity_pct_1000: amt.clamp(0, OPACITY_SCALE_MAX),
        });
    }
    if let Some(fx) = props.effects
        && !fx.is_identity()
        && fx.validate().is_ok()
    {
        ops.push(TreeDocOp::SetDrawingEffects {
            drawing_id,
            effects: fx,
        });
    }
    let safe_hyperlink = props.hyperlink.as_deref().and_then(sanitize_hyperlink_url);
    if props.title.is_some() || safe_hyperlink.is_some() || props.decorative {
        ops.push(TreeDocOp::SetDrawingMetadata {
            drawing_id,
            name: None,
            alt_text: None,
            title: props.title.clone().map(Some),
            hyperlink: safe_hyperlink.map(Some),
            decorative: props.decorative.then_some(true),
        });
    }
    ops
}
