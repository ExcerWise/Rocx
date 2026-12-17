use super::*;

#[test]
fn opentype_features_and_variable_axes_shape_inspect_and_cache_deterministically() {
    let registry = FontRegistry::new(DiscoveryMode::BundledOnly);
    assert_carlito_and_opentype_features(&registry);
    assert_variable_shaping_and_caching(registry);

    // Touch FontResolveQuery & FontWeight imports used by test cleanly.
    let _ = FontResolveQuery {
        family: "Carlito",
        weight: FontWeight::NORMAL,
        italic: false,
        fallback_chain: &[],
    };
}

#[test]
fn opentype_features_edge_cases_and_variation_bounds() {
    use crate::{FontError, FontKey};

    let reg = FontRegistry::new(DiscoveryMode::BundledOnly);
    let missing = reg.inspect_font_capabilities("  NonExistentFamily  ");
    assert_eq!(missing.family, "NonExistentFamily");
    assert!(missing.open_type_features.is_empty());
    assert!(missing.variation_axes.is_empty());
    assert!(missing.named_instances.is_empty());
    assert!(
        reg.glyph_outline_with_variations(FontKey(u64::MAX), 1, 12.0, &[])
            .is_none()
    );
    assert!(
        reg.glyph_outline_with_variations(FontKey(u64::MAX), 1, f32::NAN, &[])
            .is_none()
    );

    let all_lig_variants = [
        (OpenTypeLigatures::None, [0, 0, 0, 0]),
        (OpenTypeLigatures::Standard, [1, 0, 0, 0]),
        (OpenTypeLigatures::Contextual, [0, 1, 0, 0]),
        (OpenTypeLigatures::Historical, [0, 0, 1, 0]),
        (OpenTypeLigatures::Discretional, [0, 0, 0, 1]),
        (OpenTypeLigatures::StandardContextual, [1, 1, 0, 0]),
        (OpenTypeLigatures::StandardHistorical, [1, 0, 1, 0]),
        (OpenTypeLigatures::ContextualHistorical, [0, 1, 1, 0]),
        (OpenTypeLigatures::StandardDiscretional, [1, 0, 0, 1]),
        (OpenTypeLigatures::ContextualDiscretional, [0, 1, 0, 1]),
        (OpenTypeLigatures::HistoricalDiscretional, [0, 0, 1, 1]),
        (
            OpenTypeLigatures::StandardContextualHistorical,
            [1, 1, 1, 0],
        ),
        (
            OpenTypeLigatures::StandardContextualDiscretional,
            [1, 1, 0, 1],
        ),
        (
            OpenTypeLigatures::StandardHistoricalDiscretional,
            [1, 0, 1, 1],
        ),
        (
            OpenTypeLigatures::ContextualHistoricalDiscretional,
            [0, 1, 1, 1],
        ),
        (OpenTypeLigatures::All, [1, 1, 1, 1]),
    ];
    for (variant, expected) in all_lig_variants {
        let opts = ShapingOptions {
            opentype: OpenTypeFeatureSettings {
                ligatures: Some(variant),
                num_form: OpenTypeNumForm::Lining,
                num_spacing: OpenTypeNumSpacing::Proportional,
                contextual_alternates: Some(true),
                stylistic_sets: 1 << 19, // ss20
            },
            ..ShapingOptions::default()
        };
        let feats = build_opentype_features(&opts, true);
        for (tag, val) in [b"liga", b"clig", b"hlig", b"dlig"]
            .into_iter()
            .zip(expected)
        {
            assert!(
                feats
                    .iter()
                    .any(|f| f.tag == harfrust::Tag::new(tag) && f.value == val)
            );
        }
        assert!(
            feats
                .iter()
                .any(|f| f.tag == harfrust::Tag::new(b"lnum") && f.value == 1)
        );
        assert!(
            feats
                .iter()
                .any(|f| f.tag == harfrust::Tag::new(b"pnum") && f.value == 1)
        );
        assert!(
            feats
                .iter()
                .any(|f| f.tag == harfrust::Tag::new(b"ss20") && f.value == 1)
        );
        assert!(
            feats
                .iter()
                .any(|f| f.tag == harfrust::Tag::new(b"smcp") && f.value == 1)
        );
    }

    let many = vec![FontVariationCoord::new(*b"wght", 400.0).unwrap(); 10];
    let mut opts = ShapingOptions::default();
    opts.with_variations(&many);
    assert_eq!(opts.active_variations().len(), 8);

    opts.variations[0] = FontVariationCoord {
        tag: *b"wght",
        value: f32::NAN,
    };
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        ..Default::default()
    };
    assert!(matches!(
        shape_run(&reg, "A", &spec, false, Script::Latin, &opts),
        Err(FontError::Contract(_))
    ));

    let measurer = ShapedTextMeasurer::new(Arc::new(reg));
    let mut opts_p0 = ShapingOptions::default();
    opts_p0.with_variations(&[FontVariationCoord::new(*b"wght", 0.0).unwrap()]);
    let mut opts_n0 = ShapingOptions::default();
    opts_n0.with_variations(&[FontVariationCoord::new(*b"wght", -0.0).unwrap()]);
    let _ = measurer
        .shape_text("A", &spec, false, Script::Latin, &opts_p0)
        .unwrap();
    let _ = measurer
        .shape_text("A", &spec, false, Script::Latin, &opts_n0)
        .unwrap();
    assert_eq!(measurer.cache_len(), 1);
}

#[test]
fn shape_run_preloaded_charmaps_and_cached_shaper_produce_identical_output() {
    let reg = FontRegistry::new(DiscoveryMode::BundledOnly);
    let spec = FontFallbackSpec {
        ascii: Some("Consolas"),
        h_ansi: Some("Calibri"),
        cs: Some("Segoe UI"),
        ..Default::default()
    };
    let opts = ShapingOptions {
        font_size_pt: 11.0,
        ..ShapingOptions::default()
    };
    let first = shape_run(
        &reg,
        "Hello\u{200B} World 123",
        &spec,
        false,
        Script::Latin,
        &opts,
    )
    .expect("first shape");
    let second = shape_run(
        &reg,
        "Hello\u{200B} World 123",
        &spec,
        false,
        Script::Latin,
        &opts,
    )
    .expect("cached harfrust shape");
    assert_eq!(first, second);
    assert!(first.glyphs.len() >= 10);
    assert!(!first.font_spans.is_empty());
}

#[test]
fn hangul_system_fallbacks_route_to_korean_font_chain() {
    let expected = [
        "Malgun Gothic",
        "Apple SD Gothic Neo",
        "Noto Sans CJK KR",
        "Noto Sans KR",
        "NanumGothic",
        "Batang",
        "Gulim",
        "Dotum",
        "UnDotum",
    ];
    let fallbacks = system_fallbacks_for(Script::Hangul, None);
    assert_eq!(fallbacks, SYSTEM_HANGUL_FALLBACKS);
    assert_eq!(fallbacks, &expected);
    assert!(fallbacks.contains(&"Malgun Gothic"));
    assert!(fallbacks.contains(&"Apple SD Gothic Neo"));
    assert!(fallbacks.contains(&"Noto Sans CJK KR"));

    assert_eq!(system_fallbacks_for(Script::Han, None), SYSTEM_EA_FALLBACKS);
    assert_eq!(
        system_fallbacks_for(Script::Hiragana, None),
        SYSTEM_EA_FALLBACKS
    );
    assert_eq!(
        system_fallbacks_for(Script::Katakana, None),
        SYSTEM_EA_FALLBACKS
    );
    assert_eq!(
        system_fallbacks_for(
            Script::Hangul,
            Some(crate::symbol::SymbolEncoding::Wingdings)
        ),
        SYSTEM_SYMBOL_FALLBACKS
    );
}

#[test]
fn hangul_shape_text_resolves_system_glyphs_and_bundled_fallback_is_deterministic() {
    let spec = FontFallbackSpec::default();
    let opts = ShapingOptions {
        font_size_pt: 11.0,
        ..ShapingOptions::default()
    };
    let text = "한글 테스트";

    let bundled_reg = FontRegistry::new(DiscoveryMode::BundledOnly);
    let bundled_run = shape_run(&bundled_reg, text, &spec, false, Script::Hangul, &opts)
        .expect("bundled-only Hangul shape_run should not panic or fail");
    let bundled_measurer = ShapedTextMeasurer::new(Arc::new(bundled_reg));
    let bundled_first = bundled_measurer
        .shape_text(text, &spec, false, Script::Hangul, &opts)
        .expect("bundled-only Hangul shape_text should succeed");
    let bundled_second = bundled_measurer
        .shape_text(text, &spec, false, Script::Hangul, &opts)
        .expect("bundled-only Hangul cached shape_text should succeed");
    assert_eq!(bundled_run, bundled_first);
    assert_eq!(bundled_first, bundled_second);
    assert_eq!(bundled_first.glyphs.len(), text.chars().count());

    let sys_reg = FontRegistry::new(DiscoveryMode::BundledAndSystem);
    let has_system_korean_font = [
        "Malgun Gothic",
        "Apple SD Gothic Neo",
        "Noto Sans CJK KR",
        "Noto Sans KR",
        "NanumGothic",
    ]
    .iter()
    .any(|&family| {
        sys_reg
            .resolve(&FontResolveQuery {
                family,
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .is_some()
    });

    let sys_run = shape_run(&sys_reg, text, &spec, false, Script::Hangul, &opts)
        .expect("system Hangul shape_run should succeed");
    let sys_measurer = ShapedTextMeasurer::new(Arc::new(sys_reg));
    let sys_measured = sys_measurer
        .shape_text(text, &spec, false, Script::Hangul, &opts)
        .expect("system Hangul shape_text should succeed");
    assert_eq!(sys_run, sys_measured);
    assert_eq!(sys_run.glyphs.len(), text.chars().count());

    if has_system_korean_font {
        assert!(
            sys_run.glyphs.iter().all(|g| g.glyph_id != 0),
            "expected non-zero glyph IDs for Hangul when system Korean font is installed, got {:?}",
            sys_run.glyphs
        );
    }
}

#[test]
fn missing_latin_font_uses_classified_substitute_instead_of_cs_hijack() {
    for mode in [DiscoveryMode::BundledOnly, DiscoveryMode::BundledAndSystem] {
        let reg = FontRegistry::new(mode);
        let sans_spec = FontFallbackSpec {
            ascii: Some("Vestas Sans Standard"),
            h_ansi: Some("Vestas Sans Standard"),
            east_asia: Some("Calibri"),
            cs: Some("Times New Roman"),
            hint: None,
        };
        let run = shape_run(
            &reg,
            "Hello world",
            &sans_spec,
            false,
            Script::Latin,
            &ShapingOptions {
                font_size_pt: 12.0,
                ..ShapingOptions::default()
            },
        )
        .expect("missing sans shape");
        let expected_sans = if mode == DiscoveryMode::BundledOnly {
            reg.resolve(&FontResolveQuery {
                family: "Carlito",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Carlito")
            .key
        } else {
            reg.resolve(&FontResolveQuery {
                family: "Calibri",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Calibri")
            .key
        };
        assert_eq!(
            run.font_key, expected_sans,
            "missing Vestas Sans Standard must resolve to sans substitute in {mode:?}, not Times New Roman"
        );

        // Missing serif with sans w:cs still resolves to serif substitute.
        let serif_spec = FontFallbackSpec {
            ascii: Some("Custom Serif Pro"),
            h_ansi: Some("Custom Serif Pro"),
            east_asia: None,
            cs: Some("Arial"),
            hint: None,
        };
        let serif_run = shape_run(
            &reg,
            "Serif text",
            &serif_spec,
            false,
            Script::Latin,
            &ShapingOptions::default(),
        )
        .expect("missing serif shape");
        let serif_expected = if mode == DiscoveryMode::BundledOnly {
            reg.resolve(&FontResolveQuery {
                family: "Liberation Serif",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Liberation Serif")
            .key
        } else {
            reg.resolve(&FontResolveQuery {
                family: "Times New Roman",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Times New Roman")
            .key
        };
        assert_eq!(serif_run.font_key, serif_expected);

        // Missing monospace resolves to monospace substitute.
        let mono_spec = FontFallbackSpec {
            ascii: Some("Unknown Mono"),
            h_ansi: Some("Unknown Mono"),
            east_asia: None,
            cs: Some("Times New Roman"),
            hint: None,
        };
        let mono_run = shape_run(
            &reg,
            "code()",
            &mono_spec,
            false,
            Script::Latin,
            &ShapingOptions::default(),
        )
        .expect("missing mono shape");
        let mono_expected = if mode == DiscoveryMode::BundledOnly {
            reg.resolve(&FontResolveQuery {
                family: "Liberation Mono",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Liberation Mono")
            .key
        } else {
            reg.resolve(&FontResolveQuery {
                family: "Courier New",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Courier New")
            .key
        };
        assert_eq!(mono_run.font_key, mono_expected);

        // Missing bold sans resolves bold sans face.
        let bold_spec = FontFallbackSpec {
            ascii: Some("Vestas Sans Bold"),
            h_ansi: Some("Vestas Sans Bold"),
            cs: Some("Times New Roman"),
            ..Default::default()
        };
        let bold_run = shape_run(
            &reg,
            "Heading",
            &bold_spec,
            false,
            Script::Latin,
            &ShapingOptions {
                font_size_pt: 14.0,
                bold: true,
                ..ShapingOptions::default()
            },
        )
        .expect("missing bold sans shape");
        let expected_bold_sans = if mode == DiscoveryMode::BundledOnly {
            reg.resolve(&FontResolveQuery {
                family: "Carlito",
                weight: FontWeight::BOLD,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Carlito bold")
            .key
        } else {
            reg.resolve(&FontResolveQuery {
                family: "Calibri",
                weight: FontWeight::BOLD,
                italic: false,
                fallback_chain: &[],
            })
            .expect("Calibri bold")
            .key
        };
        assert_eq!(bold_run.font_key, expected_bold_sans);

        // ComplexScript still prioritizes w:cs.
        let cs_run = shape_run(
            &reg,
            "שלום",
            &FontFallbackSpec {
                ascii: Some("Vestas Sans Standard"),
                h_ansi: Some("Vestas Sans Standard"),
                cs: Some("Times New Roman"),
                ..Default::default()
            },
            true,
            Script::Hebrew,
            &ShapingOptions::default(),
        )
        .expect("CS shape");
        assert_ne!(cs_run.font_key, expected_sans);
    }
}

#[test]
fn compute_line_metrics_uses_win_ascent_unless_use_typo_metrics_is_set() {
    use super::super::{FontKey, FontRef, ResolvedFace, compute_line_metrics};
    let dummy_face = ResolvedFace {
        key: FontKey(0),
        family: "SyntheticCalibrated".into(),
        faux_bold: false,
        faux_italic: false,
        metric_scale_to_requested: None,
    };

    // USE_TYPO_METRICS (0x0080) clear: mirrors Calibri/Word (usWinAscent/usWinDescent + gap).
    let bytes_win = build_synthetic_var_sfnt_with_os2(
        sfnt_build_os2_with_metrics(0x0040, 950, 250),
        (750, -250, 220),
    );
    let font_win = FontRef::from_index(&bytes_win, 0).expect("font_win");
    let (asc_w, desc_w, gap_w) = compute_line_metrics(
        &font_win,
        &dummy_face,
        "SyntheticCalibrated",
        400,
        12.0,
        1000,
    );
    assert!((asc_w - 11.4).abs() < 1e-6);
    assert!((desc_w - 3.0).abs() < 1e-6);
    assert!((gap_w - 0.24).abs() < 1e-6);
    assert!(((asc_w + desc_w + gap_w) - 14.64).abs() < 1e-6);

    // USE_TYPO_METRICS (0x0080) set: falls back to hhea vertical metrics.
    let bytes_typo = build_synthetic_var_sfnt_with_os2(
        sfnt_build_os2_with_metrics(0x00C0, 950, 250),
        (750, -250, 220),
    );
    let font_typo = FontRef::from_index(&bytes_typo, 0).expect("font_typo");
    let (asc_t, desc_t, gap_t) = compute_line_metrics(
        &font_typo,
        &dummy_face,
        "SyntheticCalibrated",
        400,
        12.0,
        1000,
    );
    assert!((asc_t - 9.0).abs() < 1e-6);
    assert!((desc_t - 3.0).abs() < 1e-6);
    assert!((gap_t - 2.64).abs() < 1e-6);
}

#[test]
fn vertical_shaping_produces_negative_y_advances_and_nonzero_vertical_advance() {
    let reg = FontRegistry::new(DiscoveryMode::BundledOnly);
    let spec = FontFallbackSpec {
        ascii: Some("Carlito"),
        east_asia: Some("Carlito"),
        ..Default::default()
    };
    let horz_opts = ShapingOptions {
        font_size_pt: 12.0,
        ..Default::default()
    };
    let vert_opts = ShapingOptions {
        font_size_pt: 12.0,
        vertical: true,
        ..Default::default()
    };
    let horz =
        shape_run(&reg, "ABC", &spec, false, Script::Latin, &horz_opts).expect("horizontal shape");
    let vert =
        shape_run(&reg, "ABC", &spec, false, Script::Latin, &vert_opts).expect("vertical shape");
    assert_eq!(horz.vertical_advance_pt(), 0.0);
    assert!(!horz.is_vertical);
    assert!(horz.width_pt > 0.0);
    assert!(vert.is_vertical);
    assert_eq!(vert.width_pt, 0.0);
    assert!(vert.vertical_advance_pt() > 0.0);
    assert_eq!(vert.glyphs.len(), 3);
    for g in &vert.glyphs {
        assert!(
            g.y_advance_pt < 0.0,
            "expected negative y_advance_pt, got {g:?}"
        );
    }
    // Horizontal and vertical GIDs match on Carlito (no GSUB `vert`), so Tr fallback triggers.
    assert!(!font_substitutes_vert(
        &reg,
        &spec,
        'A',
        Script::Latin,
        &horz_opts
    ));
}

#[test]
fn gsub_vert_feature_substitutes_glyph_and_isolates_cache_keys() {
    let mut reg = FontRegistry::new(DiscoveryMode::BundledOnly);
    reg.register_font_bytes(None, build_synthetic_vert_gsub_sfnt(), 0)
        .expect("register SyntheticVert");
    let spec = FontFallbackSpec {
        ascii: Some("SyntheticVert"),
        h_ansi: Some("SyntheticVert"),
        east_asia: Some("SyntheticVert"),
        ..Default::default()
    };
    let horz_opts = ShapingOptions {
        font_size_pt: 12.0,
        ..Default::default()
    };
    let vert_opts = ShapingOptions {
        font_size_pt: 12.0,
        vertical: true,
        ..Default::default()
    };
    let vrt2_opts = ShapingOptions {
        font_size_pt: 12.0,
        vertical: true,
        use_vrt2: true,
        ..Default::default()
    };

    assert!(font_substitutes_vert(
        &reg,
        &spec,
        '「',
        Script::Han,
        &horz_opts
    ));
    let h_run = shape_run(&reg, "「", &spec, false, Script::Han, &horz_opts).expect("h");
    let v_run = shape_run(&reg, "「", &spec, false, Script::Han, &vert_opts).expect("v");
    assert_eq!(h_run.glyphs[0].glyph_id, 1);
    assert_eq!(v_run.glyphs[0].glyph_id, 2);

    let measurer = ShapedTextMeasurer::new(Arc::new(reg));
    assert!(measurer.supports_vert_subst('「', &spec, Script::Han, &horz_opts));
    let m_h = measurer
        .shape_text("「", &spec, false, Script::Han, &horz_opts)
        .unwrap();
    let m_v = measurer
        .shape_text("「", &spec, false, Script::Han, &vert_opts)
        .unwrap();
    let m_v2 = measurer
        .shape_text("「", &spec, false, Script::Han, &vrt2_opts)
        .unwrap();
    assert_eq!(measurer.cache_len(), 3);
    assert_eq!(m_h.glyphs[0].glyph_id, 1);
    assert_eq!(m_v.glyphs[0].glyph_id, 2);
    assert_eq!(m_v2.glyphs[0].glyph_id, 2);
}
