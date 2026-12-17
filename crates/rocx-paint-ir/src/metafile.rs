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
const EMFPLUS_COMMENT_ID: u32 = 0x2B46_4D45;
mod text_record;

mod wmf;
pub(crate) use self::wmf::{
    argb_to_rgba, decode_metafile_to_raster, fill_hatch_pixel, is_emf_signature, is_wmf_signature,
    render_text_on_canvas, sample_elliptical_arc,
};
use self::wmf::{colorref_to_rgba, nonzero_ext, scale_dims_bounded};

mod emf;
use self::emf::{
    collect_poly_crossings, decode_ansi_bytes, decode_dib_bitmap, decode_emf,
    fill_scanline_winding, fill_span_shader,
};
pub(crate) use self::emf::{
    combine_clip_mask, compose_clip_masks, mul_xform, rasterize_path_mask, read_le_f32,
    read_le_i16, read_le_i32, read_le_u16, read_le_u32,
};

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArcKind {
    Arc,
    Chord,
    Pie,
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

// ---------------- DIB Bitmap Decoder ----------------

#[derive(Clone, PartialEq)]
struct DibImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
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
        let sw = if src_rect[2] > 0 {
            f64::from(src_rect[2])
        } else {
            f64::from(src_w)
        };
        let sh = if src_rect[3] > 0 {
            f64::from(src_rect[3])
        } else {
            f64::from(src_h)
        };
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
