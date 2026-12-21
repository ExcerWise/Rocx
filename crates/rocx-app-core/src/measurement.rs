#![forbid(unsafe_code)]

//! Unit-aware measurement formatting, bounded arithmetic expression evaluation,
//! and OS system-locale default unit resolution.

use rocx_i18n::Locale;

const MAX_EXPR_BYTES: usize = 256;
const MAX_EXPR_DEPTH: usize = 32;
const INTEGER_EPSILON: f64 = 1e-9;

/// System measurement preference resolved from OS system language/region settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeasurementSystem {
    #[default]
    Metric,
    Imperial,
}

impl MeasurementSystem {
    /// Returns the default linear measurement unit for this system (`cm` vs `in`).
    #[must_use]
    pub const fn default_length_unit(self) -> LengthUnit {
        match self {
            Self::Metric => LengthUnit::Cm,
            Self::Imperial => LengthUnit::In,
        }
    }

    /// Maps an application [`Locale`] fallback when OS locale is unavailable or injected deterministically.
    #[must_use]
    pub const fn from_locale(locale: Locale) -> Self {
        match locale {
            Locale::En => Self::Imperial,
            _ => Self::Metric,
        }
    }

    /// Classifies a BCP-47 or POSIX locale tag into Imperial (`US`, `LR`, `MM`, bare `en`) or Metric.
    #[must_use]
    pub fn from_locale_tag(tag: &str) -> Self {
        let trimmed = tag.trim();
        if trimmed.is_empty() || trimmed.len() > 128 {
            return Self::Metric;
        }
        let before_mod = trimmed
            .split_once('@')
            .map_or(trimmed, |(prefix, _)| prefix);
        let base = before_mod
            .split_once('.')
            .map_or(before_mod, |(prefix, _)| prefix);

        let mut parts = base.split(['-', '_']);
        let Some(lang) = parts.next() else {
            return Self::Metric;
        };
        if !(2..=3).contains(&lang.len()) || !lang.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Self::Metric;
        }

        if let Some(region) = parts.find(|sub| is_region_subtag(sub)) {
            if region.eq_ignore_ascii_case("US")
                || region.eq_ignore_ascii_case("LR")
                || region.eq_ignore_ascii_case("MM")
            {
                return Self::Imperial;
            }
            return Self::Metric;
        }

        if lang.eq_ignore_ascii_case("en") {
            Self::Imperial
        } else {
            Self::Metric
        }
    }

    /// Detects the active measurement system from the current OS locale and environment.
    #[must_use]
    pub fn detect_system() -> Self {
        Self::detect_system_with(sys_locale::get_locale, |key| std::env::var(key).ok())
    }

    /// Testable OS detection helper consulting `get_os_locale` then POSIX locale env vars.
    #[must_use]
    pub fn detect_system_with<F, G>(get_os_locale: F, mut read_env: G) -> Self
    where
        F: FnOnce() -> Option<String>,
        G: FnMut(&str) -> Option<String>,
    {
        if let Some(tag) = get_os_locale() {
            let trimmed = tag.trim();
            if !trimmed.is_empty() {
                return Self::from_locale_tag(trimmed);
            }
        }
        for key in ["LC_MEASUREMENT", "LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Some(tag) = read_env(key) {
                let trimmed = tag.trim();
                if !trimmed.is_empty() {
                    return Self::from_locale_tag(trimmed);
                }
            }
        }
        Self::Metric
    }
}

fn is_region_subtag(sub: &str) -> bool {
    (sub.len() == 2 && sub.bytes().all(|b| b.is_ascii_alphabetic()))
        || (sub.len() == 3 && sub.bytes().all(|b| b.is_ascii_digit()))
}

/// Modifier key scaling applied during numeric scroll stepping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StepModifier {
    #[default]
    Normal,
    /// `Shift`: 10x coarse step (`1 cm`, `10 px`, `1 in`, `10 mm`, `10 pt`).
    Coarse,
    /// `Ctrl` / `Cmd`: 0.1x fine step (`0.01 cm`, `0.01 in`, `0.1 mm`, `0.5 pt`, `1 px` floor).
    Fine,
}

/// Supported linear units convertible to canonical typographic points (`72 pt = 1 in`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LengthUnit {
    Mm,
    #[default]
    Cm,
    Dm,
    M,
    Pt,
    Px,
    Pc,
    Twip,
    In,
    Ft,
    Yd,
}

impl LengthUnit {
    /// Returns exact typographic points (`1/72 in`) per single unit.
    #[must_use]
    pub const fn points_per_unit(self) -> f64 {
        match self {
            Self::Mm => 72.0 / 25.4,
            Self::Cm => 72.0 / 2.54,
            Self::Dm => 720.0 / 2.54,
            Self::M => 7200.0 / 2.54,
            Self::Pt => 1.0,
            Self::Px => 72.0 / 96.0,
            Self::Pc => 12.0,
            Self::Twip => 0.05,
            Self::In => 72.0,
            Self::Ft => 864.0,
            Self::Yd => 2592.0,
        }
    }

    /// Converts a value expressed in `self` into typographic points.
    #[must_use]
    pub const fn to_points(self, value: f64) -> f64 {
        value * self.points_per_unit()
    }

    /// Converts a point magnitude into `self`.
    #[must_use]
    pub const fn from_points(self, pt: f64) -> f64 {
        pt / self.points_per_unit()
    }

    /// Canonical suffix displayed alongside formatted input values.
    #[must_use]
    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::Cm => "cm",
            Self::Dm => "dm",
            Self::M => "m",
            Self::Pt => "pt",
            Self::Px => "px",
            Self::Pc => "pc",
            Self::Twip => "twip",
            Self::In => "in",
            Self::Ft => "ft",
            Self::Yd => "yd",
        }
    }

    /// Resolves a case-insensitive unit token or symbol into [`LengthUnit`].
    #[must_use]
    pub fn parse_name(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        match trimmed {
            "\"" | "\u{2033}" => return Some(Self::In),
            "'" | "\u{2032}" => return Some(Self::Ft),
            _ => {}
        }
        if trimmed.len() > 24 || !trimmed.is_ascii() {
            return None;
        }
        match trimmed.to_ascii_lowercase().as_str() {
            "mm" | "millimeter" | "millimeters" | "millimetre" | "millimetres" => Some(Self::Mm),
            "cm" | "centimeter" | "centimeters" | "centimetre" | "centimetres" => Some(Self::Cm),
            "dm" | "decimeter" | "decimeters" | "decimetre" | "decimetres" => Some(Self::Dm),
            "m" | "meter" | "meters" | "metre" | "metres" => Some(Self::M),
            "pt" | "pts" | "point" | "points" => Some(Self::Pt),
            "px" | "pixel" | "pixels" => Some(Self::Px),
            "pc" | "pi" | "pica" | "picas" => Some(Self::Pc),
            "twip" | "twips" | "dxa" => Some(Self::Twip),
            "in" | "inch" | "inches" | "zoll" => Some(Self::In),
            "ft" | "foot" | "feet" => Some(Self::Ft),
            "yd" | "yard" | "yards" => Some(Self::Yd),
            _ => None,
        }
    }

    /// Default scroll step magnitude in this unit (`0.1 cm`, `1 mm`, `0.1 in`, `1 px`, `1 pt`).
    #[must_use]
    pub const fn default_step_value(self) -> f64 {
        match self {
            Self::Cm => 0.1,
            Self::Mm => 1.0,
            Self::In => 0.1,
            Self::Px => 1.0,
            Self::Pt => 1.0,
            Self::Dm => 0.1,
            Self::M => 0.01,
            Self::Pc => 0.5,
            Self::Twip => 20.0,
            Self::Ft => 0.1,
            Self::Yd => 0.1,
        }
    }

    /// Scroll step increment in typographic points scaled by `modifier`.
    #[must_use]
    pub const fn step_points(self, modifier: StepModifier) -> f64 {
        let base = self.default_step_value();
        let scaled = match modifier {
            StepModifier::Normal => base,
            StepModifier::Coarse => base * 10.0,
            StepModifier::Fine => match self {
                Self::Px => 1.0,
                Self::Pt => 0.5,
                _ => base * 0.1,
            },
        };
        self.to_points(scaled)
    }

    /// Infers the [`LengthUnit`] written in `raw`, falling back to `fallback` when omitted.
    #[must_use]
    pub fn infer_from_text(raw: &str, fallback: Self) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return fallback;
        }
        if let Some(last_ch) = trimmed.chars().last()
            && (last_ch == '"' || last_ch == '\u{2033}')
        {
            return Self::In;
        }
        if let Some(last_ch) = trimmed.chars().last()
            && (last_ch == '\'' || last_ch == '\u{2032}')
        {
            return Self::Ft;
        }
        let suffix_start = trimmed
            .rfind(|c: char| !c.is_ascii_alphabetic())
            .map_or(0, |idx| idx + 1);
        let candidate = &trimmed[suffix_start..];
        Self::parse_name(candidate).unwrap_or(fallback)
    }
}

/// Formats `value` rounded to 2 decimal places with trailing zeros stripped (`-0` -> `0`).
#[must_use]
pub fn format_num_trim(value: f64) -> String {
    let rounded = (value * 100.0).round() / 100.0;
    let s = format!("{rounded:.2}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Formats a typographic-point length in `unit` with its canonical suffix (e.g. `1.5 cm`).
#[must_use]
pub fn format_length(pt: f64, unit: LengthUnit) -> String {
    format!(
        "{} {}",
        format_num_trim(unit.from_points(pt)),
        unit.suffix()
    )
}

/// Formats a degree angle with trailing `°` suffix (e.g. `45°`).
#[must_use]
pub fn format_angle_deg(deg: f64) -> String {
    format!("{}°", format_num_trim(deg))
}

/// Formats a percentage with trailing `%` suffix (e.g. `12.5%`).
#[must_use]
pub fn format_percent(pct: f64) -> String {
    format!("{}%", format_num_trim(pct))
}

/// Splits comma/semicolon-separated measurement lists without breaking decimal commas (`6,35 cm, 10,16 cm`).
#[must_use]
pub fn split_measurement_list(raw: &str) -> Vec<&str> {
    let bytes = raw.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0usize;
    for (idx, &b) in bytes.iter().enumerate() {
        let is_decimal_comma = b == b','
            && idx > 0
            && idx + 1 < bytes.len()
            && bytes[idx - 1].is_ascii_digit()
            && bytes[idx + 1].is_ascii_digit();
        if b == b';' || (b == b',' && !is_decimal_comma) {
            parts.push(&raw[start..idx]);
            start = idx + 1;
        }
    }
    parts.push(&raw[start..]);
    parts
}

/// Validation failure returned by bounded expression evaluation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MeasurementError {
    Empty,
    TooLong,
    TooDeep,
    InvalidSyntax,
    UnknownUnit,
    InvalidDimensions,
    DivisionByZero,
    NotFinite,
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Number(f64),
    Unit(String),
    Plus,
    Minus,
    Star,
    Slash,
    LParen,
    RParen,
}

#[derive(Debug, Clone, Copy)]
struct Quantity {
    value: f64,
    has_unit: bool,
}

fn tokenize(raw: &str) -> Result<Vec<Token>, MeasurementError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(MeasurementError::Empty);
    }
    if trimmed.len() > MAX_EXPR_BYTES {
        return Err(MeasurementError::TooLong);
    }
    let mut tokens = Vec::new();
    let mut chars = trimmed.char_indices().peekable();
    while let Some(&(idx, ch)) = chars.peek() {
        if ch.is_whitespace() {
            chars.next();
            continue;
        }
        if let Some(op) = single_char_token(ch) {
            tokens.push(op);
            chars.next();
            continue;
        }
        if ch.is_ascii_digit() || ch == '.' || ch == ',' {
            tokens.push(Token::Number(scan_number(trimmed, &mut chars, idx)?));
            continue;
        }
        if ch.is_ascii_alphabetic() {
            tokens.push(Token::Unit(scan_unit_ident(trimmed, &mut chars, idx)));
            continue;
        }
        return Err(MeasurementError::InvalidSyntax);
    }
    Ok(tokens)
}

fn single_char_token(ch: char) -> Option<Token> {
    match ch {
        '+' => Some(Token::Plus),
        '-' | '\u{2212}' => Some(Token::Minus),
        '*' | '\u{00D7}' => Some(Token::Star),
        '/' | '\u{00F7}' => Some(Token::Slash),
        '(' => Some(Token::LParen),
        ')' => Some(Token::RParen),
        '"' | '\u{2033}' | '\'' | '\u{2032}' | '°' | '%' => Some(Token::Unit(ch.to_string())),
        _ => None,
    }
}

fn scan_number(
    src: &str,
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    start: usize,
) -> Result<f64, MeasurementError> {
    let mut end = start;
    let mut digits = 0usize;
    let mut separators = 0usize;
    let mut normalized = String::new();
    while let Some(&(i, ch)) = chars.peek() {
        if ch.is_ascii_digit() {
            digits += 1;
            normalized.push(ch);
        } else if ch == '.' || ch == ',' {
            separators += 1;
            normalized.push('.');
        } else {
            break;
        }
        end = i + ch.len_utf8();
        chars.next();
    }
    let _ = (&src[start..end], digits, separators);
    if digits == 0 || separators > 1 {
        return Err(MeasurementError::InvalidSyntax);
    }
    let val = normalized
        .parse::<f64>()
        .map_err(|_| MeasurementError::InvalidSyntax)?;
    if !val.is_finite() {
        return Err(MeasurementError::NotFinite);
    }
    Ok(val)
}

fn scan_unit_ident(
    src: &str,
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    start: usize,
) -> String {
    let mut end = start;
    while let Some(&(i, ch)) = chars.peek() {
        if !ch.is_ascii_alphabetic() {
            break;
        }
        end = i + ch.len_utf8();
        chars.next();
    }
    src[start..end].to_owned()
}

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    default_factor: f64,
    resolve_unit: fn(&str) -> Result<f64, MeasurementError>,
}

impl<'a> Parser<'a> {
    fn parse_expr(&mut self, depth: usize) -> Result<Quantity, MeasurementError> {
        let mut lhs = self.parse_term(depth)?;
        while let Some(tok) = self.tokens.get(self.pos) {
            let add = match tok {
                Token::Plus => true,
                Token::Minus => false,
                _ => break,
            };
            self.pos += 1;
            let rhs = self.parse_term(depth)?;
            lhs = combine_add_sub(lhs, rhs, add, self.default_factor)?;
        }
        Ok(lhs)
    }

    fn parse_term(&mut self, depth: usize) -> Result<Quantity, MeasurementError> {
        let mut lhs = self.parse_unary(depth)?;
        while let Some(tok) = self.tokens.get(self.pos) {
            let mul = match tok {
                Token::Star => true,
                Token::Slash => false,
                _ => break,
            };
            self.pos += 1;
            let rhs = self.parse_unary(depth)?;
            lhs = combine_mul_div(lhs, rhs, mul)?;
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self, depth: usize) -> Result<Quantity, MeasurementError> {
        if depth > MAX_EXPR_DEPTH {
            return Err(MeasurementError::TooDeep);
        }
        match self.tokens.get(self.pos) {
            Some(Token::Plus) => {
                self.pos += 1;
                self.parse_unary(depth + 1)
            }
            Some(Token::Minus) => {
                self.pos += 1;
                let inner = self.parse_unary(depth + 1)?;
                Ok(Quantity {
                    value: -inner.value,
                    has_unit: inner.has_unit,
                })
            }
            _ => self.parse_primary(depth),
        }
    }

    fn parse_primary(&mut self, depth: usize) -> Result<Quantity, MeasurementError> {
        if depth > MAX_EXPR_DEPTH {
            return Err(MeasurementError::TooDeep);
        }
        match self.tokens.get(self.pos).cloned() {
            Some(Token::Number(n)) => {
                self.pos += 1;
                self.apply_optional_unit(Quantity {
                    value: n,
                    has_unit: false,
                })
            }
            Some(Token::LParen) => {
                self.pos += 1;
                let inner = self.parse_expr(depth + 1)?;
                if !matches!(self.tokens.get(self.pos), Some(Token::RParen)) {
                    return Err(MeasurementError::InvalidSyntax);
                }
                self.pos += 1;
                self.apply_optional_unit(inner)
            }
            _ => Err(MeasurementError::InvalidSyntax),
        }
    }

    fn apply_optional_unit(&mut self, qty: Quantity) -> Result<Quantity, MeasurementError> {
        let Some(Token::Unit(unit_name)) = self.tokens.get(self.pos) else {
            return Ok(qty);
        };
        self.pos += 1;
        if qty.has_unit {
            return Err(MeasurementError::InvalidDimensions);
        }
        let factor = (self.resolve_unit)(unit_name)?;
        let scaled = qty.value * factor;
        if !scaled.is_finite() {
            return Err(MeasurementError::NotFinite);
        }
        Ok(Quantity {
            value: scaled,
            has_unit: true,
        })
    }
}

fn combine_add_sub(
    lhs: Quantity,
    rhs: Quantity,
    add: bool,
    default_factor: f64,
) -> Result<Quantity, MeasurementError> {
    let (a, b, has_unit) = match (lhs.has_unit, rhs.has_unit) {
        (true, true) => (lhs.value, rhs.value, true),
        (false, false) => (lhs.value, rhs.value, false),
        (true, false) => (lhs.value, rhs.value * default_factor, true),
        (false, true) => (lhs.value * default_factor, rhs.value, true),
    };
    let value = if add { a + b } else { a - b };
    if !value.is_finite() {
        return Err(MeasurementError::NotFinite);
    }
    Ok(Quantity { value, has_unit })
}

fn combine_mul_div(lhs: Quantity, rhs: Quantity, mul: bool) -> Result<Quantity, MeasurementError> {
    if mul {
        let has_unit = match (lhs.has_unit, rhs.has_unit) {
            (false, false) => false,
            (true, false) | (false, true) => true,
            (true, true) => return Err(MeasurementError::InvalidDimensions),
        };
        let value = lhs.value * rhs.value;
        if !value.is_finite() {
            return Err(MeasurementError::NotFinite);
        }
        return Ok(Quantity { value, has_unit });
    }
    if rhs.value == 0.0 {
        return Err(MeasurementError::DivisionByZero);
    }
    let has_unit = match (lhs.has_unit, rhs.has_unit) {
        (false, false) | (true, true) => false,
        (true, false) => true,
        (false, true) => return Err(MeasurementError::InvalidDimensions),
    };
    let value = lhs.value / rhs.value;
    if !value.is_finite() {
        return Err(MeasurementError::NotFinite);
    }
    Ok(Quantity { value, has_unit })
}

fn eval_with(
    raw: &str,
    default_factor: f64,
    resolve_unit: fn(&str) -> Result<f64, MeasurementError>,
) -> Result<f64, MeasurementError> {
    let tokens = tokenize(raw)?;
    let mut parser = Parser {
        tokens: &tokens,
        pos: 0,
        default_factor,
        resolve_unit,
    };
    let qty = parser.parse_expr(0)?;
    if parser.pos != tokens.len() {
        return Err(MeasurementError::InvalidSyntax);
    }
    let final_val = if qty.has_unit {
        qty.value
    } else {
        qty.value * default_factor
    };
    if !final_val.is_finite() {
        return Err(MeasurementError::NotFinite);
    }
    Ok(final_val)
}

fn resolve_length_factor(unit: &str) -> Result<f64, MeasurementError> {
    LengthUnit::parse_name(unit)
        .map(LengthUnit::points_per_unit)
        .ok_or(MeasurementError::UnknownUnit)
}

fn resolve_angle_factor(unit: &str) -> Result<f64, MeasurementError> {
    if unit == "°" {
        return Ok(1.0);
    }
    match unit.to_ascii_lowercase().as_str() {
        "deg" | "degree" | "degrees" => Ok(1.0),
        "rad" | "radian" | "radians" => Ok(180.0 / std::f64::consts::PI),
        _ => Err(MeasurementError::UnknownUnit),
    }
}

fn resolve_percent_factor(unit: &str) -> Result<f64, MeasurementError> {
    if unit == "%" {
        return Ok(1.0);
    }
    match unit.to_ascii_lowercase().as_str() {
        "pct" | "percent" => Ok(1.0),
        _ => Err(MeasurementError::UnknownUnit),
    }
}

fn resolve_scalar_factor(unit: &str) -> Result<f64, MeasurementError> {
    match unit.to_ascii_lowercase().as_str() {
        "x" | "line" | "lines" => Ok(1.0),
        _ => Err(MeasurementError::UnknownUnit),
    }
}

fn resolve_no_units(_unit: &str) -> Result<f64, MeasurementError> {
    Err(MeasurementError::UnknownUnit)
}

/// Minimum accepted font size in typographic points.
pub const MIN_FONT_SIZE_PT: f64 = 1.0;

/// Maximum accepted font size in typographic points.
pub const MAX_FONT_SIZE_PT: f64 = 1638.0;

/// Evaluates a mixed-unit length arithmetic expression into canonical typographic points (`pt`).
pub fn eval_length_pt(raw: &str, default_unit: LengthUnit) -> Result<f64, MeasurementError> {
    eval_with(raw, default_unit.points_per_unit(), resolve_length_factor)
}

/// Parses a unit-aware font size expression (e.g. `"10cm"`, `"200px"`, `"14,5"`, `"12pt"`)
/// into canonical typographic points clamped to `1.0..=1638.0` and snapped to half-points.
pub fn parse_font_size_pt(raw: &str) -> Result<f64, MeasurementError> {
    const BOUND_EPS_PT: f64 = 1e-2;
    let trimmed = raw.trim();
    let pt = eval_length_pt(trimmed, LengthUnit::Pt)?;
    if !pt.is_finite() {
        return Err(MeasurementError::NotFinite);
    }
    if !(MIN_FONT_SIZE_PT - BOUND_EPS_PT..=MAX_FONT_SIZE_PT + BOUND_EPS_PT).contains(&pt) {
        return Err(MeasurementError::InvalidSyntax);
    }
    let clamped = pt.clamp(MIN_FONT_SIZE_PT, MAX_FONT_SIZE_PT);
    Ok((clamped * 2.0).round() / 2.0)
}

/// Evaluates an angle arithmetic expression (`°`, `deg`, `rad`) into degrees.
pub fn eval_angle_deg(raw: &str) -> Result<f64, MeasurementError> {
    eval_with(raw, 1.0, resolve_angle_factor)
}

/// Evaluates a percentage arithmetic expression (`%`, `pct`, `percent`) into percentage points.
pub fn eval_percent(raw: &str) -> Result<f64, MeasurementError> {
    eval_with(raw, 1.0, resolve_percent_factor)
}

/// Evaluates a dimensionless scalar multiplier arithmetic expression (`x`, `line`, `lines`).
pub fn eval_scalar(raw: &str) -> Result<f64, MeasurementError> {
    eval_with(raw, 1.0, resolve_scalar_factor)
}

/// Evaluates a unitless integer arithmetic expression into `usize`.
pub fn eval_integer_usize(raw: &str) -> Result<usize, MeasurementError> {
    let val = eval_with(raw, 1.0, resolve_no_units)?;
    if val < -INTEGER_EPSILON || val > usize::MAX as f64 {
        return Err(MeasurementError::InvalidSyntax);
    }
    let rounded = val.round();
    if (val - rounded).abs() > INTEGER_EPSILON || rounded < 0.0 {
        return Err(MeasurementError::InvalidSyntax);
    }
    Ok(rounded as usize)
}

#[cfg(test)]
mod tests;
