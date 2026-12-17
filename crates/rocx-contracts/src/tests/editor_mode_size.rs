use super::*;

#[test]
fn editor_mode_size_and_roundtrip_parsing() {
    use super::super::EditorMode;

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
    use super::super::{DocumentCoreProperties, MAX_CORE_PROP_BYTES, PaneDockSide, UiScale};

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
    assert_eq!(std::mem::size_of::<super::super::CustomPropertyType>(), 1);
    let custom_ok = vec![
        super::super::DocumentCustomProperty {
            name: "Project".to_owned(),
            prop_type: super::super::CustomPropertyType::Text,
            value: "Rocx".to_owned(),
        },
        super::super::DocumentCustomProperty {
            name: "Revision".to_owned(),
            prop_type: super::super::CustomPropertyType::Number,
            value: "42".to_owned(),
        },
        super::super::DocumentCustomProperty {
            name: "PublishDate".to_owned(),
            prop_type: super::super::CustomPropertyType::Date,
            value: "2026-04-12T00:00:00Z".to_owned(),
        },
        super::super::DocumentCustomProperty {
            name: "Reviewed".to_owned(),
            prop_type: super::super::CustomPropertyType::Boolean,
            value: "true".to_owned(),
        },
    ];
    assert!(super::super::validate_custom_properties_list(&custom_ok).is_ok());

    let dup_names = vec![
        super::super::DocumentCustomProperty {
            name: "Tag".to_owned(),
            prop_type: super::super::CustomPropertyType::Text,
            value: "a".to_owned(),
        },
        super::super::DocumentCustomProperty {
            name: "tag".to_owned(),
            prop_type: super::super::CustomPropertyType::Text,
            value: "b".to_owned(),
        },
    ];
    assert!(super::super::validate_custom_properties_list(&dup_names).is_err());

    for bad in [
        super::super::DocumentCustomProperty {
            name: "   ".to_owned(),
            prop_type: super::super::CustomPropertyType::Text,
            value: "x".to_owned(),
        },
        super::super::DocumentCustomProperty {
            name: "Count".to_owned(),
            prop_type: super::super::CustomPropertyType::Number,
            value: "NaN".to_owned(),
        },
        super::super::DocumentCustomProperty {
            name: "Flag".to_owned(),
            prop_type: super::super::CustomPropertyType::Boolean,
            value: "yes".to_owned(),
        },
        super::super::DocumentCustomProperty {
            name: "Stamp".to_owned(),
            prop_type: super::super::CustomPropertyType::Date,
            value: "not-a-date".to_owned(),
        },
    ] {
        assert!(bad.validate().is_err());
    }
}

#[test]
fn m16_typography_drop_cap_variation_and_search_contracts_validate() {
    assert_m16_enum_sizes_and_defaults();
    assert_drop_cap_contract();
    assert_opentype_contract();
    assert_variation_contract();
}

#[test]
fn m17_publishing_table_and_citation_contracts_validate() {
    assert_m17_line_numbering_contract();
    assert_m17_citation_and_table_contracts();
}

#[test]
fn m18_graphics_shapes_smartart_barcode_and_form_contracts_validate() {
    assert_m18_color_mode_and_compression();
    assert_m18_image_effects();
    assert_m18_shape_contracts();
    assert_m18_smartart_contracts();
    assert_m18_barcode_and_form_contracts();
}

#[test]
fn m19_proofing_hyphenation_and_languagetool_contracts_validate() {
    assert_m19_word_spacing_and_across_page();
    assert_m19_hyphenation_settings();
    assert_m19_languagetool_and_rules();
    assert_m19_compliance_contracts();
    assert_m19_dictionary_and_thesaurus();
}

#[test]
fn m20_contracts_validate_and_fit_type_size_budgets() {
    assert_m20_policy_and_redaction_enums();
    assert_m20_print_enums();
    assert_m20_redaction_and_privacy_contracts();
}

#[test]
fn split_view_mode_predicates_wire_tokens_and_serde_roundtrip() {
    use super::super::SplitViewMode;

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
