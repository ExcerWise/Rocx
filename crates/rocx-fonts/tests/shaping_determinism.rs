#![forbid(unsafe_code)]

use std::sync::Arc;

use kurbo::{Affine, PathEl, Point, Shape};
use rocx_fonts::{
    DiscoveryMode, FontError, FontFallbackSpec, FontRegistry, FontResolveQuery, FontWeight,
    GlyphSynthesis, MAX_PARAGRAPH_SHAPE_BYTES, ShapedFontSpan, ShapedGlyph, ShapedRun,
    ShapedTextMeasurer, ShapingOptions, TextMeasurer, WordFontSlot, segment_paragraph_runs,
    shape_run,
};
use unicode_script::Script;

fn assert_glyphs_bit_identical(a: &[ShapedGlyph], b: &[ShapedGlyph]) {
    assert_eq!(a.len(), b.len());
    for (ga, gb) in a.iter().zip(b.iter()) {
        assert_eq!(ga.glyph_id, gb.glyph_id);
        assert_eq!(ga.cluster_utf16, gb.cluster_utf16);
        assert_eq!(ga.x_advance_pt.to_bits(), gb.x_advance_pt.to_bits());
        assert_eq!(ga.y_advance_pt.to_bits(), gb.y_advance_pt.to_bits());
        assert_eq!(ga.x_offset_pt.to_bits(), gb.x_offset_pt.to_bits());
        assert_eq!(ga.y_offset_pt.to_bits(), gb.y_offset_pt.to_bits());
    }
}

fn assert_runs_bit_identical(a: &ShapedRun, b: &ShapedRun) {
    assert_eq!(a.font_key, b.font_key);
    assert_eq!(a.synthesis, b.synthesis);
    assert_eq!(a.width_pt.to_bits(), b.width_pt.to_bits());
    assert_eq!(a.ascent_pt.to_bits(), b.ascent_pt.to_bits());
    assert_eq!(a.descent_pt.to_bits(), b.descent_pt.to_bits());
    assert_eq!(a.line_gap_pt.to_bits(), b.line_gap_pt.to_bits());
    assert_glyphs_bit_identical(&a.glyphs, &b.glyphs);
    assert_eq!(a.font_spans, b.font_spans);
}

fn assert_run_slice(
    text: &str,
    runs: &[rocx_fonts::ScriptRun],
    expected_slice: &str,
    expected_rtl: bool,
    expected_script: Script,
    expected_slot: WordFontSlot,
    expected_family: &str,
) {
    let run = runs
        .iter()
        .find(|r| &text[r.byte_range.clone()] == expected_slice)
        .unwrap_or_else(|| panic!("expected run for {expected_slice:?}"));
    assert_eq!(run.bidi_level % 2 == 1, expected_rtl);
    assert_eq!(run.script, expected_script);
    assert_eq!(run.slot, expected_slot);
    assert_eq!(run.resolved_family.as_ref(), expected_family);
}

#[test]
fn segments_mixed_latin_arabic_and_emoji_deterministically() {
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Cambria"),
        east_asia: Some("Yu Gothic"),
        cs: Some("Tahoma"),
        hint: None,
    };

    let text = "Hello 😀 مرحبا 中文";
    let runs_a = segment_paragraph_runs(text, false, &spec);
    let runs_b = segment_paragraph_runs(text, false, &spec);
    assert_eq!(runs_a, runs_b);

    let mut cursor_byte = 0usize;
    let mut cursor_utf16 = 0u32;
    for run in &runs_a {
        assert_eq!(run.byte_range.start, cursor_byte);
        assert_eq!(run.utf16_start, cursor_utf16);
        let slice = &text[run.byte_range.clone()];
        let expected_utf16_len = slice.encode_utf16().count() as u32;
        assert_eq!(run.utf16_len, expected_utf16_len);
        cursor_byte = run.byte_range.end;
        cursor_utf16 += expected_utf16_len;
    }
    assert_eq!(cursor_byte, text.len());
    assert_eq!(cursor_utf16 as usize, text.encode_utf16().count());

    assert_run_slice(
        text,
        &runs_a,
        "Hello ",
        false,
        Script::Latin,
        WordFontSlot::Ascii,
        "Calibri",
    );
    assert_run_slice(
        text,
        &runs_a,
        "😀",
        false,
        Script::Common,
        WordFontSlot::HighAnsi,
        "Cambria",
    );
    assert_run_slice(
        text,
        &runs_a,
        "مرحبا",
        true,
        Script::Arabic,
        WordFontSlot::ComplexScript,
        "Tahoma",
    );
    assert_run_slice(
        text,
        &runs_a,
        "中文",
        false,
        Script::Han,
        WordFontSlot::EastAsia,
        "Yu Gothic",
    );

    // Multi-word Arabic inside an RTL paragraph stays cohesive across internal ASCII space.
    let rtl_phrase = "مرحبا بالعالم";
    let rtl_runs = segment_paragraph_runs(rtl_phrase, true, &spec);
    assert_eq!(rtl_runs.len(), 1);
    assert_run_slice(
        rtl_phrase,
        &rtl_runs,
        rtl_phrase,
        true,
        Script::Arabic,
        WordFontSlot::ComplexScript,
        "Tahoma",
    );

    // Empty paragraph segments cleanly to empty Vec.
    assert!(segment_paragraph_runs("", false, &spec).is_empty());
}

#[test]
fn harfrust_shapes_ligatures_only_when_enabled() {
    let registry = FontRegistry::new(DiscoveryMode::BundledOnly);
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        ..Default::default()
    };

    let no_liga_opts = ShapingOptions {
        font_size_pt: 12.0,
        optional_ligatures: false,
        ..Default::default()
    };
    let with_liga_opts = ShapingOptions {
        font_size_pt: 12.0,
        optional_ligatures: true,
        ..Default::default()
    };

    let text = "fi fl office";
    let without = shape_run(&registry, text, &spec, false, Script::Latin, &no_liga_opts)
        .expect("shape without ligatures");
    let with_liga = shape_run(
        &registry,
        text,
        &spec,
        false,
        Script::Latin,
        &with_liga_opts,
    )
    .expect("shape with ligatures");

    assert_eq!(without.glyphs.len(), 12);
    assert!(
        with_liga.glyphs.len() < without.glyphs.len(),
        "expected ligatures to reduce glyph count (without={}, with={})",
        without.glyphs.len(),
        with_liga.glyphs.len()
    );
    assert_ne!(without.glyphs, with_liga.glyphs);

    // Deterministic advances on repeat.
    let with_liga_again = shape_run(
        &registry,
        text,
        &spec,
        false,
        Script::Latin,
        &with_liga_opts,
    )
    .expect("shape repeat");
    assert_runs_bit_identical(&with_liga, &with_liga_again);
}

#[test]
fn faux_bold_and_faux_italic_synthesize_when_face_lacks_variant() {
    let mut registry = FontRegistry::new(DiscoveryMode::BundledOnly);
    let regular_bytes = include_bytes!("../assets/Carlito-Regular.ttf").to_vec();
    let expected_key = registry
        .register_font_bytes(Some("SingleRegularOnly"), regular_bytes, 0)
        .expect("register single regular face");

    let spec = FontFallbackSpec {
        ascii: Some("SingleRegularOnly"),
        h_ansi: Some("SingleRegularOnly"),
        ..Default::default()
    };
    let opts = ShapingOptions {
        font_size_pt: 12.0,
        bold: true,
        italic: true,
        ..Default::default()
    };
    let shaped =
        shape_run(&registry, "HO", &spec, false, Script::Latin, &opts).expect("shape faux styled");
    assert_eq!(shaped.font_key, expected_key);
    assert_eq!(
        shaped.synthesis,
        GlyphSynthesis {
            faux_bold: true,
            faux_italic: true,
        }
    );

    let h_gid = shaped.glyphs[0].glyph_id;
    let o_gid = shaped.glyphs[1].glyph_id;
    let base_h = registry
        .glyph_outline(expected_key, h_gid, 12.0)
        .expect("base H");
    let base_o = registry
        .glyph_outline(expected_key, o_gid, 12.0)
        .expect("base O");

    // Pure oblique shear (`skew_x = tan(12°)`) matches expected affine in Y-down coordinates.
    let italic_only = registry
        .glyph_outline_styled(
            expected_key,
            h_gid,
            12.0,
            GlyphSynthesis {
                faux_bold: false,
                faux_italic: true,
            },
        )
        .expect("italic-only H");
    let tan12 = 12.0_f64.to_radians().tan();
    let mut expected_italic = base_h.clone();
    expected_italic.apply_affine(Affine::skew(-tan12, 0.0));
    assert_eq!(
        italic_only.elements().len(),
        expected_italic.elements().len()
    );
    for (actual, expected) in italic_only
        .elements()
        .iter()
        .zip(expected_italic.elements().iter())
    {
        match (actual, expected) {
            (PathEl::MoveTo(a), PathEl::MoveTo(b)) | (PathEl::LineTo(a), PathEl::LineTo(b)) => {
                assert!((a.x - b.x).abs() < 1e-9 && (a.y - b.y).abs() < 1e-9);
            }
            (PathEl::QuadTo(a1, a2), PathEl::QuadTo(b1, b2)) => {
                assert!((a1.x - b1.x).abs() < 1e-9 && (a1.y - b1.y).abs() < 1e-9);
                assert!((a2.x - b2.x).abs() < 1e-9 && (a2.y - b2.y).abs() < 1e-9);
            }
            (PathEl::CurveTo(a1, a2, a3), PathEl::CurveTo(b1, b2, b3)) => {
                assert!((a1.x - b1.x).abs() < 1e-9 && (a1.y - b1.y).abs() < 1e-9);
                assert!((a2.x - b2.x).abs() < 1e-9 && (a2.y - b2.y).abs() < 1e-9);
                assert!((a3.x - b3.x).abs() < 1e-9 && (a3.y - b3.y).abs() < 1e-9);
            }
            (PathEl::ClosePath, PathEl::ClosePath) => {}
            _ => panic!("mismatched path element: {actual:?} vs {expected:?}"),
        }
    }
    assert!(italic_only.bounding_box().x1 > base_h.bounding_box().x1);

    // Faux bold expands bounding box and keeps inner counter of 'O' hollow (winding == 0 at center).
    let bold_only_o = registry
        .glyph_outline_styled(
            expected_key,
            o_gid,
            12.0,
            GlyphSynthesis {
                faux_bold: true,
                faux_italic: false,
            },
        )
        .expect("bold-only O");
    let base_o_bb = base_o.bounding_box();
    let bold_o_bb = bold_only_o.bounding_box();
    assert!(bold_o_bb.x0 < base_o_bb.x0);
    assert!(bold_o_bb.x1 > base_o_bb.x1);
    assert!(bold_o_bb.y0 < base_o_bb.y0);
    assert!(bold_o_bb.y1 > base_o_bb.y1);
    let o_center = Point::new(
        (base_o_bb.x0 + base_o_bb.x1) * 0.5,
        (base_o_bb.y0 + base_o_bb.y1) * 0.5,
    );
    assert_eq!(bold_only_o.winding(o_center), 0);

    // Combined faux bold + faux italic widens and slants the glyph outline.
    let styled_h = registry
        .glyph_outline_styled(expected_key, h_gid, 12.0, shaped.synthesis)
        .expect("styled H");
    assert!(styled_h.bounding_box().width() > base_h.bounding_box().width());
}

#[test]
fn bundled_only_shape_digest_is_deterministic_across_runs() {
    let reg_a = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let reg_b = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let meas_a = ShapedTextMeasurer::new(reg_a);
    let meas_b = ShapedTextMeasurer::new(reg_b);

    let cases = [
        (
            "Hello fi fl café Ω Д",
            FontFallbackSpec {
                ascii: Some("Calibri"),
                h_ansi: Some("Calibri"),
                ..Default::default()
            },
            false,
            Script::Latin,
            ShapingOptions {
                font_size_pt: 11.0,
                optional_ligatures: true,
                kerning_min_pt: Some(8.0),
                ..Default::default()
            },
        ),
        (
            "Century Gothic Header",
            FontFallbackSpec {
                ascii: Some("Century Gothic"),
                h_ansi: Some("Century Gothic"),
                ..Default::default()
            },
            false,
            Script::Latin,
            ShapingOptions {
                font_size_pt: 14.0,
                bold: true,
                char_scale_pct: 105.0,
                tracking_pt: 0.5,
                ..Default::default()
            },
        ),
        (
            "\u{F061}\u{F0B7}",
            FontFallbackSpec {
                ascii: Some("Symbol"),
                h_ansi: Some("Symbol"),
                ..Default::default()
            },
            false,
            Script::Common,
            ShapingOptions {
                font_size_pt: 12.0,
                ..Default::default()
            },
        ),
        (
            "Small Caps Text",
            FontFallbackSpec {
                ascii: Some("Segoe UI"),
                h_ansi: Some("Segoe UI"),
                ..Default::default()
            },
            false,
            Script::Latin,
            ShapingOptions {
                font_size_pt: 12.0,
                small_caps: true,
                italic: true,
                ..Default::default()
            },
        ),
    ];

    for (text, spec, is_rtl, script, opts) in &cases {
        let run_a = meas_a
            .shape_text(text, spec, *is_rtl, *script, opts)
            .expect("shape run A");
        let run_b = meas_b
            .shape_text(text, spec, *is_rtl, *script, opts)
            .expect("shape run B");
        assert_runs_bit_identical(&run_a, &run_b);

        // Cache hit in meas_a returns identical result.
        let run_a_cached = meas_a
            .shape_text(text, spec, *is_rtl, *script, opts)
            .expect("shape run A cached");
        assert_runs_bit_identical(&run_a, &run_a_cached);
    }
}

#[test]
fn symbol_pua_fallback_shapes_non_notdef_in_bundled_only() {
    let registry = FontRegistry::new(DiscoveryMode::BundledOnly);
    let opts = ShapingOptions {
        font_size_pt: 12.0,
        ..Default::default()
    };

    for (family, input) in [
        ("Symbol", "\u{F061}\u{F0B7}"),
        ("Symbol", "a"),
        ("Wingdings", "\u{F06C}\u{F06E}\u{F09F}\u{F0A7}"),
        ("Wingdings 2", "\u{F0A3}"),
        ("Webdings", "\u{F06E}\u{F063}"),
    ] {
        let spec = FontFallbackSpec {
            ascii: Some(family),
            h_ansi: Some(family),
            ..Default::default()
        };
        let shaped = shape_run(&registry, input, &spec, false, Script::Common, &opts)
            .unwrap_or_else(|e| panic!("expected symbol fallback for {family}: {e}"));
        assert!(!shaped.glyphs.is_empty());
        assert!(shaped.width_pt > 0.0);
        for g in &shaped.glyphs {
            assert_ne!(
                g.glyph_id, 0,
                "symbol character in {family} ({input:?}) should not shape as .notdef"
            );
        }
    }
}

#[test]
fn char_scale_tracking_small_caps_and_measurer_metrics_behave_accurately() {
    let registry = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
    let measurer = ShapedTextMeasurer::new(registry);
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        ..Default::default()
    };

    let base = measurer
        .shape_text(
            "ABC",
            &spec,
            false,
            Script::Latin,
            &ShapingOptions {
                font_size_pt: 12.0,
                ..Default::default()
            },
        )
        .expect("base ABC");

    let scaled = measurer
        .shape_text(
            "ABC",
            &spec,
            false,
            Script::Latin,
            &ShapingOptions {
                font_size_pt: 12.0,
                char_scale_pct: 150.0,
                tracking_pt: 1.0,
                ..Default::default()
            },
        )
        .expect("scaled ABC");
    let expected_width = base.width_pt * 1.5 + 3.0;
    assert!((scaled.width_pt - expected_width).abs() < 1e-9);

    // Small caps synthesis on lowercase vs uppercase.
    let upper = measurer
        .shape_text(
            "AB",
            &spec,
            false,
            Script::Latin,
            &ShapingOptions {
                font_size_pt: 12.0,
                ..Default::default()
            },
        )
        .expect("upper AB");
    let small_caps = measurer
        .shape_text(
            "ab",
            &spec,
            false,
            Script::Latin,
            &ShapingOptions {
                font_size_pt: 12.0,
                small_caps: true,
                ..Default::default()
            },
        )
        .expect("small caps ab");
    assert!(small_caps.width_pt < upper.width_pt);
    assert!((small_caps.ascent_pt - upper.ascent_pt).abs() < 1e-9);

    // Line metric overrides propagate cleanly.
    let (cg_asc, cg_desc, cg_gap) = measurer.font_line_metrics("Century Gothic", 20.0, false);
    assert!((cg_asc - 20.0 * (1989.0 / 2048.0)).abs() < 1e-9);
    assert!((cg_desc - 20.0 * (451.0 / 2048.0)).abs() < 1e-9);
    assert_eq!(cg_gap, 0.0);

    let (cg_b_asc, cg_b_desc, _) = measurer.font_line_metrics("Century Gothic", 20.0, true);
    assert!((cg_b_asc - 20.0 * (2032.0 / 2048.0)).abs() < 1e-9);
    assert!((cg_b_desc - 20.0 * (451.0 / 2048.0)).abs() < 1e-9);

    let space_w = measurer.space_width_pt("Calibri", 12.0);
    assert!(space_w > 0.0 && space_w < 12.0);

    // Paragraph byte limit enforced.
    let huge = "a".repeat(MAX_PARAGRAPH_SHAPE_BYTES + 1);
    let err = measurer
        .shape_text(
            &huge,
            &spec,
            false,
            Script::Latin,
            &ShapingOptions {
                font_size_pt: 12.0,
                ..Default::default()
            },
        )
        .expect_err("oversized paragraph must fail");
    assert!(matches!(err, FontError::ResourceLimitExceeded(_)));
}

#[test]
fn otf_faux_bold_kerning_utf16_clusters_and_lru_bounds_work() {
    let mut registry = FontRegistry::new(DiscoveryMode::BundledOnly);
    let otf_bytes = include_bytes!("../assets/TeXGyreAdventor-Regular.otf").to_vec();
    let otf_key = registry
        .register_font_bytes(Some("SingleOtfRegular"), otf_bytes, 0)
        .expect("register OTF regular");

    let otf_spec = FontFallbackSpec {
        ascii: Some("SingleOtfRegular"),
        h_ansi: Some("SingleOtfRegular"),
        ..Default::default()
    };
    let otf_shaped = shape_run(
        &registry,
        "O",
        &otf_spec,
        false,
        Script::Latin,
        &ShapingOptions {
            font_size_pt: 14.0,
            bold: true,
            ..Default::default()
        },
    )
    .expect("shape OTF O");
    assert!(otf_shaped.synthesis.faux_bold);
    let otf_o_gid = otf_shaped.glyphs[0].glyph_id;
    let base_otf_o = registry
        .glyph_outline(otf_key, otf_o_gid, 14.0)
        .expect("base OTF O");
    let bold_otf_o = registry
        .glyph_outline_styled(otf_key, otf_o_gid, 14.0, otf_shaped.synthesis)
        .expect("bold OTF O");
    let base_bb = base_otf_o.bounding_box();
    let bold_bb = bold_otf_o.bounding_box();
    assert!(bold_bb.x0 < base_bb.x0 && bold_bb.x1 > base_bb.x1);
    let center = Point::new(
        (base_bb.x0 + base_bb.x1) * 0.5,
        (base_bb.y0 + base_bb.y1) * 0.5,
    );
    assert_eq!(bold_otf_o.winding(center), 0);

    // UTF-16 cluster indices track surrogate pairs (`😀` = 2 UTF-16 units).
    let calibri_spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        ..Default::default()
    };
    let emoji_clusters = shape_run(
        &registry,
        "A😀B",
        &calibri_spec,
        false,
        Script::Latin,
        &ShapingOptions {
            font_size_pt: 12.0,
            ..Default::default()
        },
    )
    .expect("shape A😀B");
    let clusters: Vec<u32> = emoji_clusters
        .glyphs
        .iter()
        .map(|g| g.cluster_utf16)
        .collect();
    assert_eq!(clusters, vec![0, 1, 3]);

    // Kerning activates only when `font_size_pt >= kerning_min_pt`.
    let cambria_spec = FontFallbackSpec {
        ascii: Some("Cambria"),
        h_ansi: Some("Cambria"),
        ..Default::default()
    };
    let unkerned = shape_run(
        &registry,
        "AVAWTo",
        &cambria_spec,
        false,
        Script::Latin,
        &ShapingOptions {
            font_size_pt: 12.0,
            kerning_min_pt: Some(14.0),
            ..Default::default()
        },
    )
    .expect("unkerned AVAWTo");
    let kerned = shape_run(
        &registry,
        "AVAWTo",
        &cambria_spec,
        false,
        Script::Latin,
        &ShapingOptions {
            font_size_pt: 12.0,
            kerning_min_pt: Some(10.0),
            ..Default::default()
        },
    )
    .expect("kerned AVAWTo");
    assert!(kerned.width_pt < unkerned.width_pt);

    // Bounded LRU cache never exceeds configured capacity.
    let bounded_measurer = ShapedTextMeasurer::with_capacity(Arc::new(registry), 2);
    for word in ["alpha", "beta", "gamma", "alpha", "delta"] {
        bounded_measurer
            .shape_text(
                word,
                &calibri_spec,
                false,
                Script::Latin,
                &ShapingOptions::default(),
            )
            .expect("cached shape");
    }
    assert_eq!(bounded_measurer.cache_len(), 2);

    // Sub-run fallback splits cleanly when primary face lacks a glyph (`Century Gothic` -> Cyrillic `Д`)
    // and preserves per-span font identity in `font_spans`.
    let cg_spec = FontFallbackSpec {
        ascii: Some("Century Gothic"),
        h_ansi: Some("Century Gothic"),
        ..Default::default()
    };
    let mixed = bounded_measurer
        .shape_text(
            "AД",
            &cg_spec,
            false,
            Script::Latin,
            &ShapingOptions {
                font_size_pt: 12.0,
                ..Default::default()
            },
        )
        .expect("mixed AД fallback");
    assert_eq!(mixed.glyphs.len(), 2);
    assert_ne!(mixed.glyphs[0].glyph_id, 0);
    assert_ne!(mixed.glyphs[1].glyph_id, 0);
    assert!(mixed.font_spans.len() >= 2);
    assert_ne!(mixed.font_spans[0].font_key, mixed.font_spans[1].font_key);
    assert_eq!(
        mixed.font_spans,
        vec![
            ShapedFontSpan {
                glyph_start: 0,
                glyph_end: 1,
                font_key: mixed.font_spans[0].font_key,
                synthesis: mixed.font_spans[0].synthesis,
            },
            ShapedFontSpan {
                glyph_start: 1,
                glyph_end: 2,
                font_key: mixed.font_spans[1].font_key,
                synthesis: mixed.font_spans[1].synthesis,
            },
        ]
    );
}

#[test]
fn segment_paragraph_runs_handles_200k_trailing_spaces_linearly_and_keeps_common_base_marks() {
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Cambria"),
        east_asia: Some("Yu Gothic"),
        cs: Some("Tahoma"),
        hint: None,
    };

    // 1. O(n) scaling guard: East Asia char followed by 200_000 ASCII spaces completes rapidly.
    let mut big = String::with_capacity(200_004);
    big.push('中');
    for _ in 0..200_000 {
        big.push(' ');
    }
    let start = std::time::Instant::now();
    let big_runs = segment_paragraph_runs(&big, false, &spec);
    let elapsed = start.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "segmentation of 200_000 trailing spaces took too long: {elapsed:?}"
    );
    assert_eq!(big_runs.len(), 2);
    assert_eq!(&big[big_runs[0].byte_range.clone()], "中");
    assert_eq!(big_runs[1].slot, WordFontSlot::Ascii);
    assert_eq!(big_runs[1].utf16_len, 200_000);

    // 2. Latin followed by ideographic spaces also completes linearly.
    let mut ea_spaces = String::from("a");
    for _ in 0..50_000 {
        ea_spaces.push('\u{3000}');
    }
    let ea_runs = segment_paragraph_runs(&ea_spaces, false, &spec);
    assert_eq!(ea_runs.len(), 2);
    assert_eq!(ea_runs[1].slot, WordFontSlot::EastAsia);

    // 3. Combining marks and variation selectors stay attached to Script::Common bases.
    let emoji_vs = "Hello 😀\u{FE0F}";
    let emoji_runs = segment_paragraph_runs(emoji_vs, false, &spec);
    assert_eq!(emoji_runs.len(), 2);
    assert_run_slice(
        emoji_vs,
        &emoji_runs,
        "😀\u{FE0F}",
        false,
        Script::Common,
        WordFontSlot::HighAnsi,
        "Cambria",
    );

    let dash_mark = "Hello —\u{0301}";
    let dash_runs = segment_paragraph_runs(dash_mark, false, &spec);
    assert_eq!(dash_runs.len(), 2);
    assert_run_slice(
        dash_mark,
        &dash_runs,
        "—\u{0301}",
        false,
        Script::Common,
        WordFontSlot::HighAnsi,
        "Cambria",
    );
}

#[test]
fn shape_run_slot_alignment_custom_fallback_cap_and_small_caps_combining_marks() {
    let mut registry = FontRegistry::new(DiscoveryMode::BundledOnly);

    // Register 24 custom fonts; none should hijack Calibri or starve bundled fallback within MAX_FALLBACK_CHAIN.
    let custom_bytes = include_bytes!("../assets/Selawik-Regular.ttf");
    for idx in 0..24 {
        let name = format!("CustomNoHijack-{idx:02}");
        registry
            .register_font_bytes(Some(&name), custom_bytes.to_vec(), 0)
            .expect("register custom font");
    }

    let calibri_resolved = registry
        .resolve(&FontResolveQuery {
            family: "Calibri",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("Calibri");
    let cambria_resolved = registry
        .resolve(&FontResolveQuery {
            family: "Cambria",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("Cambria");
    let lib_sans_resolved = registry
        .resolve(&FontResolveQuery {
            family: "Liberation Sans",
            weight: FontWeight::NORMAL,
            italic: false,
            fallback_chain: &[],
        })
        .expect("Liberation Sans");

    // 1. shape_run slot selection aligns with segment_paragraph_runs for HighAnsi accented/symbol chars.
    let mixed_spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Cambria"),
        ..Default::default()
    };
    let ascii_shaped = shape_run(
        &registry,
        "a",
        &mixed_spec,
        false,
        Script::Latin,
        &ShapingOptions::default(),
    )
    .expect("ascii a");
    assert_eq!(ascii_shaped.font_key, calibri_resolved.key);

    let high_ansi_shaped = shape_run(
        &registry,
        "é",
        &mixed_spec,
        false,
        Script::Latin,
        &ShapingOptions::default(),
    )
    .expect("high ansi é");
    assert_eq!(high_ansi_shaped.font_key, cambria_resolved.key);

    let symbol_h_ansi_spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Symbol"),
        ..Default::default()
    };
    let pua_bullet = shape_run(
        &registry,
        "\u{F0B7}",
        &symbol_h_ansi_spec,
        false,
        Script::Common,
        &ShapingOptions::default(),
    )
    .expect("Symbol PUA bullet via hAnsi");
    assert_ne!(pua_bullet.glyphs[0].glyph_id, 0);
    assert_eq!(pua_bullet.font_key, calibri_resolved.key);

    let symbol_only_h_ansi_spec = FontFallbackSpec {
        h_ansi: Some("Symbol"),
        ..Default::default()
    };
    let pua_bullet_bundled = shape_run(
        &registry,
        "\u{F0B7}",
        &symbol_only_h_ansi_spec,
        false,
        Script::Common,
        &ShapingOptions::default(),
    )
    .expect("Symbol PUA bullet via hAnsi-only fallback");
    assert_ne!(pua_bullet_bundled.glyphs[0].glyph_id, 0);
    assert_eq!(pua_bullet_bundled.font_key, lib_sans_resolved.key);

    // 2. Unrequested custom fonts never hijack bundled fallback when primary family is missing.
    let missing_spec = FontFallbackSpec {
        ascii: Some("MissingPrimaryFont"),
        h_ansi: Some("MissingPrimaryFont"),
        ..Default::default()
    };
    let fallback_shaped = shape_run(
        &registry,
        "Hello",
        &missing_spec,
        false,
        Script::Latin,
        &ShapingOptions::default(),
    )
    .expect("bundled fallback despite 24 custom faces");
    assert_eq!(fallback_shaped.font_key, calibri_resolved.key);

    // 3. Synthetic small caps keeps decomposed combining marks attached to lowercase base letters.
    let single_spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        ..Default::default()
    };
    let decomposed_sc = shape_run(
        &registry,
        "e\u{0301}",
        &single_spec,
        false,
        Script::Latin,
        &ShapingOptions {
            font_size_pt: 12.0,
            small_caps: true,
            ..Default::default()
        },
    )
    .expect("small caps e+combining acute");
    let upper_scaled = shape_run(
        &registry,
        "E\u{0301}",
        &single_spec,
        false,
        Script::Latin,
        &ShapingOptions {
            font_size_pt: 12.0 * 0.8,
            ..Default::default()
        },
    )
    .expect("scaled uppercase E+combining acute");
    assert_eq!(decomposed_sc.glyphs.len(), upper_scaled.glyphs.len());
    for (a, b) in decomposed_sc.glyphs.iter().zip(upper_scaled.glyphs.iter()) {
        assert_eq!(a.glyph_id, b.glyph_id);
        assert_eq!(a.x_advance_pt.to_bits(), b.x_advance_pt.to_bits());
        assert_eq!(a.x_offset_pt.to_bits(), b.x_offset_pt.to_bits());
        assert_eq!(a.y_offset_pt.to_bits(), b.y_offset_pt.to_bits());
    }
}

#[test]
fn all_caps_shaping_matches_uppercase_preserves_clusters_and_caches_distinctly() {
    let mut registry = FontRegistry::new(DiscoveryMode::BundledOnly);
    let regular_bytes = include_bytes!("../assets/Carlito-Regular.ttf").to_vec();
    registry
        .register_font_bytes(Some("TestCarlito"), regular_bytes, 0)
        .expect("register Carlito");

    let spec = FontFallbackSpec {
        ascii: Some("TestCarlito"),
        h_ansi: Some("TestCarlito"),
        ..Default::default()
    };

    let measurer = ShapedTextMeasurer::new(Arc::new(registry));
    let normal_opts = ShapingOptions {
        font_size_pt: 12.0,
        ..Default::default()
    };
    let all_caps_opts = ShapingOptions {
        font_size_pt: 12.0,
        all_caps: true,
        ..Default::default()
    };

    let mixed_normal = measurer
        .shape_text("Introduction", &spec, false, Script::Latin, &normal_opts)
        .expect("shape normal mixed case");
    let mixed_caps = measurer
        .shape_text("Introduction", &spec, false, Script::Latin, &all_caps_opts)
        .expect("shape all_caps mixed case");
    let explicit_upper = measurer
        .shape_text("INTRODUCTION", &spec, false, Script::Latin, &normal_opts)
        .expect("shape explicit uppercase");

    assert_ne!(
        mixed_normal.glyphs[1].glyph_id,
        mixed_caps.glyphs[1].glyph_id
    );
    assert_eq!(mixed_caps.glyphs.len(), explicit_upper.glyphs.len());
    assert!((mixed_caps.width_pt - explicit_upper.width_pt).abs() < 1e-9);
    for (a, b) in mixed_caps.glyphs.iter().zip(explicit_upper.glyphs.iter()) {
        assert_eq!(a.glyph_id, b.glyph_id);
        assert_eq!(a.x_advance_pt.to_bits(), b.x_advance_pt.to_bits());
    }

    // Multi-char uppercase expansion ("ß" -> "SS") stays within source UTF-16 clusters 0..6.
    let eszett = measurer
        .shape_text("straße", &spec, false, Script::Latin, &all_caps_opts)
        .expect("shape eszett all_caps");
    assert_eq!(eszett.glyphs.len(), 7);
    let mut prev_cluster = 0u32;
    for g in &eszett.glyphs {
        assert!(g.cluster_utf16 >= prev_cluster);
        assert!(g.cluster_utf16 < 6);
        prev_cluster = g.cluster_utf16;
    }

    // `all_caps` takes precedence over `small_caps`.
    let both_caps = measurer
        .shape_text(
            "Introduction",
            &spec,
            false,
            Script::Latin,
            &ShapingOptions {
                font_size_pt: 12.0,
                small_caps: true,
                all_caps: true,
                ..Default::default()
            },
        )
        .expect("shape both small_caps and all_caps");
    assert!((both_caps.width_pt - explicit_upper.width_pt).abs() < 1e-9);
    assert_eq!(both_caps.glyphs.len(), explicit_upper.glyphs.len());
    for (a, b) in both_caps.glyphs.iter().zip(explicit_upper.glyphs.iter()) {
        assert_eq!(a.glyph_id, b.glyph_id);
        assert_eq!(a.x_advance_pt.to_bits(), b.x_advance_pt.to_bits());
    }
}
