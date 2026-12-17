use super::{
    MAX_PERSISTED_SETTINGS_BYTES, MAX_SETTINGS_JSON_BYTES, MAX_TILE_CACHE_BYTES,
    TABLET_TILE_CACHE_BYTES, TILE_PX,
};

#[test]
fn limits_invariants_hold() {
    assert_eq!(TABLET_TILE_CACHE_BYTES, 64 * 1024 * 1024);
    const { assert!(TABLET_TILE_CACHE_BYTES <= MAX_TILE_CACHE_BYTES) };
    assert_eq!(MAX_PERSISTED_SETTINGS_BYTES, MAX_SETTINGS_JSON_BYTES);
    const { assert!(TILE_PX > 0) };
}
