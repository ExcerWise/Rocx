//! Direct CPU RGBA8 tile blitting into Android `Bitmap` pixel buffers (`libjnigraphics`).

use rocx_render::RgbaTile;

/// Copies `tile` row-major straight RGBA8 pixels into `dst` honoring `dst_stride` and bounds.
pub fn copy_rgba_tile_into_slice(
    tile: &RgbaTile,
    dst: &mut [u8],
    dst_stride: usize,
    dst_width: u32,
    dst_height: u32,
) -> Result<(), String> {
    if tile.width_px == 0 || tile.height_px == 0 {
        return Err(format!(
            "invalid source tile dimensions {}x{}",
            tile.width_px, tile.height_px
        ));
    }
    if dst_width == 0 || dst_height == 0 {
        return Err(format!(
            "invalid destination bitmap dimensions {dst_width}x{dst_height}"
        ));
    }
    if tile.width_px > dst_width || tile.height_px > dst_height {
        return Err(format!(
            "tile {}x{} exceeds bitmap bounds {dst_width}x{dst_height}",
            tile.width_px, tile.height_px
        ));
    }

    let row_bytes = (tile.width_px as usize)
        .checked_mul(4)
        .ok_or_else(|| "tile row byte size overflow".to_owned())?;
    let expected_src_len = row_bytes
        .checked_mul(tile.height_px as usize)
        .ok_or_else(|| "tile byte size overflow".to_owned())?;
    if tile.pixels.len() != expected_src_len {
        return Err(format!(
            "tile pixel length {} does not match expected {expected_src_len}",
            tile.pixels.len()
        ));
    }

    let min_dst_row_bytes = (dst_width as usize)
        .checked_mul(4)
        .ok_or_else(|| "destination row byte size overflow".to_owned())?;
    if dst_stride < min_dst_row_bytes {
        return Err(format!(
            "destination stride {dst_stride} is smaller than minimum row bytes {min_dst_row_bytes}"
        ));
    }

    let required_dst_len = dst_stride
        .checked_mul(dst_height as usize)
        .ok_or_else(|| "destination buffer size overflow".to_owned())?;
    if dst.len() < required_dst_len {
        return Err(format!(
            "destination buffer length {} is smaller than required {required_dst_len}",
            dst.len()
        ));
    }

    for row in 0..(tile.height_px as usize) {
        let src_start = row * row_bytes;
        let dst_start = row * dst_stride;
        dst[dst_start..dst_start + row_bytes]
            .copy_from_slice(&tile.pixels[src_start..src_start + row_bytes]);
    }
    Ok(())
}

#[cfg(target_os = "android")]
mod android_jni {
    use std::ffi::c_void;

    use jni::EnvUnowned;
    use jni::errors::ThrowRuntimeExAndDefault;
    use jni::jni_str;
    use jni::objects::{JByteArray, JClass, JObject};
    use jni::strings::JNIString;
    use jni::sys::{JNI_FALSE, JNI_TRUE, JNIEnv, jboolean, jint, jobject};
    use rocx_render::RgbaTile;

    use super::copy_rgba_tile_into_slice;

    const ANDROID_BITMAP_RESULT_SUCCESS: i32 = 0;
    const ANDROID_BITMAP_FORMAT_RGBA_8888: i32 = 1;

    #[repr(C)]
    #[derive(Debug, Clone, Copy, Default)]
    struct AndroidBitmapInfo {
        width: u32,
        height: u32,
        stride: u32,
        format: i32,
        flags: u32,
    }

    #[allow(unsafe_code)]
    #[link(name = "jnigraphics")]
    unsafe extern "C" {
        fn AndroidBitmap_getInfo(
            env: *mut JNIEnv,
            jbitmap: jobject,
            info: *mut AndroidBitmapInfo,
        ) -> i32;
        fn AndroidBitmap_lockPixels(
            env: *mut JNIEnv,
            jbitmap: jobject,
            addr_ptr: *mut *mut c_void,
        ) -> i32;
        fn AndroidBitmap_unlockPixels(env: *mut JNIEnv, jbitmap: jobject) -> i32;
    }

    struct LockedBitmapGuard {
        env: *mut JNIEnv,
        bitmap: jobject,
        locked: bool,
    }

    #[allow(unsafe_code)]
    impl Drop for LockedBitmapGuard {
        fn drop(&mut self) {
            if self.locked {
                // SAFETY: `self.env` and `self.bitmap` remain valid for the duration of the JNI call
                // and `AndroidBitmap_lockPixels` succeeded before setting `self.locked = true`.
                unsafe {
                    let _ = AndroidBitmap_unlockPixels(self.env, self.bitmap);
                }
            }
        }
    }

    #[allow(unsafe_code)]
    fn blit_to_android_bitmap(
        env: *mut JNIEnv,
        bitmap_raw: jobject,
        tile: &RgbaTile,
    ) -> Result<(), String> {
        if bitmap_raw.is_null() {
            return Err("destination android.graphics.Bitmap is null".to_owned());
        }

        let mut info = AndroidBitmapInfo::default();
        // SAFETY: `env` and `bitmap_raw` are valid JNI arguments for this call and `info` is valid stack storage.
        let info_rc = unsafe { AndroidBitmap_getInfo(env, bitmap_raw, &raw mut info) };
        if info_rc != ANDROID_BITMAP_RESULT_SUCCESS {
            return Err(format!("AndroidBitmap_getInfo failed with code {info_rc}"));
        }
        if info.format != ANDROID_BITMAP_FORMAT_RGBA_8888 {
            return Err(format!(
                "unsupported AndroidBitmap format {} (expected RGBA_8888={ANDROID_BITMAP_FORMAT_RGBA_8888})",
                info.format
            ));
        }

        let stride = info.stride as usize;
        let dst_len = stride
            .checked_mul(info.height as usize)
            .ok_or_else(|| "destination bitmap byte length overflow".to_owned())?;

        let mut addr: *mut c_void = std::ptr::null_mut();
        // SAFETY: `addr` receives the locked pixel buffer pointer owned by AndroidBitmap until unlockPixels.
        let lock_rc = unsafe { AndroidBitmap_lockPixels(env, bitmap_raw, &raw mut addr) };
        if lock_rc != ANDROID_BITMAP_RESULT_SUCCESS || addr.is_null() {
            return Err(format!("AndroidBitmap_lockPixels failed with code {lock_rc}"));
        }
        let _guard = LockedBitmapGuard {
            env,
            bitmap: bitmap_raw,
            locked: true,
        };

        // SAFETY: `AndroidBitmap_lockPixels` succeeded, `addr` is non-null, and Android guarantees
        // `info.stride * info.height` writable bytes while pixels are locked.
        let dst = unsafe { std::slice::from_raw_parts_mut(addr.cast::<u8>(), dst_len) };
        copy_rgba_tile_into_slice(tile, dst, stride, info.width, info.height)
    }

    /// Blits straight RGBA8 tile bytes directly into a locked `android.graphics.Bitmap` (`ARGB_8888`).
    #[allow(unsafe_code)]
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_rocx_canvas_NativeTileBlitter_nativeBlitRgbaToBitmap<
        'local,
    >(
        mut unowned_env: EnvUnowned<'local>,
        _class: JClass<'local>,
        bitmap: JObject<'local>,
        rgba_pixels: JByteArray<'local>,
        width_px: jint,
        height_px: jint,
    ) -> jboolean {
        unowned_env
            .with_env(|env| -> Result<jboolean, jni::errors::Error> {
                let Ok(w) = u32::try_from(width_px) else {
                    let _ = env.throw_new(
                        jni_str!("java/lang/IllegalArgumentException"),
                        jni_str!("negative tile width"),
                    );
                    return Ok(JNI_FALSE);
                };
                let Ok(h) = u32::try_from(height_px) else {
                    let _ = env.throw_new(
                        jni_str!("java/lang/IllegalArgumentException"),
                        jni_str!("negative tile height"),
                    );
                    return Ok(JNI_FALSE);
                };
                let pixels = env.convert_byte_array(&rgba_pixels)?;
                let tile = RgbaTile {
                    width_px: w,
                    height_px: h,
                    pixels,
                };
                let raw_env = env.get_raw();
                let raw_bitmap = bitmap.as_raw();
                if let Err(msg) = blit_to_android_bitmap(raw_env, raw_bitmap, &tile) {
                    let _ = env.throw_new(
                        jni_str!("java/lang/IllegalArgumentException"),
                        JNIString::from(msg),
                    );
                    return Ok(JNI_FALSE);
                }
                Ok(JNI_TRUE)
            })
            .resolve::<ThrowRuntimeExAndDefault>()
    }
}

#[cfg(test)]
mod tests {
    use rocx_render::RgbaTile;

    use super::copy_rgba_tile_into_slice;

    #[test]
    fn copies_rgba_rows_with_stride_padding() {
        let tile = RgbaTile {
            width_px: 2,
            height_px: 2,
            pixels: vec![
                1, 2, 3, 255, 4, 5, 6, 255, // row 0
                7, 8, 9, 255, 10, 11, 12, 255, // row 1
            ],
        };
        let mut dst = vec![0xEEu8; 12 * 3];
        copy_rgba_tile_into_slice(&tile, &mut dst, 12, 3, 3).expect("blit succeeds");

        assert_eq!(&dst[0..8], &[1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(&dst[8..12], &[0xEE, 0xEE, 0xEE, 0xEE]);
        assert_eq!(&dst[12..20], &[7, 8, 9, 255, 10, 11, 12, 255]);
        assert_eq!(&dst[24..36], &[0xEE; 12]);
    }

    #[test]
    fn rejects_invalid_dimensions_stride_and_buffer_lengths() {
        let zero = RgbaTile {
            width_px: 0,
            height_px: 1,
            pixels: vec![],
        };
        let mut dst = vec![0u8; 16];
        assert!(copy_rgba_tile_into_slice(&zero, &mut dst, 4, 1, 1).is_err());

        let valid = RgbaTile {
            width_px: 2,
            height_px: 2,
            pixels: vec![1; 16],
        };
        assert!(copy_rgba_tile_into_slice(&valid, &mut dst, 8, 1, 2).is_err());
        assert!(copy_rgba_tile_into_slice(&valid, &mut dst, 4, 2, 2).is_err());
        assert!(copy_rgba_tile_into_slice(&valid, &mut dst[..8], 8, 2, 2).is_err());

        let bad_len = RgbaTile {
            width_px: 2,
            height_px: 2,
            pixels: vec![1; 12],
        };
        assert!(copy_rgba_tile_into_slice(&bad_len, &mut dst, 8, 2, 2).is_err());
    }
}
