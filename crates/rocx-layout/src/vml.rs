#![forbid(unsafe_code)]

//! Legacy VML (ECMA-376 Part 4) `<w:pict>` layout resolution:
//! `v:shape`, `v:rect`, `v:roundrect`, `v:oval`, `v:line`, `v:polyline`, `v:arc`, `v:curve`,
//! nested `v:group`, body-level `v:textpath` WordArt, bounded `path` + `v:formulas`,
//! `v:shapetype` inheritance, CSS `rotation`/`flip`, `v:fill`, and `v:stroke` with arrowheads.

use std::collections::BTreeMap;
use std::sync::Arc;

use kurbo::{Affine, Arc as KurboArc, BezPath, Point, Rect};
use rocx_contracts::{NodeId, PartId, ShapeStrokeDash};
use rocx_fonts::{
    FontFallbackSpec, FontKey, GlyphSynthesis, ShapingOptions, TextMeasurer, VerticalLayoutMode,
    VerticalRunOrientation,
};
use rocx_store::{OoxmlElement, OoxmlNode, OoxmlPackage};
use unicode_script::Script;

use crate::cascade::{UnderlineStyle, VerticalAlign};
use crate::drawing::{
    CardTextRunSpec, CompositeTextboxOutput, CropRectFraction, DrawingResolveOptions,
    ShapeAppearance, TextboxVAlign, VmlResolvedShape, apply_arrowheads_with_specs, attr_str,
    build_card_positioned_run, build_style_extras_if_needed, find_child_local,
    merge_subpath_elements, parse_vml_anchors_with_fallback, parse_vml_textbox,
    parse_vml_wrap_kind, resolve_rel_target, resolve_vml_imagedata,
};
use crate::header_footer::{any_rel_attr, parse_css_length_pt, parse_css_props};
use crate::limits::{MAX_DRAWING_EXTENT_PT, MAX_SHAPE_POINTS};
use crate::model::{
    BlockBox, DrawingBox, GlyphPositionSlot, GradientStop, LineBox, ParagraphBox, PositionedRun,
    PositionedRunExtras, PositionedRunKind, ShapeFill,
};
use crate::section::parse_vml_color;
use crate::shape_geom::{
    LineEndArrowSpec, ShapePathFillMode, ShapeSubpath, apply_shape_rect_transform,
    build_preset_bez_path_with_guides,
};
use crate::smartart::DiagramShapeBox;
use crate::text_effects::{
    EffectRectAlign, LegacyTextEffects, TextEffectsSpec, TextFillEffect, TextOutlineCap,
    TextOutlineCompound, TextOutlineDash, TextOutlineEffect, TextOutlineFill, TextOutlineJoin,
    TextShadowEffect, TextWarpPreset, TextWarpSpec,
};
use crate::theme::RgbColor;

pub(crate) const MAX_VML_GROUP_DEPTH: usize = 16;
pub(crate) const MAX_VML_GROUP_CHILDREN: usize = 512;
pub(crate) const MAX_VML_PATH_COMMANDS: usize = 4_096;
pub(crate) const MAX_VML_POINTS: usize = MAX_SHAPE_POINTS;
pub(crate) const MAX_VML_FORMULAS: usize = 128;
const MAX_VML_SHAPETYPE_SCAN_NODES: usize = 16_384;
const MAX_VML_SHAPETYPES: usize = 128;

fn attr_ci<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    attr_str(el, local).or_else(|| {
        el.attributes
            .iter()
            .find(|a| a.local_name.eq_ignore_ascii_case(local))
            .map(|a| a.value.as_ref())
    })
}

fn is_vml_false(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("f" | "false" | "0")
    )
}

fn is_vml_true(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("t" | "true" | "1" | "on")
    )
}

fn is_header_footer_part(part_id: &PartId) -> bool {
    let s = part_id.as_str();
    s.contains("/header") || s.contains("/footer")
}

fn find_primary_vml_element(pict: &OoxmlElement) -> Option<&OoxmlElement> {
    pict.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|el| is_vml_drawable_tag(el.local_name.as_ref()))
        .map(AsRef::as_ref)
}

fn is_vml_drawable_tag(tag: &str) -> bool {
    matches!(
        tag,
        "shape" | "rect" | "roundrect" | "oval" | "line" | "polyline" | "arc" | "curve" | "group"
    )
}

fn is_vml_watermark_shape(
    shape: &OoxmlElement,
    props: &BTreeMap<String, String>,
    part_id: &PartId,
    inherited: &ResolvedVmlElements<'_>,
) -> bool {
    if attr_str(shape, "id").is_some_and(|id| {
        let low = id.to_ascii_lowercase();
        low.contains("watermark") || low.contains("powerpluswatermark")
    }) {
        return true;
    }
    if !is_header_footer_part(part_id) {
        return false;
    }
    if inherited.textpath.is_some() {
        return true;
    }
    let is_abs_back = props
        .get("position")
        .is_some_and(|p| p.eq_ignore_ascii_case("absolute"))
        && props
            .get("z-index")
            .and_then(|z| z.trim().parse::<i64>().ok())
            .is_some_and(|z| z < 0);
    is_abs_back
        && crate::drawing::find_descendant_named(shape, "imagedata").is_some()
        && crate::drawing::find_descendant_named(shape, "textbox").is_none()
}

struct VmlShapetypeCatalog<'a> {
    by_id: BTreeMap<String, &'a OoxmlElement>,
    part_scanned: bool,
}

impl<'a> VmlShapetypeCatalog<'a> {
    fn from_root(root: &'a OoxmlElement) -> Self {
        let mut cat = Self {
            by_id: BTreeMap::new(),
            part_scanned: false,
        };
        cat.collect_subtree(root, 0);
        cat
    }

    fn collect_subtree(&mut self, el: &'a OoxmlElement, depth: usize) {
        if depth > MAX_VML_GROUP_DEPTH || self.by_id.len() >= MAX_VML_SHAPETYPES {
            return;
        }
        for child in &el.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if ce.local_name.as_ref() == "shapetype" {
                if let Some(id) = attr_str(ce, "id") {
                    self.by_id.insert(id.trim().to_owned(), ce.as_ref());
                }
            } else if ce.local_name.as_ref() == "group" {
                self.collect_subtree(ce, depth + 1);
            }
        }
    }

    fn resolve(
        &mut self,
        type_ref: &str,
        pkg: Option<&'a OoxmlPackage>,
        part_id: &PartId,
    ) -> Option<&'a OoxmlElement> {
        let key = type_ref.trim().trim_start_matches('#');
        if key.is_empty() {
            return None;
        }
        if let Some(st) = self.find_in_map(key) {
            return Some(st);
        }
        if !self.part_scanned
            && let Some(part) = pkg.and_then(|p| p.part(part_id))
        {
            self.part_scanned = true;
            self.scan_part_root(&part.root);
            return self.find_in_map(key);
        }
        None
    }

    fn find_in_map(&self, key: &str) -> Option<&'a OoxmlElement> {
        self.by_id.get(key).copied().or_else(|| {
            self.by_id
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| *v)
        })
    }

    fn scan_part_root(&mut self, root: &'a OoxmlElement) {
        let mut stack = vec![root];
        let mut visited = 0_usize;
        while let Some(el) = stack.pop() {
            visited += 1;
            if visited > MAX_VML_SHAPETYPE_SCAN_NODES || self.by_id.len() >= MAX_VML_SHAPETYPES {
                break;
            }
            if el.local_name.as_ref() == "shapetype"
                && let Some(id) = attr_str(el, "id")
            {
                self.by_id
                    .entry(id.trim().to_owned())
                    .or_insert(el);
            }
            for ch in el.children.iter().rev() {
                if let OoxmlNode::Element(ce) = ch {
                    stack.push(ce);
                }
            }
        }
    }
}

struct ResolvedVmlElements<'a> {
    shapetype: Option<&'a OoxmlElement>,
    fill: Option<&'a OoxmlElement>,
    fallback_fill: Option<&'a OoxmlElement>,
    stroke: Option<&'a OoxmlElement>,
    fallback_stroke: Option<&'a OoxmlElement>,
    textpath: Option<&'a OoxmlElement>,
    fallback_textpath: Option<&'a OoxmlElement>,
    path_el: Option<&'a OoxmlElement>,
    fallback_path_el: Option<&'a OoxmlElement>,
    formulas: Option<&'a OoxmlElement>,
    shadow: Option<&'a OoxmlElement>,
}

impl<'a> ResolvedVmlElements<'a> {
    fn new(shape: &'a OoxmlElement, shapetype: Option<&'a OoxmlElement>) -> Self {
        let shape_fill = find_child_local(shape, "fill");
        let st_fill = shapetype.and_then(|s| find_child_local(s, "fill"));
        let shape_stroke = find_child_local(shape, "stroke");
        let st_stroke = shapetype.and_then(|s| find_child_local(s, "stroke"));
        let shape_tp = find_child_local(shape, "textpath");
        let st_tp = shapetype.and_then(|s| find_child_local(s, "textpath"));
        let shape_path = find_child_local(shape, "path");
        let st_path = shapetype.and_then(|s| find_child_local(s, "path"));
        let formulas = find_child_local(shape, "formulas")
            .or_else(|| shapetype.and_then(|s| find_child_local(s, "formulas")));
        let shadow = find_child_local(shape, "shadow")
            .or_else(|| shapetype.and_then(|s| find_child_local(s, "shadow")));
        Self {
            shapetype,
            fill: shape_fill.or(st_fill),
            fallback_fill: if shape_fill.is_some() { st_fill } else { None },
            stroke: shape_stroke.or(st_stroke),
            fallback_stroke: if shape_stroke.is_some() { st_stroke } else { None },
            textpath: shape_tp.or(st_tp),
            fallback_textpath: if shape_tp.is_some() { st_tp } else { None },
            path_el: shape_path.or(st_path),
            fallback_path_el: if shape_path.is_some() { st_path } else { None },
            formulas,
            shadow,
        }
    }

    fn attr(&self, shape: &'a OoxmlElement, name: &str) -> Option<&'a str> {
        attr_ci(shape, name).or_else(|| self.shapetype.and_then(|s| attr_ci(s, name)))
    }

    fn fill_attr(&self, name: &str) -> Option<&'a str> {
        self.fill
            .and_then(|e| attr_ci(e, name))
            .or_else(|| self.fallback_fill.and_then(|e| attr_ci(e, name)))
    }

    fn stroke_attr(&self, name: &str) -> Option<&'a str> {
        self.stroke
            .and_then(|e| attr_ci(e, name))
            .or_else(|| self.fallback_stroke.and_then(|e| attr_ci(e, name)))
    }

    fn textpath_attr(&self, name: &str) -> Option<&'a str> {
        self.textpath
            .and_then(|e| attr_ci(e, name))
            .or_else(|| self.fallback_textpath.and_then(|e| attr_ci(e, name)))
    }

    fn path_string(&self, shape: &'a OoxmlElement) -> Option<&'a str> {
        attr_str(shape, "path")
            .or_else(|| self.path_el.and_then(|p| attr_str(p, "v")))
            .or_else(|| self.shapetype.and_then(|s| attr_str(s, "path")))
            .or_else(|| self.fallback_path_el.and_then(|p| attr_str(p, "v")))
    }

    fn merged_style_props(&self, shape: &OoxmlElement) -> BTreeMap<String, String> {
        let mut props = self
            .shapetype
            .and_then(|s| attr_str(s, "style"))
            .map(parse_css_props)
            .unwrap_or_default();
        if let Some(css) = attr_str(shape, "style") {
            for (k, v) in parse_css_props(css) {
                props.insert(k, v);
            }
        }
        props
    }
}

pub(crate) fn parse_vml_color_attr(raw: &str) -> Option<RgbColor> {
    let base = raw.split('[').next().unwrap_or(raw).trim();
    if base.is_empty() || base.eq_ignore_ascii_case("none") || base.eq_ignore_ascii_case("auto") {
        return None;
    }
    parse_vml_color(base)
}

fn parse_vml_opacity_val(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if let Some(pct) = s.strip_suffix('%') {
        fast_float2::parse::<f32, _>(pct.trim())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else if let Some(fixed) = s.strip_suffix('f').or_else(|| s.strip_suffix('F')) {
        fast_float2::parse::<f32, _>(fixed.trim())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v / 65_536.0).clamp(0.0, 1.0))
    } else {
        fast_float2::parse::<f32, _>(s)
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0))
    }
}

fn parse_vml_frac(raw: &str) -> Option<f64> {
    let t = raw.trim();
    if let Some(pct) = t.strip_suffix('%') {
        fast_float2::parse::<f64, _>(pct.trim())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v / 100.0)
    } else if let Some(fixed) = t.strip_suffix('f').or_else(|| t.strip_suffix('F')) {
        fast_float2::parse::<f64, _>(fixed.trim())
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v / 65_536.0)
    } else {
        fast_float2::parse::<f64, _>(t)
            .ok()
            .filter(|v| v.is_finite())
    }
}

fn parse_vml_rotation_and_flip(props: &BTreeMap<String, String>) -> (f64, bool, bool) {
    let rot = props
        .get("rotation")
        .and_then(|v| {
            let trimmed = v.trim().trim_end_matches("deg").trim();
            fast_float2::parse::<f64, _>(trimmed)
                .ok()
                .filter(|n| n.is_finite())
        })
        .map_or(0.0, |deg| ((deg % 360.0) + 360.0) % 360.0);
    let flip_raw = props
        .get("flip")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let flip_h = flip_raw.contains('x');
    let flip_v = flip_raw.contains('y');
    (rot, flip_h, flip_v)
}

fn parse_coord_pair(raw: &str) -> Option<(f64, f64)> {
    let mut parts = raw
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty());
    let x = fast_float2::parse::<f64, _>(parts.next()?).ok()?;
    let y = fast_float2::parse::<f64, _>(parts.next()?).ok()?;
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

fn parse_vml_coord_space(
    shape: &OoxmlElement,
    st: Option<&OoxmlElement>,
) -> Option<((f64, f64), (f64, f64))> {
    let origin = attr_ci(shape, "coordorigin")
        .or_else(|| st.and_then(|s| attr_ci(s, "coordorigin")))
        .and_then(parse_coord_pair)
        .unwrap_or((0.0, 0.0));
    let size = attr_ci(shape, "coordsize")
        .or_else(|| st.and_then(|s| attr_ci(s, "coordsize")))
        .and_then(parse_coord_pair)
        .unwrap_or((21_600.0, 21_600.0));
    if !size.0.is_finite()
        || !size.1.is_finite()
        || size.0.abs() < 1e-6
        || size.1.abs() < 1e-6
    {
        return None;
    }
    Some((origin, size))
}

fn token_has_css_unit(tok: &str) -> bool {
    let low = tok.trim().to_ascii_lowercase();
    low.ends_with("pt")
        || low.ends_with("in")
        || low.ends_with("cm")
        || low.ends_with("mm")
        || low.ends_with("px")
}

fn parse_len_in_unit_space(raw: &str, unit_to_pt: f64) -> Option<f64> {
    let t = raw.trim();
    if token_has_css_unit(t) {
        let pt = parse_css_length_pt(t)?;
        (unit_to_pt.abs() > 1e-9).then_some(pt / unit_to_pt)
    } else {
        fast_float2::parse::<f64, _>(t)
            .ok()
            .filter(|v| v.is_finite())
    }
}

fn parse_pair_in_space(raw: &str, ux_to_pt: f64, uy_to_pt: f64, in_group: bool) -> (f64, f64) {
    let mut parts = raw
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty());
    let parse_axis = |tok: Option<&str>, u: f64| -> f64 {
        let Some(t) = tok else {
            return 0.0;
        };
        if in_group {
            parse_len_in_unit_space(t, u).unwrap_or(0.0)
        } else {
            parse_css_length_pt(t).unwrap_or(0.0)
        }
    };
    let x = parse_axis(parts.next(), ux_to_pt);
    let y = parse_axis(parts.next(), uy_to_pt);
    (x, y)
}

fn resolve_vml_fill(
    shape: &OoxmlElement,
    inh: &ResolvedVmlElements<'_>,
    default_filled: bool,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
) -> (Option<RgbColor>, f32, Option<Box<ShapeFill>>) {
    let explicit_off = is_vml_false(attr_ci(shape, "filled"))
        || is_vml_false(inh.fill_attr("on"))
        || (attr_ci(shape, "filled").is_none()
            && inh.shapetype.is_some_and(|s| is_vml_false(attr_ci(s, "filled"))));
    if explicit_off {
        return (None, 1.0, None);
    }

    let raw_color = inh.fill_attr("color").or_else(|| inh.attr(shape, "fillcolor"));
    let fill_color = raw_color.and_then(parse_vml_color_attr).or_else(|| {
        if default_filled && raw_color.is_none() {
            Some(RgbColor::new(0xFF, 0xFF, 0xFF))
        } else {
            None
        }
    });
    let alpha1 = inh
        .fill_attr("opacity")
        .and_then(parse_vml_opacity_val)
        .unwrap_or(1.0);
    let alpha2 = inh
        .fill_attr("opacity2")
        .and_then(parse_vml_opacity_val)
        .unwrap_or(alpha1);

    let ftype = inh
        .fill_attr("type")
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "solid".to_owned());

    if ftype == "solid" {
        return (fill_color, alpha1, None);
    }

    let c1 = fill_color.unwrap_or(RgbColor::new(0xFF, 0xFF, 0xFF));
    let c2 = inh
        .fill_attr("color2")
        .and_then(parse_vml_color_attr)
        .unwrap_or(RgbColor::new(0xFF, 0xFF, 0xFF));

    let rel_id = inh
        .fill
        .and_then(any_rel_attr)
        .or_else(|| inh.fallback_fill.and_then(any_rel_attr))
        .filter(|id| pkg.is_none_or(|p| resolve_rel_target(p, part_id, id).is_some()))
        .map(Arc::<str>::from);

    let shape_fill = match ftype.as_str() {
        "gradient" => {
            let vml_angle = inh
                .fill_attr("angle")
                .and_then(|s| fast_float2::parse::<f64, _>(s.trim()).ok())
                .filter(|v| v.is_finite())
                .unwrap_or(0.0);
            let focus = inh
                .fill_attr("focus")
                .and_then(parse_vml_frac)
                .map_or(0.0, |v| v.clamp(-1.0, 1.0));
            let stops = build_vml_gradient_stops(inh, c1, c2, alpha1, alpha2, focus, false);
            Some(Box::new(ShapeFill::LinearGradient {
                angle_deg: vml_angle + 90.0,
                stops: Arc::from(stops),
            }))
        }
        "gradientradial" => {
            let focus = inh
                .fill_attr("focus")
                .and_then(parse_vml_frac)
                .map_or(0.0, |v| v.clamp(-1.0, 1.0));
            let (cx, cy) = inh
                .fill_attr("focusposition")
                .and_then(parse_vml_focus_pos)
                .unwrap_or((0.0, 0.0));
            let stops = build_vml_gradient_stops(inh, c1, c2, alpha1, alpha2, focus, true);
            Some(Box::new(ShapeFill::RadialGradient {
                center_x: cx,
                center_y: cy,
                stops: Arc::from(stops),
            }))
        }
        "pattern" => rel_id.map(|id| {
            Box::new(ShapeFill::VmlPatternImage {
                part_id: part_id.clone(),
                rel_id: id,
                fg_color: c1,
                fg_alpha: alpha1,
                bg_color: c2,
                bg_alpha: alpha2,
            })
        }),
        "tile" => rel_id.map(|id| {
            Box::new(ShapeFill::Blip {
                part_id: part_id.clone(),
                rel_id: id,
                stretch_fill_rect: None,
                crop: CropRectFraction::default(),
                opacity: alpha1,
                tile: true,
            })
        }),
        "frame" => rel_id.map(|id| {
            Box::new(ShapeFill::Blip {
                part_id: part_id.clone(),
                rel_id: id,
                stretch_fill_rect: None,
                crop: CropRectFraction::default(),
                opacity: alpha1,
                tile: false,
            })
        }),
        _ => None,
    };
    (fill_color, alpha1, shape_fill)
}

fn parse_vml_focus_pos(raw: &str) -> Option<(f64, f64)> {
    let (a, b) = raw.trim().split_once(',')?;
    let x = parse_vml_frac(a)?.clamp(0.0, 1.0);
    let y = parse_vml_frac(b)?.clamp(0.0, 1.0);
    Some((x, y))
}

fn build_vml_gradient_stops(
    inh: &ResolvedVmlElements<'_>,
    c1: RgbColor,
    c2: RgbColor,
    a1: f32,
    a2: f32,
    focus: f64,
    is_radial: bool,
) -> Vec<GradientStop> {
    if let Some(raw_colors) = inh.fill_attr("colors") {
        let mut stops = Vec::new();
        for entry in raw_colors.split(';').take(64) {
            let entry = entry.trim();
            if entry.is_empty() {
                continue;
            }
            let Some((pos_raw, col_raw)) = entry.split_once(char::is_whitespace) else {
                continue;
            };
            let Some(pos) = parse_vml_frac(pos_raw).map(|v| v.clamp(0.0, 1.0)) else {
                continue;
            };
            if let Some(color) = parse_vml_color_attr(col_raw) {
                let alpha = a1 + (a2 - a1) * (pos as f32);
                stops.push(GradientStop { pos, color, alpha });
            }
        }
        if stops.len() >= 2 {
            if is_radial && focus >= 0.99 {
                for st in &mut stops {
                    st.pos = 1.0 - st.pos;
                }
            }
            stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
            return stops;
        }
    }
    if !is_radial && (focus.abs() - 0.5).abs() < 0.05 {
        let (outer_c, outer_a, mid_c, mid_a) = if focus < 0.0 {
            (c2, a2, c1, a1)
        } else {
            (c1, a1, c2, a2)
        };
        return vec![
            GradientStop {
                pos: 0.0,
                color: outer_c,
                alpha: outer_a,
            },
            GradientStop {
                pos: 0.5,
                color: mid_c,
                alpha: mid_a,
            },
            GradientStop {
                pos: 1.0,
                color: outer_c,
                alpha: outer_a,
            },
        ];
    }
    if focus >= 0.99 {
        vec![
            GradientStop {
                pos: 0.0,
                color: c2,
                alpha: a2,
            },
            GradientStop {
                pos: 1.0,
                color: c1,
                alpha: a1,
            },
        ]
    } else {
        vec![
            GradientStop {
                pos: 0.0,
                color: c1,
                alpha: a1,
            },
            GradientStop {
                pos: 1.0,
                color: c2,
                alpha: a2,
            },
        ]
    }
}

struct VmlDashSpec {
    shape_dash: ShapeStrokeDash,
    outline_dash: Option<TextOutlineDash>,
    custom_dash: Option<(Vec<f32>, f32)>,
}

fn map_vml_dashstyle(raw: &str, stroke_width_pt: f64) -> VmlDashSpec {
    let low = raw.trim().to_ascii_lowercase();
    let (shape_dash, outline_dash) = match low.as_str() {
        "solid" | "" => (ShapeStrokeDash::Solid, None),
        "shortdash" => (ShapeStrokeDash::Dash, Some(TextOutlineDash::SysDash)),
        "shortdot" => (ShapeStrokeDash::Dot, Some(TextOutlineDash::SysDot)),
        "shortdashdot" => (ShapeStrokeDash::DashDot, Some(TextOutlineDash::SysDashDot)),
        "shortdashdotdot" => (
            ShapeStrokeDash::DashDot,
            Some(TextOutlineDash::SysDashDotDot),
        ),
        "dot" => (ShapeStrokeDash::Dot, Some(TextOutlineDash::Dot)),
        "dash" => (ShapeStrokeDash::Dash, Some(TextOutlineDash::Dash)),
        "longdash" => (ShapeStrokeDash::Dash, Some(TextOutlineDash::LgDash)),
        "dashdot" => (ShapeStrokeDash::DashDot, Some(TextOutlineDash::DashDot)),
        "longdashdot" => (ShapeStrokeDash::DashDot, Some(TextOutlineDash::LgDashDot)),
        "longdashdotdot" => (
            ShapeStrokeDash::DashDot,
            Some(TextOutlineDash::LgDashDotDot),
        ),
        _ => {
            let w = (stroke_width_pt as f32).max(0.5);
            let nums: Vec<f32> = low
                .split(|c: char| c.is_ascii_whitespace() || c == ',')
                .filter(|s| !s.is_empty())
                .take(16)
                .filter_map(|s| fast_float2::parse::<f32, _>(s).ok())
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|v| (v * w).clamp(0.25, 200.0))
                .collect();
            return if nums.len() >= 2 {
                VmlDashSpec {
                    shape_dash: ShapeStrokeDash::Dash,
                    outline_dash: None,
                    custom_dash: Some((nums, 0.0)),
                }
            } else {
                VmlDashSpec {
                    shape_dash: ShapeStrokeDash::Solid,
                    outline_dash: None,
                    custom_dash: None,
                }
            };
        }
    };
    VmlDashSpec {
        shape_dash,
        outline_dash,
        custom_dash: None,
    }
}

fn map_vml_arrow_kind(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "none" | "" => None,
        "block" => Some("triangle"),
        "classic" => Some("stealth"),
        "diamond" => Some("diamond"),
        "oval" => Some("oval"),
        "open" => Some("open"),
        _ => None,
    }
}

fn map_vml_arrow_mult(raw: Option<&str>, is_len: bool) -> f64 {
    let key = raw.map(|s| s.trim().to_ascii_lowercase());
    match (is_len, key.as_deref()) {
        (false, Some("narrow")) | (true, Some("short")) => 2.5,
        (false, Some("wide")) | (true, Some("long")) => 5.0,
        _ => 3.5,
    }
}

fn parse_vml_arrows<'a>(
    inh: &'a ResolvedVmlElements<'a>,
) -> (Option<LineEndArrowSpec<'a>>, Option<LineEndArrowSpec<'a>>) {
    let head = inh
        .stroke_attr("startarrow")
        .and_then(map_vml_arrow_kind)
        .map(|kind| LineEndArrowSpec {
            kind,
            width_mult: map_vml_arrow_mult(inh.stroke_attr("startarrowwidth"), false),
            len_mult: map_vml_arrow_mult(inh.stroke_attr("startarrowlength"), true),
        });
    let tail = inh
        .stroke_attr("endarrow")
        .and_then(map_vml_arrow_kind)
        .map(|kind| LineEndArrowSpec {
            kind,
            width_mult: map_vml_arrow_mult(inh.stroke_attr("endarrowwidth"), false),
            len_mult: map_vml_arrow_mult(inh.stroke_attr("endarrowlength"), true),
        });
    (head, tail)
}

fn resolve_vml_stroke<'a>(
    shape: &'a OoxmlElement,
    inh: &'a ResolvedVmlElements<'a>,
    default_stroked: bool,
) -> ShapeAppearance<'a> {
    let mut app = ShapeAppearance::default();
    let explicit_off = is_vml_false(attr_ci(shape, "stroked"))
        || is_vml_false(inh.stroke_attr("on"))
        || (attr_ci(shape, "stroked").is_none()
            && inh.shapetype.is_some_and(|s| is_vml_false(attr_ci(s, "stroked"))));
    if explicit_off {
        return app;
    }

    let raw_sc = inh
        .stroke_attr("color")
        .or_else(|| inh.attr(shape, "strokecolor"));
    let has_stroke_hint = raw_sc.is_some()
        || inh.attr(shape, "strokeweight").is_some()
        || inh.stroke_attr("weight").is_some()
        || inh.stroke_attr("dashstyle").is_some()
        || inh.stroke_attr("linestyle").is_some()
        || inh.stroke_attr("startarrow").is_some()
        || inh.stroke_attr("endarrow").is_some()
        || is_vml_true(attr_ci(shape, "stroked"))
        || is_vml_true(inh.stroke_attr("on"));

    let stroke_color = match raw_sc {
        Some(raw) => parse_vml_color_attr(raw),
        None if default_stroked || has_stroke_hint => Some(RgbColor::new(0, 0, 0)),
        None => None,
    };
    let Some(sc) = stroke_color else {
        return app;
    };

    let weight = inh
        .stroke_attr("weight")
        .or_else(|| inh.attr(shape, "strokeweight"))
        .and_then(parse_css_length_pt)
        .unwrap_or(0.75)
        .clamp(0.1, 24.0);
    let stroke_alpha = inh
        .stroke_attr("opacity")
        .and_then(parse_vml_opacity_val)
        .unwrap_or(1.0);
    let dash = inh
        .stroke_attr("dashstyle")
        .map_or(
            VmlDashSpec {
                shape_dash: ShapeStrokeDash::Solid,
                outline_dash: None,
                custom_dash: None,
            },
            |d| map_vml_dashstyle(d, weight),
        );
    let stroke_compound = match inh
        .stroke_attr("linestyle")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("thinthin") => TextOutlineCompound::Double,
        Some("thickthin") => TextOutlineCompound::ThickThin,
        Some("thinthick") => TextOutlineCompound::ThinThick,
        Some("triple") => TextOutlineCompound::Triple,
        _ => TextOutlineCompound::Single,
    };
    let stroke_cap = match inh
        .stroke_attr("endcap")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("round") => TextOutlineCap::Round,
        Some("square") => TextOutlineCap::Square,
        _ => TextOutlineCap::Butt,
    };
    let miter_limit = inh
        .stroke_attr("miterlimit")
        .and_then(|s| fast_float2::parse::<f32, _>(s.trim()).ok())
        .filter(|v| v.is_finite() && *v >= 1.0)
        .unwrap_or(8.0)
        .clamp(1.0, 20.0);
    let stroke_join = match inh
        .stroke_attr("joinstyle")
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("round") => TextOutlineJoin::Round,
        Some("bevel") => TextOutlineJoin::Bevel,
        Some("miter") => TextOutlineJoin::Miter { limit: miter_limit },
        _ => TextOutlineJoin::default(),
    };

    app.stroke_color = Some(sc);
    app.stroke_alpha = stroke_alpha;
    app.stroke_width_pt = weight;
    app.stroke_dash = dash.shape_dash;
    app.stroke_prst_dash = dash.outline_dash;
    app.stroke_custom_dash = dash.custom_dash;
    app.stroke_cap = stroke_cap;
    app.stroke_join = stroke_join;
    app.stroke_compound = stroke_compound;
    app
}

fn parse_vml_adj_list(shape: &OoxmlElement, st: Option<&OoxmlElement>) -> Vec<f64> {
    let mut adj = vec![0.0_f64; 10];
    let fill_from = |raw: &str, dst: &mut Vec<f64>| {
        for (i, part) in raw.split(',').take(10).enumerate() {
            let t = part.trim();
            if !t.is_empty()
                && let Ok(v) = fast_float2::parse::<f64, _>(t)
                && v.is_finite()
            {
                dst[i] = v;
            }
        }
    };
    if let Some(st_adj) = st.and_then(|s| attr_ci(s, "adj")) {
        fill_from(st_adj, &mut adj);
    }
    if let Some(sh_adj) = attr_ci(shape, "adj") {
        fill_from(sh_adj, &mut adj);
    }
    adj
}

struct VmlFormulaEnv {
    adj: Vec<f64>,
    vars: Vec<f64>,
    width: f64,
    height: f64,
    xcenter: f64,
    ycenter: f64,
    pixel_w: f64,
    pixel_h: f64,
    pixel_lw: f64,
    line_drawn: f64,
}

impl VmlFormulaEnv {
    fn build(
        adj: Vec<f64>,
        formulas_el: Option<&OoxmlElement>,
        coord_size: (f64, f64),
        coord_origin: (f64, f64),
        width_pt: f64,
        height_pt: f64,
        stroke_width_pt: f64,
    ) -> Self {
        let mut env = Self {
            adj,
            vars: Vec::new(),
            width: coord_size.0,
            height: coord_size.1,
            xcenter: coord_origin.0 + coord_size.0 * 0.5,
            ycenter: coord_origin.1 + coord_size.1 * 0.5,
            pixel_w: (width_pt * 96.0 / 72.0).max(1.0),
            pixel_h: (height_pt * 96.0 / 72.0).max(1.0),
            pixel_lw: (stroke_width_pt * 96.0 / 72.0).max(0.0),
            line_drawn: if stroke_width_pt > 0.0 { 1.0 } else { 0.0 },
        };
        if let Some(fel) = formulas_el {
            for ch in &fel.children {
                if env.vars.len() >= MAX_VML_FORMULAS {
                    break;
                }
                let Some(f_node) = ch.as_element() else {
                    continue;
                };
                if f_node.local_name.as_ref() != "f" {
                    continue;
                }
                let val = attr_str(f_node, "eqn")
                    .map_or(0.0, |eqn| env.eval_eqn(eqn));
                env.vars.push(if val.is_finite() { val } else { 0.0 });
            }
        }
        env
    }

    fn resolve_tok(&self, raw: &str) -> f64 {
        let t = raw.trim();
        if let Some(rest) = t.strip_prefix("@#") {
            return rest
                .parse::<usize>()
                .ok()
                .and_then(|i| self.adj.get(i).copied())
                .unwrap_or(0.0);
        }
        if let Some(rest) = t.strip_prefix('@') {
            return rest
                .parse::<usize>()
                .ok()
                .and_then(|i| self.vars.get(i).copied())
                .unwrap_or(0.0);
        }
        if let Some(rest) = t.strip_prefix('#') {
            return rest
                .parse::<usize>()
                .ok()
                .and_then(|i| self.adj.get(i).copied())
                .unwrap_or(0.0);
        }
        match t {
            "width" => self.width,
            "height" => self.height,
            "xcenter" => self.xcenter,
            "ycenter" => self.ycenter,
            "pixelWidth" => self.pixel_w,
            "pixelHeight" => self.pixel_h,
            "pixelLineWidth" => self.pixel_lw,
            "lineDrawn" => self.line_drawn,
            _ => fast_float2::parse::<f64, _>(t)
                .ok()
                .filter(|v| v.is_finite())
                .unwrap_or(0.0),
        }
    }

    fn eval_eqn(&self, eqn: &str) -> f64 {
        let mut parts = eqn.split_whitespace();
        let Some(op) = parts.next() else {
            return 0.0;
        };
        let a = parts.next().map_or(0.0, |t| self.resolve_tok(t));
        let b = parts.next().map_or(0.0, |t| self.resolve_tok(t));
        let c = parts.next().map_or(0.0, |t| self.resolve_tok(t));
        match op {
            "val" => a,
            "sum" => a + b - c,
            "prod" => {
                if c.abs() < 1e-12 {
                    0.0
                } else {
                    (a * b) / c
                }
            }
            "mid" => (a + b) * 0.5,
            "abs" => a.abs(),
            "min" => a.min(b),
            "max" => a.max(b),
            "if" => {
                if a > 0.0 {
                    b
                } else {
                    c
                }
            }
            "mod" => (a * a + b * b + c * c).sqrt(),
            "atan2" => b.atan2(a).to_degrees() * 65_536.0,
            "sin" => a * (b / 65_536.0).to_radians().sin(),
            "cos" => a * (b / 65_536.0).to_radians().cos(),
            "tan" => {
                let res = a * (b / 65_536.0).to_radians().tan();
                if res.is_finite() { res } else { 0.0 }
            }
            "sinatan2" => a * c.atan2(b).sin(),
            "cosatan2" => a * c.atan2(b).cos(),
            "sqrt" => {
                if a > 0.0 {
                    a.sqrt()
                } else {
                    0.0
                }
            }
            "sumangle" => a + (b - c) * 65_536.0,
            "ellipse" => {
                if b.abs() < 1e-12 {
                    0.0
                } else {
                    c * (1.0 - (a / b).powi(2)).max(0.0).sqrt()
                }
            }
            _ => 0.0,
        }
    }
}

struct VmlPathParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    env: &'a VmlFormulaEnv,
    ox: f64,
    oy: f64,
    sx: f64,
    sy: f64,
    w: f64,
    h: f64,
    subpaths: Vec<ShapeSubpath>,
    cur_path: BezPath,
    cur_fill_mode: ShapePathFillMode,
    cur_stroke: bool,
    cur_pt: Point,
    sub_start: Point,
    has_cur: bool,
    cmd_count: usize,
    pt_count: usize,
}

impl<'a> VmlPathParser<'a> {
    fn new(
        path_str: &'a str,
        env: &'a VmlFormulaEnv,
        coord_origin: (f64, f64),
        coord_size: (f64, f64),
        rect: Rect,
    ) -> Self {
        Self {
            bytes: path_str.as_bytes(),
            pos: 0,
            env,
            ox: coord_origin.0,
            oy: coord_origin.1,
            sx: coord_size.0,
            sy: coord_size.1,
            w: rect.width(),
            h: rect.height(),
            subpaths: Vec::new(),
            cur_path: BezPath::new(),
            cur_fill_mode: ShapePathFillMode::Norm,
            cur_stroke: true,
            cur_pt: Point::ZERO,
            sub_start: Point::ZERO,
            has_cur: false,
            cmd_count: 0,
            pt_count: 0,
        }
    }

    fn map_pt(&self, vx: f64, vy: f64) -> Point {
        Point::new(
            ((vx - self.ox) / self.sx) * self.w,
            ((vy - self.oy) / self.sy) * self.h,
        )
    }

    fn map_delta(&self, dx: f64, dy: f64) -> (f64, f64) {
        ((dx / self.sx) * self.w, (dy / self.sy) * self.h)
    }

    fn flush_subpath(&mut self) {
        if !self.cur_path.elements().is_empty() {
            let path = std::mem::take(&mut self.cur_path);
            self.subpaths.push(ShapeSubpath {
                path,
                fill_mode: self.cur_fill_mode,
                stroke: self.cur_stroke,
            });
        }
        self.cur_fill_mode = ShapePathFillMode::Norm;
        self.cur_stroke = true;
        self.has_cur = false;
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn next_cmd(&mut self) -> Option<&'static str> {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_alphabetic() {
                let two = if self.pos + 1 < self.bytes.len() {
                    let b2 = self.bytes[self.pos + 1];
                    if b2.is_ascii_alphabetic() {
                        match [b.to_ascii_lowercase(), b2.to_ascii_lowercase()] {
                            [b'a', b't'] => Some("at"),
                            [b'a', b'r'] => Some("ar"),
                            [b'a', b'e'] => Some("ae"),
                            [b'a', b'l'] => Some("al"),
                            [b'w', b'a'] => Some("wa"),
                            [b'w', b'r'] => Some("wr"),
                            [b'q', b'b'] => Some("qb"),
                            [b'n', b'f'] => Some("nf"),
                            [b'n', b's'] => Some("ns"),
                            _ => None,
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(cmd) = two {
                    self.pos += 2;
                    return Some(cmd);
                }
                self.pos += 1;
                return Some(match b.to_ascii_lowercase() {
                    b'm' => "m",
                    b'l' => "l",
                    b'c' => "c",
                    b'v' => "v",
                    b'r' => "r",
                    b't' => "t",
                    b'x' => "x",
                    b'e' => "e",
                    _ => continue,
                });
            }
            self.pos += 1;
        }
        None
    }

    fn read_params(&mut self) -> Vec<f64> {
        let mut params = Vec::new();
        let mut expect_param = false;
        while self.pos < self.bytes.len() && params.len() < 1024 {
            self.skip_ws();
            if self.pos >= self.bytes.len() {
                break;
            }
            let b = self.bytes[self.pos];
            if b.is_ascii_alphabetic() {
                break;
            }
            if b == b',' {
                if expect_param || params.is_empty() {
                    params.push(0.0);
                }
                expect_param = true;
                self.pos += 1;
                continue;
            }
            if let Some(val) = self.read_single_value() {
                params.push(val);
                expect_param = false;
            } else {
                self.pos += 1;
            }
        }
        if expect_param {
            params.push(0.0);
        }
        params
    }

    fn read_single_value(&mut self) -> Option<f64> {
        let start = self.pos;
        let b = *self.bytes.get(self.pos)?;
        if b == b'@' || b == b'#' {
            self.pos += 1;
            if self.bytes.get(self.pos) == Some(&b'#') {
                self.pos += 1;
            }
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            let tok = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
            return Some(self.env.resolve_tok(tok));
        }
        if b == b'+' || b == b'-' || b == b'.' || b.is_ascii_digit() {
            if b == b'+' || b == b'-' {
                self.pos += 1;
            }
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                self.pos += 1;
            }
            if self.bytes.get(self.pos) == Some(&b'.') {
                self.pos += 1;
                while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                    self.pos += 1;
                }
            }
            let tok = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
            return fast_float2::parse::<f64, _>(tok)
                .ok()
                .filter(|v| v.is_finite());
        }
        None
    }

    fn push_move(&mut self, p: Point) {
        if self.pt_count >= MAX_VML_POINTS {
            return;
        }
        self.cur_path.move_to(p);
        self.cur_pt = p;
        self.sub_start = p;
        self.has_cur = true;
        self.pt_count += 1;
    }

    fn push_line(&mut self, p: Point) {
        if self.pt_count >= MAX_VML_POINTS {
            return;
        }
        if !self.has_cur {
            self.push_move(p);
            return;
        }
        self.cur_path.line_to(p);
        self.cur_pt = p;
        self.pt_count += 1;
    }

    fn push_curve(&mut self, p1: Point, p2: Point, p3: Point) {
        if self.pt_count + 3 > MAX_VML_POINTS {
            return;
        }
        if !self.has_cur {
            self.push_move(Point::ZERO);
        }
        self.cur_path.curve_to(p1, p2, p3);
        self.cur_pt = p3;
        self.pt_count += 3;
    }

    fn push_quad(&mut self, c: Point, p: Point) {
        if self.pt_count + 2 > MAX_VML_POINTS {
            return;
        }
        if !self.has_cur {
            self.push_move(Point::ZERO);
        }
        self.cur_path.quad_to(c, p);
        self.cur_pt = p;
        self.pt_count += 2;
    }

    fn run(mut self) -> Vec<ShapeSubpath> {
        while let Some(cmd) = self.next_cmd() {
            self.cmd_count += 1;
            if self.cmd_count > MAX_VML_PATH_COMMANDS || self.pt_count >= MAX_VML_POINTS {
                break;
            }
            let params = self.read_params();
            match cmd {
                "m" => self.exec_move(&params, false),
                "t" => self.exec_move(&params, true),
                "l" => self.exec_line(&params, false),
                "r" => self.exec_line(&params, true),
                "c" => self.exec_curve(&params, false),
                "v" => self.exec_curve(&params, true),
                "qb" => self.exec_quad(&params),
                "at" | "ar" | "wa" | "wr" => self.exec_box_arc(cmd, &params),
                "ae" | "al" => self.exec_angle_ellipse(cmd, &params),
                "nf" => self.cur_fill_mode = ShapePathFillMode::None,
                "ns" => self.cur_stroke = false,
                "x" => {
                    if self.has_cur {
                        self.cur_path.close_path();
                        self.cur_pt = self.sub_start;
                    }
                }
                "e" => self.flush_subpath(),
                _ => {}
            }
        }
        self.flush_subpath();
        self.subpaths
    }

    fn exec_move(&mut self, params: &[f64], rel: bool) {
        if params.len() < 2 {
            return;
        }
        let p0 = if rel {
            let (dx, dy) = self.map_delta(params[0], params[1]);
            Point::new(self.cur_pt.x + dx, self.cur_pt.y + dy)
        } else {
            self.map_pt(params[0], params[1])
        };
        self.push_move(p0);
        self.exec_line(&params[2..], rel);
    }

    fn exec_line(&mut self, params: &[f64], rel: bool) {
        for &[x, y] in params.as_chunks::<2>().0 {
            let p = if rel {
                let (dx, dy) = self.map_delta(x, y);
                Point::new(self.cur_pt.x + dx, self.cur_pt.y + dy)
            } else {
                self.map_pt(x, y)
            };
            self.push_line(p);
        }
    }

    fn exec_curve(&mut self, params: &[f64], rel: bool) {
        for &[x1, y1, x2, y2, x3, y3] in params.as_chunks::<6>().0 {
            let (p1, p2, p3) = if rel {
                let (dx1, dy1) = self.map_delta(x1, y1);
                let (dx2, dy2) = self.map_delta(x2, y2);
                let (dx3, dy3) = self.map_delta(x3, y3);
                (
                    Point::new(self.cur_pt.x + dx1, self.cur_pt.y + dy1),
                    Point::new(self.cur_pt.x + dx2, self.cur_pt.y + dy2),
                    Point::new(self.cur_pt.x + dx3, self.cur_pt.y + dy3),
                )
            } else {
                (
                    self.map_pt(x1, y1),
                    self.map_pt(x2, y2),
                    self.map_pt(x3, y3),
                )
            };
            self.push_curve(p1, p2, p3);
        }
    }

    fn exec_quad(&mut self, params: &[f64]) {
        let pts: Vec<Point> = params
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[x, y]| self.map_pt(x, y))
            .collect();
        if pts.len() < 2 {
            if let Some(&p) = pts.first() {
                self.push_line(p);
            }
            return;
        }
        if pts.len() == 2 {
            self.push_quad(pts[0], pts[1]);
            return;
        }
        for i in 0..pts.len() - 2 {
            let mid = Point::new(
                (pts[i].x + pts[i + 1].x) * 0.5,
                (pts[i].y + pts[i + 1].y) * 0.5,
            );
            self.push_quad(pts[i], mid);
        }
        self.push_quad(pts[pts.len() - 2], pts[pts.len() - 1]);
    }

    fn exec_box_arc(&mut self, cmd: &str, params: &[f64]) {
        let clockwise = matches!(cmd, "wa" | "wr");
        let line_to_start = matches!(cmd, "at" | "wa");
        for &[l, t, r, b, sx, sy, ex, ey] in params.as_chunks::<8>().0 {
            let tl = self.map_pt(l, t);
            let br = self.map_pt(r, b);
            let sp = self.map_pt(sx, sy);
            let ep = self.map_pt(ex, ey);
            let cx = (tl.x + br.x) * 0.5;
            let cy = (tl.y + br.y) * 0.5;
            let rx = (br.x - tl.x).abs() * 0.5;
            let ry = (br.y - tl.y).abs() * 0.5;
            if rx < 1e-6 || ry < 1e-6 {
                continue;
            }
            let a0 = ((sp.y - cy) / ry).atan2((sp.x - cx) / rx);
            let a1 = ((ep.y - cy) / ry).atan2((ep.x - cx) / rx);
            let two_pi = std::f64::consts::TAU;
            let mut sweep = a1 - a0;
            if clockwise {
                while sweep <= 0.0 {
                    sweep += two_pi;
                }
            } else {
                while sweep >= 0.0 {
                    sweep -= two_pi;
                }
            }
            let start_on_arc = Point::new(cx + rx * a0.cos(), cy + ry * a0.sin());
            if line_to_start && self.has_cur {
                self.push_line(start_on_arc);
            } else {
                self.push_move(start_on_arc);
            }
            self.append_kurbo_arc(Point::new(cx, cy), (rx, ry), a0, sweep);
        }
    }

    fn exec_angle_ellipse(&mut self, cmd: &str, params: &[f64]) {
        let line_to_start = cmd == "al";
        for &[cx_v, cy_v, rx_v, ry_v, a0_fd, sw_fd] in params.as_chunks::<6>().0 {
            let center = self.map_pt(cx_v, cy_v);
            let (rx, ry) = self.map_delta(rx_v, ry_v);
            let (rx, ry) = (rx.abs(), ry.abs());
            if rx < 1e-6 || ry < 1e-6 {
                continue;
            }
            let start_rad = -(a0_fd / 65_536.0).to_radians();
            let sweep_rad = -(sw_fd / 65_536.0).clamp(-360.0, 360.0).to_radians();
            let start_on_arc = Point::new(
                center.x + rx * start_rad.cos(),
                center.y + ry * start_rad.sin(),
            );
            if line_to_start && self.has_cur {
                self.push_line(start_on_arc);
            } else {
                self.push_move(start_on_arc);
            }
            self.append_kurbo_arc(center, (rx, ry), start_rad, sweep_rad);
        }
    }

    fn append_kurbo_arc(&mut self, center: Point, radii: (f64, f64), start_rad: f64, sweep_rad: f64) {
        if sweep_rad.abs() < 1e-6 {
            return;
        }
        let arc = KurboArc::new(center, radii, start_rad, sweep_rad, 0.0);
        let mut beziers = Vec::new();
        arc.to_cubic_beziers(0.1, |p1, p2, p3| {
            beziers.push((p1, p2, p3));
        });
        for (p1, p2, p3) in beziers {
            self.push_curve(p1, p2, p3);
        }
    }
}

fn parse_vml_path(
    path_str: &str,
    env: &VmlFormulaEnv,
    coord_origin: (f64, f64),
    coord_size: (f64, f64),
    rect: Rect,
) -> Vec<ShapeSubpath> {
    if coord_size.0.abs() < 1e-6
        || coord_size.1.abs() < 1e-6
        || !rect.width().is_finite()
        || !rect.height().is_finite()
    {
        return Vec::new();
    }
    VmlPathParser::new(path_str, env, coord_origin, coord_size, rect).run()
}

struct VmlGeomBuild {
    rect: Rect,
    default_left: f64,
    default_top: f64,
    vector_path: Option<BezPath>,
    subpaths: Vec<ShapeSubpath>,
}

struct VmlLeafSizeCtx<'a> {
    shape: &'a OoxmlElement,
    inh: &'a ResolvedVmlElements<'a>,
    props: &'a BTreeMap<String, String>,
    in_group: bool,
    ux_to_pt: f64,
    uy_to_pt: f64,
    def_w: f64,
    def_h: f64,
    stroke_weight_pt: f64,
}

fn build_vml_leaf_geometry(ctx: &VmlLeafSizeCtx<'_>) -> Option<VmlGeomBuild> {
    let tag = ctx.shape.local_name.as_ref();
    match tag {
        "line" => Some(build_vml_line_geom(ctx)),
        "curve" => Some(build_vml_curve_geom(ctx)),
        "polyline" => build_vml_polyline_geom(ctx),
        "arc" => Some(build_vml_arc_geom(ctx)),
        _ => build_vml_shape_geom(ctx),
    }
}

fn read_style_size(
    props: &BTreeMap<String, String>,
    in_group: bool,
    ux_to_pt: f64,
    uy_to_pt: f64,
) -> (Option<f64>, Option<f64>) {
    let parse_dim = |key: &str, u: f64| -> Option<f64> {
        let raw = props.get(key)?;
        if in_group {
            parse_len_in_unit_space(raw, u).map(|v| (v * u).abs())
        } else {
            parse_css_length_pt(raw)
        }
    };
    (parse_dim("width", ux_to_pt), parse_dim("height", uy_to_pt))
}

fn build_vml_line_geom(ctx: &VmlLeafSizeCtx<'_>) -> VmlGeomBuild {
    let (x1, y1) = attr_ci(ctx.shape, "from")
        .map_or((0.0, 0.0), |r| parse_pair_in_space(r, ctx.ux_to_pt, ctx.uy_to_pt, ctx.in_group));
    let (x2, y2) = attr_ci(ctx.shape, "to")
        .map_or((0.0, 0.0), |r| parse_pair_in_space(r, ctx.ux_to_pt, ctx.uy_to_pt, ctx.in_group));
    let (p1x, p1y, p2x, p2y) = if ctx.in_group {
        (x1 * ctx.ux_to_pt, y1 * ctx.uy_to_pt, x2 * ctx.ux_to_pt, y2 * ctx.uy_to_pt)
    } else {
        (x1, y1, x2, y2)
    };
    let min_x = p1x.min(p2x);
    let min_y = p1y.min(p2y);
    let span_x = (p1x - p2x).abs();
    let span_y = (p1y - p2y).abs();
    let (sw, sh) = read_style_size(ctx.props, ctx.in_group, ctx.ux_to_pt, ctx.uy_to_pt);
    let w = sw.unwrap_or(span_x).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = sh.unwrap_or(span_y).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let sx = if span_x > 1e-6 { w / span_x } else { 1.0 };
    let sy = if span_y > 1e-6 { h / span_y } else { 1.0 };
    let mut bp = BezPath::new();
    bp.move_to(((p1x - min_x) * sx, (p1y - min_y) * sy));
    bp.line_to(((p2x - min_x) * sx, (p2y - min_y) * sy));
    let sub = ShapeSubpath {
        path: bp.clone(),
        fill_mode: ShapePathFillMode::None,
        stroke: true,
    };
    VmlGeomBuild {
        rect: Rect::new(0.0, 0.0, w, h),
        default_left: if ctx.in_group { min_x / ctx.ux_to_pt } else { min_x },
        default_top: if ctx.in_group { min_y / ctx.uy_to_pt } else { min_y },
        vector_path: Some(bp),
        subpaths: vec![sub],
    }
}

fn build_vml_curve_geom(ctx: &VmlLeafSizeCtx<'_>) -> VmlGeomBuild {
    let parse = |attr: &str| {
        let (x, y) = attr_ci(ctx.shape, attr)
            .map_or((0.0, 0.0), |r| parse_pair_in_space(r, ctx.ux_to_pt, ctx.uy_to_pt, ctx.in_group));
        if ctx.in_group {
            (x * ctx.ux_to_pt, y * ctx.uy_to_pt)
        } else {
            (x, y)
        }
    };
    let p0 = parse("from");
    let c1 = parse("control1");
    let c2 = parse("control2");
    let p3 = parse("to");
    let min_x = p0.0.min(c1.0).min(c2.0).min(p3.0);
    let max_x = p0.0.max(c1.0).max(c2.0).max(p3.0);
    let min_y = p0.1.min(c1.1).min(c2.1).min(p3.1);
    let max_y = p0.1.max(c1.1).max(c2.1).max(p3.1);
    let span_x = max_x - min_x;
    let span_y = max_y - min_y;
    let (sw, sh) = read_style_size(ctx.props, ctx.in_group, ctx.ux_to_pt, ctx.uy_to_pt);
    let w = sw.unwrap_or(span_x).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = sh.unwrap_or(span_y).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let sx = if span_x > 1e-6 { w / span_x } else { 1.0 };
    let sy = if span_y > 1e-6 { h / span_y } else { 1.0 };
    let map = |pt: (f64, f64)| Point::new((pt.0 - min_x) * sx, (pt.1 - min_y) * sy);
    let mut bp = BezPath::new();
    bp.move_to(map(p0));
    bp.curve_to(map(c1), map(c2), map(p3));
    let sub = ShapeSubpath {
        path: bp.clone(),
        fill_mode: ShapePathFillMode::Norm,
        stroke: true,
    };
    VmlGeomBuild {
        rect: Rect::new(0.0, 0.0, w, h),
        default_left: if ctx.in_group { min_x / ctx.ux_to_pt } else { min_x },
        default_top: if ctx.in_group { min_y / ctx.uy_to_pt } else { min_y },
        vector_path: Some(bp),
        subpaths: vec![sub],
    }
}

fn build_vml_polyline_geom(ctx: &VmlLeafSizeCtx<'_>) -> Option<VmlGeomBuild> {
    let raw = attr_ci(ctx.shape, "points")?;
    let tokens: Vec<&str> = raw
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .filter(|s| !s.is_empty())
        .take(MAX_VML_POINTS)
        .collect();
    if tokens.len() < 4 {
        return None;
    }
    let has_units = tokens.iter().any(|t| token_has_css_unit(t));
    let (sw, sh) = read_style_size(ctx.props, ctx.in_group, ctx.ux_to_pt, ctx.uy_to_pt);

    let use_coord_space = !has_units && !ctx.in_group && sw.is_some() && sh.is_some();
    let pts: Vec<(f64, f64)> = if use_coord_space {
        let (origin, size) = parse_vml_coord_space(ctx.shape, ctx.inh.shapetype)?;
        let w = sw.unwrap_or(ctx.def_w).clamp(1.0, MAX_DRAWING_EXTENT_PT);
        let h = sh.unwrap_or(ctx.def_h).clamp(1.0, MAX_DRAWING_EXTENT_PT);
        let mut bp = BezPath::new();
        for (idx, &[tx, ty]) in tokens.as_chunks::<2>().0.iter().enumerate() {
            let vx = fast_float2::parse::<f64, _>(tx).ok()?;
            let vy = fast_float2::parse::<f64, _>(ty).ok()?;
            if !vx.is_finite() || !vy.is_finite() {
                return None;
            }
            let pt = Point::new(((vx - origin.0) / size.0) * w, ((vy - origin.1) / size.1) * h);
            if idx == 0 {
                bp.move_to(pt);
            } else {
                bp.line_to(pt);
            }
        }
        let sub = ShapeSubpath {
            path: bp.clone(),
            fill_mode: ShapePathFillMode::Norm,
            stroke: true,
        };
        return Some(VmlGeomBuild {
            rect: Rect::new(0.0, 0.0, w, h),
            default_left: 0.0,
            default_top: 0.0,
            vector_path: Some(bp),
            subpaths: vec![sub],
        });
    } else {
        tokens
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|&[tx, ty]| {
                let (x, y) = if ctx.in_group {
                    (
                        parse_len_in_unit_space(tx, ctx.ux_to_pt)? * ctx.ux_to_pt,
                        parse_len_in_unit_space(ty, ctx.uy_to_pt)? * ctx.uy_to_pt,
                    )
                } else {
                    (parse_css_length_pt(tx)?, parse_css_length_pt(ty)?)
                };
                Some((x, y))
            })
            .collect()
    };
    if pts.len() < 2 {
        return None;
    }
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(x, y) in &pts {
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    let span_x = max_x - min_x;
    let span_y = max_y - min_y;
    let w = sw.unwrap_or(span_x).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = sh.unwrap_or(span_y).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let sx = if span_x > 1e-6 { w / span_x } else { 1.0 };
    let sy = if span_y > 1e-6 { h / span_y } else { 1.0 };
    let mut bp = BezPath::new();
    for (idx, &(x, y)) in pts.iter().enumerate() {
        let p = Point::new((x - min_x) * sx, (y - min_y) * sy);
        if idx == 0 {
            bp.move_to(p);
        } else {
            bp.line_to(p);
        }
    }
    let sub = ShapeSubpath {
        path: bp.clone(),
        fill_mode: ShapePathFillMode::Norm,
        stroke: true,
    };
    Some(VmlGeomBuild {
        rect: Rect::new(0.0, 0.0, w, h),
        default_left: if ctx.in_group { min_x / ctx.ux_to_pt } else { min_x },
        default_top: if ctx.in_group { min_y / ctx.uy_to_pt } else { min_y },
        vector_path: Some(bp),
        subpaths: vec![sub],
    })
}

fn build_vml_arc_geom(ctx: &VmlLeafSizeCtx<'_>) -> VmlGeomBuild {
    let (sw, sh) = read_style_size(ctx.props, ctx.in_group, ctx.ux_to_pt, ctx.uy_to_pt);
    let w = sw.unwrap_or(ctx.def_w).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = sh.unwrap_or(ctx.def_h).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let start_deg = attr_ci(ctx.shape, "startangle")
        .and_then(|s| fast_float2::parse::<f64, _>(s.trim()).ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);
    let end_deg = attr_ci(ctx.shape, "endangle")
        .and_then(|s| fast_float2::parse::<f64, _>(s.trim()).ok())
        .filter(|v| v.is_finite())
        .unwrap_or(90.0);

    let cx = w * 0.5;
    let cy = h * 0.5;
    let start_rad = (start_deg - 90.0).to_radians();
    let sweep_rad = (end_deg - start_deg).clamp(-360.0, 360.0).to_radians();
    let mut arc_path = BezPath::new();
    let p0 = Point::new(cx + cx * start_rad.cos(), cy + cy * start_rad.sin());
    arc_path.move_to(p0);
    if sweep_rad.abs() > 1e-6 {
        let arc = KurboArc::new(Point::new(cx, cy), (cx, cy), start_rad, sweep_rad, 0.0);
        arc.to_cubic_beziers(0.1, |p1, p2, p3| arc_path.curve_to(p1, p2, p3));
    }
    let mut wedge_path = arc_path.clone();
    wedge_path.line_to(Point::new(cx, cy));
    wedge_path.close_path();

    let subpaths = vec![
        ShapeSubpath {
            path: wedge_path,
            fill_mode: ShapePathFillMode::Norm,
            stroke: false,
        },
        ShapeSubpath {
            path: arc_path.clone(),
            fill_mode: ShapePathFillMode::None,
            stroke: true,
        },
    ];
    VmlGeomBuild {
        rect: Rect::new(0.0, 0.0, w, h),
        default_left: 0.0,
        default_top: 0.0,
        vector_path: Some(arc_path),
        subpaths,
    }
}

fn build_vml_shape_geom(ctx: &VmlLeafSizeCtx<'_>) -> Option<VmlGeomBuild> {
    let (sw, sh) = read_style_size(ctx.props, ctx.in_group, ctx.ux_to_pt, ctx.uy_to_pt);
    let w = sw.unwrap_or(ctx.def_w).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = sh.unwrap_or(ctx.def_h).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let rect = Rect::new(0.0, 0.0, w, h);
    let tag = ctx.shape.local_name.as_ref();

    if tag == "shape"
        && let Some(path_str) = ctx.inh.path_string(ctx.shape)
    {
        let (origin, size) = parse_vml_coord_space(ctx.shape, ctx.inh.shapetype)?;
        let adj = parse_vml_adj_list(ctx.shape, ctx.inh.shapetype);
        let env = VmlFormulaEnv::build(
            adj,
            ctx.inh.formulas,
            size,
            origin,
            w,
            h,
            ctx.stroke_weight_pt,
        );
        let subpaths = parse_vml_path(path_str, &env, origin, size, rect);
        if subpaths.is_empty() {
            return Some(VmlGeomBuild {
                rect,
                default_left: 0.0,
                default_top: 0.0,
                vector_path: None,
                subpaths: Vec::new(),
            });
        }
        let merged = merge_subpath_elements(&subpaths);
        return Some(VmlGeomBuild {
            rect,
            default_left: 0.0,
            default_top: 0.0,
            vector_path: merged,
            subpaths,
        });
    }

    let vp = match tag {
        "oval" => build_preset_bez_path_with_guides("ellipse", rect, &[]),
        "roundrect" => {
            let arcsize = attr_ci(ctx.shape, "arcsize")
                .and_then(parse_vml_frac)
                .map_or(0.2, |v| v.clamp(0.0, 1.0));
            let adjs = [("adj".to_owned(), arcsize * 0.5)];
            build_preset_bez_path_with_guides("roundRect", rect, &adjs)
        }
        _ => build_preset_bez_path_with_guides("rect", rect, &[]),
    };
    Some(VmlGeomBuild {
        rect,
        default_left: 0.0,
        default_top: 0.0,
        vector_path: vp,
        subpaths: Vec::new(),
    })
}

fn map_vml_spt_to_warp(spt: u32) -> Option<TextWarpPreset> {
    Some(match spt {
        136 => TextWarpPreset::Plain,
        137 => TextWarpPreset::Stop,
        138 => TextWarpPreset::Triangle,
        139 => TextWarpPreset::TriangleInverted,
        140 => TextWarpPreset::Chevron,
        141 => TextWarpPreset::ChevronInverted,
        142 | 143 | 150 => TextWarpPreset::CirclePour,
        144 => TextWarpPreset::ArchUp,
        145 => TextWarpPreset::ArchDown,
        146 => TextWarpPreset::Circle,
        147 => TextWarpPreset::Button,
        148 => TextWarpPreset::ArchUpPour,
        149 => TextWarpPreset::ArchDownPour,
        151 => TextWarpPreset::ButtonPour,
        152 => TextWarpPreset::CurveUp,
        153 => TextWarpPreset::CurveDown,
        154 => TextWarpPreset::CascadeUp,
        155 => TextWarpPreset::CascadeDown,
        156 => TextWarpPreset::Wave1,
        157 => TextWarpPreset::Wave2,
        158 => TextWarpPreset::DoubleWave1,
        159 => TextWarpPreset::Wave4,
        160 => TextWarpPreset::Inflate,
        161 => TextWarpPreset::Deflate,
        162 => TextWarpPreset::InflateBottom,
        163 => TextWarpPreset::DeflateBottom,
        164 => TextWarpPreset::InflateTop,
        165 => TextWarpPreset::DeflateTop,
        166 | 167 => TextWarpPreset::Inflate,
        168 => TextWarpPreset::FadeRight,
        169 => TextWarpPreset::FadeLeft,
        170 => TextWarpPreset::FadeUp,
        171 => TextWarpPreset::FadeDown,
        172 => TextWarpPreset::SlantUp,
        173 => TextWarpPreset::SlantDown,
        174 => TextWarpPreset::CanUp,
        175 => TextWarpPreset::CanDown,
        _ => return None,
    })
}

fn resolve_vml_wordart_warp(
    shape: &OoxmlElement,
    inh: &ResolvedVmlElements<'_>,
) -> Option<TextWarpSpec> {
    let parse_spt = |raw: &str| -> Option<u32> {
        let trimmed = raw.trim().trim_start_matches('#');
        if let Ok(n) = trimmed.parse::<u32>() {
            return Some(n);
        }
        if let Some((_, tail)) = trimmed.rsplit_once("_t") {
            return tail.parse::<u32>().ok();
        }
        None
    };
    let spt = attr_ci(shape, "spt")
        .and_then(parse_spt)
        .or_else(|| inh.shapetype.and_then(|s| attr_ci(s, "spt")).and_then(parse_spt))
        .or_else(|| attr_ci(shape, "type").and_then(parse_spt))
        .or_else(|| inh.shapetype.and_then(|s| attr_ci(s, "id")).and_then(parse_spt));
    let preset = spt
        .and_then(map_vml_spt_to_warp)
        .or_else(|| {
            let p = inh.path_string(shape)?.to_ascii_lowercase();
            if p.contains("al") || p.contains("ae") || p.contains("ar") || p.contains("wa") {
                Some(TextWarpPreset::ArchUp)
            } else if p.contains('c') || p.contains('v') {
                Some(TextWarpPreset::Wave1)
            } else {
                None
            }
        })?;
    if preset.is_identity() {
        return None;
    }
    Some(TextWarpSpec {
        preset,
        adj1: None,
        adj2: None,
    })
}

struct VmlTextpathCtx<'a> {
    part_id: &'a PartId,
    width_pt: f64,
    height_pt: f64,
    fill: &'a (Option<RgbColor>, f32, Option<Box<ShapeFill>>),
    stroke: &'a ShapeAppearance<'a>,
    measurer: Option<&'a dyn TextMeasurer>,
}

fn build_vml_textpath_blocks(
    shape: &OoxmlElement,
    inh: &ResolvedVmlElements<'_>,
    tctx: VmlTextpathCtx<'_>,
) -> (Arc<[BlockBox]>, Option<Arc<TextWarpSpec>>) {
    let part_id = tctx.part_id;
    let width_pt = tctx.width_pt;
    let height_pt = tctx.height_pt;
    let fill = tctx.fill;
    let stroke = tctx.stroke;
    let measurer = tctx.measurer;
    let Some(raw_text) = inh.textpath_attr("string") else {
        return (Arc::from([]), None);
    };
    let text = raw_text.replace('\r', "");
    if text.trim().is_empty() {
        return (Arc::from([]), None);
    }
    let tp_props = inh
        .textpath_attr("style")
        .map(parse_css_props)
        .unwrap_or_default();
    let font_family = tp_props
        .get("font-family")
        .and_then(|s| {
            s.split(',')
                .next()
                .map(|f| f.trim().trim_matches(|c| c == '"' || c == '\'').trim())
        })
        .filter(|s| !s.is_empty())
        .unwrap_or("Calibri")
        .to_owned();
    let bold = tp_props.get("font-weight").is_some_and(|w| {
        let low = w.trim().to_ascii_lowercase();
        low == "bold" || low == "bolder" || low.parse::<u32>().is_ok_and(|n| n >= 600)
    });
    let italic = tp_props.get("font-style").is_some_and(|s| {
        let low = s.trim().to_ascii_lowercase();
        low == "italic" || low == "oblique"
    });
    let explicit_sz = tp_props
        .get("font-size")
        .and_then(|s| parse_css_length_pt(s))
        .filter(|&sz| sz > 2.0 && sz.is_finite());

    let lines: Vec<&str> = text.split('\n').filter(|l| !l.is_empty()).collect();
    let line_count = lines.len().max(1) as f64;
    let font_size_pt = match explicit_sz {
        Some(sz) => sz.clamp(4.0, 500.0) as f32,
        None => fit_textpath_font_size(
            measurer,
            &lines,
            &font_family,
            bold,
            italic,
            width_pt,
            height_pt / line_count,
        ),
    };

    let text_color = fill.0.unwrap_or(RgbColor::new(0, 0, 0));
    let mut effects = TextEffectsSpec::default();
    let mut has_fx = false;
    match fill.2.as_deref() {
        Some(ShapeFill::LinearGradient { angle_deg, stops }) => {
            effects.text_fill = Some(TextFillEffect::LinearGradient {
                angle_deg: *angle_deg,
                stops: Arc::clone(stops),
            });
            has_fx = true;
        }
        Some(ShapeFill::RadialGradient {
            center_x,
            center_y,
            stops,
        }) => {
            effects.text_fill = Some(TextFillEffect::RadialGradient {
                center_x: *center_x,
                center_y: *center_y,
                stops: Arc::clone(stops),
            });
            has_fx = true;
        }
        _ if fill.0.is_none() => {
            effects.text_fill = Some(TextFillEffect::NoFill);
            has_fx = true;
        }
        _ if fill.1 < 0.999 => {
            effects.text_fill = Some(TextFillEffect::Solid {
                color: text_color,
                alpha: fill.1,
            });
            has_fx = true;
        }
        _ => {}
    }
    if let Some(sc) = stroke.stroke_color
        && stroke.stroke_width_pt > 0.0
    {
        effects.text_outline = Some(TextOutlineEffect {
            width_pt: stroke.stroke_width_pt as f32,
            cap: stroke.stroke_cap,
            join: stroke.stroke_join,
            compound: stroke.stroke_compound,
            dash: stroke.stroke_prst_dash.unwrap_or(TextOutlineDash::Solid),
            fill: TextOutlineFill::Solid {
                color: sc,
                alpha: stroke.stroke_alpha,
            },
        });
        has_fx = true;
    }
    if let Some(sh_el) = inh.shadow
        && !is_vml_false(attr_ci(sh_el, "on"))
        && let Some(sh_col) = attr_ci(sh_el, "color").and_then(parse_vml_color_attr)
    {
        let (dx, dy) = attr_ci(sh_el, "offset")
            .and_then(|o| o.split_once(','))
            .map_or((2.0, 2.0), |(a, b)| {
                (
                    parse_css_length_pt(a).unwrap_or(2.0),
                    parse_css_length_pt(b).unwrap_or(2.0),
                )
            });
        effects.shadow = Some(TextShadowEffect {
            blur_radius_pt: 1.5,
            dist_pt: dx.hypot(dy).clamp(0.0, 32.0) as f32,
            dir_deg: dy.atan2(dx).to_degrees() as f32,
            sx: 1.0,
            sy: 1.0,
            kx_deg: 0.0,
            ky_deg: 0.0,
            align: EffectRectAlign::Center,
            color: sh_col,
            alpha: 0.6,
        });
        has_fx = true;
    }

    let line_h = f64::from(font_size_pt) * 1.15;
    let total_h = line_h * line_count;
    let y_start = ((height_pt - total_h) * 0.5).max(0.0);
    let mut line_boxes = Vec::with_capacity(lines.len());
    for (idx, line_str) in lines.iter().enumerate() {
        let y0 = y_start + (idx as f64) * line_h;
        let baseline_y = y0 + f64::from(font_size_pt) * 0.82;
        let run = build_textpath_run(
            TextpathRunParams {
                part_id,
                node_id: shape.id,
                text: line_str,
                font_family: &font_family,
                font_size_pt,
                bold,
                italic,
                box_width_pt: width_pt,
                baseline_y_pt: baseline_y,
                color: text_color,
                effects: has_fx.then(|| Arc::new(effects.clone())),
            },
            measurer,
        );
        let ascent_pt = run.ascent_pt;
        let descent_pt = run.descent_pt;
        line_boxes.push(LineBox {
            line_index: idx,
            rect: Rect::new(0.0, y0, width_pt, y0 + line_h),
            baseline_y_pt: baseline_y,
            ascent_pt,
            descent_pt,
            is_rtl: false,
            is_last_line_of_paragraph: idx + 1 == lines.len(),
            ended_by_manual_break: false,
            ended_by_page_break: false,
            ended_with_hyphen: false,
            utf16_start: 0,
            utf16_end: 0,
            runs: Arc::from(vec![run]),
            spacers: Arc::from([]),
            list_bullet_image: None,
            tab_leaders: Arc::from([]),
            shadings: Arc::from([]),
            inline_borders: Arc::from([]),
            formatting_marks: Arc::from([]),
            proof_squiggles: Arc::from([]),
            language_spans: Arc::from([]),
            has_change_bar: false,
            change_bar_author_color: None,
            vertical_mode: VerticalLayoutMode::Horizontal,
        });
    }
    let para = BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: part_id.clone(),
        paragraph_id: shape.id,
        style_id: None,
        rect: Rect::new(0.0, 0.0, width_pt, height_pt),
        content_rect: Rect::new(0.0, 0.0, width_pt, height_pt),
        utf16_len: u32::try_from(text.encode_utf16().count()).unwrap_or(u32::MAX),
        is_rtl: false,
        empty_line_height_pt: line_h,
        empty_baseline_y_pt: y_start + f64::from(font_size_pt) * 0.82,
        empty_caret_x_pt: 0.0,
        lines: Arc::from(line_boxes),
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
        vertical_mode: VerticalLayoutMode::Horizontal,
        sdt_controls: Arc::from([]),
    }));
    let warp = resolve_vml_wordart_warp(shape, inh).map(Arc::new);
    (Arc::from(vec![para]), warp)
}

fn shape_textpath_str(
    measurer: &dyn TextMeasurer,
    text: &str,
    font_family: &str,
    font_size_pt: f64,
    bold: bool,
    italic: bool,
) -> Option<rocx_fonts::ShapedRun> {
    let spec = FontFallbackSpec {
        ascii: Some(font_family),
        h_ansi: Some(font_family),
        east_asia: None,
        cs: Some(font_family),
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt,
        char_scale_pct: 100.0,
        tracking_pt: 0.0,
        optional_ligatures: false,
        kerning_min_pt: None,
        bold,
        italic,
        small_caps: false,
        ..ShapingOptions::default()
    };
    measurer
        .shape_text(text, &spec, false, Script::Common, &opts)
        .ok()
}

fn fit_textpath_font_size(
    measurer: Option<&dyn TextMeasurer>,
    lines: &[&str],
    font_family: &str,
    bold: bool,
    italic: bool,
    width_pt: f64,
    line_box_h: f64,
) -> f32 {
    let trial = (line_box_h * 0.78).clamp(8.0, 144.0);
    let max_w = (width_pt * 0.94).max(8.0);
    if let Some(m) = measurer {
        let mut widest = 0.0_f64;
        for line in lines {
            if let Some(shaped) = shape_textpath_str(m, line, font_family, trial, bold, italic) {
                widest = widest.max(shaped.width_pt);
            }
        }
        if widest > 1.0 {
            let scaled = (trial * (max_w / widest)).min(line_box_h * 0.88);
            return scaled.clamp(6.0, 300.0) as f32;
        }
    }
    let chars = lines
        .iter()
        .map(|l| l.chars().count())
        .max()
        .unwrap_or(1)
        .max(1) as f64;
    ((line_box_h * 0.72).min(max_w / (chars * 0.55))).clamp(8.0, line_box_h.max(8.0)) as f32
}

struct TextpathRunParams<'a> {
    part_id: &'a PartId,
    node_id: NodeId,
    text: &'a str,
    font_family: &'a str,
    font_size_pt: f32,
    bold: bool,
    italic: bool,
    box_width_pt: f64,
    baseline_y_pt: f64,
    color: RgbColor,
    effects: Option<Arc<TextEffectsSpec>>,
}

fn build_textpath_run(
    p: TextpathRunParams<'_>,
    measurer: Option<&dyn TextMeasurer>,
) -> PositionedRun {
    if let Some(m) = measurer
        && let Some(shaped) = shape_textpath_str(
            m,
            p.text,
            p.font_family,
            f64::from(p.font_size_pt),
            p.bold,
            p.italic,
        )
    {
        let x_pt = ((p.box_width_pt - shaped.width_pt) * 0.5).max(0.0);
        let mut run = build_card_positioned_run(
            &CardTextRunSpec {
                part_id: p.part_id,
                node_id: p.node_id,
                text: p.text,
                x_pt,
                baseline_y_pt: p.baseline_y_pt,
                font_size_pt: p.font_size_pt,
                bold: p.bold,
                color: p.color,
            },
            &shaped,
        );
        if p.effects.is_some() {
            run.extras = PositionedRunExtras::pack(
                None,
                (!p.text.is_empty()).then(|| Arc::new(p.text.to_owned())),
                p.effects,
            );
        }
        return run;
    }
    let est_w = (p.text.chars().count() as f64 * f64::from(p.font_size_pt) * 0.55)
        .min(p.box_width_pt);
    let x_pt = ((p.box_width_pt - est_w) * 0.5).max(0.0);
    PositionedRun {
        part_id: p.part_id.clone(),
        paragraph_id: p.node_id,
        utf16_start: 0,
        utf16_len: 0,
        is_rtl: false,
        x_pt,
        baseline_y_pt: p.baseline_y_pt,
        width_pt: est_w,
        ascent_pt: f64::from(p.font_size_pt) * 0.78,
        descent_pt: f64::from(p.font_size_pt) * 0.22,
        font_key: FontKey(0),
        font_size_pt: p.font_size_pt,
        synthesis: GlyphSynthesis::default(),
        color: p.color,
        underline: UnderlineStyle::None,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::<[GlyphPositionSlot]>::from([]),
        extras: PositionedRunExtras::pack(
            None,
            (!p.text.is_empty()).then(|| Arc::new(p.text.to_owned())),
            p.effects,
        ),
        vertical_orientation: VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: LegacyTextEffects::default(),
    }
}

fn shape_rect_affine(rect: Rect, rot_deg: f64, flip_h: bool, flip_v: bool) -> Affine {
    if rot_deg.abs() <= 1e-6 && !flip_h && !flip_v {
        return Affine::IDENTITY;
    }
    let c = rect.center();
    let sx = if flip_h { -1.0 } else { 1.0 };
    let sy = if flip_v { -1.0 } else { 1.0 };
    Affine::translate((c.x, c.y))
        * Affine::rotate(rot_deg.to_radians())
        * Affine::scale_non_uniform(sx, sy)
        * Affine::translate((-c.x, -c.y))
}

struct VmlGroupCtx<'a, 'b, 'c> {
    part_id: &'a PartId,
    pkg: Option<&'a OoxmlPackage>,
    opts: &'b mut DrawingResolveOptions<'a, 'c>,
    catalog: &'b mut VmlShapetypeCatalog<'a>,
}

#[derive(Clone, Copy)]
struct VmlGroupTransform {
    coord_to_root: Affine,
    ux_to_pt: f64,
    uy_to_pt: f64,
    net_rot_deg: f64,
    net_flip_h: bool,
    net_flip_v: bool,
}

fn resolve_vml_group_root<'a, 'b>(
    pict: &'a OoxmlElement,
    group: &'a OoxmlElement,
    part_id: &'a PartId,
    pkg: Option<&'a OoxmlPackage>,
    opts: &mut DrawingResolveOptions<'a, 'b>,
    catalog: &mut VmlShapetypeCatalog<'a>,
) -> Option<VmlResolvedShape> {
    let props = parse_css_props(attr_str(group, "style").unwrap_or(""));
    let width_pt = props
        .get("width")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(144.0)
        .clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let height_pt = props
        .get("height")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(72.0)
        .clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let (rot_deg, flip_h, flip_v) = parse_vml_rotation_and_flip(&props);
    let local_rect = Rect::new(0.0, 0.0, width_pt, height_pt);
    let (origin, size) = parse_vml_coord_space(group, None)?;
    let root_xf = shape_rect_affine(local_rect, rot_deg, flip_h, flip_v);
    let coord_to_local =
        Affine::scale_non_uniform(width_pt / size.0, height_pt / size.1)
            * Affine::translate((-origin.0, -origin.1));
    let tx = VmlGroupTransform {
        coord_to_root: root_xf * coord_to_local,
        ux_to_pt: width_pt / size.0,
        uy_to_pt: height_pt / size.1,
        net_rot_deg: rot_deg,
        net_flip_h: flip_h,
        net_flip_v: flip_v,
    };
    let mut gctx = VmlGroupCtx {
        part_id,
        pkg,
        opts,
        catalog,
    };
    let mut diagram_shapes = Vec::new();
    collect_vml_group_children(group, tx, 0, &mut gctx, &mut diagram_shapes);
    if diagram_shapes.is_empty() {
        return None;
    }

    let behind_doc = props
        .get("z-index")
        .and_then(|z| z.trim().parse::<i64>().ok())
        .is_some_and(|z| z < 0);
    let (rel_h, coord_h, rel_v, coord_v) = parse_vml_anchors_with_fallback(group, &props, 0.0, 0.0);
    let wrap_kind = parse_vml_wrap_kind(group);

    Some(VmlResolvedShape {
        unrotated_w: width_pt,
        unrotated_h: height_pt,
        behind_doc,
        rel_h,
        coord_h,
        rel_v,
        coord_v,
        wrap_kind,
        drawing: DrawingBox {
            node_id: pict.id,
            part_id: part_id.clone(),
            embed_rel_id: None,
            rect: local_rect,
            rotation_deg: rot_deg,
            flip_h,
            flip_v,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: None,
            fill_color: None,
            stroke_color: None,
            stroke_width_pt: 0.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from(diagram_shapes),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
            style_extras: None,
        },
    })
}

fn collect_vml_group_children<'a, 'b, 'c>(
    group: &'a OoxmlElement,
    tx: VmlGroupTransform,
    depth: usize,
    gctx: &mut VmlGroupCtx<'a, 'b, 'c>,
    out: &mut Vec<DiagramShapeBox>,
) {
    if depth >= MAX_VML_GROUP_DEPTH || out.len() >= MAX_VML_GROUP_CHILDREN {
        return;
    }
    for child in &group.children {
        if out.len() >= MAX_VML_GROUP_CHILDREN {
            break;
        }
        let Some(ce) = child.as_element() else {
            continue;
        };
        let tag = ce.local_name.as_ref();
        if tag == "group" {
            let props = parse_css_props(attr_str(ce, "style").unwrap_or(""));
            let cx = props
                .get("left")
                .or_else(|| props.get("margin-left"))
                .and_then(|v| parse_len_in_unit_space(v, tx.ux_to_pt))
                .unwrap_or(0.0);
            let cy = props
                .get("top")
                .or_else(|| props.get("margin-top"))
                .and_then(|v| parse_len_in_unit_space(v, tx.uy_to_pt))
                .unwrap_or(0.0);
            let cw = props
                .get("width")
                .and_then(|v| parse_len_in_unit_space(v, tx.ux_to_pt))
                .unwrap_or(0.0);
            let ch = props
                .get("height")
                .and_then(|v| parse_len_in_unit_space(v, tx.uy_to_pt))
                .unwrap_or(0.0);
            if cw.abs() < 1e-6 || ch.abs() < 1e-6 {
                continue;
            }
            let Some((origin, size)) = parse_vml_coord_space(ce, None) else {
                continue;
            };
            let (rot_deg, flip_h, flip_v) = parse_vml_rotation_and_flip(&props);
            let local_r = Rect::new(0.0, 0.0, cw, ch);
            let child_xf = shape_rect_affine(local_r, rot_deg, flip_h, flip_v);
            let c_to_local = Affine::scale_non_uniform(cw / size.0, ch / size.1)
                * Affine::translate((-origin.0, -origin.1));
            let c_to_parent = Affine::translate((cx, cy)) * child_xf * c_to_local;
            let eff_rot = if tx.net_flip_h ^ tx.net_flip_v {
                tx.net_rot_deg - rot_deg
            } else {
                tx.net_rot_deg + rot_deg
            };
            let sub_tx = VmlGroupTransform {
                coord_to_root: tx.coord_to_root * c_to_parent,
                ux_to_pt: tx.ux_to_pt * (cw / size.0),
                uy_to_pt: tx.uy_to_pt * (ch / size.1),
                net_rot_deg: eff_rot,
                net_flip_h: tx.net_flip_h ^ flip_h,
                net_flip_v: tx.net_flip_v ^ flip_v,
            };
            gctx.catalog.collect_subtree(ce, depth + 1);
            collect_vml_group_children(ce, sub_tx, depth + 1, gctx, out);
        } else if is_vml_drawable_tag(tag) {
            emit_vml_group_leaf(ce, tx, gctx, out);
        }
    }
}

fn emit_vml_group_leaf<'a, 'b, 'c>(
    shape: &'a OoxmlElement,
    tx: VmlGroupTransform,
    gctx: &mut VmlGroupCtx<'a, 'b, 'c>,
    out: &mut Vec<DiagramShapeBox>,
) {
    let st = attr_ci(shape, "type").and_then(|t| gctx.catalog.resolve(t, gctx.pkg, gctx.part_id));
    let inh = ResolvedVmlElements::new(shape, st);
    let props = inh.merged_style_props(shape);
    let tag = shape.local_name.as_ref();

    let is_line_like = matches!(tag, "line" | "polyline" | "curve" | "arc");
    let has_img = crate::drawing::find_descendant_named(shape, "imagedata").is_some();
    let has_tp = inh.textpath.is_some();
    let default_filled = !is_line_like && !has_img && !has_tp;
    let default_stroked = is_line_like || (!has_img && !has_tp);

    let (fill_color, fill_alpha, shape_fill) =
        resolve_vml_fill(shape, &inh, default_filled, gctx.part_id, gctx.pkg);
    let mut app = resolve_vml_stroke(shape, &inh, default_stroked);
    app.fill_color = fill_color;
    app.fill_alpha = fill_alpha;
    app.shape_fill = shape_fill;

    let (rot_deg, flip_h, flip_v) = parse_vml_rotation_and_flip(&props);
    let Some(geom) = build_vml_leaf_geometry(&VmlLeafSizeCtx {
        shape,
        inh: &inh,
        props: &props,
        in_group: true,
        ux_to_pt: tx.ux_to_pt,
        uy_to_pt: tx.uy_to_pt,
        def_w: 72.0,
        def_h: 72.0,
        stroke_weight_pt: app.stroke_width_pt,
    }) else {
        return;
    };

    let cx = props
        .get("left")
        .or_else(|| props.get("margin-left"))
        .and_then(|v| parse_len_in_unit_space(v, tx.ux_to_pt))
        .unwrap_or(geom.default_left);
    let cy = props
        .get("top")
        .or_else(|| props.get("margin-top"))
        .and_then(|v| parse_len_in_unit_space(v, tx.uy_to_pt))
        .unwrap_or(geom.default_top);
    let cw_pt = geom.rect.width();
    let ch_pt = geom.rect.height();
    let leaf_to_root = tx.coord_to_root
        * Affine::translate((cx, cy))
        * Affine::scale_non_uniform(1.0 / tx.ux_to_pt, 1.0 / tx.uy_to_pt);

    let (mut vector_path, mut subpaths, arrowheads) = if has_tp {
        (None, Vec::new(), Vec::new())
    } else {
        let mut vp = geom.vector_path;
        let mut subs = geom.subpaths;
        if let Some(p) = &mut vp {
            apply_shape_rect_transform(p, geom.rect, rot_deg, flip_h, flip_v);
            p.apply_affine(leaf_to_root);
        }
        for sub in &mut subs {
            apply_shape_rect_transform(&mut sub.path, geom.rect, rot_deg, flip_h, flip_v);
            sub.path.apply_affine(leaf_to_root);
        }
        let (head, tail) = parse_vml_arrows(&inh);
        let heads = apply_arrowheads_with_specs(
            &mut vp,
            &mut subs,
            head,
            tail,
            app.stroke_color,
            app.stroke_width_pt,
        );
        (vp, subs, heads)
    };

    let (embed_rel_id, _) = resolve_vml_imagedata(shape, gctx.part_id, gctx.pkg, gctx.opts);
    let mut tbx_out = CompositeTextboxOutput::default();
    let mut text_warp = None;

    if has_tp {
        let fill_tup = (fill_color, fill_alpha, app.shape_fill.clone());
        let (blks, warp) = build_vml_textpath_blocks(
            shape,
            &inh,
            VmlTextpathCtx {
                part_id: gctx.part_id,
                width_pt: cw_pt,
                height_pt: ch_pt,
                fill: &fill_tup,
                stroke: &app,
                measurer: gctx.opts.measurer,
            },
        );
        tbx_out.blocks = blks;
        text_warp = warp;
        app.fill_color = None;
        app.shape_fill = None;
        app.stroke_color = None;
        app.stroke_width_pt = 0.0;
    } else {
        let valign = match props
            .get("v-text-anchor")
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("middle") => TextboxVAlign::Center,
            Some("bottom") => TextboxVAlign::Bottom,
            _ => TextboxVAlign::Top,
        };
        let (blks, _) = parse_vml_textbox(shape, cw_pt, ch_pt, valign, gctx.opts);
        tbx_out.blocks = blks;
    }

    let c_local = geom.rect.center();
    let c_world = leaf_to_root * c_local;
    let eff_rot = if tx.net_flip_h ^ tx.net_flip_v {
        tx.net_rot_deg - rot_deg
    } else {
        tx.net_rot_deg + rot_deg
    };
    if !tbx_out.blocks.is_empty() {
        tbx_out.local_rect = Some(geom.rect);
        let t_aff = Affine::translate((c_world.x, c_world.y))
            * Affine::rotate(eff_rot.to_radians())
            * Affine::translate((-c_local.x, -c_local.y));
        tbx_out.transform = Some(t_aff.as_coeffs());
    }

    let unrot_image_rect = Rect::new(
        c_world.x - cw_pt * 0.5,
        c_world.y - ch_pt * 0.5,
        c_world.x + cw_pt * 0.5,
        c_world.y + ch_pt * 0.5,
    );
    let world_rect = vector_path.as_ref().map_or(unrot_image_rect, kurbo::Shape::bounding_box);

    let image = embed_rel_id.map(|rel_id| {
        Box::new(crate::smartart::DiagramShapeImage {
            embed_rel_id: rel_id,
            source_part_id: None,
            crop: parse_vml_imagedata_crop(shape),
            opacity: 1.0,
            rotation_deg: eff_rot,
            flip_h: tx.net_flip_h ^ flip_h,
            flip_v: tx.net_flip_v ^ flip_v,
            image_effects: None,
            unrotated_image_rect: Some(unrot_image_rect),
        })
    });

    if vector_path.is_none()
        && image.is_none()
        && tbx_out.blocks.is_empty()
        && arrowheads.is_empty()
    {
        return;
    }

    let has_paint = app.fill_color.is_some()
        || app.shape_fill.is_some()
        || app.stroke_color.is_some();
    if !has_paint {
        vector_path = None;
        subpaths.clear();
    }

    let style_extras = build_style_extras_if_needed(&app, subpaths, Vec::new(), tbx_out);
    out.push(DiagramShapeBox {
        rect: world_rect,
        vector_path,
        fill_color: app.fill_color,
        stroke_color: app.stroke_color,
        stroke_width_pt: app.stroke_width_pt,
        stroke_dash: app.stroke_dash,
        runs: Vec::new(),
        image,
        shape_fill: app.shape_fill,
        text_warp,
        style_extras,
    });
    for head in arrowheads {
        if out.len() >= MAX_VML_GROUP_CHILDREN {
            break;
        }
        out.push(head);
    }
}

fn parse_vml_imagedata_crop(shape: &OoxmlElement) -> CropRectFraction {
    let Some(img) = crate::drawing::find_descendant_named(shape, "imagedata") else {
        return CropRectFraction::default();
    };
    let read = |attr: &str| {
        attr_ci(img, attr)
            .and_then(parse_vml_frac)
            .map_or(0.0, |v| v.clamp(0.0, 0.99))
    };
    CropRectFraction {
        left: read("cropleft"),
        top: read("croptop"),
        right: read("cropright"),
        bottom: read("cropbottom"),
    }
}

pub(crate) fn resolve_vml_pict_shape<'a, 'b>(
    pict: &'a OoxmlElement,
    part_id: &'a PartId,
    pkg: Option<&'a OoxmlPackage>,
    mut opts: DrawingResolveOptions<'a, 'b>,
) -> Option<VmlResolvedShape> {
    let mut catalog = VmlShapetypeCatalog::from_root(pict);
    let shape = find_primary_vml_element(pict)?;
    if shape.local_name.as_ref() == "group" {
        return resolve_vml_group_root(pict, shape, part_id, pkg, &mut opts, &mut catalog);
    }

    let shapetype = attr_ci(shape, "type").and_then(|t| catalog.resolve(t, pkg, part_id));
    let inh = ResolvedVmlElements::new(shape, shapetype);
    let props = inh.merged_style_props(shape);
    if is_vml_watermark_shape(shape, &props, part_id, &inh) {
        return None;
    }

    let (embed_rel_id, probed_pt) = resolve_vml_imagedata(shape, part_id, pkg, &opts);
    let (def_w, def_h) = probed_pt.unwrap_or((144.0, 72.0));
    let tag = shape.local_name.as_ref();
    let is_line_like = matches!(tag, "line" | "polyline" | "curve" | "arc");
    let has_tp = inh.textpath.is_some();
    let has_img = embed_rel_id.is_some()
        || crate::drawing::find_descendant_named(shape, "imagedata").is_some();

    let default_filled = !is_line_like && !has_img && !has_tp
        && (inh.fill_attr("color").is_some()
            || inh.attr(shape, "fillcolor").is_some()
            || is_vml_true(attr_ci(shape, "filled")));
    let default_stroked = is_line_like
        || (!has_img
            && !has_tp
            && (inh.attr(shape, "strokecolor").is_some()
                || inh.stroke.is_some()
                || inh.attr(shape, "strokeweight").is_some()
                || is_vml_true(attr_ci(shape, "stroked"))));

    let (fill_color, fill_alpha, shape_fill) =
        resolve_vml_fill(shape, &inh, default_filled, part_id, pkg);
    let mut app = resolve_vml_stroke(shape, &inh, default_stroked);
    app.fill_color = fill_color;
    app.fill_alpha = fill_alpha;
    app.shape_fill = shape_fill;

    let geom = build_vml_leaf_geometry(&VmlLeafSizeCtx {
        shape,
        inh: &inh,
        props: &props,
        in_group: false,
        ux_to_pt: 1.0,
        uy_to_pt: 1.0,
        def_w,
        def_h,
        stroke_weight_pt: app.stroke_width_pt,
    })?;
    let local_rect = geom.rect;
    let width_pt = local_rect.width();
    let height_pt = local_rect.height();
    let (rotation_deg, flip_h, flip_v) = parse_vml_rotation_and_flip(&props);

    let (textbox_blocks, has_overflow, text_warp) = if has_tp {
        let fill_tup = (fill_color, fill_alpha, app.shape_fill.clone());
        let (blks, warp) = build_vml_textpath_blocks(
            shape,
            &inh,
            VmlTextpathCtx {
                part_id,
                width_pt,
                height_pt,
                fill: &fill_tup,
                stroke: &app,
                measurer: opts.measurer,
            },
        );
        app.fill_color = None;
        app.shape_fill = None;
        app.stroke_color = None;
        app.stroke_width_pt = 0.0;
        (blks, false, warp)
    } else {
        let valign = match props
            .get("v-text-anchor")
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("middle") => TextboxVAlign::Center,
            Some("bottom") => TextboxVAlign::Bottom,
            _ => TextboxVAlign::Top,
        };
        let (blks, ovf) = parse_vml_textbox(shape, width_pt, height_pt, valign, &mut opts);
        (blks, ovf, None)
    };

    let has_paint = app.fill_color.is_some()
        || app.shape_fill.is_some()
        || app.stroke_color.is_some();

    if textbox_blocks.is_empty() && embed_rel_id.is_none() && !has_paint {
        return None;
    }

    let (vector_path, style_extras) = if has_paint && !has_tp {
        let mut vp = geom.vector_path;
        let mut subs = geom.subpaths;
        if let Some(p) = &mut vp {
            apply_shape_rect_transform(p, local_rect, rotation_deg, flip_h, flip_v);
        }
        for sub in &mut subs {
            apply_shape_rect_transform(&mut sub.path, local_rect, rotation_deg, flip_h, flip_v);
        }
        let (head, tail) = parse_vml_arrows(&inh);
        let arrowheads = apply_arrowheads_with_specs(
            &mut vp,
            &mut subs,
            head,
            tail,
            app.stroke_color,
            app.stroke_width_pt,
        );
        let extras =
            build_style_extras_if_needed(&app, subs, arrowheads, CompositeTextboxOutput::default());
        (vp, extras)
    } else {
        (None, None)
    };

    let behind_doc = props
        .get("z-index")
        .and_then(|z| z.trim().parse::<i64>().ok())
        .is_some_and(|z| z < 0);
    let (rel_h, coord_h, rel_v, coord_v) =
        parse_vml_anchors_with_fallback(shape, &props, geom.default_left, geom.default_top);
    let wrap_kind = parse_vml_wrap_kind(shape);

    Some(VmlResolvedShape {
        unrotated_w: width_pt,
        unrotated_h: height_pt,
        behind_doc,
        rel_h,
        coord_h,
        rel_v,
        coord_v,
        wrap_kind,
        drawing: DrawingBox {
            node_id: pict.id,
            part_id: part_id.clone(),
            embed_rel_id,
            rect: local_rect,
            rotation_deg,
            flip_h,
            flip_v,
            opacity: 1.0,
            crop: parse_vml_imagedata_crop(shape),
            vector_path,
            fill_color: app.fill_color,
            stroke_color: app.stroke_color,
            stroke_width_pt: app.stroke_width_pt,
            textbox_blocks,
            image_effects: None,
            stroke_dash: app.stroke_dash,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: app.shape_fill,
            text_warp,
            style_extras,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use kurbo::{PathEl, Point, Rect};
    use rocx_contracts::{PartId, ShapeStrokeDash};
    use rocx_store::{
        OoxmlPackage, REL_TYPE_IMAGE, TargetMode, VML_NS, WML_NS, add_relationship,
        ensure_raw_part,
    };

    use super::{
        MAX_VML_GROUP_DEPTH, MAX_VML_PATH_COMMANDS, VmlFormulaEnv, parse_vml_path,
        resolve_vml_pict_shape,
    };
    use crate::drawing::DrawingResolveOptions;
    use crate::line_break::{LayoutOptions, layout_document_full};
    use crate::model::{BlockBox, DrawingBox, ShapeFill};
    use crate::shape_geom::ShapePathFillMode;
    use crate::text_effects::{
        TextOutlineCap, TextOutlineCompound, TextOutlineDash, TextOutlineJoin, TextWarpPreset,
    };
    use crate::tests::{build_test_pkg, bundled_measurer};
    use crate::theme::RgbColor;

    const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    const O_NS: &str = "urn:schemas-microsoft-com:office:office";
    const W10_NS: &str = "urn:schemas-microsoft-com:office:word";

    fn wrap_doc(body: &str) -> String {
        format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:v="{VML_NS}" xmlns:o="{O_NS}" xmlns:w10="{W10_NS}" xmlns:r="{R_NS}">
                <w:body>
                    {body}
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        )
    }

    fn layout_vml_doc(body: &str) -> crate::DocumentLayout {
        let pkg = build_test_pkg(
            &wrap_doc(body),
            &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        );
        layout_document_full(&pkg, &bundled_measurer(), None, &LayoutOptions::default())
            .expect("layout vml doc")
    }

    fn collect_page_drawings(layout: &crate::DocumentLayout) -> Vec<Arc<DrawingBox>> {
        let mut out = Vec::new();
        for p in layout.pages.iter() {
            for a in p.floating_anchors.iter() {
                if let Some(d) = &a.drawing {
                    out.push(Arc::clone(d));
                }
            }
            for col in p.columns.iter() {
                for blk in col.blocks.iter() {
                    if let BlockBox::Paragraph(para) = blk {
                        for line in para.lines.iter() {
                            for sp in line.spacers.iter() {
                                if let crate::InlineSpacerKind::InlineDrawing(Some(d)) = &sp.kind {
                                    out.push(Arc::clone(d));
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }

    #[test]
    fn vml_formulas_cover_all_operators() {
        let env = VmlFormulaEnv {
            adj: vec![500.0, 250.0],
            vars: vec![100.0, 200.0],
            width: 1000.0,
            height: 1000.0,
            xcenter: 500.0,
            ycenter: 500.0,
            pixel_w: 100.0,
            pixel_h: 100.0,
            pixel_lw: 1.0,
            line_drawn: 1.0,
        };
        let cases = [
            ("val #0", 500.0, 1e-6),
            ("sum @0 @1 50", 250.0, 1e-6),
            ("prod 10 20 4", 50.0, 1e-6),
            ("prod 10 20 0", 0.0, 1e-6),
            ("mid 100 300", 200.0, 1e-6),
            ("abs -42", 42.0, 1e-6),
            ("min 10 20", 10.0, 1e-6),
            ("max 10 20", 20.0, 1e-6),
            ("if 1 11 22", 11.0, 1e-6),
            ("if -1 11 22", 22.0, 1e-6),
            ("mod 3 4 12", 13.0, 1e-6),
            ("sqrt 81", 9.0, 1e-6),
            ("sqrt -9", 0.0, 1e-6),
            ("atan2 0 100", 90.0 * 65_536.0, 1e-3),
            ("sin 100 5898240", 100.0, 1e-3),
            ("cos 100 0", 100.0, 1e-3),
            ("tan 100 2949120", 100.0, 1e-3),
            ("tan 1e308 5242880", 0.0, 1e-3),
            ("sinatan2 100 0 10", 100.0, 1e-3),
            ("cosatan2 100 10 0", 100.0, 1e-3),
            ("sumangle 5898240 45 15", 120.0 * 65_536.0, 1e-3),
            ("ellipse 0 100 50", 50.0, 1e-3),
            ("ellipse 100 0 50", 0.0, 1e-3),
        ];
        for (eqn, exp, tol) in cases {
            assert!((env.eval_eqn(eqn) - exp).abs() < tol, "eqn {eqn}");
        }
    }

    #[test]
    fn vml_path_commands_cover_all_verbs_and_subpath_flags() {
        let env = VmlFormulaEnv {
            adj: vec![500.0, 250.0],
            vars: vec![100.0, 200.0],
            width: 1000.0,
            height: 1000.0,
            xcenter: 500.0,
            ycenter: 500.0,
            pixel_w: 100.0,
            pixel_h: 100.0,
            pixel_lw: 1.0,
            line_drawn: 1.0,
        };
        let path_str = "m,l0@0,200,200r100,0t50,50c100,100,200,100,300,200v10,10,20,20,30,0qb400,50,500,200x nf e \
            m100,100at0,0,1000,1000,500,0,1000,500wa0,0,1000,1000,1000,500,500,1000 ns e \
            ar0,0,1000,1000,500,0,0,500wr0,0,1000,1000,0,500,500,0ae500,500,200,200,0,5898240al500,500,200,200,0,-5898240e";
        let subs = parse_vml_path(
            path_str,
            &env,
            (0.0, 0.0),
            (1000.0, 1000.0),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        );
        assert!(subs.iter().any(|s| s.fill_mode == ShapePathFillMode::None && s.stroke));
        assert!(subs.iter().any(|s| s.fill_mode == ShapePathFillMode::Norm && !s.stroke));
        assert!(
            subs.iter()
                .any(|s| s.path.elements().iter().any(|e| matches!(e, PathEl::CurveTo(..))))
        );
        assert!(
            subs.iter()
                .any(|s| s.path.elements().iter().any(|e| matches!(e, PathEl::QuadTo(..))))
        );
        assert!(
            subs.iter()
                .any(|s| s.path.elements().iter().any(|e| matches!(e, PathEl::ClosePath)))
        );
    }

    #[test]
    fn vml_coordorigin_negative_and_hostile_zero_coordsize_and_overflow_bounds() {
        let env = VmlFormulaEnv::build(vec![0.0; 10], None, (100.0, 100.0), (-50.0, -50.0), 100.0, 100.0, 1.0);
        let subs = parse_vml_path(
            "m-50,-50 l50,50 e",
            &env,
            (-50.0, -50.0),
            (100.0, 100.0),
            Rect::new(0.0, 0.0, 200.0, 100.0),
        );
        assert_eq!(subs.len(), 1);
        let els = subs[0].path.elements();
        assert_eq!(els[0], PathEl::MoveTo(Point::new(0.0, 0.0)));
        assert_eq!(els[1], PathEl::LineTo(Point::new(200.0, 100.0)));

        // Hostile coordsize="0,0" must return empty safely without NaN/Inf.
        assert!(
            parse_vml_path(
                "m0,0l100,100e",
                &env,
                (0.0, 0.0),
                (0.0, 0.0),
                Rect::new(0.0, 0.0, 100.0, 100.0),
            )
            .is_empty()
        );

        // Hostile huge path command count is bounded by MAX_VML_PATH_COMMANDS.
        let mut huge = String::from("m0,0");
        for i in 0..(MAX_VML_PATH_COMMANDS + 500) {
            huge.push_str(&format!("l{},10", i % 100));
        }
        huge.push('e');
        let bounded = parse_vml_path(
            &huge,
            &env,
            (0.0, 0.0),
            (100.0, 100.0),
            Rect::new(0.0, 0.0, 100.0, 100.0),
        );
        assert_eq!(bounded.len(), 1);
        assert!(bounded[0].path.elements().len() <= MAX_VML_PATH_COMMANDS + 2);
    }

    #[test]
    fn vml_shapetype_inheritance_from_earlier_pict_and_override() {
        let body = r##"
            <w:p><w:r><w:pict>
                <v:shapetype id="_x0000_t5" coordsize="21600,21600" adj="10800" path="m@0,l,21600r21600,xe" fillcolor="#FF0000" strokecolor="#0000FF">
                    <v:formulas>
                        <v:f eqn="val #0"/>
                    </v:formulas>
                </v:shapetype>
                <v:rect style="width:10pt;height:10pt" filled="f" stroked="f"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:shape id="Tri1" type="#_x0000_t5" adj="5400" style="width:100pt;height:80pt" fillcolor="#00FF00"/>
            </w:pict></w:r></w:p>
        "##;
        let layout = layout_vml_doc(body);
        let drawings = collect_page_drawings(&layout);
        assert_eq!(drawings.len(), 1);
        let d = &drawings[0];
        assert_eq!(d.fill_color, Some(RgbColor::new(0, 255, 0)));
        assert_eq!(d.stroke_color, Some(RgbColor::new(0, 0, 255)));
        let vp = d.vector_path.as_ref().expect("inherited path");
        // Vertex 0 is at (@0/21600)*100 = 25pt relative to d.rect origin.
        assert_eq!(
            vp.elements()[0],
            PathEl::MoveTo(Point::new(d.rect.x0 + 25.0, d.rect.y0))
        );
    }

    #[test]
    fn vml_line_polyline_arc_curve_and_arrowheads_layout() {
        let body = r##"
            <w:p><w:r><w:pict>
                <v:line style="position:absolute;flip:y" from="10pt,20pt" to="110pt,70pt" strokecolor="#112233" strokeweight="2pt">
                    <v:stroke dashstyle="longdash" endcap="round" joinstyle="bevel" linestyle="thickThin" startarrow="oval" startarrowwidth="narrow" startarrowlength="short" endarrow="classic" endarrowwidth="wide" endarrowlength="long"/>
                </v:line>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:polyline points="0,0 100,50 200,0" coordsize="200,100" style="width:120pt;height:60pt" filled="f" strokecolor="#445566"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:arc style="width:80pt;height:80pt" startAngle="0" endAngle="90" filled="t" fillcolor="#AABBCC" strokecolor="#111111"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:curve style="position:absolute" from="0pt,40pt" control1="20pt,0pt" control2="60pt,80pt" to="80pt,40pt" strokecolor="#990000"/>
            </w:pict></w:r></w:p>
        "##;
        let layout = layout_vml_doc(body);
        let drawings = collect_page_drawings(&layout);
        assert_eq!(drawings.len(), 4);

        // Anchors are collected before inline drawings: [line, curve, polyline, arc].
        let line = &drawings[0];
        assert!(line.flip_v);
        assert_eq!(line.stroke_dash, ShapeStrokeDash::Dash);
        let ex = line.style_extras.as_ref().expect("line extras");
        assert_eq!(ex.stroke_prst_dash, Some(TextOutlineDash::LgDash));
        assert_eq!(ex.stroke_cap, TextOutlineCap::Round);
        assert_eq!(ex.stroke_join, TextOutlineJoin::Bevel);
        assert_eq!(ex.stroke_compound, TextOutlineCompound::ThickThin);
        assert_eq!(ex.arrowheads.len(), 2);

        // 2. Curve (anchored)
        let curve = &drawings[1];
        let curve_vp = curve.vector_path.as_ref().expect("curve path");
        assert!(curve_vp.elements().iter().any(|e| matches!(e, PathEl::CurveTo(..))));

        // 3. Polyline (inline)
        let poly = &drawings[2];
        assert!((poly.rect.width() - 120.0).abs() < 0.1);
        let poly_vp = poly.vector_path.as_ref().expect("poly path");
        assert_eq!(poly_vp.elements().len(), 3);

        // 4. Arc with pie fill + open stroke subpaths (inline)
        let arc = &drawings[3];
        assert_eq!(arc.fill_color, Some(RgbColor::new(0xAA, 0xBB, 0xCC)));
        let arc_ex = arc.style_extras.as_ref().expect("arc subpaths");
        assert_eq!(arc_ex.subpaths.len(), 2);
        assert_eq!(arc_ex.subpaths[0].fill_mode, ShapePathFillMode::Norm);
        assert!(!arc_ex.subpaths[0].stroke);
        assert_eq!(arc_ex.subpaths[1].fill_mode, ShapePathFillMode::None);
        assert!(arc_ex.subpaths[1].stroke);
    }

    #[test]
    fn vml_nested_group_composes_transforms_and_bounds_depth() {
        let body = r##"
            <w:p><w:r><w:pict>
                <v:group style="position:absolute;margin-left:10pt;margin-top:20pt;width:200pt;height:100pt;rotation:90" coordorigin="0,0" coordsize="200,100">
                    <v:rect style="left:0;top:0;width:100;height:50" fillcolor="#FF0000"/>
                    <v:group style="left:100;top:50;width:100;height:50" coordorigin="0,0" coordsize="100,50">
                        <v:oval style="left:0;top:0;width:100;height:50" fillcolor="#00FF00"/>
                    </v:group>
                </v:group>
            </w:pict></w:r></w:p>
        "##;
        let layout = layout_vml_doc(body);
        let drawings = collect_page_drawings(&layout);
        assert_eq!(drawings.len(), 1);
        let g = &drawings[0];
        assert_eq!(g.diagram_shapes.len(), 2);
        assert_eq!(g.diagram_shapes[0].fill_color, Some(RgbColor::new(255, 0, 0)));
        assert_eq!(g.diagram_shapes[1].fill_color, Some(RgbColor::new(0, 255, 0)));

        // Hostile nesting > MAX_VML_GROUP_DEPTH terminates cleanly without overflow.
        let mut deep_xml = String::from(r#"<w:p><w:r><w:pict>"#);
        for _ in 0..(MAX_VML_GROUP_DEPTH + 5) {
            deep_xml.push_str(r#"<v:group style="width:100pt;height:100pt" coordsize="100,100">"#);
        }
        deep_xml.push_str(r#"<v:rect style="left:0;top:0;width:50;height:50" fillcolor="red"/>"#);
        for _ in 0..(MAX_VML_GROUP_DEPTH + 5) {
            deep_xml.push_str("</v:group>");
        }
        deep_xml.push_str("</w:pict></w:r></w:p>");
        let deep_layout = layout_vml_doc(&deep_xml);
        assert!(collect_page_drawings(&deep_layout).is_empty());
    }

    #[test]
    fn vml_body_textpath_wordart_and_fill_variants_resolve() {
        let tiny_png: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let doc_xml = wrap_doc(
            r##"
            <w:p><w:r><w:pict>
                <v:shapetype id="_x0000_t144" o:spt="144" path="al10800,10800,10800,10800,0,11796480e"/>
                <v:shape id="BodyWordArt" type="#_x0000_t144" style="width:240pt;height:90pt;rotation:15" fillcolor="#FF0000" strokecolor="#0000FF" strokeweight="1pt">
                    <v:fill type="gradient" color2="#FFFF00" angle="90" colors="0 red;32768f yellow;65536f blue"/>
                    <v:shadow on="t" color="#333333" offset="2pt,2pt"/>
                    <v:textpath style="font-family:&quot;Arial&quot;;font-size:28pt;font-weight:bold;font-style:italic" string="HELLO VML"/>
                </v:shape>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:rect style="width:100pt;height:50pt" fillcolor="#112233" stroked="f">
                    <v:fill type="pattern" r:id="rId3" color2="#FFFFFF" opacity="0.8"/>
                </v:rect>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:oval style="width:80pt;height:80pt" stroked="f">
                    <v:fill type="gradientRadial" color="#FF0000" color2="#0000FF" focusposition="50%,50%" opacity="0.9" o:opacity2="0.4"/>
                </v:oval>
            </w:pict></w:r></w:p>
        "##,
        );
        let mut pkg = build_test_pkg(
            &doc_xml,
            &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        );
        let doc_part = PartId::new("word/document.xml").expect("doc part");
        let pat_part = PartId::new("word/media/pat.png").expect("pat part");
        let _ = ensure_raw_part(&mut pkg, pat_part, "image/png", tiny_png);
        let rid = add_relationship(
            &mut pkg,
            Some(&doc_part),
            REL_TYPE_IMAGE,
            "media/pat.png",
            TargetMode::Internal,
        )
        .expect("add pat rel");
        assert_eq!(rid, "rId3");
        let layout = layout_document_full(&pkg, &bundled_measurer(), None, &LayoutOptions::default())
            .expect("layout wordart and fills");
        let drawings = collect_page_drawings(&layout);
        assert_eq!(drawings.len(), 3);

        // 1. Body-level WordArt
        let wa = &drawings[0];
        assert!(wa.vector_path.is_none(), "WordArt guide path must not fill background");
        assert!((wa.rotation_deg - 15.0).abs() < 0.1);
        assert_eq!(wa.text_warp.as_ref().map(|w| w.preset), Some(TextWarpPreset::ArchUp));
        assert_eq!(wa.textbox_blocks.len(), 1);
        let BlockBox::Paragraph(p) = &wa.textbox_blocks[0] else {
            panic!("expected ParagraphBox for WordArt");
        };
        let run = &p.lines[0].runs[0];
        assert!(run.text_effects().is_some());

        // 2. Pattern fill
        let pat = &drawings[1];
        assert!(matches!(
            pat.shape_fill.as_deref(),
            Some(ShapeFill::VmlPatternImage { .. })
        ));

        // 3. Radial gradient
        let rad = &drawings[2];
        assert!(matches!(
            rad.shape_fill.as_deref(),
            Some(ShapeFill::RadialGradient { center_x, center_y, .. })
                if (*center_x - 0.5).abs() < 1e-4 && (*center_y - 0.5).abs() < 1e-4
        ));
    }

    #[test]
    fn vml_header_textpath_still_skipped_in_shape_resolver_and_roundrect_arcsize_scales() {
        let pkg = OoxmlPackage::new_blank();
        let hdr_part = PartId::new("word/header1.xml").expect("hdr part");
        let doc_part = PartId::new("word/document.xml").expect("doc part");
        let doc_xml = wrap_doc(
            r#"<w:p><w:r><w:pict><v:shape style="width:100pt;height:40pt"><v:textpath string="WM"/></v:shape></w:pict></w:r></w:p>"#,
        );
        let body_pkg = build_test_pkg(
            &doc_xml,
            &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        );
        let root = &body_pkg.part(&doc_part).expect("doc part").root;
        let pict = crate::drawing::find_descendant_named(root, "pict").expect("pict");
        // In header part, textpath is treated as watermark and skipped.
        assert!(
            resolve_vml_pict_shape(pict, &hdr_part, Some(&pkg), DrawingResolveOptions::default())
                .is_none()
        );
        // In body part, textpath resolves.
        assert!(
            resolve_vml_pict_shape(pict, &doc_part, Some(&pkg), DrawingResolveOptions::default())
                .is_some()
        );

        let rr_layout = layout_vml_doc(
            r##"<w:p><w:r><w:pict><v:roundrect style="width:100pt;height:60pt" arcsize="32768f" fillcolor="#123456"/></w:pict></w:r></w:p>"##,
        );
        let rr_drawings = collect_page_drawings(&rr_layout);
        assert_eq!(rr_drawings.len(), 1);
        assert!(rr_drawings[0].vector_path.is_some());
    }

    #[test]
    fn vml_dashstyle_arrow_and_spt_mapping_tables() {
        use super::{map_vml_arrow_kind, map_vml_dashstyle, map_vml_spt_to_warp};
        let expected_dashes = [
            ("solid", ShapeStrokeDash::Solid, None),
            ("shortdash", ShapeStrokeDash::Dash, Some(TextOutlineDash::SysDash)),
            ("shortdot", ShapeStrokeDash::Dot, Some(TextOutlineDash::SysDot)),
            ("shortdashdot", ShapeStrokeDash::DashDot, Some(TextOutlineDash::SysDashDot)),
            ("shortdashdotdot", ShapeStrokeDash::DashDot, Some(TextOutlineDash::SysDashDotDot)),
            ("dot", ShapeStrokeDash::Dot, Some(TextOutlineDash::Dot)),
            ("dash", ShapeStrokeDash::Dash, Some(TextOutlineDash::Dash)),
            ("longdash", ShapeStrokeDash::Dash, Some(TextOutlineDash::LgDash)),
            ("dashdot", ShapeStrokeDash::DashDot, Some(TextOutlineDash::DashDot)),
            ("longdashdot", ShapeStrokeDash::DashDot, Some(TextOutlineDash::LgDashDot)),
            ("longdashdotdot", ShapeStrokeDash::DashDot, Some(TextOutlineDash::LgDashDotDot)),
        ];
        for (name, sd, od) in expected_dashes {
            let mapped = map_vml_dashstyle(name, 2.0);
            assert_eq!(mapped.shape_dash, sd, "dashstyle {name}");
            assert_eq!(mapped.outline_dash, od, "outline dash {name}");
            assert!(mapped.custom_dash.is_none());
        }
        let custom = map_vml_dashstyle("3 1 1 1", 2.0);
        assert_eq!(custom.custom_dash, Some((vec![6.0, 2.0, 2.0, 2.0], 0.0)));

        for (raw, exp) in [
            ("block", Some("triangle")),
            ("classic", Some("stealth")),
            ("diamond", Some("diamond")),
            ("oval", Some("oval")),
            ("open", Some("open")),
            ("none", None),
        ] {
            assert_eq!(map_vml_arrow_kind(raw), exp);
        }

        assert_eq!(map_vml_spt_to_warp(136), Some(TextWarpPreset::Plain));
        assert_eq!(map_vml_spt_to_warp(145), Some(TextWarpPreset::ArchDown));
        assert_eq!(map_vml_spt_to_warp(174), Some(TextWarpPreset::CanUp));
    }

    #[test]
    fn vml_tile_frame_grouped_content_and_hostile_shapes_resolve() {

        let tiny_png: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let doc_xml = wrap_doc(
            r##"
            <w:p><w:r><w:pict>
                <v:polyline points="10pt,20pt,50pt,60pt,90pt,20pt" style="position:absolute" filled="f">
                    <v:stroke color="#223344" weight="3pt" linestyle="triple" endcap="square" joinstyle="miter" miterlimit="6" startarrow="block" endarrow="open"/>
                </v:polyline>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:rect style="width:60pt;height:40pt;rotation:-30;flip:xy" stroked="f">
                    <v:fill type="tile" r:embed="rId3" opacity="0.7"/>
                    <v:textbox><w:txbxContent><w:p><w:r><w:t>Tiled</w:t></w:r></w:p></w:txbxContent></v:textbox>
                </v:rect>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:oval style="width:60pt;height:40pt">
                    <v:fill type="frame" r:id="rId3"/>
                    <v:stroke on="f"/>
                </v:oval>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:group style="width:160pt;height:80pt" coordsize="160,80">
                    <v:shape type="#_x0000_t145" o:spt="145" style="left:0;top:0;width:80;height:40" fillcolor="#0055AA">
                        <v:textpath string="GRP" style="font-family:Arial;font-size:18pt"/>
                    </v:shape>
                    <v:rect style="left:80;top:0;width:80;height:40" fillcolor="#EEEEEE">
                        <v:textbox><w:txbxContent><w:p><w:r><w:t>Box</w:t></w:r></w:p></w:txbxContent></v:textbox>
                    </v:rect>
                    <v:shape style="left:0;top:40;width:80;height:40" filled="f" stroked="f">
                        <v:imagedata r:id="rId3" cropleft="16384f"/>
                    </v:shape>
                </v:group>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:shape style="width:50pt;height:50pt" path="xyz???" filled="f" stroked="f"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:polyline points="10,20" style="width:50pt;height:50pt"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:arc style="width:40pt;height:40pt" startAngle="NaN" endAngle="Infinity" strokecolor="#111111"/>
            </w:pict></w:r></w:p>
        "##,
        );
        let mut pkg = build_test_pkg(
            &doc_xml,
            &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        );
        let doc_part = PartId::new("word/document.xml").expect("doc part");
        let img_part = PartId::new("word/media/tile.png").expect("tile part");
        let _ = ensure_raw_part(&mut pkg, img_part, "image/png", tiny_png);
        let rid = add_relationship(
            &mut pkg,
            Some(&doc_part),
            REL_TYPE_IMAGE,
            "media/tile.png",
            TargetMode::Internal,
        )
        .expect("add tile rel");
        assert_eq!(rid, "rId3");
        let layout = layout_document_full(&pkg, &bundled_measurer(), None, &LayoutOptions::default())
            .expect("layout edge cases");
        let drawings = collect_page_drawings(&layout);
        // Hostile shapes (unfilled+unstroked invalid path, 1-point polyline) are skipped; remaining 5 resolve.
        assert_eq!(drawings.len(), 5);

        let poly = &drawings[0];
        let p_ex = poly.style_extras.as_ref().expect("poly extras");
        assert_eq!(p_ex.stroke_compound, TextOutlineCompound::Triple);
        assert_eq!(p_ex.stroke_cap, TextOutlineCap::Square);
        assert_eq!(p_ex.stroke_join, TextOutlineJoin::Miter { limit: 6.0 });
        assert_eq!(p_ex.arrowheads.len(), 2);

        let tiled = &drawings[1];
        assert!((tiled.rotation_deg - 330.0).abs() < 0.1);
        assert!(tiled.flip_h && tiled.flip_v);
        assert!(!tiled.textbox_blocks.is_empty());
        assert!(matches!(
            tiled.shape_fill.as_deref(),
            Some(ShapeFill::Blip { tile: true, .. })
        ));

        let framed = &drawings[2];
        assert!(framed.stroke_color.is_none());
        assert!(matches!(
            framed.shape_fill.as_deref(),
            Some(ShapeFill::Blip { tile: false, .. })
        ));

        let grp = &drawings[3];
        assert_eq!(grp.diagram_shapes.len(), 3);
        assert_eq!(
            grp.diagram_shapes[0].text_warp.as_ref().map(|w| w.preset),
            Some(TextWarpPreset::ArchDown)
        );
        assert!(
            !grp.diagram_shapes[1]
                .style_extras
                .as_ref()
                .expect("grp box extras")
                .composite_textbox_blocks
                .is_empty()
        );
        let img = grp.diagram_shapes[2].image.as_ref().expect("grp image");
        assert!((img.crop.left - 0.25).abs() < 1e-4);
    }

    #[test]
    fn vml_path_multi_contour_subpaths_preserve_nf_ns_and_hole_contours() {
        let env = VmlFormulaEnv::build(
            vec![0.0; 10],
            None,
            (100.0, 100.0),
            (0.0, 0.0),
            100.0,
            100.0,
            1.0,
        );
        let rect = Rect::new(0.0, 0.0, 100.0, 100.0);

        // 1. `nf` before two `m` contours inside a single `e`-delimited subpath
        let subs_nf_lead = parse_vml_path(
            "nf m0,0 l100,0 l100,100 x m20,20 l80,20 l80,80 x e",
            &env,
            (0.0, 0.0),
            (100.0, 100.0),
            rect,
        );
        assert_eq!(subs_nf_lead.len(), 1);
        assert_eq!(subs_nf_lead[0].fill_mode, ShapePathFillMode::None);
        let move_count = subs_nf_lead[0]
            .path
            .elements()
            .iter()
            .filter(|e| matches!(e, PathEl::MoveTo(_)))
            .count();
        assert_eq!(move_count, 2);

        // 2. Closed outer + inner hole contour with trailing `nf` before `e`
        let subs_hole_trail = parse_vml_path(
            "m0,0 l100,0 l100,100 l0,100 x m20,20 l20,80 l80,80 l80,20 x nf e",
            &env,
            (0.0, 0.0),
            (100.0, 100.0),
            rect,
        );
        assert_eq!(subs_hole_trail.len(), 1);
        assert_eq!(subs_hole_trail[0].fill_mode, ShapePathFillMode::None);
        let hole_moves = subs_hole_trail[0]
            .path
            .elements()
            .iter()
            .filter(|e| matches!(e, PathEl::MoveTo(_)))
            .count();
        let hole_closes = subs_hole_trail[0]
            .path
            .elements()
            .iter()
            .filter(|e| matches!(e, PathEl::ClosePath))
            .count();
        assert_eq!(hole_moves, 2);
        assert_eq!(hole_closes, 2);

        // 3. Multi-contour `ns` subpath preserves `!stroke` across two `m` contours before `e`
        let subs_ns_multi = parse_vml_path(
            "m0,0 l100,0 l100,100 x m20,20 l80,20 l80,80 x ns e",
            &env,
            (0.0, 0.0),
            (100.0, 100.0),
            rect,
        );
        assert_eq!(subs_ns_multi.len(), 1);
        assert!(!subs_ns_multi[0].stroke);
        let ns_moves = subs_ns_multi[0]
            .path
            .elements()
            .iter()
            .filter(|e| matches!(e, PathEl::MoveTo(_)))
            .count();
        assert_eq!(ns_moves, 2);
    }

    #[test]
    fn vml_wrap_style_css_does_not_enable_page_wrap_and_rotated_group_image_preserves_unrotated_rect() {
        let tiny_png: Vec<u8> = vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let doc_xml = wrap_doc(
            r##"
            <w:p><w:r><w:pict>
                <v:rect id="CssWrapOnly" style="position:absolute;width:80pt;height:40pt;mso-wrap-style:square" fillcolor="#AABBCC"/>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:rect id="W10Wrap" style="position:absolute;width:80pt;height:40pt" fillcolor="#AABBCC">
                    <w10:wrap type="square"/>
                </v:rect>
            </w:pict></w:r></w:p>
            <w:p><w:r><w:pict>
                <v:group style="width:120pt;height:80pt" coordsize="120,80">
                    <v:shape style="left:20;top:20;width:40;height:20;rotation:45" fillcolor="#DDEEFF" strokecolor="#112233">
                        <v:imagedata r:id="rId3"/>
                    </v:shape>
                </v:group>
            </w:pict></w:r></w:p>
        "##,
        );
        let mut pkg = build_test_pkg(
            &doc_xml,
            &format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#),
            &format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#),
            None,
            None,
        );
        let doc_part = PartId::new("word/document.xml").expect("doc part");
        let img_part = PartId::new("word/media/img.png").expect("img part");
        let _ = ensure_raw_part(&mut pkg, img_part, "image/png", tiny_png);
        let rid = add_relationship(
            &mut pkg,
            Some(&doc_part),
            REL_TYPE_IMAGE,
            "media/img.png",
            TargetMode::Internal,
        )
        .expect("add img rel");
        assert_eq!(rid, "rId3");

        let root = &pkg.part(&doc_part).expect("doc").root;
        let mut picts = Vec::new();
        let mut stack = vec![root];
        while let Some(el) = stack.pop() {
            if el.local_name.as_ref() == "pict" {
                picts.push(el);
            } else {
                for ch in el.children.iter().rev() {
                    if let rocx_store::OoxmlNode::Element(ce) = ch {
                        stack.push(ce);
                    }
                }
            }
        }
        assert_eq!(picts.len(), 3);
        let r0 = resolve_vml_pict_shape(picts[0], &doc_part, Some(&pkg), DrawingResolveOptions::default()).unwrap();
        assert_eq!(r0.wrap_kind, crate::drawing::DrawingWrapKind::None);
        let r1 = resolve_vml_pict_shape(picts[1], &doc_part, Some(&pkg), DrawingResolveOptions::default()).unwrap();
        assert_eq!(r1.wrap_kind, crate::drawing::DrawingWrapKind::Square);
        let r2 = resolve_vml_pict_shape(picts[2], &doc_part, Some(&pkg), DrawingResolveOptions::default()).unwrap();
        let ds = &r2.drawing.diagram_shapes[0];
        let img = ds.image.as_ref().expect("grouped image");
        let ir = img.unrotated_image_rect.expect("unrotated_image_rect");
        assert!((ir.width() - 40.0).abs() < 1e-4);
        assert!((ir.height() - 20.0).abs() < 1e-4);
        assert!(ds.rect.width() > 42.0, "shape.rect holds rotated AABB");
    }
}

