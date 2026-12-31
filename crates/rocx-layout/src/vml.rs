#![forbid(unsafe_code)]

//! Legacy VML (ECMA-376 Part 4) `<w:pict>` layout resolution:
//! `v:shape`, `v:rect`, `v:roundrect`, `v:oval`, `v:line`, `v:polyline`, `v:arc`, `v:curve`,
//! nested `v:group`, body-level `v:textpath` WordArt, bounded `path` + `v:formulas`,
//! `v:shapetype` inheritance, CSS `rotation`/`flip`, `v:fill`, and `v:stroke` with arrowheads.

use std::collections::BTreeMap;
use std::sync::Arc;

use kurbo::{Affine, Arc as KurboArc, BezPath, Point, Rect};
use rocx_contracts::{NodeId, PartId, ShapeStrokeDash};
use rocx_fonts::Script;
use rocx_fonts::{
    FontFallbackSpec, FontKey, GlyphSynthesis, ShapingOptions, TextMeasurer, VerticalLayoutMode,
    VerticalRunOrientation,
};
use rocx_store::{OoxmlElement, OoxmlNode, OoxmlPackage};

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

mod next_cmd;

mod vml_operations;
pub(crate) use self::vml_operations::parse_vml_color_attr;
use self::vml_operations::{
    attr_ci, build_vml_leaf_geometry, find_primary_vml_element, is_vml_drawable_tag, is_vml_false,
    is_vml_true, is_vml_watermark_shape, parse_len_in_unit_space, parse_pair_in_space,
    parse_vml_adj_list, parse_vml_arrows, parse_vml_coord_space, parse_vml_frac, parse_vml_path,
    parse_vml_rotation_and_flip, read_style_size, resolve_vml_fill, resolve_vml_stroke,
    token_has_css_unit,
};
#[cfg(test)]
use self::vml_operations::{map_vml_arrow_kind, map_vml_dashstyle};

mod vml_textpath_blocks;
#[cfg(test)]
use self::vml_textpath_blocks::map_vml_spt_to_warp;
use self::vml_textpath_blocks::{
    build_vml_arc_geom, build_vml_curve_geom, build_vml_line_geom, build_vml_polyline_geom,
    build_vml_shape_geom, build_vml_textpath_blocks,
};

mod vml_group_leaf;
pub(crate) use self::vml_group_leaf::resolve_vml_pict_shape;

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
                self.by_id.entry(id.trim().to_owned()).or_insert(el);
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
            fallback_stroke: if shape_stroke.is_some() {
                st_stroke
            } else {
                None
            },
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

struct VmlDashSpec {
    shape_dash: ShapeStrokeDash,
    outline_dash: Option<TextOutlineDash>,
    custom_dash: Option<(Vec<f32>, f32)>,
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
                let val = attr_str(f_node, "eqn").map_or(0.0, |eqn| env.eval_eqn(eqn));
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
            _ => <f64 as lexical_parse_float::FromLexical>::from_lexical(t.as_bytes())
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

struct VmlTextpathCtx<'a> {
    part_id: &'a PartId,
    width_pt: f64,
    height_pt: f64,
    fill: &'a (Option<RgbColor>, f32, Option<Box<ShapeFill>>),
    stroke: &'a ShapeAppearance<'a>,
    measurer: Option<&'a dyn TextMeasurer>,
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

#[cfg(test)]
mod tests;
