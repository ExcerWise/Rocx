use super::{DibImage, MAX_METAFILE_DIM_PX, read_le_i32, read_le_u16, read_le_u32};

pub(in super::super) fn decode_dib_bitmap(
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
    if !matches!(bpp, 1 | 4 | 8 | 24 | 32) {
        return None;
    }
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
    let pal_bytes = pal_entries.checked_mul(4)?;
    let pal_off = header_size;
    let mut palette = Vec::with_capacity(pal_entries);
    for i in 0..pal_entries {
        let off = pal_off.checked_add(i * 4)?;
        let end = off.checked_add(4)?;
        let Some(entry) = bmi.get(off..end) else {
            break;
        };
        palette.push([entry[2], entry[1], entry[0], 255]);
    }
    let bits = if std::ptr::eq(bmi.as_ptr(), bits_container.as_ptr()) {
        let bits_off = header_size.checked_add(pal_bytes)?;
        bmi.get(bits_off..)?
    } else {
        bits_container
    };

    let width_usize = usize::try_from(width).ok()?;
    let height_usize = usize::try_from(height).ok()?;
    let row_stride = width_usize
        .checked_mul(usize::from(bpp))?
        .div_ceil(32)
        .checked_mul(4)?;
    let needed_bits = height_usize.checked_mul(row_stride)?;
    if bits.len() < needed_bits {
        return None;
    }
    let total_px = width_usize.checked_mul(height_usize)?;
    let total_rgba_bytes = total_px.checked_mul(4)?;
    let mut rgba = vec![0_u8; total_rgba_bytes];
    for y in 0..height_usize {
        let src_row_idx = if top_down { y } else { (height_usize - 1) - y };
        let row_start = src_row_idx.checked_mul(row_stride)?;
        let row_end = row_start.checked_add(row_stride)?;
        let row = bits.get(row_start..row_end)?;
        for x in 0..width_usize {
            let px = decode_dib_pixel(row, x, bpp, &palette, preserve_zero_alpha);
            let dst_off = (y * width_usize + x) * 4;
            rgba[dst_off..dst_off + 4].copy_from_slice(&px);
        }
    }
    Some(DibImage {
        width,
        height,
        rgba,
    })
}

pub(in super::super) fn decode_dib_pixel(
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
