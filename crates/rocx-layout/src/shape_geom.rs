//! DrawingML shape geometry evaluation: bounded guide formulas (`avLst`/`gdLst`),
//! complete `custGeom` (`arcTo`, per-subpath `fill`/`stroke`), parametric preset geometries,
//! and generalized open-path arrowhead generation.

use std::collections::BTreeMap;

use kurbo::{Affine, Arc as KurboArc, BezPath, Ellipse, PathEl, Point, Rect, RoundedRect, Shape as _};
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
        fast_float2::parse::<f64, _>(tok)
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

fn resolve_fraction_var(tok: &str, w: f64, h: f64) -> Option<f64> {
    if let Some(rest) = tok.strip_prefix("ssd") {
        let div = rest.parse::<u32>().ok().filter(|&d| (2..=1000).contains(&d))?;
        return Some(w.min(h) / f64::from(div));
    }
    if let Some(rest) = tok.strip_prefix("wd") {
        let div = rest.parse::<u32>().ok().filter(|&d| (2..=1000).contains(&d))?;
        return Some(w / f64::from(div));
    }
    if let Some(rest) = tok.strip_prefix("hd") {
        let div = rest.parse::<u32>().ok().filter(|&d| (2..=1000).contains(&d))?;
        return Some(h / f64::from(div));
    }
    None
}

fn eval_guide_op(op: &str, x: f64, y: f64, z: f64) -> f64 {
    let ang_rad = |deg60k: f64| (deg60k / 60_000.0).to_radians();
    match op {
        "val" => x,
        "*/" => safe_div(x * y, z),
        "+-" => (x + y) - z,
        "+/" => safe_div(x + y, z),
        "?:" => if x > 0.0 { y } else { z },
        "abs" => x.abs(),
        "at2" => y.atan2(x).to_degrees() * 60_000.0,
        "cat2" => x * (z.atan2(y)).cos(),
        "cos" => x * ang_rad(y).cos(),
        "max" => x.max(y),
        "min" => x.min(y),
        "mod" => (x * x + y * y + z * z).sqrt(),
        "pin" => y.clamp(x.min(z), x.max(z)),
        "sat2" => x * (z.atan2(y)).sin(),
        "sin" => x * ang_rad(y).sin(),
        "sqrt" => if x > 0.0 { x.sqrt() } else { 0.0 },
        "tan" => {
            let t = ang_rad(y).tan();
            if t.is_finite() { x * t } else { 0.0 }
        }
        _ => 0.0,
    }
}

fn safe_div(num: f64, den: f64) -> f64 {
    if den.abs() <= 1e-12 { 0.0 } else { num / den }
}

fn sanitize_finite(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}

/// Evaluates `<a:custGeom>` (including `avLst`, `gdLst`, `arcTo`, and per-path `fill`/`stroke`).
#[must_use]
pub(crate) fn build_custom_geometry(
    cust_geom: &OoxmlElement,
    rect: Rect,
) -> Option<Vec<ShapeSubpath>> {
    let path_lst = find_child_local(cust_geom, "pathLst")?;
    let av_lst = find_child_local(cust_geom, "avLst");
    let gd_lst = find_child_local(cust_geom, "gdLst");
    let mut subpaths = Vec::new();
    let mut total_els = 0usize;

    for child in &path_lst.children {
        if subpaths.len() >= MAX_CUST_PATHS || total_els >= MAX_SHAPE_POINTS {
            break;
        }
        let OoxmlNode::Element(path_el) = child else {
            continue;
        };
        if path_el.local_name.as_ref() != "path" {
            continue;
        }
        let subpath = eval_single_custom_path(path_el, rect, av_lst, gd_lst, MAX_SHAPE_POINTS - total_els);
        if !subpath.path.elements().is_empty() {
            total_els += subpath.path.elements().len();
            subpaths.push(subpath);
        }
    }
    (!subpaths.is_empty()).then_some(subpaths)
}

fn eval_single_custom_path(
    path_el: &OoxmlElement,
    rect: Rect,
    av_lst: Option<&OoxmlElement>,
    gd_lst: Option<&OoxmlElement>,
    max_els: usize,
) -> ShapeSubpath {
    let mut pre_env = GuideEnv::new(rect.width().max(1.0), rect.height().max(1.0));
    if let Some(av) = av_lst {
        pre_env.eval_gd_list(av);
    }
    if let Some(gd) = gd_lst {
        pre_env.eval_gd_list(gd);
    }
    let pw = attr_local_str(path_el, "w")
        .map(|s| pre_env.resolve(s))
        .filter(|&v| v > 0.0)
        .unwrap_or_else(|| rect.width().max(1.0));
    let ph = attr_local_str(path_el, "h")
        .map(|s| pre_env.resolve(s))
        .filter(|&v| v > 0.0)
        .unwrap_or_else(|| rect.height().max(1.0));

    let mut env = GuideEnv::new(pw, ph);
    if let Some(av) = av_lst {
        env.eval_gd_list(av);
    }
    if let Some(gd) = gd_lst {
        env.eval_gd_list(gd);
    }

    let scale = CustomPathScale {
        env: &env,
        ox: rect.x0,
        oy: rect.y0,
        sx: rect.width() / pw,
        sy: rect.height() / ph,
    };
    let mut out = BezPath::new();
    let mut cur = Point::new(rect.x0, rect.y0);
    for cmd_node in &path_el.children {
        if out.elements().len() >= max_els {
            break;
        }
        if let OoxmlNode::Element(cmd) = cmd_node {
            append_custom_path_cmd(cmd, &scale, &mut cur, &mut out);
        }
    }
    let fill_mode = ShapePathFillMode::from_ooxml(attr_local_str(path_el, "fill"));
    let stroke = attr_local_str(path_el, "stroke").is_none_or(|v| v != "0" && v != "false");
    ShapeSubpath {
        path: out,
        fill_mode,
        stroke,
    }
}

struct CustomPathScale<'a> {
    env: &'a GuideEnv,
    ox: f64,
    oy: f64,
    sx: f64,
    sy: f64,
}

fn append_custom_path_cmd(
    cmd: &OoxmlElement,
    scale: &CustomPathScale<'_>,
    cur: &mut Point,
    out: &mut BezPath,
) {
    if cmd.local_name.as_ref() == "arcTo" {
        append_arc_to_cmd(cmd, scale.env, scale.sx, scale.sy, cur, out);
        return;
    }
    let pts: Vec<Point> = cmd
        .children
        .iter()
        .filter_map(|n| match n {
            OoxmlNode::Element(pt) if pt.local_name.as_ref() == "pt" => {
                let x = scale.env.resolve(attr_local_str(pt, "x")?);
                let y = scale.env.resolve(attr_local_str(pt, "y")?);
                Some(Point::new(scale.ox + x * scale.sx, scale.oy + y * scale.sy))
            }
            _ => None,
        })
        .collect();
    match cmd.local_name.as_ref() {
        "moveTo" if !pts.is_empty() => {
            *cur = pts[0];
            out.move_to(pts[0]);
        }
        "lnTo" if !pts.is_empty() => {
            *cur = pts[0];
            out.line_to(pts[0]);
        }
        "quadBezTo" if pts.len() >= 2 => {
            *cur = pts[1];
            out.quad_to(pts[0], pts[1]);
        }
        "cubicBezTo" if pts.len() >= 3 => {
            *cur = pts[2];
            out.curve_to(pts[0], pts[1], pts[2]);
        }
        "close" => out.close_path(),
        _ => {}
    }
}

fn append_arc_to_cmd(
    cmd: &OoxmlElement,
    env: &GuideEnv,
    sx: f64,
    sy: f64,
    cur: &mut Point,
    out: &mut BezPath,
) {
    let rx = attr_local_str(cmd, "wR").map_or(0.0, |v| (env.resolve(v) * sx).abs());
    let ry = attr_local_str(cmd, "hR").map_or(0.0, |v| (env.resolve(v) * sy).abs());
    let st_deg = attr_local_str(cmd, "stAng").map_or(0.0, |v| env.resolve(v) / 60_000.0);
    let sw_deg = attr_local_str(cmd, "swAng").map_or(0.0, |v| env.resolve(v) / 60_000.0);
    if !rx.is_finite() || !ry.is_finite() || !st_deg.is_finite() || !sw_deg.is_finite() {
        return;
    }
    if rx <= 1e-6 || ry <= 1e-6 || sw_deg.abs() <= 1e-6 {
        return;
    }
    let st_rad = st_deg.to_radians();
    let sw_rad = sw_deg.to_radians();
    let center = Point::new(cur.x - rx * st_rad.cos(), cur.y - ry * st_rad.sin());
    let arc_path = KurboArc::new(center, (rx, ry), st_rad, sw_rad, 0.0).to_path(0.25);
    for el in arc_path.elements() {
        if out.elements().len() >= MAX_SHAPE_POINTS {
            break;
        }
        match *el {
            PathEl::MoveTo(p0) => {
                if out.elements().is_empty()
                    || matches!(out.elements().last(), Some(PathEl::ClosePath))
                {
                    *cur = p0;
                    out.move_to(p0);
                }
            }
            PathEl::LineTo(p) => {
                *cur = p;
                out.line_to(p);
            }
            PathEl::QuadTo(p1, p2) => {
                *cur = p2;
                out.quad_to(p1, p2);
            }
            PathEl::CurveTo(p1, p2, p3) => {
                *cur = p3;
                out.curve_to(p1, p2, p3);
            }
            PathEl::ClosePath => {}
        }
    }
}

/// Applies shape-local rotation and horizontal/vertical flip around `rect.center()`.
pub(crate) fn apply_shape_rect_transform(
    path: &mut BezPath,
    rect: Rect,
    rot_deg: f64,
    flip_h: bool,
    flip_v: bool,
) {
    if rot_deg.abs() <= 1e-6 && !flip_h && !flip_v {
        return;
    }
    let c = rect.center();
    let sx = if flip_h { -1.0 } else { 1.0 };
    let sy = if flip_v { -1.0 } else { 1.0 };
    let xform = Affine::translate((c.x, c.y))
        * Affine::rotate(rot_deg.to_radians())
        * Affine::scale_non_uniform(sx, sy)
        * Affine::translate((-c.x, -c.y));
    path.apply_affine(xform);
}

/// Builds a preset geometry `BezPath` with full `avLst` adjustment evaluation and fallback to
/// all 187 ECMA-376 templates in `rocx-contracts`.
#[must_use]
pub(crate) fn build_preset_bez_path_with_guides(
    preset: &str,
    rect: Rect,
    adjustments: &[(String, f64)],
) -> Option<BezPath> {
    if let Some(p) = build_arrow_shape_path(preset, rect, adjustments)
        .or_else(|| build_polygon_shape_path(preset, rect, adjustments))
        .or_else(|| build_rect_corner_shape_path(preset, rect, adjustments))
        .or_else(|| build_arc_callout_connector_path(preset, rect, adjustments))
    {
        return Some(p);
    }
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let m = rect.width().max(0.0).min(rect.height().max(0.0));
    let mut p = BezPath::new();
    match preset {
        "roundRect" => {
            let adj = adj_value(adjustments, "adj", 16_667.0 / 100_000.0).clamp(0.0, 0.5);
            p = RoundedRect::from_rect(rect, adj * m).to_path(0.25);
        }
        "ellipse" => p = Ellipse::from_rect(rect).to_path(0.25),
        "heart" => p = build_heart_path(rect),
        "wedgeRectCallout" => p = build_callout_path(rect, false, adjustments),
        "wedgeRoundRectCallout" => p = build_callout_path(rect, true, adjustments),
        "wedgeEllipseCallout" => p = build_ellipse_callout_path(rect, adjustments),
        "cloudCallout" => p = build_cloud_callout_path(rect),
        "line" | "straightConnector1" => {
            p.move_to((x0, y0));
            p.line_to((x1, y1));
        }
        "lineInv" => {
            p.move_to((x1, y0));
            p.line_to((x0, y1));
        }
        "rect" => p = closed_polygon_path(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)]),
        _ => {
            if let Some(mut tpl) = rocx_contracts::shape_template_catalog().bez_path_for_prst(
                preset,
                rect.width().max(1.0),
                rect.height().max(1.0),
            ) {
                if x0 != 0.0 || y0 != 0.0 {
                    tpl.apply_affine(Affine::translate((x0, y0)));
                }
                p = tpl;
            } else {
                p = closed_polygon_path(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)]);
            }
        }
    }
    Some(p)
}

fn adj_value(adjustments: &[(String, f64)], key: &str, default: f64) -> f64 {
    adjustments
        .iter()
        .find(|(k, _)| k == key)
        .map_or(default, |(_, v)| *v)
}

#[must_use]
pub(crate) fn closed_polygon_path(pts: &[(f64, f64)]) -> BezPath {
    let mut p = BezPath::new();
    if let Some((&first, rest)) = pts.split_first() {
        p.move_to(first);
        for &pt in rest {
            p.line_to(pt);
        }
        p.close_path();
    }
    p
}

fn build_star_n_path(rect: Rect, points: usize, adj_inner: f64) -> BezPath {
    let n = points.clamp(3, MAX_SHAPE_STAR_POINTS);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let (cx, cy) = (rect.x0 + 0.5 * w, rect.y0 + 0.5 * h);
    let (rx, ry) = (0.5 * w, 0.5 * h);
    let ratio = adj_inner.clamp(0.05, 0.95);
    let total = n * 2;
    let mut pts = Vec::with_capacity(total);
    for i in 0..total {
        let angle =
            -std::f64::consts::FRAC_PI_2 + (i as f64) * (std::f64::consts::PI / n as f64);
        let scale = if i % 2 == 0 { 1.0 } else { ratio };
        pts.push((cx + rx * scale * angle.cos(), cy + ry * scale * angle.sin()));
    }
    closed_polygon_path(&pts)
}

fn build_regular_polygon(rect: Rect, sides: usize, start_offset_rad: f64) -> BezPath {
    let n = sides.clamp(3, 32);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let (cx, cy) = (rect.x0 + 0.5 * w, rect.y0 + 0.5 * h);
    let (rx, ry) = (0.5 * w, 0.5 * h);
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let angle = start_offset_rad + (i as f64) * (2.0 * std::f64::consts::PI / n as f64);
        pts.push((cx + rx * angle.cos(), cy + ry * angle.sin()));
    }
    closed_polygon_path(&pts)
}

fn build_heart_path(rect: Rect) -> BezPath {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let mx = x0 + 0.5 * w;
    let mut p = BezPath::new();
    p.move_to((mx, y1));
    p.curve_to(
        (x0 + 0.08 * w, y0 + 0.72 * h),
        (x0, y0 + 0.52 * h),
        (x0, y0 + 0.32 * h),
    );
    p.curve_to(
        (x0, y0 + 0.08 * h),
        (x0 + 0.25 * w, y0),
        (mx, y0 + 0.22 * h),
    );
    p.curve_to(
        (x0 + 0.75 * w, y0),
        (x1, y0 + 0.08 * h),
        (x1, y0 + 0.32 * h),
    );
    p.curve_to(
        (x1, y0 + 0.52 * h),
        (x0 + 0.92 * w, y0 + 0.72 * h),
        (mx, y1),
    );
    p.close_path();
    p
}

fn build_callout_path(rect: Rect, rounded: bool, adjustments: &[(String, f64)]) -> BezPath {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let adj1 = adj_value(adjustments, "adj1", -0.208_33).clamp(-1.0, 1.0);
    let adj2 = adj_value(adjustments, "adj2", 0.625).clamp(-1.0, 1.5);
    let tip = (x0 + (0.5 + adj1) * w, y0 + (0.5 + adj2) * h);
    let tail_l = x0 + 0.22 * w;
    let tail_r = x0 + 0.42 * w;
    if !rounded {
        return closed_polygon_path(&[
            (x0, y0),
            (x1, y0),
            (x1, y1),
            (tail_r, y1),
            tip,
            (tail_l, y1),
            (x0, y1),
        ]);
    }
    let r = (0.12 * w.min(h)).min(0.2 * w).min(0.2 * h);
    let mut p = BezPath::new();
    p.move_to((x0 + r, y0));
    p.line_to((x1 - r, y0));
    p.quad_to((x1, y0), (x1, y0 + r));
    p.line_to((x1, y1 - r));
    p.quad_to((x1, y1), (x1 - r, y1));
    p.line_to((tail_r.min(x1 - r), y1));
    p.line_to(tip);
    p.line_to((tail_l.max(x0 + r), y1));
    p.line_to((x0 + r, y1));
    p.quad_to((x0, y1), (x0, y1 - r));
    p.line_to((x0, y0 + r));
    p.quad_to((x0, y0), (x0 + r, y0));
    p.close_path();
    p
}

fn build_ellipse_callout_path(rect: Rect, adjustments: &[(String, f64)]) -> BezPath {
    let (w, h) = (rect.width().max(1.0), rect.height().max(1.0));
    let cx = rect.x0 + 0.5 * w;
    let cy = rect.y0 + 0.5 * h;
    let rx = 0.5 * w;
    let ry = 0.5 * h;
    let adj1 = adj_value(adjustments, "adj1", -0.208_33).clamp(-1.5, 1.5);
    let adj2 = adj_value(adjustments, "adj2", 0.625).clamp(-1.5, 1.5);
    let tip = Point::new(cx + adj1 * w, cy + adj2 * h);
    let angle = (tip.y - cy).atan2(tip.x - cx);
    let wedge_half = 0.18;
    let mut p = BezPath::new();
    let p_a = Point::new(cx + rx * (angle - wedge_half).cos(), cy + ry * (angle - wedge_half).sin());
    let p_b = Point::new(cx + rx * (angle + wedge_half).cos(), cy + ry * (angle + wedge_half).sin());
    p.move_to(p_b);
    let arc = KurboArc::new(
        Point::new(cx, cy),
        (rx, ry),
        angle + wedge_half,
        2.0 * std::f64::consts::PI - 2.0 * wedge_half,
        0.0,
    )
    .to_path(0.25);
    for el in arc.elements().iter().skip(1) {
        p.push(*el);
    }
    let _ = p_a;
    p.line_to(tip);
    p.close_path();
    p
}

fn build_cloud_callout_path(rect: Rect) -> BezPath {
    let (x0, y0) = (rect.x0, rect.y0);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let mut p = BezPath::new();
    p.move_to((x0 + 0.25 * w, y0 + 0.78 * h));
    p.curve_to(
        (x0 + 0.04 * w, y0 + 0.78 * h),
        (x0, y0 + 0.48 * h),
        (x0 + 0.16 * w, y0 + 0.36 * h),
    );
    p.curve_to(
        (x0 + 0.14 * w, y0 + 0.12 * h),
        (x0 + 0.42 * w, y0 + 0.02 * h),
        (x0 + 0.55 * w, y0 + 0.16 * h),
    );
    p.curve_to(
        (x0 + 0.70 * w, y0 + 0.02 * h),
        (x0 + 0.94 * w, y0 + 0.14 * h),
        (x0 + 0.88 * w, y0 + 0.38 * h),
    );
    p.curve_to(
        (x0 + 1.00 * w, y0 + 0.50 * h),
        (x0 + 0.96 * w, y0 + 0.78 * h),
        (x0 + 0.74 * w, y0 + 0.78 * h),
    );
    p.curve_to(
        (x0 + 0.62 * w, y0 + 0.88 * h),
        (x0 + 0.38 * w, y0 + 0.88 * h),
        (x0 + 0.25 * w, y0 + 0.78 * h),
    );
    p.close_path();
    let bubble = Ellipse::from_rect(Rect::new(
        x0 + 0.14 * w,
        y0 + 0.86 * h,
        x0 + 0.24 * w,
        y0 + 0.96 * h,
    ));
    p.extend(bubble.path_elements(0.25));
    p
}

fn build_arrow_shape_path(
    preset: &str,
    rect: Rect,
    adjustments: &[(String, f64)],
) -> Option<BezPath> {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let adj1 = adj_value(adjustments, "adj1", 0.5).clamp(0.0, 1.0);
    let adj2 = adj_value(adjustments, "adj2", 0.5).clamp(0.0, 1.0);
    let head = adj2 * w.min(h);
    let dy = 0.5 * (1.0 - adj1) * h;
    let dx = 0.5 * (1.0 - adj1) * w;
    Some(match preset {
        "rightArrow" => {
            let sx = x1 - head.min(w);
            closed_polygon_path(&[
                (x0, y0 + dy),
                (sx, y0 + dy),
                (sx, y0),
                (x1, y0 + 0.5 * h),
                (sx, y1),
                (sx, y1 - dy),
                (x0, y1 - dy),
            ])
        }
        "leftArrow" => {
            let sx = x0 + head.min(w);
            closed_polygon_path(&[
                (x0, y0 + 0.5 * h),
                (sx, y0),
                (sx, y0 + dy),
                (x1, y0 + dy),
                (x1, y1 - dy),
                (sx, y1 - dy),
                (sx, y1),
            ])
        }
        "upArrow" => {
            let sy = y0 + head.min(h);
            closed_polygon_path(&[
                (x0 + 0.5 * w, y0),
                (x1, sy),
                (x1 - dx, sy),
                (x1 - dx, y1),
                (x0 + dx, y1),
                (x0 + dx, sy),
                (x0, sy),
            ])
        }
        "downArrow" => {
            let sy = y1 - head.min(h);
            closed_polygon_path(&[
                (x0 + dx, y0),
                (x1 - dx, y0),
                (x1 - dx, sy),
                (x1, sy),
                (x0 + 0.5 * w, y1),
                (x0, sy),
                (x0 + dx, sy),
            ])
        }
        "leftRightArrow" => {
            let hw = head.min(0.5 * w);
            let (sl, sr, ym) = (x0 + hw, x1 - hw, y0 + 0.5 * h);
            closed_polygon_path(&[
                (x0, ym),
                (sl, y0),
                (sl, y0 + dy),
                (sr, y0 + dy),
                (sr, y0),
                (x1, ym),
                (sr, y1),
                (sr, y1 - dy),
                (sl, y1 - dy),
                (sl, y1),
            ])
        }
        "upDownArrow" => {
            let hh = head.min(0.5 * h);
            let (st, sb, xm) = (y0 + hh, y1 - hh, x0 + 0.5 * w);
            closed_polygon_path(&[
                (xm, y0),
                (x1, st),
                (x1 - dx, st),
                (x1 - dx, sb),
                (x1, sb),
                (xm, y1),
                (x0, sb),
                (x0 + dx, sb),
                (x0 + dx, st),
                (x0, st),
            ])
        }
        "notchedRightArrow" => {
            let sx = x1 - head.min(w);
            let notch = (adj2 * w.min(h) * 0.45).min(0.45 * w);
            closed_polygon_path(&[
                (x0, y0 + dy),
                (sx, y0 + dy),
                (sx, y0),
                (x1, y0 + 0.5 * h),
                (sx, y1),
                (sx, y1 - dy),
                (x0, y1 - dy),
                (x0 + notch, y0 + 0.5 * h),
            ])
        }
        "quadArrow" => build_quad_arrow_path(rect, adj1, adj2),
        _ => return None,
    })
}

fn build_quad_arrow_path(rect: Rect, adj1: f64, adj2: f64) -> BezPath {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let m = w.min(h);
    let hw = (adj2 * m).clamp(0.05 * m, 0.32 * m);
    let sh = (0.5 * adj1 * m).clamp(0.04 * m, 0.25 * m);
    let (cx, cy) = (x0 + 0.5 * w, y0 + 0.5 * h);
    let (ah, aw) = (hw * 1.4, hw * 1.4);
    closed_polygon_path(&[
        (cx, y0),
        (cx + aw, y0 + hw),
        (cx + sh, y0 + hw),
        (cx + sh, cy - sh),
        (x1 - hw, cy - sh),
        (x1 - hw, cy - ah),
        (x1, cy),
        (x1 - hw, cy + ah),
        (x1 - hw, cy + sh),
        (cx + sh, cy + sh),
        (cx + sh, y1 - hw),
        (cx + aw, y1 - hw),
        (cx, y1),
        (cx - aw, y1 - hw),
        (cx - sh, y1 - hw),
        (cx - sh, cy + sh),
        (x0 + hw, cy + sh),
        (x0 + hw, cy + ah),
        (x0, cy),
        (x0 + hw, cy - ah),
        (x0 + hw, cy - sh),
        (cx - sh, cy - sh),
        (cx - sh, y0 + hw),
        (cx - aw, y0 + hw),
    ])
}

fn build_polygon_shape_path(
    preset: &str,
    rect: Rect,
    adjustments: &[(String, f64)],
) -> Option<BezPath> {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let m = w.min(h);
    Some(match preset {
        "triangle" => {
            let adj = adj_value(adjustments, "adj", 0.5).clamp(0.0, 1.0);
            closed_polygon_path(&[(x0 + w * adj, y0), (x1, y1), (x0, y1)])
        }
        "rtTriangle" => closed_polygon_path(&[(x0, y0), (x1, y1), (x0, y1)]),
        "diamond" => closed_polygon_path(&[
            (x0 + 0.5 * w, y0),
            (x1, y0 + 0.5 * h),
            (x0 + 0.5 * w, y1),
            (x0, y0 + 0.5 * h),
        ]),
        "parallelogram" => {
            let dx = (adj_value(adjustments, "adj", 0.25).clamp(0.0, 1.0) * m).min(w);
            closed_polygon_path(&[(x0 + dx, y0), (x1, y0), (x1 - dx, y1), (x0, y1)])
        }
        "trapezoid" => {
            let dx = (adj_value(adjustments, "adj", 0.25).clamp(0.0, 0.5) * m).min(0.5 * w);
            closed_polygon_path(&[(x0 + dx, y0), (x1 - dx, y0), (x1, y1), (x0, y1)])
        }
        "pentagon" => closed_polygon_path(&[
            (x0 + 0.5 * w, y0),
            (x1, y0 + 0.38 * h),
            (x0 + 0.81 * w, y1),
            (x0 + 0.19 * w, y1),
            (x0, y0 + 0.38 * h),
        ]),
        "hexagon" => {
            let dx = (adj_value(adjustments, "adj", 0.25).clamp(0.0, 0.5) * m).min(0.5 * w);
            closed_polygon_path(&[
                (x0 + dx, y0),
                (x1 - dx, y0),
                (x1, y0 + 0.5 * h),
                (x1 - dx, y1),
                (x0 + dx, y1),
                (x0, y0 + 0.5 * h),
            ])
        }
        "heptagon" => build_regular_polygon(rect, 7, -std::f64::consts::FRAC_PI_2),
        "octagon" => {
            let d = adj_value(adjustments, "adj", 0.292_89).clamp(0.0, 0.5) * m;
            closed_polygon_path(&[
                (x0 + d, y0),
                (x1 - d, y0),
                (x1, y0 + d),
                (x1, y1 - d),
                (x1 - d, y1),
                (x0 + d, y1),
                (x0, y1 - d),
                (x0, y0 + d),
            ])
        }
        "decagon" => build_regular_polygon(rect, 10, -std::f64::consts::FRAC_PI_2),
        "dodecagon" => build_regular_polygon(rect, 12, -std::f64::consts::FRAC_PI_2),
        "plus" => {
            let d = adj_value(adjustments, "adj", 0.25).clamp(0.0, 0.5) * m;
            closed_polygon_path(&[
                (x0 + d, y0),
                (x1 - d, y0),
                (x1 - d, y0 + d),
                (x1, y0 + d),
                (x1, y1 - d),
                (x1 - d, y1 - d),
                (x1 - d, y1),
                (x0 + d, y1),
                (x0 + d, y1 - d),
                (x0, y1 - d),
                (x0, y0 + d),
                (x0 + d, y0 + d),
            ])
        }
        "chevron" => {
            let dx = (adj_value(adjustments, "adj", 0.5).clamp(0.0, 1.0) * m).min(w);
            closed_polygon_path(&[
                (x0, y0),
                (x1 - dx, y0),
                (x1, y0 + 0.5 * h),
                (x1 - dx, y1),
                (x0, y1),
                (x0 + dx, y0 + 0.5 * h),
            ])
        }
        "homePlate" => {
            let dx = (adj_value(adjustments, "adj", 0.5).clamp(0.0, 1.0) * m).min(w);
            closed_polygon_path(&[(x0, y0), (x1 - dx, y0), (x1, y0 + 0.5 * h), (x1 - dx, y1), (x0, y1)])
        }
        "star4" => build_star_n_path(rect, 4, adj_value(adjustments, "adj", 0.35)),
        "star5" => build_star_n_path(rect, 5, adj_value(adjustments, "adj", 0.381_966)),
        "star6" => build_star_n_path(rect, 6, adj_value(adjustments, "adj", 0.5)),
        "star7" => build_star_n_path(rect, 7, adj_value(adjustments, "adj", 0.45)),
        "star8" => build_star_n_path(rect, 8, adj_value(adjustments, "adj", 0.42)),
        "star10" => build_star_n_path(rect, 10, adj_value(adjustments, "adj", 0.45)),
        "star12" => build_star_n_path(rect, 12, adj_value(adjustments, "adj", 0.5)),
        "star16" => build_star_n_path(rect, 16, adj_value(adjustments, "adj", 0.5)),
        "star24" => build_star_n_path(rect, 24, adj_value(adjustments, "adj", 0.5)),
        "star32" => build_star_n_path(rect, 32, adj_value(adjustments, "adj", 0.5)),
        "snip1Rect" => {
            let d = (adj_value(adjustments, "adj", 1.0 / 6.0).clamp(0.0, 0.5) * m)
                .min(w)
                .min(h);
            closed_polygon_path(&[(x0, y0), (x1 - d, y0), (x1, y0 + d), (x1, y1), (x0, y1)])
        }
        _ => return None,
    })
}

fn build_rect_corner_shape_path(
    preset: &str,
    rect: Rect,
    adjustments: &[(String, f64)],
) -> Option<BezPath> {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let m = w.min(h);
    let r_def = 16_667.0 / 100_000.0;
    Some(match preset {
        "round1Rect" => {
            let r = (adj_value(adjustments, "adj", r_def).clamp(0.0, 0.5) * m).min(0.5 * w);
            custom_corner_rect(rect, [0.0, r, 0.0, 0.0], [false; 4])
        }
        "round2SameRect" => {
            let r1 = (adj_value(adjustments, "adj1", r_def).clamp(0.0, 0.5) * m).min(0.5 * w);
            let r2 = (adj_value(adjustments, "adj2", 0.0).clamp(0.0, 0.5) * m).min(0.5 * w);
            custom_corner_rect(rect, [r1, r1, r2, r2], [false; 4])
        }
        "round2DiagRect" => {
            let r1 = (adj_value(adjustments, "adj1", r_def).clamp(0.0, 0.5) * m).min(0.5 * w);
            let r2 = (adj_value(adjustments, "adj2", 0.0).clamp(0.0, 0.5) * m).min(0.5 * w);
            custom_corner_rect(rect, [r1, r2, r1, r2], [false; 4])
        }
        "snip2SameRect" => {
            let s1 = (adj_value(adjustments, "adj1", r_def).clamp(0.0, 0.5) * m).min(0.5 * w);
            let s2 = (adj_value(adjustments, "adj2", 0.0).clamp(0.0, 0.5) * m).min(0.5 * w);
            custom_corner_rect(rect, [s1, s1, s2, s2], [true; 4])
        }
        "snip2DiagRect" => {
            let s1 = (adj_value(adjustments, "adj1", 0.0).clamp(0.0, 0.5) * m).min(0.5 * w);
            let s2 = (adj_value(adjustments, "adj2", r_def).clamp(0.0, 0.5) * m).min(0.5 * w);
            custom_corner_rect(rect, [s1, s2, s1, s2], [true; 4])
        }
        "snipRoundRect" => {
            let r1 = (adj_value(adjustments, "adj1", r_def).clamp(0.0, 0.5) * m).min(0.5 * w);
            let s2 = (adj_value(adjustments, "adj2", r_def).clamp(0.0, 0.5) * m).min(0.5 * w);
            custom_corner_rect(rect, [r1, s2, 0.0, 0.0], [false, true, false, false])
        }
        "foldedCorner" => {
            let d = (adj_value(adjustments, "adj", r_def).clamp(0.05, 0.45) * m).min(0.5 * w);
            closed_polygon_path(&[(x0, y0), (x1, y0), (x1, y1 - d), (x1 - d, y1), (x0, y1)])
        }
        "frame" => {
            let d = (adj_value(adjustments, "adj1", 0.125).clamp(0.02, 0.45) * m).min(0.45 * w);
            let mut p = closed_polygon_path(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)]);
            let inner = closed_polygon_path(&[
                (x0 + d, y0 + d),
                (x0 + d, y1 - d),
                (x1 - d, y1 - d),
                (x1 - d, y0 + d),
            ]);
            for el in inner.elements() {
                p.push(*el);
            }
            p
        }
        "halfFrame" => {
            let dw = (adj_value(adjustments, "adj1", 0.333_33).clamp(0.05, 0.9) * w).min(w * 0.9);
            let dh = (adj_value(adjustments, "adj2", 0.333_33).clamp(0.05, 0.9) * h).min(h * 0.9);
            closed_polygon_path(&[(x0, y0), (x1, y0), (x1 - dw, y0 + dh), (x0 + dw, y0 + dh), (x0 + dw, y1 - dh), (x0, y1)])
        }
        _ => return None,
    })
}

fn custom_corner_rect(rect: Rect, radii: [f64; 4], snipped: [bool; 4]) -> BezPath {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let [tl, tr, br, bl] = radii;
    let mut p = BezPath::new();
    p.move_to((x0 + tl, y0));
    p.line_to((x1 - tr, y0));
    if tr > 0.0 {
        if snipped[1] {
            p.line_to((x1, y0 + tr));
        } else {
            p.quad_to((x1, y0), (x1, y0 + tr));
        }
    }
    p.line_to((x1, y1 - br));
    if br > 0.0 {
        if snipped[2] {
            p.line_to((x1 - br, y1));
        } else {
            p.quad_to((x1, y1), (x1 - br, y1));
        }
    }
    p.line_to((x0 + bl, y1));
    if bl > 0.0 {
        if snipped[3] {
            p.line_to((x0, y1 - bl));
        } else {
            p.quad_to((x0, y1), (x0, y1 - bl));
        }
    }
    p.line_to((x0, y0 + tl));
    if tl > 0.0 {
        if snipped[0] {
            p.line_to((x0 + tl, y0));
        } else {
            p.quad_to((x0, y0), (x0 + tl, y0));
        }
    }
    p.close_path();
    p
}

fn build_arc_callout_connector_path(
    preset: &str,
    rect: Rect,
    adjustments: &[(String, f64)],
) -> Option<BezPath> {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(1.0), rect.height().max(1.0));
    let (cx, cy, rx, ry) = (x0 + 0.5 * w, y0 + 0.5 * h, 0.5 * w, 0.5 * h);
    let deg = |key: &str, default_deg: f64| {
        adj_value(adjustments, key, default_deg * 60_000.0 / 100_000.0) * (100_000.0 / 60_000.0)
    };
    Some(match preset {
        "arc" => {
            let st = deg("adj1", 270.0).to_radians();
            let end = deg("adj2", 0.0).to_radians();
            let sw = (end - st).rem_euclid(2.0 * std::f64::consts::PI);
            let sw = if sw.abs() < 1e-4 { std::f64::consts::FRAC_PI_2 } else { sw };
            KurboArc::new((cx, cy), (rx, ry), st, sw, 0.0).to_path(0.25)
        }
        "pie" => {
            let st = deg("adj1", 0.0).to_radians();
            let end = deg("adj2", 270.0).to_radians();
            let sw = (end - st).rem_euclid(2.0 * std::f64::consts::PI);
            let sw = if sw.abs() < 1e-4 { 1.5 * std::f64::consts::PI } else { sw };
            let mut p = BezPath::new();
            p.move_to((cx, cy));
            p.line_to((cx + rx * st.cos(), cy + ry * st.sin()));
            let arc = KurboArc::new((cx, cy), (rx, ry), st, sw, 0.0).to_path(0.25);
            for el in arc.elements().iter().skip(1) {
                p.push(*el);
            }
            p.close_path();
            p
        }
        "chord" => {
            let st = deg("adj1", 45.0).to_radians();
            let end = deg("adj2", 270.0).to_radians();
            let sw = (end - st).rem_euclid(2.0 * std::f64::consts::PI);
            let mut p = KurboArc::new((cx, cy), (rx, ry), st, sw.max(0.2), 0.0).to_path(0.25);
            p.close_path();
            p
        }
        "donut" => {
            let thickness = adj_value(adjustments, "adj", 0.25).clamp(0.05, 0.48);
            let mut p = Ellipse::from_rect(rect).to_path(0.25);
            let irx = rx * (1.0 - 2.0 * thickness).max(0.04);
            let iry = ry * (1.0 - 2.0 * thickness).max(0.04);
            let inner = Ellipse::new((cx, cy), (irx, -iry), 0.0).to_path(0.25);
            for el in inner.elements() {
                p.push(*el);
            }
            p
        }
        "blockArc" => {
            let st = deg("adj1", 180.0).to_radians();
            let end = deg("adj2", 0.0).to_radians();
            let sw = (end - st).rem_euclid(2.0 * std::f64::consts::PI);
            let sw = if sw.abs() < 1e-4 { std::f64::consts::PI } else { sw };
            let th = adj_value(adjustments, "adj3", 0.25).clamp(0.05, 0.48);
            let irx = rx * (1.0 - 2.0 * th).max(0.04);
            let iry = ry * (1.0 - 2.0 * th).max(0.04);
            let mut p = KurboArc::new((cx, cy), (rx, ry), st, sw, 0.0).to_path(0.25);
            p.line_to((cx + irx * (st + sw).cos(), cy + iry * (st + sw).sin()));
            let inner = KurboArc::new((cx, cy), (irx, iry), st + sw, -sw, 0.0).to_path(0.25);
            for el in inner.elements().iter().skip(1) {
                p.push(*el);
            }
            p.close_path();
            p
        }
        "bentConnector2" => {
            let mut p = BezPath::new();
            p.move_to((x0, y0));
            p.line_to((x1, y0));
            p.line_to((x1, y1));
            p
        }
        "bentConnector3" => {
            let a = adj_value(adjustments, "adj1", 0.5).clamp(0.0, 1.0);
            let mx = x0 + w * a;
            let mut p = BezPath::new();
            p.move_to((x0, y0));
            p.line_to((mx, y0));
            p.line_to((mx, y1));
            p.line_to((x1, y1));
            p
        }
        "curvedConnector2" => {
            let mut p = BezPath::new();
            p.move_to((x0, y0));
            p.curve_to((x1, y0), (x1, y0), (x1, y1));
            p
        }
        "curvedConnector3" => {
            let a = adj_value(adjustments, "adj1", 0.5).clamp(0.0, 1.0);
            let mx = x0 + w * a;
            let mut p = BezPath::new();
            p.move_to((x0, y0));
            p.curve_to((mx, y0), (mx, y1), (x1, y1));
            p
        }
        _ => return None,
    })
}

/// Line end specification (`<a:headEnd>` / `<a:tailEnd>`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LineEndArrowSpec<'a> {
    pub kind: &'a str,
    pub width_mult: f64,
    pub len_mult: f64,
}

pub(crate) fn parse_line_end_arrow<'a>(
    ln: &'a OoxmlElement,
    local: &str,
) -> Option<LineEndArrowSpec<'a>> {
    let el = find_child_local(ln, local)?;
    let kind = attr_local_str(el, "type")?;
    if kind.eq_ignore_ascii_case("none") {
        return None;
    }
    let mult = |attr: &str| match attr_local_str(el, attr) {
        Some("sm") => 2.5,
        Some("lg") => 5.0,
        _ => 3.5,
    };
    Some(LineEndArrowSpec {
        kind,
        width_mult: mult("w"),
        len_mult: mult("len"),
    })
}

/// Extracts outward start/end tangents on an open `BezPath`, builds arrowheads for
/// `headEnd`/`tailEnd`, and trims straight start/end segments for filled arrowheads.
pub(crate) fn apply_open_path_arrowheads(
    mut path: BezPath,
    head: Option<LineEndArrowSpec<'_>>,
    tail: Option<LineEndArrowSpec<'_>>,
    stroke_color: RgbColor,
    stroke_width_pt: f64,
) -> (BezPath, Vec<DiagramShapeBox>) {
    if (head.is_none() && tail.is_none()) || is_closed_path(&path) {
        return (path, Vec::new());
    }
    let Some(ends) = path_end_tangents(&path) else {
        return (path, Vec::new());
    };
    let p_start = ends.start.point;
    let dir_start = ends.start.dir;
    let p_end = ends.end.point;
    let dir_end = ends.end.dir;
    let mut arrows = Vec::new();
    let mut trim_start = 0.0_f64;
    let mut trim_end = 0.0_f64;
    if let Some(h) = head {
        let (shorten, box_h) = build_arrowhead_shape(
            p_start,
            dir_start.0,
            dir_start.1,
            h,
            stroke_color,
            stroke_width_pt,
        );
        trim_start = shorten;
        arrows.push(box_h);
    }
    if let Some(t) = tail {
        let (shorten, box_t) = build_arrowhead_shape(
            p_end,
            dir_end.0,
            dir_end.1,
            t,
            stroke_color,
            stroke_width_pt,
        );
        trim_end = shorten;
        arrows.push(box_t);
    }
    trim_straight_endpoints(&mut path, trim_start, dir_start, trim_end, dir_end);
    (path, arrows)
}

fn is_closed_path(path: &BezPath) -> bool {
    matches!(path.elements().last(), Some(PathEl::ClosePath))
}

fn normalize_vec(dx: f64, dy: f64) -> Option<(f64, f64)> {
    let len = dx.hypot(dy);
    if len > 1e-6 && len.is_finite() {
        Some((dx / len, dy / len))
    } else {
        None
    }
}

struct PathEndpointTangent {
    point: Point,
    dir: (f64, f64),
}

struct PathEndTangents {
    start: PathEndpointTangent,
    end: PathEndpointTangent,
}

fn path_end_tangents(path: &BezPath) -> Option<PathEndTangents> {
    let els = path.elements();
    let mut cur = Point::ZERO;
    let mut first: Option<PathEndpointTangent> = None;
    let mut last: Option<PathEndpointTangent> = None;
    for el in els {
        match *el {
            PathEl::MoveTo(p) => cur = p,
            PathEl::LineTo(p) => {
                if let Some(d) = normalize_vec(p.x - cur.x, p.y - cur.y) {
                    if first.is_none() {
                        first = Some(PathEndpointTangent {
                            point: cur,
                            dir: (-d.0, -d.1),
                        });
                    }
                    last = Some(PathEndpointTangent { point: p, dir: d });
                }
                cur = p;
            }
            PathEl::QuadTo(c, p) => {
                if first.is_none()
                    && let Some(d) =
                        normalize_vec(c.x - cur.x, c.y - cur.y).or_else(|| normalize_vec(p.x - cur.x, p.y - cur.y))
                {
                    first = Some(PathEndpointTangent {
                        point: cur,
                        dir: (-d.0, -d.1),
                    });
                }
                if let Some(d) =
                    normalize_vec(p.x - c.x, p.y - c.y).or_else(|| normalize_vec(p.x - cur.x, p.y - cur.y))
                {
                    last = Some(PathEndpointTangent { point: p, dir: d });
                }
                cur = p;
            }
            PathEl::CurveTo(c1, c2, p) => {
                if first.is_none()
                    && let Some(d) = normalize_vec(c1.x - cur.x, c1.y - cur.y)
                        .or_else(|| normalize_vec(c2.x - cur.x, c2.y - cur.y))
                        .or_else(|| normalize_vec(p.x - cur.x, p.y - cur.y))
                {
                    first = Some(PathEndpointTangent {
                        point: cur,
                        dir: (-d.0, -d.1),
                    });
                }
                if let Some(d) = normalize_vec(p.x - c2.x, p.y - c2.y)
                    .or_else(|| normalize_vec(p.x - c1.x, p.y - c1.y))
                    .or_else(|| normalize_vec(p.x - cur.x, p.y - cur.y))
                {
                    last = Some(PathEndpointTangent { point: p, dir: d });
                }
                cur = p;
            }
            PathEl::ClosePath => {}
        }
    }
    Some(PathEndTangents {
        start: first?,
        end: last?,
    })
}

fn trim_straight_endpoints(
    path: &mut BezPath,
    trim_start: f64,
    dir_start: (f64, f64),
    trim_end: f64,
    dir_end: (f64, f64),
) {
    let els = path.elements_mut();
    if trim_start > 0.0
        && els.len() >= 2
        && let (PathEl::MoveTo(p0), PathEl::LineTo(p1)) = (els[0], els[1])
        && p0.distance(p1) > trim_start * 1.5
    {
        els[0] = PathEl::MoveTo(Point::new(p0.x - dir_start.0 * trim_start, p0.y - dir_start.1 * trim_start));
    }
    if trim_end > 0.0 && els.len() >= 2 {
        let prev_pt = match els[els.len() - 2] {
            PathEl::MoveTo(p) | PathEl::LineTo(p) => Some(p),
            PathEl::QuadTo(_, p) | PathEl::CurveTo(_, _, p) => Some(p),
            PathEl::ClosePath => None,
        };
        if let Some(PathEl::LineTo(p_last)) = els.last_mut()
            && prev_pt.is_some_and(|p0| p0.distance(*p_last) > (trim_end * 1.5).max(1e-6))
        {
            *p_last = Point::new(p_last.x - dir_end.0 * trim_end, p_last.y - dir_end.1 * trim_end);
        }
    }
}

pub(crate) fn build_arrowhead_shape(
    tip: Point,
    dir_x: f64,
    dir_y: f64,
    spec: LineEndArrowSpec<'_>,
    stroke_color: RgbColor,
    stroke_width_pt: f64,
) -> (f64, DiagramShapeBox) {
    let base_sz = stroke_width_pt.max(1.2);
    let head_len = (base_sz * spec.len_mult).clamp(4.0, 18.0);
    let head_half_w = 0.5 * (base_sz * spec.width_mult).clamp(3.6, 18.0);
    let px = -dir_y * head_half_w;
    let py = dir_x * head_half_w;
    let base = Point::new(tip.x - dir_x * head_len, tip.y - dir_y * head_len);

    if spec.kind.eq_ignore_ascii_case("open") {
        let mut path = BezPath::new();
        path.move_to(Point::new(base.x + px, base.y + py));
        path.line_to(tip);
        path.line_to(Point::new(base.x - px, base.y - py));
        return (
            0.0,
            plain_arrow_box(path, None, Some(stroke_color), stroke_width_pt),
        );
    }
    if spec.kind.eq_ignore_ascii_case("oval") {
        let r = 0.5 * head_len.min(head_half_w * 2.0);
        let path = Ellipse::new(tip, (r, r), 0.0).to_path(0.25);
        return (0.0, plain_arrow_box(path, Some(stroke_color), None, 0.0));
    }
    if spec.kind.eq_ignore_ascii_case("diamond") {
        let mid = Point::new(tip.x - dir_x * head_len * 0.5, tip.y - dir_y * head_len * 0.5);
        let path = closed_polygon_path(&[
            (tip.x, tip.y),
            (mid.x + px, mid.y + py),
            (base.x, base.y),
            (mid.x - px, mid.y - py),
        ]);
        return (0.0, plain_arrow_box(path, Some(stroke_color), None, 0.0));
    }

    let mut path = BezPath::new();
    path.move_to(tip);
    path.line_to(Point::new(base.x + px, base.y + py));
    if spec.kind.eq_ignore_ascii_case("stealth") {
        let notch = Point::new(tip.x - dir_x * head_len * 0.72, tip.y - dir_y * head_len * 0.72);
        path.line_to(notch);
    }
    path.line_to(Point::new(base.x - px, base.y - py));
    path.close_path();
    (head_len * 0.65, plain_arrow_box(path, Some(stroke_color), None, 0.0))
}

fn plain_arrow_box(
    path: BezPath,
    fill_color: Option<RgbColor>,
    stroke_color: Option<RgbColor>,
    stroke_width_pt: f64,
) -> DiagramShapeBox {
    DiagramShapeBox {
        rect: path.bounding_box(),
        vector_path: Some(path),
        fill_color,
        stroke_color,
        stroke_width_pt,
        stroke_dash: ShapeStrokeDash::Solid,
        runs: Vec::new(),
        image: None,
        shape_fill: None,
        text_warp: None,
        style_extras: None,
    }
}

fn find_child_local<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

fn attr_local_str<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use kurbo::Rect;
    use rocx_contracts::ShapePresetKind;
    use rocx_store::{DRAWINGML_NS, OoxmlPackage};

    use super::{
        GuideEnv, LineEndArrowSpec, ShapePathFillMode, apply_open_path_arrowheads,
        build_custom_geometry, build_preset_bez_path_with_guides,
    };
    use crate::theme::RgbColor;

    fn parse_first_cust_geom(inner_xml: &str) -> rocx_store::OoxmlElement {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            REL_TYPE_OFFICE_DOCUMENT, WML_NS, write_zip_deterministic,
        };
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:a="{DRAWINGML_NS}"><w:body>{inner_xml}</w:body></w:document>"#
        );
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .expect("zip");
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0;
        let main = pkg.part(pkg.main_part_id()).expect("main");
        fn find(el: &rocx_store::OoxmlElement) -> Option<rocx_store::OoxmlElement> {
            if el.local_name.as_ref() == "custGeom" {
                return Some(el.clone());
            }
            for ch in &el.children {
                if let rocx_store::OoxmlNode::Element(ce) = ch
                    && let Some(hit) = find(ce)
                {
                    return Some(hit);
                }
            }
            None
        }
        find(&main.root).expect("custGeom")
    }

    #[test]
    fn guide_env_evaluates_all_17_operators_and_guards_extremes() {
        let env = GuideEnv::new(200.0, 100.0);
        assert!((env.eval_fmla("val 42") - 42.0).abs() < 1e-6);
        assert!((env.eval_fmla("*/ w 3 4") - 150.0).abs() < 1e-6);
        assert!((env.eval_fmla("+- w h 50") - 250.0).abs() < 1e-6);
        assert!((env.eval_fmla("+/ w h 3") - 100.0).abs() < 1e-6);
        assert!((env.eval_fmla("?: 1 w h") - 200.0).abs() < 1e-6);
        assert!((env.eval_fmla("?: 0 w h") - 100.0).abs() < 1e-6);
        assert!((env.eval_fmla("abs -75") - 75.0).abs() < 1e-6);
        assert!((env.eval_fmla("at2 1 1") - 45.0 * 60_000.0).abs() < 1e-3);
        assert!((env.eval_fmla("cat2 10 3 4") - 6.0).abs() < 1e-6);
        assert!((env.eval_fmla("sat2 10 3 4") - 8.0).abs() < 1e-6);
        assert!((env.eval_fmla("cos 100 cd4")).abs() < 1e-6);
        assert!((env.eval_fmla("sin 100 cd4") - 100.0).abs() < 1e-6);
        assert!((env.eval_fmla("tan 100 2700000") - 100.0).abs() < 1e-6);
        assert!((env.eval_fmla("max wd2 hd2") - 100.0).abs() < 1e-6);
        assert!((env.eval_fmla("min wd4 hd4") - 25.0).abs() < 1e-6);
        assert!((env.eval_fmla("mod 3 4 12") - 13.0).abs() < 1e-6);
        assert!((env.eval_fmla("pin 10 500 80") - 80.0).abs() < 1e-6);
        assert!((env.eval_fmla("sqrt 144") - 12.0).abs() < 1e-6);
        assert!((env.resolve("ssd4") - 25.0).abs() < 1e-6);
        assert!((env.resolve("5cd8") - 13_500_000.0).abs() < 1e-6);
        assert_eq!(env.eval_fmla("*/ w 1 0"), 0.0);
        assert_eq!(env.eval_fmla("sqrt -9"), 0.0);
    }

    #[test]
    fn cust_geom_evaluates_gd_lst_arc_to_and_per_subpath_fill_stroke() {
        let cust = parse_first_cust_geom(
            r#"<a:custGeom>
                <a:avLst><a:gd name="adj1" fmla="val 20"/></a:avLst>
                <a:gdLst>
                    <a:gd name="rx" fmla="+- wd2 adj1 0"/>
                    <a:gd name="halfW" fmla="val wd2"/>
                </a:gdLst>
                <a:pathLst>
                    <a:path w="200" h="100" fill="lighten" stroke="0">
                        <a:moveTo><a:pt x="halfW" y="0"/></a:moveTo>
                        <a:arcTo wR="50" hR="50" stAng="16200000" swAng="5400000"/>
                        <a:lnTo><a:pt x="rx" y="h"/></a:lnTo>
                        <a:close/>
                    </a:path>
                    <a:path w="200" h="100" fill="none" stroke="1">
                        <a:moveTo><a:pt x="0" y="0"/></a:moveTo>
                        <a:lnTo><a:pt x="w" y="h"/></a:lnTo>
                    </a:path>
                </a:pathLst>
            </a:custGeom>"#,
        );
        let subpaths = build_custom_geometry(&cust, Rect::new(10.0, 20.0, 210.0, 120.0))
            .expect("subpaths");
        assert_eq!(subpaths.len(), 2);
        assert_eq!(subpaths[0].fill_mode, ShapePathFillMode::Lighten);
        assert!(!subpaths[0].stroke);
        assert!(subpaths[0].path.elements().len() >= 4);
        assert_eq!(subpaths[1].fill_mode, ShapePathFillMode::None);
        assert!(subpaths[1].stroke);
        let (_trimmed, arrows) = apply_open_path_arrowheads(
            subpaths[1].path.clone(),
            Some(LineEndArrowSpec {
                kind: "oval",
                width_mult: 3.5,
                len_mult: 3.5,
            }),
            Some(LineEndArrowSpec {
                kind: "triangle",
                width_mult: 3.5,
                len_mult: 5.0,
            }),
            RgbColor::new(0x11, 0x22, 0x33),
            2.0,
        );
        assert_eq!(arrows.len(), 2);
    }

    #[test]
    fn all_187_presets_non_empty_and_unique_except_straight_connector() {
        let rect = Rect::new(0.0, 0.0, 120.0, 80.0);
        let mut seen = BTreeSet::new();
        for kind in ShapePresetKind::ALL {
            let p = build_preset_bez_path_with_guides(kind.as_prst_str(), rect, &[])
                .expect("preset path");
            assert!(!p.elements().is_empty(), "empty {:?}", kind);
            let svg = p.to_svg();
            if kind != ShapePresetKind::StraightConnector1 {
                assert!(seen.insert(svg), "duplicate svg for {:?}", kind);
            }
        }
        assert_eq!(seen.len(), ShapePresetKind::ALL.len() - 1);
        let s8_a = build_preset_bez_path_with_guides("star8", rect, &[("adj".into(), 0.2)])
            .unwrap()
            .to_svg();
        let s8_b = build_preset_bez_path_with_guides("star8", rect, &[("adj".into(), 0.7)])
            .unwrap()
            .to_svg();
        assert_ne!(s8_a, s8_b);
    }
}
