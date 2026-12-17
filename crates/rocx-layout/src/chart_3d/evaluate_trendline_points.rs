use super::{
    AxisScale, BarGrouping, BezPath, ChartCtx, ChartKind, ChartTextStyle, DiagramShapeBox, IsoProj,
    MAX_TRENDLINE_SAMPLES, ParsedPlot, ParsedSeries, Point, PointLabelInput, Rect, RgbColor, Shape,
    ShapeStrokeDash, TrendKind, TrendlineSpec, View3DSpec, compute_value_domain, emit_3d_walls,
    format_tick_num, make_box, push_shape, push_text_shape, quad_path,
};

pub(super) fn contour_band_color(t: f64, band_colors: &[RgbColor]) -> RgbColor {
    const CONTOUR_RAMP: [RgbColor; 6] = [
        RgbColor::new(49, 130, 189),
        RgbColor::new(107, 174, 214),
        RgbColor::new(161, 217, 155),
        RgbColor::new(254, 224, 139),
        RgbColor::new(253, 174, 97),
        RgbColor::new(213, 62, 79),
    ];
    let ramp = if band_colors.is_empty() {
        &CONTOUR_RAMP[..]
    } else {
        band_colors
    };
    let idx = ((t.clamp(0.0, 0.9999)) * ramp.len() as f64).floor() as usize;
    ramp[idx.min(ramp.len() - 1)]
}

/// Renders `surfaceChart` (2D contour grid) and `surface3DChart` (isometric wireframe/contour mesh).
pub(crate) fn render_surface_chart(
    plot: &ParsedPlot,
    view: View3DSpec,
    y_scale: AxisScale,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    let n_ser = plot.series.len();
    let n_pts = plot
        .series
        .iter()
        .map(|s| s.values.len())
        .max()
        .unwrap_or(0);
    if n_ser == 0 || n_pts == 0 {
        return;
    }
    let (v_lo, v_hi) = compute_value_domain(
        ChartKind::Surface,
        BarGrouping::Clustered,
        &plot.series,
        n_pts,
    );
    let span = (v_hi - v_lo).max(1e-9);
    let is_3d = plot.kind == ChartKind::Surface3D;

    if !is_3d {
        let cell_w = plot_rect.width() / n_pts as f64;
        let cell_h = plot_rect.height() / n_ser as f64;
        for (r, ser) in plot.series.iter().enumerate() {
            for c in 0..n_pts {
                let z = ser.values.get(c).copied().unwrap_or(0.0);
                let t = ((z - v_lo) / span).clamp(0.0, 1.0);
                let fill = if plot.wireframe {
                    None
                } else {
                    Some(contour_band_color(t, &plot.band_colors))
                };
                let rect = Rect::new(
                    plot_rect.x0 + c as f64 * cell_w,
                    plot_rect.y1 - (r + 1) as f64 * cell_h,
                    plot_rect.x0 + (c + 1) as f64 * cell_w,
                    plot_rect.y1 - r as f64 * cell_h,
                );
                push_shape(
                    out,
                    make_box(
                        rect,
                        None,
                        fill,
                        None,
                        Some(RgbColor::new(160, 160, 160)),
                        0.4,
                        ShapeStrokeDash::Solid,
                    ),
                );
            }
        }
        return;
    }

    let proj = IsoProj::new(plot_rect, view, y_scale);
    emit_3d_walls(proj, out);
    let rows = n_ser.max(2);
    let cols = n_pts.max(2);
    let get_z = |r: usize, c: usize| -> f64 {
        plot.series
            .get(r.min(n_ser - 1))
            .and_then(|s| s.values.get(c.min(s.values.len().saturating_sub(1))))
            .copied()
            .unwrap_or(v_lo)
    };

    for r in (0..rows - 1).rev() {
        let z0 = r as f64 / (rows - 1) as f64;
        let z1 = (r + 1) as f64 / (rows - 1) as f64;
        for c in 0..(cols - 1) {
            let x0 = proj.front_rect.x0 + (c as f64 / (cols - 1) as f64) * proj.front_rect.width();
            let x1 =
                proj.front_rect.x0 + ((c + 1) as f64 / (cols - 1) as f64) * proj.front_rect.width();
            let v00 = get_z(r, c);
            let v10 = get_z(r, c + 1);
            let v11 = get_z(r + 1, c + 1);
            let v01 = get_z(r + 1, c);
            let avg = 0.25 * (v00 + v10 + v11 + v01);
            let t = ((avg - v_lo) / span).clamp(0.0, 1.0);
            let fill = if plot.wireframe {
                None
            } else {
                Some(contour_band_color(t, &plot.band_colors))
            };
            let quad = quad_path([
                proj.pt(x0, proj.map_y(v00), z0),
                proj.pt(x1, proj.map_y(v10), z0),
                proj.pt(x1, proj.map_y(v11), z1),
                proj.pt(x0, proj.map_y(v01), z1),
            ]);
            push_shape(
                out,
                make_box(
                    quad.bounding_box(),
                    Some(quad),
                    fill,
                    None,
                    Some(RgbColor::new(110, 110, 110)),
                    0.5,
                    ShapeStrokeDash::Solid,
                ),
            );
        }
    }
}

/// Solves a dense `n x n` linear system via Gaussian elimination with partial pivoting.
/// Returns `None` if singular or non-finite.
pub(crate) fn solve_linear_system(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Option<Vec<f64>> {
    let n = b.len();
    if n == 0 || a.len() != n {
        return None;
    }
    for col in 0..n {
        let mut best_row = col;
        let mut best_abs = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            let val = row[col].abs();
            if val > best_abs {
                best_abs = val;
                best_row = r;
            }
        }
        if !best_abs.is_finite() || best_abs < 1e-12 {
            return None;
        }
        if best_row != col {
            a.swap(col, best_row);
            b.swap(col, best_row);
        }
        let pivot = a[col][col];
        for r in (col + 1)..n {
            let factor = a[r][col] / pivot;
            for c in col..n {
                a[r][c] -= factor * a[col][c];
            }
            b[r] -= factor * b[col];
        }
    }
    let mut x = vec![0.0_f64; n];
    for r in (0..n).rev() {
        let mut sum = b[r];
        for c in (r + 1)..n {
            sum -= a[r][c] * x[c];
        }
        let val = sum / a[r][r];
        if !val.is_finite() {
            return None;
        }
        x[r] = val;
    }
    Some(x)
}

pub(super) fn fit_linear_ols(pts: &[(f64, f64)], intercept: Option<f64>) -> Option<(f64, f64)> {
    if pts.is_empty() {
        return None;
    }
    if let Some(b) = intercept {
        if !b.is_finite() {
            return None;
        }
        let num: f64 = pts.iter().map(|(x, y)| x * (y - b)).sum();
        let den: f64 = pts.iter().map(|(x, _)| x * x).sum();
        if !den.is_finite() || den.abs() < 1e-12 {
            return None;
        }
        let m = num / den;
        return m.is_finite().then_some((m, b));
    }
    if pts.len() < 2 {
        return None;
    }
    let n = pts.len() as f64;
    let mx = pts.iter().map(|(x, _)| x).sum::<f64>() / n;
    let my = pts.iter().map(|(_, y)| y).sum::<f64>() / n;
    let num: f64 = pts.iter().map(|(x, y)| (x - mx) * (y - my)).sum();
    let den: f64 = pts.iter().map(|(x, _)| (x - mx) * (x - mx)).sum();
    if !den.is_finite() || den.abs() < 1e-12 {
        return None;
    }
    let m = num / den;
    let b = my - m * mx;
    (m.is_finite() && b.is_finite()).then_some((m, b))
}

pub(super) fn fit_polynomial(
    pts: &[(f64, f64)],
    order: usize,
    intercept: Option<f64>,
) -> Option<Vec<f64>> {
    let deg = order.clamp(2, 6);
    if pts.len() <= deg {
        return None;
    }
    if let Some(c0) = intercept {
        if !c0.is_finite() {
            return None;
        }
        let mut mat = vec![vec![0.0_f64; deg]; deg];
        let mut rhs = vec![0.0_f64; deg];
        for &(x, y) in pts {
            let mut xp = vec![0.0_f64; deg * 2 + 1];
            xp[0] = 1.0;
            for k in 1..xp.len() {
                xp[k] = xp[k - 1] * x;
            }
            for i in 0..deg {
                rhs[i] += xp[i + 1] * (y - c0);
                for j in 0..deg {
                    mat[i][j] += xp[i + j + 2];
                }
            }
        }
        let mut coeffs = vec![c0];
        coeffs.extend(solve_linear_system(mat, rhs)?);
        return Some(coeffs);
    }

    let dim = deg + 1;
    let mut mat = vec![vec![0.0_f64; dim]; dim];
    let mut rhs = vec![0.0_f64; dim];
    for &(x, y) in pts {
        let mut xp = vec![0.0_f64; dim * 2];
        xp[0] = 1.0;
        for k in 1..xp.len() {
            xp[k] = xp[k - 1] * x;
        }
        for i in 0..dim {
            rhs[i] += xp[i] * y;
            for j in 0..dim {
                mat[i][j] += xp[i + j];
            }
        }
    }
    solve_linear_system(mat, rhs)
}

pub(crate) fn evaluate_trendline_points(
    kind: TrendKind,
    pts: &[(f64, f64)],
    forward: f64,
    backward: f64,
    intercept: Option<f64>,
) -> Vec<(f64, f64)> {
    let valid: Vec<(f64, f64)> = pts
        .iter()
        .copied()
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect();
    if valid.len() < 2 {
        return Vec::new();
    }
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    for &(x, _) in &valid {
        x_min = x_min.min(x);
        x_max = x_max.max(x);
    }
    let span = (x_max - x_min).max(1.0);
    let x_lo = x_min - backward.clamp(0.0, span * 4.0);
    let x_hi = x_max + forward.clamp(0.0, span * 4.0);

    if let TrendKind::MovingAvg(period) = kind {
        let p = period.clamp(2, valid.len());
        let mut out = Vec::new();
        for i in (p - 1)..valid.len() {
            let avg = valid[(i + 1 - p)..=i].iter().map(|(_, y)| y).sum::<f64>() / p as f64;
            if avg.is_finite() {
                out.push((valid[i].0, avg));
            }
        }
        return out;
    }

    let mut sampled = Vec::with_capacity(MAX_TRENDLINE_SAMPLES + 1);
    match kind {
        TrendKind::Linear => {
            let Some((m, b)) = fit_linear_ols(&valid, intercept) else {
                return Vec::new();
            };
            for s in 0..=MAX_TRENDLINE_SAMPLES {
                let x = x_lo + (x_hi - x_lo) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                let y = m * x + b;
                if y.is_finite() {
                    sampled.push((x, y));
                }
            }
        }
        TrendKind::Exponential => {
            let log_pts: Vec<(f64, f64)> = valid
                .iter()
                .filter(|(_, y)| *y > 0.0)
                .map(|&(x, y)| (x, y.ln()))
                .collect();
            let ln_ic = intercept.filter(|&v| v > 0.0).map(f64::ln);
            let Some((b, ln_a)) = fit_linear_ols(&log_pts, ln_ic) else {
                return Vec::new();
            };
            let a = ln_a.exp();
            for s in 0..=MAX_TRENDLINE_SAMPLES {
                let x = x_lo + (x_hi - x_lo) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                let y = a * (b * x).clamp(-50.0, 50.0).exp();
                if y.is_finite() {
                    sampled.push((x, y));
                }
            }
        }
        TrendKind::Logarithmic => {
            let ln_pts: Vec<(f64, f64)> = valid
                .iter()
                .filter(|(x, _)| *x > 0.0)
                .map(|&(x, y)| (x.ln(), y))
                .collect();
            let Some((a, b)) = fit_linear_ols(&ln_pts, None) else {
                return Vec::new();
            };
            let start_x = x_lo.max(1e-4);
            if x_hi <= start_x {
                return Vec::new();
            }
            for s in 0..=MAX_TRENDLINE_SAMPLES {
                let x = start_x + (x_hi - start_x) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                let y = a * x.ln() + b;
                if y.is_finite() {
                    sampled.push((x, y));
                }
            }
        }
        TrendKind::Power => {
            let p_pts: Vec<(f64, f64)> = valid
                .iter()
                .filter(|(x, y)| *x > 0.0 && *y > 0.0)
                .map(|&(x, y)| (x.ln(), y.ln()))
                .collect();
            let Some((b, ln_a)) = fit_linear_ols(&p_pts, None) else {
                return Vec::new();
            };
            let a = ln_a.exp();
            let start_x = x_lo.max(1e-4);
            if x_hi <= start_x {
                return Vec::new();
            }
            for s in 0..=MAX_TRENDLINE_SAMPLES {
                let x = start_x + (x_hi - start_x) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                let y = a * x.powf(b);
                if y.is_finite() {
                    sampled.push((x, y));
                }
            }
        }
        TrendKind::Polynomial(order) => {
            // Center & normalize x when intercept is None to keep Vandermonde well-conditioned.
            if intercept.is_some() {
                let Some(coeffs) = fit_polynomial(&valid, order, intercept) else {
                    return Vec::new();
                };
                for s in 0..=MAX_TRENDLINE_SAMPLES {
                    let x = x_lo + (x_hi - x_lo) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                    let mut y = 0.0;
                    let mut xp = 1.0;
                    for &c in &coeffs {
                        y += c * xp;
                        xp *= x;
                    }
                    if y.is_finite() {
                        sampled.push((x, y));
                    }
                }
            } else {
                let x_mid = 0.5 * (x_min + x_max);
                let x_scale = (0.5 * (x_max - x_min)).max(1.0);
                let norm_pts: Vec<(f64, f64)> = valid
                    .iter()
                    .map(|&(x, y)| ((x - x_mid) / x_scale, y))
                    .collect();
                let Some(coeffs) = fit_polynomial(&norm_pts, order, None) else {
                    return Vec::new();
                };
                for s in 0..=MAX_TRENDLINE_SAMPLES {
                    let x = x_lo + (x_hi - x_lo) * (s as f64 / MAX_TRENDLINE_SAMPLES as f64);
                    let u = (x - x_mid) / x_scale;
                    let mut y = 0.0;
                    let mut up = 1.0;
                    for &c in &coeffs {
                        y += c * up;
                        up *= u;
                    }
                    if y.is_finite() {
                        sampled.push((x, y));
                    }
                }
            }
        }
        TrendKind::MovingAvg(_) => {}
    }
    sampled
}

/// Renders trendlines for a series on a Cartesian/scatter/bubble plot.
pub(super) fn interp_curve_y(curve: &[(f64, f64)], target_x: f64) -> Option<f64> {
    if curve.is_empty() {
        return None;
    }
    if target_x <= curve[0].0 {
        return Some(curve[0].1);
    }
    for w in curve.windows(2) {
        if target_x >= w[0].0 && target_x <= w[1].0 {
            let dx = (w[1].0 - w[0].0).abs();
            if dx < 1e-12 {
                return Some(w[0].1);
            }
            let t = (target_x - w[0].0) / (w[1].0 - w[0].0);
            return Some(w[0].1 + t * (w[1].1 - w[0].1));
        }
    }
    curve.last().map(|p| p.1)
}

pub(super) fn compute_trend_r_squared(pts: &[(f64, f64)], curve: &[(f64, f64)]) -> Option<f64> {
    let valid: Vec<(f64, f64)> = pts
        .iter()
        .copied()
        .filter(|(x, y)| x.is_finite() && y.is_finite())
        .collect();
    if valid.len() < 2 || curve.len() < 2 {
        return None;
    }
    let mean_y = valid.iter().map(|(_, y)| y).sum::<f64>() / valid.len() as f64;
    let ss_tot: f64 = valid.iter().map(|(_, y)| (y - mean_y) * (y - mean_y)).sum();
    if ss_tot <= 1e-12 {
        return None;
    }
    let mut ss_res = 0.0;
    for &(x, y) in &valid {
        let yh = interp_curve_y(curve, x)?;
        ss_res += (y - yh) * (y - yh);
    }
    let r2 = 1.0 - (ss_res / ss_tot);
    r2.is_finite().then_some(r2)
}

pub(super) fn format_trendline_annotation(
    tl: &TrendlineSpec,
    pts: &[(f64, f64)],
    curve: &[(f64, f64)],
) -> String {
    let mut parts = Vec::new();
    if tl.disp_eq {
        let eq = match tl.kind {
            TrendKind::Linear => {
                if let Some((m, b)) = fit_linear_ols(pts, tl.intercept) {
                    format!("y = {m:.2}x + {b:.2}")
                } else {
                    "y = mx + b".to_owned()
                }
            }
            TrendKind::Exponential => "y = a·e^(bx)".to_owned(),
            TrendKind::Logarithmic => "y = a·ln(x) + b".to_owned(),
            TrendKind::Polynomial(_) => "poly fit".to_owned(),
            TrendKind::Power => "y = a·x^b".to_owned(),
            TrendKind::MovingAvg(_) => "moving avg".to_owned(),
        };
        parts.push(eq);
    }
    if tl.disp_r_sqr
        && let Some(r2) = compute_trend_r_squared(pts, curve)
    {
        parts.push(format!("R² = {r2:.3}"));
    }
    parts.join("  ")
}

pub(crate) fn render_series_trendlines(
    ctx: &ChartCtx<'_>,
    ser: &ParsedSeries,
    pts: &[(f64, f64)],
    map_point: &dyn Fn(f64, f64) -> Point,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    for tl in &ser.trendlines {
        let curve = evaluate_trendline_points(tl.kind, pts, tl.forward, tl.backward, tl.intercept);
        if curve.len() < 2 {
            continue;
        }
        let mut path = BezPath::new();
        let mut last_pt = Point::ZERO;
        for (idx, &(x, y)) in curve.iter().enumerate() {
            let mapped = map_point(x, y);
            let clamped = Point::new(
                mapped.x.clamp(plot_rect.x0, plot_rect.x1),
                mapped.y.clamp(plot_rect.y0, plot_rect.y1),
            );
            if idx == 0 {
                path.move_to(clamped);
            } else {
                path.line_to(clamped);
            }
            last_pt = clamped;
        }
        let stroke_col = tl
            .stroke_color
            .or(ser.style.stroke_color)
            .or(ser.style.fill_color)
            .unwrap_or(RgbColor::new(89, 89, 89));
        push_shape(
            out,
            make_box(
                path.bounding_box(),
                Some(path),
                None,
                None,
                Some(stroke_col),
                tl.stroke_width_pt.max(1.0),
                tl.stroke_dash,
            ),
        );
        if tl.disp_eq || tl.disp_r_sqr {
            let label = format_trendline_annotation(tl, pts, &curve);
            let y_max0 = (plot_rect.y1 - 14.0).max(plot_rect.y0 + 2.0);
            let y0 = (last_pt.y - 14.0).clamp(plot_rect.y0 + 2.0, y_max0);
            let y1 = (y0 + 12.0).min(plot_rect.y1 - 2.0);
            let x1 = last_pt.x.clamp(
                (plot_rect.x0 + 64.0).min(plot_rect.x1 - 2.0),
                plot_rect.x1 - 2.0,
            );
            let x0 = (x1 - 108.0).max(plot_rect.x0 + 2.0);
            let lrect = Rect::new(x0, y0, x1, y1);
            if !label.is_empty() && lrect.width() >= 18.0 && lrect.height() >= 8.0 {
                push_text_shape(
                    out,
                    ctx,
                    &label,
                    lrect,
                    ChartTextStyle {
                        size_pt: 7.5,
                        bold: false,
                        color: stroke_col,
                        align: 'r',
                    },
                );
            }
        }
    }
}

/// Computes `(plus_delta, minus_delta)` arrays for `<c:errBars>`.
pub(crate) fn compute_error_deltas(
    ser: &ParsedSeries,
    err: &crate::chart::ErrorBarsSpec,
) -> Vec<(f64, f64)> {
    let vals = if err.err_dir_x {
        &ser.x_values
    } else {
        &ser.values
    };
    let n = vals.len();
    if n == 0 {
        return Vec::new();
    }
    let finite_vals: Vec<f64> = vals.iter().copied().filter(|v| v.is_finite()).collect();
    let mean = if finite_vals.is_empty() {
        0.0
    } else {
        finite_vals.iter().sum::<f64>() / finite_vals.len() as f64
    };
    let std_dev = if finite_vals.len() >= 2 {
        let var = finite_vals
            .iter()
            .map(|v| (v - mean) * (v - mean))
            .sum::<f64>()
            / (finite_vals.len() - 1) as f64;
        var.sqrt()
    } else {
        0.0
    };

    (0..n)
        .map(|i| {
            let v = vals[i];
            match err.val_type {
                crate::chart::ErrorValType::Fixed => {
                    let d = err.val.abs();
                    (d, d)
                }
                crate::chart::ErrorValType::Percentage => {
                    let d = (v * err.val / 100.0).abs();
                    (d, d)
                }
                crate::chart::ErrorValType::StdDev => {
                    let mult = if err.val > 0.0 { err.val } else { 1.0 };
                    let d = (std_dev * mult).abs();
                    (d, d)
                }
                crate::chart::ErrorValType::StdErr => {
                    let d = std_dev / (finite_vals.len().max(1) as f64).sqrt();
                    (d, d)
                }
                crate::chart::ErrorValType::Custom => (
                    err.plus.get(i).copied().unwrap_or(0.0).abs(),
                    err.minus.get(i).copied().unwrap_or(0.0).abs(),
                ),
            }
        })
        .collect()
}

/// Renders error bars (`<c:errBars>`) for one series at resolved screen anchor points.
pub(crate) fn render_series_error_bars(
    ser: &ParsedSeries,
    anchors: &[(f64, f64, Point)],
    map_xy: &dyn Fn(f64, f64) -> Point,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    render_series_error_bars_scaled(ser, anchors, None, map_xy, plot_rect, out);
}

/// Renders error bars with optional per-point Y scale factors (for `percentStacked` charts).
pub(crate) fn render_series_error_bars_scaled(
    ser: &ParsedSeries,
    anchors: &[(f64, f64, Point)],
    y_scales: Option<&[f64]>,
    map_xy: &dyn Fn(f64, f64) -> Point,
    plot_rect: Rect,
    out: &mut Vec<DiagramShapeBox>,
) {
    for err in &ser.error_bars {
        let deltas = compute_error_deltas(ser, err);
        let col = err.stroke_color.unwrap_or(RgbColor::new(89, 89, 89));
        let sw = err.stroke_width_pt.max(0.75);
        for (i, &(xv, yv, center)) in anchors.iter().enumerate() {
            let Some(&(raw_plus, raw_minus)) = deltas.get(i) else {
                continue;
            };
            let s_factor = if err.err_dir_x {
                1.0
            } else {
                y_scales.and_then(|arr| arr.get(i).copied()).unwrap_or(1.0)
            };
            let plus_d = raw_plus * s_factor;
            let minus_d = raw_minus * s_factor;
            let (p_hi, p_lo) = if err.err_dir_x {
                let p_plus = if err.show_plus {
                    map_xy(xv + plus_d, yv)
                } else {
                    center
                };
                let p_minus = if err.show_minus {
                    map_xy(xv - minus_d, yv)
                } else {
                    center
                };
                (p_plus, p_minus)
            } else {
                let p_plus = if err.show_plus {
                    map_xy(xv, yv + plus_d)
                } else {
                    center
                };
                let p_minus = if err.show_minus {
                    map_xy(xv, yv - minus_d)
                } else {
                    center
                };
                (p_plus, p_minus)
            };
            let clamp_pt = |pt: Point| {
                Point::new(
                    pt.x.clamp(plot_rect.x0, plot_rect.x1),
                    pt.y.clamp(plot_rect.y0, plot_rect.y1),
                )
            };
            let a = clamp_pt(p_hi);
            let b = clamp_pt(p_lo);
            if a.distance(b) < 0.5 {
                continue;
            }
            let mut path = BezPath::new();
            path.move_to(a);
            path.line_to(b);
            if !err.no_end_cap {
                let cap = 3.0;
                if (a.x - b.x).abs() >= (a.y - b.y).abs() {
                    if err.show_plus {
                        path.move_to(Point::new(a.x, a.y - cap));
                        path.line_to(Point::new(a.x, a.y + cap));
                    }
                    if err.show_minus {
                        path.move_to(Point::new(b.x, b.y - cap));
                        path.line_to(Point::new(b.x, b.y + cap));
                    }
                } else {
                    if err.show_plus {
                        path.move_to(Point::new(a.x - cap, a.y));
                        path.line_to(Point::new(a.x + cap, a.y));
                    }
                    if err.show_minus {
                        path.move_to(Point::new(b.x - cap, b.y));
                        path.line_to(Point::new(b.x + cap, b.y));
                    }
                }
            }
            push_shape(
                out,
                make_box(
                    path.bounding_box(),
                    Some(path),
                    None,
                    None,
                    Some(col),
                    sw,
                    err.stroke_dash,
                ),
            );
        }
    }
}

/// Formats and emits one `<c:dLbls>` / `<c:dLbl>` label with optional leader line.
pub(crate) fn emit_data_label(
    ctx: &ChartCtx<'_>,
    plot_dlbls: &crate::chart::DataLabelSpec,
    inp: &PointLabelInput<'_>,
    out: &mut Vec<DiagramShapeBox>,
) {
    let resolved = inp.ser.resolve_point_label_spec(plot_dlbls, inp.pt_idx);
    if resolved.deleted {
        return;
    }
    let mut parts = Vec::new();
    if resolved.show_ser_name && !inp.ser.name.is_empty() {
        parts.push(inp.ser.name.clone());
    }
    if resolved.show_cat_name && !inp.category.is_empty() {
        parts.push(inp.category.to_owned());
    }
    if resolved.show_val && inp.val.is_finite() {
        parts.push(format_tick_num(inp.val));
    }
    if resolved.show_percent
        && let Some(p) = inp.pct
        && p.is_finite()
    {
        parts.push(format!("{:.0}%", p * 100.0));
    }
    if parts.is_empty() {
        return;
    }
    let sep = resolved.separator.as_deref().unwrap_or(", ");
    let text = parts.join(sep);
    let pos = resolved.pos.as_deref().unwrap_or(inp.default_pos);
    let (dx, dy, align) = match pos {
        "b" | "inBase" => (0.0, 10.0, 'c'),
        "l" => (-22.0, 0.0, 'r'),
        "r" => (22.0, 0.0, 'l'),
        "outEnd" if inp.outer_anchor.is_none() && inp.default_pos == "r" => (22.0, 0.0, 'l'),
        "ctr" | "inEnd" => (0.0, 0.0, 'c'),
        _ => (0.0, -10.0, 'c'),
    };
    let center = inp
        .outer_anchor
        .unwrap_or(Point::new(inp.anchor.x + dx, inp.anchor.y + dy));
    let safe = inp.bounds.inset(2.0);
    let lrect = Rect::new(
        (center.x - 24.0).clamp(safe.x0, (safe.x1 - 12.0).max(safe.x0)),
        (center.y - 6.0).clamp(safe.y0, (safe.y1 - 8.0).max(safe.y0)),
        (center.x + 24.0).clamp((safe.x0 + 12.0).min(safe.x1), safe.x1),
        (center.y + 6.0).clamp((safe.y0 + 8.0).min(safe.y1), safe.y1),
    );
    if lrect.width() < 8.0 || lrect.height() < 6.0 {
        return;
    }
    if resolved.show_leader_lines
        && let Some(outer) = inp.outer_anchor
        && inp.anchor.distance(outer) > 3.0
    {
        let mut lp = BezPath::new();
        lp.move_to(inp.anchor);
        lp.line_to(outer);
        push_shape(
            out,
            make_box(
                lp.bounding_box(),
                Some(lp),
                None,
                None,
                Some(RgbColor::new(140, 140, 140)),
                0.65,
                ShapeStrokeDash::Solid,
            ),
        );
    }
    push_text_shape(
        out,
        ctx,
        &text,
        lrect,
        ChartTextStyle {
            size_pt: 7.5,
            bold: false,
            color: RgbColor::new(64, 64, 64),
            align,
        },
    );
}
