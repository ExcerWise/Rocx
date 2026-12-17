use rocx_contracts::EngineError;
use rocx_store::StoreError;

use super::VersioningError;

#[test]
fn from_engine_error_and_display_cover_all_variants() {
    let limit = VersioningError::from(EngineError::ResourceLimitExceeded("cap".to_owned()));
    assert!(matches!(limit, VersioningError::ResourceLimitExceeded(_)));
    let other = VersioningError::from(EngineError::InvalidIdentifier("bad".to_owned()));
    assert!(matches!(
        other,
        VersioningError::Store(StoreError::Contract(_))
    ));

    let errs = [
        VersioningError::InvalidDocKey("k".to_owned()),
        VersioningError::InvalidVersionId("v".to_owned()),
        VersioningError::InvalidLabel("l".to_owned()),
        VersioningError::LockHeld("d".to_owned()),
        VersioningError::VersionNotFound("missing".to_owned()),
        VersioningError::CorruptManifest("json".to_owned()),
        VersioningError::CorruptBlob("sha".to_owned()),
        VersioningError::QuotaExceeded("quota".to_owned()),
        VersioningError::PathUnsafe("sym".to_owned()),
        VersioningError::Io(std::io::Error::other("io")),
        limit,
        other,
    ];
    for e in errs {
        assert!(!e.to_string().is_empty());
    }
}
