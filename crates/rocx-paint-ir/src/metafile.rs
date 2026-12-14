//! Bounded offline WMF, EMF, and EMF+ metafile rasterizer for embedded OLE/picture previews.

use std::sync::Arc;

use rocx_fonts::{
    DiscoveryMode, FontFallbackSpec, FontRegistry, ShapingOptions, segment_paragraph_runs,
    shape_run,
};

use crate::images::compute_raster_id;
use crate::metafile_plus::EmfPlusState;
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
const EMFPLUS_COMMENT_ID: u32 = 0x2B46_4D45; // "EMF+" in little-endian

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

#[derive(Clone, PartialEq)]
enum BrushKind {
    Solid([u8; 4]),
    Null,
    Hatched { style: u32, color: [u8; 4] },
    Pattern(Arc<DibImage>),
}

#[derive(Clone, PartialEq)]
struct BrushStyle {
    kind: BrushKind,
}

impl Default for BrushStyle {
    fn default() -> Self {
        Self {
            kind: BrushKind::Solid([255, 255, 255, 255]),
        }
    }
}

#[derive(Clone, PartialEq)]
struct GdiFontStyle {
    height_logical: f64,
    escapement_tenths: i32,
    weight: u16,
    italic: bool,
    family: String,
}

impl Default for GdiFontStyle {
    fn default() -> Self {
        Self {
            height_logical: 16.0,
            escapement_tenths: 0,
            weight: 400,
            italic: false,
            family: "Arial".to_owned(),
        }
    }
}

#[derive(Clone)]
enum GdiObject {
    Pen(PenStyle),
    Brush(BrushStyle),
    Font(GdiFontStyle),
    Other,
}

#[derive(Clone)]
struct DcState {
    win_org: (f64, f64),
    win_ext: (f64, f64),
    vp_org: (f64, f64),
    vp_ext: (f64, f64),
    world: [f64; 6],
    cur_pos: (f64, f64),
    pen: PenStyle,
    brush: BrushStyle,
    font: GdiFontStyle,
    poly_winding: bool,
    bk_color: [u8; 4],
    bk_opaque: bool,
    text_color: [u8; 4],
    text_align: u32,
    clip_mask: Option<Vec<u8>>,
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
            font: GdiFontStyle::default(),
            poly_winding: false,
            bk_color: [255, 255, 255, 255],
            bk_opaque: true,
            text_color: [0, 0, 0, 255],
            text_align: 0,
            clip_mask: None,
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
    in_path: bool,
    active_path: Vec<(Vec<(f64, f64)>, bool)>,
    current_subpath: Vec<(f64, f64)>,
    fonts: Option<FontRegistry>,
    emf_bounds: ([f64; 2], [f64; 2]),
    emf_plus: Option<EmfPlusState>,
}

impl MetafileVm {
    fn new(width: u32, height: u32, win_org: (f64, f64), win_ext: (f64, f64)) -> Self {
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

    fn suppress_gdi_for_emfplus(&self) -> bool {
        self.emf_plus
            .as_ref()
            .is_some_and(|ep| ep.active && !ep.in_get_dc && ep.saw_drawing)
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
                0 => self.dc.brush = BrushStyle { kind: BrushKind::Solid([255, 255, 255, 255]) },
                1 => self.dc.brush = BrushStyle { kind: BrushKind::Solid([192, 192, 192, 255]) },
                2 => self.dc.brush = BrushStyle { kind: BrushKind::Solid([128, 128, 128, 255]) },
                3 => self.dc.brush = BrushStyle { kind: BrushKind::Solid([64, 64, 64, 255]) },
                4 => self.dc.brush = BrushStyle { kind: BrushKind::Solid([0, 0, 0, 255]) },
                5 => self.dc.brush = BrushStyle { kind: BrushKind::Null },
                6 => self.dc.pen = PenStyle { style: 0, width: 1.0, color: [255, 255, 255, 255] },
                7 => self.dc.pen = PenStyle { style: 0, width: 1.0, color: [0, 0, 0, 255] },
                8 => self.dc.pen = PenStyle { style: 5, width: 0.0, color: [0, 0, 0, 0] },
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
        self.canvas.set_clip_mask(self.dc.clip_mask.as_deref());
    }

    fn begin_path(&mut self) {
        self.in_path = true;
        self.active_path.clear();
        self.current_subpath.clear();
    }

    fn end_path(&mut self) {
        self.flush_current_subpath(false);
        self.in_path = false;
    }

    fn abort_path(&mut self) {
        self.in_path = false;
        self.active_path.clear();
        self.current_subpath.clear();
    }

    fn close_figure(&mut self) {
        if self.in_path {
            self.flush_current_subpath(true);
        }
    }

    fn flush_current_subpath(&mut self, closed: bool) {
        if !self.current_subpath.is_empty() {
            let pts = std::mem::take(&mut self.current_subpath);
            self.active_path.push((pts, closed));
        }
    }

    fn append_path_poly(&mut self, pts: Vec<(f64, f64)>, closed: bool) {
        if pts.is_empty() {
            return;
        }
        self.flush_current_subpath(false);
        self.active_path.push((pts, closed));
    }

    fn stroke_active_path(&mut self) {
        if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            for (pts, closed) in &self.active_path {
                self.canvas.stroke_polyline(pts, *closed, width, stroke, dashed);
            }
        }
    }

    fn fill_active_path(&mut self) {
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

    fn select_clip_path(&mut self, mode: u32) {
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

    fn clip_rect(&mut self, l: f64, t: f64, r: f64, b: f64, mode: u32) {
        let poly = vec![
            self.dc.map_point(l, t),
            self.dc.map_point(r, t),
            self.dc.map_point(r, b),
            self.dc.map_point(l, b),
        ];
        let incoming = rasterize_path_mask(self.canvas.width, self.canvas.height, &[poly], true);
        self.apply_clip_mask(incoming, mode);
    }

    fn apply_clip_mask(&mut self, incoming: Vec<u8>, mode: u32) {
        let next = combine_clip_mask(self.dc.clip_mask.as_deref(), &incoming, mode);
        self.dc.clip_mask = Some(next);
        self.canvas.set_clip_mask(self.dc.clip_mask.as_deref());
    }

    fn fill_polys_with_brush(&mut self, polys: &[Vec<(f64, f64)>]) {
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

    fn move_to(&mut self, x: f64, y: f64) {
        self.dc.cur_pos = (x, y);
        if self.in_path {
            self.flush_current_subpath(false);
            self.current_subpath.push(self.dc.map_point(x, y));
        }
    }

    fn draw_line_to(&mut self, x: f64, y: f64) {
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
            self.canvas.stroke_polyline(&[p0, p1], false, width, stroke, dashed);
        }
    }

    fn draw_rect(&mut self, l: f64, t: f64, r: f64, b: f64) {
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
        if self.in_path {
            self.append_path_poly(pts, true);
        } else {
            self.fill_and_stroke(&pts, true);
        }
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
        if self.in_path {
            self.append_path_poly(pts, true);
        } else {
            self.fill_and_stroke(&pts, true);
        }
    }

    fn draw_arc_kind(&mut self, box_pts: [f64; 4], arc_pts: [f64; 4], kind: ArcKind) {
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
                    self.canvas.stroke_polyline(&mapped, false, width, stroke, dashed);
                }
            }
            ArcKind::Chord | ArcKind::Pie => {
                self.fill_and_stroke(&mapped, true);
            }
        }
    }

    fn draw_polybezier(&mut self, raw_pts: &[(f64, f64)], from_cur_pos: bool) {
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
            self.canvas.stroke_polyline(&sampled, false, width, stroke, dashed);
        }
    }

    fn draw_polygon(&mut self, raw_pts: &[(f64, f64)]) {
        if raw_pts.len() < 2 || raw_pts.len() > MAX_POLYGON_POINTS {
            return;
        }
        let pts: Vec<(f64, f64)> = raw_pts.iter().map(|&(x, y)| self.dc.map_point(x, y)).collect();
        if self.in_path {
            self.append_path_poly(pts, true);
        } else {
            self.fill_and_stroke(&pts, true);
        }
    }

    fn draw_polypolygon(&mut self, polygons: &[Vec<(f64, f64)>]) {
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
                self.canvas.stroke_polyline(poly, true, width, stroke, dashed);
            }
        }
    }

    fn draw_polyline(&mut self, raw_pts: &[(f64, f64)], from_cur_pos: bool) {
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
            self.canvas.stroke_polyline(&pts, false, width, stroke, dashed);
        }
    }

    fn fill_and_stroke(&mut self, pts: &[(f64, f64)], closed: bool) {
        if closed {
            self.fill_polys_with_brush(&[pts.to_vec()]);
        }
        if let Some((stroke, width, dashed)) = self.dc.active_pen() {
            self.canvas.stroke_polyline(pts, closed, width, stroke, dashed);
        }
    }

    fn draw_text_record(&mut self, pos: (f64, f64), text: &str, options: u32, rect: Option<[f64; 4]>) {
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
            self.canvas.fill_polypolygon(&[poly], true, self.dc.bk_color);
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

    fn blit_dib(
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArcKind {
    Arc,
    Chord,
    Pie,
}

fn colorref_to_rgba(cref: u32) -> [u8; 4] {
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
        0 => my == 4,                       // HS_HORIZONTAL
        1 => mx == 4,                       // HS_VERTICAL
        2 => mx == (7 - my),                // HS_FDIAGONAL
        3 => mx == my,                      // HS_BDIAGONAL
        4 => mx == 4 || my == 4,            // HS_CROSS
        5 => mx == my || mx == (7 - my),    // HS_DIAGCROSS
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

pub(crate) struct TextDrawParams<'a> {
    pub(crate) anchor: (f64, f64),
    pub(crate) family: &'a str,
    pub(crate) font_px: f32,
    pub(crate) weight: u16,
    pub(crate) italic: bool,
    pub(crate) angle_deg: f64,
    pub(crate) text_align: u32,
    pub(crate) color: [u8; 4],
}

#[derive(Clone, Copy, Default)]
pub(crate) struct BlitOptions {
    pub(crate) alpha_override: Option<u8>,
    pub(crate) colorkey_rgb: Option<[u8; 3]>,
}

fn emit_text_glyphs(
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
        24 => 0.0,       // TA_BASELINE
        8 => -max_desc,  // TA_BOTTOM
        _ => max_asc,    // TA_TOP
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
                if let Some(bez) = registry.glyph_outline(span.font_key, g.glyph_id, params.font_px) {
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

fn flatten_bez_to_polys(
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
    let e = ext.unwrap_or((f64::from(DEFAULT_METAFILE_W_PX), f64::from(DEFAULT_METAFILE_H_PX)));
    let px = scale_dims_bounded(e.0.abs(), e.1.abs());
    (org, e, px)
}

fn exec_wmf_record(vm: &mut MetafileVm, func: u16, p: &[u8]) {
    if !exec_wmf_state_record(vm, func, p) {
        exec_wmf_draw_record(vm, func, p);
    }
}

fn exec_wmf_state_record(vm: &mut MetafileVm, func: u16, p: &[u8]) -> bool {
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
        0x0209 if p.len() >= 4 => vm.dc.text_color = colorref_to_rgba(read_le_u32(p, 0).unwrap_or(0)),
        0x012E if p.len() >= 2 => vm.dc.text_align = u32::from(read_le_u16(p, 0).unwrap_or(0)),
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
            let hatch = u32::from(read_le_u16(p, 6).unwrap_or(0));
            let kind = match style {
                1 => BrushKind::Null,
                2 => BrushKind::Hatched { style: hatch, color },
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
            let end = face_raw.iter().position(|&b| b == 0).unwrap_or(face_raw.len());
            let family = String::from_utf8_lossy(&face_raw[..end]).trim().to_owned();
            vm.alloc_first_free(GdiObject::Font(GdiFontStyle {
                height_logical: h,
                escapement_tenths: esc,
                weight,
                italic,
                family: if family.is_empty() { "Arial".to_owned() } else { family },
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

fn exec_wmf_draw_record(vm: &mut MetafileVm, func: u16, p: &[u8]) {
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

fn exec_wmf_dib_stretch(vm: &mut MetafileVm, p: &[u8], dib_off: usize) {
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

fn exec_emf_state_record(vm: &mut MetafileVm, rec_type: u32, rec: &[u8], p: &[u8]) -> bool {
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

fn exec_emf_object_record(vm: &mut MetafileVm, rec_type: u32, rec: &[u8], p: &[u8]) -> bool {
    match rec_type {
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
            let hatch = read_le_u32(p, 12).unwrap_or(0);
            let kind = match style {
                1 => BrushKind::Null,
                2 => BrushKind::Hatched { style: hatch, color },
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
            let weight = u16::try_from(read_le_i32(p, 20).unwrap_or(400).clamp(100, 900)).unwrap_or(400);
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
                    family: if family.is_empty() { "Arial".to_owned() } else { family },
                }),
            );
        }
        _ => return false,
    }
    true
}

fn exec_emf_ext_select_clip_rgn(vm: &mut MetafileVm, rec: &[u8]) {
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

fn exec_emf_draw_record(vm: &mut MetafileVm, rec_type: u32, rec: &[u8], p: &[u8]) {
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

fn exec_emf_ext_text_out(vm: &mut MetafileVm, rec: &[u8], wide: bool) {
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
    let byte_len = if wide { n_chars.saturating_mul(2) } else { n_chars };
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

fn decode_ansi_bytes(bytes: &[u8]) -> String {
    bytes
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| char::from(b))
        .collect()
}

fn exec_emf_stretch_dibits(vm: &mut MetafileVm, rec: &[u8]) {
    let Some(x_dest) = read_le_i32(rec, 24).map(f64::from) else { return };
    let Some(y_dest) = read_le_i32(rec, 28).map(f64::from) else { return };
    let Some(x_src) = read_le_i32(rec, 32) else { return };
    let Some(y_src) = read_le_i32(rec, 36) else { return };
    let Some(cx_src) = read_le_i32(rec, 40) else { return };
    let Some(cy_src) = read_le_i32(rec, 44) else { return };
    let Some(off_bmi) = read_le_u32(rec, 48).and_then(|v| usize::try_from(v).ok()) else { return };
    let Some(cb_bmi) = read_le_u32(rec, 52).and_then(|v| usize::try_from(v).ok()) else { return };
    let Some(off_bits) = read_le_u32(rec, 56).and_then(|v| usize::try_from(v).ok()) else { return };
    let Some(cb_bits) = read_le_u32(rec, 60).and_then(|v| usize::try_from(v).ok()) else { return };
    let Some(cx_dest) = read_le_i32(rec, 72).map(f64::from) else { return };
    let Some(cy_dest) = read_le_i32(rec, 76).map(f64::from) else { return };
    let Some(bmi) = rec.get(off_bmi..off_bmi.saturating_add(cb_bmi)) else { return };
    let Some(bits) = rec.get(off_bits..off_bits.saturating_add(cb_bits)) else { return };
    vm.blit_dib(
        [x_dest, y_dest, cx_dest, cy_dest],
        [x_src, y_src, cx_src, cy_src],
        bmi,
        bits,
        None,
        None,
    );
}

fn exec_emf_blend_or_trans_blt(vm: &mut MetafileVm, rec: &[u8], is_alpha_blend: bool) {
    let Some(x_dest) = read_le_i32(rec, 24).map(f64::from) else { return };
    let Some(y_dest) = read_le_i32(rec, 28).map(f64::from) else { return };
    let Some(cx_dest) = read_le_i32(rec, 32).map(f64::from) else { return };
    let Some(cy_dest) = read_le_i32(rec, 36).map(f64::from) else { return };
    let blend_or_key = read_le_u32(rec, 40).unwrap_or(0);
    let Some(x_src) = read_le_i32(rec, 44) else { return };
    let Some(y_src) = read_le_i32(rec, 48) else { return };
    let Some(off_bmi) = read_le_u32(rec, 84).and_then(|v| usize::try_from(v).ok()) else { return };
    let Some(cb_bmi) = read_le_u32(rec, 88).and_then(|v| usize::try_from(v).ok()) else { return };
    let Some(off_bits) = read_le_u32(rec, 92).and_then(|v| usize::try_from(v).ok()) else { return };
    let Some(cb_bits) = read_le_u32(rec, 96).and_then(|v| usize::try_from(v).ok()) else { return };
    let Some(cx_src) = read_le_i32(rec, 100) else { return };
    let Some(cy_src) = read_le_i32(rec, 104) else { return };
    let Some(bmi) = rec.get(off_bmi..off_bmi.saturating_add(cb_bmi)) else { return };
    let Some(bits) = rec.get(off_bits..off_bits.saturating_add(cb_bits)) else { return };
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
                    px[0] = ((u16::from(px[0]) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
                    px[1] = ((u16::from(px[1]) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
                    px[2] = ((u16::from(px[2]) * 255 + u16::from(a) / 2) / u16::from(a)).min(255) as u8;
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

fn read_emf_xform(p: &[u8]) -> Option<[f64; 6]> {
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

#[derive(Clone, PartialEq)]
struct DibImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn decode_dib_bitmap(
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
            let px = decode_dib_pixel(row, x, bpp, &palette, preserve_zero_alpha);
            let dst_off = (y * width as usize + x) * 4;
            rgba[dst_off..dst_off + 4].copy_from_slice(&px);
        }
    }
    Some(DibImage { width, height, rgba })
}

fn decode_dib_pixel(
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
                if !preserve_zero_alpha && a == 0 { 255 } else { a },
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
                mark_mask_span(&mut mask[row_off..row_off + width as usize], pair[0].0, pair[1].0);
            }
        }
    }
    mask
}

fn mark_mask_span(row: &mut [u8], x0: f64, x1: f64) {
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

pub(crate) struct Canvas {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
    clip_mask: Option<Vec<u8>>,
}

impl Canvas {
    pub(crate) fn new(width: u32, height: u32) -> Self {
        let len = (width as usize) * (height as usize) * 4;
        Self {
            width,
            height,
            rgba: vec![0_u8; len],
            clip_mask: None,
        }
    }

    pub(crate) fn set_clip_mask(&mut self, mask: Option<&[u8]>) {
        self.clip_mask = mask.map(ToOwned::to_owned);
    }

    fn blend_pixel(&mut self, x: i32, y: i32, src: [u8; 4]) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 || src[3] == 0 {
            return;
        }
        let pix_idx = (y as u32 * self.width + x as u32) as usize;
        if let Some(ref mask) = self.clip_mask
            && mask.get(pix_idx).copied().unwrap_or(0) == 0
        {
            return;
        }
        let off = pix_idx * 4;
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

    pub(crate) fn fill_polypolygon(
        &mut self,
        polys: &[Vec<(f64, f64)>],
        nonzero: bool,
        color: [u8; 4],
    ) {
        self.fill_polypolygon_shader(polys, nonzero, |_, _| color);
    }

    pub(crate) fn fill_polypolygon_shader(
        &mut self,
        polys: &[Vec<(f64, f64)>],
        nonzero: bool,
        shader: impl Fn(i32, i32) -> [u8; 4],
    ) {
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
                fill_scanline_winding(self, py, &crossings, &shader);
            } else {
                for pair in crossings.as_chunks::<2>().0 {
                    fill_span_shader(self, py, pair[0].0, pair[1].0, &shader);
                }
            }
        }
    }

    pub(crate) fn stroke_polyline(
        &mut self,
        pts: &[(f64, f64)],
        closed: bool,
        width: f64,
        color: [u8; 4],
        dashed: bool,
    ) {
        if pts.len() < 2 || color[3] == 0 {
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

    pub(crate) fn blit_rgba_scaled(
        &mut self,
        src_rgba: &[u8],
        src_dims: (u32, u32),
        dst_rect: [f64; 4],
        src_rect: [i32; 4],
        opts: BlitOptions,
    ) {
        let (src_w, src_h) = src_dims;
        if src_w == 0 || src_h == 0 || src_rgba.len() < (src_w as usize) * (src_h as usize) * 4 {
            return;
        }
        let x0 = dst_rect[0];
        let y0 = dst_rect[1];
        let x1 = dst_rect[0] + dst_rect[2];
        let y1 = dst_rect[1] + dst_rect[3];
        let ix0 = (x0.min(x1).floor() as i32).max(0);
        let ix1 = (x0.max(x1).ceil() as i32).min(self.width as i32);
        let iy0 = (y0.min(y1).floor() as i32).max(0);
        let iy1 = (y0.max(y1).ceil() as i32).min(self.height as i32);
        let dw = (x1 - x0).abs().max(1.0);
        let dh = (y1 - y0).abs().max(1.0);
        let sw = if src_rect[2] > 0 { f64::from(src_rect[2]) } else { f64::from(src_w) };
        let sh = if src_rect[3] > 0 { f64::from(src_rect[3]) } else { f64::from(src_h) };
        let origin_x = x0.min(x1);
        let origin_y = y0.min(y1);
        for py in iy0..iy1 {
            let v = (f64::from(py) + 0.5 - origin_y) / dh;
            let sy = (f64::from(src_rect[1]) + v * sh).floor() as i32;
            if sy < 0 || sy >= src_h as i32 {
                continue;
            }
            for px in ix0..ix1 {
                let u = (f64::from(px) + 0.5 - origin_x) / dw;
                let sx = (f64::from(src_rect[0]) + u * sw).floor() as i32;
                if sx < 0 || sx >= src_w as i32 {
                    continue;
                }
                let off = ((sy as u32 * src_w + sx as u32) * 4) as usize;
                let mut c = [
                    src_rgba[off],
                    src_rgba[off + 1],
                    src_rgba[off + 2],
                    src_rgba[off + 3],
                ];
                if let Some(key) = opts.colorkey_rgb
                    && c[0] == key[0]
                    && c[1] == key[1]
                    && c[2] == key[2]
                {
                    continue;
                }
                if let Some(ov) = opts.alpha_override {
                    c[3] = ov;
                }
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

fn fill_span_shader(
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
