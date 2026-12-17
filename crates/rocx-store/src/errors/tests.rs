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
