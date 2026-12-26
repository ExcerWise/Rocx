use super::{
    Arc, EmfPlusBitmap, EmfPlusBrush, EmfPlusFont, EmfPlusObject, EmfPlusPath, EmfPlusPen,
    EmfPlusRegionNode, EmfPlusStringFormat, MAX_EMFPLUS_BITMAP_DIM_PX, MAX_EMFPLUS_BITMAP_PIXELS,
    MAX_EMFPLUS_POINTS, MAX_EMFPLUS_REGION_DEPTH, argb_to_rgba, decode_raster_image, read_le_f32,
    read_le_i16, read_le_i32, read_le_u16, read_le_u32,
};

pub(super) fn brush_primary_color(brush: &EmfPlusBrush) -> [u8; 4] {
    match brush {
        EmfPlusBrush::Solid(c) => *c,
        EmfPlusBrush::Hatch { fg, .. } => *fg,
        EmfPlusBrush::LinearGradient { stops, .. } => stops.first().map_or([0, 0, 0, 255], |s| s.1),
        EmfPlusBrush::Texture(_) => [0, 0, 0, 255],
    }
}

pub(super) fn sample_gradient_stops(
    stops: &[(f32, [u8; 4])],
    raw_t: f64,
    wrap_mode: u32,
) -> [u8; 4] {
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

pub(super) fn object_bitmap_bytes(obj: &EmfPlusObject) -> usize {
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

pub(super) fn parse_emfplus_object(
    obj_type: u8,
    p: &[u8],
    remaining_bitmap_budget: usize,
) -> Option<EmfPlusObject> {
    match obj_type {
        1 => parse_emfplus_brush(p, remaining_bitmap_budget).map(|(b, _)| EmfPlusObject::Brush(b)),
        2 => parse_emfplus_pen(p, remaining_bitmap_budget).map(EmfPlusObject::Pen),
        3 => parse_emfplus_path(p).map(EmfPlusObject::Path),
        4 => parse_emfplus_region(p).map(EmfPlusObject::Region),
        5 => parse_emfplus_image(p, remaining_bitmap_budget)
            .map(|b| EmfPlusObject::Image(Arc::new(b))),
        6 => parse_emfplus_font(p).map(EmfPlusObject::Font),
        7 => parse_emfplus_string_format(p).map(EmfPlusObject::StringFormat),
        _ => None,
    }
}

pub(super) fn parse_emfplus_brush(
    p: &[u8],
    remaining_bitmap_budget: usize,
) -> Option<(EmfPlusBrush, usize)> {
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

pub(super) fn parse_emfplus_pen(p: &[u8], remaining_bitmap_budget: usize) -> Option<EmfPlusPen> {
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

pub(super) fn parse_emfplus_path(p: &[u8]) -> Option<EmfPlusPath> {
    if p.len() < 12 {
        return None;
    }
    let count = usize::try_from(read_le_u32(p, 4)?)
        .ok()?
        .min(MAX_EMFPLUS_POINTS);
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

pub(super) fn parse_emfplus_region(p: &[u8]) -> Option<EmfPlusRegionNode> {
    if p.len() < 8 {
        return None;
    }
    let mut off = 8usize;
    parse_region_node(p, &mut off, 0)
}

pub(super) fn parse_region_node(
    p: &[u8],
    off: &mut usize,
    depth: usize,
) -> Option<EmfPlusRegionNode> {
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

pub(super) fn emfplus_dims_within_budget(
    width: u32,
    height: u32,
    remaining_bitmap_budget: usize,
) -> Option<usize> {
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

pub(super) fn parse_emfplus_image(
    p: &[u8],
    remaining_bitmap_budget: usize,
) -> Option<EmfPlusBitmap> {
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
        if let Ok(reader) =
            image::ImageReader::new(std::io::Cursor::new(payload)).with_guessed_format()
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
    let height_usize = height as usize;
    let needed_payload = height_usize
        .checked_sub(1)?
        .checked_mul(stride)?
        .checked_add(row_bytes)?;
    if payload.len() < needed_payload {
        return None;
    }
    let mut rgba = vec![0_u8; total * 4];
    for y in 0..height_usize {
        let row_start = y.checked_mul(stride)?;
        let row_end = row_start.checked_add(row_bytes)?;
        let row = payload.get(row_start..row_end)?;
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

pub(super) fn parse_emfplus_font(p: &[u8]) -> Option<EmfPlusFont> {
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

pub(super) fn parse_emfplus_string_format(p: &[u8]) -> Option<EmfPlusStringFormat> {
    if p.len() < 20 {
        return None;
    }
    Some(EmfPlusStringFormat {
        align: read_le_u32(p, 12)?,
        line_align: read_le_u32(p, 16)?,
    })
}

pub(super) fn read_xform_24(p: &[u8]) -> Option<[f64; 6]> {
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

pub(super) fn read_rects(p: &[u8], count: usize, compressed: bool) -> Vec<[f64; 4]> {
    let stride = if compressed { 8 } else { 16 };
    let actual_count = count.min(p.len() / stride);
    let mut out = Vec::with_capacity(actual_count);
    for i in 0..actual_count {
        let off = i * stride;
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

pub(super) fn read_points(p: &[u8], count: usize, compressed: bool) -> Vec<(f64, f64)> {
    let stride = if compressed { 4 } else { 8 };
    let actual_count = count.min(p.len() / stride);
    let mut out = Vec::with_capacity(actual_count);
    for i in 0..actual_count {
        let off = i * stride;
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

pub(super) fn read_utf16le_slice(bytes: &[u8], char_count: usize) -> String {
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
