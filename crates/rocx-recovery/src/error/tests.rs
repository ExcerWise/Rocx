use rocx_contracts::EngineError;
use rocx_store::StoreError;

use super::RecoveryError;

#[test]
fn clone_preserving_kind_and_display_cover_all_variants() {
    let variants: Vec<RecoveryError> = vec![
        RecoveryError::Contract(EngineError::ResourceLimitExceeded("cap".to_owned())),
        RecoveryError::Store(StoreError::Contract(EngineError::InvalidIdentifier(
            "bad".to_owned(),
        ))),
        RecoveryError::InvalidDocumentId("bad id".to_owned()),
        RecoveryError::InvalidConfig("zero".to_owned()),
        RecoveryError::DocumentLocked("doc1".to_owned()),
        RecoveryError::LimitExceeded("max".to_owned()),
        RecoveryError::DraftNotFound("doc2".to_owned()),
        RecoveryError::VerificationFailed("doc3".to_owned(), "sha".to_owned()),
        RecoveryError::UnsafePath("p".to_owned(), "sym".to_owned()),
        RecoveryError::DocumentNotRegistered("doc4".to_owned()),
        RecoveryError::WorkerStopped,
        RecoveryError::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "t")),
        RecoveryError::Json(serde_json::from_str::<u32>("nope").unwrap_err()),
    ];
    for err in &variants {
        let cloned = err.clone_preserving_kind();
        assert!(!cloned.to_string().is_empty());
        assert_eq!(cloned.to_string(), err.to_string());
    }
    assert!(matches!(
        variants[11].clone_preserving_kind(),
        RecoveryError::Io(e) if e.kind() == std::io::ErrorKind::TimedOut
    ));
}
