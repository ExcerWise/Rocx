use std::sync::Arc;

use unicode_script::Script;

use super::{BorrowedTextMeasurer, CachedBorrowedTextMeasurer, ShapedTextMeasurer, TextMeasurer};
use crate::{DiscoveryMode, FontFallbackSpec, FontRegistry, ShapingOptions};

#[test]
fn shaped_and_borrowed_measurers_cover_caching_eviction_and_metric_bounds() {
    let reg = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::with_capacity(Arc::clone(&reg), 2);
    assert_eq!(measurer.registry().face_count(), reg.face_count());
    assert_eq!(
        Arc::strong_count(measurer.registry_arc()),
        Arc::strong_count(&reg)
    );

    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        ..Default::default()
    };
    let opts = ShapingOptions {
        font_size_pt: 12.0,
        kerning_min_pt: Some(8.0),
        ..Default::default()
    };

    let a1 = measurer
        .shape_text("Alpha", &spec, false, Script::Latin, &opts)
        .expect("shape Alpha");
    let a2 = measurer
        .shape_text("Alpha", &spec, false, Script::Latin, &opts)
        .expect("cache hit Alpha");
    assert_eq!(a1, a2);
    let _ = measurer
        .shape_text("Beta", &spec, false, Script::Latin, &opts)
        .expect("shape Beta");
    let _ = measurer
        .shape_text("Gamma", &spec, false, Script::Latin, &opts)
        .expect("evict on Gamma");
    assert_eq!(measurer.cache_len(), 2);

    assert_eq!(
        measurer.font_line_metrics("Calibri", 0.0, false),
        (0.0, 0.0, 0.0)
    );
    assert_eq!(
        measurer.font_line_metrics("Calibri", f64::NAN, true),
        (0.0, 0.0, 0.0)
    );
    let (asc, desc, _) = measurer.font_line_metrics("Calibri", 12.0, false);
    assert!(asc > 0.0 && desc >= 0.0);
    assert!(measurer.space_width_pt("Calibri", 12.0) > 0.0);
    assert_eq!(measurer.space_width_pt("Calibri", 0.0), 0.0);

    let borrowed = BorrowedTextMeasurer::new(&reg);
    let b = borrowed
        .shape_text("Alpha", &spec, false, Script::Latin, &opts)
        .expect("borrowed shape");
    assert_eq!(b.glyphs.len(), a1.glyphs.len());
    assert_eq!(
        borrowed.font_line_metrics("Calibri", 12.0, false),
        measurer.font_line_metrics("Calibri", 12.0, false)
    );
    assert_eq!(
        borrowed.space_width_pt("Calibri", 12.0),
        measurer.space_width_pt("Calibri", 12.0)
    );

    // Missing sans/serif/mono families agree between font_line_metrics and shape_text.
    for missing in ["Vestas Sans Standard", "Custom Serif Pro", "Unknown Mono"] {
        let (m_asc, m_desc, m_gap) = measurer.font_line_metrics(missing, 12.0, false);
        let shaped = measurer
            .shape_text(
                "Sample",
                &FontFallbackSpec {
                    ascii: Some(missing),
                    h_ansi: Some(missing),
                    cs: Some("Times New Roman"),
                    ..Default::default()
                },
                false,
                Script::Latin,
                &opts,
            )
            .expect("missing family shape");
        assert!((m_asc - shaped.ascent_pt).abs() < 1e-6);
        assert!((m_desc - shaped.descent_pt).abs() < 1e-6);
        assert!((m_gap - shaped.line_gap_pt).abs() < 1e-6);
    }

    // Vertical vs horizontal shaping produce distinct cached runs.
    let v_opts = ShapingOptions {
        vertical: true,
        ..opts
    };
    let horz = measurer
        .shape_text("AB", &spec, false, Script::Latin, &opts)
        .expect("horz AB");
    let vert = measurer
        .shape_text("AB", &spec, false, Script::Latin, &v_opts)
        .expect("vert AB");
    assert!(horz.width_pt > 0.0 && horz.vertical_advance_pt() == 0.0);
    assert!(vert.vertical_advance_pt() > 0.0 && vert.width_pt == 0.0);
    assert!(!measurer.supports_vert_subst('A', &spec, Script::Latin, &opts));
}

#[test]
fn cached_borrowed_measurer_caches_evicts_and_matches_lazy_and_fallback_shaping() {
    let reg = FontRegistry::new(DiscoveryMode::BundledOnly);
    let cached = CachedBorrowedTextMeasurer::with_capacity(&reg, 2);
    let borrowed = BorrowedTextMeasurer::new(&reg);
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        ..Default::default()
    };
    let opts = ShapingOptions {
        font_size_pt: 11.0,
        ..Default::default()
    };

    // Single-face fast path + cache hit + LRU eviction.
    let r1 = cached
        .shape_text("Hello world", &spec, false, Script::Latin, &opts)
        .expect("shape fast path");
    let r2 = cached
        .shape_text("Hello world", &spec, false, Script::Latin, &opts)
        .expect("cache hit");
    assert_eq!(r1, r2);
    assert_eq!(
        r1,
        borrowed
            .shape_text("Hello world", &spec, false, Script::Latin, &opts)
            .expect("borrowed parity")
    );
    assert_eq!(cached.cache_len(), 1);

    // Empty run hits primary fast path cleanly.
    let empty = cached
        .shape_text("", &spec, false, Script::Latin, &opts)
        .expect("empty shape");
    assert!(empty.glyphs.is_empty());
    assert_eq!(cached.cache_len(), 2);

    // Third distinct entry evicts LRU while keeping capacity bounded at 2.
    let _ = cached
        .shape_text("Evict oldest", &spec, false, Script::Latin, &opts)
        .expect("evict");
    assert_eq!(cached.cache_len(), 2);

    // Multi-face fallback path (unmapped glyph forces lazy resolution of fallback candidates)
    // stays deterministic and matches BorrowedTextMeasurer bit-for-bit.
    let mixed = "Latin \u{2192} \u{25A0} text";
    let m_cached = cached
        .shape_text(mixed, &spec, false, Script::Latin, &opts)
        .expect("fallback shape cached");
    let m_borrowed = borrowed
        .shape_text(mixed, &spec, false, Script::Latin, &opts)
        .expect("fallback shape borrowed");
    assert_eq!(m_cached, m_borrowed);

    // Metrics, space width, and math trait methods delegate identically to FontRegistry.
    assert_eq!(
        cached.font_line_metrics("Calibri", 11.0, false),
        borrowed.font_line_metrics("Calibri", 11.0, false)
    );
    assert_eq!(
        cached.space_width_pt("Calibri", 11.0),
        borrowed.space_width_pt("Calibri", 11.0)
    );
    assert_eq!(
        cached.math_metrics(&spec, 11.0),
        borrowed.math_metrics(&spec, 11.0)
    );
    let default_cached = CachedBorrowedTextMeasurer::new(&reg);
    assert_eq!(default_cached.cache_len(), 0);
}
