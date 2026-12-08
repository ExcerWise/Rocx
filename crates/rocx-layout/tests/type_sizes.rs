#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_layout::{
    BorderBox, CompatibilityProfile, FormattingMarkBox, GlyphPositionSlot, PositionedRun,
    ResolvedParagraphStyle, ResolvedRunStyle, ShadingBox, TabLeaderBox,
};

#[test]
#[cfg(target_pointer_width = "64")]
fn layout_types_fit_budgets() {
    assert!(
        size_of::<ResolvedRunStyle>() <= 96,
        "ResolvedRunStyle size {} > 96",
        size_of::<ResolvedRunStyle>()
    );
    assert!(
        size_of::<ResolvedParagraphStyle>() <= 256,
        "ResolvedParagraphStyle size {} > 256",
        size_of::<ResolvedParagraphStyle>()
    );
    assert!(
        size_of::<CompatibilityProfile>() <= 64,
        "CompatibilityProfile size {} > 64",
        size_of::<CompatibilityProfile>()
    );
    assert!(
        size_of::<GlyphPositionSlot>() <= 32,
        "GlyphPositionSlot size {} > 32",
        size_of::<GlyphPositionSlot>()
    );
    assert!(
        size_of::<ShadingBox>() <= 48,
        "ShadingBox size {} > 48",
        size_of::<ShadingBox>()
    );
    assert!(
        size_of::<BorderBox>() <= 72,
        "BorderBox size {} > 72",
        size_of::<BorderBox>()
    );
    assert!(
        size_of::<TabLeaderBox>() <= 96,
        "TabLeaderBox size {} > 96",
        size_of::<TabLeaderBox>()
    );
    assert!(
        size_of::<PositionedRun>() <= 160,
        "PositionedRun size {} > 160",
        size_of::<PositionedRun>()
    );
    assert!(
        size_of::<FormattingMarkBox>() <= 64,
        "FormattingMarkBox size {} > 64",
        size_of::<FormattingMarkBox>()
    );
}
