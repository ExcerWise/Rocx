use super::{
    AIUEO_FULL, AIUEO_HALF, ARABIC_ABJAD_28, ARABIC_ALPHA_28, BULGARIAN_LOWER,
    CHINESE_LEGAL_SIMPLIFIED, CHINESE_SIMPLIFIED, CjkProfile, ENCLOSED_IDEOGRAPHS, HANGUL_DIGITS,
    HANJA_DIGITS, HEBREW_22, HINDI_CONSONANTS, HINDI_DIGITS, HINDI_UNDER_100, HINDI_VOWELS,
    IDEOGRAPH_DIGITS, IDEOGRAPH_TRADITIONAL, IDEOGRAPH_ZODIAC, IROHA_FULL, IROHA_HALF,
    JAPANESE_COUNTING, JAPANESE_LEGAL, MAX_MARKER_TEXT_LENGTH, NumberFormat, RUSSIAN_LOWER,
    RUSSIAN_UPPER, SINO_DIGITS, TAIWANESE_LEGAL_TRADITIONAL, TAIWANESE_TRADITIONAL,
    THAI_CONSONANTS, THAI_DIGITS, capitalize_first, cardinal_words, format_ordinal,
    format_ordinal_text, format_upper_letter, format_upper_roman,
};

pub(super) fn format_chicago(value: u32) -> String {
    const GLYPHS: [&str; 4] = ["*", "†", "‡", "§"];
    if value == 0 {
        return GLYPHS[0].to_owned();
    }
    let idx = ((value - 1) % 4) as usize;
    let repeat = (((value - 1) / 4) + 1).min(8) as usize;
    GLYPHS[idx].repeat(repeat)
}

pub(super) fn format_ganada(value: u32) -> String {
    if value == 0 {
        return String::new();
    }
    const L_INDICES: [u32; 14] = [0, 2, 3, 5, 6, 7, 9, 11, 12, 14, 15, 16, 17, 18];
    const V_INDICES: [u32; 6] = [0, 4, 8, 13, 18, 20];
    let zero_based = (value - 1) as usize;
    let l = L_INDICES[zero_based % L_INDICES.len()];
    let v = V_INDICES[(zero_based / L_INDICES.len()) % V_INDICES.len()];
    let code = 0xAC00 + (l * 21 + v) * 28;
    char::from_u32(code).map_or_else(String::new, |ch| ch.to_string())
}

pub(super) fn format_chosung(value: u32) -> String {
    if value == 0 {
        return String::new();
    }
    const JAMO: [&str; 14] = [
        "ㄱ", "ㄴ", "ㄷ", "ㄹ", "ㅁ", "ㅂ", "ㅅ", "ㅇ", "ㅈ", "ㅊ", "ㅋ", "ㅌ", "ㅍ", "ㅎ",
    ];
    let zero_based = (value - 1) as usize;
    let glyph = JAMO[zero_based % JAMO.len()];
    let repeat = ((zero_based / JAMO.len()) + 1).min(MAX_MARKER_TEXT_LENGTH);
    glyph.repeat(repeat)
}

pub(super) fn format_korean_digits(value: u32, table: &[&str; 10]) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() * 3);
    for b in digits.bytes() {
        out.push_str(table[usize::from(b - b'0')]);
    }
    out
}

pub(super) fn format_korean_under_10000(n: u32) -> String {
    const PLACES: [(u32, &str); 4] = [(1000, "천"), (100, "백"), (10, "십"), (1, "")];
    let mut rem = n;
    let mut out = String::new();
    for (divisor, unit) in PLACES {
        let digit = rem / divisor;
        rem %= divisor;
        if digit == 0 {
            continue;
        }
        if digit > 1 || divisor == 1 {
            out.push_str(SINO_DIGITS[digit as usize]);
        }
        out.push_str(unit);
    }
    out
}

pub(super) fn format_korean_counting(value: u32) -> String {
    if value == 0 {
        return "영".to_owned();
    }
    const MYRIAD_UNITS: [&str; 3] = ["", "만", "억"];
    let mut rem = value;
    let mut parts: Vec<String> = Vec::new();
    for (idx, unit) in MYRIAD_UNITS.iter().enumerate() {
        if rem == 0 {
            break;
        }
        let chunk = rem % 10_000;
        rem /= 10_000;
        if chunk == 0 {
            continue;
        }
        let mut part = if idx == 1 && chunk == 1 {
            String::new()
        } else {
            format_korean_under_10000(chunk)
        };
        part.push_str(unit);
        parts.push(part);
    }
    parts.into_iter().rev().collect()
}

pub(super) fn format_korean_legal(value: u32) -> String {
    const NATIVE_ONES: [&str; 10] = [
        "", "하나", "둘", "셋", "넷", "다섯", "여섯", "일곱", "여덟", "아홉",
    ];
    const NATIVE_TENS: [&str; 10] = [
        "", "열", "스물", "서른", "마흔", "쉰", "예순", "일흔", "여든", "아흔",
    ];
    if value == 0 {
        return "영".to_owned();
    }
    if value >= 100 {
        return format_korean_counting(value);
    }
    let tens = (value / 10) as usize;
    let ones = (value % 10) as usize;
    format!("{}{}", NATIVE_TENS[tens], NATIVE_ONES[ones])
}

pub(super) fn try_format_basic(fmt: NumberFormat, n: u32) -> Option<String> {
    Some(match fmt {
        NumberFormat::Decimal | NumberFormat::DecimalHalfWidth => n.to_string(),
        NumberFormat::DecimalZero => {
            if n < 10 {
                format!("0{n}")
            } else {
                n.to_string()
            }
        }
        NumberFormat::UpperRoman => format_upper_roman(n),
        NumberFormat::LowerRoman => format_upper_roman(n).to_ascii_lowercase(),
        NumberFormat::UpperLetter => format_upper_letter(n),
        NumberFormat::LowerLetter => format_upper_letter(n).to_ascii_lowercase(),
        NumberFormat::Ordinal => format_ordinal(n),
        NumberFormat::CardinalText => capitalize_first(&cardinal_words(n)),
        NumberFormat::OrdinalText => format_ordinal_text(n),
        NumberFormat::Hex => format!("{n:X}"),
        NumberFormat::Chicago => format_chicago(n),
        NumberFormat::NumberInDash => format!("- {n} -"),
        NumberFormat::Bullet | NumberFormat::None => String::new(),
        _ => return None,
    })
}

pub(super) fn try_format_east_asian(fmt: NumberFormat, n: u32) -> Option<String> {
    Some(match fmt {
        NumberFormat::Ganada => format_ganada(n),
        NumberFormat::Chosung => format_chosung(n),
        NumberFormat::KoreanDigital => format_korean_digits(n, &HANGUL_DIGITS),
        NumberFormat::KoreanDigital2 | NumberFormat::TaiwaneseDigital => {
            format_korean_digits(n, &HANJA_DIGITS)
        }
        NumberFormat::KoreanCounting => format_korean_counting(n),
        NumberFormat::KoreanLegal => format_korean_legal(n),
        NumberFormat::Aiueo => format_cyclic_repeat(n, &AIUEO_HALF),
        NumberFormat::AiueoFullWidth => format_cyclic_repeat(n, &AIUEO_FULL),
        NumberFormat::Iroha => format_cyclic_repeat(n, &IROHA_HALF),
        NumberFormat::IrohaFullWidth => format_cyclic_repeat(n, &IROHA_FULL),
        NumberFormat::IdeographDigital => format_korean_digits(n, &IDEOGRAPH_DIGITS),
        NumberFormat::JapaneseCounting | NumberFormat::JapaneseDigitalTenThousand => {
            format_cjk_counting(n, &JAPANESE_COUNTING)
        }
        NumberFormat::JapaneseLegal => format_cjk_counting(n, &JAPANESE_LEGAL),
        NumberFormat::ChineseCounting | NumberFormat::ChineseCountingThousand => {
            format_cjk_counting(n, &CHINESE_SIMPLIFIED)
        }
        NumberFormat::ChineseLegalSimplified => format_cjk_counting(n, &CHINESE_LEGAL_SIMPLIFIED),
        NumberFormat::TaiwaneseCounting | NumberFormat::TaiwaneseCountingThousand => {
            format_cjk_counting(n, &TAIWANESE_TRADITIONAL)
        }
        NumberFormat::IdeographLegalTraditional => {
            format_cjk_counting(n, &TAIWANESE_LEGAL_TRADITIONAL)
        }
        NumberFormat::IdeographTraditional => format_cyclic_wrap(n, &IDEOGRAPH_TRADITIONAL),
        NumberFormat::IdeographZodiac => format_cyclic_wrap(n, &IDEOGRAPH_ZODIAC),
        NumberFormat::IdeographZodiacTraditional => format_sexagenary_cycle(n),
        _ => return None,
    })
}

pub(super) fn try_format_regional_and_text(fmt: NumberFormat, n: u32) -> Option<String> {
    Some(match fmt {
        NumberFormat::Hebrew1 => format_hebrew1(n),
        NumberFormat::Hebrew2 => format_cyclic_repeat(n, &HEBREW_22),
        NumberFormat::ArabicAlpha => format_cyclic_repeat(n, &ARABIC_ALPHA_28),
        NumberFormat::ArabicAbjad => format_cyclic_repeat(n, &ARABIC_ABJAD_28),
        NumberFormat::HindiVowels => format_cyclic_repeat(n, &HINDI_VOWELS),
        NumberFormat::HindiConsonants => format_cyclic_repeat(n, &HINDI_CONSONANTS),
        NumberFormat::HindiNumbers => format_korean_digits(n, &HINDI_DIGITS),
        NumberFormat::HindiCounting => format_hindi_counting(n),
        NumberFormat::ThaiLetters => format_cyclic_repeat(n, &THAI_CONSONANTS),
        NumberFormat::ThaiNumbers => format_korean_digits(n, &THAI_DIGITS),
        NumberFormat::ThaiCounting => format_thai_counting(n),
        NumberFormat::VietnameseCounting => format_vietnamese_counting(n),
        NumberFormat::RussianLower => format_cyclic_repeat(n, &RUSSIAN_LOWER),
        NumberFormat::RussianUpper => format_cyclic_repeat(n, &RUSSIAN_UPPER),
        NumberFormat::Bulgarian => format_cyclic_repeat(n, &BULGARIAN_LOWER),
        NumberFormat::BahtText => format!("{}บาทถ้วน", format_thai_counting(n)),
        NumberFormat::DollarText => format!("{} and 00/100", capitalize_first(&cardinal_words(n))),
        _ => return None,
    })
}

pub(super) fn try_format_enclosed_or_custom(
    fmt: NumberFormat,
    n: u32,
    custom_format: Option<&str>,
) -> Option<String> {
    Some(match fmt {
        NumberFormat::DecimalFullWidth | NumberFormat::DecimalFullWidth2 => format_fullwidth(n),
        NumberFormat::DecimalEnclosedCircle => format_enclosed_circle(n, 50),
        NumberFormat::DecimalEnclosedCircleChinese => format_enclosed_circle(n, 20),
        NumberFormat::DecimalEnclosedFullstop => {
            format_enclosed_range(n, 0x2488, 20, |v| format!("{v}."))
        }
        NumberFormat::DecimalEnclosedParen => {
            format_enclosed_range(n, 0x2474, 20, |v| format!("({v})"))
        }
        NumberFormat::IdeographEnclosedCircle => {
            if (1..=10).contains(&n) {
                ENCLOSED_IDEOGRAPHS[(n - 1) as usize].to_owned()
            } else {
                n.to_string()
            }
        }
        NumberFormat::Custom => match custom_format {
            Some(spec) => format_custom_value(n, spec),
            None => n.to_string(),
        },
        _ => return None,
    })
}

pub(super) fn format_cyclic_repeat(value: u32, table: &[&str]) -> String {
    if value == 0 || table.is_empty() {
        return String::new();
    }
    let idx = (value - 1) as usize;
    let glyph = table[idx % table.len()];
    let repeat = ((idx / table.len()) + 1).min(MAX_MARKER_TEXT_LENGTH);
    glyph.repeat(repeat)
}

pub(super) fn format_cyclic_wrap(value: u32, table: &[&str]) -> String {
    if value == 0 || table.is_empty() {
        return String::new();
    }
    table[((value - 1) as usize) % table.len()].to_owned()
}

pub(super) fn format_sexagenary_cycle(value: u32) -> String {
    if value == 0 {
        return String::new();
    }
    let idx = (value - 1) as usize;
    format!(
        "{}{}",
        IDEOGRAPH_TRADITIONAL[idx % IDEOGRAPH_TRADITIONAL.len()],
        IDEOGRAPH_ZODIAC[idx % IDEOGRAPH_ZODIAC.len()]
    )
}

pub(super) fn format_cjk_under_10000(n: u32, p: &CjkProfile, allow_omit_ten: bool) -> String {
    let places = [
        (1000, p.thousand, p.omit_one_on_higher),
        (100, p.hundred, p.omit_one_on_higher),
        (10, p.ten, allow_omit_ten && p.omit_one_on_ten && n < 20),
        (1, "", false),
    ];
    let mut rem = n;
    let mut out = String::new();
    let mut pending_zero = false;
    for (div, unit, omit_one) in places {
        let d = rem / div;
        rem %= div;
        if d == 0 {
            if p.use_interior_zero && !out.is_empty() {
                pending_zero = true;
            }
            continue;
        }
        if pending_zero {
            out.push_str(p.digits[0]);
            pending_zero = false;
        }
        if d > 1 || !omit_one {
            out.push_str(p.digits[d as usize]);
        }
        out.push_str(unit);
    }
    out
}

pub(super) fn format_cjk_counting(value: u32, p: &CjkProfile) -> String {
    if value == 0 {
        return p.digits[0].to_owned();
    }
    if value < 10_000 {
        return format_cjk_under_10000(value, p, true);
    }
    let yi = value / 100_000_000;
    let wan = (value % 100_000_000) / 10_000;
    let lo = value % 10_000;
    let mut out = String::new();
    if yi > 0 {
        out.push_str(&format_cjk_under_10000(yi, p, true));
        out.push_str(p.yi);
    }
    if wan > 0 {
        if yi > 0 && p.use_interior_zero && wan < 1000 {
            out.push_str(p.digits[0]);
        }
        out.push_str(&format_cjk_under_10000(wan, p, yi == 0));
        out.push_str(p.wan);
    }
    if lo > 0 {
        if p.use_interior_zero && lo < 1000 {
            out.push_str(p.digits[0]);
        }
        out.push_str(&format_cjk_under_10000(lo, p, !p.use_interior_zero));
    }
    out
}

pub(super) fn format_hebrew1(value: u32) -> String {
    if value == 0 {
        return String::new();
    }
    let mut out = String::new();
    let thousands = value / 1000;
    let rem = value % 1000;
    if thousands > 0 {
        out.push_str(&format_hebrew_under_1000(thousands));
        out.push('\'');
    }
    if rem > 0 {
        out.push_str(&format_hebrew_under_1000(rem));
    }
    out
}

pub(super) fn format_hebrew_under_1000(value: u32) -> String {
    const ONES: [&str; 10] = ["", "א", "ב", "ג", "ד", "ה", "ו", "ז", "ח", "ט"];
    const TENS: [&str; 10] = ["", "י", "כ", "ל", "מ", "נ", "ס", "ע", "פ", "צ"];
    const HUNDREDS: [&str; 10] = ["", "ק", "ר", "ש", "ת", "תק", "תר", "תש", "תת", "תתק"];
    let mut n = value;
    let mut out = String::new();
    while n >= 1000 {
        out.push('ת');
        n -= 400;
    }
    let h = (n / 100) as usize;
    let rem = n % 100;
    out.push_str(HUNDREDS[h]);
    if rem == 15 {
        out.push_str("טו");
    } else if rem == 16 {
        out.push_str("טז");
    } else {
        out.push_str(TENS[(rem / 10) as usize]);
        out.push_str(ONES[(rem % 10) as usize]);
    }
    out
}

pub(super) fn format_hindi_counting(value: u32) -> String {
    if value < 100 {
        return HINDI_UNDER_100[value as usize].to_owned();
    }
    const UNITS: [(u32, &str); 3] = [(100_000, "लाख"), (1_000, "हज़ार"), (100, "सौ")];
    let mut rem = value;
    let mut parts: Vec<String> = Vec::new();
    for (div, label) in UNITS {
        let q = rem / div;
        rem %= div;
        if q > 0 {
            parts.push(format!("{} {label}", format_hindi_counting(q)));
        }
    }
    if rem > 0 {
        parts.push(HINDI_UNDER_100[rem as usize].to_owned());
    }
    parts.join(" ")
}

pub(super) fn format_thai_counting(value: u32) -> String {
    const DIGITS: [&str; 10] = [
        "",
        "หนึ่ง",
        "สอง",
        "สาม",
        "สี่",
        "ห้า",
        "หก",
        "เจ็ด",
        "แปด",
        "เก้า",
    ];
    const PLACES: [&str; 6] = ["", "สิบ", "ร้อย", "พัน", "หมื่น", "แสน"];
    if value == 0 {
        return "ศูนย์".to_owned();
    }
    let digits: Vec<usize> = value
        .to_string()
        .bytes()
        .map(|b| usize::from(b - b'0'))
        .collect();
    let len = digits.len();
    let mut out = String::new();
    for (i, &d) in digits.iter().enumerate() {
        let pos = len - 1 - i;
        if d == 0 {
            continue;
        }
        if pos == 0 && d == 1 && len > 1 {
            out.push_str("เอ็ด");
        } else if pos == 1 && d == 2 {
            out.push_str("ยี่");
        } else if pos == 1 && d == 1 {
            // Omit "หนึ่ง" before "สิบ".
        } else {
            out.push_str(DIGITS[d]);
        }
        out.push_str(PLACES[pos.min(PLACES.len() - 1)]);
    }
    out
}

pub(super) fn format_vietnamese_under_1000(n: u32, force_hundreds: bool) -> String {
    const DIGITS: [&str; 10] = [
        "không", "một", "hai", "ba", "bốn", "năm", "sáu", "bảy", "tám", "chín",
    ];
    let h = (n / 100) as usize;
    let t = ((n / 10) % 10) as usize;
    let o = (n % 10) as usize;
    let mut parts: Vec<&str> = Vec::new();
    if h > 0 || force_hundreds {
        parts.push(DIGITS[h]);
        parts.push("trăm");
    }
    if t == 0 && o > 0 && (h > 0 || force_hundreds) {
        parts.push("lẻ");
    } else if t == 1 {
        parts.push("mười");
    } else if t >= 2 {
        parts.push(DIGITS[t]);
        parts.push("mươi");
    }
    if o > 0 {
        let ones_word = match (t, o) {
            (2.., 1) => "mốt",
            (1.., 5) => "lăm",
            _ => DIGITS[o],
        };
        parts.push(ones_word);
    }
    parts.join(" ")
}

pub(super) fn format_vietnamese_counting(value: u32) -> String {
    if value == 0 {
        return "không".to_owned();
    }
    let hi = value / 1_000;
    let lo = value % 1_000;
    if hi == 0 {
        return format_vietnamese_under_1000(lo, false);
    }
    let mut out = format!("{} nghìn", format_vietnamese_under_1000(hi, false));
    if lo > 0 {
        out.push(' ');
        out.push_str(&format_vietnamese_under_1000(lo, true));
    }
    out
}

pub(super) fn format_fullwidth(value: u32) -> String {
    value
        .to_string()
        .bytes()
        .filter_map(|b| char::from_u32(0xFF10 + u32::from(b - b'0')))
        .collect()
}

pub(super) fn format_enclosed_circle(value: u32, max_circled: u32) -> String {
    if value == 0 {
        return "⓪".to_owned();
    }
    if value <= 20 && value <= max_circled {
        return char::from_u32(0x2460 + value - 1)
            .map_or_else(|| value.to_string(), |c| c.to_string());
    }
    if (21..=35).contains(&value) && value <= max_circled {
        return char::from_u32(0x3251 + value - 21)
            .map_or_else(|| value.to_string(), |c| c.to_string());
    }
    if (36..=50).contains(&value) && value <= max_circled {
        return char::from_u32(0x32B1 + value - 36)
            .map_or_else(|| value.to_string(), |c| c.to_string());
    }
    value.to_string()
}

pub(super) fn format_enclosed_range(
    value: u32,
    base_cp: u32,
    max_val: u32,
    fallback: impl FnOnce(u32) -> String,
) -> String {
    if (1..=max_val).contains(&value) {
        char::from_u32(base_cp + value - 1).map_or_else(|| value.to_string(), |c| c.to_string())
    } else {
        fallback(value)
    }
}

pub(super) fn format_custom_value(value: u32, spec: &str) -> String {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return value.to_string();
    }
    if let Some(mapped) = format_custom_sample_sequence(value, trimmed) {
        return mapped.chars().take(MAX_MARKER_TEXT_LENGTH).collect();
    }
    if let Some(formatted) = format_custom_numeric_mask(value, trimmed) {
        return formatted.chars().take(MAX_MARKER_TEXT_LENGTH).collect();
    }
    value.to_string()
}

pub(super) fn format_custom_sample_sequence(value: u32, trimmed: &str) -> Option<String> {
    let direct = match trimmed {
        "1, 2, 3, ..." => Some(NumberFormat::Decimal.format_value(value)),
        "I, II, III, ..." => Some(NumberFormat::UpperRoman.format_value(value)),
        "i, ii, iii, ..." => Some(NumberFormat::LowerRoman.format_value(value)),
        "A, B, C, ..." => Some(NumberFormat::UpperLetter.format_value(value)),
        "a, b, c, ..." => Some(NumberFormat::LowerLetter.format_value(value)),
        "1st, 2nd, 3rd, ..." => Some(NumberFormat::Ordinal.format_value(value)),
        "One, Two, Three, ..." => Some(NumberFormat::CardinalText.format_value(value)),
        "First, Second, Third, ..." => Some(NumberFormat::OrdinalText.format_value(value)),
        _ => None,
    };
    if direct.is_some() {
        return direct;
    }
    if trimmed.contains(',')
        && let Some((first, _)) = trimmed.split_once(',')
    {
        let tok = first.trim();
        if !tok.is_empty() && tok.bytes().all(|b| b.is_ascii_digit()) && tok.starts_with('0') {
            let width = tok.len().min(16);
            return Some(format!("{value:0>width$}"));
        }
    }
    None
}

pub(super) fn format_custom_numeric_mask(value: u32, spec: &str) -> Option<String> {
    let first_ph = spec.find(['0', '#'])?;
    let last_ph = spec.rfind(['0', '#'])?;
    let prefix = &spec[..first_ph];
    let core = &spec[first_ph..=last_ph];
    let suffix = &spec[last_ph + 1..];

    let use_commas = core.contains(',');
    let (int_pat, frac_pat) = core.split_once('.').unwrap_or((core, ""));
    let min_int_digits = int_pat.chars().filter(|&c| c == '0').count().min(16);
    let decimals = frac_pat
        .chars()
        .filter(|&c| c == '0' || c == '#')
        .count()
        .min(6);

    let mut int_str = if min_int_digits > 0 {
        format!("{value:0>min_int_digits$}")
    } else {
        value.to_string()
    };
    if use_commas {
        int_str = insert_commas_ascii(&int_str);
    }
    let mut out = String::with_capacity(prefix.len() + int_str.len() + decimals + suffix.len() + 1);
    out.push_str(prefix);
    out.push_str(&int_str);
    if decimals > 0 {
        out.push('.');
        for _ in 0..decimals {
            out.push('0');
        }
    }
    out.push_str(suffix);
    Some(out)
}

pub(super) fn insert_commas_ascii(digits: &str) -> String {
    let mut rev = String::with_capacity(digits.len() + digits.len() / 3);
    for (idx, ch) in digits.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            rev.push(',');
        }
        rev.push(ch);
    }
    rev.chars().rev().collect()
}
