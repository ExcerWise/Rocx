#![forbid(unsafe_code)]

use rocx_fonts::{DiscoveryMode, FontData, FontKey, FontRegistry, FontResolveQuery, FontWeight};

#[test]
fn face_data_returns_shared_bytes_and_face_index_for_bundled_face() {
    let registry = FontRegistry::new(DiscoveryMode::BundledOnly);
    let resolved = registry
        .resolve(&FontResolveQuery {
            family: "Calibri",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("bundled Calibri twin");

    let (data, face_index) = registry.face_data(resolved.key).expect("face data");

    assert_eq!(face_index, 0);
    assert!(matches!(data, FontData::Static(_)));
    assert_eq!(
        FontKey::from_font_bytes(data.as_ref(), face_index),
        resolved.key
    );

    let len = data.as_ref().len();
    assert_eq!(format!("{data:?}"), format!("FontData({len} bytes)"));

    let shared = data.clone().into_shared_bytes();
    assert_eq!((*shared).as_ref(), data.as_ref());
}

#[test]
fn face_data_returns_owned_bytes_for_registered_face_and_none_for_unknown_key() {
    let mut registry = FontRegistry::new(DiscoveryMode::BundledOnly);
    let mut distinct = include_bytes!("../assets/Selawik-Regular.ttf").to_vec();
    let head_checksum_offset = sfnt_head_checksum_offset(&distinct);
    distinct[head_checksum_offset..head_checksum_offset + 4]
        .copy_from_slice(&0xDEAD_BEEFu32.to_be_bytes());

    let key = registry
        .register_font_bytes(Some("Custom Face"), distinct.clone(), 0)
        .expect("register owned face");
    let (data, face_index) = registry.face_data(key).expect("owned face data");

    assert_eq!(face_index, 0);
    assert!(matches!(data, FontData::Owned(_)));
    assert_eq!(data.as_ref(), distinct.as_slice());

    let (again, _) = registry.face_data(key).expect("owned face data again");
    let (FontData::Owned(first), FontData::Owned(second)) = (&data, &again) else {
        panic!("expected owned font data");
    };
    assert!(
        std::sync::Arc::ptr_eq(first, second),
        "face_data shares the registered allocation instead of copying"
    );

    assert_eq!((*data.into_shared_bytes()).as_ref(), distinct.as_slice());
    assert!(registry.face_data(FontKey(0)).is_none());
}

fn sfnt_head_checksum_offset(font_bytes: &[u8]) -> usize {
    let num_tables = u16::from_be_bytes([font_bytes[4], font_bytes[5]]) as usize;

    for idx in 0..num_tables {
        let record = 12 + idx * 16;

        if &font_bytes[record..record + 4] == b"head" {
            let table_offset = u32::from_be_bytes([
                font_bytes[record + 8],
                font_bytes[record + 9],
                font_bytes[record + 10],
                font_bytes[record + 11],
            ]) as usize;

            return table_offset + 8;
        }
    }

    panic!("Selawik-Regular.ttf must contain a head table");
}
