use super::{GridConfig, RulerTabAlignment, UiThemePreference, VisualAidFlags};

#[test]
fn editor_mode_size_and_roundtrip_parsing() {
    use super::EditorMode;

    assert_eq!(std::mem::size_of::<EditorMode>(), 1);
    assert_eq!(EditorMode::default(), EditorMode::Editing);
    assert_eq!(EditorMode::Editing.as_str(), "editing");
    assert_eq!(EditorMode::Reviewing.as_str(), "reviewing");
    assert_eq!(EditorMode::Viewing.as_str(), "viewing");

    for (raw, expected) in [
        ("editing", Some(EditorMode::Editing)),
        ("Editing", Some(EditorMode::Editing)),
        ("reviewing", Some(EditorMode::Reviewing)),
        ("Reviewing", Some(EditorMode::Reviewing)),
        ("viewing", Some(EditorMode::Viewing)),
        ("Viewing", Some(EditorMode::Viewing)),
        ("", None),
        ("edit", None),
        ("readOnly", None),
    ] {
        assert_eq!(EditorMode::parse_str(raw), expected, "raw={raw}");
    }
}

#[test]
fn m14_contract_types_validate_and_sanitize_cleanly() {
    assert_eq!(UiThemePreference::default(), UiThemePreference::System);
    assert_eq!(RulerTabAlignment::default(), RulerTabAlignment::Left);
    assert_eq!(
        VisualAidFlags::default(),
        VisualAidFlags {
            dark_canvas: false,
            show_gridlines: false,
            snap_to_grid: false,
            show_baseline_grid: false,
            show_boundaries: false,
        }
    );

    let valid = GridConfig::new(12.0, 24.0).expect("valid grid config");
    assert_eq!(valid.grid_spacing_pt, 12.0);
    assert_eq!(valid.baseline_step_pt, 24.0);
    assert!(GridConfig::new(f32::NAN, 14.0).is_err());
    assert!(GridConfig::new(18.0, f32::INFINITY).is_err());
    assert!(GridConfig::new(3.5, 14.0).is_err());
    assert!(GridConfig::new(18.0, 145.0).is_err());

    let sanitized = GridConfig {
        grid_spacing_pt: f32::NAN,
        baseline_step_pt: 200.0,
    }
    .sanitized();
    assert_eq!(
        sanitized.grid_spacing_pt,
        GridConfig::DEFAULT_GRID_SPACING_PT
    );
    assert_eq!(sanitized.baseline_step_pt, GridConfig::MAX_SPACING_PT);
}

#[test]
fn m15_ui_scale_and_core_properties_validate_and_sanitize() {
    use super::{DocumentCoreProperties, MAX_CORE_PROP_BYTES, PaneDockSide, UiScale};

    assert_eq!(std::mem::size_of::<PaneDockSide>(), 1);
    assert_eq!(PaneDockSide::Left as u8, 0);
    assert_eq!(PaneDockSide::Right as u8, 1);

    assert_eq!(UiScale::default().factor(), 1.00);
    assert_eq!(
        UiScale::PRESETS,
        [0.75, 0.90, 1.00, 1.15, 1.25, 1.50, 1.75, 2.00]
    );
    for &preset in &UiScale::PRESETS {
        let scale = UiScale::new(preset).expect("preset must be valid");
        assert_eq!(scale.factor(), preset);
    }
    for bad in [
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
        0.5,
        0.74,
        2.01,
        3.0,
    ] {
        assert!(UiScale::new(bad).is_err(), "scale {bad} must fail");
    }
    assert_eq!(UiScale::from_unchecked(f32::NAN).sanitized().factor(), 1.00);
    assert_eq!(UiScale::from_unchecked(0.4).sanitized().factor(), 0.75);
    assert_eq!(UiScale::from_unchecked(3.0).sanitized().factor(), 2.00);

    assert_eq!(MAX_CORE_PROP_BYTES, 4096);
    let valid_props = DocumentCoreProperties {
        title: Some("Quarterly Report".to_owned()),
        subject: Some("Financials".to_owned()),
        creator: Some("Ada Lovelace".to_owned()),
        keywords: Some("q4, finance".to_owned()),
        description: Some("Summary".to_owned()),
        category: Some("Reports".to_owned()),
        last_modified_by: Some("Grace Hopper".to_owned()),
        created: Some("2026-11-25T16:00:00Z".to_owned()),
        modified: Some("2026-11-25T16:05:00Z".to_owned()),
    };
    assert!(valid_props.validate().is_ok());

    let too_long = DocumentCoreProperties {
        title: Some("x".repeat(MAX_CORE_PROP_BYTES + 1)),
        ..Default::default()
    };
    assert!(too_long.validate().is_err());

    let invalid_xml = DocumentCoreProperties {
        creator: Some("Bad\u{0000}User".to_owned()),
        ..Default::default()
    };
    assert!(invalid_xml.validate().is_err());

    let dirty = DocumentCoreProperties {
        title: Some(format!("A\u{0001}B{}", "é".repeat(3000))),
        subject: Some("OK\u{000B}Line".to_owned()),
        ..Default::default()
    };
    let cleaned = dirty.sanitized();
    assert!(cleaned.validate().is_ok());
    assert!(cleaned.title.as_ref().unwrap().len() <= MAX_CORE_PROP_BYTES);
    assert!(!cleaned.title.as_ref().unwrap().contains('\u{0001}'));
    assert_eq!(cleaned.subject.as_deref(), Some("OKLine"));
}

#[test]
fn custom_properties_validate_and_sanitize() {
    assert_eq!(std::mem::size_of::<super::CustomPropertyType>(), 1);
    let custom_ok = vec![
        super::DocumentCustomProperty {
            name: "Project".to_owned(),
            prop_type: super::CustomPropertyType::Text,
            value: "Rocx".to_owned(),
        },
        super::DocumentCustomProperty {
            name: "Revision".to_owned(),
            prop_type: super::CustomPropertyType::Number,
            value: "42".to_owned(),
        },
        super::DocumentCustomProperty {
            name: "PublishDate".to_owned(),
            prop_type: super::CustomPropertyType::Date,
            value: "2026-04-12T00:00:00Z".to_owned(),
        },
        super::DocumentCustomProperty {
            name: "Reviewed".to_owned(),
            prop_type: super::CustomPropertyType::Boolean,
            value: "true".to_owned(),
        },
    ];
    assert!(super::validate_custom_properties_list(&custom_ok).is_ok());

    let dup_names = vec![
        super::DocumentCustomProperty {
            name: "Tag".to_owned(),
            prop_type: super::CustomPropertyType::Text,
            value: "a".to_owned(),
        },
        super::DocumentCustomProperty {
            name: "tag".to_owned(),
            prop_type: super::CustomPropertyType::Text,
            value: "b".to_owned(),
        },
    ];
    assert!(super::validate_custom_properties_list(&dup_names).is_err());

    for bad in [
        super::DocumentCustomProperty {
            name: "   ".to_owned(),
            prop_type: super::CustomPropertyType::Text,
            value: "x".to_owned(),
        },
        super::DocumentCustomProperty {
            name: "Count".to_owned(),
            prop_type: super::CustomPropertyType::Number,
            value: "NaN".to_owned(),
        },
        super::DocumentCustomProperty {
            name: "Flag".to_owned(),
            prop_type: super::CustomPropertyType::Boolean,
            value: "yes".to_owned(),
        },
        super::DocumentCustomProperty {
            name: "Stamp".to_owned(),
            prop_type: super::CustomPropertyType::Date,
            value: "not-a-date".to_owned(),
        },
    ] {
        assert!(bad.validate().is_err());
    }
}

fn assert_m16_enum_sizes_and_defaults() {
    use super::{
        DropCapMode, FindMatchMode, FindScope, MAX_VARIATION_AXES, OpenTypeLigatures,
        OpenTypeNumForm, OpenTypeNumSpacing, ParagraphComposerMode,
    };

    assert_eq!(std::mem::size_of::<DropCapMode>(), 1);
    assert_eq!(std::mem::size_of::<ParagraphComposerMode>(), 1);
    assert_eq!(std::mem::size_of::<OpenTypeLigatures>(), 1);
    assert_eq!(std::mem::size_of::<OpenTypeNumForm>(), 1);
    assert_eq!(std::mem::size_of::<OpenTypeNumSpacing>(), 1);
    assert_eq!(std::mem::size_of::<FindMatchMode>(), 1);
    assert_eq!(std::mem::size_of::<FindScope>(), 1);
    assert_eq!(DropCapMode::default(), DropCapMode::None);
    assert_eq!(
        ParagraphComposerMode::default(),
        ParagraphComposerMode::Greedy
    );
    assert_eq!(FindMatchMode::default(), FindMatchMode::Literal);
    assert_eq!(FindScope::default(), FindScope::ActiveStory);
    assert_eq!(MAX_VARIATION_AXES, 8);
}

fn assert_drop_cap_contract() {
    use super::{DropCapMode, DropCapSpec};

    let default_drop = DropCapSpec::default();
    assert_eq!(default_drop.mode, DropCapMode::None);
    assert_eq!(default_drop.lines, DropCapSpec::DEFAULT_LINES);
    assert!(default_drop.validate().is_ok());

    for lines in [DropCapSpec::MIN_LINES, DropCapSpec::MAX_LINES] {
        for distance_twips in [0, DropCapSpec::MAX_DISTANCE_TWIPS] {
            for char_count in [DropCapSpec::MIN_CHARS, DropCapSpec::MAX_CHARS] {
                let spec = DropCapSpec {
                    mode: DropCapMode::Dropped,
                    lines,
                    distance_twips,
                    char_count,
                    font_family: Some("Georgia".to_owned()),
                };
                assert!(spec.validate().is_ok());
            }
        }
    }

    for bad in [
        DropCapSpec {
            lines: 0,
            ..Default::default()
        },
        DropCapSpec {
            lines: 11,
            ..Default::default()
        },
        DropCapSpec {
            distance_twips: -1,
            ..Default::default()
        },
        DropCapSpec {
            distance_twips: 1441,
            ..Default::default()
        },
        DropCapSpec {
            char_count: 0,
            ..Default::default()
        },
        DropCapSpec {
            char_count: 11,
            ..Default::default()
        },
        DropCapSpec {
            font_family: Some("Bad\u{0000}Font".to_owned()),
            ..Default::default()
        },
        DropCapSpec {
            font_family: Some("   ".to_owned()),
            ..Default::default()
        },
    ] {
        assert!(bad.validate().is_err(), "expected invalid spec: {bad:?}");
    }
}

fn assert_opentype_contract() {
    use super::{OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing};

    let lig_tokens = [
        ("none", OpenTypeLigatures::None),
        ("standard", OpenTypeLigatures::Standard),
        ("contextual", OpenTypeLigatures::Contextual),
        ("historical", OpenTypeLigatures::Historical),
        ("discretional", OpenTypeLigatures::Discretional),
        ("standardContextual", OpenTypeLigatures::StandardContextual),
        ("standardHistorical", OpenTypeLigatures::StandardHistorical),
        (
            "contextualHistorical",
            OpenTypeLigatures::ContextualHistorical,
        ),
        (
            "standardDiscretional",
            OpenTypeLigatures::StandardDiscretional,
        ),
        (
            "contextualDiscretional",
            OpenTypeLigatures::ContextualDiscretional,
        ),
        (
            "historicalDiscretional",
            OpenTypeLigatures::HistoricalDiscretional,
        ),
        (
            "standardContextualHistorical",
            OpenTypeLigatures::StandardContextualHistorical,
        ),
        (
            "standardContextualDiscretional",
            OpenTypeLigatures::StandardContextualDiscretional,
        ),
        (
            "standardHistoricalDiscretional",
            OpenTypeLigatures::StandardHistoricalDiscretional,
        ),
        (
            "contextualHistoricalDiscretional",
            OpenTypeLigatures::ContextualHistoricalDiscretional,
        ),
        ("all", OpenTypeLigatures::All),
    ];
    assert_eq!(lig_tokens.len(), 16);
    for (token, variant) in lig_tokens {
        assert_eq!(OpenTypeLigatures::from_w14_str(token), Some(variant));
        assert_eq!(variant.as_w14_str(), token);
    }
    assert_eq!(OpenTypeLigatures::from_w14_str("unknown"), None);

    assert_eq!(OpenTypeFeatureSettings::STYLISTIC_SETS_MASK, (1 << 20) - 1);
    assert!(OpenTypeFeatureSettings::default().is_default());

    let high_bits_only = OpenTypeFeatureSettings {
        stylistic_sets: 0xFFF0_0000,
        ..Default::default()
    };
    assert_eq!(high_bits_only.masked_stylistic_sets(), 0);
    assert!(high_bits_only.is_default());

    let with_ss = OpenTypeFeatureSettings {
        stylistic_sets: (1 << 0) | (1 << 19) | (1 << 20) | (1 << 31),
        ..Default::default()
    };
    assert_eq!(with_ss.masked_stylistic_sets(), (1 << 0) | (1 << 19));
    assert!(!with_ss.is_default());
    assert_eq!(with_ss.sanitized().stylistic_sets, (1 << 0) | (1 << 19));

    for (tok, form) in [
        ("default", OpenTypeNumForm::Default),
        ("lining", OpenTypeNumForm::Lining),
        ("oldStyle", OpenTypeNumForm::OldStyle),
    ] {
        assert_eq!(OpenTypeNumForm::from_w14_str(tok), Some(form));
        assert_eq!(form.as_w14_str(), tok);
    }
    assert_eq!(OpenTypeNumForm::from_w14_str("other"), None);

    for (tok, spacing) in [
        ("default", OpenTypeNumSpacing::Default),
        ("proportional", OpenTypeNumSpacing::Proportional),
        ("tabular", OpenTypeNumSpacing::Tabular),
    ] {
        assert_eq!(OpenTypeNumSpacing::from_w14_str(tok), Some(spacing));
        assert_eq!(spacing.as_w14_str(), tok);
    }
    assert_eq!(OpenTypeNumSpacing::from_w14_str("other"), None);

    let calt = OpenTypeFeatureSettings {
        contextual_alternates: Some(true),
        ..Default::default()
    };
    assert!(!calt.is_default());
}

fn assert_variation_contract() {
    use super::FontVariationCoord;

    let wght = FontVariationCoord::from_tag_str("wght", 650.0).expect("valid axis");
    assert_eq!(wght.tag, *b"wght");
    assert_eq!(wght.tag_str(), "wght");
    assert_eq!(wght.value, 650.0);
    assert_eq!(
        FontVariationCoord::new(*b"opsz", 14.0).expect("direct bytes"),
        FontVariationCoord {
            tag: *b"opsz",
            value: 14.0
        }
    );
    assert!(FontVariationCoord::new([0x7F, b'a', b'b', b'c'], 1.0).is_err());

    for bad_tag in ["wg", "wghts", "éght", "wg\0t", "    "] {
        assert!(
            FontVariationCoord::from_tag_str(bad_tag, 400.0).is_err(),
            "expected invalid tag: {bad_tag:?}"
        );
    }
    for bad_val in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(
            FontVariationCoord::from_tag_str("wght", bad_val).is_err(),
            "expected invalid value: {bad_val}"
        );
    }
}

#[test]
fn m16_typography_drop_cap_variation_and_search_contracts_validate() {
    assert_m16_enum_sizes_and_defaults();
    assert_drop_cap_contract();
    assert_opentype_contract();
    assert_variation_contract();
}

fn assert_m17_line_numbering_contract() {
    use super::{LineNumberRestart, LineNumberingSpec};

    assert_eq!(std::mem::size_of::<LineNumberRestart>(), 1);
    assert_eq!(LineNumberRestart::default(), LineNumberRestart::NewPage);

    for (variant, token) in [
        (LineNumberRestart::NewPage, "newPage"),
        (LineNumberRestart::NewSection, "newSection"),
        (LineNumberRestart::Continuous, "continuous"),
    ] {
        assert_eq!(variant.as_wml_str(), token);
        assert_eq!(LineNumberRestart::from_wml_str(token), Some(variant));
    }
    assert_eq!(LineNumberRestart::from_wml_str("unknown"), None);

    let default_ln = LineNumberingSpec::default();
    assert_eq!(default_ln.count_by, 1);
    assert_eq!(default_ln.start, 1);
    assert_eq!(default_ln.distance_twips, None);
    assert_eq!(default_ln.restart, LineNumberRestart::NewPage);
    assert!(default_ln.validate().is_ok());

    for count_by in [
        LineNumberingSpec::MIN_COUNT_BY,
        LineNumberingSpec::MAX_COUNT_BY,
    ] {
        for start in [LineNumberingSpec::MIN_START, LineNumberingSpec::MAX_START] {
            for distance_twips in [None, Some(0), Some(LineNumberingSpec::MAX_DISTANCE_TWIPS)] {
                let spec = LineNumberingSpec {
                    count_by,
                    start,
                    distance_twips,
                    restart: LineNumberRestart::Continuous,
                };
                assert!(spec.validate().is_ok(), "expected valid spec: {spec:?}");
            }
        }
    }

    for bad in [
        LineNumberingSpec {
            count_by: 0,
            ..Default::default()
        },
        LineNumberingSpec {
            count_by: 101,
            ..Default::default()
        },
        LineNumberingSpec {
            start: 0,
            ..Default::default()
        },
        LineNumberingSpec {
            start: 32_768,
            ..Default::default()
        },
        LineNumberingSpec {
            distance_twips: Some(-1),
            ..Default::default()
        },
        LineNumberingSpec {
            distance_twips: Some(14_401),
            ..Default::default()
        },
    ] {
        assert!(bad.validate().is_err(), "expected invalid spec: {bad:?}");
    }
}

fn assert_m17_citation_and_table_contracts() {
    use super::{CitationStyle, TableSortDirection, TableSortType, TextTableSeparator};

    assert_eq!(std::mem::size_of::<CitationStyle>(), 1);
    assert_eq!(std::mem::size_of::<TableSortType>(), 1);
    assert_eq!(std::mem::size_of::<TableSortDirection>(), 1);

    assert_eq!(CitationStyle::default(), CitationStyle::Apa);
    assert_eq!(TableSortType::default(), TableSortType::Text);
    assert_eq!(TableSortDirection::default(), TableSortDirection::Ascending);
    assert_eq!(TextTableSeparator::default(), TextTableSeparator::Tab);

    for style in [
        CitationStyle::Apa,
        CitationStyle::Mla,
        CitationStyle::Chicago,
        CitationStyle::Ieee,
        CitationStyle::Harvard,
        CitationStyle::Iso690,
    ] {
        let id = style.as_id_str();
        assert_eq!(CitationStyle::from_id_str(id), Some(style));
        assert!(!style.display_name().trim().is_empty());
    }
    assert_eq!(CitationStyle::from_id_str("unknown"), None);

    for ok_sep in [
        TextTableSeparator::Tab,
        TextTableSeparator::Comma,
        TextTableSeparator::Paragraph,
        TextTableSeparator::Other(';'),
        TextTableSeparator::Other('|'),
    ] {
        assert!(ok_sep.validate().is_ok(), "expected valid sep: {ok_sep:?}");
    }
    for bad_sep in [
        TextTableSeparator::Other('\n'),
        TextTableSeparator::Other('\0'),
        TextTableSeparator::Other('\x1f'),
    ] {
        assert!(
            bad_sep.validate().is_err(),
            "expected invalid sep: {bad_sep:?}"
        );
    }
}

#[test]
fn m17_publishing_table_and_citation_contracts_validate() {
    assert_m17_line_numbering_contract();
    assert_m17_citation_and_table_contracts();
}

fn assert_m18_color_mode_and_compression() {
    use super::{ImageColorMode, ImageCompressionFormat, ImageCompressionPreset};

    assert_eq!(std::mem::size_of::<ImageColorMode>(), 1);
    assert_eq!(std::mem::size_of::<ImageCompressionPreset>(), 1);
    assert_eq!(std::mem::size_of::<ImageCompressionFormat>(), 1);

    for (idx, mode, token) in [
        (0u8, ImageColorMode::Normal, "normal"),
        (1, ImageColorMode::Grayscale, "grayscale"),
        (2, ImageColorMode::BlackWhite, "blackWhite"),
        (3, ImageColorMode::Washout, "washout"),
        (4, ImageColorMode::Sepia, "sepia"),
        (5, ImageColorMode::Invert, "invert"),
    ] {
        assert_eq!(mode as u8, idx);
        assert_eq!(mode.as_id_str(), token);
        assert_eq!(ImageColorMode::from_id_str(token), Some(mode));
    }
    for (alias, expected) in [
        ("black_white", ImageColorMode::BlackWhite),
        ("black-white", ImageColorMode::BlackWhite),
        ("  BLACK_WHITE  ", ImageColorMode::BlackWhite),
        ("  GrayScale ", ImageColorMode::Grayscale),
        ("WASHOUT", ImageColorMode::Washout),
        ("Sepia", ImageColorMode::Sepia),
        (" invert\t", ImageColorMode::Invert),
        ("NORMAL", ImageColorMode::Normal),
    ] {
        assert_eq!(ImageColorMode::from_id_str(alias), Some(expected));
    }
    assert_eq!(ImageColorMode::from_id_str("unknown"), None);

    for (idx, preset, expected_ppi) in [
        (0u8, ImageCompressionPreset::Print220, Some(220)),
        (1, ImageCompressionPreset::Web150, Some(150)),
        (2, ImageCompressionPreset::Email96, Some(96)),
        (3, ImageCompressionPreset::Custom, None),
    ] {
        assert_eq!(preset as u8, idx);
        assert_eq!(preset.target_ppi(), expected_ppi);
    }
    assert_eq!(ImageCompressionFormat::Auto as u8, 0);
    assert_eq!(ImageCompressionFormat::Jpeg as u8, 1);
    assert_eq!(ImageCompressionFormat::Png as u8, 2);
    assert_eq!(ImageCompressionFormat::Jxl as u8, 3);
    assert_eq!(std::mem::size_of::<ImageCompressionFormat>(), 1);
}

fn assert_m18_image_effects() {
    use super::{ArtisticImageEffect, ImageColorMode, ImageEffectsSpec};

    let identity = ImageEffectsSpec::default();
    assert!(identity.is_identity());
    assert!(identity.validate().is_ok());

    let valid_bounds = ImageEffectsSpec {
        color_mode: ImageColorMode::Sepia,
        brightness: -100,
        contrast: 100,
        saturation: -100,
        gamma: 0.10,
        red_offset: 100,
        green_offset: -100,
        blue_offset: 50,
        bilevel_threshold: 200,
        ..Default::default()
    };
    assert!(!valid_bounds.is_identity());
    assert!(valid_bounds.validate().is_ok());

    let drawingml_fx = ImageEffectsSpec {
        duotone: Some([[10, 20, 30, 255], [240, 220, 200, 255]]),
        color_change_from: Some([255, 0, 0, 255]),
        color_change_to: Some([0, 0, 0, 0]),
        color_replace: Some([0, 128, 255, 255]),
        hue_shift_deg: 180,
        lum_shift: -25,
        tint_hue_deg: 210,
        tint_amount: 45,
        blur_radius_px: 8.5,
        artistic_effect: ArtisticImageEffect::PencilSketch,
        artistic_param: 50,
        artistic_param2: 0,
        ..Default::default()
    };
    assert!(!drawingml_fx.is_identity());
    assert!(drawingml_fx.validate().is_ok());
    assert_eq!(
        ArtisticImageEffect::from_a14_local_name("artisticPencilSketch"),
        Some(ArtisticImageEffect::PencilSketch)
    );
    assert_eq!(ArtisticImageEffect::from_a14_local_name("unknown"), None);

    let max_gamma = ImageEffectsSpec {
        gamma: 10.0,
        ..Default::default()
    };
    assert!(!max_gamma.is_identity());
    assert!(max_gamma.validate().is_ok());

    for bad in [
        ImageEffectsSpec {
            brightness: -101,
            ..Default::default()
        },
        ImageEffectsSpec {
            contrast: 101,
            ..Default::default()
        },
        ImageEffectsSpec {
            saturation: 101,
            ..Default::default()
        },
        ImageEffectsSpec {
            red_offset: -101,
            ..Default::default()
        },
        ImageEffectsSpec {
            green_offset: 101,
            ..Default::default()
        },
        ImageEffectsSpec {
            blue_offset: -101,
            ..Default::default()
        },
        ImageEffectsSpec {
            gamma: 0.05,
            ..Default::default()
        },
        ImageEffectsSpec {
            gamma: 10.5,
            ..Default::default()
        },
        ImageEffectsSpec {
            gamma: f32::NAN,
            ..Default::default()
        },
        ImageEffectsSpec {
            gamma: f32::INFINITY,
            ..Default::default()
        },
        ImageEffectsSpec {
            hue_shift_deg: 361,
            ..Default::default()
        },
        ImageEffectsSpec {
            lum_shift: 101,
            ..Default::default()
        },
        ImageEffectsSpec {
            tint_hue_deg: -1,
            ..Default::default()
        },
        ImageEffectsSpec {
            tint_amount: -101,
            ..Default::default()
        },
        ImageEffectsSpec {
            blur_radius_px: 65.0,
            ..Default::default()
        },
        ImageEffectsSpec {
            blur_radius_px: f32::NAN,
            ..Default::default()
        },
        ImageEffectsSpec {
            color_change_from: Some([1, 2, 3, 255]),
            ..Default::default()
        },
        ImageEffectsSpec {
            artistic_param: 20_000,
            ..Default::default()
        },
    ] {
        assert!(bad.validate().is_err(), "expected invalid spec: {bad:?}");
    }
}

fn assert_m18_shape_contracts() {
    use super::{ShapePresetKind, ShapeStrokeDash};

    assert_eq!(std::mem::size_of::<ShapePresetKind>(), 1);
    assert_eq!(std::mem::size_of::<ShapeStrokeDash>(), 1);

    let shape_tokens = [
        (ShapePresetKind::Rect, "rect"),
        (ShapePresetKind::RoundRect, "roundRect"),
        (ShapePresetKind::Ellipse, "ellipse"),
        (ShapePresetKind::Triangle, "triangle"),
        (ShapePresetKind::RtTriangle, "rtTriangle"),
        (ShapePresetKind::Diamond, "diamond"),
        (ShapePresetKind::Parallelogram, "parallelogram"),
        (ShapePresetKind::Trapezoid, "trapezoid"),
        (ShapePresetKind::Pentagon, "pentagon"),
        (ShapePresetKind::Hexagon, "hexagon"),
        (ShapePresetKind::Octagon, "octagon"),
        (ShapePresetKind::Plus, "plus"),
        (ShapePresetKind::Heart, "heart"),
        (ShapePresetKind::Line, "line"),
        (ShapePresetKind::RightArrow, "rightArrow"),
        (ShapePresetKind::LeftArrow, "leftArrow"),
        (ShapePresetKind::UpArrow, "upArrow"),
        (ShapePresetKind::DownArrow, "downArrow"),
        (ShapePresetKind::LeftRightArrow, "leftRightArrow"),
        (ShapePresetKind::UpDownArrow, "upDownArrow"),
        (ShapePresetKind::Chevron, "chevron"),
        (ShapePresetKind::Star5, "star5"),
        (ShapePresetKind::WedgeRectCallout, "wedgeRectCallout"),
        (ShapePresetKind::CloudCallout, "cloudCallout"),
        (ShapePresetKind::Snip1Rect, "snip1Rect"),
        (
            ShapePresetKind::WedgeRoundRectCallout,
            "wedgeRoundRectCallout",
        ),
    ];
    assert_eq!(shape_tokens.len(), 26);
    assert_eq!(ShapePresetKind::ALL.len(), 187);
    for (variant, token) in shape_tokens {
        assert_eq!(variant.as_prst_str(), token);
        assert_eq!(ShapePresetKind::from_prst_str(token), Some(variant));
    }
    for (idx, &variant) in ShapePresetKind::ALL.iter().enumerate() {
        assert_eq!(variant as usize, idx);
        let token = variant.as_prst_str();
        assert_eq!(ShapePresetKind::from_prst_str(token), Some(variant));
    }
    assert_eq!(ShapePresetKind::from_prst_str("unknown"), None);

    for (idx, dash, token) in [
        (0u8, ShapeStrokeDash::Solid, "solid"),
        (1, ShapeStrokeDash::Dash, "dash"),
        (2, ShapeStrokeDash::Dot, "dot"),
        (3, ShapeStrokeDash::DashDot, "dashDot"),
    ] {
        assert_eq!(dash as u8, idx);
        assert_eq!(dash.as_prst_str(), token);
        assert_eq!(ShapeStrokeDash::from_prst_str(token), Some(dash));
    }
    assert_eq!(ShapeStrokeDash::from_prst_str("unknown"), None);
}

fn assert_m18_smartart_contracts() {
    use super::{SmartArtColorPalette, SmartArtLayoutKind};

    assert_eq!(std::mem::size_of::<SmartArtLayoutKind>(), 1);
    assert_eq!(std::mem::size_of::<SmartArtColorPalette>(), 1);

    for (idx, layout, token) in [
        (0u8, SmartArtLayoutKind::BasicBlockList, "basicBlockList"),
        (1, SmartArtLayoutKind::BasicProcess, "basicProcess"),
        (2, SmartArtLayoutKind::BasicCycle, "basicCycle"),
        (3, SmartArtLayoutKind::Hierarchy, "hierarchy"),
        (4, SmartArtLayoutKind::BasicMatrix, "basicMatrix"),
        (5, SmartArtLayoutKind::BasicPyramid, "basicPyramid"),
        (6, SmartArtLayoutKind::RadialVenn, "radialVenn"),
        (7, SmartArtLayoutKind::OrgChart, "orgChart"),
        (8, SmartArtLayoutKind::ChevronProcess, "chevronProcess"),
        (
            9,
            SmartArtLayoutKind::PictureAccentList,
            "pictureAccentList",
        ),
        (10, SmartArtLayoutKind::VerticalTimeline, "verticalTimeline"),
    ] {
        assert_eq!(layout as u8, idx);
        assert_eq!(layout.as_id_str(), token);
        assert_eq!(SmartArtLayoutKind::from_id_str(token), Some(layout));
    }
    for (alias, expected) in [
        (" basic_block_list ", SmartArtLayoutKind::BasicBlockList),
        ("BASIC_PROCESS", SmartArtLayoutKind::BasicProcess),
        ("basic_cycle", SmartArtLayoutKind::BasicCycle),
        (" HIERARCHY ", SmartArtLayoutKind::Hierarchy),
        ("basic_matrix", SmartArtLayoutKind::BasicMatrix),
        ("BASIC_PYRAMID", SmartArtLayoutKind::BasicPyramid),
        ("venn", SmartArtLayoutKind::RadialVenn),
        ("basicVenn", SmartArtLayoutKind::RadialVenn),
        ("radial", SmartArtLayoutKind::RadialVenn),
        ("orgchart", SmartArtLayoutKind::OrgChart),
        ("org_chart", SmartArtLayoutKind::OrgChart),
        ("chevron", SmartArtLayoutKind::ChevronProcess),
        ("chevronAccentProcess", SmartArtLayoutKind::ChevronProcess),
        ("picture_accent_list", SmartArtLayoutKind::PictureAccentList),
        ("accentProcess", SmartArtLayoutKind::PictureAccentList),
        ("timeline", SmartArtLayoutKind::VerticalTimeline),
        ("vertical_timeline", SmartArtLayoutKind::VerticalTimeline),
    ] {
        assert_eq!(SmartArtLayoutKind::from_id_str(alias), Some(expected));
    }
    assert_eq!(SmartArtLayoutKind::from_id_str("unknown"), None);

    for (idx, palette, token) in [
        (0u8, SmartArtColorPalette::Accent1, "accent1"),
        (1, SmartArtColorPalette::Colorful, "colorful"),
        (2, SmartArtColorPalette::Accent2, "accent2"),
        (3, SmartArtColorPalette::Accent3, "accent3"),
        (4, SmartArtColorPalette::Monochrome, "monochrome"),
        (5, SmartArtColorPalette::HighContrast, "highContrast"),
    ] {
        assert_eq!(palette as u8, idx);
        assert_eq!(palette.as_id_str(), token);
        assert_eq!(SmartArtColorPalette::from_id_str(token), Some(palette));
    }
    for (alias, expected) in [
        (" ACCENT1 ", SmartArtColorPalette::Accent1),
        ("Colorful", SmartArtColorPalette::Colorful),
        ("high_contrast", SmartArtColorPalette::HighContrast),
        ("  HIGH_CONTRAST ", SmartArtColorPalette::HighContrast),
    ] {
        assert_eq!(SmartArtColorPalette::from_id_str(alias), Some(expected));
    }
    assert_eq!(SmartArtColorPalette::from_id_str("unknown"), None);
}

fn assert_m18_barcode_and_form_contracts() {
    use super::{BarcodeSymbology, FormValidationRule, QrErrorCorrection};

    assert_eq!(std::mem::size_of::<BarcodeSymbology>(), 1);
    assert_eq!(std::mem::size_of::<QrErrorCorrection>(), 1);

    assert_eq!(BarcodeSymbology::QrCode as u8, 0);
    assert_eq!(BarcodeSymbology::Code128 as u8, 1);
    assert_eq!(BarcodeSymbology::Ean13 as u8, 2);
    assert_eq!(BarcodeSymbology::Code39 as u8, 3);

    assert_eq!(QrErrorCorrection::L as u8, 0);
    assert_eq!(QrErrorCorrection::M as u8, 1);
    assert_eq!(QrErrorCorrection::Q as u8, 2);
    assert_eq!(QrErrorCorrection::H as u8, 3);

    for ok_rule in [
        FormValidationRule::None,
        FormValidationRule::Email,
        FormValidationRule::Phone,
        FormValidationRule::ZipCode,
        FormValidationRule::NumberRange {
            min: Some(0.0),
            max: Some(100.0),
        },
        FormValidationRule::NumberRange {
            min: Some(5.0),
            max: Some(5.0),
        },
        FormValidationRule::NumberRange {
            min: None,
            max: Some(10.0),
        },
        FormValidationRule::Regex {
            pattern: "^[A-Z]{3}-[0-9]{4}$".to_owned(),
            message: Some("Format AAA-1234".to_owned()),
        },
        FormValidationRule::Regex {
            pattern: "a".repeat(256),
            message: None,
        },
    ] {
        assert!(
            ok_rule.validate().is_ok(),
            "expected valid rule: {ok_rule:?}"
        );
    }

    for bad_rule in [
        FormValidationRule::NumberRange {
            min: Some(10.0),
            max: Some(5.0),
        },
        FormValidationRule::NumberRange {
            min: Some(f64::NAN),
            max: Some(10.0),
        },
        FormValidationRule::NumberRange {
            min: Some(0.0),
            max: Some(f64::INFINITY),
        },
        FormValidationRule::NumberRange {
            min: Some(f64::NEG_INFINITY),
            max: None,
        },
        FormValidationRule::Regex {
            pattern: "a".repeat(257),
            message: None,
        },
        FormValidationRule::Regex {
            pattern: String::new(),
            message: None,
        },
        FormValidationRule::Regex {
            pattern: "abc\0def".to_owned(),
            message: None,
        },
        FormValidationRule::Regex {
            pattern: "^[a-z]+$".to_owned(),
            message: Some("bad\x0Bmsg".to_owned()),
        },
    ] {
        assert!(
            bad_rule.validate().is_err(),
            "expected invalid rule: {bad_rule:?}"
        );
    }
}

#[test]
fn m18_graphics_shapes_smartart_barcode_and_form_contracts_validate() {
    assert_m18_color_mode_and_compression();
    assert_m18_image_effects();
    assert_m18_shape_contracts();
    assert_m18_smartart_contracts();
    assert_m18_barcode_and_form_contracts();
}

fn assert_m19_word_spacing_and_across_page() {
    use super::{HyphenationAcrossPageRule, WordSpacingControl};

    assert_eq!(std::mem::size_of::<HyphenationAcrossPageRule>(), 1);
    assert_eq!(HyphenationAcrossPageRule::Allow as u8, 0);
    assert_eq!(HyphenationAcrossPageRule::MoveWord as u8, 1);
    assert_eq!(HyphenationAcrossPageRule::MoveLine as u8, 2);

    for (rule, id) in [
        (HyphenationAcrossPageRule::Allow, "allow"),
        (HyphenationAcrossPageRule::MoveWord, "moveWord"),
        (HyphenationAcrossPageRule::MoveLine, "moveLine"),
    ] {
        assert_eq!(rule.as_id_str(), id);
        assert_eq!(HyphenationAcrossPageRule::from_id_str(id), Some(rule));
    }
    assert_eq!(
        HyphenationAcrossPageRule::from_id_str("move_word"),
        Some(HyphenationAcrossPageRule::MoveWord)
    );
    assert_eq!(
        HyphenationAcrossPageRule::from_id_str("MOVE_LINE"),
        Some(HyphenationAcrossPageRule::MoveLine)
    );
    assert_eq!(HyphenationAcrossPageRule::from_id_str("unknown"), None);

    let default_ws = WordSpacingControl::default();
    assert!(!default_ws.enabled);
    assert_eq!(default_ws.min_pct, 80);
    assert_eq!(default_ws.desired_pct, 100);
    assert_eq!(default_ws.max_pct, 133);
    assert!(default_ws.validate().is_ok());

    for bad_ws in [
        WordSpacingControl {
            enabled: true,
            min_pct: 49,
            desired_pct: 100,
            max_pct: 133,
        },
        WordSpacingControl {
            enabled: true,
            min_pct: 101,
            desired_pct: 110,
            max_pct: 133,
        },
        WordSpacingControl {
            enabled: true,
            min_pct: 90,
            desired_pct: 85,
            max_pct: 133,
        },
        WordSpacingControl {
            enabled: true,
            min_pct: 80,
            desired_pct: 140,
            max_pct: 133,
        },
        WordSpacingControl {
            enabled: true,
            min_pct: 80,
            desired_pct: 201,
            max_pct: 250,
        },
        WordSpacingControl {
            enabled: true,
            min_pct: 80,
            desired_pct: 90,
            max_pct: 99,
        },
        WordSpacingControl {
            enabled: true,
            min_pct: 80,
            desired_pct: 100,
            max_pct: 501,
        },
    ] {
        assert!(
            bad_ws.validate().is_err(),
            "expected invalid word spacing: {bad_ws:?}"
        );
    }
}

fn assert_m19_hyphenation_settings() {
    use super::{HyphenationAcrossPageRule, HyphenationSettings, WordSpacingControl};

    let default_hyph = HyphenationSettings::default();
    assert!(!default_hyph.auto_hyphenation);
    assert!(default_hyph.hyphenate_caps);
    assert_eq!(default_hyph.hyphenation_zone_twips, 360);
    assert_eq!(default_hyph.consecutive_hyphen_limit, 0);
    assert_eq!(default_hyph.min_word_length, 5);
    assert_eq!(default_hyph.min_leading_chars, 2);
    assert_eq!(default_hyph.min_trailing_chars, 2);
    assert_eq!(
        default_hyph.across_page_rule,
        HyphenationAcrossPageRule::Allow
    );
    assert!(default_hyph.is_default());
    assert!(default_hyph.validate().is_ok());

    let custom_hyph = HyphenationSettings {
        auto_hyphenation: true,
        ..default_hyph
    };
    assert!(!custom_hyph.is_default());
    assert!(custom_hyph.validate().is_ok());

    for bad_hyph in [
        HyphenationSettings {
            hyphenation_zone_twips: 14_401,
            ..default_hyph
        },
        HyphenationSettings {
            consecutive_hyphen_limit: 51,
            ..default_hyph
        },
        HyphenationSettings {
            min_word_length: 1,
            ..default_hyph
        },
        HyphenationSettings {
            min_word_length: 33,
            ..default_hyph
        },
        HyphenationSettings {
            min_leading_chars: 0,
            ..default_hyph
        },
        HyphenationSettings {
            min_trailing_chars: 0,
            ..default_hyph
        },
        HyphenationSettings {
            min_word_length: 5,
            min_leading_chars: 3,
            min_trailing_chars: 3,
            ..default_hyph
        },
        HyphenationSettings {
            word_spacing: WordSpacingControl {
                enabled: true,
                min_pct: 95,
                desired_pct: 90,
                max_pct: 120,
            },
            ..default_hyph
        },
    ] {
        assert!(
            bad_hyph.validate().is_err(),
            "expected invalid hyphenation settings: {bad_hyph:?}"
        );
    }
}

fn assert_m19_languagetool_and_rules() {
    use std::collections::BTreeSet;

    use super::{LanguageToolConfig, ProofRuleConfig};

    let rule_cfg = ProofRuleConfig::default();
    assert!(rule_cfg.check_spelling);
    assert!(rule_cfg.check_grammar);
    assert!(rule_cfg.check_style);
    assert_eq!(rule_cfg.disabled_rules, BTreeSet::new());

    let lt_default = LanguageToolConfig::default();
    assert!(!lt_default.enabled);
    assert_eq!(lt_default.endpoint, "http://127.0.0.1:8081/v2/check");
    assert!(!lt_default.allow_remote);
    assert_eq!(lt_default.timeout_ms, 3_000);
    assert!(lt_default.validate().is_ok());
    assert!(
        LanguageToolConfig {
            endpoint: "http://[::1]:8081/v2/check".to_owned(),
            ..lt_default.clone()
        }
        .validate()
        .is_ok()
    );

    for bad_lt in [
        LanguageToolConfig {
            endpoint: "https://127.0.0.1:8081/v2/check".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: "file:///etc/passwd".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: "http://".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: "http:///v2/check".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: "http://:8081/v2/check".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: "http://@127.0.0.1:8081/v2/check".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: "http://\\127.0.0.1:8081/v2/check".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: "http://?a=1".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: "http://#frag".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: "http://127.0.0.1:8081/v2/check\r\nX: 1".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: "http://127.0.0.1:8081/v2 check".to_owned(),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            endpoint: format!("http://127.0.0.1/{}", "a".repeat(512)),
            ..lt_default.clone()
        },
        LanguageToolConfig {
            timeout_ms: 99,
            ..lt_default.clone()
        },
        LanguageToolConfig {
            timeout_ms: 30_001,
            ..lt_default
        },
    ] {
        assert!(
            bad_lt.validate().is_err(),
            "expected invalid LanguageToolConfig: {bad_lt:?}"
        );
    }
}

fn assert_m19_compliance_contracts() {
    use super::{
        ComplianceConfig, ComplianceDomain, CompliancePackInfo, ComplianceRuleSummary,
        DictionaryPackSource, MAX_DISABLED_COMPLIANCE_RULES,
    };
    assert_eq!(MAX_DISABLED_COMPLIANCE_RULES, 512);
    assert_eq!(ComplianceDomain::ALL.len(), 3);
    assert_eq!(ComplianceDomain::Writing.as_str(), "writing");
    assert_eq!(ComplianceDomain::Orthography.as_str(), "orthography");
    assert_eq!(ComplianceDomain::Typography.as_str(), "typography");

    let mut comp_cfg = ComplianceConfig::default();
    assert!(comp_cfg.enabled);
    assert!(comp_cfg.is_domain_enabled(ComplianceDomain::Writing));
    assert!(comp_cfg.is_domain_enabled(ComplianceDomain::Orthography));
    assert!(comp_cfg.is_domain_enabled(ComplianceDomain::Typography));
    comp_cfg.check_writing = false;
    assert!(!comp_cfg.is_domain_enabled(ComplianceDomain::Writing));
    comp_cfg.enabled = false;
    assert!(!comp_cfg.is_domain_enabled(ComplianceDomain::Typography));
    let comp_round: ComplianceConfig =
        serde_json::from_str(&serde_json::to_string(&comp_cfg).expect("serialize compliance"))
            .expect("deserialize compliance");
    assert_eq!(comp_round, comp_cfg);

    let pack_info = CompliancePackInfo {
        language: "en-US".to_owned(),
        source: DictionaryPackSource::Bundled,
        version: "1.0.0".to_owned(),
        rule_count: 10,
        writing_count: 3,
        orthography_count: 3,
        typography_count: 4,
        sources: vec!["CMOS".to_owned()],
    };
    let pack_round: CompliancePackInfo =
        serde_json::from_str(&serde_json::to_string(&pack_info).expect("serialize pack"))
            .expect("deserialize pack");
    assert_eq!(pack_round, pack_info);

    let rule_summary = ComplianceRuleSummary {
        id: "compliance.en-US.typography.smart_quotes".to_owned(),
        domain: ComplianceDomain::Typography,
        language: "en-US".to_owned(),
        title: "Typographic Quotes".to_owned(),
        description: "Use curly quotation marks.".to_owned(),
        source_ref: "CMOS 6.115".to_owned(),
        enabled: true,
        auto_fix_safe: true,
    };
    let rule_round: ComplianceRuleSummary =
        serde_json::from_str(&serde_json::to_string(&rule_summary).expect("serialize rule"))
            .expect("deserialize rule");
    assert_eq!(rule_round, rule_summary);
}

fn assert_m19_dictionary_and_thesaurus() {
    use super::{DictionaryPackInfo, DictionaryPackSource, ThesaurusEntry, ThesaurusSense};

    assert_eq!(std::mem::size_of::<DictionaryPackSource>(), 1);
    assert_eq!(DictionaryPackSource::Bundled as u8, 0);
    assert_eq!(DictionaryPackSource::User as u8, 1);

    let pack = DictionaryPackInfo {
        language: "en-US".to_owned(),
        source: DictionaryPackSource::Bundled,
        word_count: 1024,
        has_hyphenation: true,
        has_thesaurus: true,
    };
    assert_eq!(pack.source, DictionaryPackSource::Bundled);
    let thes = ThesaurusEntry {
        headword: "fast".to_owned(),
        language: "en-US".to_owned(),
        senses: vec![ThesaurusSense {
            part_of_speech: "adj".to_owned(),
            meaning: "moving rapidly".to_owned(),
            synonyms: vec!["quick".to_owned(), "rapid".to_owned()],
            antonyms: vec!["slow".to_owned()],
        }],
    };
    assert_eq!(thes.senses.len(), 1);
}

#[test]
fn m19_proofing_hyphenation_and_languagetool_contracts_validate() {
    assert_m19_word_spacing_and_across_page();
    assert_m19_hyphenation_settings();
    assert_m19_languagetool_and_rules();
    assert_m19_compliance_contracts();
    assert_m19_dictionary_and_thesaurus();
}

fn assert_m20_policy_and_redaction_enums() {
    use super::{MergeConflictPolicy, RedactionStyle};

    assert!(std::mem::size_of::<MergeConflictPolicy>() <= 1);
    assert!(std::mem::size_of::<RedactionStyle>() <= 1);

    assert_eq!(
        MergeConflictPolicy::default(),
        MergeConflictPolicy::KeepBothAsTracked
    );
    for (policy, token) in [
        (MergeConflictPolicy::KeepBothAsTracked, "keepBothAsTracked"),
        (MergeConflictPolicy::PreferOurs, "preferOurs"),
        (MergeConflictPolicy::PreferTheirs, "preferTheirs"),
    ] {
        assert_eq!(policy.as_id_str(), token);
        assert_eq!(MergeConflictPolicy::from_id_str(token), Some(policy));
    }
    assert_eq!(
        MergeConflictPolicy::from_id_str("PREFER_OURS"),
        Some(MergeConflictPolicy::PreferOurs)
    );
    assert_eq!(MergeConflictPolicy::from_id_str("unknown"), None);

    assert_eq!(RedactionStyle::default(), RedactionStyle::Black);
    for (style, token) in [
        (RedactionStyle::Black, "black"),
        (RedactionStyle::White, "white"),
    ] {
        assert_eq!(style.as_id_str(), token);
        assert_eq!(RedactionStyle::from_id_str(token), Some(style));
    }
    assert_eq!(RedactionStyle::from_id_str("RED"), None);
}

fn assert_m20_print_enums() {
    use super::{DuplexMode, PrintColorMode, PrintCommentsMode};

    assert!(std::mem::size_of::<DuplexMode>() <= 1);
    assert!(std::mem::size_of::<PrintColorMode>() <= 1);
    assert!(std::mem::size_of::<PrintCommentsMode>() <= 1);

    for (duplex, token) in [
        (DuplexMode::Simplex, "simplex"),
        (DuplexMode::LongEdge, "longEdge"),
        (DuplexMode::ShortEdge, "shortEdge"),
    ] {
        assert_eq!(duplex.as_id_str(), token);
        assert_eq!(DuplexMode::from_id_str(token), Some(duplex));
    }
    assert_eq!(DuplexMode::from_id_str("unknown"), None);

    for (color, token) in [
        (PrintColorMode::Color, "color"),
        (PrintColorMode::Grayscale, "grayscale"),
        (PrintColorMode::BlackTextOnly, "blackTextOnly"),
    ] {
        assert_eq!(color.as_id_str(), token);
        assert_eq!(PrintColorMode::from_id_str(token), Some(color));
    }
    assert_eq!(PrintColorMode::from_id_str("unknown"), None);

    for (comments, token) in [
        (PrintCommentsMode::None, "none"),
        (PrintCommentsMode::InMargins, "inMargins"),
        (PrintCommentsMode::EndOfPage, "endOfPage"),
        (PrintCommentsMode::EndOfDocument, "endOfDocument"),
    ] {
        assert_eq!(comments.as_id_str(), token);
        assert_eq!(PrintCommentsMode::from_id_str(token), Some(comments));
    }
    assert_eq!(PrintCommentsMode::from_id_str("unknown"), None);
}

fn assert_m20_redaction_and_privacy_contracts() {
    use super::{
        NodeId, PartId, PrivacyAuditReport, PrivacyScrubOptions, PrivacyScrubReport, RedactionMark,
        RedactionPdfOptions, RedactionStyle, RedactionTarget,
    };

    let default_pdf = RedactionPdfOptions::default();
    assert_eq!(default_pdf.dpi, 150);
    assert_eq!(default_pdf.style, RedactionStyle::Black);
    assert!(default_pdf.strip_all_metadata);
    assert!(default_pdf.validate().is_ok());

    for ok_dpi in [72, 150, 300] {
        assert!(
            RedactionPdfOptions {
                dpi: ok_dpi,
                ..default_pdf
            }
            .validate()
            .is_ok()
        );
    }
    for bad_dpi in [0, 71, 301, 600] {
        assert!(
            RedactionPdfOptions {
                dpi: bad_dpi,
                ..default_pdf
            }
            .validate()
            .is_err()
        );
    }

    let mark = RedactionMark {
        id: 1,
        target: RedactionTarget::ParagraphRange {
            part_id: PartId::new("word/document.xml").expect("valid part"),
            paragraph_id: NodeId(2),
            utf16_start: 0,
            utf16_end: 5,
        },
        style: RedactionStyle::Black,
        label: Some("SSN".to_owned()),
    };
    assert_eq!(mark.id, 1);

    let rect_target = RedactionTarget::PageRect {
        page_index: 0,
        x_pt: 10.0,
        y_pt: 20.0,
        width_pt: 50.0,
        height_pt: 12.0,
    };
    assert!(matches!(rect_target, RedactionTarget::PageRect { .. }));

    let all_scrub = PrivacyScrubOptions::all();
    assert!(all_scrub.strip_core_properties);
    assert!(all_scrub.strip_app_properties);
    assert!(all_scrub.strip_custom_properties);
    assert!(all_scrub.strip_comments);
    assert!(all_scrub.accept_and_strip_revisions);
    assert!(all_scrub.strip_rsids);
    assert!(all_scrub.strip_printer_and_author_settings);
    assert!(all_scrub.strip_image_metadata);

    let empty_audit = PrivacyAuditReport::default();
    assert!(!empty_audit.has_findings());
    assert!(
        PrivacyAuditReport {
            author: Some("Alice".to_owned()),
            ..empty_audit.clone()
        }
        .has_findings()
    );
    assert!(
        PrivacyAuditReport {
            people_count: 1,
            ..empty_audit
        }
        .has_findings()
    );

    let scrub_report = PrivacyScrubReport::default();
    assert_eq!(scrub_report.cleared_core_fields, 0);
}

#[test]
fn m20_contracts_validate_and_fit_type_size_budgets() {
    assert_m20_policy_and_redaction_enums();
    assert_m20_print_enums();
    assert_m20_redaction_and_privacy_contracts();
}

#[test]
fn split_view_mode_predicates_wire_tokens_and_serde_roundtrip() {
    use super::SplitViewMode;

    assert_eq!(SplitViewMode::default(), SplitViewMode::None);
    assert_eq!(std::mem::size_of::<SplitViewMode>(), 1);
    assert!(!SplitViewMode::None.is_active());
    assert!(!SplitViewMode::None.is_top_bottom());
    assert!(!SplitViewMode::None.is_side_by_side());

    assert!(SplitViewMode::TopBottom.is_active());
    assert!(SplitViewMode::TopBottom.is_top_bottom());
    assert!(!SplitViewMode::TopBottom.is_side_by_side());

    assert!(SplitViewMode::SideBySide.is_active());
    assert!(!SplitViewMode::SideBySide.is_top_bottom());
    assert!(SplitViewMode::SideBySide.is_side_by_side());

    for (mode, camel, pascal) in [
        (SplitViewMode::None, "none", "None"),
        (SplitViewMode::TopBottom, "topBottom", "TopBottom"),
        (SplitViewMode::SideBySide, "sideBySide", "SideBySide"),
    ] {
        assert_eq!(mode.as_str(), camel);
        assert_eq!(SplitViewMode::parse_str(camel), Some(mode));
        assert_eq!(SplitViewMode::parse_str(pascal), Some(mode));
        let json = serde_json::to_string(&mode).expect("serialize SplitViewMode");
        let decoded: SplitViewMode =
            serde_json::from_str(&json).expect("deserialize SplitViewMode");
        assert_eq!(decoded, mode);
    }
    assert_eq!(SplitViewMode::parse_str("unknown"), None);
}
