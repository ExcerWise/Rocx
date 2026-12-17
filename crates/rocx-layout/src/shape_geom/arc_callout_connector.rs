use super::*;

pub(super) fn build_arc_callout_connector_path(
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
            let sw = if sw.abs() < 1e-4 {
                std::f64::consts::FRAC_PI_2
            } else {
                sw
            };
            KurboArc::new((cx, cy), (rx, ry), st, sw, 0.0).to_path(0.25)
        }
        "pie" => {
            let st = deg("adj1", 0.0).to_radians();
            let end = deg("adj2", 270.0).to_radians();
            let sw = (end - st).rem_euclid(2.0 * std::f64::consts::PI);
            let sw = if sw.abs() < 1e-4 {
                1.5 * std::f64::consts::PI
            } else {
                sw
            };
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
            let sw = if sw.abs() < 1e-4 {
                std::f64::consts::PI
            } else {
                sw
            };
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

pub(super) fn is_closed_path(path: &BezPath) -> bool {
    matches!(path.elements().last(), Some(PathEl::ClosePath))
}

pub(super) fn normalize_vec(dx: f64, dy: f64) -> Option<(f64, f64)> {
    let len = dx.hypot(dy);
    if len > 1e-6 && len.is_finite() {
        Some((dx / len, dy / len))
    } else {
        None
    }
}

pub(super) fn path_end_tangents(path: &BezPath) -> Option<PathEndTangents> {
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
                    && let Some(d) = normalize_vec(c.x - cur.x, c.y - cur.y)
                        .or_else(|| normalize_vec(p.x - cur.x, p.y - cur.y))
                {
                    first = Some(PathEndpointTangent {
                        point: cur,
                        dir: (-d.0, -d.1),
                    });
                }
                if let Some(d) = normalize_vec(p.x - c.x, p.y - c.y)
                    .or_else(|| normalize_vec(p.x - cur.x, p.y - cur.y))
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

pub(super) fn trim_straight_endpoints(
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
        els[0] = PathEl::MoveTo(Point::new(
            p0.x - dir_start.0 * trim_start,
            p0.y - dir_start.1 * trim_start,
        ));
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
            *p_last = Point::new(
                p_last.x - dir_end.0 * trim_end,
                p_last.y - dir_end.1 * trim_end,
            );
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
        let mid = Point::new(
            tip.x - dir_x * head_len * 0.5,
            tip.y - dir_y * head_len * 0.5,
        );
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
        let notch = Point::new(
            tip.x - dir_x * head_len * 0.72,
            tip.y - dir_y * head_len * 0.72,
        );
        path.line_to(notch);
    }
    path.line_to(Point::new(base.x - px, base.y - py));
    path.close_path();
    (
        head_len * 0.65,
        plain_arrow_box(path, Some(stroke_color), None, 0.0),
    )
}

pub(super) fn plain_arrow_box(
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

pub(super) fn find_child_local<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

pub(super) fn attr_local_str<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}
