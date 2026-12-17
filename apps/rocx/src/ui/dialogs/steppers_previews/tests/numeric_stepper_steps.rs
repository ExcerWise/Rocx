use super::*;

#[test]
fn numeric_stepper_steps_unit_expressions_integers_percents_and_clamps_bounds() {
    let metric = MeasurementSystem::Metric;
    let imperial = MeasurementSystem::Imperial;

    let cm_quarter = default_length_step_pt(metric);
    let up_metric = step_numeric_field(
        "1 cm + 5 mm",
        StepperValueKind::LengthPt {
            step_pt: cm_quarter,
            min_pt: 0.0,
            max_pt: LengthUnit::Cm.to_points(5.0),
        },
        1,
        metric,
    )
    .expect("metric +1 step");
    assert_eq!(up_metric, "1.75 cm");

    let down_metric = step_numeric_field(
        "1 cm + 5 mm",
        StepperValueKind::LengthPt {
            step_pt: cm_quarter,
            min_pt: 0.0,
            max_pt: LengthUnit::Cm.to_points(5.0),
        },
        -1,
        metric,
    )
    .expect("metric -1 step");
    assert_eq!(down_metric, "1.25 cm");

    let up_imperial = step_numeric_field(
        "1 cm + 5 mm",
        StepperValueKind::LengthPt {
            step_pt: default_length_step_pt(imperial),
            min_pt: 0.0,
            max_pt: LengthUnit::In.to_points(10.0),
        },
        1,
        imperial,
    )
    .expect("imperial +1 step");
    let up_imp_pt = eval_length_pt(&up_imperial, LengthUnit::In).expect("valid imperial");
    assert!(up_imperial.ends_with(" in"));
    assert!((up_imp_pt - (LengthUnit::Cm.to_points(1.5) + 7.2)).abs() < 0.8);

    // Clamps cleanly at min & max without overflow even on extreme delta_steps.
    let clamped_min = step_numeric_field(
        "1 cm",
        StepperValueKind::LengthPt {
            step_pt: cm_quarter,
            min_pt: 0.0,
            max_pt: 72.0,
        },
        -10_000,
        metric,
    )
    .expect("clamp min");
    assert_eq!(clamped_min, "0 cm");

    let clamped_max = step_numeric_field(
        "1 cm",
        StepperValueKind::LengthPt {
            step_pt: cm_quarter,
            min_pt: 0.0,
            max_pt: LengthUnit::Cm.to_points(2.0),
        },
        i32::MAX,
        metric,
    )
    .expect("clamp max");
    assert_eq!(clamped_max, "2 cm");

    // Explicit LengthInUnit preserves target unit regardless of MeasurementSystem.
    assert_eq!(
        step_numeric_field(
            "12 pt + 4 px",
            StepperValueKind::LengthInUnit {
                unit: LengthUnit::Pt,
                step_pt: 0.5,
                min_pt: 0.0,
                max_pt: 100.0,
            },
            1,
            imperial,
        )
        .unwrap(),
        "15.5 pt"
    );

    // Integer stepping + extreme delta clamping without overflow.
    let int_up = step_numeric_field(
        "2 + 1",
        StepperValueKind::Integer {
            step: 1,
            min: 1,
            max: 45,
        },
        2,
        metric,
    )
    .expect("int +2");
    assert_eq!(int_up, "5");
    let int_max = step_numeric_field(
        "44",
        StepperValueKind::Integer {
            step: 10,
            min: 1,
            max: 45,
        },
        i32::MAX,
        metric,
    )
    .expect("int clamp max");
    assert_eq!(int_max, "45");
    let int_min = step_numeric_field(
        "2",
        StepperValueKind::Integer {
            step: 5,
            min: 1,
            max: 45,
        },
        i32::MIN,
        metric,
    )
    .expect("int clamp min");
    assert_eq!(int_min, "1");
    assert_eq!(
        step_numeric_field(
            "-2",
            StepperValueKind::Integer {
                step: 1,
                min: -5,
                max: 5,
            },
            -1,
            metric,
        )
        .unwrap(),
        "-3"
    );

    // FontSizePt, Percent, AngleDeg, Scalar.
    assert_eq!(
        step_numeric_field("11 pt", StepperValueKind::FontSizePt, 1, metric).unwrap(),
        "12 pt"
    );
    assert_eq!(
        step_numeric_field("1 pt", StepperValueKind::FontSizePt, -5, metric).unwrap(),
        "1 pt"
    );
    assert_eq!(
        step_numeric_field(
            "10% + 5%",
            StepperValueKind::Percent {
                step: 2.5,
                min: 0.0,
                max: 99.0,
            },
            2,
            metric,
        )
        .unwrap(),
        "20%"
    );
    assert_eq!(
        step_numeric_field("90° / 2", StepperValueKind::AngleDeg, 1, metric).unwrap(),
        "46°"
    );
    assert_eq!(
        step_numeric_field("360°", StepperValueKind::AngleDeg, 5, metric).unwrap(),
        "360°"
    );
    assert_eq!(
        step_numeric_field(
            "1.15",
            StepperValueKind::Scalar {
                step: 0.05,
                min: 0.05,
                max: 100.0,
            },
            1,
            metric,
        )
        .unwrap(),
        "1.2"
    );

    // Graceful invalid / empty string / invalid bounds handling.
    assert!(step_numeric_field("", StepperValueKind::FontSizePt, 1, metric).is_err());
    assert!(step_numeric_field("   ", StepperValueKind::AngleDeg, -1, metric).is_err());
    assert!(step_numeric_field("abc", StepperValueKind::FontSizePt, 1, metric).is_err());
    assert!(step_numeric_field("1 / 0", StepperValueKind::FontSizePt, 1, metric).is_err());
    assert!(
        step_numeric_field(
            "1.5",
            StepperValueKind::Integer {
                step: 1,
                min: 1,
                max: 10,
            },
            1,
            metric,
        )
        .is_err()
    );
    assert!(
        step_numeric_field(
            "5",
            StepperValueKind::Integer {
                step: 1,
                min: 10,
                max: 1,
            },
            1,
            metric,
        )
        .is_err()
    );
    assert!(
        step_numeric_field(
            "5 pt",
            StepperValueKind::LengthPt {
                step_pt: f64::NAN,
                min_pt: 0.0,
                max_pt: 10.0,
            },
            1,
            metric,
        )
        .is_err()
    );
}

#[test]
fn dialog_live_preview_models_reflect_font_paragraph_page_and_border_changes() {
    let cat = catalog(Locale::En);
    verify_font_preview_spec(cat);
    verify_paragraph_preview_spec();
    verify_page_setup_preview_spec();
    verify_borders_and_style_preview_specs();
}

#[test]
fn host_stepper_dispatch_updates_all_dialog_fields_and_image_aspect_lock() {
    let sys = MeasurementSystem::Metric;
    let mut host = DialogHost::default();
    host.image.unit = ImageDimensionUnit::Cm;
    host.image.lock_aspect_ratio = true;
    host.image.aspect_ratio = 2.0;
    host.image.width_pt_text = "10 cm".to_owned();
    host.image.height_pt_text = "5 cm".to_owned();

    // Image width step also updates paired height when aspect ratio is locked.
    let (next_w, paired) = apply_step_to_dialog_host(
        &mut host,
        "image.width",
        None,
        StepperValueKind::LengthInUnit {
            unit: LengthUnit::Cm,
            step_pt: image_unit_step_pt(ImageDimensionUnit::Cm),
            min_pt: 1.0,
            max_pt: 1584.0,
        },
        4,
        sys,
    )
    .expect("image width step");
    assert_eq!(next_w, "11 cm");
    assert_eq!(paired, Some(("image.height", "5.5 cm".to_owned())));
    assert_eq!(host.image.height_pt_text, "5.5 cm");

    // Borders width step updates width_eighths_pt.
    let (next_bdr, _) = apply_step_to_dialog_host(
        &mut host,
        "borders.width",
        None,
        StepperValueKind::LengthInUnit {
            unit: LengthUnit::Pt,
            step_pt: 0.25,
            min_pt: 0.25,
            max_pt: 12.0,
        },
        2,
        sys,
    )
    .expect("borders width");
    assert_eq!(next_bdr, "1.25 pt");
    assert_eq!(host.borders.width_eighths_pt, 10);

    // Page width step switches preset to custom.
    let (next_pw, _) = apply_step_to_dialog_host(
        &mut host,
        "page.width",
        Some("20 cm"),
        StepperValueKind::LengthPt {
            step_pt: default_length_step_pt(sys),
            min_pt: 72.0,
            max_pt: 1584.0,
        },
        2,
        sys,
    )
    .expect("page width");
    assert_eq!(next_pw, "20.5 cm");
    assert_eq!(host.page_setup.preset, "custom");

    // Spot-check all remaining dialog numeric keys.
    let cases = [
        ("font.size", StepperValueKind::FontSizePt, "12 pt"),
        (
            "para.before",
            StepperValueKind::LengthInUnit {
                unit: LengthUnit::Pt,
                step_pt: 2.0,
                min_pt: 0.0,
                max_pt: 1584.0,
            },
            "2 pt",
        ),
        (
            "page.cols_count",
            StepperValueKind::Integer {
                step: 1,
                min: 1,
                max: 45,
            },
            "2",
        ),
        (
            "page_borders.space",
            StepperValueKind::LengthInUnit {
                unit: LengthUnit::Pt,
                step_pt: 1.0,
                min_pt: 0.0,
                max_pt: 31.0,
            },
            "25 pt",
        ),
        (
            "table.insert_cols",
            StepperValueKind::Integer {
                step: 1,
                min: 1,
                max: 32,
            },
            "4",
        ),
        ("image.rot", StepperValueKind::AngleDeg, "1°"),
        (
            "image.crop_l",
            StepperValueKind::Percent {
                step: 1.0,
                min: 0.0,
                max: 99.0,
            },
            "1%",
        ),
        ("style.new_size", StepperValueKind::FontSizePt, "12 pt"),
        ("style.mod_size", StepperValueKind::FontSizePt, "12 pt"),
        (
            "dropcap.lines",
            StepperValueKind::Integer {
                step: 1,
                min: 1,
                max: 10,
            },
            "4",
        ),
        (
            "dropcap.chars",
            StepperValueKind::Integer {
                step: 1,
                min: 1,
                max: 10,
            },
            "2",
        ),
        (
            "dropcap.distance",
            StepperValueKind::LengthInUnit {
                unit: LengthUnit::Pt,
                step_pt: 1.0,
                min_pt: 0.0,
                max_pt: 72.0,
            },
            "1 pt",
        ),
    ];
    for (key, kind, expected) in cases {
        let (out, _) = apply_step_to_dialog_host(&mut host, key, None, kind, 1, sys)
            .unwrap_or_else(|| panic!("failed stepping `{key}`"));
        assert_eq!(out, expected, "unexpected step output for `{key}`");
    }
    assert!(
        apply_step_to_dialog_host(
            &mut host,
            "unknown.key",
            None,
            StepperValueKind::FontSizePt,
            1,
            sys,
        )
        .is_none()
    );
}

#[test]
fn stepper_tooltips_and_preview_strings_are_localized_across_all_14_locales() {
    use super::super::{
        page_setup_preview_summary, stepper_button_tooltips, style_preview_sample_text,
    };

    let en = catalog(Locale::En);
    let en_tips = stepper_button_tooltips(en);
    let page = PageSetupDialogState {
        orientation: "landscape".to_owned(),
        ..PageSetupDialogState::default()
    };
    let en_summary = page_setup_preview_summary(&page, 3, en);
    let en_sample = style_preview_sample_text(en);
    assert_eq!(en_summary, "Landscape · 3 col");
    assert_eq!(en_sample, "AaBbCcYyZz — Sample Style Paragraph");

    for locale in Locale::ALL {
        let cat = catalog(locale);
        let (dec, inc) = stepper_button_tooltips(cat);
        assert!(!dec.trim().is_empty() && !dec.contains("??"));
        assert!(!inc.trim().is_empty() && !inc.contains("??"));

        let summary = page_setup_preview_summary(&page, 3, cat);
        assert!(!summary.trim().is_empty() && !summary.contains("??"));
        assert!(summary.contains('3'), "missing col count in {locale:?}");

        let sample = style_preview_sample_text(cat);
        assert!(!sample.trim().is_empty() && !sample.contains("??"));

        if locale != Locale::En {
            assert_ne!(
                (dec, inc),
                en_tips,
                "untranslated stepper tips in {locale:?}"
            );
            assert_ne!(
                summary, en_summary,
                "untranslated page summary in {locale:?}"
            );
            assert_ne!(sample, en_sample, "untranslated style sample in {locale:?}");
        }
    }
}

#[test]
fn drop_cap_preview_spec_tracks_mode_lines_chars_and_distance() {
    use super::super::build_drop_cap_preview_spec;
    use rocx_contracts::DropCapMode;

    let st = super::super::DropCapDialogState {
        mode: DropCapMode::Dropped,
        font_family: "Georgia".to_owned(),
        lines_text: "4".to_owned(),
        char_count_text: "2".to_owned(),
        distance_pt_text: "7.2 pt".to_owned(),
        validation_error: None,
    };
    let spec = build_drop_cap_preview_spec(&st);
    assert_eq!(spec.mode, DropCapMode::Dropped);
    assert_eq!(spec.lines, 4);
    assert_eq!(spec.cap_sample, "Dr");
    assert_eq!(spec.font_family, "Georgia");
    assert!((spec.distance_pt - 7.2).abs() < 1e-6);
}

#[test]
fn table_style_preview_spec_composites_corners_banding_and_live_edits() {
    use std::collections::BTreeMap;

    use rocx_store::{
        OoxmlProperty, StyleDefinition, StyleKind, TableStyleConditional, TableStyleRegion,
    };

    use super::super::build_table_style_preview_spec;

    let mut def = StyleDefinition::new(StyleKind::Table, "MatrixGrid", "Matrix Grid");
    def.tc_pr.push(OoxmlProperty::with_attrs(
        "shd",
        [("val", "clear"), ("color", "auto"), ("fill", "FFFFFF")],
    ));
    def.tbl_style_pr.push(TableStyleConditional {
        region: TableStyleRegion::FirstRow,
        p_pr: Vec::new(),
        r_pr: vec![OoxmlProperty::flag("b")],
        tbl_pr: Vec::new(),
        tbl_borders: Vec::new(),
        tr_pr: Vec::new(),
        tc_pr: vec![OoxmlProperty::with_attrs(
            "shd",
            [("val", "clear"), ("color", "auto"), ("fill", "112233")],
        )],
        tc_borders: Vec::new(),
    });
    def.tbl_style_pr.push(TableStyleConditional {
        region: TableStyleRegion::NwCell,
        p_pr: Vec::new(),
        r_pr: vec![OoxmlProperty::flag("i")],
        tbl_pr: Vec::new(),
        tbl_borders: Vec::new(),
        tr_pr: Vec::new(),
        tc_pr: vec![OoxmlProperty::with_attrs(
            "shd",
            [("val", "clear"), ("color", "auto"), ("fill", "AA0000")],
        )],
        tc_borders: Vec::new(),
    });

    let mut defs = BTreeMap::new();
    defs.insert("MatrixGrid".to_owned(), def);
    let mut st = super::super::TableStyleDialogState {
        table_style_ids: vec!["MatrixGrid".to_owned()],
        style_id: "MatrixGrid".to_owned(),
        style_defs: defs,
        ..Default::default()
    };
    st.load_region_fields();
    st.select_region(Some(TableStyleRegion::Band2Horz));
    st.cell_fill_hex = "EEEEEE".to_owned();
    st.border_style = "dashed".to_owned();

    let spec = build_table_style_preview_spec(&st);
    assert_eq!(spec.cells[0][0].fill_hex.as_deref(), Some("AA0000"));
    assert!(spec.cells[0][0].italic);
    assert_eq!(spec.cells[0][1].fill_hex.as_deref(), Some("112233"));
    assert!(spec.cells[0][1].bold);
    assert_eq!(spec.cells[2][1].fill_hex.as_deref(), Some("EEEEEE"));
    assert_eq!(spec.cells[2][1].border_style, "dashed");

    // Removing FirstRow reverts row 0 header cells to base fill instead of header fill.
    st.select_region(Some(TableStyleRegion::FirstRow));
    st.remove_region = true;
    let removed_spec = build_table_style_preview_spec(&st);
    assert_eq!(removed_spec.cells[0][1].fill_hex.as_deref(), Some("FFFFFF"));
    assert_eq!(removed_spec.cells[2][1].fill_hex.as_deref(), Some("EEEEEE"));
}

#[test]
fn insert_index_columns_stepper_updates_text_clamps_and_recomputes_preview() {
    let sys = MeasurementSystem::Metric;
    let mut host = DialogHost::default();
    host.insert_index.preview_rows.clear();
    host.insert_index.validation_error = Some("stale error".to_owned());

    let kind = StepperValueKind::Integer {
        step: 1,
        min: 1,
        max: 4,
    };

    let (inc_out, inc_paired) =
        apply_step_to_dialog_host(&mut host, "index.columns", None, kind, 1, sys)
            .expect("index.columns step increment");
    assert_eq!(inc_out, "3");
    assert!(inc_paired.is_none());
    assert_eq!(host.insert_index.columns_text, "3");
    assert_eq!(host.insert_index.columns_clamped(), 3);
    assert!(host.insert_index.validation_error.is_none());
    assert!(!host.insert_index.preview_rows.is_empty());

    let (dec_out, _) = apply_step_to_dialog_host(&mut host, "index.columns", None, kind, -2, sys)
        .expect("index.columns step decrement");
    assert_eq!(dec_out, "1");
    assert_eq!(host.insert_index.columns_text, "1");
    assert_eq!(host.insert_index.columns_clamped(), 1);

    let (clamped_min, _) =
        apply_step_to_dialog_host(&mut host, "index.columns", None, kind, -1, sys)
            .expect("index.columns clamp min");
    assert_eq!(clamped_min, "1");
    assert_eq!(host.insert_index.columns_text, "1");

    let (clamped_max, _) =
        apply_step_to_dialog_host(&mut host, "index.columns", None, kind, 10, sys)
            .expect("index.columns clamp max");
    assert_eq!(clamped_max, "4");
    assert_eq!(host.insert_index.columns_text, "4");
    assert_eq!(host.insert_index.columns_clamped(), 4);
}

#[test]
fn compress_image_steppers_clamp_quality_and_custom_ppi() {
    let sys = MeasurementSystem::Metric;
    let mut host = DialogHost::default();
    let q_kind = StepperValueKind::Integer {
        step: 5,
        min: 10,
        max: 100,
    };
    let (q_up, _) = apply_step_to_dialog_host(&mut host, "compress.quality", None, q_kind, 1, sys)
        .expect("quality inc");
    assert_eq!(q_up, "90");
    assert_eq!(host.compress_image.jpeg_quality_text, "90");

    let (q_min, _) =
        apply_step_to_dialog_host(&mut host, "compress.quality", None, q_kind, -50, sys)
            .expect("quality clamp min");
    assert_eq!(q_min, "10");

    let ppi_kind = StepperValueKind::Integer {
        step: 25,
        min: 1,
        max: 2400,
    };
    let (ppi_up, _) =
        apply_step_to_dialog_host(&mut host, "compress.custom_ppi", None, ppi_kind, 2, sys)
            .expect("ppi inc");
    assert_eq!(ppi_up, "200");
    assert_eq!(host.compress_image.custom_ppi_text, "200");
}

#[test]
fn shape_properties_steppers_step_stroke_width_and_margins() {
    let sys = MeasurementSystem::Metric;
    let mut host = DialogHost::default();
    let stroke_kind = StepperValueKind::LengthInUnit {
        unit: crate::measurement::LengthUnit::Pt,
        step_pt: 0.25,
        min_pt: 0.0,
        max_pt: 72.0,
    };
    let (sw_up, _) =
        apply_step_to_dialog_host(&mut host, "shape.stroke_width", None, stroke_kind, 2, sys)
            .expect("stroke width inc");
    assert_eq!(sw_up, "1.5 pt");
    assert_eq!(host.shape_properties.stroke_width_pt_text, "1.5 pt");

    let margin_kind = StepperValueKind::LengthInUnit {
        unit: crate::measurement::LengthUnit::Pt,
        step_pt: 1.0,
        min_pt: 0.0,
        max_pt: 360.0,
    };
    let (ml_up, _) =
        apply_step_to_dialog_host(&mut host, "shape.margin_l", None, margin_kind, 1, sys)
            .expect("margin left inc");
    assert_eq!(ml_up, "8.2 pt");
    assert_eq!(host.shape_properties.margin_left_pt_text, "8.2 pt");
}

#[test]
fn m19_hyphenation_and_languagetool_steppers_and_blur_normalize() {
    let sys = MeasurementSystem::Imperial;
    let mut host = DialogHost::default();
    let zone_kind = StepperValueKind::LengthInUnit {
        unit: crate::measurement::LengthUnit::Pt,
        step_pt: 2.0,
        min_pt: 0.0,
        max_pt: 720.0,
    };
    let (zone_up, _) = apply_step_to_dialog_host(&mut host, "hyph.zone", None, zone_kind, 2, sys)
        .expect("hyph zone step");
    assert_eq!(zone_up, "22 pt");
    assert_eq!(host.hyphenation.zone_pt_text, "22 pt");

    let int_kind = StepperValueKind::Integer {
        step: 1,
        min: 0,
        max: 16,
    };
    let (cons_up, _) =
        apply_step_to_dialog_host(&mut host, "hyph.consecutive", None, int_kind, 3, sys)
            .expect("hyph consecutive step");
    assert_eq!(cons_up, "3");

    let pct_kind = StepperValueKind::Percent {
        step: 5.0,
        min: 25.0,
        max: 400.0,
    };
    let (ws_up, _) = apply_step_to_dialog_host(&mut host, "hyph.ws_min", None, pct_kind, 1, sys)
        .expect("hyph ws_min step");
    assert_eq!(ws_up, "85%");

    let lt_kind = StepperValueKind::Integer {
        step: 250,
        min: 100,
        max: 30_000,
    };
    let (lt_up, _) =
        apply_step_to_dialog_host(&mut host, "settings.lt_timeout", None, lt_kind, -20, sys)
            .expect("lt timeout clamped min");
    assert_eq!(lt_up, "100");
    host.settings.languagetool_timeout_ms_text = "99999".to_owned();
    assert!(
        super::super::super::normalize_host_field_on_blur(&mut host, "settings.lt_timeout")
            .is_none()
    );
    host.settings.languagetool_timeout_ms_text = "2000 + 500".to_owned();
    let (norm_lt, _) =
        super::super::super::normalize_host_field_on_blur(&mut host, "settings.lt_timeout")
            .expect("blur normalize lt_timeout");
    assert_eq!(norm_lt, "2500");

    host.hyphenation.word_spacing_max_text = "140".to_owned();
    let (norm_ws, _) = super::super::super::normalize_host_field_on_blur(&mut host, "hyph.ws_max")
        .expect("blur format ws_max");
    assert_eq!(norm_ws, "140%");
}

#[test]
fn font_decoration_geometry_spans_full_width_and_splits_double_strike() {
    let width = 180.0_f32;
    let height = 28.0_f32;

    // Dotted & dashed must extend nearly all the way across wide text, not stop early.
    let dotted =
        super::super::compute_font_decorations(width, height, true, "dotted", false, false);
    assert!(dotted.bars.len() >= 45);
    assert!(dotted.bars.last().unwrap().0 + dotted.bars.last().unwrap().2 >= width - 4.0);

    let dashed = super::super::compute_font_decorations(width, height, true, "dash", false, false);
    assert!(dashed.bars.len() >= 20);
    assert!(dashed.bars.last().unwrap().0 + dashed.bars.last().unwrap().2 >= width - 7.5);

    let wave = super::super::compute_font_decorations(width, height, true, "wave", false, false);
    assert!(wave.wave_points.len() >= 40);
    assert!((wave.wave_points.last().unwrap().0 - width).abs() < 1e-3);

    // Double strikethrough must produce two distinct parallel bars around the midline.
    let dbl_strike =
        super::super::compute_font_decorations(width, height, false, "none", true, true);
    assert_eq!(dbl_strike.bars.len(), 2);
    let y_gap = (dbl_strike.bars[1].1 - dbl_strike.bars[0].1).abs();
    assert!(
        y_gap >= 3.0,
        "double strike lines must stay separated (gap={y_gap})"
    );
}

#[test]
fn mouse_scroll_step_kind_and_modifiers_step_units_accurately() {
    let len_kind = StepperValueKind::LengthPt {
        step_pt: 1.0,
        min_pt: 0.0,
        max_pt: 1584.0,
    };
    let metric = MeasurementSystem::Metric;

    let check = |raw: &str, modifier: StepModifier, expected_unit: LengthUnit, expected: &str| {
        let kind = super::super::mouse_scroll_step_kind(raw, len_kind, metric, modifier);
        match kind {
            StepperValueKind::LengthInUnit { unit, step_pt, .. } => {
                assert_eq!(unit, expected_unit);
                let stepped = super::super::step_numeric_field(raw, kind, 1, metric)
                    .expect("step_numeric_field");
                assert_eq!(stepped, expected, "raw={raw} step_pt={step_pt}");
            }
            other => panic!("unexpected kind: {other:?}"),
        }
    };

    // Base steps per unit
    check("1 cm", StepModifier::Normal, LengthUnit::Cm, "1.1 cm");
    check("10 mm", StepModifier::Normal, LengthUnit::Mm, "11 mm");
    check("1 in", StepModifier::Normal, LengthUnit::In, "1.1 in");
    check("10 px", StepModifier::Normal, LengthUnit::Px, "11 px");
    check("12 pt", StepModifier::Normal, LengthUnit::Pt, "13 pt");

    // Shift = 10x coarse
    check("1 cm", StepModifier::Coarse, LengthUnit::Cm, "2 cm");
    check("10 mm", StepModifier::Coarse, LengthUnit::Mm, "20 mm");
    check("1 in", StepModifier::Coarse, LengthUnit::In, "2 in");
    check("10 px", StepModifier::Coarse, LengthUnit::Px, "20 px");

    // Ctrl = 0.1x fine (px floored at 1 px, pt = 0.5 pt)
    check("1 cm", StepModifier::Fine, LengthUnit::Cm, "1.01 cm");
    check("10 mm", StepModifier::Fine, LengthUnit::Mm, "10.1 mm");
    check("1 in", StepModifier::Fine, LengthUnit::In, "1.01 in");
    check("10 px", StepModifier::Fine, LengthUnit::Px, "11 px");
    check("12 pt", StepModifier::Fine, LengthUnit::Pt, "12.5 pt");
}

#[test]
fn scroll_delta_direction_and_standalone_numeric_fields() {
    assert_eq!(
        super::super::scroll_direction_from_delta(gpui_kit::ScrollDelta::Lines(gpui_kit::point(
            0.0, 1.0
        ))),
        1
    );
    assert_eq!(
        super::super::scroll_direction_from_delta(gpui_kit::ScrollDelta::Lines(gpui_kit::point(
            0.0, -2.0
        ))),
        -1
    );
    assert_eq!(
        super::super::scroll_direction_from_delta(gpui_kit::ScrollDelta::Pixels(gpui_kit::point(
            gpui_kit::px(0.0),
            gpui_kit::px(0.0)
        ))),
        0
    );

    assert_eq!(super::super::parse_rgb_u24("#f0a"), Some(0xFF00AA));
    assert_eq!(super::super::parse_rgb_u24("auto"), None);

    let mut host = super::super::DialogHost::default();
    let sys = MeasurementSystem::Metric;
    let copies_kind = StepperValueKind::Integer {
        step: 1,
        min: 1,
        max: 999,
    };
    let (next, _) =
        apply_step_to_dialog_host(&mut host, "print.copies", Some("2"), copies_kind, 1, sys)
            .expect("step print.copies");
    assert_eq!(next, "3");

    let cols_kind = StepperValueKind::Integer {
        step: 1,
        min: 1,
        max: 63,
    };
    let (next, _) = apply_step_to_dialog_host(
        &mut host,
        "table.convert_cols",
        Some("4"),
        cols_kind,
        -1,
        sys,
    )
    .expect("step convert_cols");
    assert_eq!(next, "3");

    let wm_kind = StepperValueKind::Percent {
        step: 5.0,
        min: 10.0,
        max: 500.0,
    };
    let (next, _) =
        apply_step_to_dialog_host(&mut host, "watermark.pic_scale", None, wm_kind, 1, sys)
            .expect("step watermark auto->105%");
    assert_eq!(next, "105%");

    let pb_state = super::super::super::formatting_dialogs::PageBordersDialogState {
        top: true,
        bottom: true,
        left: false,
        right: false,
        border_style: "double".to_owned(),
        width_eighths_pt: 12,
        color_hex: "1F4E79".to_owned(),
        ..Default::default()
    };
    let pb_spec = super::super::build_page_borders_preview_spec(&pb_state);
    assert!(pb_spec.top && pb_spec.bottom && !pb_spec.left && !pb_spec.right);
    assert!(pb_spec.is_double);
    assert_eq!(pb_spec.width_eighths_pt, 12);
    assert_eq!(pb_spec.border_color_rgb, Some(0x1F4E79));
    assert_eq!(pb_spec.shading_fill_rgb, None);
}
