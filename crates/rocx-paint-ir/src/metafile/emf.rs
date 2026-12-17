use super::{
    Arc, ArcKind, BlitOptions, BrushKind, BrushStyle, Canvas, DEFAULT_METAFILE_H_PX,
    DEFAULT_METAFILE_W_PX, DibImage, EMFPLUS_COMMENT_ID, EmfPlusState, GdiFontStyle, GdiObject,
    MAX_METAFILE_DIM_PX, MAX_METAFILE_RECORDS, MAX_POLYGON_POINTS, MetafileVm, PaintError,
    PenStyle, RasterImageData, colorref_to_rgba, nonzero_ext, scale_dims_bounded,
};

// ---------------- EMF Decoder ----------------

pub(super) fn decode_emf(bytes: &[u8]) -> Result<RasterImageData, PaintError> {
    if bytes.len() < 88 {
        return Err(PaintError::InvalidRasterImage(
            "truncated EMF header".to_owned(),
        ));
    }
    let hdr_size = usize::try_from(read_le_u32(bytes, 4).unwrap_or(0)).unwrap_or(0);
    if hdr_size < 88 || hdr_size > bytes.len() {
        return Err(PaintError::InvalidRasterImage(
            "invalid EMF header size".to_owned(),
        ));
    }
    let bounds_l = f64::from(read_le_i32(bytes, 8).unwrap_or(0));
    let bounds_t = f64::from(read_le_i32(bytes, 12).unwrap_or(0));
    let bounds_r = f64::from(read_le_i32(bytes, 16).unwrap_or(0));
    let bounds_b = f64::from(read_le_i32(bytes, 20).unwrap_or(0));
    let frame_l = f64::from(read_le_i32(bytes, 24).unwrap_or(0));
    let frame_t = f64::from(read_le_i32(bytes, 28).unwrap_or(0));
    let frame_r = f64::from(read_le_i32(bytes, 32).unwrap_or(0));
    let frame_b = f64::from(read_le_i32(bytes, 36).unwrap_or(0));

    let fw_mm100 = (frame_r - frame_l).abs();
    let fh_mm100 = (frame_b - frame_t).abs();
    let (bw, bh) = ((bounds_r - bounds_l).abs(), (bounds_b - bounds_t).abs());
    let (w_px, h_px) = if fw_mm100 > 0.0 && fh_mm100 > 0.0 {
        scale_dims_bounded(fw_mm100 * 96.0 / 2540.0, fh_mm100 * 96.0 / 2540.0)
    } else if bw > 0.0 && bh > 0.0 {
        scale_dims_bounded(bw, bh)
    } else {
        (DEFAULT_METAFILE_W_PX, DEFAULT_METAFILE_H_PX)
    };
    let (win_org, win_ext) = if bw > 0.0 && bh > 0.0 {
        (
            (bounds_l, bounds_t),
            (bounds_r - bounds_l, bounds_b - bounds_t),
        )
    } else {
        ((0.0, 0.0), (f64::from(w_px), f64::from(h_px)))
    };

    let mut vm = MetafileVm::new(w_px, h_px, win_org, win_ext);
    let mut pos = hdr_size;
    for _ in 0..MAX_METAFILE_RECORDS {
        if pos + 8 > bytes.len() {
            return Err(PaintError::InvalidRasterImage(
                "unexpected end of EMF records".to_owned(),
            ));
        }
        let rec_type = read_le_u32(bytes, pos).unwrap_or(0);
        let rec_size = usize::try_from(read_le_u32(bytes, pos + 4).unwrap_or(0)).unwrap_or(0);
        if rec_size < 8 || rec_size % 4 != 0 || pos.saturating_add(rec_size) > bytes.len() {
            return Err(PaintError::InvalidRasterImage(
                "invalid EMF record bounds".to_owned(),
            ));
        }
        if rec_type == 14 {
            return vm.finish();
        }
        let rec = &bytes[pos..pos + rec_size];
        let p = &rec[8..];
        exec_emf_record(&mut vm, rec_type, rec, p);
        pos += rec_size;
    }
    vm.finish()
}

pub(super) fn exec_emf_record(vm: &mut MetafileVm, rec_type: u32, rec: &[u8], p: &[u8]) {
    if rec_type == 70 && p.len() >= 8 {
        // EMR_COMMENT
        let data_sz = usize::try_from(read_le_u32(p, 0).unwrap_or(0)).unwrap_or(0);
        if read_le_u32(p, 4) == Some(EMFPLUS_COMMENT_ID) && data_sz >= 4 {
            let end = 4usize.saturating_add(data_sz).min(p.len());
            if end < 8 {
                return;
            }
            let stream = &p[8..end];
            let mut ep = vm.emf_plus.take().unwrap_or_else(|| {
                EmfPlusState::new(
                    (vm.emf_bounds.0[0], vm.emf_bounds.0[1]),
                    (vm.emf_bounds.1[0], vm.emf_bounds.1[1]),
                    vm.canvas.width,
                    vm.canvas.height,
                )
            });
            ep.process_comment(stream, &mut vm.canvas, &mut vm.fonts);
            vm.emf_plus = Some(ep);
        }
        return;
    }
    if vm.suppress_gdi_for_emfplus() {
        return;
    }
    if !exec_emf_state_record(vm, rec_type, rec, p) {
        exec_emf_draw_record(vm, rec_type, rec, p);
    }
}

pub(super) fn exec_emf_state_record(
    vm: &mut MetafileVm,
    rec_type: u32,
    rec: &[u8],
    p: &[u8],
) -> bool {
    if exec_emf_object_record(vm, rec_type, rec, p) {
        return true;
    }
    match rec_type {
        9 if p.len() >= 8 => {
            vm.dc.win_org = (
                f64::from(read_le_i32(p, 0).unwrap_or(0)),
                f64::from(read_le_i32(p, 4).unwrap_or(0)),
            );
        }
        11 if p.len() >= 8 => {
            vm.dc.win_ext = (
                nonzero_ext(f64::from(read_le_i32(p, 0).unwrap_or(1))),
                nonzero_ext(f64::from(read_le_i32(p, 4).unwrap_or(1))),
            );
            vm.has_win_ext = true;
        }
        10 if p.len() >= 8 => {
            vm.dc.vp_org = (
                f64::from(read_le_i32(p, 0).unwrap_or(0)),
                f64::from(read_le_i32(p, 4).unwrap_or(0)),
            );
        }
        12 if p.len() >= 8 => {
            vm.dc.vp_ext = (
                nonzero_ext(f64::from(read_le_i32(p, 0).unwrap_or(1))),
                nonzero_ext(f64::from(read_le_i32(p, 4).unwrap_or(1))),
            );
        }
        18 if p.len() >= 4 => vm.dc.bk_opaque = read_le_u32(p, 0) != Some(1),
        19 if p.len() >= 4 => vm.dc.poly_winding = read_le_u32(p, 0) == Some(2),
        22 if p.len() >= 4 => vm.dc.text_align = read_le_u32(p, 0).unwrap_or(0),
        24 if p.len() >= 4 => vm.dc.text_color = colorref_to_rgba(read_le_u32(p, 0).unwrap_or(0)),
        25 if p.len() >= 4 => vm.dc.bk_color = colorref_to_rgba(read_le_u32(p, 0).unwrap_or(0)),
        29 if p.len() >= 16 => vm.clip_rect(
            f64::from(read_le_i32(p, 0).unwrap_or(0)),
            f64::from(read_le_i32(p, 4).unwrap_or(0)),
            f64::from(read_le_i32(p, 8).unwrap_or(0)),
            f64::from(read_le_i32(p, 12).unwrap_or(0)),
            4,
        ),
        30 if p.len() >= 16 => vm.clip_rect(
            f64::from(read_le_i32(p, 0).unwrap_or(0)),
            f64::from(read_le_i32(p, 4).unwrap_or(0)),
            f64::from(read_le_i32(p, 8).unwrap_or(0)),
            f64::from(read_le_i32(p, 12).unwrap_or(0)),
            1,
        ),
        33 => vm.save_dc(),
        34 if p.len() >= 4 => vm.restore_dc(read_le_i32(p, 0).unwrap_or(-1)),
        35 if p.len() >= 24 => {
            if let Some(m) = read_emf_xform(p) {
                vm.dc.world = m;
            }
        }
        36 if p.len() >= 28 => {
            if let Some(m) = read_emf_xform(p) {
                let mode = read_le_u32(p, 24).unwrap_or(1);
                vm.dc.world = match mode {
                    1 => [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                    2 => mul_xform(m, vm.dc.world),
                    3 => mul_xform(vm.dc.world, m),
                    4 => m,
                    _ => vm.dc.world,
                };
            }
        }
        75 if rec.len() >= 16 => exec_emf_ext_select_clip_rgn(vm, rec),
        59 => vm.begin_path(),
        60 => vm.end_path(),
        61 => vm.close_figure(),
        62 => vm.fill_active_path(),
        63 => {
            vm.fill_active_path();
            vm.stroke_active_path();
        }
        64 => vm.stroke_active_path(),
        67 if p.len() >= 4 => vm.select_clip_path(read_le_u32(p, 0).unwrap_or(1)),
        68 => vm.abort_path(),
        _ => return false,
    }
    true
}

pub(super) fn exec_emf_object_record(
    vm: &mut MetafileVm,
    rec_type: u32,
    rec: &[u8],
    p: &[u8],
) -> bool {
    match rec_type {
        37 if p.len() >= 4 => vm.select_object(read_le_u32(p, 0).unwrap_or(0)),
        40 if p.len() >= 4 => vm.delete_object(read_le_u32(p, 0).unwrap_or(0)),
        38 if p.len() >= 20 => {
            let h = read_le_u32(p, 0).unwrap_or(0);
            let style = read_le_u32(p, 4).unwrap_or(0);
            let width = f64::from(read_le_i32(p, 8).unwrap_or(1).max(0));
            let color = colorref_to_rgba(read_le_u32(p, 16).unwrap_or(0));
            vm.insert_at(
                h,
                GdiObject::Pen(PenStyle {
                    style,
                    width,
                    color,
                }),
            );
        }
        95 if p.len() >= 48 => {
            let h = read_le_u32(p, 0).unwrap_or(0);
            let style = read_le_u32(p, 20).unwrap_or(0);
            let width = f64::from(read_le_u32(p, 24).unwrap_or(1));
            let color = colorref_to_rgba(read_le_u32(p, 32).unwrap_or(0));
            vm.insert_at(
                h,
                GdiObject::Pen(PenStyle {
                    style,
                    width,
                    color,
                }),
            );
        }
        39 if p.len() >= 16 => {
            let h = read_le_u32(p, 0).unwrap_or(0);
            let style = read_le_u32(p, 4).unwrap_or(0);
            let color = colorref_to_rgba(read_le_u32(p, 8).unwrap_or(0));
            let hatch = read_le_u32(p, 12).unwrap_or(0);
            let kind = match style {
                1 => BrushKind::Null,
                2 => BrushKind::Hatched {
                    style: hatch,
                    color,
                },
                _ => BrushKind::Solid(color),
            };
            vm.insert_at(h, GdiObject::Brush(BrushStyle { kind }));
        }
        94 if rec.len() >= 32 => {
            let h = read_le_u32(rec, 8).unwrap_or(0);
            let off_bmi = usize::try_from(read_le_u32(rec, 16).unwrap_or(0)).unwrap_or(0);
            let cb_bmi = usize::try_from(read_le_u32(rec, 20).unwrap_or(0)).unwrap_or(0);
            let off_bits = usize::try_from(read_le_u32(rec, 24).unwrap_or(0)).unwrap_or(0);
            let cb_bits = usize::try_from(read_le_u32(rec, 28).unwrap_or(0)).unwrap_or(0);
            let kind = match (
                rec.get(off_bmi..off_bmi.saturating_add(cb_bmi)),
                rec.get(off_bits..off_bits.saturating_add(cb_bits)),
            ) {
                (Some(bmi), Some(bits)) => decode_dib_bitmap(bmi, bits, false)
                    .map_or(BrushKind::Null, |img| BrushKind::Pattern(Arc::new(img))),
                _ => BrushKind::Null,
            };
            vm.insert_at(h, GdiObject::Brush(BrushStyle { kind }));
        }
        82 if p.len() >= 96 => {
            let h = read_le_u32(p, 0).unwrap_or(0);
            let lf_h = f64::from(read_le_i32(p, 4).unwrap_or(-16));
            let esc = read_le_i32(p, 12).unwrap_or(0);
            let weight =
                u16::try_from(read_le_i32(p, 20).unwrap_or(400).clamp(100, 900)).unwrap_or(400);
            let italic = p.get(24).copied().unwrap_or(0) != 0;
            let mut u16_units = Vec::with_capacity(32);
            for i in 0..32 {
                let u = read_le_u16(p, 32 + i * 2).unwrap_or(0);
                if u == 0 {
                    break;
                }
                u16_units.push(u);
            }
            let family = String::from_utf16_lossy(&u16_units).trim().to_owned();
            vm.insert_at(
                h,
                GdiObject::Font(GdiFontStyle {
                    height_logical: lf_h,
                    escapement_tenths: esc,
                    weight,
                    italic,
                    family: if family.is_empty() {
                        "Arial".to_owned()
                    } else {
                        family
                    },
                }),
            );
        }
        _ => return false,
    }
    true
}

pub(super) fn exec_emf_ext_select_clip_rgn(vm: &mut MetafileVm, rec: &[u8]) {
    let cb_rgn = usize::try_from(read_le_u32(rec, 8).unwrap_or(0)).unwrap_or(0);
    let mode = read_le_u32(rec, 12).unwrap_or(5);
    if mode == 5 && cb_rgn == 0 {
        vm.dc.clip_mask = None;
        vm.canvas.set_clip_mask(None);
        return;
    }
    if rec.len() < 48 {
        return;
    }
    let count = usize::try_from(read_le_u32(rec, 24).unwrap_or(0))
        .unwrap_or(0)
        .min(MAX_POLYGON_POINTS);
    let mut polys = Vec::with_capacity(count);
    for i in 0..count {
        let off = 48 + i * 16;
        if off + 16 > rec.len() {
            break;
        }
        let l = f64::from(read_le_i32(rec, off).unwrap_or(0));
        let t = f64::from(read_le_i32(rec, off + 4).unwrap_or(0));
        let r = f64::from(read_le_i32(rec, off + 8).unwrap_or(0));
        let b = f64::from(read_le_i32(rec, off + 12).unwrap_or(0));
        polys.push(vec![
            vm.dc.map_point(l, t),
            vm.dc.map_point(r, t),
            vm.dc.map_point(r, b),
            vm.dc.map_point(l, b),
        ]);
    }
    let incoming = rasterize_path_mask(vm.canvas.width, vm.canvas.height, &polys, true);
    vm.apply_clip_mask(incoming, mode);
}

pub(super) fn exec_emf_draw_record(vm: &mut MetafileVm, rec_type: u32, rec: &[u8], p: &[u8]) {
    match rec_type {
        27 if p.len() >= 8 => {
            vm.move_to(
                f64::from(read_le_i32(p, 0).unwrap_or(0)),
                f64::from(read_le_i32(p, 4).unwrap_or(0)),
            );
        }
        54 if p.len() >= 8 => {
            vm.draw_line_to(
                f64::from(read_le_i32(p, 0).unwrap_or(0)),
                f64::from(read_le_i32(p, 4).unwrap_or(0)),
            );
        }
        43 if p.len() >= 16 => vm.draw_rect(
            f64::from(read_le_i32(p, 0).unwrap_or(0)),
            f64::from(read_le_i32(p, 4).unwrap_or(0)),
            f64::from(read_le_i32(p, 8).unwrap_or(0)),
            f64::from(read_le_i32(p, 12).unwrap_or(0)),
        ),
        42 if p.len() >= 16 => vm.draw_ellipse(
            f64::from(read_le_i32(p, 0).unwrap_or(0)),
            f64::from(read_le_i32(p, 4).unwrap_or(0)),
            f64::from(read_le_i32(p, 8).unwrap_or(0)),
            f64::from(read_le_i32(p, 12).unwrap_or(0)),
        ),
        44 if p.len() >= 24 => vm.draw_round_rect(
            f64::from(read_le_i32(p, 0).unwrap_or(0)),
            f64::from(read_le_i32(p, 4).unwrap_or(0)),
            f64::from(read_le_i32(p, 8).unwrap_or(0)),
            f64::from(read_le_i32(p, 12).unwrap_or(0)),
            f64::from(read_le_i32(p, 16).unwrap_or(0)),
            f64::from(read_le_i32(p, 20).unwrap_or(0)),
        ),
        45..=47 | 55 if p.len() >= 32 => {
            let box_pts = [
                f64::from(read_le_i32(p, 0).unwrap_or(0)),
                f64::from(read_le_i32(p, 4).unwrap_or(0)),
                f64::from(read_le_i32(p, 8).unwrap_or(0)),
                f64::from(read_le_i32(p, 12).unwrap_or(0)),
            ];
            let arc_pts = [
                f64::from(read_le_i32(p, 16).unwrap_or(0)),
                f64::from(read_le_i32(p, 20).unwrap_or(0)),
                f64::from(read_le_i32(p, 24).unwrap_or(0)),
                f64::from(read_le_i32(p, 28).unwrap_or(0)),
            ];
            let kind = match rec_type {
                46 => ArcKind::Chord,
                47 => ArcKind::Pie,
                _ => ArcKind::Arc,
            };
            vm.draw_arc_kind(box_pts, arc_pts, kind);
            if rec_type == 55 {
                vm.dc.cur_pos = (arc_pts[2], arc_pts[3]);
            }
        }
        2 => vm.draw_polybezier(&read_emf_pts32(p, 16), false),
        5 => vm.draw_polybezier(&read_emf_pts32(p, 16), true),
        85 => vm.draw_polybezier(&read_emf_pts16(p, 16), false),
        88 => vm.draw_polybezier(&read_emf_pts16(p, 16), true),
        3 => vm.draw_polygon(&read_emf_pts32(p, 16)),
        4 => vm.draw_polyline(&read_emf_pts32(p, 16), false),
        6 => vm.draw_polyline(&read_emf_pts32(p, 16), true),
        86 => vm.draw_polygon(&read_emf_pts16(p, 16)),
        87 => vm.draw_polyline(&read_emf_pts16(p, 16), false),
        89 => vm.draw_polyline(&read_emf_pts16(p, 16), true),
        8 => {
            if let Some(polys) = read_emf_polypolygon(p, false) {
                vm.draw_polypolygon(&polys);
            }
        }
        91 => {
            if let Some(polys) = read_emf_polypolygon(p, true) {
                vm.draw_polypolygon(&polys);
            }
        }
        83 | 84 if rec.len() >= 76 => exec_emf_ext_text_out(vm, rec, rec_type == 84),
        81 if rec.len() >= 80 => exec_emf_stretch_dibits(vm, rec),
        114 | 116 if rec.len() >= 108 => exec_emf_blend_or_trans_blt(vm, rec, rec_type == 114),
        _ => {}
    }
}

pub(super) fn exec_emf_ext_text_out(vm: &mut MetafileVm, rec: &[u8], wide: bool) {
    let px = f64::from(read_le_i32(rec, 36).unwrap_or(0));
    let py = f64::from(read_le_i32(rec, 40).unwrap_or(0));
    let n_chars = usize::try_from(read_le_u32(rec, 44).unwrap_or(0))
        .unwrap_or(0)
        .min(4096);
    let off_str = usize::try_from(read_le_u32(rec, 48).unwrap_or(0)).unwrap_or(0);
    let options = read_le_u32(rec, 52).unwrap_or(0);
    let rect = if (options & 6) != 0 {
        Some([
            f64::from(read_le_i32(rec, 56).unwrap_or(0)),
            f64::from(read_le_i32(rec, 60).unwrap_or(0)),
            f64::from(read_le_i32(rec, 64).unwrap_or(0)),
            f64::from(read_le_i32(rec, 68).unwrap_or(0)),
        ])
    } else {
        None
    };
    let byte_len = if wide {
        n_chars.saturating_mul(2)
    } else {
        n_chars
    };
    let Some(slice) = rec.get(off_str..off_str.saturating_add(byte_len)) else {
        return;
    };
    let text = if wide {
        let mut units = Vec::with_capacity(n_chars);
        for i in 0..n_chars {
            units.push(read_le_u16(slice, i * 2).unwrap_or(0));
        }
        String::from_utf16_lossy(&units)
    } else {
        decode_ansi_bytes(slice)
    };
    vm.draw_text_record((px, py), &text, options, rect);
}

pub(super) fn decode_ansi_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| char::from(b))
        .collect()
}

mod bitmaps;
pub(super) use self::bitmaps::{exec_emf_blend_or_trans_blt, exec_emf_stretch_dibits};

pub(super) fn read_emf_xform(p: &[u8]) -> Option<[f64; 6]> {
    let vals = [
        f64::from(read_le_f32(p, 0)?),
        f64::from(read_le_f32(p, 4)?),
        f64::from(read_le_f32(p, 8)?),
        f64::from(read_le_f32(p, 12)?),
        f64::from(read_le_f32(p, 16)?),
        f64::from(read_le_f32(p, 20)?),
    ];
    vals.iter().all(|v| v.is_finite()).then_some(vals)
}

pub(crate) fn mul_xform(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

pub(super) fn read_emf_pts32(p: &[u8], off: usize) -> Vec<(f64, f64)> {
    let count = usize::try_from(read_le_u32(p, off).unwrap_or(0))
        .unwrap_or(0)
        .min(MAX_POLYGON_POINTS);
    let mut pts = Vec::with_capacity(count);
    let mut pos = off + 4;
    for _ in 0..count {
        let (Some(x), Some(y)) = (read_le_i32(p, pos), read_le_i32(p, pos + 4)) else {
            break;
        };
        pts.push((f64::from(x), f64::from(y)));
        pos += 8;
    }
    pts
}

pub(super) fn read_emf_pts16(p: &[u8], off: usize) -> Vec<(f64, f64)> {
    let count = usize::try_from(read_le_u32(p, off).unwrap_or(0))
        .unwrap_or(0)
        .min(MAX_POLYGON_POINTS);
    let mut pts = Vec::with_capacity(count);
    let mut pos = off + 4;
    for _ in 0..count {
        let (Some(x), Some(y)) = (read_le_i16(p, pos), read_le_i16(p, pos + 2)) else {
            break;
        };
        pts.push((f64::from(x), f64::from(y)));
        pos += 4;
    }
    pts
}

pub(super) fn read_emf_polypolygon(p: &[u8], i16_pts: bool) -> Option<Vec<Vec<(f64, f64)>>> {
    let num_polys = usize::try_from(read_le_u32(p, 16)?)
        .ok()?
        .min(MAX_POLYGON_POINTS);
    let mut pos = 24usize;
    let mut counts = Vec::with_capacity(num_polys);
    for _ in 0..num_polys {
        counts.push(
            usize::try_from(read_le_u32(p, pos)?)
                .ok()?
                .min(MAX_POLYGON_POINTS),
        );
        pos += 4;
    }
    let mut polys = Vec::with_capacity(num_polys);
    for c in counts {
        let mut pts = Vec::with_capacity(c);
        for _ in 0..c {
            if i16_pts {
                let x = f64::from(read_le_i16(p, pos)?);
                let y = f64::from(read_le_i16(p, pos + 2)?);
                pts.push((x, y));
                pos += 4;
            } else {
                let x = f64::from(read_le_i32(p, pos)?);
                let y = f64::from(read_le_i32(p, pos + 4)?);
                pts.push((x, y));
                pos += 8;
            }
        }
        polys.push(pts);
    }
    Some(polys)
}

mod dib;
pub(super) use self::dib::decode_dib_bitmap;

mod clip_masks;
pub(super) use self::clip_masks::{
    collect_poly_crossings, fill_scanline_winding, fill_span_shader,
};
pub(crate) use self::clip_masks::{combine_clip_mask, compose_clip_masks, rasterize_path_mask};

// ---------------- Primitive Byte Readers ----------------

pub(crate) fn read_le_u16(b: &[u8], o: usize) -> Option<u16> {
    let s = b.get(o..o + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

pub(crate) fn read_le_i16(b: &[u8], o: usize) -> Option<i16> {
    let s = b.get(o..o + 2)?;
    Some(i16::from_le_bytes([s[0], s[1]]))
}

pub(crate) fn read_le_u32(b: &[u8], o: usize) -> Option<u32> {
    let s = b.get(o..o + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

pub(crate) fn read_le_i32(b: &[u8], o: usize) -> Option<i32> {
    let s = b.get(o..o + 4)?;
    Some(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

pub(crate) fn read_le_f32(b: &[u8], o: usize) -> Option<f32> {
    let s = b.get(o..o + 4)?;
    Some(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
