use rocx_i18n::Locale;

use super::{
    LengthUnit, MAX_FONT_SIZE_PT, MIN_FONT_SIZE_PT, MeasurementError, MeasurementSystem,
    eval_angle_deg, eval_integer_usize, eval_length_pt, eval_percent, eval_scalar,
    format_angle_deg, format_length, format_num_trim, format_percent, parse_font_size_pt,
    split_measurement_list,
};

fn assert_close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "expected {expected}, got {actual}"
    );
}

#[test]
fn locale_tags_and_env_fallback_resolve_metric_vs_imperial() {
    assert_eq!(
        MeasurementSystem::from_locale_tag("en-US"),
        MeasurementSystem::Imperial
    );
    assert_eq!(
        MeasurementSystem::from_locale_tag("en_US.UTF-8"),
        MeasurementSystem::Imperial
    );
    assert_eq!(
        MeasurementSystem::from_locale_tag("en"),
        MeasurementSystem::Imperial
    );
    assert_eq!(
        MeasurementSystem::from_locale_tag("en-LR"),
        MeasurementSystem::Imperial
    );
    assert_eq!(
        MeasurementSystem::from_locale_tag("my-MM"),
        MeasurementSystem::Imperial
    );

    for tag in [
        "en-GB",
        "en-CA",
        "en-AU",
        "de-DE",
        "de_AT@euro",
        "fr-FR",
        "zh-Hans-CN",
        "es-419",
        "ja-JP",
        "ko",
        "ko-KR",
        "ar-SA",
        "pt-BR",
        "C",
        "POSIX",
        "",
    ] {
        assert_eq!(
            MeasurementSystem::from_locale_tag(tag),
            MeasurementSystem::Metric,
            "expected Metric for tag `{tag}`"
        );
    }

    assert_eq!(
        MeasurementSystem::from_locale(Locale::En),
        MeasurementSystem::Imperial
    );
    assert_eq!(
        MeasurementSystem::from_locale(Locale::De),
        MeasurementSystem::Metric
    );
    assert_eq!(
        MeasurementSystem::from_locale(Locale::Ko),
        MeasurementSystem::Metric
    );
    assert_eq!(
        MeasurementSystem::Metric.default_length_unit(),
        LengthUnit::Cm
    );
    assert_eq!(
        MeasurementSystem::Imperial.default_length_unit(),
        LengthUnit::In
    );

    assert_eq!(
        MeasurementSystem::detect_system_with(
            || Some("de-DE".to_owned()),
            |_| Some("en_US".to_owned())
        ),
        MeasurementSystem::Metric
    );
    assert_eq!(
        MeasurementSystem::detect_system_with(
            || None,
            |k| { (k == "LC_MEASUREMENT").then(|| "en_US.UTF-8".to_owned()) }
        ),
        MeasurementSystem::Imperial
    );
    assert_eq!(
        MeasurementSystem::detect_system_with(|| Some("  ".to_owned()), |_| None),
        MeasurementSystem::Metric
    );
}

#[test]
fn length_units_and_aliases_convert_accurately() {
    let cm_pt = 72.0 / 2.54;
    assert_close(eval_length_pt("1 cm", LengthUnit::Pt).unwrap(), cm_pt);
    assert_close(eval_length_pt("10 mm", LengthUnit::Pt).unwrap(), cm_pt);
    assert_close(
        eval_length_pt("1 dm", LengthUnit::Pt).unwrap(),
        10.0 * cm_pt,
    );
    assert_close(eval_length_pt("0.01 m", LengthUnit::Pt).unwrap(), cm_pt);
    assert_close(eval_length_pt("12 pt", LengthUnit::Cm).unwrap(), 12.0);
    assert_close(eval_length_pt("96 px", LengthUnit::Pt).unwrap(), 72.0);
    assert_close(eval_length_pt("1 pc", LengthUnit::Pt).unwrap(), 12.0);
    assert_close(eval_length_pt("20 twips", LengthUnit::Pt).unwrap(), 1.0);
    assert_close(eval_length_pt("20 dxa", LengthUnit::Pt).unwrap(), 1.0);
    assert_close(eval_length_pt("1 inch", LengthUnit::Pt).unwrap(), 72.0);
    assert_close(eval_length_pt("0.5\"", LengthUnit::Pt).unwrap(), 36.0);
    assert_close(eval_length_pt("2 Zoll", LengthUnit::Pt).unwrap(), 144.0);
    assert_close(eval_length_pt("1 ft", LengthUnit::Pt).unwrap(), 864.0);
    assert_close(eval_length_pt("1 yd", LengthUnit::Pt).unwrap(), 2592.0);

    assert_eq!(format_num_trim(-0.001), "0");
    assert_eq!(format_length(72.0, LengthUnit::In), "1 in");
    assert_eq!(format_length(cm_pt * 2.5, LengthUnit::Cm), "2.5 cm");
    assert_eq!(format_angle_deg(45.0), "45°");
    assert_eq!(format_percent(12.5), "12.5%");
}

#[test]
fn arithmetic_expressions_mixed_units_precedence_and_parens() {
    let cm_pt = 72.0 / 2.54;
    let mm_pt = 72.0 / 25.4;

    // Examples requested directly by the user:
    assert_close(
        eval_length_pt("1 cm + 5 mm", LengthUnit::Pt).unwrap(),
        1.5 * cm_pt,
    );
    assert_close(
        eval_length_pt("10 mm - 2 pt", LengthUnit::Cm).unwrap(),
        10.0 * mm_pt - 2.0,
    );
    assert_close(
        eval_length_pt("5 * 2 mm + 1pt", LengthUnit::Cm).unwrap(),
        10.0 * mm_pt + 1.0,
    );

    // Precedence, unary, parentheses, comma decimals, and implicit default unit propagation:
    assert_close(
        eval_length_pt("2 + 3 * 4 mm", LengthUnit::Cm).unwrap(),
        2.0 * cm_pt + 12.0 * mm_pt,
    );
    assert_close(
        eval_length_pt("(1 in + 2,54 cm) / 2", LengthUnit::Pt).unwrap(),
        72.0,
    );
    assert_close(
        eval_length_pt("(1 + 2) cm", LengthUnit::Pt).unwrap(),
        3.0 * cm_pt,
    );
    assert_close(
        eval_length_pt("-0.5 in + 36 pt", LengthUnit::Pt).unwrap(),
        0.0,
    );
    assert_close(
        eval_length_pt("+2.5cm−5mm", LengthUnit::Pt).unwrap(),
        2.0 * cm_pt,
    );
    assert_close(
        eval_length_pt("2 × 3 cm ÷ 2", LengthUnit::Pt).unwrap(),
        3.0 * cm_pt,
    );
    // Dimensionless ratio of two lengths applies default unit:
    assert_close(eval_length_pt("10 cm / 2 cm", LengthUnit::Pt).unwrap(), 5.0);

    assert_close(eval_angle_deg("90° / 2 + 15 deg").unwrap(), 60.0);
    assert_close(
        eval_angle_deg("1 rad").unwrap(),
        180.0 / std::f64::consts::PI,
    );
    assert_close(eval_percent("10% + 5.5 percent").unwrap(), 15.5);
    assert_close(eval_scalar("(1 + 0.5) lines").unwrap(), 1.5);
    assert_eq!(eval_integer_usize("2 * 3 + 1").unwrap(), 7);
    assert_eq!(eval_integer_usize("6 / 2").unwrap(), 3);
}

#[test]
fn expression_errors_and_list_splitting_cover_edge_cases() {
    assert_eq!(
        eval_length_pt("   ", LengthUnit::Pt),
        Err(MeasurementError::Empty)
    );
    assert_eq!(
        eval_length_pt(&"1".repeat(300), LengthUnit::Pt),
        Err(MeasurementError::TooLong)
    );
    let deep = format!("{}1{}", "(".repeat(40), ")".repeat(40));
    assert_eq!(
        eval_length_pt(&deep, LengthUnit::Pt),
        Err(MeasurementError::TooDeep)
    );
    assert_eq!(
        eval_length_pt("10 pt / 0", LengthUnit::Pt),
        Err(MeasurementError::DivisionByZero)
    );
    assert_eq!(
        eval_length_pt("1 cm * 2 mm", LengthUnit::Pt),
        Err(MeasurementError::InvalidDimensions)
    );
    assert_eq!(
        eval_length_pt("10 / 2 mm", LengthUnit::Pt),
        Err(MeasurementError::InvalidDimensions)
    );
    assert_eq!(
        eval_length_pt("(1 cm) mm", LengthUnit::Pt),
        Err(MeasurementError::InvalidDimensions)
    );
    assert_eq!(
        eval_length_pt("5 furlongs", LengthUnit::Pt),
        Err(MeasurementError::UnknownUnit)
    );
    assert_eq!(
        eval_length_pt("1.2.3 cm", LengthUnit::Pt),
        Err(MeasurementError::InvalidSyntax)
    );
    assert_eq!(
        eval_length_pt("()", LengthUnit::Pt),
        Err(MeasurementError::InvalidSyntax)
    );
    assert_eq!(
        eval_length_pt("1 cm 2 mm", LengthUnit::Pt),
        Err(MeasurementError::InvalidSyntax)
    );
    assert_eq!(
        eval_integer_usize("3 / 2"),
        Err(MeasurementError::InvalidSyntax)
    );
    assert_eq!(
        eval_integer_usize("2 pt"),
        Err(MeasurementError::UnknownUnit)
    );
    assert_eq!(
        eval_integer_usize("-1"),
        Err(MeasurementError::InvalidSyntax)
    );

    assert_eq!(
        split_measurement_list("6,35 cm, 10,16 cm; 2 in"),
        vec!["6,35 cm", " 10,16 cm", " 2 in"]
    );
}

#[test]
fn length_unit_step_points_and_inference_cover_all_units_and_modifiers() {
    use super::StepModifier;

    assert_close(
        LengthUnit::Cm.step_points(StepModifier::Normal),
        LengthUnit::Cm.to_points(0.1),
    );
    assert_close(
        LengthUnit::Cm.step_points(StepModifier::Coarse),
        LengthUnit::Cm.to_points(1.0),
    );
    assert_close(
        LengthUnit::Cm.step_points(StepModifier::Fine),
        LengthUnit::Cm.to_points(0.01),
    );
    assert_close(
        LengthUnit::Mm.step_points(StepModifier::Normal),
        LengthUnit::Mm.to_points(1.0),
    );
    assert_close(
        LengthUnit::Mm.step_points(StepModifier::Coarse),
        LengthUnit::Mm.to_points(10.0),
    );
    assert_close(
        LengthUnit::In.step_points(StepModifier::Normal),
        LengthUnit::In.to_points(0.1),
    );
    assert_close(
        LengthUnit::Px.step_points(StepModifier::Normal),
        LengthUnit::Px.to_points(1.0),
    );
    assert_close(
        LengthUnit::Px.step_points(StepModifier::Coarse),
        LengthUnit::Px.to_points(10.0),
    );
    assert_close(
        LengthUnit::Px.step_points(StepModifier::Fine),
        LengthUnit::Px.to_points(1.0),
    );

    assert_eq!(
        LengthUnit::infer_from_text("1.5 cm", LengthUnit::Pt),
        LengthUnit::Cm
    );
    assert_eq!(
        LengthUnit::infer_from_text("12 mm", LengthUnit::Cm),
        LengthUnit::Mm
    );
    assert_eq!(
        LengthUnit::infer_from_text("24 px", LengthUnit::Pt),
        LengthUnit::Px
    );
    assert_eq!(
        LengthUnit::infer_from_text("2\"", LengthUnit::Cm),
        LengthUnit::In
    );
    assert_eq!(
        LengthUnit::infer_from_text("10", LengthUnit::Cm),
        LengthUnit::Cm
    );
}

#[test]
fn parse_font_size_pt_handles_units_decimals_expressions_and_bounds() {
    assert_close(parse_font_size_pt("10cm").unwrap(), 283.5);
    assert_close(parse_font_size_pt(" 200 px ").unwrap(), 150.0);
    assert_close(parse_font_size_pt("1in").unwrap(), 72.0);
    assert_close(parse_font_size_pt("12pt").unwrap(), 12.0);
    assert_close(parse_font_size_pt("14,5").unwrap(), 14.5);
    assert_close(parse_font_size_pt("12pt + 4px").unwrap(), 15.0);
    assert_close(parse_font_size_pt("1pc").unwrap(), 12.0);
    assert_close(parse_font_size_pt("25.4mm").unwrap(), 72.0);
    assert_close(parse_font_size_pt("200twip").unwrap(), 10.0);
    assert_close(parse_font_size_pt("1").unwrap(), MIN_FONT_SIZE_PT);
    assert_close(parse_font_size_pt("1638").unwrap(), MAX_FONT_SIZE_PT);
    assert_close(parse_font_size_pt("0.995").unwrap(), MIN_FONT_SIZE_PT);
    assert_close(parse_font_size_pt("1638.005").unwrap(), MAX_FONT_SIZE_PT);
    assert_eq!(
        parse_font_size_pt("0.5"),
        Err(MeasurementError::InvalidSyntax)
    );
    assert_eq!(
        parse_font_size_pt("1639"),
        Err(MeasurementError::InvalidSyntax)
    );
    assert_eq!(parse_font_size_pt(""), Err(MeasurementError::Empty));
    assert_eq!(
        parse_font_size_pt("abc"),
        Err(MeasurementError::InvalidSyntax)
    );
    assert_eq!(
        parse_font_size_pt("12foo"),
        Err(MeasurementError::UnknownUnit)
    );
    assert_eq!(
        parse_font_size_pt("1 / 0"),
        Err(MeasurementError::DivisionByZero)
    );
}
