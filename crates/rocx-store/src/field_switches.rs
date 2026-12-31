//! Shared OOXML field switches (`\*`, `\#`, `\@`), numeral/text formatters,
//! ISO-8601 date parsing, numeric/datetime picture formatters, and comparison
//! operator helpers shared between `rocx-store` and `rocx-layout`.

const MAX_ROMAN_MARKER_LEN: usize = 32;
const MAX_STAR_LIST_VALUE: u32 = 999_999;

/// Deterministic date/time input for `DATE`, `TIME`, and `\@` field formatting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FieldDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Case transformation requested by `\* Upper`, `\* Lower`, `\* Caps`, or `\* FirstCap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldCaseTransform {
    Upper,
    Lower,
    Caps,
    FirstCap,
}

/// Formatting preservation flag requested by `\* MERGEFORMAT` or `\* CHARFORMAT`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldPreserveFormat {
    MergeFormat,
    CharFormat,
}

/// Subset of OOXML `\*` numeric formats supported on field instructions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StarNumberFormat {
    Decimal,
    NumberInDash,
    UpperRoman,
    LowerRoman,
    UpperLetter,
    LowerLetter,
    Ordinal,
    CardinalText,
    OrdinalText,
    Hex,
    DollarText,
}

impl StarNumberFormat {
    /// Formats an unsigned counter according to this `\*` format.
    #[must_use]
    pub fn format_value(self, value: u32) -> String {
        let n = value.min(MAX_STAR_LIST_VALUE);
        match self {
            Self::Decimal => n.to_string(),
            Self::NumberInDash => format!("- {n} -"),
            Self::UpperRoman => format_upper_roman(n),
            Self::LowerRoman => format_upper_roman(n).to_ascii_lowercase(),
            Self::UpperLetter => format_upper_letter(n),
            Self::LowerLetter => format_upper_letter(n).to_ascii_lowercase(),
            Self::Ordinal => format_ordinal(n),
            Self::CardinalText => capitalize_first(&cardinal_words(n)),
            Self::OrdinalText => format_ordinal_text(n),
            Self::Hex => format!("{n:X}"),
            Self::DollarText => format!("{} and 00/100", capitalize_first(&cardinal_words(n))),
        }
    }
}

/// Parsed general switches (`\*`, `\#`, `\@`) applicable across evaluated Word fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StoreGeneralSwitches {
    pub number_format: Option<StarNumberFormat>,
    pub case_transform: Option<FieldCaseTransform>,
    pub picture_num: Option<String>,
    pub picture_date: Option<String>,
    pub preserve_format: Option<FieldPreserveFormat>,
}

/// Parses `\*` number format names into [`StarNumberFormat`].
#[must_use]
pub fn parse_star_number_format(arg: &str) -> Option<StarNumberFormat> {
    let first_upper = arg.chars().next().is_some_and(char::is_uppercase);
    match arg.to_ascii_uppercase().as_str() {
        "ARABIC" => Some(StarNumberFormat::Decimal),
        "ARABICDASH" => Some(StarNumberFormat::NumberInDash),
        "ROMAN" => Some(if first_upper {
            StarNumberFormat::UpperRoman
        } else {
            StarNumberFormat::LowerRoman
        }),
        "ALPHABETIC" => Some(if first_upper {
            StarNumberFormat::UpperLetter
        } else {
            StarNumberFormat::LowerLetter
        }),
        "ORDINAL" => Some(StarNumberFormat::Ordinal),
        "CARDTEXT" => Some(StarNumberFormat::CardinalText),
        "ORDTEXT" => Some(StarNumberFormat::OrdinalText),
        "HEX" => Some(StarNumberFormat::Hex),
        "DOLLARTEXT" => Some(StarNumberFormat::DollarText),
        _ => None,
    }
}

/// Parses general switches (`\*`, `\#`, `\@`) from tokenized field arguments.
#[must_use]
pub fn parse_store_general_switches(args: &[String]) -> StoreGeneralSwitches {
    let mut out = StoreGeneralSwitches::default();
    let mut i = 0usize;
    while i < args.len() {
        match args[i].as_str() {
            "\\*" => {
                if let Some(arg) = args.get(i + 1) {
                    apply_star_switch(arg, &mut out);
                }
                i += 2;
            }
            "\\#" => {
                if let Some(arg) = args.get(i + 1) {
                    out.picture_num = Some(arg.clone());
                }
                i += 2;
            }
            "\\@" => {
                if let Some(arg) = args.get(i + 1) {
                    out.picture_date = Some(arg.clone());
                }
                i += 2;
            }
            _ => i += 1,
        }
    }
    out
}

fn apply_star_switch(arg: &str, out: &mut StoreGeneralSwitches) {
    match arg.trim().to_ascii_uppercase().as_str() {
        "UPPER" => out.case_transform = Some(FieldCaseTransform::Upper),
        "LOWER" => out.case_transform = Some(FieldCaseTransform::Lower),
        "CAPS" => out.case_transform = Some(FieldCaseTransform::Caps),
        "FIRSTCAP" => out.case_transform = Some(FieldCaseTransform::FirstCap),
        "MERGEFORMAT" => out.preserve_format = Some(FieldPreserveFormat::MergeFormat),
        "CHARFORMAT" => out.preserve_format = Some(FieldPreserveFormat::CharFormat),
        _ => {
            if let Some(fmt) = parse_star_number_format(arg) {
                out.number_format = Some(fmt);
            }
        }
    }
}

/// Applies `\* Upper`, `\* Lower`, `\* Caps`, or `\* FirstCap` to `text`.
#[must_use]
pub fn apply_case_transform(text: &str, mode: FieldCaseTransform) -> String {
    match mode {
        FieldCaseTransform::Upper => text.to_uppercase(),
        FieldCaseTransform::Lower => text.to_lowercase(),
        FieldCaseTransform::Caps => {
            let mut out = String::with_capacity(text.len());
            let mut at_word_start = true;
            for ch in text.chars() {
                if ch.is_whitespace() {
                    out.push(ch);
                    at_word_start = true;
                } else if at_word_start {
                    for uc in ch.to_uppercase() {
                        out.push(uc);
                    }
                    at_word_start = false;
                } else {
                    for lc in ch.to_lowercase() {
                        out.push(lc);
                    }
                }
            }
            out
        }
        FieldCaseTransform::FirstCap => {
            let mut out = String::with_capacity(text.len());
            let mut capped_first = false;
            for ch in text.chars() {
                if !capped_first && ch.is_alphabetic() {
                    for uc in ch.to_uppercase() {
                        out.push(uc);
                    }
                    capped_first = true;
                } else {
                    for lc in ch.to_lowercase() {
                        out.push(lc);
                    }
                }
            }
            out
        }
    }
}

/// Applies general `\*`, `\#`, and `\@` switches to an already-evaluated field string.
#[must_use]
pub fn apply_store_switches_to_text(
    raw: String,
    switches: &StoreGeneralSwitches,
    apply_numeric_and_date: bool,
) -> String {
    let mut val = raw;
    if apply_numeric_and_date {
        if let Some(ref pic) = switches.picture_num
            && let Some(formatted) = format_numeric_str_picture(&val, pic)
        {
            val = formatted;
        } else if let Some(fmt) = switches.number_format {
            if fmt == StarNumberFormat::Decimal {
                if let Ok(n) = val.trim().parse::<u64>() {
                    val = n.to_string();
                }
            } else if let Ok(n) = val.trim().parse::<u32>() {
                val = fmt.format_value(n);
            }
        } else if let Some(ref pic) = switches.picture_date
            && let Some(dt) = parse_iso8601_datetime(val.trim())
        {
            val = format_datetime(dt, pic);
        }
    }
    if let Some(case) = switches.case_transform {
        val = apply_case_transform(&val, case);
    }
    val
}

/// Formats `value` (`1..=3999`) as uppercase Roman numerals.
#[must_use]
pub fn format_upper_roman(value: u32) -> String {
    const ROMAN_TABLE: &[(u32, &str)] = &[
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut n = value.clamp(1, 3999);
    let mut out = String::new();
    for &(unit, glyph) in ROMAN_TABLE {
        while n >= unit {
            out.push_str(glyph);
            n -= unit;
            if out.len() >= MAX_ROMAN_MARKER_LEN {
                return out;
            }
        }
    }
    if out.is_empty() { "I".to_owned() } else { out }
}

/// Formats `value` (`1 -> A`, `27 -> AA`) as uppercase alphabetic letters.
#[must_use]
pub fn format_upper_letter(value: u32) -> String {
    let mut n = value;
    if n == 0 {
        return "A".to_owned();
    }
    let mut buf = Vec::with_capacity(8);
    while n > 0 && buf.len() < 8 {
        n -= 1;
        buf.push((b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    buf.into_iter().rev().collect()
}

/// Formats `n` with English ordinal suffix (`1st`, `2nd`, `3rd`, `11th`).
#[must_use]
pub fn format_ordinal(n: u32) -> String {
    let tens = n % 100;
    let suffix = if (11..=13).contains(&tens) {
        "th"
    } else {
        match n % 10 {
            1 => "st",
            2 => "nd",
            3 => "rd",
            _ => "th",
        }
    };
    format!("{n}{suffix}")
}

/// Converts a non-negative integer to lowercase English cardinal words (`42 -> "forty-two"`).
#[must_use]
pub fn cardinal_words(n: u32) -> String {
    const ONES: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 10] = [
        "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    if n < 20 {
        return ONES[n as usize].to_owned();
    }
    if n < 100 {
        let rest = n % 10;
        let head = TENS[(n / 10) as usize];
        return if rest == 0 {
            head.to_owned()
        } else {
            format!("{head}-{}", ONES[rest as usize])
        };
    }
    if n < 1000 {
        let rest = n % 100;
        let head = format!("{} hundred", ONES[(n / 100) as usize]);
        return if rest == 0 {
            head
        } else {
            format!("{head} {}", cardinal_words(rest))
        };
    }
    let rest = n % 1000;
    let head = format!("{} thousand", cardinal_words(n / 1000));
    if rest == 0 {
        head
    } else {
        format!("{head} {}", cardinal_words(rest))
    }
}

/// Capitalizes the first Unicode scalar of `s` while preserving the remainder verbatim.
#[must_use]
pub fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(first) => {
            let mut out = first.to_uppercase().to_string();
            out.push_str(chars.as_str());
            out
        }
    }
}

/// Converts `n` to capitalized English ordinal words (`1 -> "First"`, `42 -> "Forty-second"`).
#[must_use]
pub fn format_ordinal_text(n: u32) -> String {
    let words = cardinal_words(n);
    let cut = words.rfind([' ', '-']).map_or(0, |idx| idx + 1);
    let head = &words[..cut];
    let tail = &words[cut..];
    let ord_tail = match tail {
        "zero" => "zeroth".to_owned(),
        "one" => "first".to_owned(),
        "two" => "second".to_owned(),
        "three" => "third".to_owned(),
        "five" => "fifth".to_owned(),
        "eight" => "eighth".to_owned(),
        "nine" => "ninth".to_owned(),
        "twelve" => "twelfth".to_owned(),
        _ if tail.ends_with('y') => format!("{}ieth", &tail[..tail.len() - 1]),
        _ => format!("{tail}th"),
    };
    capitalize_first(&format!("{head}{ord_tail}"))
}

fn split_picture_sections(pic: &str) -> Vec<String> {
    let mut sections = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in pic.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
            cur.push(ch);
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            cur.push(ch);
        } else if ch == ';' {
            sections.push(std::mem::take(&mut cur));
        } else {
            cur.push(ch);
        }
    }
    sections.push(cur);
    sections
}

fn strip_section_quotes(section: &str) -> String {
    let mut out = String::with_capacity(section.len());
    let mut quote: Option<char> = None;
    for ch in section.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                out.push(ch);
            }
        } else if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else {
            out.push(ch);
        }
    }
    out
}

/// Formats a numeric value using an OOXML `\#` numeric picture string (e.g. `#,##0.00`,
/// `$#,##0.00;($#,##0.00);"Zero"`, `0.0%`), delegating to [`crate::format_formula_number`].
#[must_use]
pub fn format_numeric_picture(value: f64, picture: &str) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let trimmed = picture.trim();
    let clean = if trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2 {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    let clean = clean.trim();
    if clean.is_empty() {
        return None;
    }

    let sections = split_picture_sections(clean);
    let chosen_idx = if value < 0.0 && sections.len() >= 2 {
        1
    } else if value == 0.0 && sections.len() >= 3 {
        2
    } else {
        0
    };
    let chosen = sections
        .get(chosen_idx)
        .map_or(clean, String::as_str)
        .trim();
    if !chosen.contains('0') && !chosen.contains('#') {
        return Some(strip_section_quotes(chosen));
    }

    let normalized_sections: Vec<String> = sections.iter().map(|s| s.replace('"', "'")).collect();
    let normalized = normalized_sections.join(";");
    Some(crate::format_formula_number(value, Some(&normalized)))
}

/// Parses a numeric string with `lexical-parse-float` and formats via [`format_numeric_picture`].
#[must_use]
pub fn format_numeric_str_picture(raw: &str, picture: &str) -> Option<String> {
    let val: f64 = lexical_parse_float::FromLexical::from_lexical(raw.trim().as_bytes()).ok()?;
    format_numeric_picture(val, picture)
}

const fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

const fn days_in_month(year: i32, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Parses an ISO-8601 date or datetime string (e.g. `2026-11-05` or `2026-11-05T15:04:09Z`).
#[must_use]
pub fn parse_iso8601_datetime(raw: &str) -> Option<FieldDateTime> {
    let trimmed = raw.trim();
    if !trimmed.is_ascii() || trimmed.len() < 10 {
        return None;
    }
    let bytes = trimmed.as_bytes();
    if bytes.get(4) != Some(&b'-') || bytes.get(7) != Some(&b'-') {
        return None;
    }
    if !bytes[0..4].iter().all(u8::is_ascii_digit)
        || !bytes[5..7].iter().all(u8::is_ascii_digit)
        || !bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return None;
    }
    let year = trimmed[0..4].parse::<i32>().ok()?;
    let month = trimmed[5..7].parse::<u8>().ok()?;
    let day = trimmed[8..10].parse::<u8>().ok()?;
    let max_day = days_in_month(year, month);
    if max_day == 0 || day < 1 || day > max_day {
        return None;
    }
    let rest = &trimmed[10..];
    if rest.is_empty() {
        return Some(FieldDateTime {
            year,
            month,
            day,
            hour: 0,
            minute: 0,
            second: 0,
        });
    }
    let time_part = rest.strip_prefix(['T', 't', ' '])?;
    let (hour, minute, second) = parse_iso8601_time(time_part)?;
    Some(FieldDateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    })
}

fn parse_iso8601_time(time_part: &str) -> Option<(u8, u8, u8)> {
    if !time_part.is_ascii() || time_part.len() < 5 || time_part.as_bytes().get(2) != Some(&b':') {
        return None;
    }
    let hour = time_part[0..2].parse::<u8>().ok()?;
    let minute = time_part[3..5].parse::<u8>().ok()?;
    if hour > 23 || minute > 59 {
        return None;
    }
    let (second, after_sec) = if time_part.len() >= 8 && time_part.as_bytes().get(5) == Some(&b':')
    {
        let sec = time_part[6..8].parse::<u8>().ok()?;
        if sec > 60 {
            return None;
        }
        (sec.min(59), &time_part[8..])
    } else {
        (0, &time_part[5..])
    };
    let tz = if let Some(frac) = after_sec.strip_prefix(['.', ',']) {
        let digit_count = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digit_count == 0 {
            return None;
        }
        &frac[digit_count..]
    } else {
        after_sec
    };
    if !is_valid_iso8601_tz(tz) {
        return None;
    }
    Some((hour, minute, second))
}

fn is_valid_iso8601_tz(tz: &str) -> bool {
    if !tz.is_ascii() {
        return false;
    }
    if tz.is_empty() || tz.eq_ignore_ascii_case("z") {
        return true;
    }
    let Some(rest) = tz.strip_prefix(['+', '-']) else {
        return false;
    };
    if let Some((hh, mm)) = rest.split_once(':') {
        hh.len() == 2
            && mm.len() == 2
            && hh.parse::<u8>().is_ok_and(|h| h <= 23)
            && mm.parse::<u8>().is_ok_and(|m| m <= 59)
    } else if rest.len() == 4 {
        rest[0..2].parse::<u8>().is_ok_and(|h| h <= 23)
            && rest[2..4].parse::<u8>().is_ok_and(|m| m <= 59)
    } else {
        false
    }
}

/// Formats a [`FieldDateTime`] using an OOXML `\@` date/time picture string.
#[must_use]
pub fn format_datetime(dt: FieldDateTime, picture: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = picture.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '\'' || chars[i] == '"' {
            let quote = chars[i];
            i += 1;
            while i < chars.len() && chars[i] != quote {
                out.push(chars[i]);
                i += 1;
            }
            i += 1;
            continue;
        }
        if let Some(consumed) = try_push_ampm(&chars[i..], dt.hour, &mut out) {
            i += consumed;
            continue;
        }
        let ch = chars[i];
        let mut run_len = 1usize;
        while i + run_len < chars.len() && chars[i + run_len] == ch {
            run_len += 1;
        }
        push_datetime_token(ch, run_len, dt, &mut out);
        i += run_len;
    }
    out
}

fn try_push_ampm(slice: &[char], hour: u8, out: &mut String) -> Option<usize> {
    let am = hour < 12;
    if slice_matches_ci(slice, "am/pm") {
        let upper = slice[0] == 'A';
        out.push_str(match (am, upper) {
            (true, true) => "AM",
            (true, false) => "am",
            (false, true) => "PM",
            (false, false) => "pm",
        });
        return Some(5);
    }
    if slice_matches_ci(slice, "a/p") {
        let upper = slice[0] == 'A';
        out.push_str(match (am, upper) {
            (true, true) => "A",
            (true, false) => "a",
            (false, true) => "P",
            (false, false) => "p",
        });
        return Some(3);
    }
    None
}

fn push_datetime_token(ch: char, run_len: usize, dt: FieldDateTime, out: &mut String) {
    match (ch, run_len) {
        ('y', 4..) => out.push_str(&format!("{:04}", dt.year)),
        ('y', 1..=3) => out.push_str(&format!("{:02}", dt.year.rem_euclid(100))),
        ('M', 4..) => out.push_str(month_full_name(dt.month)),
        ('M', 3) => out.push_str(month_short_name(dt.month)),
        ('M', 2) => out.push_str(&format!("{:02}", dt.month)),
        ('M', 1) => out.push_str(&dt.month.to_string()),
        ('d', 4..) => out.push_str(weekday_full_name(dt.year, dt.month, dt.day)),
        ('d', 3) => out.push_str(weekday_short_name(dt.year, dt.month, dt.day)),
        ('d', 2) => out.push_str(&format!("{:02}", dt.day)),
        ('d', 1) => out.push_str(&dt.day.to_string()),
        ('H', 2..) => out.push_str(&format!("{:02}", dt.hour)),
        ('H', 1) => out.push_str(&dt.hour.to_string()),
        ('h', 2..) => out.push_str(&format!("{:02}", hour_12(dt.hour))),
        ('h', 1) => out.push_str(&hour_12(dt.hour).to_string()),
        ('m', 2..) => out.push_str(&format!("{:02}", dt.minute)),
        ('m', 1) => out.push_str(&dt.minute.to_string()),
        ('s', 2..) => out.push_str(&format!("{:02}", dt.second)),
        ('s', 1) => out.push_str(&dt.second.to_string()),
        _ => {
            for _ in 0..run_len {
                out.push(ch);
            }
        }
    }
}

/// ASCII case-insensitive prefix check on a slice of `char`s.
#[must_use]
pub fn slice_matches_ci(chars: &[char], target: &str) -> bool {
    if chars.len() < target.len() {
        return false;
    }
    chars
        .iter()
        .zip(target.chars())
        .all(|(a, b)| a.eq_ignore_ascii_case(&b))
}

/// Converts 24-hour clock hour (`0..=23`) to 12-hour clock (`1..=12`).
#[must_use]
pub const fn hour_12(hour24: u8) -> u8 {
    let h = hour24 % 12;
    if h == 0 { 12 } else { h }
}

const fn weekday_index(year: i32, month: u8, day: u8) -> usize {
    const OFFSETS: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    if month < 1 || month > 12 || day < 1 || day > 31 {
        return 0;
    }
    let y = if month < 3 { year - 1 } else { year };
    let idx =
        (y + y / 4 - y / 100 + y / 400 + OFFSETS[(month - 1) as usize] + day as i32).rem_euclid(7);
    idx as usize
}

const fn weekday_short_name(year: i32, month: u8, day: u8) -> &'static str {
    const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    NAMES[weekday_index(year, month, day)]
}

const fn weekday_full_name(year: i32, month: u8, day: u8) -> &'static str {
    const NAMES: [&str; 7] = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    NAMES[weekday_index(year, month, day)]
}

/// Short English month name for `1..=12`.
#[must_use]
pub const fn month_short_name(month: u8) -> &'static str {
    match month {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        12 => "Dec",
        _ => "",
    }
}

/// Full English month name for `1..=12`.
#[must_use]
pub const fn month_full_name(month: u8) -> &'static str {
    match month {
        1 => "January",
        2 => "February",
        3 => "March",
        4 => "April",
        5 => "May",
        6 => "June",
        7 => "July",
        8 => "August",
        9 => "September",
        10 => "October",
        11 => "November",
        12 => "December",
        _ => "",
    }
}

/// Returns `true` if `op` is a valid Word comparison operator (`=`, `==`, `<>`, `!=`, `<`, `<=`, `>`, `>=`).
#[must_use]
pub fn is_valid_compare_op(op: &str) -> bool {
    matches!(op, "=" | "==" | "<>" | "!=" | "<" | "<=" | ">" | ">=")
}

/// Splits an unspaced token containing an embedded comparison operator into `(lhs, op, rhs)`.
///
/// Returns `None` if `tok` is already a standalone operator or contains no operator.
#[must_use]
pub fn split_embedded_compare_op(tok: &str) -> Option<(String, String, String)> {
    const OPS: [&str; 8] = ["==", "<>", "!=", "<=", ">=", "=", "<", ">"];
    if OPS.contains(&tok) {
        return None;
    }
    for op in OPS {
        if let Some(pos) = tok.find(op) {
            return Some((
                tok[..pos].to_owned(),
                op.to_owned(),
                tok[pos + op.len()..].to_owned(),
            ));
        }
    }
    None
}
