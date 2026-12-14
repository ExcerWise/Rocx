use rocx_contracts::{EngineError, ImportWarning, ImportWarningKind, PartId, RejectionReason};
use serde::{Deserialize, Serialize};

/// Stable diagnostic code for OPC package invariant violations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, thiserror::Error)]
pub enum PackageInvariantCode {
    /// Package is missing `[Content_Types].xml`.
    #[error("missing [Content_Types].xml")]
    MissingContentTypes,
    /// Package has no main document relationship or part.
    #[error("missing main document part")]
    MissingMainDocument,
    /// Two package entries normalize to the same case-insensitive OPC part name.
    #[error("duplicate OPC part name")]
    DuplicatePartName,
    /// A package entry or relationship target has an invalid OPC part name.
    #[error("invalid OPC part name")]
    InvalidPartName,
    /// A `.rels` part or relationship entry is structurally malformed.
    #[error("invalid OPC relationship")]
    InvalidRelationship,
    /// Two relationships under the same owner share an `Id`.
    #[error("duplicate relationship Id")]
    DuplicateRelationshipId,
    /// An internal relationship points to a non-existent part.
    #[error("dangling internal relationship target")]
    DanglingRelationshipTarget,
    /// A part-level `.rels` file has no corresponding owner part.
    #[error("missing owner part for relationships file")]
    MissingRelsOwner,
    /// An XML part could not be parsed or failed well-formedness checks.
    #[error("malformed XML part")]
    MalformedPartXml,
    /// A part content type is missing or incompatible with its role.
    #[error("invalid OPC content type")]
    InvalidContentType,
}

/// Stable diagnostic code for canonical document tree invariant violations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, thiserror::Error)]
pub enum TreeInvariantCode {
    /// Part tree does not contain a root element node.
    #[error("missing part root node")]
    MissingRoot,
    /// A node exists in the index without a valid parent link.
    #[error("orphan node in tree index")]
    OrphanNode,
    /// Parent children list and child parent pointer disagree.
    #[error("parent/child link mismatch")]
    ParentChildMismatch,
    /// Two nodes share the same `NodeId`.
    #[error("duplicate node id")]
    DuplicateNodeId,
    /// A node cannot be placed under its parent's `NodeKind`.
    #[error("invalid parent node kind")]
    InvalidParentKind,
    /// A node contains a child of an incompatible `NodeKind`.
    #[error("invalid child node kind")]
    InvalidChildKind,
    /// UTF-16 offset or text length invariant is broken.
    #[error("corrupt text offset")]
    CorruptTextOffset,
    /// Store revision state does not match expected transaction revision.
    #[error("revision mismatch")]
    RevisionMismatch,
}

/// Top-level error returned by `rocx-store` package, XML, and store operations.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StoreError {
    /// Error lifted from Layer 0 contract validation or security limits.
    #[error(transparent)]
    Contract(#[from] EngineError),
    /// Invalid or unsafe OPC part name or relationship target path.
    #[error("invalid OPC part name: {0}")]
    BadPartName(String),
    /// String contains characters forbidden by XML 1.0 `Char`.
    #[error("invalid XML 1.0 character in text: {0}")]
    InvalidXmlText(String),
    /// XML parsing or well-formedness failure.
    #[error("XML error: {0}")]
    Xml(String),
    /// XML DOCTYPE / DTD declarations are forbidden at the trust boundary.
    #[error("XML DOCTYPE / DTD declarations are forbidden")]
    DtdForbidden,
    /// XML entity declarations and custom entity references are forbidden at the trust boundary.
    #[error("XML entity declarations and custom entity references are forbidden")]
    EntityForbidden,
    /// ZIP archive read or write failure.
    #[error("ZIP archive error: {0}")]
    Zip(String),
    /// Underlying I/O failure.
    #[error("I/O error: {0}")]
    Io(String),
    /// Required OPC part is absent from the package.
    #[error("missing required OPC part: {0}")]
    MissingPart(PartId),
    /// OPC package invariant violation.
    #[error("package invariant violation ({code}): {message}")]
    PackageInvariant {
        /// Structured invariant code.
        code: PackageInvariantCode,
        /// Contextual detail message.
        message: String,
    },
    /// Canonical tree invariant violation.
    #[error("tree invariant violation ({code}): {message}")]
    TreeInvariant {
        /// Structured invariant code.
        code: TreeInvariantCode,
        /// Contextual detail message.
        message: String,
    },
    /// Text encoding or UTF-8 decoding failure.
    #[error("encoding error: {0}")]
    Encoding(String),
    /// Caller supplied invalid operation or template arguments.
    #[error("invalid arguments: {0}")]
    InvalidArgs(String),
    /// MCE `mc:MustUnderstand` requires a namespace not understood by Rocx.
    #[error(
        "unsupported mc:MustUnderstand namespace `{namespace}` (prefix `{prefix}`) in part `{part}`"
    )]
    UnsupportedMustUnderstandNamespace {
        /// Part where the unsupported `mc:MustUnderstand` attribute appeared.
        part: PartId,
        /// Namespace prefix listed in `mc:MustUnderstand`.
        prefix: String,
        /// Resolved namespace URI that is not understood.
        namespace: String,
    },
}

impl From<std::io::Error> for StoreError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

impl From<zip::result::ZipError> for StoreError {
    fn from(err: zip::result::ZipError) -> Self {
        Self::Zip(err.to_string())
    }
}

/// Structured reason a `TreeDocumentStore` transaction was atomically rejected.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Serialize, Deserialize)]
pub enum StoreRejection {
    /// Referenced node does not exist in the active revision.
    #[error("target node not found")]
    NodeNotFound,
    /// Nodes cannot be merged or operated on because they are not adjacent siblings.
    #[error("nodes are not adjacent siblings")]
    NotAdjacentSiblings,
    /// UTF-16 offset falls in the middle of a surrogate pair.
    #[error("UTF-16 offset splits a surrogate pair")]
    SplitsSurrogatePair,
    /// Document protection forbids the requested mutation.
    #[error("document is protected against edits")]
    DocumentProtected,
    /// Content control lock forbids deleting or editing its contents.
    #[error("content control is locked")]
    ContentControlLocked,
    /// Selected table cells do not form a valid rectangular grid region.
    #[error("table cell selection is not rectangular")]
    CellsNotRectangle,
    /// Target container requires at least one block child (for example a table cell).
    #[error("container requires at least one block element")]
    BlockRequired,
    /// Style `basedOn` update would introduce an inheritance cycle.
    #[error("circular style basedOn inheritance chain")]
    CircularStyleBase,
    /// Built-in Word style cannot be deleted or structurally replaced.
    #[error("built-in style is protected")]
    BuiltInStyleProtected,
    /// Editing tracked changes or revision-wrapped spans is unsupported in Phase 1.
    #[error("tracked changes editing is not supported in Phase 1")]
    TrackedChangesUnsupported,
    /// UTF-16 offset or index is outside valid bounds.
    #[error("offset out of bounds")]
    OutOfBounds,
    /// Operation arguments are invalid or inconsistent.
    #[error("invalid transaction arguments: {0}")]
    InvalidArgs(String),
    /// Operation is structurally invalid in the current tree context.
    #[error("invalid operation: {0}")]
    InvalidOperation(String),
    /// Tree structural invariant prevented or failed the operation.
    #[error("tree invariant violation: {0}")]
    TreeInvariant(TreeInvariantCode),
    /// Package structural invariant prevented or failed the operation.
    #[error("package invariant violation: {0}")]
    PackageInvariant(PackageInvariantCode),
}

impl From<StoreRejection> for RejectionReason {
    fn from(value: StoreRejection) -> Self {
        match value {
            StoreRejection::NodeNotFound => Self::NodeNotFound,
            StoreRejection::NotAdjacentSiblings => Self::NotAdjacentSiblings,
            StoreRejection::DocumentProtected => Self::DocumentProtected,
            StoreRejection::TrackedChangesUnsupported => Self::TrackedChangesUnsupported,
            StoreRejection::OutOfBounds => Self::OutOfBounds,
            StoreRejection::InvalidOperation(msg) => Self::InvalidOperation(msg),
            other @ (StoreRejection::SplitsSurrogatePair
            | StoreRejection::ContentControlLocked
            | StoreRejection::CellsNotRectangle
            | StoreRejection::BlockRequired
            | StoreRejection::CircularStyleBase
            | StoreRejection::BuiltInStyleProtected
            | StoreRejection::InvalidArgs(_)
            | StoreRejection::TreeInvariant(_)
            | StoreRejection::PackageInvariant(_)) => Self::InvalidOperation(other.to_string()),
        }
    }
}

/// Bounded collector for non-fatal [`ImportWarning`] diagnostics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarningCollector {
    max_warnings: usize,
    warnings: Vec<ImportWarning>,
    dropped: usize,
    truncated: bool,
}

impl WarningCollector {
    /// Creates a new collector retaining at most `max_warnings` entries.
    #[must_use]
    pub fn new(max_warnings: usize) -> Self {
        Self {
            max_warnings,
            warnings: Vec::new(),
            dropped: 0,
            truncated: false,
        }
    }

    /// Appends a warning, replacing the final slot with a truncation sentinel once capped.
    pub fn push(&mut self, warning: ImportWarning) {
        if self.max_warnings == 0 {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        if self.warnings.len() < self.max_warnings {
            self.warnings.push(warning);
            return;
        }
        if !self.truncated {
            self.truncated = true;
            // Displace the final retained entry so the sentinel stays within max_warnings.
            self.dropped = self.dropped.saturating_add(2);
            if let Some(last) = self.warnings.last_mut() {
                *last = Self::truncated_notice(self.dropped);
            }
            return;
        }
        self.dropped = self.dropped.saturating_add(1);
        if let Some(last) = self.warnings.last_mut() {
            *last = Self::truncated_notice(self.dropped);
        }
    }

    /// Returns the number of retained warnings (including any truncation sentinel).
    #[must_use]
    pub fn len(&self) -> usize {
        self.warnings.len()
    }

    /// Returns `true` when no warnings have been retained.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.warnings.is_empty()
    }

    /// Returns the number of warnings omitted due to the configured cap.
    #[must_use]
    pub fn dropped_count(&self) -> usize {
        self.dropped
    }

    /// Consumes the collector and returns the retained warnings in emission order.
    #[must_use]
    pub fn into_warnings(self) -> Vec<ImportWarning> {
        self.warnings
    }

    fn truncated_notice(dropped: usize) -> ImportWarning {
        ImportWarning {
            kind: ImportWarningKind::Truncated,
            part: None,
            message: format!("warning stream truncated: {dropped} warnings omitted"),
        }
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{ImportWarning, ImportWarningKind, PartId, RejectionReason};

    use super::{
        PackageInvariantCode, StoreError, StoreRejection, TreeInvariantCode, WarningCollector,
    };

    #[test]
    fn warning_collector_caps_and_appends_truncated_sentinel() {
        let mut c = WarningCollector::new(2);
        for i in 0..5 {
            c.push(ImportWarning {
                kind: ImportWarningKind::Repair,
                part: None,
                message: format!("w{i}"),
            });
        }
        assert_eq!(c.len(), 2);
        assert_eq!(c.dropped_count(), 4);
        let out = c.into_warnings();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].message, "w0");
        assert_eq!(out[1].kind, ImportWarningKind::Truncated);
        assert!(out[1].message.contains("4 warnings omitted"));
    }

    #[test]
    fn warning_collector_zero_cap_and_exact_fit() {
        let mut zero = WarningCollector::new(0);
        zero.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: None,
            message: "dropped".to_owned(),
        });
        assert!(zero.is_empty());
        assert_eq!(zero.dropped_count(), 1);
        assert!(zero.into_warnings().is_empty());

        let mut exact = WarningCollector::new(2);
        exact.push(ImportWarning {
            kind: ImportWarningKind::Repair,
            part: None,
            message: "a".to_owned(),
        });
        exact.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: None,
            message: "b".to_owned(),
        });
        assert_eq!(exact.dropped_count(), 0);
        let out = exact.into_warnings();
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].message, "a");
        assert_eq!(out[1].message, "b");
    }

    #[test]
    fn rejection_maps_to_contract_rejection_reason() {
        assert_eq!(
            RejectionReason::from(StoreRejection::NodeNotFound),
            RejectionReason::NodeNotFound
        );
        assert_eq!(
            RejectionReason::from(StoreRejection::NotAdjacentSiblings),
            RejectionReason::NotAdjacentSiblings
        );
        assert_eq!(
            RejectionReason::from(StoreRejection::DocumentProtected),
            RejectionReason::DocumentProtected
        );
        assert_eq!(
            RejectionReason::from(StoreRejection::TrackedChangesUnsupported),
            RejectionReason::TrackedChangesUnsupported
        );
        assert_eq!(
            RejectionReason::from(StoreRejection::OutOfBounds),
            RejectionReason::OutOfBounds
        );
        assert_eq!(
            RejectionReason::from(StoreRejection::InvalidOperation("bad op".to_owned())),
            RejectionReason::InvalidOperation("bad op".to_owned())
        );

        for secondary in [
            StoreRejection::SplitsSurrogatePair,
            StoreRejection::ContentControlLocked,
            StoreRejection::CellsNotRectangle,
            StoreRejection::BlockRequired,
            StoreRejection::CircularStyleBase,
            StoreRejection::BuiltInStyleProtected,
            StoreRejection::InvalidArgs("bad arg".to_owned()),
            StoreRejection::TreeInvariant(TreeInvariantCode::OrphanNode),
            StoreRejection::PackageInvariant(PackageInvariantCode::MissingMainDocument),
            StoreRejection::PackageInvariant(PackageInvariantCode::DuplicateRelationshipId),
        ] {
            let mapped = RejectionReason::from(secondary);
            assert!(matches!(mapped, RejectionReason::InvalidOperation(_)));
        }

        let missing = StoreError::MissingPart(PartId::new("word/document.xml").unwrap());
        assert!(missing.to_string().contains("word/document.xml"));
        let err = StoreError::BadPartName("bad".to_owned());
        assert!(err.to_string().contains("bad"));
    }
}
