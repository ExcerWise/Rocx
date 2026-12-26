use rocx_render::RgbaTile;

use super::{checked_bitmap_byte_len, copy_rgba_tile_into_slice};

#[test]
fn checked_bitmap_byte_len_rejects_overflow_and_exceeding_isize_max() {
    assert_eq!(checked_bitmap_byte_len(64, 32), Ok(2048));
    assert_eq!(checked_bitmap_byte_len(0, 32), Ok(0));
    assert_eq!(
        checked_bitmap_byte_len(isize::MAX as usize, 1),
        Ok(isize::MAX as usize)
    );
    assert!(checked_bitmap_byte_len((isize::MAX as usize) + 1, 1).is_err());
    assert!(checked_bitmap_byte_len(usize::MAX, 2).is_err());
}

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
