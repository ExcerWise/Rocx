//! Bounded offline WMF and EMF metafile rasterizer for embedded OLE/picture previews.

use std::sync::Arc;

use crate::images::compute_raster_id;
use crate::{PaintError, RasterImageData};

const MAX_METAFILE_RECORDS: usize = 50_000;
const MAX_METAFILE_DIM_PX: u32 = 1024;
const MAX_GDI_OBJECTS: usize = 4096;
const MAX_POLYGON_POINTS: usize = 16_384;
const MAX_DC_STACK_DEPTH: usize = 64;
const DEFAULT_METAFILE_W_PX: u32 = 320;
const DEFAULT_METAFILE_H_PX: u32 = 240;

const WMF_PLACEABLE_MAGIC: u32 = 0x9AC6_CDD7;
const EMF_SIGNATURE: u32 = 0x464D_4520; // " EMF" in little-endian

/// Returns `true` when `bytes` starts with an Aldus Placeable WMF or standard WMF header.
pub(crate) fn is_wmf_signature(bytes: &[u8]) -> bool {
    if bytes.len() >= 4 && read_le_u32(bytes, 0) == Some(WMF_PLACEABLE_MAGIC) {
        return true;
    }
    if bytes.len() >= 18 {
        let mtype = read_le_u16(bytes, 0).unwrap_or(0);
        let hdr_words = read_le_u16(bytes, 2).unwrap_or(0);
        let version = read_le_u16(bytes, 4).unwrap_or(0);
        return (mtype == 1 || mtype == 2)
            && hdr_words == 9
            && matches!(version, 0x0100 | 0x0300);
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

/// Decodes a WMF or EMF metafile into a bounded straight-alpha RGBA8 raster preview.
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

#[derive(Clone, Copy, PartialEq)]
struct PenStyle {
    style: u32, // PS_NULL = 5
    width: f64,
    color: [u8; 4],
}

impl Default for PenStyle {
    fn default() -> Self {
        Self {
            style: 0,
            width: 1.0,
            color: [0, 0, 0, 255],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct BrushStyle {
    style: u32, // BS_SOLID = 0, BS_NULL = 1
    color: [u8; 4],
}

impl Default for BrushStyle {
    fn default() -> Self {
        Self {
            style: 0,
            color: [255, 255, 255, 255],
        }
    }
}

#[derive(Clone)]
enum GdiObject {
    Pen(PenStyle),
    Brush(BrushStyle),
    Other,
}

#[derive(Clone)]
struct DcState {
    win_org: (f64, f64),
    win_ext: (f64, f64),
    vp_org: (f64, f64),
    vp_ext: (f64, f64),
    world: [f64; 6], // affine [eM11, eM12, eM21, eM22, eDx, eDy]
    cur_pos: (f64, f64),
    pen: PenStyle,
    brush: BrushStyle,
    poly_winding: bool,
    bk_color: [u8; 4],
    bk_opaque: bool,
}

impl DcState {
    fn new(win_org: (f64, f64), win_ext: (f64, f64), canvas_w: u32, canvas_h: u32) -> Self {
        Self {
            win_org,
            win_ext: (nonzero_ext(win_ext.0), nonzero_ext(win_ext.1)),
            vp_org: (0.0, 0.0),
            vp_ext: (f64::from(canvas_w), f64::from(canvas_h)),
            world: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            cur_pos: (0.0, 0.0),
            pen: PenStyle::default(),
            brush: BrushStyle::default(),
            poly_winding: false,
            bk_color: [255, 255, 255, 255],
            bk_opaque: true,
        }
    }

    fn map_point(&self, lx: f64, ly: f64) -> (f64, f64) {
        let wx = self.world[0] * lx + self.world[2] * ly + self.world[4];
        let wy = self.world[1] * lx + self.world[3] * ly + self.world[5];
        let px = self.vp_org.0 + (wx - self.win_org.0) * (self.vp_ext.0 / self.win_ext.0);
        let py = self.vp_org.1 + (wy - self.win_org.1) * (self.vp_ext.1 / self.win_ext.1);
        (px, py)
    }

    fn map_pen_width(&self) -> f64 {
        let sx = (self.vp_ext.0 / self.win_ext.0).abs();
        (self.pen.width.max(1.0) * sx).clamp(1.0, 64.0)
    }

    fn active_brush(&self) -> Option<[u8; 4]> {
        (self.brush.style != 1).then_some(self.brush.color)
    }

    fn active_pen(&self) -> Option<([u8; 4], f64, bool)> {
        if self.pen.style == 5 {
            None
        } else {
            let dashed = matches!(self.pen.style & 0x0F, 1..=4);
            Some((self.pen.color, self.map_pen_width(), dashed))
        }
    }
}

fn nonzero_ext(v: f64) -> f64 {
    if v.abs() < 1e-6 || !v.is_finite() {
        1.0
    } else {
        v
    }
}

struct MetafileVm {
    canvas: Canvas,
    dc: DcState,
    saved_dcs: Vec<DcState>,
    objects: Vec<Option<GdiObject>>,
    has_win_ext: bool,
}

impl MetafileVm {
    fn new(width: u32, height: u32, win_org: (f64, f64), win_ext: (f64, f64)) -> Self {
        Self {
            canvas: Canvas::new(width, height),
            dc: DcState::new(win_org, win_ext, width, height),
            saved_dcs: Vec::new(),
            objects: Vec::new(),
            has_win_ext: false,
        }
    }

    fn alloc_first_free(&mut self, obj: GdiObject) {
        if let Some(slot) = self.objects.iter_mut().find(|s| s.is_none()) {
            *slot = Some(obj);
            return;
        }
        if self.objects.len() < MAX_GDI_OBJECTS {
            self.objects.push(Some(obj));
        }
    }

    fn insert_at(&mut self, handle: u32, obj: GdiObject) {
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

    fn select_object(&mut self, handle: u32) {
        if let Some(stock) = handle.checked_sub(0x8000_0000) {
            match stock {
                0 => self.dc.brush = BrushStyle { style: 0, color: [255, 255, 255, 255] }, // WHITE_BRUSH
                1 => self.dc.brush = BrushStyle { style: 0, color: [192, 192, 192, 255] }, // LTGRAY_BRUSH
                2 => self.dc.brush = BrushStyle { style: 0, color: [128, 128, 128, 255] }, // GRAY_BRUSH
                3 => self.dc.brush = BrushStyle { style: 0, color: [64, 64, 64, 255] },    // DKGRAY_BRUSH
                4 => self.dc.brush = BrushStyle { style: 0, color: [0, 0, 0, 255] },       // BLACK_BRUSH
                5 => self.dc.brush = BrushStyle { style: 1, color: [0, 0, 0, 0] },         // NULL_BRUSH
                6 => self.dc.pen = PenStyle { style: 0, width: 1.0, color: [255, 255, 255, 255] }, // WHITE_PEN
                7 => self.dc.pen = PenStyle { style: 0, width: 1.0, color: [0, 0, 0, 255] },       // BLACK_PEN
                8 => self.dc.pen = PenStyle { style: 5, width: 0.0, color: [0, 0, 0, 0] },         // NULL_PEN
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
                GdiObject::Brush(b) => self.dc.brush = *b,
                GdiObject::Other => {}
            }
        }
    }

    fn delete_object(&mut self, handle: u32) {
        if handle >= 0x8000_0000 {
            return;
        }
        if let Ok(idx) = usize::try_from(handle)
            && let Some(slot) = self.objects.get_mut(idx)
        {
            *slot = None;
        }
    }

    fn save_dc(&mut self) {
        if self.saved_dcs.len() < MAX_DC_STACK_DEPTH {
            self.saved_dcs.push(self.dc.clone());
        }
    }

    fn restore_dc(&mut self, idx: i32) {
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
    }

    fn draw_rect(&mut self, l: f64, t: f64, r: f64, b: f64) {
        let pts = [
            self.dc.map_point(l, t),
            self.dc.map_point(r, t),
            self.dc.map_point(r, b),
            self.dc.map_point(l, b),
        ];
        self.fill_and_stroke(&pts, true);
    }

    fn draw_round_rect(&mut self, l: f64, t: f64, r: f64, b: f64, rw: f64, rh: f64) {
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
            (x0 + rx, y1 - ry, std::f64::consts::FRAC_PI_2, std::f64::consts::PI),
            (x0 + rx, y0 + ry, std::f64::consts::PI, 1.5 * std::f64::consts::PI),
        ];
        let mut pts = Vec::with_capacity(32);
        for (cx, cy, a0, a1) in corners {
            for s in 0..=6 {
                let a = a0 + (a1 - a0) * (f64::from(s) / 6.0);
                pts.push(self.dc.map_point(cx + rx * a.cos(), cy + ry * a.sin()));
            }
        }
        self.fill_and_stroke(&pts, true);
    }

    fn draw_ellipse(&mut self, l: f64, t: f64, r: f64, b: f64) {
        let cx = 0.5 * (l + r);
        let cy = 0.5 * (t + b);
        let rx = 0.5 * (r - l).abs();
        let ry = 0.5 * (b - t).abs();
        let steps = 48;
        let mut pts = Vec::with_capacity(steps);
        for i in 0..steps {
            let theta = (i as f64 / steps as f64) * std::f64::consts::TAU;
            pts.push(self.dc.map_point(cx + rx * theta.cos(), cy + ry * theta.sin()));
        }
        self.fill_and_stroke(&pts, true);
    }

    fn draw_polygon(&mut self, raw_pts: &[(f64, f64)]) {
        if raw_pts.len() < 2 || raw_pts.len() > MAX_POLYGON_POINTS {
            return;
        }
        let pts: Vec<(f64, f64)> = raw_pts.iter().map(|&(x, y)| self.dc.map_point(x, y)).collect();
        self.fill_and_stroke(&pts, true);
    }

    fn draw_polypolygon(&mut self, polygons: &[Vec<(f64, f64)>]) {
        let mapped: Vec<Vec<(f64, f64)>> = polygons
            .iter()
            .filter(|p| p.len() >= 3 && p.len() <= MAX_POLYGON_POINTS)
            .map(|p| p.iter().map(|&(x, y)| self.dc.map_point(x, y)).collect())
            .collect();
        if let Some(fill) = self.dc.active_brush() {
            self.canvas.fill_polypolygon(&mapped, self.dc.poly_winding, fill);
        }
        if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            for poly in &mapped {
                self.canvas.stroke_polyline(poly, true, width, stroke, dashed);
            }
        }
    }

    fn draw_polyline(&mut self, raw_pts: &[(f64, f64)]) {
        if raw_pts.len() < 2 || raw_pts.len() > MAX_POLYGON_POINTS {
            return;
        }
        let pts: Vec<(f64, f64)> = raw_pts.iter().map(|&(x, y)| self.dc.map_point(x, y)).collect();
        if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            self.canvas.stroke_polyline(&pts, false, width, stroke, dashed);
        }
    }

    fn draw_line_to(&mut self, x: f64, y: f64) {
        let p0 = self.dc.map_point(self.dc.cur_pos.0, self.dc.cur_pos.1);
        let p1 = self.dc.map_point(x, y);
        self.dc.cur_pos = (x, y);
        if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            self.canvas.stroke_polyline(&[p0, p1], false, width, stroke, dashed);
        }
    }

    fn fill_and_stroke(&mut self, pts: &[(f64, f64)], closed: bool) {
        if closed && let Some(fill) = self.dc.active_brush() {
            self.canvas
                .fill_polypolygon(&[pts.to_vec()], self.dc.poly_winding, fill);
        }
        if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            self.canvas.stroke_polyline(pts, closed, width, stroke, dashed);
        }
    }

    fn blit_dib(&mut self, dst: [f64; 4], src: [i32; 4], bmi_bytes: &[u8], bits: &[u8]) {
        let Some(img) = decode_dib_bitmap(bmi_bytes, bits) else {
            return;
        };
        let (dx0, dy0) = self.dc.map_point(dst[0], dst[1]);
        let (dx1, dy1) = self.dc.map_point(dst[0] + dst[2], dst[1] + dst[3]);
        self.canvas
            .blit_scaled(&img, dx0, dy0, dx1, dy1, src);
    }

    fn finish(self) -> Result<RasterImageData, PaintError> {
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

fn colorref_to_rgba(cref: u32) -> [u8; 4] {
    [
        (cref & 0xFF) as u8,
        ((cref >> 8) & 0xFF) as u8,
        ((cref >> 16) & 0xFF) as u8,
        255,
    ]
}

fn scale_dims_bounded(raw_w: f64, raw_h: f64) -> (u32, u32) {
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

// ---------------- WMF Decoder ----------------

fn decode_wmf(bytes: &[u8]) -> Result<RasterImageData, PaintError> {
    let mut offset = 0usize;
    let mut header_org = (0.0_f64, 0.0_f64);
    let mut header_ext: Option<(f64, f64)> = None;
    let mut target_px: Option<(u32, u32)> = None;

    if read_le_u32(bytes, 0) == Some(WMF_PLACEABLE_MAGIC) {
        if bytes.len() < 40 {
            return Err(PaintError::InvalidRasterImage("truncated placeable WMF".to_owned()));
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
        return Err(PaintError::InvalidRasterImage("truncated WMF header".to_owned()));
    }
    let hdr_words = usize::from(read_le_u16(bytes, offset + 2).unwrap_or(0));
    if hdr_words < 9 {
        return Err(PaintError::InvalidRasterImage("invalid WMF header size".to_owned()));
    }
    let rec_start = offset + hdr_words * 2;
    if rec_start > bytes.len() {
        return Err(PaintError::InvalidRasterImage("truncated WMF body".to_owned()));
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
            return Err(PaintError::InvalidRasterImage("unexpected end of WMF records".to_owned()));
        }
        let rec_words = usize::try_from(read_le_u32(bytes, pos).unwrap_or(0))
            .map_err(|_| PaintError::InvalidRasterImage("invalid WMF record size".to_owned()))?;
        let rec_bytes = rec_words.saturating_mul(2);
        if rec_words < 3 || pos.saturating_add(rec_bytes) > bytes.len() {
            return Err(PaintError::InvalidRasterImage("invalid WMF record bounds".to_owned()));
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

fn prescan_wmf_bounds(records: &[u8]) -> ((f64, f64), (f64, f64), (u32, u32)) {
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
            org = (f64::from(read_le_i16(p, 2).unwrap_or(0)), f64::from(read_le_i16(p, 0).unwrap_or(0)));
        } else if func == 0x020C && p.len() >= 4 {
            ext = Some((f64::from(read_le_i16(p, 2).unwrap_or(0)), f64::from(read_le_i16(p, 0).unwrap_or(0))));
            break;
        }
        pos += rec_bytes;
    }
    let e = ext.unwrap_or((f64::from(DEFAULT_METAFILE_W_PX), f64::from(DEFAULT_METAFILE_H_PX)));
    let px = scale_dims_bounded(e.0.abs(), e.1.abs());
    (org, e, px)
}

fn exec_wmf_record(vm: &mut MetafileVm, func: u16, p: &[u8]) {
    match func {
        0x020B if p.len() >= 4 => {
            // META_SETWINDOWORG (y, x)
            vm.dc.win_org = (
                f64::from(read_le_i16(p, 2).unwrap_or(0)),
                f64::from(read_le_i16(p, 0).unwrap_or(0)),
            );
        }
        0x020C if p.len() >= 4 => {
            // META_SETWINDOWEXT (cy, cx)
            let cx = nonzero_ext(f64::from(read_le_i16(p, 2).unwrap_or(1)));
            let cy = nonzero_ext(f64::from(read_le_i16(p, 0).unwrap_or(1)));
            vm.dc.win_ext = (cx, cy);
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
        0x012D if p.len() >= 2 => vm.select_object(u32::from(read_le_u16(p, 0).unwrap_or(0))),
        0x01F0 if p.len() >= 2 => vm.delete_object(u32::from(read_le_u16(p, 0).unwrap_or(0))),
        0x02FA if p.len() >= 10 => {
            let style = u32::from(read_le_u16(p, 0).unwrap_or(0));
            let width = f64::from(read_le_i16(p, 2).unwrap_or(1).max(0));
            let color = colorref_to_rgba(read_le_u32(p, 6).unwrap_or(0));
            vm.alloc_first_free(GdiObject::Pen(PenStyle { style, width, color }));
        }
        0x02FC if p.len() >= 8 => {
            let style = u32::from(read_le_u16(p, 0).unwrap_or(0));
            let color = colorref_to_rgba(read_le_u32(p, 2).unwrap_or(0));
            vm.alloc_first_free(GdiObject::Brush(BrushStyle { style, color }));
        }
        0x06FE | 0x02F9 | 0x01F7 | 0x02FB | 0x00F7 | 0x02FD => {
            vm.alloc_first_free(GdiObject::Other);
        }
        0x0214 if p.len() >= 4 => {
            vm.dc.cur_pos = (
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
            // META_RECTANGLE: bottom, right, top, left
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
        0x0324 => {
            let pts = read_wmf_points(p, 0);
            vm.draw_polygon(&pts);
        }
        0x0325 => {
            let pts = read_wmf_points(p, 0);
            vm.draw_polyline(&pts);
        }
        0x0538 => {
            if let Some(polys) = read_wmf_polypolygon(p) {
                vm.draw_polypolygon(&polys);
            }
        }
        0x0F43 if p.len() >= 22 + 40 => {
            // META_STRETCHDIB
            let src_h = i32::from(read_le_i16(p, 6).unwrap_or(0));
            let src_w = i32::from(read_le_i16(p, 8).unwrap_or(0));
            let y_src = i32::from(read_le_i16(p, 10).unwrap_or(0));
            let x_src = i32::from(read_le_i16(p, 12).unwrap_or(0));
            let dest_h = f64::from(read_le_i16(p, 14).unwrap_or(0));
            let dest_w = f64::from(read_le_i16(p, 16).unwrap_or(0));
            let y_dst = f64::from(read_le_i16(p, 18).unwrap_or(0));
            let x_dst = f64::from(read_le_i16(p, 20).unwrap_or(0));
            vm.blit_dib(
                [x_dst, y_dst, dest_w, dest_h],
                [x_src, y_src, src_w, src_h],
                &p[22..],
                &p[22..],
            );
        }
        0x0B41 if p.len() >= 18 + 40 => {
            // META_DIBSTRETCHBLT
            let src_h = i32::from(read_le_i16(p, 6).unwrap_or(0));
            let src_w = i32::from(read_le_i16(p, 8).unwrap_or(0));
            let y_src = i32::from(read_le_i16(p, 10).unwrap_or(0));
            let x_src = i32::from(read_le_i16(p, 12).unwrap_or(0));
            let dest_h = f64::from(read_le_i16(p, 14).unwrap_or(0));
            let dest_w = f64::from(read_le_i16(p, 16).unwrap_or(0));
            let y_dst = f64::from(read_le_i16(p, 18).unwrap_or(0));
            let x_dst = f64::from(read_le_i16(p, 20).unwrap_or(0));
            vm.blit_dib(
                [x_dst, y_dst, dest_w, dest_h],
                [x_src, y_src, src_w, src_h],
                &p[22..],
                &p[22..],
            );
        }
        _ => {}
    }
}

fn read_wmf_points(p: &[u8], offset: usize) -> Vec<(f64, f64)> {
    let Some(count_u16) = read_le_u16(p, offset) else {
        return Vec::new();
    };
    let count = usize::from(count_u16).min(MAX_POLYGON_POINTS);
    let mut pts = Vec::with_capacity(count);
    let mut pos = offset + 2;
    for _ in 0..count {
        let (Some(x), Some(y)) = (read_le_i16(p, pos), read_le_i16(p, pos + 2)) else {
            break;
        };
        pts.push((f64::from(x), f64::from(y)));
        pos += 4;
    }
    pts
}

fn read_wmf_polypolygon(p: &[u8]) -> Option<Vec<Vec<(f64, f64)>>> {
    let num_polys = usize::from(read_le_u16(p, 0)?).min(MAX_POLYGON_POINTS);
    let mut pos = 2usize;
    let mut counts = Vec::with_capacity(num_polys);
    for _ in 0..num_polys {
        counts.push(usize::from(read_le_u16(p, pos)?).min(MAX_POLYGON_POINTS));
        pos += 2;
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

// ---------------- EMF Decoder ----------------

fn decode_emf(bytes: &[u8]) -> Result<RasterImageData, PaintError> {
    if bytes.len() < 88 {
        return Err(PaintError::InvalidRasterImage("truncated EMF header".to_owned()));
    }
    let hdr_size = usize::try_from(read_le_u32(bytes, 4).unwrap_or(0)).unwrap_or(0);
    if hdr_size < 88 || hdr_size > bytes.len() {
        return Err(PaintError::InvalidRasterImage("invalid EMF header size".to_owned()));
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
        ((bounds_l, bounds_t), (bounds_r - bounds_l, bounds_b - bounds_t))
    } else {
        ((0.0, 0.0), (f64::from(w_px), f64::from(h_px)))
    };

    let mut vm = MetafileVm::new(w_px, h_px, win_org, win_ext);
    let mut pos = hdr_size;
    for _ in 0..MAX_METAFILE_RECORDS {
        if pos + 8 > bytes.len() {
            return Err(PaintError::InvalidRasterImage("unexpected end of EMF records".to_owned()));
        }
        let rec_type = read_le_u32(bytes, pos).unwrap_or(0);
        let rec_size = usize::try_from(read_le_u32(bytes, pos + 4).unwrap_or(0)).unwrap_or(0);
        if rec_size < 8 || rec_size % 4 != 0 || pos.saturating_add(rec_size) > bytes.len() {
            return Err(PaintError::InvalidRasterImage("invalid EMF record bounds".to_owned()));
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

fn exec_emf_record(vm: &mut MetafileVm, rec_type: u32, rec: &[u8], p: &[u8]) {
    if !exec_emf_state_record(vm, rec_type, p) {
        exec_emf_draw_record(vm, rec_type, rec, p);
    }
}

fn exec_emf_state_record(vm: &mut MetafileVm, rec_type: u32, p: &[u8]) -> bool {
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
        25 if p.len() >= 4 => vm.dc.bk_color = colorref_to_rgba(read_le_u32(p, 0).unwrap_or(0)),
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
        37 if p.len() >= 4 => vm.select_object(read_le_u32(p, 0).unwrap_or(0)),
        40 if p.len() >= 4 => vm.delete_object(read_le_u32(p, 0).unwrap_or(0)),
        38 if p.len() >= 20 => {
            let h = read_le_u32(p, 0).unwrap_or(0);
            let style = read_le_u32(p, 4).unwrap_or(0);
            let width = f64::from(read_le_i32(p, 8).unwrap_or(1).max(0));
            let color = colorref_to_rgba(read_le_u32(p, 16).unwrap_or(0));
            vm.insert_at(h, GdiObject::Pen(PenStyle { style, width, color }));
        }
        95 if p.len() >= 48 => {
            let h = read_le_u32(p, 0).unwrap_or(0);
            let style = read_le_u32(p, 20).unwrap_or(0);
            let width = f64::from(read_le_u32(p, 24).unwrap_or(1));
            let color = colorref_to_rgba(read_le_u32(p, 32).unwrap_or(0));
            vm.insert_at(h, GdiObject::Pen(PenStyle { style, width, color }));
        }
        39 if p.len() >= 16 => {
            let h = read_le_u32(p, 0).unwrap_or(0);
            let style = read_le_u32(p, 4).unwrap_or(0);
            let color = colorref_to_rgba(read_le_u32(p, 8).unwrap_or(0));
            vm.insert_at(h, GdiObject::Brush(BrushStyle { style, color }));
        }
        _ => return false,
    }
    true
}

fn exec_emf_draw_record(vm: &mut MetafileVm, rec_type: u32, rec: &[u8], p: &[u8]) {
    match rec_type {
        27 if p.len() >= 8 => {
            vm.dc.cur_pos = (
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
        43 if p.len() >= 16 => {
            vm.draw_rect(
                f64::from(read_le_i32(p, 0).unwrap_or(0)),
                f64::from(read_le_i32(p, 4).unwrap_or(0)),
                f64::from(read_le_i32(p, 8).unwrap_or(0)),
                f64::from(read_le_i32(p, 12).unwrap_or(0)),
            );
        }
        42 if p.len() >= 16 => {
            vm.draw_ellipse(
                f64::from(read_le_i32(p, 0).unwrap_or(0)),
                f64::from(read_le_i32(p, 4).unwrap_or(0)),
                f64::from(read_le_i32(p, 8).unwrap_or(0)),
                f64::from(read_le_i32(p, 12).unwrap_or(0)),
            );
        }
        44 if p.len() >= 24 => {
            vm.draw_round_rect(
                f64::from(read_le_i32(p, 0).unwrap_or(0)),
                f64::from(read_le_i32(p, 4).unwrap_or(0)),
                f64::from(read_le_i32(p, 8).unwrap_or(0)),
                f64::from(read_le_i32(p, 12).unwrap_or(0)),
                f64::from(read_le_i32(p, 16).unwrap_or(0)),
                f64::from(read_le_i32(p, 20).unwrap_or(0)),
            );
        }
        3 => vm.draw_polygon(&read_emf_pts32(p, 16)),
        4 => vm.draw_polyline(&read_emf_pts32(p, 16)),
        86 => vm.draw_polygon(&read_emf_pts16(p, 16)),
        87 => vm.draw_polyline(&read_emf_pts16(p, 16)),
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
        81 if rec.len() >= 80 => exec_emf_stretch_dibits(vm, rec),
        _ => {}
    }
}

fn exec_emf_stretch_dibits(vm: &mut MetafileVm, rec: &[u8]) {
    let Some(x_dest) = read_le_i32(rec, 24).map(f64::from) else {
        return;
    };
    let Some(y_dest) = read_le_i32(rec, 28).map(f64::from) else {
        return;
    };
    let Some(x_src) = read_le_i32(rec, 32) else { return };
    let Some(y_src) = read_le_i32(rec, 36) else { return };
    let Some(cx_src) = read_le_i32(rec, 40) else { return };
    let Some(cy_src) = read_le_i32(rec, 44) else { return };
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
    vm.blit_dib([x_dest, y_dest, cx_dest, cy_dest], [x_src, y_src, cx_src, cy_src], bmi, bits);
}

fn read_emf_xform(p: &[u8]) -> Option<[f64; 6]> {
    Some([
        f64::from(read_le_f32(p, 0)?),
        f64::from(read_le_f32(p, 4)?),
        f64::from(read_le_f32(p, 8)?),
        f64::from(read_le_f32(p, 12)?),
        f64::from(read_le_f32(p, 16)?),
        f64::from(read_le_f32(p, 20)?),
    ])
}

fn mul_xform(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn read_emf_pts32(p: &[u8], off: usize) -> Vec<(f64, f64)> {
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

fn read_emf_pts16(p: &[u8], off: usize) -> Vec<(f64, f64)> {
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

fn read_emf_polypolygon(p: &[u8], i16_pts: bool) -> Option<Vec<Vec<(f64, f64)>>> {
    let num_polys = usize::try_from(read_le_u32(p, 16)?).ok()?.min(MAX_POLYGON_POINTS);
    let mut pos = 24usize;
    let mut counts = Vec::with_capacity(num_polys);
    for _ in 0..num_polys {
        counts.push(usize::try_from(read_le_u32(p, pos)?).ok()?.min(MAX_POLYGON_POINTS));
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

// ---------------- DIB Bitmap Decoder ----------------

struct DibImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn decode_dib_bitmap(bmi: &[u8], bits_container: &[u8]) -> Option<DibImage> {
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
    let total_px = usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)?;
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
            let px = decode_dib_pixel(row, x, bpp, &palette);
            let dst_off = (y * width as usize + x) * 4;
            rgba[dst_off..dst_off + 4].copy_from_slice(&px);
        }
    }
    Some(DibImage { width, height, rgba })
}

fn decode_dib_pixel(row: &[u8], x: usize, bpp: u16, palette: &[[u8; 4]]) -> [u8; 4] {
    match bpp {
        1 => {
            let b = row.get(x / 8).copied().unwrap_or(0);
            let idx = usize::from((b >> (7 - (x % 8))) & 1);
            palette.get(idx).copied().unwrap_or([0, 0, 0, 255])
        }
        4 => {
            let b = row.get(x / 2).copied().unwrap_or(0);
            let idx = usize::from(if x.is_multiple_of(2) { b >> 4 } else { b & 0x0F });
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
                if a == 0 { 255 } else { a },
            ]
        }
        _ => [0, 0, 0, 0],
    }
}

// ---------------- Software 2D Rasterizer ----------------

struct Canvas {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Canvas {
    fn new(width: u32, height: u32) -> Self {
        let len = (width as usize) * (height as usize) * 4;
        Self {
            width,
            height,
            rgba: vec![0_u8; len],
        }
    }

    fn blend_pixel(&mut self, x: i32, y: i32, src: [u8; 4]) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || src[3] == 0 {
            return;
        }
        let off = ((y as u32 * self.width + x as u32) * 4) as usize;
        if src[3] == 255 {
            self.rgba[off..off + 4].copy_from_slice(&src);
            return;
        }
        let sa = f32::from(src[3]) / 255.0;
        let da = f32::from(self.rgba[off + 3]) / 255.0;
        let out_a = sa + da * (1.0 - sa);
        if out_a <= 0.0 {
            return;
        }
        for c in 0..3 {
            let cs = f32::from(src[c]) * sa;
            let cd = f32::from(self.rgba[off + c]) * da * (1.0 - sa);
            self.rgba[off + c] = ((cs + cd) / out_a).round().clamp(0.0, 255.0) as u8;
        }
        self.rgba[off + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
    }

    fn fill_polypolygon(&mut self, polys: &[Vec<(f64, f64)>], nonzero: bool, color: [u8; 4]) {
        let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
        for poly in polys {
            for &(_, y) in poly {
                min_y = min_y.min(y);
                max_y = max_y.max(y);
            }
        }
        if !min_y.is_finite() || !max_y.is_finite() {
            return;
        }
        let y0 = (min_y.floor() as i32).max(0);
        let y1 = (max_y.ceil() as i32).min(self.height as i32 - 1);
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
            if nonzero {
                fill_scanline_winding(self, py, &crossings, color);
            } else {
                for pair in crossings.as_chunks::<2>().0 {
                    fill_span(self, py, pair[0].0, pair[1].0, color);
                }
            }
        }
    }

    fn stroke_polyline(
        &mut self,
        pts: &[(f64, f64)],
        closed: bool,
        width: f64,
        color: [u8; 4],
        dashed: bool,
    ) {
        if pts.len() < 2 {
            return;
        }
        let radius = (width * 0.5).max(0.5);
        let seg_count = if closed { pts.len() } else { pts.len() - 1 };
        let mut acc_len = 0.0_f64;
        for i in 0..seg_count {
            let p0 = pts[i];
            let p1 = pts[(i + 1) % pts.len()];
            self.stroke_segment(p0, p1, radius, color, dashed, &mut acc_len);
        }
    }

    fn stroke_segment(
        &mut self,
        p0: (f64, f64),
        p1: (f64, f64),
        radius: f64,
        color: [u8; 4],
        dashed: bool,
        acc_len: &mut f64,
    ) {
        let dx = p1.0 - p0.0;
        let dy = p1.1 - p0.1;
        let len2 = dx * dx + dy * dy;
        let seg_len = len2.sqrt();
        let pad = radius.ceil() as i32 + 1;
        let x0 = (p0.0.min(p1.0).floor() as i32 - pad).max(0);
        let x1 = (p0.0.max(p1.0).ceil() as i32 + pad).min(self.width as i32 - 1);
        let y0 = (p0.1.min(p1.1).floor() as i32 - pad).max(0);
        let y1 = (p0.1.max(p1.1).ceil() as i32 + pad).min(self.height as i32 - 1);
        let r2 = radius * radius;
        for py in y0..=y1 {
            let fy = f64::from(py) + 0.5;
            for px in x0..=x1 {
                let fx = f64::from(px) + 0.5;
                let t = if len2 > 1e-9 {
                    (((fx - p0.0) * dx + (fy - p0.1) * dy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if dashed && ((*acc_len + t * seg_len) % 8.0) > 4.5 {
                    continue;
                }
                let nx = p0.0 + t * dx - fx;
                let ny = p0.1 + t * dy - fy;
                if nx * nx + ny * ny <= r2 {
                    self.blend_pixel(px, py, color);
                }
            }
        }
        *acc_len += seg_len;
    }

    fn blit_scaled(&mut self, img: &DibImage, x0: f64, y0: f64, x1: f64, y1: f64, src: [i32; 4]) {
        let ix0 = (x0.min(x1).floor() as i32).max(0);
        let ix1 = (x0.max(x1).ceil() as i32).min(self.width as i32);
        let iy0 = (y0.min(y1).floor() as i32).max(0);
        let iy1 = (y0.max(y1).ceil() as i32).min(self.height as i32);
        let dw = (x1 - x0).abs().max(1.0);
        let dh = (y1 - y0).abs().max(1.0);
        let sw = if src[2] > 0 { f64::from(src[2]) } else { f64::from(img.width) };
        let sh = if src[3] > 0 { f64::from(src[3]) } else { f64::from(img.height) };
        let origin_x = x0.min(x1);
        let origin_y = y0.min(y1);
        for py in iy0..iy1 {
            let v = (f64::from(py) + 0.5 - origin_y) / dh;
            let sy = (f64::from(src[1]) + v * sh).floor() as i32;
            if sy < 0 || sy >= img.height as i32 {
                continue;
            }
            for px in ix0..ix1 {
                let u = (f64::from(px) + 0.5 - origin_x) / dw;
                let sx = (f64::from(src[0]) + u * sw).floor() as i32;
                if sx < 0 || sx >= img.width as i32 {
                    continue;
                }
                let off = ((sy as u32 * img.width + sx as u32) * 4) as usize;
                let c = [img.rgba[off], img.rgba[off + 1], img.rgba[off + 2], img.rgba[off + 3]];
                self.blend_pixel(px, py, c);
            }
        }
    }
}

fn collect_poly_crossings(poly: &[(f64, f64)], sy: f64, out: &mut Vec<(f64, i32)>) {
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

fn fill_scanline_winding(
    canvas: &mut Canvas,
    py: i32,
    crossings: &[(f64, i32)],
    color: [u8; 4],
) {
    let mut wind = 0_i32;
    let mut span_start = 0.0_f64;
    for &(x, dir) in crossings {
        let was_inside = wind != 0;
        wind += dir;
        if !was_inside && wind != 0 {
            span_start = x;
        } else if was_inside && wind == 0 {
            fill_span(canvas, py, span_start, x, color);
        }
    }
}

fn fill_span(canvas: &mut Canvas, py: i32, x0: f64, x1: f64, color: [u8; 4]) {
    let start = (x0.ceil() as i32).max(0);
    let end = (x1.floor() as i32).min(canvas.width as i32 - 1);
    for px in start..=end {
        canvas.blend_pixel(px, py, color);
    }
}

// ---------------- Primitive Byte Readers ----------------

fn read_le_u16(b: &[u8], o: usize) -> Option<u16> {
    let s = b.get(o..o + 2)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn read_le_i16(b: &[u8], o: usize) -> Option<i16> {
    let s = b.get(o..o + 2)?;
    Some(i16::from_le_bytes([s[0], s[1]]))
}

fn read_le_u32(b: &[u8], o: usize) -> Option<u32> {
    let s = b.get(o..o + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_le_i32(b: &[u8], o: usize) -> Option<i32> {
    let s = b.get(o..o + 4)?;
    Some(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_le_f32(b: &[u8], o: usize) -> Option<f32> {
    let s = b.get(o..o + 4)?;
    Some(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
