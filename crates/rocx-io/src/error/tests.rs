use rocx_contracts::EngineError;
use rocx_store::StoreError;

use super::IoError;

#[test]
fn is_encrypted_document_detects_direct_and_store_wrapped_errors() {
    assert!(IoError::from(EngineError::EncryptedDocumentUnsupported).is_encrypted_document());
    assert!(
        IoError::from(StoreError::Contract(
            EngineError::EncryptedDocumentUnsupported
        ))
        .is_encrypted_document()
    );
    assert!(
        !IoError::from(EngineError::ResourceLimitExceeded("x".to_owned())).is_encrypted_document()
    );
    assert!(!IoError::Cancelled.is_encrypted_document());
    assert!(
        IoError::from(EngineError::DigitalSignatureUnsupported).is_digital_signature_unsupported()
    );
    assert!(!IoError::Cancelled.is_digital_signature_unsupported());
    assert_eq!(
        IoError::Hwpx("bad section".to_owned()).to_string(),
        "HWPX error: bad section"
    );
}
