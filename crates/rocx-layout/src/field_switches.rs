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
    let star_fmt = switches
        .number_format
        .and_then(layout_to_star_number_format);
    if !apply_numeric_and_date || switches.number_format.is_none() || star_fmt.is_some() {
        let store_switches = store_sw::StoreGeneralSwitches {
            number_format: star_fmt,
            case_transform: switches.case_transform,
            picture_num: switches.picture_num.clone(),
            picture_date: switches.picture_date.clone(),
            preserve_format: switches.preserve_format,
        };
        return store_sw::apply_store_switches_to_text(
            raw,
            &store_switches,
            apply_numeric_and_date,
        );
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
mod tests;
