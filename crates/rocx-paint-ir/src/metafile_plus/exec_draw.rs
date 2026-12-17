use super::{
    BlitOptions, Canvas, EmfPlusBrush, EmfPlusFont, EmfPlusObject, EmfPlusPath, EmfPlusPen,
    EmfPlusRegionNode, EmfPlusSavedState, EmfPlusState, MAX_EMFPLUS_POINTS, MAX_EMFPLUS_RECORDS,
    MAX_EMFPLUS_REGION_DEPTH, MAX_EMFPLUS_SAVES, MAX_EMFPLUS_TOTAL_BITMAP_BYTES, MAX_IMAGE_BYTES,
    PendingObject, TextDrawParams, argb_to_rgba, brush_primary_color, combine_clip_mask,
    compose_clip_masks, fill_hatch_pixel, mul_xform, object_bitmap_bytes, parse_emfplus_object,
    rasterize_path_mask, read_le_f32, read_le_u16, read_le_u32, read_points, read_rects,
    read_utf16le_slice, read_xform_24, render_text_on_canvas, sample_elliptical_arc,
    sample_gradient_stops,
};

impl EmfPlusState {
    pub fn new(
        bounds_org: (f64, f64),
        bounds_ext: (f64, f64),
        canvas_w: u32,
        canvas_h: u32,
    ) -> Self {
        let sx = if bounds_ext.0.abs() > 1e-6 {
            f64::from(canvas_w) / bounds_ext.0
        } else {
            1.0
        };
        let sy = if bounds_ext.1.abs() > 1e-6 {
            f64::from(canvas_h) / bounds_ext.1
        } else {
            1.0
        };
        Self {
            active: false,
            dual_mode: false,
            in_get_dc: false,
            saw_drawing: false,
            objects: std::array::from_fn(|_| None),
            pending: None,
            world: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            page_unit: 2, // UnitPixel
            page_scale: 1.0,
            dpi: (96.0, 96.0),
            bounds_org,
            bounds_scale: (sx, sy),
            saved: Vec::new(),
            clip_mask: None,
            records_seen: 0,
        }
    }

    pub(super) fn unit_scale(&self) -> f64 {
        let ps = if self.page_scale.is_finite() && self.page_scale > 0.0 {
            f64::from(self.page_scale)
        } else {
            1.0
        };
        let base = match self.page_unit {
            3 => self.dpi.0 / 72.0,  // Point
            4 => self.dpi.0,         // Inch
            5 => self.dpi.0 / 300.0, // Document (1/300 in)
            6 => self.dpi.0 / 25.4,  // Millimeter
            _ => 1.0,                // World / Display / Pixel
        };
        base * ps
    }

    pub(super) fn map_point(&self, x: f64, y: f64) -> (f64, f64) {
        let wx = self.world[0] * x + self.world[2] * y + self.world[4];
        let wy = self.world[1] * x + self.world[3] * y + self.world[5];
        let us = self.unit_scale();
        let dx = wx * us;
        let dy = wy * us;
        (
            (dx - self.bounds_org.0) * self.bounds_scale.0,
            (dy - self.bounds_org.1) * self.bounds_scale.1,
        )
    }

    pub(super) fn map_scale_len(&self, len: f64) -> f64 {
        let sx = self.world[0].hypot(self.world[1]);
        let us = self.unit_scale();
        (len * sx * us * self.bounds_scale.0.abs()).clamp(1.0, 64.0)
    }

    pub fn process_comment(
        &mut self,
        stream: &[u8],
        canvas: &mut Canvas,
        fonts: &mut Option<rocx_fonts::FontRegistry>,
    ) {
        let mut pos = 0usize;
        while pos + 12 <= stream.len() && self.records_seen < MAX_EMFPLUS_RECORDS {
            let rec_type = read_le_u16(stream, pos).unwrap_or(0);
            let flags = read_le_u16(stream, pos + 2).unwrap_or(0);
            let size = usize::try_from(read_le_u32(stream, pos + 4).unwrap_or(0)).unwrap_or(0);
            let data_size = usize::try_from(read_le_u32(stream, pos + 8).unwrap_or(0)).unwrap_or(0);
            if size < 12 || pos.saturating_add(size) > stream.len() {
                break;
            }
            let payload_end = pos
                .saturating_add(12)
                .saturating_add(data_size)
                .min(pos.saturating_add(size));
            let p = &stream[pos + 12..payload_end];
            self.records_seen += 1;
            self.exec_record(rec_type, flags, p, canvas, fonts);
            if rec_type == 0x4002 {
                break;
            }
            pos += size;
        }
    }

    pub(super) fn exec_record(
        &mut self,
        rec_type: u16,
        flags: u16,
        p: &[u8],
        canvas: &mut Canvas,
        fonts: &mut Option<rocx_fonts::FontRegistry>,
    ) {
        if rec_type != 0x4004 {
            self.in_get_dc = false;
        }
        match rec_type {
            0x4001 => {
                self.active = true;
                self.dual_mode = (flags & 1) != 0;
                if p.len() >= 16 {
                    let dx = f64::from(read_le_f32(p, 8).unwrap_or(96.0));
                    let dy = f64::from(read_le_f32(p, 12).unwrap_or(96.0));
                    if dx.is_finite() && dy.is_finite() && dx > 1.0 && dy > 1.0 {
                        self.dpi = (dx, dy);
                    }
                }
            }
            0x4002 => {}
            0x4004 => self.in_get_dc = true,
            0x4008 => self.exec_object(flags, p),
            0x400A..=0x401C | 0x4036 => {
                self.saw_drawing = true;
                self.exec_draw(rec_type, flags, p, canvas, fonts);
            }
            0x4021..=0x4035 => self.exec_state(rec_type, flags, p, canvas),
            _ => {}
        }
    }

    pub(super) fn exec_object(&mut self, flags: u16, p: &[u8]) {
        let obj_id = usize::from(flags & 0x3F);
        let obj_type = ((flags >> 8) & 0x7F) as u8;
        let continuable = (flags & 0x8000) != 0;

        if continuable {
            if let Some(ref mut pend) = self.pending
                && pend.obj_id == obj_id
                && pend.obj_type == obj_type
            {
                if pend.buf.len().saturating_add(p.len()) <= MAX_IMAGE_BYTES {
                    pend.buf.extend_from_slice(p);
                }
                if pend.buf.len() >= pend.total_size {
                    let completed = self.pending.take();
                    if let Some(c) = completed {
                        self.install_object(c.obj_id, c.obj_type, &c.buf);
                    }
                }
                return;
            }
            if p.len() >= 4 {
                let total = usize::try_from(read_le_u32(p, 0).unwrap_or(0))
                    .unwrap_or(0)
                    .min(MAX_IMAGE_BYTES);
                let mut buf = Vec::with_capacity(p.len().saturating_sub(4));
                buf.extend_from_slice(&p[4..]);
                if buf.len() >= total {
                    self.install_object(obj_id, obj_type, &buf);
                } else {
                    self.pending = Some(PendingObject {
                        obj_id,
                        obj_type,
                        total_size: total,
                        buf,
                    });
                }
            }
            return;
        }

        self.pending = None;
        self.install_object(obj_id, obj_type, p);
    }

    pub(super) fn install_object(&mut self, obj_id: usize, obj_type: u8, payload: &[u8]) {
        let used: usize = self
            .objects
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != obj_id)
            .filter_map(|(_, o)| o.as_ref())
            .map(object_bitmap_bytes)
            .sum();
        let remaining_budget = MAX_EMFPLUS_TOTAL_BITMAP_BYTES.saturating_sub(used);
        if let Some(obj) = parse_emfplus_object(obj_type, payload, remaining_budget)
            && object_bitmap_bytes(&obj) <= remaining_budget
        {
            self.objects[obj_id] = Some(obj);
        }
    }

    pub(super) fn resolve_brush(&self, flags: u16, brush_id_or_color: u32) -> Option<EmfPlusBrush> {
        if (flags & 0x8000) != 0 {
            return Some(EmfPlusBrush::Solid(argb_to_rgba(brush_id_or_color)));
        }
        let idx = usize::try_from(brush_id_or_color & 0x3F).ok()?;
        match self.objects.get(idx)?.as_ref()? {
            EmfPlusObject::Brush(b) => Some(b.clone()),
            _ => None,
        }
    }

    pub(super) fn resolve_pen(&self, id: u32) -> Option<EmfPlusPen> {
        let idx = usize::try_from(id & 0x3F).ok()?;
        match self.objects.get(idx)?.as_ref()? {
            EmfPlusObject::Pen(p) => Some(p.clone()),
            _ => None,
        }
    }

    pub(super) fn resolve_path(&self, id: u32) -> Option<EmfPlusPath> {
        let idx = usize::try_from(id & 0x3F).ok()?;
        match self.objects.get(idx)?.as_ref()? {
            EmfPlusObject::Path(p) => Some(p.clone()),
            _ => None,
        }
    }

    pub(super) fn fill_polys_with_brush(
        &self,
        polys: &[Vec<(f64, f64)>],
        nonzero: bool,
        brush: &EmfPlusBrush,
        canvas: &mut Canvas,
    ) {
        match brush {
            EmfPlusBrush::Solid(c) => canvas.fill_polypolygon(polys, nonzero, *c),
            EmfPlusBrush::Hatch { style, fg, bg } => {
                let s = *style;
                let f = *fg;
                let b = *bg;
                canvas.fill_polypolygon_shader(polys, nonzero, |x, y| {
                    fill_hatch_pixel(x, y, s, f, b, true)
                });
            }
            EmfPlusBrush::LinearGradient {
                rect,
                wrap_mode,
                stops,
            } => {
                let p0 = self.map_point(rect[0], rect[1]);
                let p1 = self.map_point(rect[0] + rect[2], rect[1] + rect[3]);
                let dx = p1.0 - p0.0;
                let dy = p1.1 - p0.1;
                let len2 = (dx * dx + dy * dy).max(1e-6);
                let wrap = *wrap_mode;
                canvas.fill_polypolygon_shader(polys, nonzero, |x, y| {
                    let raw_t = ((f64::from(x) + 0.5 - p0.0) * dx
                        + (f64::from(y) + 0.5 - p0.1) * dy)
                        / len2;
                    sample_gradient_stops(stops, raw_t, wrap)
                });
            }
            EmfPlusBrush::Texture(bmp) => {
                let w = bmp.width.max(1);
                let h = bmp.height.max(1);
                canvas.fill_polypolygon_shader(polys, nonzero, |x, y| {
                    let tx = x.rem_euclid(w as i32) as usize;
                    let ty = y.rem_euclid(h as i32) as usize;
                    let off = (ty * w as usize + tx) * 4;
                    [
                        bmp.rgba[off],
                        bmp.rgba[off + 1],
                        bmp.rgba[off + 2],
                        bmp.rgba[off + 3],
                    ]
                });
            }
        }
    }

    pub(super) fn stroke_polys_with_pen(
        &self,
        polys: &[Vec<(f64, f64)>],
        closed: &[bool],
        pen: &EmfPlusPen,
        canvas: &mut Canvas,
    ) {
        let color = match &pen.brush {
            EmfPlusBrush::Solid(c) => *c,
            EmfPlusBrush::Hatch { fg, .. } => *fg,
            EmfPlusBrush::LinearGradient { stops, .. } => {
                stops.first().map_or([0, 0, 0, 255], |s| s.1)
            }
            EmfPlusBrush::Texture(_) => [0, 0, 0, 255],
        };
        let w = self.map_scale_len(pen.width.max(1.0));
        for (i, poly) in polys.iter().enumerate() {
            let is_closed = closed.get(i).copied().unwrap_or(false);
            canvas.stroke_polyline(poly, is_closed, w, color, pen.dashed);
        }
    }

    pub(super) fn exec_draw(
        &self,
        rec_type: u16,
        flags: u16,
        p: &[u8],
        canvas: &mut Canvas,
        fonts: &mut Option<rocx_fonts::FontRegistry>,
    ) {
        let compressed = (flags & 0x4000) != 0;
        match rec_type {
            0x400A if p.len() >= 8 => {
                // FillRects
                let brush_id = read_le_u32(p, 0).unwrap_or(0);
                let count = usize::try_from(read_le_u32(p, 4).unwrap_or(0))
                    .unwrap_or(0)
                    .min(MAX_EMFPLUS_POINTS);
                let Some(brush) = self.resolve_brush(flags, brush_id) else {
                    return;
                };
                let rects = read_rects(&p[8..], count, compressed);
                for [x, y, w, h] in rects {
                    let poly = vec![
                        self.map_point(x, y),
                        self.map_point(x + w, y),
                        self.map_point(x + w, y + h),
                        self.map_point(x, y + h),
                    ];
                    self.fill_polys_with_brush(&[poly], true, &brush, canvas);
                }
            }
            0x400B if p.len() >= 4 => {
                // DrawRects
                let count = usize::try_from(read_le_u32(p, 0).unwrap_or(0))
                    .unwrap_or(0)
                    .min(MAX_EMFPLUS_POINTS);
                let Some(pen) = self.resolve_pen(u32::from(flags & 0xFF)) else {
                    return;
                };
                let rects = read_rects(&p[4..], count, compressed);
                for [x, y, w, h] in rects {
                    let poly = vec![
                        self.map_point(x, y),
                        self.map_point(x + w, y),
                        self.map_point(x + w, y + h),
                        self.map_point(x, y + h),
                    ];
                    self.stroke_polys_with_pen(&[poly], &[true], &pen, canvas);
                }
            }
            0x400C if p.len() >= 8 => {
                // FillPolygon
                let brush_id = read_le_u32(p, 0).unwrap_or(0);
                let count = usize::try_from(read_le_u32(p, 4).unwrap_or(0))
                    .unwrap_or(0)
                    .min(MAX_EMFPLUS_POINTS);
                let Some(brush) = self.resolve_brush(flags, brush_id) else {
                    return;
                };
                let raw = read_points(&p[8..], count, compressed);
                let mapped: Vec<(f64, f64)> =
                    raw.into_iter().map(|(x, y)| self.map_point(x, y)).collect();
                if mapped.len() >= 3 {
                    self.fill_polys_with_brush(&[mapped], true, &brush, canvas);
                }
            }
            0x400D if p.len() >= 4 => {
                // DrawLines
                let count = usize::try_from(read_le_u32(p, 0).unwrap_or(0))
                    .unwrap_or(0)
                    .min(MAX_EMFPLUS_POINTS);
                let Some(pen) = self.resolve_pen(u32::from(flags & 0xFF)) else {
                    return;
                };
                let closed = (flags & 0x2000) != 0;
                let raw = read_points(&p[4..], count, compressed);
                let mapped: Vec<(f64, f64)> =
                    raw.into_iter().map(|(x, y)| self.map_point(x, y)).collect();
                self.stroke_polys_with_pen(&[mapped], &[closed], &pen, canvas);
            }
            0x400E if p.len() >= 12 => {
                // FillEllipse
                let brush_id = read_le_u32(p, 0).unwrap_or(0);
                let Some(brush) = self.resolve_brush(flags, brush_id) else {
                    return;
                };
                if let Some([x, y, w, h]) = read_rects(&p[4..], 1, compressed).into_iter().next() {
                    let poly = self.sample_ellipse(x, y, w, h);
                    self.fill_polys_with_brush(&[poly], true, &brush, canvas);
                }
            }
            0x400F if p.len() >= 8 => {
                // DrawEllipse
                let Some(pen) = self.resolve_pen(u32::from(flags & 0xFF)) else {
                    return;
                };
                if let Some([x, y, w, h]) = read_rects(p, 1, compressed).into_iter().next() {
                    let poly = self.sample_ellipse(x, y, w, h);
                    self.stroke_polys_with_pen(&[poly], &[true], &pen, canvas);
                }
            }
            0x4010..=0x4012 => {
                self.exec_draw_arc_pie(rec_type, flags, p, compressed, canvas);
            }
            0x4014 if p.len() >= 4 => {
                // FillPath
                let brush_id = read_le_u32(p, 0).unwrap_or(0);
                let Some(brush) = self.resolve_brush(flags, brush_id) else {
                    return;
                };
                let Some(path) = self.resolve_path(u32::from(flags & 0xFF)) else {
                    return;
                };
                let mapped = self.map_path_polys(&path);
                self.fill_polys_with_brush(&mapped, path.nonzero, &brush, canvas);
            }
            0x4015 if p.len() >= 4 => {
                // DrawPath
                let pen_id = read_le_u32(p, 0).unwrap_or(0);
                let Some(pen) = self.resolve_pen(pen_id) else {
                    return;
                };
                let Some(path) = self.resolve_path(u32::from(flags & 0xFF)) else {
                    return;
                };
                let mapped = self.map_path_polys(&path);
                self.stroke_polys_with_pen(&mapped, &path.closed, &pen, canvas);
            }
            0x401A if p.len() >= 24 => self.exec_draw_image(flags, p, compressed, canvas),
            0x401B if p.len() >= 28 => self.exec_draw_image_points(flags, p, compressed, canvas),
            0x401C if p.len() >= 28 => self.exec_draw_string(flags, p, canvas, fonts),
            0x4036 if p.len() >= 16 => self.exec_draw_driver_string(flags, p, canvas, fonts),
            _ => {}
        }
    }

    pub(super) fn exec_draw_arc_pie(
        &self,
        rec_type: u16,
        flags: u16,
        p: &[u8],
        compressed: bool,
        canvas: &mut Canvas,
    ) {
        let (is_fill, start_off) = if rec_type == 0x4010 {
            (true, 4)
        } else {
            (false, 0)
        };
        let rect_size = if compressed { 8 } else { 16 };
        if p.len() < start_off + 8 + rect_size {
            return;
        }
        let start_deg = f64::from(read_le_f32(p, start_off).unwrap_or(0.0));
        let sweep_deg = f64::from(read_le_f32(p, start_off + 4).unwrap_or(0.0));
        let Some([x, y, w, h]) = read_rects(&p[start_off + 8..], 1, compressed)
            .into_iter()
            .next()
        else {
            return;
        };
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let rx = (w * 0.5).abs();
        let ry = (h * 0.5).abs();
        let a0 = start_deg.to_radians();
        let a1 = (start_deg + sweep_deg).to_radians();
        let sx = cx + rx * a0.cos();
        let sy = cy + ry * a0.sin();
        let ex = cx + rx * a1.cos();
        let ey = cy + ry * a1.sin();
        let mut pts =
            sample_elliptical_arc([x, y, x + w, y + h], (sx, sy), (ex, ey), sweep_deg >= 0.0);
        if rec_type == 0x4010 || rec_type == 0x4011 {
            pts.push((cx, cy));
        }
        let mapped: Vec<(f64, f64)> = pts
            .into_iter()
            .map(|(px, py)| self.map_point(px, py))
            .collect();
        if is_fill {
            let brush_id = read_le_u32(p, 0).unwrap_or(0);
            if let Some(brush) = self.resolve_brush(flags, brush_id) {
                self.fill_polys_with_brush(&[mapped], true, &brush, canvas);
            }
        } else if let Some(pen) = self.resolve_pen(u32::from(flags & 0xFF)) {
            let closed = rec_type == 0x4011;
            self.stroke_polys_with_pen(&[mapped], &[closed], &pen, canvas);
        }
    }

    pub(super) fn exec_draw_image(
        &self,
        flags: u16,
        p: &[u8],
        compressed: bool,
        canvas: &mut Canvas,
    ) {
        let img_idx = usize::from(flags & 0x3F);
        let Some(EmfPlusObject::Image(bmp)) = self.objects.get(img_idx).and_then(|o| o.as_ref())
        else {
            return;
        };
        let Some(src) = read_rects(&p[8..24], 1, false).into_iter().next() else {
            return;
        };
        let Some(dst) = read_rects(&p[24..], 1, compressed).into_iter().next() else {
            return;
        };
        let (x0, y0) = self.map_point(dst[0], dst[1]);
        let (x1, y1) = self.map_point(dst[0] + dst[2], dst[1] + dst[3]);
        canvas.blit_rgba_scaled(
            &bmp.rgba,
            (bmp.width, bmp.height),
            [x0, y0, x1 - x0, y1 - y0],
            [
                src[0].round() as i32,
                src[1].round() as i32,
                src[2].round() as i32,
                src[3].round() as i32,
            ],
            BlitOptions::default(),
        );
    }

    pub(super) fn exec_draw_image_points(
        &self,
        flags: u16,
        p: &[u8],
        compressed: bool,
        canvas: &mut Canvas,
    ) {
        let img_idx = usize::from(flags & 0x3F);
        let Some(EmfPlusObject::Image(bmp)) = self.objects.get(img_idx).and_then(|o| o.as_ref())
        else {
            return;
        };
        let Some(src) = read_rects(&p[8..24], 1, false).into_iter().next() else {
            return;
        };
        let count = read_le_u32(p, 24).unwrap_or(0);
        if count < 3 {
            return;
        }
        let pts = read_points(&p[28..], 3, compressed);
        if pts.len() < 3 {
            return;
        }
        let p0 = self.map_point(pts[0].0, pts[0].1);
        let p1 = self.map_point(pts[1].0, pts[1].1);
        let p2 = self.map_point(pts[2].0, pts[2].1);
        let x0 = p0.0.min(p1.0).min(p2.0);
        let y0 = p0.1.min(p1.1).min(p2.1);
        let x1 = p0.0.max(p1.0).max(p2.0);
        let y1 = p0.1.max(p1.1).max(p2.1);
        canvas.blit_rgba_scaled(
            &bmp.rgba,
            (bmp.width, bmp.height),
            [x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0)],
            [
                src[0].round() as i32,
                src[1].round() as i32,
                src[2].round() as i32,
                src[3].round() as i32,
            ],
            BlitOptions::default(),
        );
    }

    pub(super) fn exec_draw_string(
        &self,
        flags: u16,
        p: &[u8],
        canvas: &mut Canvas,
        fonts: &mut Option<rocx_fonts::FontRegistry>,
    ) {
        let font_idx = usize::from(flags & 0x3F);
        let font = match self.objects.get(font_idx).and_then(|o| o.as_ref()) {
            Some(EmfPlusObject::Font(f)) => f.clone(),
            _ => EmfPlusFont {
                em_size: 12.0,
                size_unit: 3,
                style_flags: 0,
                family: "Arial".to_owned(),
            },
        };
        let brush_id = read_le_u32(p, 0).unwrap_or(0);
        let fmt_id = read_le_u32(p, 4).unwrap_or(0);
        let str_len = usize::try_from(read_le_u32(p, 8).unwrap_or(0))
            .unwrap_or(0)
            .min(4096);
        let Some(rect) = read_rects(&p[12..28], 1, false).into_iter().next() else {
            return;
        };
        let text = read_utf16le_slice(&p[28..], str_len);
        if text.is_empty() {
            return;
        }
        let color = self
            .resolve_brush(flags, brush_id)
            .map_or([0, 0, 0, 255], |b| brush_primary_color(&b));
        let fmt = usize::try_from(fmt_id)
            .ok()
            .and_then(|i| self.objects.get(i))
            .and_then(|o| o.as_ref())
            .and_then(|o| match o {
                EmfPlusObject::StringFormat(sf) => Some(*sf),
                _ => None,
            })
            .unwrap_or_default();

        let (x0, y0) = self.map_point(rect[0], rect[1]);
        let (x1, y1) = self.map_point(rect[0] + rect[2], rect[1] + rect[3]);
        let ax = match fmt.align {
            1 => 0.5 * (x0 + x1),
            2 => x1,
            _ => x0,
        };
        let font_px = self.font_px(&font);
        let ay = match fmt.line_align {
            1 => 0.5 * (y0 + y1) - 0.5 * f64::from(font_px),
            2 => y1,
            _ => y0,
        };
        let mut ta_flags = match fmt.align {
            1 => 6, // TA_CENTER
            2 => 2, // TA_RIGHT
            _ => 0,
        };
        if fmt.line_align == 2 {
            ta_flags |= 8; // TA_BOTTOM
        }
        let bold = (font.style_flags & 1) != 0;
        let italic = (font.style_flags & 2) != 0;
        let text_params = TextDrawParams {
            anchor: (ax, ay),
            family: &font.family,
            font_px,
            weight: if bold { 700 } else { 400 },
            italic,
            angle_deg: 0.0,
            text_align: ta_flags,
            color,
        };
        render_text_on_canvas(canvas, fonts, &text, &text_params);
    }

    pub(super) fn exec_draw_driver_string(
        &self,
        flags: u16,
        p: &[u8],
        canvas: &mut Canvas,
        fonts: &mut Option<rocx_fonts::FontRegistry>,
    ) {
        let font_idx = usize::from(flags & 0x3F);
        let font = match self.objects.get(font_idx).and_then(|o| o.as_ref()) {
            Some(EmfPlusObject::Font(f)) => f.clone(),
            _ => EmfPlusFont {
                em_size: 12.0,
                size_unit: 3,
                style_flags: 0,
                family: "Arial".to_owned(),
            },
        };
        let brush_id = read_le_u32(p, 0).unwrap_or(0);
        let opts = read_le_u32(p, 4).unwrap_or(0);
        let count = usize::try_from(read_le_u32(p, 12).unwrap_or(0))
            .unwrap_or(0)
            .min(4096);
        if count == 0 || (opts & 1) == 0 {
            return;
        }
        let glyphs_bytes = count * 2;
        if p.len() < 16 + glyphs_bytes {
            return;
        }
        let text = read_utf16le_slice(&p[16..], count);
        let pos_off = 16 + ((glyphs_bytes + 3) & !3);
        let Some(pos_slice) = p.get(pos_off..) else {
            return;
        };
        let pts = read_points(pos_slice, count, false);
        let Some(&(px, py)) = pts.first() else {
            return;
        };
        let mapped = self.map_point(px, py);
        let color = self
            .resolve_brush(flags, brush_id)
            .map_or([0, 0, 0, 255], |b| brush_primary_color(&b));
        let font_px = self.font_px(&font);
        let text_params = TextDrawParams {
            anchor: mapped,
            family: &font.family,
            font_px,
            weight: if (font.style_flags & 1) != 0 {
                700
            } else {
                400
            },
            italic: (font.style_flags & 2) != 0,
            angle_deg: 0.0,
            text_align: 24, // TA_BASELINE
            color,
        };
        render_text_on_canvas(canvas, fonts, &text, &text_params);
    }

    pub(super) fn font_px(&self, font: &EmfPlusFont) -> f32 {
        let unit_px = match font.size_unit {
            3 => f64::from(font.em_size) * (self.dpi.1 / 72.0),
            4 => f64::from(font.em_size) * self.dpi.1,
            5 => f64::from(font.em_size) * (self.dpi.1 / 300.0),
            6 => f64::from(font.em_size) * (self.dpi.1 / 25.4),
            _ => f64::from(font.em_size) * self.unit_scale(),
        };
        let sy = self.world[2].hypot(self.world[3]) * self.bounds_scale.1.abs();
        (unit_px * sy.max(0.01)).clamp(4.0, 256.0) as f32
    }

    pub(super) fn exec_state(&mut self, rec_type: u16, flags: u16, p: &[u8], canvas: &mut Canvas) {
        if self.exec_transform_record(rec_type, flags, p) {
            return;
        }
        match rec_type {
            0x4021 if p.len() >= 4 => {
                if self.saved.len() < MAX_EMFPLUS_SAVES {
                    self.saved.push(EmfPlusSavedState {
                        stack_id: read_le_u32(p, 0).unwrap_or(0),
                        world: self.world,
                        page_unit: self.page_unit,
                        page_scale: self.page_scale,
                        clip_mask: self.clip_mask.clone(),
                    });
                }
            }
            0x4022 if p.len() >= 4 => {
                let target = read_le_u32(p, 0).unwrap_or(0);
                while let Some(st) = self.saved.pop() {
                    let matched = st.stack_id == target || self.saved.is_empty();
                    self.world = st.world;
                    self.page_unit = st.page_unit;
                    self.page_scale = st.page_scale;
                    self.clip_mask = st.clip_mask;
                    canvas.set_clip_mask(self.clip_mask.as_deref());
                    if matched {
                        break;
                    }
                }
            }
            0x4031 => {
                self.clip_mask = None;
                canvas.set_clip_mask(None);
            }
            0x4032 if p.len() >= 16 => {
                let mode = (flags >> 8) & 0x0F;
                if let Some([x, y, w, h]) = read_rects(p, 1, false).into_iter().next() {
                    let poly = vec![
                        self.map_point(x, y),
                        self.map_point(x + w, y),
                        self.map_point(x + w, y + h),
                        self.map_point(x, y + h),
                    ];
                    let incoming = rasterize_path_mask(canvas.width, canvas.height, &[poly], true);
                    self.apply_clip_combine(mode, &incoming, canvas);
                }
            }
            0x4033 => {
                let mode = (flags >> 8) & 0x0F;
                if let Some(path) = self.resolve_path(u32::from(flags & 0x3F)) {
                    let polys = self.map_path_polys(&path);
                    let incoming =
                        rasterize_path_mask(canvas.width, canvas.height, &polys, path.nonzero);
                    self.apply_clip_combine(mode, &incoming, canvas);
                }
            }
            0x4034 => {
                let mode = (flags >> 8) & 0x0F;
                let idx = usize::from(flags & 0x3F);
                if let Some(EmfPlusObject::Region(reg)) =
                    self.objects.get(idx).and_then(|o| o.as_ref())
                {
                    let incoming = self.rasterize_region(reg, canvas.width, canvas.height, 0);
                    self.apply_clip_combine(mode, &incoming, canvas);
                }
            }
            _ => {}
        }
    }

    pub(super) fn exec_transform_record(&mut self, rec_type: u16, flags: u16, p: &[u8]) -> bool {
        let post_mul = (flags & 0x2000) != 0;
        let apply_xform = |cur: [f64; 6], m: [f64; 6]| -> [f64; 6] {
            if post_mul {
                mul_xform(cur, m)
            } else {
                mul_xform(m, cur)
            }
        };
        match rec_type {
            0x402A => self.world = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            0x402B if p.len() >= 24 => {
                if let Some(m) = read_xform_24(p) {
                    self.world = m;
                }
            }
            0x402C if p.len() >= 24 => {
                if let Some(m) = read_xform_24(p) {
                    self.world = apply_xform(self.world, m);
                }
            }
            0x402D if p.len() >= 8 => {
                let dx = f64::from(read_le_f32(p, 0).unwrap_or(0.0));
                let dy = f64::from(read_le_f32(p, 4).unwrap_or(0.0));
                if dx.is_finite() && dy.is_finite() {
                    self.world = apply_xform(self.world, [1.0, 0.0, 0.0, 1.0, dx, dy]);
                }
            }
            0x402E if p.len() >= 8 => {
                let sx = f64::from(read_le_f32(p, 0).unwrap_or(1.0));
                let sy = f64::from(read_le_f32(p, 4).unwrap_or(1.0));
                if sx.is_finite() && sy.is_finite() {
                    self.world = apply_xform(self.world, [sx, 0.0, 0.0, sy, 0.0, 0.0]);
                }
            }
            0x402F if p.len() >= 4 => {
                let deg = f64::from(read_le_f32(p, 0).unwrap_or(0.0));
                if deg.is_finite() {
                    let (s, c) = deg.to_radians().sin_cos();
                    self.world = apply_xform(self.world, [c, s, -s, c, 0.0, 0.0]);
                }
            }
            0x4030 if p.len() >= 4 => {
                self.page_unit = u32::from(flags & 0xFF);
                self.page_scale = read_le_f32(p, 0).unwrap_or(1.0);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn apply_clip_combine(
        &mut self,
        emfplus_mode: u16,
        incoming: &[u8],
        canvas: &mut Canvas,
    ) {
        // EMF+ CombineMode: 0=Replace, 1=Intersect, 2=Union, 3=Xor, 4=Exclude, 5=Complement
        let gdi_mode = match emfplus_mode {
            0 => 5, // RGN_COPY
            1 => 1, // RGN_AND
            2 => 2, // RGN_OR
            3 => 3, // RGN_XOR
            4 => 4, // RGN_DIFF
            _ => 1,
        };
        let next = combine_clip_mask(self.clip_mask.as_deref(), incoming, gdi_mode);
        self.clip_mask = Some(next);
        canvas.set_clip_mask(self.clip_mask.as_deref());
    }

    pub(super) fn rasterize_region(
        &self,
        node: &EmfPlusRegionNode,
        w: u32,
        h: u32,
        depth: usize,
    ) -> Vec<u8> {
        let len = (w as usize) * (h as usize);
        if depth >= MAX_EMFPLUS_REGION_DEPTH {
            return vec![1; len];
        }
        match node {
            EmfPlusRegionNode::Infinite => vec![1; len],
            EmfPlusRegionNode::Empty => vec![0; len],
            EmfPlusRegionNode::Rect([x, y, rw, rh]) => {
                let poly = vec![
                    self.map_point(*x, *y),
                    self.map_point(*x + *rw, *y),
                    self.map_point(*x + *rw, *y + *rh),
                    self.map_point(*x, *y + *rh),
                ];
                rasterize_path_mask(w, h, &[poly], true)
            }
            EmfPlusRegionNode::Path(path) => {
                let polys = self.map_path_polys(path);
                rasterize_path_mask(w, h, &polys, path.nonzero)
            }
            EmfPlusRegionNode::Combine(op, left, right) => {
                let a = self.rasterize_region(left, w, h, depth + 1);
                let b = self.rasterize_region(right, w, h, depth + 1);
                let gdi_mode = match op {
                    0 => 1, // And
                    1 => 2, // Or
                    2 => 3, // Xor
                    3 => 4, // Exclude
                    _ => 1,
                };
                compose_clip_masks(&a, &b, gdi_mode)
            }
        }
    }

    pub(super) fn sample_ellipse(&self, x: f64, y: f64, w: f64, h: f64) -> Vec<(f64, f64)> {
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let rx = (w * 0.5).abs();
        let ry = (h * 0.5).abs();
        let steps = 48;
        let mut pts = Vec::with_capacity(steps);
        for i in 0..steps {
            let a = (i as f64 / steps as f64) * std::f64::consts::TAU;
            pts.push(self.map_point(cx + rx * a.cos(), cy + ry * a.sin()));
        }
        pts
    }

    pub(super) fn map_path_polys(&self, path: &EmfPlusPath) -> Vec<Vec<(f64, f64)>> {
        path.subpaths
            .iter()
            .map(|sub| sub.iter().map(|&(x, y)| self.map_point(x, y)).collect())
            .collect()
    }
}
