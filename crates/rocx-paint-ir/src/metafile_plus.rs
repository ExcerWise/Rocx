//! Bounded offline EMF+ (`EMR_COMMENT "EMF+"`) record stream decoder.

use std::sync::Arc;

use rocx_layout::MAX_IMAGE_BYTES;

use crate::images::decode_raster_image;
use crate::metafile::{
    BlitOptions, Canvas, TextDrawParams, argb_to_rgba, combine_clip_mask, compose_clip_masks,
    fill_hatch_pixel, mul_xform, rasterize_path_mask, read_le_f32, read_le_i16, read_le_i32,
    read_le_u16, read_le_u32, render_text_on_canvas, sample_elliptical_arc,
};

const MAX_EMFPLUS_OBJECTS: usize = 64;
const MAX_EMFPLUS_RECORDS: usize = 25_000;
const MAX_EMFPLUS_POINTS: usize = 16_384;
const MAX_EMFPLUS_SAVES: usize = 64;
const MAX_EMFPLUS_REGION_DEPTH: usize = 16;
const MAX_EMFPLUS_BITMAP_DIM_PX: u32 = 2048;
const MAX_EMFPLUS_BITMAP_PIXELS: usize = 4_194_304;
const MAX_EMFPLUS_TOTAL_BITMAP_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct EmfPlusBitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone)]
pub(crate) enum EmfPlusBrush {
    Solid([u8; 4]),
    Hatch {
        style: u32,
        fg: [u8; 4],
        bg: [u8; 4],
    },
    LinearGradient {
        rect: [f64; 4],
        wrap_mode: u32,
        stops: Vec<(f32, [u8; 4])>,
    },
    Texture(Arc<EmfPlusBitmap>),
}

#[derive(Clone)]
pub(crate) struct EmfPlusPen {
    pub brush: EmfPlusBrush,
    pub width: f64,
    pub dashed: bool,
}

#[derive(Clone)]
pub(crate) struct EmfPlusPath {
    pub subpaths: Vec<Vec<(f64, f64)>>,
    pub closed: Vec<bool>,
    pub nonzero: bool,
}

#[derive(Clone)]
pub(crate) enum EmfPlusRegionNode {
    Infinite,
    Empty,
    Rect([f64; 4]),
    Path(EmfPlusPath),
    Combine(u32, Box<EmfPlusRegionNode>, Box<EmfPlusRegionNode>),
}

#[derive(Clone)]
pub(crate) struct EmfPlusFont {
    pub em_size: f32,
    pub size_unit: u32,
    pub style_flags: i32,
    pub family: String,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct EmfPlusStringFormat {
    pub align: u32,
    pub line_align: u32,
}

#[derive(Clone)]
pub(crate) enum EmfPlusObject {
    Brush(EmfPlusBrush),
    Pen(EmfPlusPen),
    Path(EmfPlusPath),
    Region(EmfPlusRegionNode),
    Image(Arc<EmfPlusBitmap>),
    Font(EmfPlusFont),
    StringFormat(EmfPlusStringFormat),
}

struct PendingObject {
    obj_id: usize,
    obj_type: u8,
    total_size: usize,
    buf: Vec<u8>,
}

#[derive(Clone)]
struct EmfPlusSavedState {
    stack_id: u32,
    world: [f64; 6],
    page_unit: u32,
    page_scale: f32,
    clip_mask: Option<Vec<u8>>,
}

pub(crate) struct EmfPlusState {
    pub active: bool,
    pub dual_mode: bool,
    pub in_get_dc: bool,
    pub saw_drawing: bool,
    objects: [Option<EmfPlusObject>; MAX_EMFPLUS_OBJECTS],
    pending: Option<PendingObject>,
    world: [f64; 6],
    page_unit: u32,
    page_scale: f32,
    dpi: (f64, f64),
    bounds_org: (f64, f64),
    bounds_scale: (f64, f64),
    saved: Vec<EmfPlusSavedState>,
    clip_mask: Option<Vec<u8>>,
    records_seen: usize,
}

impl EmfPlusState {
    pub fn new(bounds_org: (f64, f64), bounds_ext: (f64, f64), canvas_w: u32, canvas_h: u32) -> Self {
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

    fn unit_scale(&self) -> f64 {
        let ps = if self.page_scale.is_finite() && self.page_scale > 0.0 {
            f64::from(self.page_scale)
        } else {
            1.0
        };
        let base = match self.page_unit {
            3 => self.dpi.0 / 72.0,     // Point
            4 => self.dpi.0,            // Inch
            5 => self.dpi.0 / 300.0,    // Document (1/300 in)
            6 => self.dpi.0 / 25.4,     // Millimeter
            _ => 1.0,                   // World / Display / Pixel
        };
        base * ps
    }

    fn map_point(&self, x: f64, y: f64) -> (f64, f64) {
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

    fn map_scale_len(&self, len: f64) -> f64 {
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

    fn exec_record(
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

    fn exec_object(&mut self, flags: u16, p: &[u8]) {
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

    fn install_object(&mut self, obj_id: usize, obj_type: u8, payload: &[u8]) {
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

    fn resolve_brush(&self, flags: u16, brush_id_or_color: u32) -> Option<EmfPlusBrush> {
        if (flags & 0x8000) != 0 {
            return Some(EmfPlusBrush::Solid(argb_to_rgba(brush_id_or_color)));
        }
        let idx = usize::try_from(brush_id_or_color & 0x3F).ok()?;
        match self.objects.get(idx)?.as_ref()? {
            EmfPlusObject::Brush(b) => Some(b.clone()),
            _ => None,
        }
    }

    fn resolve_pen(&self, id: u32) -> Option<EmfPlusPen> {
        let idx = usize::try_from(id & 0x3F).ok()?;
        match self.objects.get(idx)?.as_ref()? {
            EmfPlusObject::Pen(p) => Some(p.clone()),
            _ => None,
        }
    }

    fn resolve_path(&self, id: u32) -> Option<EmfPlusPath> {
        let idx = usize::try_from(id & 0x3F).ok()?;
        match self.objects.get(idx)?.as_ref()? {
            EmfPlusObject::Path(p) => Some(p.clone()),
            _ => None,
        }
    }

    fn fill_polys_with_brush(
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
                canvas.fill_polypolygon_shader(polys, nonzero, |x, y| fill_hatch_pixel(x, y, s, f, b, true));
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
                    let raw_t = ((f64::from(x) + 0.5 - p0.0) * dx + (f64::from(y) + 0.5 - p0.1) * dy) / len2;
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

    fn stroke_polys_with_pen(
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

    fn exec_draw(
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
                let mapped: Vec<(f64, f64)> = raw.into_iter().map(|(x, y)| self.map_point(x, y)).collect();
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
                let mapped: Vec<(f64, f64)> = raw.into_iter().map(|(x, y)| self.map_point(x, y)).collect();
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

    fn exec_draw_arc_pie(
        &self,
        rec_type: u16,
        flags: u16,
        p: &[u8],
        compressed: bool,
        canvas: &mut Canvas,
    ) {
        let (is_fill, start_off) = if rec_type == 0x4010 { (true, 4) } else { (false, 0) };
        let rect_size = if compressed { 8 } else { 16 };
        if p.len() < start_off + 8 + rect_size {
            return;
        }
        let start_deg = f64::from(read_le_f32(p, start_off).unwrap_or(0.0));
        let sweep_deg = f64::from(read_le_f32(p, start_off + 4).unwrap_or(0.0));
        let Some([x, y, w, h]) = read_rects(&p[start_off + 8..], 1, compressed).into_iter().next() else {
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
        let mut pts = sample_elliptical_arc([x, y, x + w, y + h], (sx, sy), (ex, ey), sweep_deg >= 0.0);
        if rec_type == 0x4010 || rec_type == 0x4011 {
            pts.push((cx, cy));
        }
        let mapped: Vec<(f64, f64)> = pts.into_iter().map(|(px, py)| self.map_point(px, py)).collect();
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

    fn exec_draw_image(&self, flags: u16, p: &[u8], compressed: bool, canvas: &mut Canvas) {
        let img_idx = usize::from(flags & 0x3F);
        let Some(EmfPlusObject::Image(bmp)) = self.objects.get(img_idx).and_then(|o| o.as_ref()) else {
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
            [src[0].round() as i32, src[1].round() as i32, src[2].round() as i32, src[3].round() as i32],
            BlitOptions::default(),
        );
    }

    fn exec_draw_image_points(&self, flags: u16, p: &[u8], compressed: bool, canvas: &mut Canvas) {
        let img_idx = usize::from(flags & 0x3F);
        let Some(EmfPlusObject::Image(bmp)) = self.objects.get(img_idx).and_then(|o| o.as_ref()) else {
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
            [src[0].round() as i32, src[1].round() as i32, src[2].round() as i32, src[3].round() as i32],
            BlitOptions::default(),
        );
    }

    fn exec_draw_string(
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

    fn exec_draw_driver_string(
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
            weight: if (font.style_flags & 1) != 0 { 700 } else { 400 },
            italic: (font.style_flags & 2) != 0,
            angle_deg: 0.0,
            text_align: 24, // TA_BASELINE
            color,
        };
        render_text_on_canvas(canvas, fonts, &text, &text_params);
    }

    fn font_px(&self, font: &EmfPlusFont) -> f32 {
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

    fn exec_state(&mut self, rec_type: u16, flags: u16, p: &[u8], canvas: &mut Canvas) {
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
                    let incoming = rasterize_path_mask(canvas.width, canvas.height, &polys, path.nonzero);
                    self.apply_clip_combine(mode, &incoming, canvas);
                }
            }
            0x4034 => {
                let mode = (flags >> 8) & 0x0F;
                let idx = usize::from(flags & 0x3F);
                if let Some(EmfPlusObject::Region(reg)) = self.objects.get(idx).and_then(|o| o.as_ref()) {
                    let incoming = self.rasterize_region(reg, canvas.width, canvas.height, 0);
                    self.apply_clip_combine(mode, &incoming, canvas);
                }
            }
            _ => {}
        }
    }

    fn exec_transform_record(&mut self, rec_type: u16, flags: u16, p: &[u8]) -> bool {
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

    fn apply_clip_combine(&mut self, emfplus_mode: u16, incoming: &[u8], canvas: &mut Canvas) {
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

    fn rasterize_region(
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

    fn sample_ellipse(&self, x: f64, y: f64, w: f64, h: f64) -> Vec<(f64, f64)> {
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

    fn map_path_polys(&self, path: &EmfPlusPath) -> Vec<Vec<(f64, f64)>> {
        path.subpaths
            .iter()
            .map(|sub| sub.iter().map(|&(x, y)| self.map_point(x, y)).collect())
            .collect()
    }
}

fn brush_primary_color(brush: &EmfPlusBrush) -> [u8; 4] {
    match brush {
        EmfPlusBrush::Solid(c) => *c,
        EmfPlusBrush::Hatch { fg, .. } => *fg,
        EmfPlusBrush::LinearGradient { stops, .. } => stops.first().map_or([0, 0, 0, 255], |s| s.1),
        EmfPlusBrush::Texture(_) => [0, 0, 0, 255],
    }
}

fn sample_gradient_stops(stops: &[(f32, [u8; 4])], raw_t: f64, wrap_mode: u32) -> [u8; 4] {
    if stops.is_empty() {
        return [0, 0, 0, 0];
    }
    let t = match wrap_mode {
        0..=3 => {
            // Tile or TileFlip
            let m = raw_t.rem_euclid(2.0);
            if wrap_mode != 0 && m > 1.0 {
                2.0 - m
            } else {
                raw_t.rem_euclid(1.0)
            }
        }
        _ => raw_t.clamp(0.0, 1.0),
    } as f32;
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for win in stops.windows(2) {
        let (t0, c0) = win[0];
        let (t1, c1) = win[1];
        if t <= t1 {
            let span = (t1 - t0).max(1e-6);
            let f = ((t - t0) / span).clamp(0.0, 1.0);
            let lerp = |a: u8, b: u8| -> u8 {
                (f32::from(a) + (f32::from(b) - f32::from(a)) * f)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            return [
                lerp(c0[0], c1[0]),
                lerp(c0[1], c1[1]),
                lerp(c0[2], c1[2]),
                lerp(c0[3], c1[3]),
            ];
        }
    }
    stops.last().map_or([0, 0, 0, 0], |s| s.1)
}

fn object_bitmap_bytes(obj: &EmfPlusObject) -> usize {
    match obj {
        EmfPlusObject::Image(bmp)
        | EmfPlusObject::Brush(EmfPlusBrush::Texture(bmp))
        | EmfPlusObject::Pen(EmfPlusPen {
            brush: EmfPlusBrush::Texture(bmp),
            ..
        }) => bmp.rgba.len(),
        _ => 0,
    }
}

fn parse_emfplus_object(obj_type: u8, p: &[u8], remaining_bitmap_budget: usize) -> Option<EmfPlusObject> {
    match obj_type {
        1 => parse_emfplus_brush(p, remaining_bitmap_budget).map(|(b, _)| EmfPlusObject::Brush(b)),
        2 => parse_emfplus_pen(p, remaining_bitmap_budget).map(EmfPlusObject::Pen),
        3 => parse_emfplus_path(p).map(EmfPlusObject::Path),
        4 => parse_emfplus_region(p).map(EmfPlusObject::Region),
        5 => parse_emfplus_image(p, remaining_bitmap_budget).map(|b| EmfPlusObject::Image(Arc::new(b))),
        6 => parse_emfplus_font(p).map(EmfPlusObject::Font),
        7 => parse_emfplus_string_format(p).map(EmfPlusObject::StringFormat),
        _ => None,
    }
}

fn parse_emfplus_brush(p: &[u8], remaining_bitmap_budget: usize) -> Option<(EmfPlusBrush, usize)> {
    if p.len() < 8 {
        return None;
    }
    let btype = read_le_u32(p, 4)?;
    match btype {
        0 => {
            let c = argb_to_rgba(read_le_u32(p, 8)?);
            Some((EmfPlusBrush::Solid(c), 12))
        }
        1 => {
            let style = read_le_u32(p, 8)?;
            let fg = argb_to_rgba(read_le_u32(p, 12)?);
            let bg = argb_to_rgba(read_le_u32(p, 16)?);
            Some((EmfPlusBrush::Hatch { style, fg, bg }, 20))
        }
        2 if p.len() >= 20 => {
            let flags = read_le_u32(p, 8)?;
            let mut off = 16;
            if (flags & 0x02) != 0 {
                off += 24;
            }
            let bmp = parse_emfplus_image(p.get(off..)?, remaining_bitmap_budget)?;
            Some((EmfPlusBrush::Texture(Arc::new(bmp)), p.len()))
        }
        4 if p.len() >= 48 => {
            let bflags = read_le_u32(p, 8)?;
            let wrap_mode = read_le_u32(p, 12)?;
            let x = f64::from(read_le_f32(p, 16)?);
            let y = f64::from(read_le_f32(p, 20)?);
            let w = f64::from(read_le_f32(p, 24)?);
            let h = f64::from(read_le_f32(p, 28)?);
            if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
                return None;
            }
            let start_c = argb_to_rgba(read_le_u32(p, 32)?);
            let end_c = argb_to_rgba(read_le_u32(p, 36)?);
            let mut off = 48usize;
            if (bflags & 0x02) != 0 {
                off += 24;
            }
            let mut stops = Vec::new();
            if (bflags & 0x04) != 0
                && let Some(cnt) = read_le_u32(p, off)
            {
                let count = usize::try_from(cnt).unwrap_or(0).min(64);
                off += 4;
                if p.len() >= off + count * 8 {
                    for i in 0..count {
                        let t = read_le_f32(p, off + i * 4).unwrap_or(0.0).clamp(0.0, 1.0);
                        let c = argb_to_rgba(read_le_u32(p, off + count * 4 + i * 4).unwrap_or(0));
                        stops.push((t, c));
                    }
                    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                }
            }
            if stops.is_empty() {
                stops = vec![(0.0, start_c), (1.0, end_c)];
            }
            Some((
                EmfPlusBrush::LinearGradient {
                    rect: [x, y, w, h],
                    wrap_mode,
                    stops,
                },
                p.len(),
            ))
        }
        _ => None,
    }
}

fn parse_emfplus_pen(p: &[u8], remaining_bitmap_budget: usize) -> Option<EmfPlusPen> {
    if p.len() < 20 {
        return None;
    }
    let pen_flags = read_le_u32(p, 8)?;
    let width = f64::from(read_le_f32(p, 16)?).abs().max(1.0);
    let mut off = 20usize;
    if (pen_flags & 0x0001) != 0 {
        off += 24;
    }
    for flag in [0x0002, 0x0004, 0x0008, 0x0010] {
        if (pen_flags & flag) != 0 {
            off += 4;
        }
    }
    let mut dashed = false;
    if (pen_flags & 0x0020) != 0 {
        let style = read_le_u32(p, off).unwrap_or(0);
        dashed = matches!(style, 1..=5);
        off += 4;
    }
    if (pen_flags & 0x0040) != 0 {
        off += 4;
    }
    if (pen_flags & 0x0080) != 0 {
        off += 4;
    }
    if (pen_flags & 0x0100) != 0 {
        let count = usize::try_from(read_le_u32(p, off)?).ok()?.min(64);
        off += 4 + count * 4;
    }
    if (pen_flags & 0x0200) != 0 {
        off += 4;
    }
    if (pen_flags & 0x0400) != 0 {
        let count = usize::try_from(read_le_u32(p, off)?).ok()?.min(64);
        off += 4 + count * 4;
    }
    for flag in [0x0800, 0x1000] {
        if (pen_flags & flag) != 0 {
            let sz = usize::try_from(read_le_u32(p, off)?).ok()?.min(4096);
            off += 4 + sz;
        }
    }
    let (brush, _) = parse_emfplus_brush(p.get(off..)?, remaining_bitmap_budget)?;
    Some(EmfPlusPen {
        brush,
        width,
        dashed,
    })
}

fn parse_emfplus_path(p: &[u8]) -> Option<EmfPlusPath> {
    if p.len() < 12 {
        return None;
    }
    let count = usize::try_from(read_le_u32(p, 4)?).ok()?.min(MAX_EMFPLUS_POINTS);
    let pflags = read_le_u32(p, 8)?;
    let compressed = (pflags & 0x4000) != 0;
    let pt_bytes = if compressed { 4 } else { 8 };
    let pts_off = 12usize;
    let types_off = pts_off.checked_add(count.checked_mul(pt_bytes)?)?;
    if p.len() < types_off + count {
        return None;
    }
    let pts = read_points(&p[pts_off..types_off], count, compressed);
    let types = &p[types_off..types_off + count];
    if pts.len() < count {
        return None;
    }
    let mut subpaths: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut closed: Vec<bool> = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    let mut i = 0usize;
    while i < count {
        let tb = types[i];
        let kind = tb & 0x07;
        let close = (tb & 0x80) != 0;
        if kind == 0 {
            if !cur.is_empty() {
                subpaths.push(std::mem::take(&mut cur));
                closed.push(false);
            }
            cur.push(pts[i]);
        } else if kind == 3 && i + 2 < count {
            let p0 = cur.last().copied().unwrap_or(pts[i]);
            let (c1, c2, p3) = (pts[i], pts[i + 1], pts[i + 2]);
            for s in 1..=8 {
                let t = f64::from(s) / 8.0;
                let u = 1.0 - t;
                let x = u * u * u * p0.0
                    + 3.0 * u * u * t * c1.0
                    + 3.0 * u * t * t * c2.0
                    + t * t * t * p3.0;
                let y = u * u * u * p0.1
                    + 3.0 * u * u * t * c1.1
                    + 3.0 * u * t * t * c2.1
                    + t * t * t * p3.1;
                cur.push((x, y));
            }
            let end_close = (types[i + 2] & 0x80) != 0;
            if end_close {
                subpaths.push(std::mem::take(&mut cur));
                closed.push(true);
            }
            i += 3;
            continue;
        } else {
            cur.push(pts[i]);
        }
        if close && !cur.is_empty() {
            subpaths.push(std::mem::take(&mut cur));
            closed.push(true);
        }
        i += 1;
    }
    if !cur.is_empty() {
        subpaths.push(cur);
        closed.push(false);
    }
    Some(EmfPlusPath {
        subpaths,
        closed,
        nonzero: (pflags & 0x0001) == 0,
    })
}

fn parse_emfplus_region(p: &[u8]) -> Option<EmfPlusRegionNode> {
    if p.len() < 8 {
        return None;
    }
    let mut off = 8usize;
    parse_region_node(p, &mut off, 0)
}

fn parse_region_node(p: &[u8], off: &mut usize, depth: usize) -> Option<EmfPlusRegionNode> {
    if depth >= MAX_EMFPLUS_REGION_DEPTH {
        return None;
    }
    let node_type = read_le_u32(p, *off)?;
    *off += 4;
    match node_type {
        0x1000_0000 => {
            let [x, y, w, h] = read_rects(p.get(*off..)?, 1, false).into_iter().next()?;
            *off += 16;
            Some(EmfPlusRegionNode::Rect([x, y, w, h]))
        }
        0x1000_0001 => {
            let data_sz = usize::try_from(read_le_u32(p, *off)?).ok()?;
            *off += 4;
            let slice = p.get(*off..(*off).checked_add(data_sz)?)?;
            *off += data_sz;
            Some(EmfPlusRegionNode::Path(parse_emfplus_path(slice)?))
        }
        0x1000_0002 => Some(EmfPlusRegionNode::Empty),
        0x1000_0003 => Some(EmfPlusRegionNode::Infinite),
        0..=4 => {
            let left = parse_region_node(p, off, depth + 1)?;
            let right = parse_region_node(p, off, depth + 1)?;
            Some(EmfPlusRegionNode::Combine(
                node_type,
                Box::new(left),
                Box::new(right),
            ))
        }
        _ => None,
    }
}

fn emfplus_dims_within_budget(width: u32, height: u32, remaining_bitmap_budget: usize) -> Option<usize> {
    if width == 0
        || height == 0
        || width > MAX_EMFPLUS_BITMAP_DIM_PX
        || height > MAX_EMFPLUS_BITMAP_DIM_PX
    {
        return None;
    }
    let pixels = (width as usize).checked_mul(height as usize)?;
    if pixels > MAX_EMFPLUS_BITMAP_PIXELS {
        return None;
    }
    let rgba_bytes = pixels.checked_mul(4)?;
    if rgba_bytes > remaining_bitmap_budget {
        return None;
    }
    Some(pixels)
}

fn parse_emfplus_image(p: &[u8], remaining_bitmap_budget: usize) -> Option<EmfPlusBitmap> {
    if p.len() < 28 {
        return None;
    }
    let img_type = read_le_u32(p, 4)?;
    if img_type != 1 {
        return None;
    }
    let width = read_le_u32(p, 8)?;
    let height = read_le_u32(p, 12)?;
    let stride = usize::try_from(read_le_i32(p, 16)?.max(0)).ok()?;
    let pix_fmt = read_le_u32(p, 20)?;
    let data_type = read_le_u32(p, 24)?;
    let payload = &p[28..];
    if data_type == 1 {
        if let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(payload)).with_guessed_format()
            && let Ok((pw, ph)) = reader.into_dimensions()
        {
            emfplus_dims_within_budget(pw, ph, remaining_bitmap_budget)?;
        }
        let decoded = decode_raster_image(payload).ok()?;
        emfplus_dims_within_budget(decoded.width_px, decoded.height_px, remaining_bitmap_budget)?;
        if decoded.rgba8.len() > remaining_bitmap_budget {
            return None;
        }
        return Some(EmfPlusBitmap {
            width: decoded.width_px,
            height: decoded.height_px,
            rgba: decoded.rgba8.to_vec(),
        });
    }
    let total = emfplus_dims_within_budget(width, height, remaining_bitmap_budget)?;
    let bpp_bytes = match pix_fmt & 0xFF00 {
        0x2200 | 0x2600 | 0x0E00 => 4usize,
        0x2100 => 3usize,
        _ => return None,
    };
    let row_bytes = (width as usize).checked_mul(bpp_bytes)?;
    if stride < row_bytes {
        return None;
    }
    let mut rgba = vec![0_u8; total * 4];
    for y in 0..height as usize {
        let row_start = y.checked_mul(stride)?;
        let row = payload.get(row_start..row_start + row_bytes)?;
        for x in 0..width as usize {
            let dst = (y * width as usize + x) * 4;
            let src = x * bpp_bytes;
            if bpp_bytes == 4 {
                rgba[dst] = row[src + 2];
                rgba[dst + 1] = row[src + 1];
                rgba[dst + 2] = row[src];
                rgba[dst + 3] = row[src + 3];
            } else {
                rgba[dst] = row[src + 2];
                rgba[dst + 1] = row[src + 1];
                rgba[dst + 2] = row[src];
                rgba[dst + 3] = 255;
            }
        }
    }
    Some(EmfPlusBitmap {
        width,
        height,
        rgba,
    })
}

fn parse_emfplus_font(p: &[u8]) -> Option<EmfPlusFont> {
    if p.len() < 24 {
        return None;
    }
    let em_size = read_le_f32(p, 4)?;
    if !em_size.is_finite() || em_size <= 0.0 {
        return None;
    }
    let size_unit = read_le_u32(p, 8)?;
    let style_flags = read_le_i32(p, 12)?;
    let len = usize::try_from(read_le_u32(p, 20)?).ok()?.min(128);
    let family = read_utf16le_slice(&p[24..], len);
    Some(EmfPlusFont {
        em_size,
        size_unit,
        style_flags,
        family,
    })
}

fn parse_emfplus_string_format(p: &[u8]) -> Option<EmfPlusStringFormat> {
    if p.len() < 20 {
        return None;
    }
    Some(EmfPlusStringFormat {
        align: read_le_u32(p, 12)?,
        line_align: read_le_u32(p, 16)?,
    })
}

fn read_xform_24(p: &[u8]) -> Option<[f64; 6]> {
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

fn read_rects(p: &[u8], count: usize, compressed: bool) -> Vec<[f64; 4]> {
    let mut out = Vec::with_capacity(count);
    let stride = if compressed { 8 } else { 16 };
    for i in 0..count {
        let off = i * stride;
        if off + stride > p.len() {
            break;
        }
        if compressed {
            let x = f64::from(read_le_i16(p, off).unwrap_or(0));
            let y = f64::from(read_le_i16(p, off + 2).unwrap_or(0));
            let w = f64::from(read_le_i16(p, off + 4).unwrap_or(0));
            let h = f64::from(read_le_i16(p, off + 6).unwrap_or(0));
            out.push([x, y, w, h]);
        } else {
            let x = f64::from(read_le_f32(p, off).unwrap_or(0.0));
            let y = f64::from(read_le_f32(p, off + 4).unwrap_or(0.0));
            let w = f64::from(read_le_f32(p, off + 8).unwrap_or(0.0));
            let h = f64::from(read_le_f32(p, off + 12).unwrap_or(0.0));
            if x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() {
                out.push([x, y, w, h]);
            }
        }
    }
    out
}

fn read_points(p: &[u8], count: usize, compressed: bool) -> Vec<(f64, f64)> {
    let mut out = Vec::with_capacity(count);
    let stride = if compressed { 4 } else { 8 };
    for i in 0..count {
        let off = i * stride;
        if off + stride > p.len() {
            break;
        }
        if compressed {
            let x = f64::from(read_le_i16(p, off).unwrap_or(0));
            let y = f64::from(read_le_i16(p, off + 2).unwrap_or(0));
            out.push((x, y));
        } else {
            let x = f64::from(read_le_f32(p, off).unwrap_or(0.0));
            let y = f64::from(read_le_f32(p, off + 4).unwrap_or(0.0));
            if x.is_finite() && y.is_finite() {
                out.push((x, y));
            }
        }
    }
    out
}

fn read_utf16le_slice(bytes: &[u8], char_count: usize) -> String {
    let avail = (bytes.len() / 2).min(char_count);
    let mut units = Vec::with_capacity(avail);
    for i in 0..avail {
        let u = read_le_u16(bytes, i * 2).unwrap_or(0);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    String::from_utf16_lossy(&units)
}
