use super::{
    Arc, ArcKind, BlitOptions, BrushKind, BrushStyle, Canvas, DcState, GdiFontStyle, GdiObject,
    MAX_DC_STACK_DEPTH, MAX_GDI_OBJECTS, MAX_POLYGON_POINTS, MetafileVm, PaintError, PenStyle,
    RasterImageData, TextDrawParams, combine_clip_mask, compute_raster_id, decode_dib_bitmap,
    fill_hatch_pixel, rasterize_path_mask, render_text_on_canvas, sample_elliptical_arc,
};

impl MetafileVm {
    pub(super) fn new(width: u32, height: u32, win_org: (f64, f64), win_ext: (f64, f64)) -> Self {
        Self {
            canvas: Canvas::new(width, height),
            dc: DcState::new(win_org, win_ext, width, height),
            saved_dcs: Vec::new(),
            objects: Vec::new(),
            has_win_ext: false,
            in_path: false,
            active_path: Vec::new(),
            current_subpath: Vec::new(),
            fonts: None,
            emf_bounds: ([win_org.0, win_org.1], [win_ext.0, win_ext.1]),
            emf_plus: None,
        }
    }

    pub(super) fn suppress_gdi_for_emfplus(&self) -> bool {
        self.emf_plus
            .as_ref()
            .is_some_and(|ep| ep.active && !ep.in_get_dc && ep.saw_drawing)
    }

    pub(super) fn alloc_first_free(&mut self, obj: GdiObject) {
        if let Some(slot) = self.objects.iter_mut().find(|s| s.is_none()) {
            *slot = Some(obj);
            return;
        }
        if self.objects.len() < MAX_GDI_OBJECTS {
            self.objects.push(Some(obj));
        }
    }

    pub(super) fn insert_at(&mut self, handle: u32, obj: GdiObject) {
        let Ok(idx) = usize::try_from(handle) else {
            return;
        };
        if idx >= MAX_GDI_OBJECTS {
            return;
        }
        if idx >= self.objects.len() {
            self.objects.resize(idx + 1, None);
        }
        self.objects[idx] = Some(obj);
    }

    pub(super) fn select_object(&mut self, handle: u32) {
        if let Some(stock) = handle.checked_sub(0x8000_0000) {
            match stock {
                0 => {
                    self.dc.brush = BrushStyle {
                        kind: BrushKind::Solid([255, 255, 255, 255]),
                    }
                }
                1 => {
                    self.dc.brush = BrushStyle {
                        kind: BrushKind::Solid([192, 192, 192, 255]),
                    }
                }
                2 => {
                    self.dc.brush = BrushStyle {
                        kind: BrushKind::Solid([128, 128, 128, 255]),
                    }
                }
                3 => {
                    self.dc.brush = BrushStyle {
                        kind: BrushKind::Solid([64, 64, 64, 255]),
                    }
                }
                4 => {
                    self.dc.brush = BrushStyle {
                        kind: BrushKind::Solid([0, 0, 0, 255]),
                    }
                }
                5 => {
                    self.dc.brush = BrushStyle {
                        kind: BrushKind::Null,
                    }
                }
                6 => {
                    self.dc.pen = PenStyle {
                        style: 0,
                        width: 1.0,
                        color: [255, 255, 255, 255],
                    }
                }
                7 => {
                    self.dc.pen = PenStyle {
                        style: 0,
                        width: 1.0,
                        color: [0, 0, 0, 255],
                    }
                }
                8 => {
                    self.dc.pen = PenStyle {
                        style: 5,
                        width: 0.0,
                        color: [0, 0, 0, 0],
                    }
                }
                10..=17 => self.dc.font = GdiFontStyle::default(),
                _ => {}
            }
            return;
        }
        let Ok(idx) = usize::try_from(handle) else {
            return;
        };
        if let Some(Some(obj)) = self.objects.get(idx) {
            match obj {
                GdiObject::Pen(p) => self.dc.pen = *p,
                GdiObject::Brush(b) => self.dc.brush = b.clone(),
                GdiObject::Font(f) => self.dc.font = f.clone(),
                GdiObject::Other => {}
            }
        }
    }

    pub(super) fn delete_object(&mut self, handle: u32) {
        if handle >= 0x8000_0000 {
            return;
        }
        if let Ok(idx) = usize::try_from(handle)
            && let Some(slot) = self.objects.get_mut(idx)
        {
            *slot = None;
        }
    }

    pub(super) fn save_dc(&mut self) {
        if self.saved_dcs.len() < MAX_DC_STACK_DEPTH {
            self.saved_dcs.push(self.dc.clone());
        }
    }

    pub(super) fn restore_dc(&mut self, idx: i32) {
        if idx == -1 {
            if let Some(prev) = self.saved_dcs.pop() {
                self.dc = prev;
            }
        } else if idx < -1 {
            let pop_count = usize::try_from(-idx).unwrap_or(1);
            for _ in 0..pop_count {
                if let Some(prev) = self.saved_dcs.pop() {
                    self.dc = prev;
                }
            }
        }
        self.canvas.set_clip_mask(self.dc.clip_mask.as_deref());
    }

    pub(super) fn begin_path(&mut self) {
        self.in_path = true;
        self.active_path.clear();
        self.current_subpath.clear();
    }

    pub(super) fn end_path(&mut self) {
        self.flush_current_subpath(false);
        self.in_path = false;
    }

    pub(super) fn abort_path(&mut self) {
        self.in_path = false;
        self.active_path.clear();
        self.current_subpath.clear();
    }

    pub(super) fn close_figure(&mut self) {
        if self.in_path {
            self.flush_current_subpath(true);
        }
    }

    pub(super) fn flush_current_subpath(&mut self, closed: bool) {
        if !self.current_subpath.is_empty() {
            let pts = std::mem::take(&mut self.current_subpath);
            self.active_path.push((pts, closed));
        }
    }

    pub(super) fn append_path_poly(&mut self, pts: Vec<(f64, f64)>, closed: bool) {
        if pts.is_empty() {
            return;
        }
        self.flush_current_subpath(false);
        self.active_path.push((pts, closed));
    }

    pub(super) fn stroke_active_path(&mut self) {
        if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            for (pts, closed) in &self.active_path {
                self.canvas
                    .stroke_polyline(pts, *closed, width, stroke, dashed);
            }
        }
    }

    pub(super) fn fill_active_path(&mut self) {
        let polys: Vec<Vec<(f64, f64)>> = self
            .active_path
            .iter()
            .filter(|(p, _)| p.len() >= 3)
            .map(|(p, _)| p.clone())
            .collect();
        if !polys.is_empty() {
            self.fill_polys_with_brush(&polys);
        }
    }

    pub(super) fn select_clip_path(&mut self, mode: u32) {
        let polys: Vec<Vec<(f64, f64)>> = self
            .active_path
            .iter()
            .filter(|(p, _)| p.len() >= 3)
            .map(|(p, _)| p.clone())
            .collect();
        let incoming = rasterize_path_mask(
            self.canvas.width,
            self.canvas.height,
            &polys,
            self.dc.poly_winding,
        );
        self.apply_clip_mask(incoming, mode);
    }

    pub(super) fn clip_rect(&mut self, l: f64, t: f64, r: f64, b: f64, mode: u32) {
        let poly = vec![
            self.dc.map_point(l, t),
            self.dc.map_point(r, t),
            self.dc.map_point(r, b),
            self.dc.map_point(l, b),
        ];
        let incoming = rasterize_path_mask(self.canvas.width, self.canvas.height, &[poly], true);
        self.apply_clip_mask(incoming, mode);
    }

    pub(super) fn apply_clip_mask(&mut self, incoming: Vec<u8>, mode: u32) {
        let next = combine_clip_mask(self.dc.clip_mask.as_deref(), &incoming, mode);
        self.dc.clip_mask = Some(next);
        self.canvas.set_clip_mask(self.dc.clip_mask.as_deref());
    }

    pub(super) fn fill_polys_with_brush(&mut self, polys: &[Vec<(f64, f64)>]) {
        let winding = self.dc.poly_winding;
        match &self.dc.brush.kind {
            BrushKind::Null => {}
            BrushKind::Solid(c) => {
                self.canvas.fill_polypolygon(polys, winding, *c);
            }
            BrushKind::Hatched { style, color } => {
                let s = *style;
                let fg = *color;
                let bg = self.dc.bk_color;
                let opaque = self.dc.bk_opaque;
                self.canvas.fill_polypolygon_shader(polys, winding, |x, y| {
                    fill_hatch_pixel(x, y, s, fg, bg, opaque)
                });
            }
            BrushKind::Pattern(img) => {
                let w = img.width.max(1);
                let h = img.height.max(1);
                let rgba = img.rgba.clone();
                self.canvas.fill_polypolygon_shader(polys, winding, |x, y| {
                    let tx = x.rem_euclid(w as i32) as usize;
                    let ty = y.rem_euclid(h as i32) as usize;
                    let off = (ty * w as usize + tx) * 4;
                    [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]]
                });
            }
        }
    }

    pub(super) fn move_to(&mut self, x: f64, y: f64) {
        self.dc.cur_pos = (x, y);
        if self.in_path {
            self.flush_current_subpath(false);
            self.current_subpath.push(self.dc.map_point(x, y));
        }
    }

    pub(super) fn draw_line_to(&mut self, x: f64, y: f64) {
        let p0 = self.dc.map_point(self.dc.cur_pos.0, self.dc.cur_pos.1);
        let p1 = self.dc.map_point(x, y);
        self.dc.cur_pos = (x, y);
        if self.in_path {
            if self.current_subpath.is_empty() {
                self.current_subpath.push(p0);
            }
            self.current_subpath.push(p1);
            return;
        }
        if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            self.canvas
                .stroke_polyline(&[p0, p1], false, width, stroke, dashed);
        }
    }

    pub(super) fn draw_rect(&mut self, l: f64, t: f64, r: f64, b: f64) {
        let pts = vec![
            self.dc.map_point(l, t),
            self.dc.map_point(r, t),
            self.dc.map_point(r, b),
            self.dc.map_point(l, b),
        ];
        if self.in_path {
            self.append_path_poly(pts, true);
        } else {
            self.fill_and_stroke(&pts, true);
        }
    }

    pub(super) fn draw_round_rect(&mut self, l: f64, t: f64, r: f64, b: f64, rw: f64, rh: f64) {
        let rx = (rw.abs() * 0.5).min((r - l).abs() * 0.5);
        let ry = (rh.abs() * 0.5).min((b - t).abs() * 0.5);
        if rx < 0.5 || ry < 0.5 {
            self.draw_rect(l, t, r, b);
            return;
        }
        let x0 = l.min(r);
        let x1 = l.max(r);
        let y0 = t.min(b);
        let y1 = t.max(b);
        let corners = [
            (x1 - rx, y0 + ry, -std::f64::consts::FRAC_PI_2, 0.0),
            (x1 - rx, y1 - ry, 0.0, std::f64::consts::FRAC_PI_2),
            (
                x0 + rx,
                y1 - ry,
                std::f64::consts::FRAC_PI_2,
                std::f64::consts::PI,
            ),
            (
                x0 + rx,
                y0 + ry,
                std::f64::consts::PI,
                1.5 * std::f64::consts::PI,
            ),
        ];
        let mut pts = Vec::with_capacity(32);
        for (cx, cy, a0, a1) in corners {
            for s in 0..=6 {
                let a = a0 + (a1 - a0) * (f64::from(s) / 6.0);
                pts.push(self.dc.map_point(cx + rx * a.cos(), cy + ry * a.sin()));
            }
        }
        if self.in_path {
            self.append_path_poly(pts, true);
        } else {
            self.fill_and_stroke(&pts, true);
        }
    }

    pub(super) fn draw_ellipse(&mut self, l: f64, t: f64, r: f64, b: f64) {
        let cx = 0.5 * (l + r);
        let cy = 0.5 * (t + b);
        let rx = 0.5 * (r - l).abs();
        let ry = 0.5 * (b - t).abs();
        let steps = 48;
        let mut pts = Vec::with_capacity(steps);
        for i in 0..steps {
            let theta = (i as f64 / steps as f64) * std::f64::consts::TAU;
            pts.push(
                self.dc
                    .map_point(cx + rx * theta.cos(), cy + ry * theta.sin()),
            );
        }
        if self.in_path {
            self.append_path_poly(pts, true);
        } else {
            self.fill_and_stroke(&pts, true);
        }
    }

    pub(super) fn draw_arc_kind(&mut self, box_pts: [f64; 4], arc_pts: [f64; 4], kind: ArcKind) {
        let [l, t, r, b] = box_pts;
        let [sx, sy, ex, ey] = arc_pts;
        let mut pts = sample_elliptical_arc(box_pts, (sx, sy), (ex, ey), false);
        if kind == ArcKind::Pie {
            pts.push((0.5 * (l + r), 0.5 * (t + b)));
        }
        let mapped: Vec<(f64, f64)> = pts.iter().map(|&(x, y)| self.dc.map_point(x, y)).collect();
        if self.in_path {
            self.append_path_poly(mapped, kind != ArcKind::Arc);
            return;
        }
        match kind {
            ArcKind::Arc => {
                if let Some((stroke, width, dashed)) = self.dc.active_pen() {
                    self.canvas
                        .stroke_polyline(&mapped, false, width, stroke, dashed);
                }
            }
            ArcKind::Chord | ArcKind::Pie => {
                self.fill_and_stroke(&mapped, true);
            }
        }
    }

    pub(super) fn draw_polybezier(&mut self, raw_pts: &[(f64, f64)], from_cur_pos: bool) {
        let mut sampled = Vec::new();
        let mut idx = 0usize;
        let mut cur = if from_cur_pos {
            self.dc.cur_pos
        } else {
            let Some(&first) = raw_pts.first() else {
                return;
            };
            idx = 1;
            first
        };
        sampled.push(self.dc.map_point(cur.0, cur.1));
        while idx + 2 < raw_pts.len() && sampled.len() < MAX_POLYGON_POINTS {
            let (c1, c2, p3) = (raw_pts[idx], raw_pts[idx + 1], raw_pts[idx + 2]);
            for s in 1..=8 {
                let t = f64::from(s) / 8.0;
                let u = 1.0 - t;
                let x = u * u * u * cur.0
                    + 3.0 * u * u * t * c1.0
                    + 3.0 * u * t * t * c2.0
                    + t * t * t * p3.0;
                let y = u * u * u * cur.1
                    + 3.0 * u * u * t * c1.1
                    + 3.0 * u * t * t * c2.1
                    + t * t * t * p3.1;
                sampled.push(self.dc.map_point(x, y));
            }
            cur = p3;
            idx += 3;
        }
        if from_cur_pos {
            self.dc.cur_pos = cur;
        }
        if self.in_path {
            if from_cur_pos {
                self.current_subpath.extend(sampled.into_iter().skip(1));
            } else {
                self.append_path_poly(sampled, false);
            }
        } else if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            self.canvas
                .stroke_polyline(&sampled, false, width, stroke, dashed);
        }
    }

    pub(super) fn draw_polygon(&mut self, raw_pts: &[(f64, f64)]) {
        if raw_pts.len() < 2 || raw_pts.len() > MAX_POLYGON_POINTS {
            return;
        }
        let pts: Vec<(f64, f64)> = raw_pts
            .iter()
            .map(|&(x, y)| self.dc.map_point(x, y))
            .collect();
        if self.in_path {
            self.append_path_poly(pts, true);
        } else {
            self.fill_and_stroke(&pts, true);
        }
    }

    pub(super) fn draw_polypolygon(&mut self, polygons: &[Vec<(f64, f64)>]) {
        let mapped: Vec<Vec<(f64, f64)>> = polygons
            .iter()
            .filter(|p| p.len() >= 3 && p.len() <= MAX_POLYGON_POINTS)
            .map(|p| p.iter().map(|&(x, y)| self.dc.map_point(x, y)).collect())
            .collect();
        if self.in_path {
            for poly in mapped {
                self.append_path_poly(poly, true);
            }
            return;
        }
        self.fill_polys_with_brush(&mapped);
        if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            for poly in &mapped {
                self.canvas
                    .stroke_polyline(poly, true, width, stroke, dashed);
            }
        }
    }

    pub(super) fn draw_polyline(&mut self, raw_pts: &[(f64, f64)], from_cur_pos: bool) {
        if raw_pts.is_empty() || raw_pts.len() > MAX_POLYGON_POINTS {
            return;
        }
        let mut pts = Vec::with_capacity(raw_pts.len() + usize::from(from_cur_pos));
        if from_cur_pos {
            pts.push(self.dc.map_point(self.dc.cur_pos.0, self.dc.cur_pos.1));
        }
        for &(x, y) in raw_pts {
            pts.push(self.dc.map_point(x, y));
        }
        if from_cur_pos && let Some(&last) = raw_pts.last() {
            self.dc.cur_pos = last;
        }
        if pts.len() < 2 {
            return;
        }
        if self.in_path {
            if from_cur_pos {
                self.current_subpath.extend(pts.into_iter().skip(1));
            } else {
                self.append_path_poly(pts, false);
            }
        } else if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            self.canvas
                .stroke_polyline(&pts, false, width, stroke, dashed);
        }
    }

    pub(super) fn fill_and_stroke(&mut self, pts: &[(f64, f64)], closed: bool) {
        if closed {
            self.fill_polys_with_brush(&[pts.to_vec()]);
        }
        if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            self.canvas
                .stroke_polyline(pts, closed, width, stroke, dashed);
        }
    }

    pub(super) fn draw_text_record(
        &mut self,
        pos: (f64, f64),
        text: &str,
        options: u32,
        rect: Option<[f64; 4]>,
    ) {
        if text.is_empty() {
            return;
        }
        if (options & 2) != 0
            && let Some([l, t, r, b]) = rect
        {
            let poly = vec![
                self.dc.map_point(l, t),
                self.dc.map_point(r, t),
                self.dc.map_point(r, b),
                self.dc.map_point(l, b),
            ];
            self.canvas
                .fill_polypolygon(&[poly], true, self.dc.bk_color);
        }
        let clipped = (options & 4) != 0;
        let prev_clip = if clipped && let Some([l, t, r, b]) = rect {
            let saved = self.dc.clip_mask.clone();
            self.clip_rect(l, t, r, b, 1);
            saved
        } else {
            None
        };

        let anchor = self.dc.map_point(pos.0, pos.1);
        let sy = (self.dc.vp_ext.1 / self.dc.win_ext.1).abs();
        let font_px = (self.dc.font.height_logical.abs().max(8.0) * sy).clamp(4.0, 256.0) as f32;
        let angle_deg = f64::from(self.dc.font.escapement_tenths) / 10.0;
        let opts = TextDrawParams {
            anchor,
            family: &self.dc.font.family,
            font_px,
            weight: self.dc.font.weight,
            italic: self.dc.font.italic,
            angle_deg,
            text_align: self.dc.text_align,
            color: self.dc.text_color,
        };
        render_text_on_canvas(&mut self.canvas, &mut self.fonts, text, &opts);

        if clipped && rect.is_some() {
            self.dc.clip_mask = prev_clip;
            self.canvas.set_clip_mask(self.dc.clip_mask.as_deref());
        }
    }

    pub(super) fn blit_dib(
        &mut self,
        dst: [f64; 4],
        src: [i32; 4],
        bmi_bytes: &[u8],
        bits: &[u8],
        alpha_override: Option<u8>,
        colorkey_rgb: Option<[u8; 3]>,
    ) {
        let Some(img) = decode_dib_bitmap(bmi_bytes, bits, alpha_override.is_some()) else {
            return;
        };
        let (dx0, dy0) = self.dc.map_point(dst[0], dst[1]);
        let (dx1, dy1) = self.dc.map_point(dst[0] + dst[2], dst[1] + dst[3]);
        self.canvas.blit_rgba_scaled(
            &img.rgba,
            (img.width, img.height),
            [dx0, dy0, dx1 - dx0, dy1 - dy0],
            src,
            BlitOptions {
                alpha_override,
                colorkey_rgb,
            },
        );
    }

    pub(super) fn finish(self) -> Result<RasterImageData, PaintError> {
        let w = self.canvas.width;
        let h = self.canvas.height;
        let rgba = self.canvas.rgba;
        let id = compute_raster_id(w, h, &rgba);
        Ok(RasterImageData {
            id,
            width_px: w,
            height_px: h,
            rgba8: Arc::from(rgba),
        })
    }
}
