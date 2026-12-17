use super::{
    FieldCaseTransform, FieldPreserveFormat, GeneralFieldSwitches, apply_case_transform,
    apply_general_switches_to_text, format_datetime, format_numeric_picture,
    format_numeric_str_picture, parse_general_switches, parse_iso8601_datetime,
};
use crate::numbering::NumberFormat;

#[test]
fn parse_general_switches_and_apply_case_and_number_formats() {
    let sw = parse_general_switches(&[
        "\\*".to_owned(),
        "Caps".to_owned(),
        "\\*".to_owned(),
        "MERGEFORMAT".to_owned(),
        "\\#".to_owned(),
        "$#,##0.00".to_owned(),
        "\\@".to_owned(),
        "dddd, MMM d, yyyy".to_owned(),
    ]);
    assert_eq!(sw.case_transform, Some(FieldCaseTransform::Caps));
    assert_eq!(sw.preserve_format, Some(FieldPreserveFormat::MergeFormat));
    assert_eq!(sw.picture_num.as_deref(), Some("$#,##0.00"));
    assert_eq!(sw.picture_date.as_deref(), Some("dddd, MMM d, yyyy"));

    assert_eq!(
        apply_case_transform("hello world", FieldCaseTransform::Upper),
        "HELLO WORLD"
    );
    assert_eq!(
        apply_case_transform("HELLO WORLD", FieldCaseTransform::Lower),
        "hello world"
    );
    assert_eq!(
        apply_case_transform("hello world-foo", FieldCaseTransform::FirstCap),
        "Hello world-foo"
    );
    assert_eq!(
        apply_case_transform("the quick brown", FieldCaseTransform::Caps),
        "The Quick Brown"
    );

    assert_eq!(
        apply_general_switches_to_text(
            "4".to_owned(),
            &GeneralFieldSwitches {
                number_format: Some(NumberFormat::UpperRoman),
                ..Default::default()
            },
            true,
        ),
        "IV"
    );
    assert_eq!(
        apply_general_switches_to_text(
            "3".to_owned(),
            &GeneralFieldSwitches {
                number_format: Some(NumberFormat::Ordinal),
                ..Default::default()
            },
            true,
        ),
        "3rd"
    );
    assert_eq!(
        apply_general_switches_to_text(
            "42".to_owned(),
            &GeneralFieldSwitches {
                number_format: Some(NumberFormat::CardinalText),
                case_transform: Some(FieldCaseTransform::Upper),
                ..Default::default()
            },
            true,
        ),
        "FORTY-TWO"
    );
    assert_eq!(
        apply_general_switches_to_text(
            "255".to_owned(),
            &GeneralFieldSwitches {
                number_format: Some(NumberFormat::Hex),
                ..Default::default()
            },
            true,
        ),
        "FF"
    );
    assert_eq!(
        apply_general_switches_to_text(
            "1234.5".to_owned(),
            &GeneralFieldSwitches {
                picture_num: Some("#,##0.00;(#,##0.00);\"zero\"".to_owned()),
                ..Default::default()
            },
            true,
        ),
        "1,234.50"
    );
    assert_eq!(
        format_numeric_str_picture("0", "#,##0;(#,##0);\"NIL\"").as_deref(),
        Some("NIL")
    );
    assert_eq!(
        format_numeric_picture(0.25, "0.0%").as_deref(),
        Some("25.0%")
    );
}

#[test]
fn parse_iso8601_and_weekday_am_pm_pictures() {
    let dt = parse_iso8601_datetime("2024-02-29T14:05:09Z").expect("valid leap date");
    assert_eq!(dt.year, 2024);
    assert_eq!(dt.month, 2);
    assert_eq!(dt.day, 29);
    assert_eq!(dt.hour, 14);
    assert_eq!(dt.minute, 5);
    assert_eq!(dt.second, 9);
    assert_eq!(
        format_datetime(dt, "dddd, d MMM yyyy 'at' h:mm am/pm"),
        "Thursday, 29 Feb 2024 at 2:05 pm"
    );
    assert_eq!(format_datetime(dt, "ddd a/p"), "Thu p");
    assert!(parse_iso8601_datetime("2024-13-01T00:00:00Z").is_none());
    assert!(parse_iso8601_datetime("2023-02-29T00:00:00Z").is_none());
    assert!(parse_iso8601_datetime("2024-04-31T00:00:00Z").is_none());
    assert!(parse_iso8601_datetime("2024-02-29T14:05:09.123+02:00").is_some());
    assert!(parse_iso8601_datetime("2024-02-29T14:05:09garbage").is_none());
    assert!(parse_iso8601_datetime("2024-02-01T12:00:00+😀").is_none());
    assert!(parse_iso8601_datetime("2024-02-😀").is_none());
    assert!(parse_iso8601_datetime("2024-02-01T😀").is_none());
    assert!(parse_iso8601_datetime("not-a-date").is_none());
    assert_eq!(
        apply_general_switches_to_text(
            "2097152".to_owned(),
            &GeneralFieldSwitches {
                number_format: Some(NumberFormat::Decimal),
                ..Default::default()
            },
            true,
        ),
        "2097152"
    );
}
