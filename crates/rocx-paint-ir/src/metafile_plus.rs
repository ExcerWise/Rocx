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

mod exec_draw;

mod emfplus;
use self::emfplus::{
    brush_primary_color, object_bitmap_bytes, parse_emfplus_object, read_points, read_rects,
    read_utf16le_slice, read_xform_24, sample_gradient_stops,
};
