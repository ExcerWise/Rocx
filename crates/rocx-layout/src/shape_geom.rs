//! DrawingML shape geometry evaluation: bounded guide formulas (`avLst`/`gdLst`),
//! complete `custGeom` (`arcTo`, per-subpath `fill`/`stroke`), parametric preset geometries,
//! and generalized open-path arrowhead generation.

use std::collections::BTreeMap;

use kurbo::{
    Affine, Arc as KurboArc, BezPath, Ellipse, PathEl, Point, Rect, RoundedRect, Shape as _,
};
use rocx_contracts::ShapeStrokeDash;
use rocx_store::{OoxmlElement, OoxmlNode};

use crate::limits::MAX_SHAPE_POINTS;
use crate::smartart::DiagramShapeBox;
use crate::theme::RgbColor;

const MAX_GUIDE_FORMULAS: usize = 256;
const MAX_CUST_PATHS: usize = 64;
const MAX_SHAPE_STAR_POINTS: usize = 64;

/// OOXML `<a:path fill="..."/>` shading mode (`ST_PathFillMode`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ShapePathFillMode {
    #[default]
    Norm = 0,
    None = 1,
    Lighten = 2,
    LightenLess = 3,
    Darken = 4,
    DarkenLess = 5,
}

impl ShapePathFillMode {
    #[must_use]
    pub fn from_ooxml(raw: Option<&str>) -> Self {
        match raw.map(str::trim) {
            Some("none") => Self::None,
            Some("lighten") => Self::Lighten,
            Some("lightenLess") => Self::LightenLess,
            Some("darken") => Self::Darken,
            Some("darkenLess") => Self::DarkenLess,
            _ => Self::Norm,
        }
    }
}

/// Single evaluated subpath from `<a:custGeom>` with its own fill mode and stroke toggle.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeSubpath {
    pub path: BezPath,
    pub fill_mode: ShapePathFillMode,
    pub stroke: bool,
}

/// Bounded DrawingML formula environment (`avLst` + `gdLst` up to 256 guides).
#[derive(Debug, Clone)]
pub(crate) struct GuideEnv {
    w: f64,
    h: f64,
    vars: BTreeMap<String, f64>,
    evaluated: usize,
}

impl GuideEnv {
    #[must_use]
    pub fn new(w: f64, h: f64) -> Self {
        Self {
            w: sanitize_finite(w),
            h: sanitize_finite(h),
            vars: BTreeMap::new(),
            evaluated: 0,
        }
    }

    pub fn eval_gd_list(&mut self, list_el: &OoxmlElement) {
        for child in &list_el.children {
            if self.evaluated >= MAX_GUIDE_FORMULAS {
                break;
            }
            let OoxmlNode::Element(gd) = child else {
                continue;
            };
            if gd.local_name.as_ref() != "gd" {
                continue;
            }
            let Some(name) = attr_local_str(gd, "name") else {
                continue;
            };
            let Some(fmla) = attr_local_str(gd, "fmla") else {
                continue;
            };
            let val = self.eval_fmla(fmla);
            self.vars.insert(name.trim().to_owned(), val);
            self.evaluated += 1;
        }
    }

    #[must_use]
    pub fn resolve(&self, raw: &str) -> f64 {
        let tok = raw.trim();
        if let Some(v) = self.vars.get(tok) {
            return *v;
        }
        if let Some(v) = self.resolve_builtin(tok) {
            return v;
        }
        <f64 as lexical_parse_float::FromLexical>::from_lexical(tok.as_bytes())
            .ok()
            .filter(|v| v.is_finite())
            .unwrap_or(0.0)
    }

    fn resolve_builtin(&self, tok: &str) -> Option<f64> {
        let (w, h) = (self.w, self.h);
        match tok {
            "l" | "t" => Some(0.0),
            "r" | "w" => Some(w),
            "b" | "h" => Some(h),
            "hc" => Some(w * 0.5),
            "vc" => Some(h * 0.5),
            "ss" => Some(w.min(h)),
            "ls" => Some(w.max(h)),
            "cd" => Some(21_600_000.0),
            "cd2" => Some(10_800_000.0),
            "cd4" => Some(5_400_000.0),
            "cd8" => Some(2_700_000.0),
            "3cd4" => Some(16_200_000.0),
            "3cd8" => Some(8_100_000.0),
            "5cd8" => Some(13_500_000.0),
            "7cd8" => Some(18_900_000.0),
            _ => resolve_fraction_var(tok, w, h),
        }
    }

    /// Evaluates one OOXML guide formula (`op a1 [a2 [a3]]`), guarding div-by-zero, NaN, and Inf.
    #[must_use]
    pub fn eval_fmla(&self, fmla: &str) -> f64 {
        let mut parts = fmla.split_whitespace();
        let Some(op) = parts.next() else {
            return 0.0;
        };
        let a = parts.next().map_or(0.0, |t| self.resolve(t));
        let b = parts.next().map_or(0.0, |t| self.resolve(t));
        let c = parts.next().map_or(0.0, |t| self.resolve(t));
        let res = eval_guide_op(op, a, b, c);
        sanitize_finite(res)
    }
}

mod path;
use self::path::{adj_value, eval_guide_op, resolve_fraction_var, sanitize_finite};
pub(crate) use self::path::{
    apply_shape_rect_transform, build_custom_geometry, build_preset_bez_path_with_guides,
    closed_polygon_path,
};

mod arc_callout_connector;
pub(crate) use self::arc_callout_connector::{apply_open_path_arrowheads, parse_line_end_arrow};
use self::arc_callout_connector::{
    attr_local_str, build_arc_callout_connector_path, find_child_local,
};

struct CustomPathScale<'a> {
    env: &'a GuideEnv,
    ox: f64,
    oy: f64,
    sx: f64,
    sy: f64,
}

/// Line end specification (`<a:headEnd>` / `<a:tailEnd>`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LineEndArrowSpec<'a> {
    pub kind: &'a str,
    pub width_mult: f64,
    pub len_mult: f64,
}

struct PathEndpointTangent {
    point: Point,
    dir: (f64, f64),
}

struct PathEndTangents {
    start: PathEndpointTangent,
    end: PathEndpointTangent,
}

#[cfg(test)]
mod tests;
