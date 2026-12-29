//! Multilingual ordinal recognition for spellchecking and auto-superscript typing.

use crate::language::LanguageTag;

/// Result of classifying a token against language-specific ordinal rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OrdinalCheck {
    /// The token is a valid ordinal for the target language.
    ValidOrdinal,
    /// The token is an ordinal with the wrong suffix for its numeric value.
    InvalidOrdinal {
        /// Suggested corrected ordinal preserving digits and suffix casing.
        suggestion: String,
    },
    /// The token is not recognized as an ordinal for the target language.
    NotOrdinal,
}

/// Checks whether `token` is a valid or misspelled ordinal for BCP-47 tag `lang`.
///
/// Zero values (`0st`, `0th`, `0:e`, etc.) and common unit/technical tokens (`10cm`, `100px`,
/// `2D`, `3D`, `4K`, `5G`, `12h`, `2026s`, `0x1f`) return [`OrdinalCheck::NotOrdinal`].
#[must_use]
pub fn check_ordinal_token(token: &str, lang: &str) -> OrdinalCheck {
    let Some((digits, suffix)) = split_positive_ordinal_parts(token) else {
        return OrdinalCheck::NotOrdinal;
    };
    if suffix.is_empty() {
        return OrdinalCheck::NotOrdinal;
    }

    let tag = LanguageTag::parse(lang);
    match tag.language() {
        "en" => check_english(digits, suffix),
        "fr" => check_french(digits, suffix),
        "nl" => check_dutch(digits, suffix),
        "es" => check_spanish(digits, suffix),
        "pt" => check_portuguese(suffix),
        "it" | "gl" => check_italian_galician(suffix),
        "ca" => check_catalan(digits, suffix),
        "sv" => check_swedish(digits, suffix),
        "ga" => check_irish(suffix),
        "cy" => check_welsh(digits, suffix),
        "ro" => check_romanian(suffix),
        "el" => check_greek(suffix),
        "ru" | "uk" | "bg" => check_cyrillic(suffix),
        "tr" => check_turkish(suffix),
        "fi" => check_finnish(suffix),
        "de" | "da" | "nb" | "nn" | "no" | "cs" | "sk" | "hu" | "hr" | "sl" | "et" | "lv"
        | "lt" | "pl" | "is" => check_period(suffix),
        _ => OrdinalCheck::NotOrdinal,
    }
}

/// Returns the `(start, end)` byte range of the ordinal suffix to auto-superscript in
/// `text_before_caret`, or `None` if auto-superscripting does not apply.
///
/// Auto-superscripting is enabled only for languages whose standard typography superscripts
/// alphabetic ordinal suffixes (`en`, `fr`, `nl`, `ca`, `ga`, `cy`). It intentionally returns
/// `None` for `es`, `pt`, `it`, `gl` (spellcheck recognition only), period-ordinal languages,
/// and colon/hyphen ordinal languages.
#[must_use]
pub fn ordinal_superscript_suffix_byte_range(
    text_before_caret: &str,
    lang: &str,
) -> Option<(usize, usize)> {
    let tag = LanguageTag::parse(lang);
    if !matches!(tag.language(), "en" | "fr" | "nl" | "ca" | "ga" | "cy") {
        return None;
    }

    let token_start = trailing_token_start(text_before_caret);
    let token = &text_before_caret[token_start..];
    if token.is_empty() {
        return None;
    }
    if check_ordinal_token(token, lang) != OrdinalCheck::ValidOrdinal {
        return None;
    }

    let digit_len = leading_ascii_digits_len(token);
    if digit_len == 0 || digit_len >= token.len() {
        return None;
    }
    Some((token_start + digit_len, text_before_caret.len()))
}

/// Returns the start byte index of the trailing token before the caret, bounded by start-of-string,
/// whitespace, or opening punctuation.
pub fn trailing_token_start(text: &str) -> usize {
    for (idx, ch) in text.char_indices().rev() {
        if ch.is_whitespace() || is_opening_punctuation(ch) {
            return idx + ch.len_utf8();
        }
    }
    0
}

/// Returns the byte length of leading ASCII digits in `s`.
pub fn leading_ascii_digits_len(s: &str) -> usize {
    s.bytes().take_while(u8::is_ascii_digit).count()
}

fn is_opening_punctuation(ch: char) -> bool {
    matches!(ch, '(' | '[' | '{' | '"' | '\'' | '“' | '‘')
}

fn split_positive_ordinal_parts(token: &str) -> Option<(&str, &str)> {
    let digit_len = leading_ascii_digits_len(token);
    if digit_len == 0 || digit_len >= token.len() {
        return None;
    }
    let digits = &token[..digit_len];
    let suffix = &token[digit_len..];
    // Reject zero (`0st`, `0th`) and zero-padded codes (`01a`).
    if digits.starts_with('0') {
        return None;
    }
    Some((digits, suffix))
}

fn mod_10(digits: &str) -> u8 {
    digits.bytes().last().map_or(0, |b| b.saturating_sub(b'0'))
}

fn mod_100(digits: &str) -> u8 {
    let bytes = digits.as_bytes();
    let ones = bytes.last().map_or(0, |b| b.saturating_sub(b'0'));
    let tens = if bytes.len() >= 2 {
        bytes[bytes.len() - 2].saturating_sub(b'0')
    } else {
        0
    };
    tens * 10 + ones
}

fn is_all_alpha_uppercase(s: &str) -> bool {
    let mut saw_alpha = false;
    for ch in s.chars() {
        if ch.is_alphabetic() {
            saw_alpha = true;
            if !ch.is_uppercase() {
                return false;
            }
        }
    }
    saw_alpha
}

fn format_suggestion(digits: &str, original_suffix: &str, expected_lower: &str) -> String {
    if is_all_alpha_uppercase(original_suffix) {
        format!("{digits}{}", expected_lower.to_uppercase())
    } else {
        format!("{digits}{expected_lower}")
    }
}

fn check_english(digits: &str, suffix: &str) -> OrdinalCheck {
    let lower = suffix.to_ascii_lowercase();
    if !matches!(lower.as_str(), "st" | "nd" | "rd" | "th") {
        return OrdinalCheck::NotOrdinal;
    }
    let expected = match mod_100(digits) {
        11..=13 => "th",
        _ => match mod_10(digits) {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        },
    };
    if lower == expected {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::InvalidOrdinal {
            suggestion: format_suggestion(digits, suffix, expected),
        }
    }
}

fn check_french(digits: &str, suffix: &str) -> OrdinalCheck {
    let lower = suffix.to_lowercase();
    if !matches!(
        lower.as_str(),
        "er" | "re" | "ère" | "e" | "es" | "ème" | "èmes" | "nd" | "nde" | "d" | "de"
    ) {
        return OrdinalCheck::NotOrdinal;
    }
    let valid = match digits {
        "1" => matches!(lower.as_str(), "er" | "re" | "ère" | "e"),
        "2" => matches!(
            lower.as_str(),
            "nd" | "nde" | "d" | "de" | "e" | "es" | "ème" | "èmes"
        ),
        _ => matches!(lower.as_str(), "e" | "es" | "ème" | "èmes"),
    };
    if valid {
        OrdinalCheck::ValidOrdinal
    } else {
        let expected = if digits == "1" { "er" } else { "e" };
        OrdinalCheck::InvalidOrdinal {
            suggestion: format_suggestion(digits, suffix, expected),
        }
    }
}

fn check_dutch(digits: &str, suffix: &str) -> OrdinalCheck {
    let lower = suffix.to_ascii_lowercase();
    if !matches!(lower.as_str(), "e" | "ste" | "de") {
        return OrdinalCheck::NotOrdinal;
    }
    if lower == "e" {
        return OrdinalCheck::ValidOrdinal;
    }
    let is_ste = digits == "1"
        || digits == "8"
        || digits.len() >= 3
        || (digits.len() == 2 && digits.as_bytes()[0] >= b'2');
    let expected = if is_ste { "ste" } else { "de" };
    if lower == expected {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::InvalidOrdinal {
            suggestion: format_suggestion(digits, suffix, expected),
        }
    }
}

fn check_spanish(digits: &str, suffix: &str) -> OrdinalCheck {
    let body = suffix.strip_prefix('.').unwrap_or(suffix);
    if matches!(body, "º" | "ª" | "ºs" | "ªs") {
        return OrdinalCheck::ValidOrdinal;
    }
    let lower = body.to_ascii_lowercase();
    if matches!(lower.as_str(), "os" | "as") {
        return OrdinalCheck::ValidOrdinal;
    }
    if lower == "er" {
        if matches!(digits, "1" | "3") {
            return OrdinalCheck::ValidOrdinal;
        }
        return OrdinalCheck::InvalidOrdinal {
            suggestion: format!("{digits}º"),
        };
    }
    OrdinalCheck::NotOrdinal
}

fn check_portuguese(suffix: &str) -> OrdinalCheck {
    let body = suffix.strip_prefix('.').unwrap_or(suffix);
    if matches!(body, "º" | "ª" | "ºs" | "ªs") {
        return OrdinalCheck::ValidOrdinal;
    }
    let lower = body.to_ascii_lowercase();
    if matches!(lower.as_str(), "os" | "as") {
        return OrdinalCheck::ValidOrdinal;
    }
    OrdinalCheck::NotOrdinal
}

fn check_italian_galician(suffix: &str) -> OrdinalCheck {
    let body = suffix.strip_prefix('.').unwrap_or(suffix);
    if matches!(body, "º" | "ª") {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::NotOrdinal
    }
}

fn check_catalan(digits: &str, suffix: &str) -> OrdinalCheck {
    let lower = suffix.to_lowercase();
    if lower == "a" {
        return OrdinalCheck::ValidOrdinal;
    }
    if !matches!(lower.as_str(), "r" | "n" | "t" | "è" | "é") {
        return OrdinalCheck::NotOrdinal;
    }
    let valid = match digits {
        "1" | "3" => lower == "r",
        "2" => lower == "n",
        "4" => lower == "t",
        _ => matches!(lower.as_str(), "è" | "é"),
    };
    if valid {
        OrdinalCheck::ValidOrdinal
    } else {
        let expected = match digits {
            "1" | "3" => "r",
            "2" => "n",
            "4" => "t",
            _ => "è",
        };
        OrdinalCheck::InvalidOrdinal {
            suggestion: format_suggestion(digits, suffix, expected),
        }
    }
}

fn check_swedish(digits: &str, suffix: &str) -> OrdinalCheck {
    let lower = suffix.to_ascii_lowercase();
    if !matches!(lower.as_str(), ":a" | ":e") {
        return OrdinalCheck::NotOrdinal;
    }
    let expected = match mod_100(digits) {
        11 | 12 => ":e",
        _ => match mod_10(digits) {
            1 | 2 => ":a",
            _ => ":e",
        },
    };
    if lower == expected {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::InvalidOrdinal {
            suggestion: format_suggestion(digits, suffix, expected),
        }
    }
}

fn check_irish(suffix: &str) -> OrdinalCheck {
    if matches!(suffix, "ú" | "Ú") {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::NotOrdinal
    }
}

fn check_welsh(digits: &str, suffix: &str) -> OrdinalCheck {
    let lower = suffix.to_ascii_lowercase();
    if matches!(digits, "1" | "2" | "3" | "4") {
        let expected = match digits {
            "1" => "af",
            "2" => "il",
            _ => "ydd",
        };
        if lower == expected {
            return OrdinalCheck::ValidOrdinal;
        }
        if matches!(lower.as_str(), "af" | "il" | "ydd" | "ed") {
            return OrdinalCheck::InvalidOrdinal {
                suggestion: format_suggestion(digits, suffix, expected),
            };
        }
        return OrdinalCheck::NotOrdinal;
    }
    if matches!(lower.as_str(), "ed" | "fed" | "eg" | "ain") {
        return OrdinalCheck::ValidOrdinal;
    }
    if matches!(lower.as_str(), "af" | "il" | "ydd") {
        return OrdinalCheck::InvalidOrdinal {
            suggestion: format_suggestion(digits, suffix, "ed"),
        };
    }
    OrdinalCheck::NotOrdinal
}

fn check_romanian(suffix: &str) -> OrdinalCheck {
    let lower = suffix.to_ascii_lowercase();
    if matches!(lower.as_str(), "-a" | "-lea") {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::NotOrdinal
    }
}

fn check_greek(suffix: &str) -> OrdinalCheck {
    let lower = suffix.to_lowercase();
    if matches!(
        lower.as_str(),
        "ος" | "η" | "ο" | "ου" | "ης" | "ων" | "οι" | "ες" | "α"
    ) {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::NotOrdinal
    }
}

fn check_cyrillic(suffix: &str) -> OrdinalCheck {
    let Some(ending) = suffix.strip_prefix('-') else {
        return OrdinalCheck::NotOrdinal;
    };
    let lower = ending.to_lowercase();
    if matches!(
        lower.as_str(),
        "й" | "я"
            | "е"
            | "го"
            | "му"
            | "м"
            | "ю"
            | "ї"
            | "і"
            | "є"
            | "ви"
            | "ри"
            | "ти"
            | "та"
            | "то"
            | "те"
            | "ый"
            | "ая"
            | "ое"
            | "ий"
            | "его"
            | "ому"
            | "ым"
            | "им"
            | "ем"
            | "ые"
            | "ых"
            | "ыми"
            | "их"
            | "ими"
            | "ую"
            | "ей"
            | "ой"
            | "ій"
    ) {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::NotOrdinal
    }
}

fn check_turkish(suffix: &str) -> OrdinalCheck {
    if suffix == "." {
        return OrdinalCheck::ValidOrdinal;
    }
    let Some(ending) = suffix
        .strip_prefix('\'')
        .or_else(|| suffix.strip_prefix('’'))
    else {
        return OrdinalCheck::NotOrdinal;
    };
    let lower = ending.to_lowercase();
    if matches!(
        lower.as_str(),
        "inci" | "ıncı" | "uncu" | "üncü" | "nci" | "ncı" | "ncu" | "ncü"
    ) {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::NotOrdinal
    }
}

fn check_finnish(suffix: &str) -> OrdinalCheck {
    if suffix == "." || suffix.eq_ignore_ascii_case(":s") {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::NotOrdinal
    }
}

fn check_period(suffix: &str) -> OrdinalCheck {
    if suffix == "." {
        OrdinalCheck::ValidOrdinal
    } else {
        OrdinalCheck::NotOrdinal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_valid_invalid_and_case_preservation() {
        for valid in [
            "1st", "2nd", "3rd", "4th", "10th", "11th", "12th", "13th", "20th", "21st", "22nd",
            "23rd", "24th", "101st", "111th", "112th", "113th", "121st", "1ST", "2ND", "3RD",
            "11TH",
        ] {
            assert_eq!(
                check_ordinal_token(valid, "en-US"),
                OrdinalCheck::ValidOrdinal,
                "{valid}"
            );
        }

        let cases = [
            ("1th", "1st"),
            ("2st", "2nd"),
            ("3nd", "3rd"),
            ("4st", "4th"),
            ("11st", "11th"),
            ("12nd", "12th"),
            ("13rd", "13th"),
            ("21th", "21st"),
            ("111ST", "111TH"),
            ("1TH", "1ST"),
        ];
        for (bad, expected) in cases {
            assert_eq!(
                check_ordinal_token(bad, "en-GB"),
                OrdinalCheck::InvalidOrdinal {
                    suggestion: expected.to_owned(),
                },
                "{bad}"
            );
        }
    }

    #[test]
    fn rejects_zero_padded_and_unit_tokens() {
        for token in [
            "", "0", "0st", "0th", "01st", "0x1f", "100px", "10cm", "2D", "3D", "4K", "5G", "12h",
            "2026s", "abc", "st", "1",
        ] {
            assert_eq!(
                check_ordinal_token(token, "en-US"),
                OrdinalCheck::NotOrdinal,
                "{token}"
            );
        }
        assert_eq!(check_ordinal_token("0:e", "sv"), OrdinalCheck::NotOrdinal);
        assert_eq!(check_ordinal_token("0.", "de"), OrdinalCheck::NotOrdinal);
        assert_eq!(check_ordinal_token("0-й", "ru"), OrdinalCheck::NotOrdinal);
    }

    #[test]
    fn french_dutch_and_catalan_rules() {
        for valid in [
            "1er", "1re", "1ère", "1e", "2nd", "2nde", "2d", "2de", "2e", "2es", "2ème", "2èmes",
            "3e", "4ème", "10èmes", "1ER", "4ÈME",
        ] {
            assert_eq!(
                check_ordinal_token(valid, "fr-FR"),
                OrdinalCheck::ValidOrdinal,
                "{valid}"
            );
        }
        assert_eq!(
            check_ordinal_token("1ème", "fr"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "1er".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("3er", "fr-CA"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "3e".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("3ER", "fr"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "3E".to_owned(),
            }
        );

        for valid in [
            "1e", "1ste", "2e", "2de", "7de", "8ste", "9de", "19de", "20ste", "100ste",
        ] {
            assert_eq!(
                check_ordinal_token(valid, "nl-NL"),
                OrdinalCheck::ValidOrdinal,
                "{valid}"
            );
        }
        assert_eq!(
            check_ordinal_token("1de", "nl"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "1ste".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("2ste", "nl"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "2de".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("8de", "nl"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "8ste".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("12ste", "nl"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "12de".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("20de", "nl"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "20ste".to_owned(),
            }
        );

        for valid in ["1r", "1a", "2n", "2a", "3r", "4t", "5è", "5é", "10a", "1R"] {
            assert_eq!(
                check_ordinal_token(valid, "ca-ES"),
                OrdinalCheck::ValidOrdinal,
                "{valid}"
            );
        }
        assert_eq!(
            check_ordinal_token("1n", "ca"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "1r".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("2r", "ca"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "2n".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("5r", "ca"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "5è".to_owned(),
            }
        );
    }

    #[test]
    fn romance_ordinals_recognize_only_and_never_superscript() {
        for (lang, tokens) in [
            (
                "es-ES",
                vec![
                    "1º", "1ª", "1ºs", "1ªs", "1os", "1as", "1er", "3er", "1.º", "3.er",
                ],
            ),
            ("pt-BR", vec!["1º", "2ª", "3ºs", "4ªs", "1os", "2as", "1.ª"]),
            ("it-IT", vec!["1º", "2ª", "1.º"]),
            ("gl-ES", vec!["1º", "2ª"]),
        ] {
            for token in tokens {
                assert_eq!(
                    check_ordinal_token(token, lang),
                    OrdinalCheck::ValidOrdinal,
                    "{lang}:{token}"
                );
                assert_eq!(
                    ordinal_superscript_suffix_byte_range(token, lang),
                    None,
                    "must not superscript {lang}:{token}"
                );
            }
            assert_eq!(ordinal_superscript_suffix_byte_range("1a", lang), None);
            assert_eq!(ordinal_superscript_suffix_byte_range("1o", lang), None);
        }
        assert_eq!(
            check_ordinal_token("2er", "es"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "2º".to_owned(),
            }
        );
        assert_eq!(check_ordinal_token("1er", "pt"), OrdinalCheck::NotOrdinal);
        assert_eq!(check_ordinal_token("1os", "it"), OrdinalCheck::NotOrdinal);
    }

    #[test]
    fn swedish_irish_welsh_romanian_greek_cyrillic_and_period_languages() {
        for valid in [
            "1:a", "2:a", "3:e", "11:e", "12:e", "21:a", "22:a", "103:e", "1:A",
        ] {
            assert_eq!(
                check_ordinal_token(valid, "sv-SE"),
                OrdinalCheck::ValidOrdinal,
                "{valid}"
            );
        }
        assert_eq!(
            check_ordinal_token("1:e", "sv"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "1:a".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("11:a", "sv"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "11:e".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("3:a", "sv"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "3:e".to_owned(),
            }
        );

        assert_eq!(
            check_ordinal_token("1ú", "ga-IE"),
            OrdinalCheck::ValidOrdinal
        );
        assert_eq!(check_ordinal_token("12Ú", "ga"), OrdinalCheck::ValidOrdinal);

        for valid in ["1af", "2il", "3ydd", "4ydd", "5ed", "7fed", "11eg", "21ain"] {
            assert_eq!(
                check_ordinal_token(valid, "cy"),
                OrdinalCheck::ValidOrdinal,
                "{valid}"
            );
        }
        assert_eq!(
            check_ordinal_token("1il", "cy"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "1af".to_owned(),
            }
        );
        assert_eq!(
            check_ordinal_token("5af", "cy"),
            OrdinalCheck::InvalidOrdinal {
                suggestion: "5ed".to_owned(),
            }
        );

        assert_eq!(
            check_ordinal_token("1-a", "ro-RO"),
            OrdinalCheck::ValidOrdinal
        );
        assert_eq!(
            check_ordinal_token("2-lea", "ro"),
            OrdinalCheck::ValidOrdinal
        );

        for valid in ["1ος", "2η", "3ο", "4ου", "5ης", "6ων", "7οι", "8ες", "9α"] {
            assert_eq!(
                check_ordinal_token(valid, "el-GR"),
                OrdinalCheck::ValidOrdinal,
                "{valid}"
            );
        }

        for (lang, tok) in [
            ("ru-RU", "1-й"),
            ("ru", "2-го"),
            ("ru", "3-му"),
            ("uk-UA", "1-ї"),
            ("bg-BG", "1-ви"),
            ("bg", "2-ри"),
            ("bg", "3-ти"),
            ("bg", "4-та"),
            ("bg", "5-то"),
            ("bg", "6-те"),
        ] {
            assert_eq!(
                check_ordinal_token(tok, lang),
                OrdinalCheck::ValidOrdinal,
                "{lang}:{tok}"
            );
        }

        for lang in [
            "de", "da", "nb", "nn", "no", "fi", "cs", "sk", "hu", "hr", "sl", "et", "lv", "lt",
            "pl", "tr", "is",
        ] {
            assert_eq!(
                check_ordinal_token("1.", lang),
                OrdinalCheck::ValidOrdinal,
                "{lang}"
            );
            assert_eq!(
                ordinal_superscript_suffix_byte_range("1.", lang),
                None,
                "{lang}"
            );
        }
        assert_eq!(
            check_ordinal_token("1'inci", "tr-TR"),
            OrdinalCheck::ValidOrdinal
        );
        assert_eq!(
            check_ordinal_token("2’nci", "tr"),
            OrdinalCheck::ValidOrdinal
        );
        assert_eq!(
            check_ordinal_token("1:s", "fi-FI"),
            OrdinalCheck::ValidOrdinal
        );
        assert_eq!(
            check_ordinal_token("1st", "ja-JP"),
            OrdinalCheck::NotOrdinal
        );
    }

    #[test]
    fn superscript_suffix_byte_ranges_respect_boundaries_and_utf8() {
        assert_eq!(
            ordinal_superscript_suffix_byte_range("1st", "en-US"),
            Some((1, 3))
        );
        assert_eq!(
            ordinal_superscript_suffix_byte_range("See (21st", "en"),
            Some((7, 9))
        );
        assert_eq!(
            ordinal_superscript_suffix_byte_range("\"2ème", "fr-FR"),
            Some((2, 6))
        );
        assert_eq!(
            ordinal_superscript_suffix_byte_range("“1er", "fr"),
            Some((4, 6))
        );
        assert_eq!(
            ordinal_superscript_suffix_byte_range("1ste", "nl"),
            Some((1, 4))
        );
        assert_eq!(
            ordinal_superscript_suffix_byte_range("1a", "ca"),
            Some((1, 2))
        );
        assert_eq!(
            ordinal_superscript_suffix_byte_range("5è", "ca"),
            Some((1, 3))
        );
        assert_eq!(
            ordinal_superscript_suffix_byte_range("3ú", "ga"),
            Some((1, 3))
        );
        assert_eq!(
            ordinal_superscript_suffix_byte_range("2il", "cy"),
            Some((1, 3))
        );

        assert_eq!(ordinal_superscript_suffix_byte_range("1th", "en-US"), None);
        assert_eq!(
            ordinal_superscript_suffix_byte_range("foo1st", "en-US"),
            None
        );
        assert_eq!(ordinal_superscript_suffix_byte_range("1st ", "en-US"), None);
        assert_eq!(ordinal_superscript_suffix_byte_range("1:a", "sv-SE"), None);
        assert_eq!(ordinal_superscript_suffix_byte_range("1-й", "ru-RU"), None);
        assert_eq!(ordinal_superscript_suffix_byte_range("1-a", "ro-RO"), None);
        assert_eq!(ordinal_superscript_suffix_byte_range("1ος", "el-GR"), None);
        assert_eq!(
            ordinal_superscript_suffix_byte_range("1'inci", "tr-TR"),
            None
        );
        assert_eq!(ordinal_superscript_suffix_byte_range("1:s", "fi-FI"), None);
        assert_eq!(ordinal_superscript_suffix_byte_range("1a", "es-ES"), None);
        assert_eq!(ordinal_superscript_suffix_byte_range("1o", "pt-PT"), None);
        assert_eq!(ordinal_superscript_suffix_byte_range("1º", "it-IT"), None);
        assert_eq!(ordinal_superscript_suffix_byte_range("1ª", "gl-ES"), None);
        assert_eq!(ordinal_superscript_suffix_byte_range("", "en-US"), None);
    }

    #[test]
    fn proof_engine_spellcheck_handles_chunk_and_word_ordinals() {
        use rocx_contracts::NodeId;

        use crate::{ProofCategory, ProofEngine, ProofRunInput};

        let mut engine = ProofEngine::new();

        // Valid English ordinals pass; wrong suffix flags with exact suggestion.
        let en = engine
            .check_paragraph(
                NodeId(1),
                &[ProofRunInput {
                    text: "The 1st, 2nd, 3rd, 11th, and 1th items.",
                    lang: Some("en-US"),
                    no_proof: false,
                }],
            )
            .expect("en ordinals");
        assert_eq!(en.len(), 1);
        assert_eq!(en[0].category, ProofCategory::Spelling);
        assert_eq!(en[0].suggestions, vec!["1st".to_owned()]);
        assert_eq!(en[0].utf16_start, 29);
        assert_eq!(en[0].utf16_end, 32);

        // Hyphenated compound splits so word-level ordinal check catches `1th` and accepts `1st`.
        let compound = engine
            .check_paragraph(
                NodeId(2),
                &[ProofRunInput {
                    text: "1st-century and 1th-century",
                    lang: Some("en-US"),
                    no_proof: false,
                }],
            )
            .expect("compound ordinals");
        assert_eq!(compound.len(), 1);
        assert_eq!(compound[0].suggestions, vec!["1st".to_owned()]);
        assert_eq!(compound[0].utf16_start, 16);
        assert_eq!(compound[0].utf16_end, 19);

        // Chunk-level colon/hyphen ordinals work even without a dictionary for sv/ru/ro.
        let sv_valid = engine
            .check_paragraph(
                NodeId(3),
                &[ProofRunInput {
                    text: "1:a (2:a) 11:e",
                    lang: Some("sv-SE"),
                    no_proof: false,
                }],
            )
            .expect("sv valid");
        assert!(sv_valid.is_empty());

        let sv_invalid = engine
            .check_paragraph(
                NodeId(4),
                &[ProofRunInput {
                    text: "1:e",
                    lang: Some("sv-SE"),
                    no_proof: false,
                }],
            )
            .expect("sv invalid");
        assert_eq!(sv_invalid.len(), 1);
        assert_eq!(sv_invalid[0].suggestions, vec!["1:a".to_owned()]);

        let cyr_ro = engine
            .check_paragraph(
                NodeId(5),
                &[
                    ProofRunInput {
                        text: "1-й ",
                        lang: Some("ru-RU"),
                        no_proof: false,
                    },
                    ProofRunInput {
                        text: "2-lea",
                        lang: Some("ro-RO"),
                        no_proof: false,
                    },
                ],
            )
            .expect("ru and ro valid");
        assert!(cyr_ro.is_empty());

        // Romance ordinals recognized without error.
        let es = engine
            .check_paragraph(
                NodeId(6),
                &[ProofRunInput {
                    text: "1º 1ª 1er 3er",
                    lang: Some("es-ES"),
                    no_proof: false,
                }],
            )
            .expect("es valid");
        assert!(es.is_empty());

        // no_proof suppresses invalid ordinal flagging.
        let suppressed = engine
            .check_paragraph(
                NodeId(7),
                &[ProofRunInput {
                    text: "1th",
                    lang: Some("en-US"),
                    no_proof: true,
                }],
            )
            .expect("suppressed");
        assert!(suppressed.is_empty());

        // Custom/ignored word suppresses invalid ordinal flagging.
        engine.add_custom_word("1th");
        let ignored = engine
            .check_paragraph(
                NodeId(8),
                &[ProofRunInput {
                    text: "1th",
                    lang: Some("en-US"),
                    no_proof: false,
                }],
            )
            .expect("custom ignored");
        assert!(ignored.is_empty());
    }
}
