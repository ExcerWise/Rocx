use rocx_contracts::ParagraphComposerMode;
use rocx_store::{ROCX_EXT_NS, WML_NS};

use super::{CompatibilityModeClass, CompatibilityProfile, CompatibilityRule, SettingState};
use crate::tests::build_test_pkg;

#[test]
fn compat_profile_handles_all_modes_conflicting_settings_and_rules() {
    assert_eq!(
        CompatibilityProfile::from_settings_root(None).mode_class(),
        CompatibilityModeClass::Legacy
    );

    let word_uri = "http://schemas.microsoft.com/office/word";
    let min_doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let min_styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);

    let unlisted_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="13"/></w:compat></w:settings>"#
    );
    let unlisted = CompatibilityProfile::from_package(&build_test_pkg(
        &min_doc,
        &min_styles,
        &unlisted_settings,
        None,
        None,
    ));
    assert_eq!(unlisted.mode_class(), CompatibilityModeClass::Unlisted);
    assert_eq!(unlisted.mode_value(), Some(13));

    let dup_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="12"/>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/>
                <w:compatSetting w:name="enableOpenTypeFeatures" w:uri="{word_uri}" w:val="1"/>
                <w:compatSetting w:name="enableOpenTypeFeatures" w:uri="{word_uri}" w:val="0"/>
                <w:adjustLineHeightInTable/>
                <w:doNotBreakWrappedTables/>
                <w:doNotExpandShiftReturn/>
                <w:doNotUseIndentAsNumberingTabStop/>
                <w:noColumnBalance/>
                <w:noExtraLineSpacing/>
                <w:balanceSingleByteDoubleByteWidth/>
                <w:useWord97LineBreakRules/>
                <w:ulTrailSpace/>
                <w:noTabHangInd/>
            </w:compat></w:settings>"#
    );
    let dup = CompatibilityProfile::from_package(&build_test_pkg(
        &min_doc,
        &min_styles,
        &dup_settings,
        None,
        None,
    ));
    assert!(dup.mode_refused());
    assert_eq!(dup.open_type_features_state(), SettingState::Ambiguous);
    assert_eq!(dup.override_table_style_state(), SettingState::Unset);
    assert!(dup.applies(CompatibilityRule::AdjustLineHeightInTable));
    assert!(dup.applies(CompatibilityRule::DoNotBreakWrappedTables));
    assert!(dup.applies(CompatibilityRule::UnstretchedManualBreakLines));
    assert!(dup.applies(CompatibilityRule::IgnoreIndentAsNumberingTabStop));
    assert!(dup.applies(CompatibilityRule::NoColumnBalance));
    assert!(dup.applies(CompatibilityRule::PreserveExactLineBaseline));
    assert!(dup.applies(CompatibilityRule::BalanceSingleByteDoubleByteWidth));
    assert!(dup.applies(CompatibilityRule::UseWord97LineBreakRules));
    assert!(dup.applies(CompatibilityRule::UnderlineTrailingSpaces));
    assert!(dup.applies(CompatibilityRule::NoTabHangInd));
    assert!(!dup.applies(CompatibilityRule::OptionalLigatures));
    assert_eq!(dup.paragraph_composer(), ParagraphComposerMode::Greedy);

    let composer_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="rocxParagraphComposer" w:uri="{ROCX_EXT_NS}" w:val="multiLine"/></w:compat></w:settings>"#
    );
    let composer_prof = CompatibilityProfile::from_package(&build_test_pkg(
        &min_doc,
        &min_styles,
        &composer_settings,
        None,
        None,
    ));
    assert_eq!(
        composer_prof.paragraph_composer(),
        ParagraphComposerMode::MultiLine
    );
    let default_prof = CompatibilityProfile::from_settings_root(None);
    assert!(!default_prof.applies(CompatibilityRule::NoTabHangInd));
    assert_ne!(composer_prof.stable_bits(), default_prof.stable_bits());
}

#[test]
fn compat_profile_parses_all_modes_and_expanded_legacy_flags() {
    let word_uri = "http://schemas.microsoft.com/office/word";
    let min_doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let min_styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);

    for (mode, expected_class) in [
        (11, CompatibilityModeClass::Legacy),
        (12, CompatibilityModeClass::Legacy),
        (14, CompatibilityModeClass::Legacy),
        (15, CompatibilityModeClass::Modern),
        (16, CompatibilityModeClass::Modern),
    ] {
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                    <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="{mode}"/>
                </w:compat></w:settings>"#
        );
        let prof = CompatibilityProfile::from_package(&build_test_pkg(
            &min_doc,
            &min_styles,
            &settings,
            None,
            None,
        ));
        assert_eq!(prof.mode_value(), Some(mode));
        assert_eq!(prof.mode_class(), expected_class);
        assert!(!prof.mode_refused());
        let is_legacy = expected_class == CompatibilityModeClass::Legacy;
        assert_eq!(
            prof.applies(CompatibilityRule::PageBreakLinesStretch),
            is_legacy
        );
        assert_eq!(
            prof.applies(CompatibilityRule::OptionalLigatures),
            !is_legacy
        );
        assert_eq!(
            prof.applies(CompatibilityRule::JustifiedSpaceShrink),
            !is_legacy
        );
        assert_eq!(
            prof.applies(CompatibilityRule::WrappedAnchorsStayBelowTopMargin),
            !is_legacy
        );
    }

    let all_flags_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:compatSetting w:name="compatibilityMode" w:uri="{word_uri}" w:val="15"/>
                <w:spaceForUL/>
                <w:suppressBottomSpacing/>
                <w:suppressTopSpacing/>
                <w:suppressTopSpacingWP/>
                <w:suppressSpBfAfterPgBrk/>
                <w:swapBordersFacingPages/>
                <w:doNotAutofitConstrainedTables/>
                <w:allowSpaceOfSameStyleInTable/>
                <w:doNotWrapTextWithPunct/>
                <w:useAsianBreakRules/>
                <w:autofitToFirstFixedWidthCell/>
                <w:displayHangulFixedWidth/>
                <w:forgetLastTabAlignment/>
                <w:noLeading/>
                <w:truncateFontHeightsLikeWP6/>
                <w:wrapTrailSpaces/>
                <w:shapeLayoutLikeWW8/>
                <w:layoutRawTableWidth/>
                <w:layoutTableRowsApart/>
                <w:useSingleBorderforContiguousCells/>
                <w:doNotLeaveBackslashAlone/>
                <w:doNotExpandShiftReturn/>
                <w:expandShiftReturn/>
            </w:compat></w:settings>"#
    );
    let prof = CompatibilityProfile::from_package(&build_test_pkg(
        &min_doc,
        &min_styles,
        &all_flags_settings,
        None,
        None,
    ));
    let expected_enabled = [
        CompatibilityRule::SpaceForUnderline,
        CompatibilityRule::SuppressBottomSpacing,
        CompatibilityRule::SuppressTopSpacing,
        CompatibilityRule::SuppressTopSpacingWP,
        CompatibilityRule::SuppressSpaceBeforeAfterPageBreak,
        CompatibilityRule::SwapBordersFacingPages,
        CompatibilityRule::DoNotAutofitConstrainedTables,
        CompatibilityRule::AllowSpaceOfSameStyleInTable,
        CompatibilityRule::DoNotWrapTextWithPunct,
        CompatibilityRule::UseAsianBreakRules,
        CompatibilityRule::AutofitToFirstFixedWidthCell,
        CompatibilityRule::DisplayHangulFixedWidth,
        CompatibilityRule::ForgetLastTabAlignment,
        CompatibilityRule::NoLeading,
        CompatibilityRule::TruncateFontHeightsLikeWP6,
        CompatibilityRule::WrapTrailSpaces,
        CompatibilityRule::ShapeLayoutLikeWW8,
        CompatibilityRule::LayoutRawTableWidth,
        CompatibilityRule::LayoutTableRowsApart,
        CompatibilityRule::UseSingleBorderForContiguousCells,
        CompatibilityRule::DoNotLeaveBackslashAlone,
    ];
    for rule in expected_enabled {
        assert!(prof.applies(rule), "expected {rule:?} to apply");
    }
    // expandShiftReturn overrides earlier doNotExpandShiftReturn.
    assert!(!prof.applies(CompatibilityRule::UnstretchedManualBreakLines));
    // shapeLayoutLikeWW8 disables Modern anchor rules even under compatibilityMode=15.
    assert!(!prof.applies(CompatibilityRule::WrappedAnchorsStayBelowTopMargin));
    assert!(!prof.applies(CompatibilityRule::WrappedAnchorsEndAtBottomMargin));
    assert!(!prof.applies(CompatibilityRule::HeaderFooterAnchorsWrapText));
    assert!(!prof.applies(CompatibilityRule::LargestWrapTieLeft));
    assert_ne!(
        prof.stable_bits(),
        CompatibilityProfile::from_settings_root(None).stable_bits()
    );

    let off_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat>
                <w:spaceForUL w:val="0"/>
                <w:wrapTrailSpaces w:val="false"/>
                <w:expandShiftReturn w:val="off"/>
            </w:compat></w:settings>"#
    );
    let off_prof = CompatibilityProfile::from_package(&build_test_pkg(
        &min_doc,
        &min_styles,
        &off_settings,
        None,
        None,
    ));
    assert!(!off_prof.applies(CompatibilityRule::SpaceForUnderline));
    assert!(!off_prof.applies(CompatibilityRule::WrapTrailSpaces));
    assert!(off_prof.applies(CompatibilityRule::UnstretchedManualBreakLines));
}
