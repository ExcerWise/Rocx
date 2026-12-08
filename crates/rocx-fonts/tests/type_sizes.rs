#![forbid(unsafe_code)]

use std::mem::size_of;

use rocx_fonts::{
    FontFallbackSpec, FontKey, FontResolveQuery, GlyphSynthesis, ScriptRun, ShapedFontSpan,
    ShapedGlyph, ShapedRun, ShapingOptions, SymbolEncoding, WordFontSlot,
};

#[test]
#[cfg(target_pointer_width = "64")]
fn font_types_fit_budgets() {
    assert!(size_of::<FontKey>() <= 8);
    assert!(size_of::<SymbolEncoding>() <= 1);
    assert!(size_of::<WordFontSlot>() <= 1);
    assert!(size_of::<GlyphSynthesis>() <= 2);
    assert!(size_of::<ShapedFontSpan>() <= 32);
    assert!(size_of::<FontResolveQuery<'_>>() <= 48);
    assert!(size_of::<FontFallbackSpec<'_>>() <= 80);
    assert!(size_of::<ShapingOptions>() <= 128);
    assert!(size_of::<ShapedGlyph>() <= 40);
    assert!(size_of::<ScriptRun>() <= 64);
    assert!(size_of::<ShapedRun>() <= 96);
}
