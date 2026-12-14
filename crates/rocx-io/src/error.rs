//! Error type returned by every `rocx-io` codec and registry operation.

use rocx_contracts::EngineError;
use rocx_paint_ir::PaintError;
use rocx_store::StoreError;
use thiserror::Error;

/// Errors produced by format detection, import, and export.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IoError {
    /// No codec is registered for the requested or detected format.
    #[error("unsupported format: {0}")]
    UnsupportedFormat(String),
    /// The caller cancelled the operation through its `CancellationToken`.
    #[error("operation cancelled")]
    Cancelled,
    /// The input bytes or options are structurally invalid for the codec.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// The input or output exceeded a configured resource cap.
    #[error("resource limit exceeded: {0}")]
    LimitExceeded(String),
    /// Markdown import or export failed.
    #[error("markdown error: {0}")]
    Markdown(String),
    /// OpenDocument Text (`.odt`) import or export failed.
    #[error("ODT error: {0}")]
    Odt(String),
    /// Rich Text Format (`.rtf`) import or export failed.
    #[error("RTF error: {0}")]
    Rtf(String),
    /// Plain Text (`.txt`) import or export failed.
    #[error("plain text error: {0}")]
    PlainText(String),
    /// HTML (`.html`/`.htm`) import or export failed.
    #[error("HTML error: {0}")]
    Html(String),
    /// EPUB (`.epub`) import or export failed.
    #[error("EPUB error: {0}")]
    Epub(String),
    /// Legacy binary Word (`.doc`) import failed.
    #[error("binary DOC error: {0}")]
    Doc(String),
    /// WordPerfect (`.wpd`) import failed.
    #[error("WordPerfect error: {0}")]
    Wpd(String),
    /// Hancom HWPX (`.hwpx`) import or export failed.
    #[error("HWPX error: {0}")]
    Hwpx(String),
    /// PDF export failed.
    #[error("PDF export error: {0}")]
    PdfExport(String),
    /// PDF import failed.
    #[error("PDF import error: {0}")]
    PdfImport(String),
    /// Error lifted from Layer 0 contract validation or security boundaries.
    #[error(transparent)]
    Engine(#[from] EngineError),
    /// Error lifted from OPC package reading, validation, or serialization.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// Error lifted from image decoding or display-list construction.
    #[error(transparent)]
    Paint(#[from] PaintError),
}

impl IoError {
    /// Returns `true` when the error reports an encrypted or password-protected container.
    ///
    /// Detects [`EngineError::EncryptedDocumentUnsupported`] both directly and when wrapped in
    /// [`StoreError::Contract`].
    #[must_use]
    pub fn is_encrypted_document(&self) -> bool {
        matches!(
            self,
            Self::Engine(EngineError::EncryptedDocumentUnsupported)
                | Self::Store(StoreError::Contract(
                    EngineError::EncryptedDocumentUnsupported
                ))
        )
    }

    /// Returns `true` when the error reports unsupported digital signatures.
    ///
    /// Detects [`EngineError::DigitalSignatureUnsupported`] both directly and when wrapped in
    /// [`StoreError::Contract`].
    #[must_use]
    pub fn is_digital_signature_unsupported(&self) -> bool {
        matches!(
            self,
            Self::Engine(EngineError::DigitalSignatureUnsupported)
                | Self::Store(StoreError::Contract(
                    EngineError::DigitalSignatureUnsupported
                ))
        )
    }
}

#[cfg(test)]
mod tests {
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
            !IoError::from(EngineError::ResourceLimitExceeded("x".to_owned()))
                .is_encrypted_document()
        );
        assert!(!IoError::Cancelled.is_encrypted_document());
        assert!(
            IoError::from(EngineError::DigitalSignatureUnsupported)
                .is_digital_signature_unsupported()
        );
        assert!(!IoError::Cancelled.is_digital_signature_unsupported());
        assert_eq!(
            IoError::Hwpx("bad section".to_owned()).to_string(),
            "HWPX error: bad section"
        );
    }
}
