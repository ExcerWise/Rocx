use super::{ControlErrorCode, EngineError, ImportWarning, ImportWarningKind, RejectionReason};

#[test]
fn error_types_format_cleanly() {
    let err = EngineError::EncryptedDocumentUnsupported;
    assert!(err.to_string().contains("encrypted"));

    let sig_err = EngineError::DigitalSignatureUnsupported;
    assert!(sig_err.to_string().contains("digital signatures"));

    let rejection = RejectionReason::NotAdjacentSiblings;
    assert!(rejection.to_string().contains("adjacent"));

    let warning = ImportWarning {
        kind: ImportWarningKind::Repair,
        part: Some("word/document.xml".to_owned()),
        message: "repaired unclosed run".to_owned(),
    };
    assert_eq!(warning.kind, ImportWarningKind::Repair);
    assert_eq!(
        ControlErrorCode::PayloadTooLarge.to_string(),
        "control payload exceeds size limit"
    );
}
