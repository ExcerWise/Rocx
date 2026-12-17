use unicode_script::Script;

use super::{FontFallbackSpec, WordFontSlot, segment_paragraph_runs};

#[test]
fn font_fallback_spec_and_script_segmentation_cover_mixed_rtl_cjk_and_empty() {
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Segoe UI"),
        east_asia: Some("MS Mincho"),
        cs: Some("Arial"),
        hint: Some("eastAsia"),
    };
    assert_eq!(spec.family_for_slot(WordFontSlot::EastAsia), "MS Mincho");
    assert!(FontFallbackSpec::default().family_for_slot(WordFontSlot::Ascii) == "Calibri");
    assert_eq!(
        spec.candidate_families(WordFontSlot::ComplexScript).len(),
        4
    );
    assert_eq!(
        spec.primary_slot(Script::Common, false),
        WordFontSlot::EastAsia
    );
    assert_eq!(
        spec.primary_slot(Script::Arabic, true),
        WordFontSlot::ComplexScript
    );
    assert!(segment_paragraph_runs("", false, &spec).is_empty());

    let runs = segment_paragraph_runs("Hi שלום 中文 12!", false, &spec);
    assert!(runs.len() >= 3);
    assert!(
        runs.iter()
            .any(|r| r.slot == WordFontSlot::ComplexScript && (r.bidi_level & 1) == 1)
    );
    assert!(runs.iter().any(|r| r.slot == WordFontSlot::EastAsia));
    assert_eq!(
        spec.effective_slot_for_run("   ", Script::Common, false),
        WordFontSlot::Ascii
    );
    assert_eq!(
        spec.effective_slot_for_run("\u{2014}", Script::Common, false),
        WordFontSlot::EastAsia
    );
}
