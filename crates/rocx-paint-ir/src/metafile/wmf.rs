use super::{
    Arc, ArcKind, BrushKind, BrushStyle, Canvas, DEFAULT_METAFILE_H_PX, DEFAULT_METAFILE_W_PX,
    DiscoveryMode, EMF_SIGNATURE, FontFallbackSpec, FontRegistry, GdiFontStyle, GdiObject,
    MAX_METAFILE_DIM_PX, MAX_METAFILE_RECORDS, MAX_POLYGON_POINTS, MetafileVm, PaintError,
    PenStyle, RasterImageData, ShapingOptions, TextDrawParams, WMF_PLACEABLE_MAGIC,
    decode_ansi_bytes, decode_dib_bitmap, decode_emf, read_le_i16, read_le_u16, read_le_u32,
    segment_paragraph_runs, shape_run,
};

// "EMF+" in little-endian

/// Returns `true` when `bytes` starts with an Aldus Placeable WMF or standard WMF header.
pub(crate) fn is_wmf_signature(bytes: &[u8]) -> bool {
    if bytes.len() >= 4 && read_le_u32(bytes, 0) == Some(WMF_PLACEABLE_MAGIC) {
        return true;
    }
    if bytes.len() >= 18 {
        let mtype = read_le_u16(bytes, 0).unwrap_or(0);
        let hdr_words = read_le_u16(bytes, 2).unwrap_or(0);
        let version = read_le_u16(bytes, 4).unwrap_or(0);
        return (mtype == 1 || mtype == 2) && hdr_words == 9 && matches!(version, 0x0100 | 0x0300);
    }
    false
}

/// Returns `true` when `bytes` has a valid `EMR_HEADER` signature.
pub(crate) fn is_emf_signature(bytes: &[u8]) -> bool {
    bytes.len() >= 44
        && read_le_u32(bytes, 0) == Some(1)
        && read_le_u32(bytes, 4).is_some_and(|sz| sz >= 88)
        && read_le_u32(bytes, 40) == Some(EMF_SIGNATURE)
}

/// Decodes a WMF, EMF, or EMF+ metafile into a bounded straight-alpha RGBA8 raster preview.
pub(crate) fn decode_metafile_to_raster(bytes: &[u8]) -> Result<RasterImageData, PaintError> {
    if is_emf_signature(bytes) {
        decode_emf(bytes)
    } else if is_wmf_signature(bytes) {
        decode_wmf(bytes)
    } else {
        Err(PaintError::UnsupportedImageFormat(
            "not a recognized WMF or EMF metafile".to_owned(),
        ))
    }
}

pub(super) fn nonzero_ext(v: f64) -> f64 {
    if v.abs() < 1e-6 || !v.is_finite() {
        1.0
    } else {
        v
    }
}

pub(super) fn colorref_to_rgba(cref: u32) -> [u8; 4] {
    [
        (cref & 0xFF) as u8,
        ((cref >> 8) & 0xFF) as u8,
        ((cref >> 16) & 0xFF) as u8,
        255,
    ]
}

pub(crate) fn argb_to_rgba(argb: u32) -> [u8; 4] {
    [
        ((argb >> 16) & 0xFF) as u8,
        ((argb >> 8) & 0xFF) as u8,
        (argb & 0xFF) as u8,
        ((argb >> 24) & 0xFF) as u8,
    ]
}

pub(super) fn scale_dims_bounded(raw_w: f64, raw_h: f64) -> (u32, u32) {
    if !raw_w.is_finite() || !raw_h.is_finite() || raw_w <= 0.0 || raw_h <= 0.0 {
        return (DEFAULT_METAFILE_W_PX, DEFAULT_METAFILE_H_PX);
    }
    let max_side = raw_w.max(raw_h);
    let cap = f64::from(MAX_METAFILE_DIM_PX);
    let scale = if max_side > cap { cap / max_side } else { 1.0 };
    let w = (raw_w * scale).round().clamp(1.0, cap) as u32;
    let h = (raw_h * scale).round().clamp(1.0, cap) as u32;
    (w, h)
}

pub(crate) fn sample_elliptical_arc(
    box_pts: [f64; 4],
    start: (f64, f64),
    end: (f64, f64),
    clockwise: bool,
) -> Vec<(f64, f64)> {
    let [l, t, r, b] = box_pts;
    let (sx, sy) = start;
    let (ex, ey) = end;
    let cx = 0.5 * (l + r);
    let cy = 0.5 * (t + b);
    let rx = (0.5 * (r - l).abs()).max(1e-6);
    let ry = (0.5 * (b - t).abs()).max(1e-6);
    let a0 = ((sy - cy) / ry).atan2((sx - cx) / rx);
    let a1 = ((ey - cy) / ry).atan2((ex - cx) / rx);
    let mut sweep = a1 - a0;
    if clockwise {
        if sweep <= 1e-6 {
            sweep += std::f64::consts::TAU;
        }
    } else if sweep >= -1e-6 {
        sweep -= std::f64::consts::TAU;
    }
    let steps = 48;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let theta = a0 + sweep * (i as f64 / steps as f64);
        pts.push((cx + rx * theta.cos(), cy + ry * theta.sin()));
    }
    pts
}

pub(crate) fn fill_hatch_pixel(
    x: i32,
    y: i32,
    style: u32,
    fg: [u8; 4],
    bg: [u8; 4],
    opaque: bool,
) -> [u8; 4] {
    let mx = x.rem_euclid(8);
    let my = y.rem_euclid(8);
    let hit = match style {
        0 => my == 4,                    // HS_HORIZONTAL
        1 => mx == 4,                    // HS_VERTICAL
        2 => mx == (7 - my),             // HS_FDIAGONAL
        3 => mx == my,                   // HS_BDIAGONAL
        4 => mx == 4 || my == 4,         // HS_CROSS
        5 => mx == my || mx == (7 - my), // HS_DIAGCROSS
        _ => (mx + my).rem_euclid(4) == 0,
    };
    if hit {
        fg
    } else if opaque {
        bg
    } else {
        [0, 0, 0, 0]
    }
}

pub(super) fn emit_text_glyphs(
    canvas: &mut Canvas,
    registry: &FontRegistry,
    text: &str,
    params: &TextDrawParams<'_>,
) {
    let fallback = FontFallbackSpec {
        ascii: Some(params.family),
        h_ansi: Some(params.family),
        east_asia: None,
        cs: None,
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt: f64::from(params.font_px),
        bold: params.weight >= 600,
        italic: params.italic,
        ..ShapingOptions::default()
    };
    let script_runs = segment_paragraph_runs(text, false, &fallback);
    let mut shaped_runs = Vec::new();
    let mut total_w = 0.0_f64;
    let mut max_asc = f64::from(params.font_px) * 0.8;
    let mut max_desc = f64::from(params.font_px) * 0.2;
    for sr in script_runs {
        let slice = &text[sr.byte_range];
        if let Ok(shaped) = shape_run(registry, slice, &fallback, false, sr.script, &opts) {
            total_w += shaped.width_pt;
            max_asc = max_asc.max(shaped.ascent_pt);
            max_desc = max_desc.max(shaped.descent_pt);
            shaped_runs.push(shaped);
        }
    }
    let h_align = params.text_align & 0x06;
    let v_align = params.text_align & 0x18;
    let dx_start = match h_align {
        6 => -total_w * 0.5, // TA_CENTER
        2 => -total_w,       // TA_RIGHT
        _ => 0.0,
    };
    let dy_baseline = match v_align {
        24 => 0.0,      // TA_BASELINE
        8 => -max_desc, // TA_BOTTOM
        _ => max_asc,   // TA_TOP
    };
    let rad = -params.angle_deg.to_radians();
    let (sin_a, cos_a) = rad.sin_cos();
    let rot_pt = |lx: f64, ly: f64| -> (f64, f64) {
        (
            params.anchor.0 + lx * cos_a - ly * sin_a,
            params.anchor.1 + lx * sin_a + ly * cos_a,
        )
    };
    let mut pen_x = dx_start;
    for shaped in shaped_runs {
        let mut cursor = 0.0_f64;
        for span in &shaped.font_spans {
            for g in &shaped.glyphs[span.glyph_start..span.glyph_end] {
                let gx = pen_x + cursor + g.x_offset_pt;
                let gy = dy_baseline - g.y_offset_pt;
                if let Some(bez) = registry.glyph_outline(span.font_key, g.glyph_id, params.font_px)
                {
                    let polys = flatten_bez_to_polys(&bez, |px, py| rot_pt(gx + px, gy + py));
                    canvas.fill_polypolygon(&polys, true, params.color);
                }
                cursor += g.x_advance_pt;
            }
        }
        pen_x += shaped.width_pt;
    }
}

pub(crate) fn render_text_on_canvas(
    canvas: &mut Canvas,
    fonts: &mut Option<FontRegistry>,
    text: &str,
    params: &TextDrawParams<'_>,
) {
    let reg = fonts.get_or_insert_with(|| FontRegistry::new(DiscoveryMode::BundledOnly));
    emit_text_glyphs(canvas, reg, text, params);
}

pub(super) fn flatten_bez_to_polys(
    bez: &kurbo::BezPath,
    map: impl Fn(f64, f64) -> (f64, f64),
) -> Vec<Vec<(f64, f64)>> {
    let mut polys = Vec::new();
    let mut cur = Vec::new();
    kurbo::flatten(bez, 0.35, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            if cur.len() >= 3 {
                polys.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
            cur.push(map(p.x, p.y));
        }
        kurbo::PathEl::LineTo(p) => cur.push(map(p.x, p.y)),
        kurbo::PathEl::ClosePath => {
            if cur.len() >= 3 {
                polys.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
        _ => {}
    });
    if cur.len() >= 3 {
        polys.push(cur);
    }
    polys
}

// ---------------- WMF Decoder ----------------

pub(super) fn decode_wmf(bytes: &[u8]) -> Result<RasterImageData, PaintError> {
    let mut offset = 0usize;
    let mut header_org = (0.0_f64, 0.0_f64);
    let mut header_ext: Option<(f64, f64)> = None;
    let mut target_px: Option<(u32, u32)> = None;

    if read_le_u32(bytes, 0) == Some(WMF_PLACEABLE_MAGIC) {
        if bytes.len() < 40 {
            return Err(PaintError::InvalidRasterImage(
                "truncated placeable WMF".to_owned(),
            ));
        }
        let left = f64::from(read_le_i16(bytes, 6).unwrap_or(0));
        let top = f64::from(read_le_i16(bytes, 8).unwrap_or(0));
        let right = f64::from(read_le_i16(bytes, 10).unwrap_or(0));
        let bottom = f64::from(read_le_i16(bytes, 12).unwrap_or(0));
        let inch = f64::from(read_le_u16(bytes, 14).unwrap_or(96).max(1));
        let lw = (right - left).abs();
        let lh = (bottom - top).abs();
        if lw > 0.0 && lh > 0.0 {
            header_org = (left, top);
            header_ext = Some((right - left, bottom - top));
            target_px = Some(scale_dims_bounded(lw * 96.0 / inch, lh * 96.0 / inch));
        }
        offset = 22;
    }

    if bytes.len() < offset + 18 {
        return Err(PaintError::InvalidRasterImage(
            "truncated WMF header".to_owned(),
        ));
    }
    let hdr_words = usize::from(read_le_u16(bytes, offset + 2).unwrap_or(0));
    if hdr_words < 9 {
        return Err(PaintError::InvalidRasterImage(
            "invalid WMF header size".to_owned(),
        ));
    }
    let rec_start = offset + hdr_words * 2;
    if rec_start > bytes.len() {
        return Err(PaintError::InvalidRasterImage(
            "truncated WMF body".to_owned(),
        ));
    }

    let (win_org, win_ext, (w_px, h_px)) = if let (Some(ext), Some(px)) = (header_ext, target_px) {
        (header_org, ext, px)
    } else {
        prescan_wmf_bounds(&bytes[rec_start..])
    };

    let mut vm = MetafileVm::new(w_px, h_px, win_org, win_ext);
    let mut pos = rec_start;
    for _ in 0..MAX_METAFILE_RECORDS {
        if pos + 6 > bytes.len() {
            return Err(PaintError::InvalidRasterImage(
                "unexpected end of WMF records".to_owned(),
            ));
        }
        let rec_words = usize::try_from(read_le_u32(bytes, pos).unwrap_or(0))
            .map_err(|_| PaintError::InvalidRasterImage("invalid WMF record size".to_owned()))?;
        let rec_bytes = rec_words.saturating_mul(2);
        if rec_words < 3 || pos.saturating_add(rec_bytes) > bytes.len() {
            return Err(PaintError::InvalidRasterImage(
                "invalid WMF record bounds".to_owned(),
            ));
        }
        let func = read_le_u16(bytes, pos + 4).unwrap_or(0);
        if func == 0x0000 {
            return vm.finish();
        }
        let payload = &bytes[pos + 6..pos + rec_bytes];
        exec_wmf_record(&mut vm, func, payload);
        pos += rec_bytes;
    }
    vm.finish()
}

pub(super) fn prescan_wmf_bounds(records: &[u8]) -> ((f64, f64), (f64, f64), (u32, u32)) {
    let mut pos = 0usize;
    let mut org = (0.0, 0.0);
    let mut ext: Option<(f64, f64)> = None;
    for _ in 0..MAX_METAFILE_RECORDS {
        if pos + 6 > records.len() {
            break;
        }
        let rec_words = usize::try_from(read_le_u32(records, pos).unwrap_or(0)).unwrap_or(0);
        let rec_bytes = rec_words.saturating_mul(2);
        if rec_words < 3 || pos + rec_bytes > records.len() {
            break;
        }
        let func = read_le_u16(records, pos + 4).unwrap_or(0);
        if func == 0x0000 {
            break;
        }
        let p = &records[pos + 6..pos + rec_bytes];
        if func == 0x020B && p.len() >= 4 {
            org = (
                f64::from(read_le_i16(p, 2).unwrap_or(0)),
                f64::from(read_le_i16(p, 0).unwrap_or(0)),
            );
        } else if func == 0x020C && p.len() >= 4 {
            ext = Some((
                f64::from(read_le_i16(p, 2).unwrap_or(0)),
                f64::from(read_le_i16(p, 0).unwrap_or(0)),
            ));
            break;
        }
        pos += rec_bytes;
    }
    let e = ext.unwrap_or((
        f64::from(DEFAULT_METAFILE_W_PX),
        f64::from(DEFAULT_METAFILE_H_PX),
    ));
    let px = scale_dims_bounded(e.0.abs(), e.1.abs());
    (org, e, px)
}

pub(super) fn exec_wmf_record(vm: &mut MetafileVm, func: u16, p: &[u8]) {
    if !exec_wmf_state_record(vm, func, p) {
        exec_wmf_draw_record(vm, func, p);
    }
}

pub(super) fn exec_wmf_state_record(vm: &mut MetafileVm, func: u16, p: &[u8]) -> bool {
    match func {
        0x020B if p.len() >= 4 => {
            vm.dc.win_org = (
                f64::from(read_le_i16(p, 2).unwrap_or(0)),
                f64::from(read_le_i16(p, 0).unwrap_or(0)),
            );
        }
        0x020C if p.len() >= 4 => {
            vm.dc.win_ext = (
                nonzero_ext(f64::from(read_le_i16(p, 2).unwrap_or(1))),
                nonzero_ext(f64::from(read_le_i16(p, 0).unwrap_or(1))),
            );
            vm.has_win_ext = true;
        }
        0x020D if p.len() >= 4 => {
            vm.dc.vp_org = (
                f64::from(read_le_i16(p, 2).unwrap_or(0)),
                f64::from(read_le_i16(p, 0).unwrap_or(0)),
            );
        }
        0x020E if p.len() >= 4 => {
            vm.dc.vp_ext = (
                nonzero_ext(f64::from(read_le_i16(p, 2).unwrap_or(1))),
                nonzero_ext(f64::from(read_le_i16(p, 0).unwrap_or(1))),
            );
        }
        0x001E => vm.save_dc(),
        0x0127 if p.len() >= 2 => vm.restore_dc(i32::from(read_le_i16(p, 0).unwrap_or(-1))),
        0x0102 if p.len() >= 2 => vm.dc.bk_opaque = read_le_u16(p, 0) != Some(1),
        0x0106 if p.len() >= 2 => vm.dc.poly_winding = read_le_u16(p, 0) == Some(2),
        0x0201 if p.len() >= 4 => vm.dc.bk_color = colorref_to_rgba(read_le_u32(p, 0).unwrap_or(0)),
        0x0209 if p.len() >= 4 => {
            vm.dc.text_color = colorref_to_rgba(read_le_u32(p, 0).unwrap_or(0))
        }
        0x012E if p.len() >= 2 => vm.dc.text_align = u32::from(read_le_u16(p, 0).unwrap_or(0)),
        0x012D if p.len() >= 2 => vm.select_object(u32::from(read_le_u16(p, 0).unwrap_or(0))),
        0x01F0 if p.len() >= 2 => vm.delete_object(u32::from(read_le_u16(p, 0).unwrap_or(0))),
        0x02FA if p.len() >= 10 => {
            let style = u32::from(read_le_u16(p, 0).unwrap_or(0));
            let width = f64::from(read_le_i16(p, 2).unwrap_or(1).max(0));
            let color = colorref_to_rgba(read_le_u32(p, 6).unwrap_or(0));
            vm.alloc_first_free(GdiObject::Pen(PenStyle {
                style,
                width,
                color,
            }));
        }
        0x02FC if p.len() >= 8 => {
            let style = u32::from(read_le_u16(p, 0).unwrap_or(0));
            let color = colorref_to_rgba(read_le_u32(p, 2).unwrap_or(0));
            let hatch = u32::from(read_le_u16(p, 6).unwrap_or(0));
            let kind = match style {
                1 => BrushKind::Null,
                2 => BrushKind::Hatched {
                    style: hatch,
                    color,
                },
                _ => BrushKind::Solid(color),
            };
            vm.alloc_first_free(GdiObject::Brush(BrushStyle { kind }));
        }
        0x0142 if p.len() >= 4 + 40 => {
            // META_DIBCREATEPATTERNBRUSH
            let brush = decode_dib_bitmap(&p[4..], &p[4..], false)
                .map_or(BrushKind::Null, |img| BrushKind::Pattern(Arc::new(img)));
            vm.alloc_first_free(GdiObject::Brush(BrushStyle { kind: brush }));
        }
        0x02FB if p.len() >= 18 => {
            // META_CREATEFONTINDIRECT
            let h = f64::from(read_le_i16(p, 0).unwrap_or(-16));
            let esc = i32::from(read_le_i16(p, 4).unwrap_or(0));
            let weight = read_le_u16(p, 8).unwrap_or(400).clamp(100, 900);
            let italic = p.get(10).copied().unwrap_or(0) != 0;
            let face_raw = &p[18..p.len().min(50)];
            let end = face_raw
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(face_raw.len());
            let family = String::from_utf8_lossy(&face_raw[..end]).trim().to_owned();
            vm.alloc_first_free(GdiObject::Font(GdiFontStyle {
                height_logical: h,
                escapement_tenths: esc,
                weight,
                italic,
                family: if family.is_empty() {
                    "Arial".to_owned()
                } else {
                    family
                },
            }));
        }
        0x06FE | 0x02F9 | 0x01F7 | 0x00F7 | 0x02FD => vm.alloc_first_free(GdiObject::Other),
        0x0416 if p.len() >= 8 => {
            // META_INTERSECTCLIPRECT (b, r, t, l)
            let b = f64::from(read_le_i16(p, 0).unwrap_or(0));
            let r = f64::from(read_le_i16(p, 2).unwrap_or(0));
            let t = f64::from(read_le_i16(p, 4).unwrap_or(0));
            let l = f64::from(read_le_i16(p, 6).unwrap_or(0));
            vm.clip_rect(l, t, r, b, 1);
        }
        0x0415 if p.len() >= 8 => {
            // META_EXCLUDECLIPRECT (b, r, t, l)
            let b = f64::from(read_le_i16(p, 0).unwrap_or(0));
            let r = f64::from(read_le_i16(p, 2).unwrap_or(0));
            let t = f64::from(read_le_i16(p, 4).unwrap_or(0));
            let l = f64::from(read_le_i16(p, 6).unwrap_or(0));
            vm.clip_rect(l, t, r, b, 4);
        }
        _ => return false,
    }
    true
}

pub(super) fn exec_wmf_draw_record(vm: &mut MetafileVm, func: u16, p: &[u8]) {
    match func {
        0x0214 if p.len() >= 4 => {
            vm.move_to(
                f64::from(read_le_i16(p, 2).unwrap_or(0)),
                f64::from(read_le_i16(p, 0).unwrap_or(0)),
            );
        }
        0x0213 if p.len() >= 4 => {
            vm.draw_line_to(
                f64::from(read_le_i16(p, 2).unwrap_or(0)),
                f64::from(read_le_i16(p, 0).unwrap_or(0)),
            );
        }
        0x041B if p.len() >= 8 => {
            let b = f64::from(read_le_i16(p, 0).unwrap_or(0));
            let r = f64::from(read_le_i16(p, 2).unwrap_or(0));
            let t = f64::from(read_le_i16(p, 4).unwrap_or(0));
            let l = f64::from(read_le_i16(p, 6).unwrap_or(0));
            vm.draw_rect(l, t, r, b);
        }
        0x0418 if p.len() >= 8 => {
            let b = f64::from(read_le_i16(p, 0).unwrap_or(0));
            let r = f64::from(read_le_i16(p, 2).unwrap_or(0));
            let t = f64::from(read_le_i16(p, 4).unwrap_or(0));
            let l = f64::from(read_le_i16(p, 6).unwrap_or(0));
            vm.draw_ellipse(l, t, r, b);
        }
        0x061C if p.len() >= 12 => {
            let eh = f64::from(read_le_i16(p, 0).unwrap_or(0));
            let ew = f64::from(read_le_i16(p, 2).unwrap_or(0));
            let b = f64::from(read_le_i16(p, 4).unwrap_or(0));
            let r = f64::from(read_le_i16(p, 6).unwrap_or(0));
            let t = f64::from(read_le_i16(p, 8).unwrap_or(0));
            let l = f64::from(read_le_i16(p, 10).unwrap_or(0));
            vm.draw_round_rect(l, t, r, b, ew, eh);
        }
        0x0817 | 0x081A | 0x0830 if p.len() >= 16 => {
            let ey = f64::from(read_le_i16(p, 0).unwrap_or(0));
            let ex = f64::from(read_le_i16(p, 2).unwrap_or(0));
            let sy = f64::from(read_le_i16(p, 4).unwrap_or(0));
            let sx = f64::from(read_le_i16(p, 6).unwrap_or(0));
            let b = f64::from(read_le_i16(p, 8).unwrap_or(0));
            let r = f64::from(read_le_i16(p, 10).unwrap_or(0));
            let t = f64::from(read_le_i16(p, 12).unwrap_or(0));
            let l = f64::from(read_le_i16(p, 14).unwrap_or(0));
            let kind = match func {
                0x081A => ArcKind::Pie,
                0x0830 => ArcKind::Chord,
                _ => ArcKind::Arc,
            };
            vm.draw_arc_kind([l, t, r, b], [sx, sy, ex, ey], kind);
        }
        0x0324 => vm.draw_polygon(&read_wmf_points(p, 0)),
        0x0325 => vm.draw_polyline(&read_wmf_points(p, 0), false),
        0x0538 => {
            if let Some(polys) = read_wmf_polypolygon(p) {
                vm.draw_polypolygon(&polys);
            }
        }
        0x0521 if p.len() >= 6 => {
            // META_TEXTOUT: nChars(2), str(n), [pad], y(2), x(2)
            let n = usize::from(read_le_u16(p, 0).unwrap_or(0)).min(4096);
            let padded = (n + 1) & !1;
            if p.len() >= 2 + padded + 4 {
                let text = decode_ansi_bytes(&p[2..2 + n]);
                let y = f64::from(read_le_i16(p, 2 + padded).unwrap_or(0));
                let x = f64::from(read_le_i16(p, 2 + padded + 2).unwrap_or(0));
                vm.draw_text_record((x, y), &text, 0, None);
            }
        }
        0x0A32 if p.len() >= 8 => {
            // META_EXTTEXTOUT: y(2), x(2), nChars(2), fwOptions(2), [rect(8)], str(n)
            let y = f64::from(read_le_i16(p, 0).unwrap_or(0));
            let x = f64::from(read_le_i16(p, 2).unwrap_or(0));
            let n = usize::from(read_le_u16(p, 4).unwrap_or(0)).min(4096);
            let opts = u32::from(read_le_u16(p, 6).unwrap_or(0));
            let (rect, str_off) = if (opts & 6) != 0 && p.len() >= 16 {
                let l = f64::from(read_le_i16(p, 8).unwrap_or(0));
                let t = f64::from(read_le_i16(p, 10).unwrap_or(0));
                let r = f64::from(read_le_i16(p, 12).unwrap_or(0));
                let b = f64::from(read_le_i16(p, 14).unwrap_or(0));
                (Some([l, t, r, b]), 16usize)
            } else {
                (None, 8usize)
            };
            if let Some(slice) = p.get(str_off..str_off.saturating_add(n)) {
                let text = decode_ansi_bytes(slice);
                vm.draw_text_record((x, y), &text, opts, rect);
            }
        }
        0x0F43 if p.len() >= 22 + 40 => exec_wmf_dib_stretch(vm, p, 22),
        0x0B41 if p.len() >= 20 + 40 => exec_wmf_dib_stretch(vm, p, 20),
        _ => {}
    }
}

pub(super) fn exec_wmf_dib_stretch(vm: &mut MetafileVm, p: &[u8], dib_off: usize) {
    let base = dib_off.saturating_sub(16);
    let src_h = i32::from(read_le_i16(p, base).unwrap_or(0));
    let src_w = i32::from(read_le_i16(p, base + 2).unwrap_or(0));
    let y_src = i32::from(read_le_i16(p, base + 4).unwrap_or(0));
    let x_src = i32::from(read_le_i16(p, base + 6).unwrap_or(0));
    let dest_h = f64::from(read_le_i16(p, base + 8).unwrap_or(0));
    let dest_w = f64::from(read_le_i16(p, base + 10).unwrap_or(0));
    let y_dst = f64::from(read_le_i16(p, base + 12).unwrap_or(0));
    let x_dst = f64::from(read_le_i16(p, base + 14).unwrap_or(0));
    vm.blit_dib(
        [x_dst, y_dst, dest_w, dest_h],
        [x_src, y_src, src_w, src_h],
        &p[dib_off..],
        &p[dib_off..],
        None,
        None,
    );
}

pub(super) fn read_wmf_points(p: &[u8], offset: usize) -> Vec<(f64, f64)> {
    let Some(count_u16) = read_le_u16(p, offset) else {
        return Vec::new();
    };
    let Some(pos_start) = offset.checked_add(2) else {
        return Vec::new();
    };
    let avail = p.len().saturating_sub(pos_start) / 4;
    let count = usize::from(count_u16).min(MAX_POLYGON_POINTS).min(avail);
    let mut pts = Vec::with_capacity(count);
    let mut pos = pos_start;
    for _ in 0..count {
        let (Some(x), Some(y)) = (read_le_i16(p, pos), read_le_i16(p, pos + 2)) else {
            break;
        };
        pts.push((f64::from(x), f64::from(y)));
        pos += 4;
    }
    pts
}

pub(super) fn read_wmf_polypolygon(p: &[u8]) -> Option<Vec<Vec<(f64, f64)>>> {
    let num_polys = usize::from(read_le_u16(p, 0)?).min(MAX_POLYGON_POINTS);
    let counts_end = 2usize.checked_add(num_polys.checked_mul(2)?)?;
    if p.len() < counts_end {
        return None;
    }
    let mut pos = 2usize;
    let mut counts = Vec::with_capacity(num_polys);
    let mut total_pts = 0usize;
    for _ in 0..num_polys {
        let c = usize::from(read_le_u16(p, pos)?).min(MAX_POLYGON_POINTS);
        total_pts = total_pts.checked_add(c)?;
        counts.push(c);
        pos += 2;
    }
    let needed_pts_bytes = total_pts.checked_mul(4)?;
    if p.len().saturating_sub(pos) < needed_pts_bytes {
        return None;
    }
    let mut polys = Vec::with_capacity(num_polys);
    for c in counts {
        let mut pts = Vec::with_capacity(c);
        for _ in 0..c {
            let x = f64::from(read_le_i16(p, pos)?);
            let y = f64::from(read_le_i16(p, pos + 2)?);
            pts.push((x, y));
            pos += 4;
        }
        polys.push(pts);
    }
    Some(polys)
}
