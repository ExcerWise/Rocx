//! General OOXML field switches (`\*`, `\#`, `\@`), ISO-8601 date parsing,
//! and weekday/date/numeric picture formatters (delegating core logic to
//! [`rocx_store::field_switches`]).

use rocx_store::field_switches as store_sw;
pub use rocx_store::field_switches::{
    FieldCaseTransform, FieldPreserveFormat, apply_case_transform, format_datetime,
    format_numeric_picture, format_numeric_str_picture, parse_iso8601_datetime,
};
#[cfg(test)]
pub(crate) use rocx_store::field_switches::{
    hour_12, month_full_name, month_short_name, slice_matches_ci,
};

use crate::numbering::NumberFormat;

/// Parsed general switches (`\*`, `\#`, `\@`) applicable across evaluated Word fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GeneralFieldSwitches {
    pub number_format: Option<NumberFormat>,
    pub case_transform: Option<FieldCaseTransform>,
    pub picture_num: Option<String>,
    pub picture_date: Option<String>,
    pub preserve_format: Option<FieldPreserveFormat>,
}

const fn star_to_layout_number_format(fmt: store_sw::StarNumberFormat) -> NumberFormat {
    match fmt {
        store_sw::StarNumberFormat::Decimal => NumberFormat::Decimal,
        store_sw::StarNumberFormat::NumberInDash => NumberFormat::NumberInDash,
        store_sw::StarNumberFormat::UpperRoman => NumberFormat::UpperRoman,
        store_sw::StarNumberFormat::LowerRoman => NumberFormat::LowerRoman,
        store_sw::StarNumberFormat::UpperLetter => NumberFormat::UpperLetter,
        store_sw::StarNumberFormat::LowerLetter => NumberFormat::LowerLetter,
        store_sw::StarNumberFormat::Ordinal => NumberFormat::Ordinal,
        store_sw::StarNumberFormat::CardinalText => NumberFormat::CardinalText,
        store_sw::StarNumberFormat::OrdinalText => NumberFormat::OrdinalText,
        store_sw::StarNumberFormat::Hex => NumberFormat::Hex,
        store_sw::StarNumberFormat::DollarText => NumberFormat::DollarText,
    }
}

const fn layout_to_star_number_format(fmt: NumberFormat) -> Option<store_sw::StarNumberFormat> {
    match fmt {
        NumberFormat::Decimal => Some(store_sw::StarNumberFormat::Decimal),
        NumberFormat::NumberInDash => Some(store_sw::StarNumberFormat::NumberInDash),
        NumberFormat::UpperRoman => Some(store_sw::StarNumberFormat::UpperRoman),
        NumberFormat::LowerRoman => Some(store_sw::StarNumberFormat::LowerRoman),
        NumberFormat::UpperLetter => Some(store_sw::StarNumberFormat::UpperLetter),
        NumberFormat::LowerLetter => Some(store_sw::StarNumberFormat::LowerLetter),
        NumberFormat::Ordinal => Some(store_sw::StarNumberFormat::Ordinal),
        NumberFormat::CardinalText => Some(store_sw::StarNumberFormat::CardinalText),
        NumberFormat::OrdinalText => Some(store_sw::StarNumberFormat::OrdinalText),
        NumberFormat::Hex => Some(store_sw::StarNumberFormat::Hex),
        NumberFormat::DollarText => Some(store_sw::StarNumberFormat::DollarText),
        _ => None,
    }
}

pub(crate) fn parse_general_switches(args: &[String]) -> GeneralFieldSwitches {
    let parsed = store_sw::parse_store_general_switches(args);
    GeneralFieldSwitches {
        number_format: parsed.number_format.map(star_to_layout_number_format),
        case_transform: parsed.case_transform,
        picture_num: parsed.picture_num,
        picture_date: parsed.picture_date,
        preserve_format: parsed.preserve_format,
    }
}

/// Applies general `\*`, `\#`, and `\@` switches to an already-evaluated field string.
pub(crate) fn apply_general_switches_to_text(
    raw: String,
    switches: &GeneralFieldSwitches,
    apply_numeric_and_date: bool,
) -> String {
    let star_fmt = switches.number_format.and_then(layout_to_star_number_format);
    if !apply_numeric_and_date || switches.number_format.is_none() || star_fmt.is_some() {
        let store_switches = store_sw::StoreGeneralSwitches {
            number_format: star_fmt,
            case_transform: switches.case_transform,
            picture_num: switches.picture_num.clone(),
            picture_date: switches.picture_date.clone(),
            preserve_format: switches.preserve_format,
        };
        return store_sw::apply_store_switches_to_text(raw, &store_switches, apply_numeric_and_date);
    }

    let mut val = raw;
    if let Some(ref pic) = switches.picture_num
        && let Some(formatted) = format_numeric_str_picture(&val, pic)
    {
        val = formatted;
    } else if let Some(fmt) = switches.number_format
        && let Ok(n) = val.trim().parse::<u32>()
    {
        val = fmt.format_value(n);
    }
    if let Some(case) = switches.case_transform {
        val = apply_case_transform(&val, case);
    }
    val
}

#[cfg(test)]
mod tests {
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

        assert_eq!(apply_case_transform("hello world", FieldCaseTransform::Upper), "HELLO WORLD");
        assert_eq!(apply_case_transform("HELLO WORLD", FieldCaseTransform::Lower), "hello world");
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
        assert_eq!(format_numeric_picture(0.25, "0.0%").as_deref(), Some("25.0%"));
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
}
