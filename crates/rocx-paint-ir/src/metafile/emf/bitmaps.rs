use super::{
    BlitOptions, MetafileVm, colorref_to_rgba, decode_dib_bitmap, read_le_i32, read_le_u32,
};

pub(in super::super) fn exec_emf_stretch_dibits(vm: &mut MetafileVm, rec: &[u8]) {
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

pub(in super::super) fn exec_emf_blend_or_trans_blt(
    vm: &mut MetafileVm,
    rec: &[u8],
    is_alpha_blend: bool,
) {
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
