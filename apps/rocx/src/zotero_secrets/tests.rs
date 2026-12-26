use super::*;

#[test]
fn zotero_api_key_round_trip_overwrite_and_clear() {
    let dir = tempfile::tempdir().expect("tempdir");
    assert!(!has_zotero_api_key(dir.path()));
    assert!(load_zotero_api_key(dir.path()).is_none());

    save_zotero_api_key(dir.path(), "  zotero-secret-123  ").expect("save key");
    assert!(has_zotero_api_key(dir.path()));
    let loaded = load_zotero_api_key(dir.path()).expect("load key");
    assert_eq!(loaded.as_str(), "zotero-secret-123");

    // Overwrite atomically
    save_zotero_api_key(dir.path(), "updated-secret-456").expect("overwrite key");
    assert_eq!(
        load_zotero_api_key(dir.path()).unwrap().as_str(),
        "updated-secret-456"
    );

    // Reject control characters and oversized keys
    assert!(save_zotero_api_key(dir.path(), "bad\nkey").is_err());
    assert!(save_zotero_api_key(dir.path(), &"a".repeat(MAX_ZOTERO_API_KEY_BYTES + 1)).is_err());

    // Saving whitespace clears key
    save_zotero_api_key(dir.path(), "   ").expect("clear via empty");
    assert!(!has_zotero_api_key(dir.path()));
    clear_zotero_api_key(dir.path()).expect("idempotent clear");
}
