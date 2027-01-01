#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_contracts::{
    AuthorColorIndex, ComplianceAlignment, ComplianceDomain, CompliancePackMode,
    ComplianceSeverity, DictionaryPackSource, DocumentViewMode, DuplexMode, GridConfig,
    HyphenationAcrossPageRule, MarkupViewMode, MergeConflictPolicy, PageSpreadMode, PrintColorMode,
    PrintCommentsMode, PrintPreviewGrid, RedactionStyle, RevisionDecoration, RevisionKind,
    RulerTabAlignment, UiThemePreference, VisualAidFlags, WordSpacingControl,
};

#[test]
#[cfg(target_pointer_width = "64")]
fn review_contract_type_size_budgets_hold_on_64_bit() {
    assert!(
        size_of::<MarkupViewMode>() <= 1,
        "MarkupViewMode size {} exceeds 1-byte budget",
        size_of::<MarkupViewMode>()
    );
    assert!(
        size_of::<RevisionKind>() <= 1,
        "RevisionKind size {} exceeds 1-byte budget",
        size_of::<RevisionKind>()
    );
    assert!(
        size_of::<AuthorColorIndex>() <= 1,
        "AuthorColorIndex size {} exceeds 1-byte budget",
        size_of::<AuthorColorIndex>()
    );
    assert!(
        size_of::<RevisionDecoration>() <= 2,
        "RevisionDecoration size {} exceeds 2-byte budget",
        size_of::<RevisionDecoration>()
    );
    assert!(
        size_of::<Option<RevisionDecoration>>() <= 4,
        "Option<RevisionDecoration> size {} exceeds 4-byte budget",
        size_of::<Option<RevisionDecoration>>()
    );
    assert!(size_of::<DocumentViewMode>() <= 1);
    assert!(size_of::<PageSpreadMode>() <= 1);
    assert!(size_of::<PrintPreviewGrid>() <= 1);
    assert!(size_of::<UiThemePreference>() <= 1);
    assert!(size_of::<RulerTabAlignment>() <= 1);
    assert!(size_of::<GridConfig>() <= 8);
    assert!(size_of::<VisualAidFlags>() <= 8);
    assert!(size_of::<HyphenationAcrossPageRule>() <= 1);
    assert!(size_of::<DictionaryPackSource>() <= 1);
    assert!(size_of::<ComplianceDomain>() <= 1);
    assert!(size_of::<ComplianceSeverity>() <= 1);
    assert!(size_of::<CompliancePackMode>() <= 1);
    assert!(size_of::<ComplianceAlignment>() <= 1);
    assert!(size_of::<WordSpacingControl>() <= 8);
    assert!(size_of::<MergeConflictPolicy>() <= 1);
    assert!(size_of::<RedactionStyle>() <= 1);
    assert!(size_of::<DuplexMode>() <= 1);
    assert!(size_of::<PrintColorMode>() <= 1);
    assert!(size_of::<PrintCommentsMode>() <= 1);
}
