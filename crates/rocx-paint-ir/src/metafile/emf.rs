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

pub(super) fn exec_emf_stretch_dibits(vm: &mut MetafileVm, rec: &[u8]) {
    let Some(x_dest) = read_le_i32(rec, 24).map(f64::from) else {
        return;
    };
    let Some(y_dest) = read_le_i32(rec, 28).map(f64::from) else {
        return;
    };
    let Some(x_src) = read_le_i32(rec, 32) else {
        return;
    };
    let Some(y_src) = read_le_i32(rec, 36) else {
        return;
    };
    let Some(cx_src) = read_le_i32(rec, 40) else {
        return;
    };
    let Some(cy_src) = read_le_i32(rec, 44) else {
        return;
    };
    let Some(off_bmi) = read_le_u32(rec, 48).and_then(|v| usize::try_from(v).ok()) else {
        return;
    };
    let Some(cb_bmi) = read_le_u32(rec, 52).and_then(|v| usize::try_from(v).ok()) else {
        return;
    };
    let Some(off_bits) = read_le_u32(rec, 56).and_then(|v| usize::try_from(v).ok()) else {
        return;
    };
    let Some(cb_bits) = read_le_u32(rec, 60).and_then(|v| usize::try_from(v).ok()) else {
        return;
    };
    let Some(cx_dest) = read_le_i32(rec, 72).map(f64::from) else {
        return;
    };
    let Some(cy_dest) = read_le_i32(rec, 76).map(f64::from) else {
        return;
    };
    let Some(bmi) = rec.get(off_bmi..off_bmi.saturating_add(cb_bmi)) else {
        return;
    };
    let Some(bits) = rec.get(off_bits..off_bits.saturating_add(cb_bits)) else {
        return;
    };
    vm.blit_dib(
        [x_dest, y_dest, cx_dest, cy_dest],
        [x_src, y_src, cx_src, cy_src],
        bmi,
        bits,
        None,
        None,
    );
}

pub(super) fn exec_emf_blend_or_trans_blt(vm: &mut MetafileVm, rec: &[u8], is_alpha_blend: bool) {
    let Some(x_dest) = read_le_i32(rec, 24).map(f64::from) else {
        return;
    };
    let Some(y_dest) = read_le_i32(rec, 28).map(f64::from) else {
        return;
    };
    let Some(cx_dest) = read_le_i32(rec, 32).map(f64::from) else {
        return;
    };
    let Some(cy_dest) = read_le_i32(rec, 36).map(f64::from) else {
        return;
    };
    let blend_or_key = read_le_u32(rec, 40).unwrap_or(0);
    let Some(x_src) = read_le_i32(rec, 44) else {
        return;
    };
    let Some(y_src) = read_le_i32(rec, 48) else {
        return;
    };
    let Some(off_bmi) = read_le_u32(rec, 84).and_then(|v| usize::try_from(v).ok()) else {
        return;
    };
    let Some(cb_bmi) = read_le_u32(rec, 88).and_then(|v| usize::try_from(v).ok()) else {
        return;
    };
    let Some(off_bits) = read_le_u32(rec, 92).and_then(|v| usize::try_from(v).ok()) else {
        return;
    };
    let Some(cb_bits) = read_le_u32(rec, 96).and_then(|v| usize::try_from(v).ok()) else {
        return;
    };
    let Some(cx_src) = read_le_i32(rec, 100) else {
        return;
    };
    let Some(cy_src) = read_le_i32(rec, 104) else {
        return;
    };
    let Some(bmi) = rec.get(off_bmi..off_bmi.saturating_add(cb_bmi)) else {
        return;
    };
    let Some(bits) = rec.get(off_bits..off_bits.saturating_add(cb_bits)) else {
        return;
    };
    if is_alpha_blend {
        let sca = ((blend_or_key >> 16) & 0xFF) as u8;
        let alpha_fmt = ((blend_or_key >> 24) & 0xFF) as u8;
        let per_pixel = (alpha_fmt & 1) != 0;
        if per_pixel {
            let Some(mut img) = decode_dib_bitmap(bmi, bits, true) else {
                return;
            };
            for px in img.rgba.as_chunks_mut::<4>().0 {
                let a = px[3];
                if a > 0 && a < 255 && px[0] <= a && px[1] <= a && px[2] <= a {
                    px[0] =
                        ((u16::from(px[0]) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
                    px[1] =
                        ((u16::from(px[1]) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
                    px[2] =
                        ((u16::from(px[2]) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
                }
                px[3] = ((u16::from(a) * u16::from(sca) + 127) / 255) as u8;
            }
            let (dx0, dy0) = vm.dc.map_point(x_dest, y_dest);
            let (dx1, dy1) = vm.dc.map_point(x_dest + cx_dest, y_dest + cy_dest);
            vm.canvas.blit_rgba_scaled(
                &img.rgba,
                (img.width, img.height),
                [dx0, dy0, dx1 - dx0, dy1 - dy0],
                [x_src, y_src, cx_src, cy_src],
                BlitOptions::default(),
            );
        } else {
            vm.blit_dib(
                [x_dest, y_dest, cx_dest, cy_dest],
                [x_src, y_src, cx_src, cy_src],
                bmi,
                bits,
                Some(sca),
                None,
            );
        }
    } else {
        let key = colorref_to_rgba(blend_or_key);
        vm.blit_dib(
            [x_dest, y_dest, cx_dest, cy_dest],
            [x_src, y_src, cx_src, cy_src],
            bmi,
            bits,
            None,
            Some([key[0], key[1], key[2]]),
        );
    }
}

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

pub(super) fn decode_dib_bitmap(
    bmi: &[u8],
    bits_container: &[u8],
    preserve_zero_alpha: bool,
) -> Option<DibImage> {
    let header_size = usize::try_from(read_le_u32(bmi, 0)?).ok()?;
    if header_size < 40 || bmi.len() < 40 {
        return None;
    }
    let w_i32 = read_le_i32(bmi, 4)?;
    let h_i32 = read_le_i32(bmi, 8)?;
    if w_i32 <= 0 || h_i32 == 0 {
        return None;
    }
    let width = u32::try_from(w_i32).ok()?;
    let top_down = h_i32 < 0;
    let height = h_i32.unsigned_abs();
    if width > MAX_METAFILE_DIM_PX * 2 || height > MAX_METAFILE_DIM_PX * 2 {
        return None;
    }
    let bpp = read_le_u16(bmi, 14)?;
    let compression = read_le_u32(bmi, 16)?;
    if !matches!(compression, 0 | 3) {
        return None;
    }
    let colors_used = read_le_u32(bmi, 32).unwrap_or(0);
    let pal_entries = if bpp <= 8 {
        if colors_used == 0 {
            1usize << usize::from(bpp)
        } else {
            usize::try_from(colors_used).unwrap_or(0).min(256)
        }
    } else {
        0
    };
    let pal_off = header_size;
    let mut palette = Vec::with_capacity(pal_entries);
    for i in 0..pal_entries {
        let off = pal_off + i * 4;
        let Some(entry) = bmi.get(off..off + 4) else {
            break;
        };
        palette.push([entry[2], entry[1], entry[0], 255]);
    }
    let bits = if std::ptr::eq(bmi.as_ptr(), bits_container.as_ptr()) {
        let bits_off = header_size + pal_entries * 4;
        bmi.get(bits_off..)?
    } else {
        bits_container
    };

    let row_stride = (usize::try_from(width).ok()? * usize::from(bpp)).div_ceil(32) * 4;
    let total_px = usize::try_from(width)
        .ok()?
        .checked_mul(usize::try_from(height).ok()?)?;
    let mut rgba = vec![0_u8; total_px * 4];
    for y in 0..height as usize {
        let src_row_idx = if top_down {
            y
        } else {
            (height as usize - 1) - y
        };
        let row_start = src_row_idx.checked_mul(row_stride)?;
        let row = bits.get(row_start..row_start + row_stride)?;
        for x in 0..width as usize {
            let px = decode_dib_pixel(row, x, bpp, &palette, preserve_zero_alpha);
            let dst_off = (y * width as usize + x) * 4;
            rgba[dst_off..dst_off + 4].copy_from_slice(&px);
        }
    }
    Some(DibImage {
        width,
        height,
        rgba,
    })
}

pub(super) fn decode_dib_pixel(
    row: &[u8],
    x: usize,
    bpp: u16,
    palette: &[[u8; 4]],
    preserve_zero_alpha: bool,
) -> [u8; 4] {
    match bpp {
        1 => {
            let b = row.get(x / 8).copied().unwrap_or(0);
            let idx = usize::from((b >> (7 - (x % 8))) & 1);
            palette.get(idx).copied().unwrap_or([0, 0, 0, 255])
        }
        4 => {
            let b = row.get(x / 2).copied().unwrap_or(0);
            let idx = usize::from(if x.is_multiple_of(2) {
                b >> 4
            } else {
                b & 0x0F
            });
            palette.get(idx).copied().unwrap_or([0, 0, 0, 255])
        }
        8 => {
            let idx = usize::from(row.get(x).copied().unwrap_or(0));
            palette.get(idx).copied().unwrap_or([0, 0, 0, 255])
        }
        24 => {
            let off = x * 3;
            [
                row.get(off + 2).copied().unwrap_or(0),
                row.get(off + 1).copied().unwrap_or(0),
                row.get(off).copied().unwrap_or(0),
                255,
            ]
        }
        32 => {
            let off = x * 4;
            let a = row.get(off + 3).copied().unwrap_or(255);
            [
                row.get(off + 2).copied().unwrap_or(0),
                row.get(off + 1).copied().unwrap_or(0),
                row.get(off).copied().unwrap_or(0),
                if !preserve_zero_alpha && a == 0 {
                    255
                } else {
                    a
                },
            ]
        }
        _ => [0, 0, 0, 0],
    }
}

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

pub(super) fn mark_mask_span(row: &mut [u8], x0: f64, x1: f64) {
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

pub(super) fn collect_poly_crossings(poly: &[(f64, f64)], sy: f64, out: &mut Vec<(f64, i32)>) {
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

pub(super) fn fill_scanline_winding(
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

pub(super) fn fill_span_shader(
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
