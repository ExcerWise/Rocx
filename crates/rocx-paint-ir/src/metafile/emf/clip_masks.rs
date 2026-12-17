use super::Canvas;

// ---------------- Clipping & Software 2D Rasterizer ----------------

pub(crate) fn rasterize_path_mask(
    width: u32,
    height: u32,
    polys: &[Vec<(f64, f64)>],
    nonzero: bool,
) -> Vec<u8> {
    let len = (width as usize).saturating_mul(height as usize);
    let mut mask = vec![0_u8; len];
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for poly in polys {
        for &(_, y) in poly {
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }
    if !min_y.is_finite() || !max_y.is_finite() {
        return mask;
    }
    let y0 = (min_y.floor() as i32).max(0);
    let y1 = (max_y.ceil() as i32).min(height as i32 - 1);
    let mut crossings: Vec<(f64, i32)> = Vec::new();
    for py in y0..=y1 {
        let sy = f64::from(py) + 0.5;
        crossings.clear();
        for poly in polys {
            collect_poly_crossings(poly, sy, &mut crossings);
        }
        if crossings.len() < 2 {
            continue;
        }
        crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let row_off = (py as usize) * (width as usize);
        if nonzero {
            let mut wind = 0_i32;
            let mut span_start = 0.0_f64;
            for &(x, dir) in &crossings {
                let was = wind != 0;
                wind += dir;
                if !was && wind != 0 {
                    span_start = x;
                } else if was && wind == 0 {
                    mark_mask_span(&mut mask[row_off..row_off + width as usize], span_start, x);
                }
            }
        } else {
            for pair in crossings.as_chunks::<2>().0 {
                mark_mask_span(
                    &mut mask[row_off..row_off + width as usize],
                    pair[0].0,
                    pair[1].0,
                );
            }
        }
    }
    mask
}

pub(in super::super) fn mark_mask_span(row: &mut [u8], x0: f64, x1: f64) {
    let start = (x0.ceil() as i32).max(0) as usize;
    let end = (x1.floor() as i32).min(row.len() as i32 - 1);
    if end < 0 || start > end as usize {
        return;
    }
    for cell in &mut row[start..=end as usize] {
        *cell = 1;
    }
}

pub(crate) fn combine_clip_mask(existing: Option<&[u8]>, incoming: &[u8], mode: u32) -> Vec<u8> {
    if mode == 5 {
        return incoming.to_vec();
    }
    let Some(cur) = existing else {
        return match mode {
            4 => incoming.iter().map(|&v| u8::from(v == 0)).collect(),
            _ => incoming.to_vec(),
        };
    };
    compose_clip_masks(cur, incoming, mode)
}

pub(crate) fn compose_clip_masks(a: &[u8], b: &[u8], mode: u32) -> Vec<u8> {
    a.iter()
        .zip(b.iter())
        .map(|(&ca, &cb)| {
            let hit = match mode {
                1 => ca != 0 && cb != 0,
                2 => ca != 0 || cb != 0,
                3 => (ca != 0) ^ (cb != 0),
                4 => ca != 0 && cb == 0,
                _ => cb != 0,
            };
            u8::from(hit)
        })
        .collect()
}

pub(in super::super) fn collect_poly_crossings(
    poly: &[(f64, f64)],
    sy: f64,
    out: &mut Vec<(f64, i32)>,
) {
    if poly.len() < 3 {
        return;
    }
    for i in 0..poly.len() {
        let (x0, y0) = poly[i];
        let (x1, y1) = poly[(i + 1) % poly.len()];
        let upward = y0 <= sy && sy < y1;
        let downward = y1 <= sy && sy < y0;
        if (upward || downward) && (y1 - y0).abs() > 1e-12 {
            let x = x0 + (sy - y0) * (x1 - x0) / (y1 - y0);
            out.push((x, if upward { 1 } else { -1 }));
        }
    }
}

pub(in super::super) fn fill_scanline_winding(
    canvas: &mut Canvas,
    py: i32,
    crossings: &[(f64, i32)],
    shader: &impl Fn(i32, i32) -> [u8; 4],
) {
    let mut wind = 0_i32;
    let mut span_start = 0.0_f64;
    for &(x, dir) in crossings {
        let was_inside = wind != 0;
        wind += dir;
        if !was_inside && wind != 0 {
            span_start = x;
        } else if was_inside && wind == 0 {
            fill_span_shader(canvas, py, span_start, x, shader);
        }
    }
}

pub(in super::super) fn fill_span_shader(
    canvas: &mut Canvas,
    py: i32,
    x0: f64,
    x1: f64,
    shader: &impl Fn(i32, i32) -> [u8; 4],
) {
    let start = (x0.ceil() as i32).max(0);
    let end = (x1.floor() as i32).min(canvas.width as i32 - 1);
    for px in start..=end {
        canvas.blend_pixel(px, py, shader(px, py));
    }
}
