//! Pure, finite-checked unit, color, border, and geometry conversions between ODF and OOXML.

use rocx_contracts::Percentage1000;
use rocx_store::parse_f64_bytes;

const TWIPS_PER_POINT: f64 = 20.0;
const TWIPS_PER_INCH: f64 = 1_440.0;
const TWIPS_PER_PC: f64 = 240.0;
const TWIPS_PER_PX_96DPI: f64 = 15.0;
const CM_PER_INCH: f64 = 2.54;
const POINTS_PER_INCH: f64 = 72.0;
const EMU_PER_POINT: f64 = 12_700.0;
const EMU_PER_INCH: f64 = 914_400.0;
const EMU_PER_CM: f64 = 360_000.0;
const EMU_PER_MM: f64 = 36_000.0;
const EMU_PER_PC: f64 = 152_400.0;
const EMU_PER_PX_96DPI: f64 = 9_525.0;
const ANGLE60K_PER_DEGREE: f64 = 60_000.0;
const FULL_CIRCLE_ANGLE60K: i64 = 21_600_000;
const PERCENT1000_MAX: i32 = 100_000;
const I64_MIN_F64: f64 = -9_223_372_036_854_775_808.0;
const I64_UPPER_BOUND_F64: f64 = 9_223_372_036_854_775_808.0;

const HIGHLIGHT_COLORS: &[(&str, &str)] = &[
    ("black", "#000000"),
    ("blue", "#0000ff"),
    ("cyan", "#00ffff"),
    ("green", "#00ff00"),
    ("magenta", "#ff00ff"),
    ("red", "#ff0000"),
    ("yellow", "#ffff00"),
    ("white", "#ffffff"),
    ("darkBlue", "#000080"),
    ("darkCyan", "#008080"),
    ("darkGreen", "#008000"),
    ("darkMagenta", "#800080"),
    ("darkRed", "#800000"),
    ("darkYellow", "#808000"),
    ("darkGray", "#808080"),
    ("lightGray", "#c0c0c0"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OdfUnit {
    Cm,
    Mm,
    In,
    Pt,
    Pc,
    Px,
    Percent,
}

impl OdfUnit {
    fn split_suffix(raw: &str) -> Option<(&str, Self)> {
        let trimmed = raw.trim();
        if let Some(num) = trimmed.strip_suffix('%') {
            return Some((num, Self::Percent));
        }
        if trimmed.len() < 2 {
            return None;
        }
        let split_at = trimmed.len() - 2;
        if !trimmed.is_char_boundary(split_at) {
            return None;
        }
        let (num, suffix) = trimmed.split_at(split_at);
        let unit = match suffix.to_ascii_lowercase().as_str() {
            "cm" => Self::Cm,
            "mm" => Self::Mm,
            "in" => Self::In,
            "pt" => Self::Pt,
            "pc" => Self::Pc,
            "px" => Self::Px,
            _ => return None,
        };
        Some((num, unit))
    }

    const fn points_factor(self) -> Option<f64> {
        match self {
            Self::Cm => Some(POINTS_PER_INCH / CM_PER_INCH),
            Self::Mm => Some((POINTS_PER_INCH / 10.0) / CM_PER_INCH),
            Self::In => Some(POINTS_PER_INCH),
            Self::Pt => Some(1.0),
            Self::Pc => Some(12.0),
            Self::Px => Some(0.75),
            Self::Percent => None,
        }
    }

    const fn twips_factor(self) -> Option<f64> {
        match self {
            Self::Cm => Some(TWIPS_PER_INCH / CM_PER_INCH),
            Self::Mm => Some((TWIPS_PER_INCH / 10.0) / CM_PER_INCH),
            Self::In => Some(TWIPS_PER_INCH),
            Self::Pt => Some(TWIPS_PER_POINT),
            Self::Pc => Some(TWIPS_PER_PC),
            Self::Px => Some(TWIPS_PER_PX_96DPI),
            Self::Percent => None,
        }
    }

    const fn emu_factor(self) -> Option<f64> {
        match self {
            Self::Cm => Some(EMU_PER_CM),
            Self::Mm => Some(EMU_PER_MM),
            Self::In => Some(EMU_PER_INCH),
            Self::Pt => Some(EMU_PER_POINT),
            Self::Pc => Some(EMU_PER_PC),
            Self::Px => Some(EMU_PER_PX_96DPI),
            Self::Percent => None,
        }
    }
}

/// Parsed ODF length in absolute typographic points or a percentage multiplier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OdfLength {
    /// Absolute length converted to typographic points (`1/72` inch).
    Points(f64),
    /// Relative percentage value (e.g. `150.0` for `"150%"`).
    Percent(f64),
}

/// Parsed ODF / OOXML color token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OdfColor {
    /// Automatic / window default color (`"auto"`).
    Auto,
    /// Transparent / no fill (`"transparent"` / `"none"`).
    Transparent,
    /// 24-bit RGB triplet.
    Rgb([u8; 3]),
}

/// Parsed OOXML border specification (`w:val`, `w:sz` in eighths of a point, `w:color`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OoxmlBorderSpec {
    /// OOXML `ST_Border` style token (for example `"single"` or `"none"`).
    pub val: &'static str,
    /// Border width in eighths of a point (`1/8 pt`).
    pub sz_eighths_pt: u32,
    /// Six-digit uppercase RGB hex or `"auto"`.
    pub color: String,
}

/// ODF underline attributes corresponding to OOXML `w:u/@w:val`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OdfUnderlineSpec {
    /// `style:text-underline-style` (`"none"`, `"solid"`, `"dotted"`, `"dash"`, `"long-dash"`, `"dot-dash"`, `"dot-dot-dash"`, `"wave"`).
    pub style: &'static str,
    /// Optional `style:text-underline-type` (`"single"` or `"double"`).
    pub line_type: Option<&'static str>,
    /// Optional `style:text-underline-width` (`"bold"`).
    pub width: Option<&'static str>,
    /// `true` when `style:text-underline-mode="skip-white-space"` applies (`w:u/@w:val="words"`).
    pub skip_whitespace: bool,
}

/// OOXML `<a:srcRect>` crop rectangle in `1/1000`-percent units (`0..=100_000`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OoxmlCropRect {
    /// Top edge crop percentage in `1/1000`-percent units (`0..=100_000`).
    pub top: i32,
    /// Right edge crop percentage in `1/1000`-percent units (`0..=100_000`).
    pub right: i32,
    /// Bottom edge crop percentage in `1/1000`-percent units (`0..=100_000`).
    pub bottom: i32,
    /// Left edge crop percentage in `1/1000`-percent units (`0..=100_000`).
    pub left: i32,
}

/// ODF `fo:clip="rect(top, right, bottom, left)"` inset distances in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OdfCropRect {
    /// Top crop inset distance in typographic points.
    pub top_pt: f64,
    /// Right crop inset distance in typographic points.
    pub right_pt: f64,
    /// Bottom crop inset distance in typographic points.
    pub bottom_pt: f64,
    /// Left crop inset distance in typographic points.
    pub left_pt: f64,
}

fn parse_finite_f64(raw: &str) -> Option<f64> {
    if raw.is_empty() || raw.bytes().any(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let first = *raw.as_bytes().first()?;
    if !matches!(first, b'0'..=b'9' | b'+' | b'-' | b'.') {
        return None;
    }
    parse_f64_bytes(raw.as_bytes())
}

fn parse_raw_odf_unit_value(raw: &str) -> Option<(f64, OdfUnit)> {
    let (num_str, unit) = OdfUnit::split_suffix(raw)?;
    let value = parse_finite_f64(num_str)?;
    Some((value, unit))
}

fn f64_to_checked_i32(val: f64) -> Option<i32> {
    if !val.is_finite() {
        return None;
    }
    let rounded = val.round();
    if !rounded.is_finite() || rounded < f64::from(i32::MIN) || rounded > f64::from(i32::MAX) {
        return None;
    }
    Some(rounded as i32)
}

fn f64_to_checked_u32(val: f64) -> Option<u32> {
    if !val.is_finite() {
        return None;
    }
    let rounded = val.round();
    if !rounded.is_finite() || rounded < 0.0 || rounded > f64::from(u32::MAX) {
        return None;
    }
    Some(rounded as u32)
}

fn f64_to_checked_i64(val: f64) -> Option<i64> {
    if !val.is_finite() {
        return None;
    }
    let rounded = val.round();
    if !rounded.is_finite() || !(I64_MIN_F64..I64_UPPER_BOUND_F64).contains(&rounded) {
        return None;
    }
    Some(rounded as i64)
}

/// Parses an ODF length string (`cm`, `mm`, `in`, `pt`, `pc`, `px`, `%`) with finite checks.
#[must_use]
pub fn parse_odf_length(raw: &str) -> Option<OdfLength> {
    let (value, unit) = parse_raw_odf_unit_value(raw)?;
    match unit {
        OdfUnit::Percent => Some(OdfLength::Percent(value)),
        _ => {
            let pt = value * unit.points_factor()?;
            pt.is_finite().then_some(OdfLength::Points(pt))
        }
    }
}

/// Parses an absolute ODF length (`cm`, `mm`, `in`, `pt`, `pc`, `px`) into typographic points.
#[must_use]
pub fn parse_odf_length_pt(raw: &str) -> Option<f64> {
    match parse_odf_length(raw)? {
        OdfLength::Points(pt) => Some(pt),
        OdfLength::Percent(_) => None,
    }
}

/// Resolves an ODF length (absolute or `%` relative to `base_pt`) into typographic points.
#[must_use]
pub fn resolve_odf_length_pt(raw: &str, base_pt: f64) -> Option<f64> {
    if !base_pt.is_finite() {
        return None;
    }
    match parse_odf_length(raw)? {
        OdfLength::Points(pt) => Some(pt),
        OdfLength::Percent(pct) => {
            let scaled = base_pt * (pct / 100.0);
            scaled.is_finite().then_some(scaled)
        }
    }
}

/// Parses an absolute ODF length into signed Word twips (`1 pt = 20 twips`).
#[must_use]
pub fn parse_odf_length_twips(raw: &str) -> Option<i32> {
    let (value, unit) = parse_raw_odf_unit_value(raw)?;
    let factor = unit.twips_factor()?;
    f64_to_checked_i32(value * factor)
}

/// Resolves an ODF length (absolute or `%` relative to `base_twips`) into signed Word twips.
#[must_use]
pub fn resolve_odf_length_twips(raw: &str, base_twips: i32) -> Option<i32> {
    let (value, unit) = parse_raw_odf_unit_value(raw)?;
    match unit {
        OdfUnit::Percent => f64_to_checked_i32(f64::from(base_twips) * (value / 100.0)),
        _ => f64_to_checked_i32(value * unit.twips_factor()?),
    }
}

/// Parses a non-negative absolute ODF length into Word half-points (`1 pt = 2 half-points`).
#[must_use]
pub fn parse_odf_length_half_points(raw: &str) -> Option<u32> {
    let pt = parse_odf_length_pt(raw)?;
    f64_to_checked_u32(pt * 2.0)
}

/// Resolves a non-negative ODF length (absolute or `%` relative to `base_half_pts`) into half-points.
#[must_use]
pub fn resolve_odf_length_half_points(raw: &str, base_half_pts: u32) -> Option<u32> {
    let (value, unit) = parse_raw_odf_unit_value(raw)?;
    match unit {
        OdfUnit::Percent => f64_to_checked_u32(f64::from(base_half_pts) * (value / 100.0)),
        _ => f64_to_checked_u32(value * unit.points_factor()? * 2.0),
    }
}

/// Parses an absolute ODF length into signed DrawingML EMU (`1 pt = 12_700 EMU`).
#[must_use]
pub fn parse_odf_length_emu(raw: &str) -> Option<i64> {
    let (value, unit) = parse_raw_odf_unit_value(raw)?;
    let factor = unit.emu_factor()?;
    f64_to_checked_i64(value * factor)
}

/// Parses a non-negative absolute ODF length into OOXML border eighths-of-a-point (`1 pt = 8`).
#[must_use]
pub fn parse_odf_length_eighth_pt(raw: &str) -> Option<u32> {
    let pt = parse_odf_length_pt(raw)?;
    f64_to_checked_u32(pt * 8.0)
}

fn format_trimmed_f64(value: f64, decimals: usize) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let scale = 10f64.powi(i32::try_from(decimals).ok()?);
    let rounded = (value * scale).round() / scale;
    if !rounded.is_finite() {
        return None;
    }
    if rounded.abs() < 1e-12 {
        return Some("0".to_owned());
    }
    let mut s = format!("{rounded:.decimals$}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        return Some("0".to_owned());
    }
    Some(s)
}

/// Formats a finite numeric value with an ODF unit suffix, trimming redundant trailing zeros.
#[must_use]
pub fn format_odf_length(value: f64, unit: &str) -> Option<String> {
    let num = format_trimmed_f64(value, 4)?;
    Some(format!("{num}{unit}"))
}

/// Converts Word twips to a canonical ODF `"pt"` string (for example `240` -> `"12pt"`).
#[must_use]
pub fn twips_to_odf_pt(twips: i32) -> String {
    format_odf_length(f64::from(twips) / TWIPS_PER_POINT, "pt").unwrap_or_else(|| "0pt".to_owned())
}

/// Converts Word twips to a canonical ODF `"cm"` string (for example `567` -> `"1cm"`).
#[must_use]
pub fn twips_to_odf_cm(twips: i32) -> String {
    let cm = f64::from(twips) * CM_PER_INCH / TWIPS_PER_INCH;
    format_odf_length(cm, "cm").unwrap_or_else(|| "0cm".to_owned())
}

/// Converts Word twips to a canonical ODF `"in"` string (for example `1440` -> `"1in"`).
#[must_use]
pub fn twips_to_odf_in(twips: i32) -> String {
    format_odf_length(f64::from(twips) / TWIPS_PER_INCH, "in").unwrap_or_else(|| "0in".to_owned())
}

/// Converts Word half-points to a canonical ODF `"pt"` string (for example `24` -> `"12pt"`).
#[must_use]
pub fn half_points_to_odf_pt(half_points: u32) -> String {
    format_odf_length(f64::from(half_points) / 2.0, "pt").unwrap_or_else(|| "0pt".to_owned())
}

/// Converts DrawingML EMU to a canonical ODF `"pt"` string (for example `12700` -> `"1pt"`).
#[must_use]
pub fn emu_to_odf_pt(emu: i64) -> String {
    format_trimmed_f64(emu as f64 / EMU_PER_POINT, 6)
        .map_or_else(|| "0pt".to_owned(), |num| format!("{num}pt"))
}

/// Converts DrawingML EMU to a canonical ODF `"cm"` string (for example `360000` -> `"1cm"`).
#[must_use]
pub fn emu_to_odf_cm(emu: i64) -> String {
    format_odf_length(emu as f64 / EMU_PER_CM, "cm").unwrap_or_else(|| "0cm".to_owned())
}

/// Converts DrawingML EMU to a canonical ODF `"in"` string (for example `914400` -> `"1in"`).
#[must_use]
pub fn emu_to_odf_in(emu: i64) -> String {
    format_odf_length(emu as f64 / EMU_PER_INCH, "in").unwrap_or_else(|| "0in".to_owned())
}

/// Converts OOXML border eighths-of-a-point to a canonical ODF `"pt"` string (for example `6` -> `"0.75pt"`).
#[must_use]
pub fn eighth_pt_to_odf_pt(eighths: u32) -> String {
    format_odf_length(f64::from(eighths) / 8.0, "pt").unwrap_or_else(|| "0pt".to_owned())
}

fn parse_hex_rgb_triplet(hex6: &str) -> Option<[u8; 3]> {
    if hex6.len() != 6 || !hex6.is_ascii() || !hex6.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex6[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex6[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex6[4..6], 16).ok()?;
    Some([r, g, b])
}

/// Parses an ODF or OOXML color token (`"#rrggbb"`, `"RRGGBB"`, `"auto"`, `"transparent"`, `"none"`).
#[must_use]
pub fn parse_color_token(raw: &str) -> Option<OdfColor> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("auto") {
        return Some(OdfColor::Auto);
    }
    if trimmed.eq_ignore_ascii_case("transparent") || trimmed.eq_ignore_ascii_case("none") {
        return Some(OdfColor::Transparent);
    }
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    parse_hex_rgb_triplet(hex).map(OdfColor::Rgb)
}

/// Normalizes an ODF color (`"#rrggbb"`, `"transparent"`, `"auto"`) to OOXML (`"RRGGBB"` or `"auto"`).
#[must_use]
pub fn odf_color_to_ooxml(raw: &str) -> Option<String> {
    match parse_color_token(raw)? {
        OdfColor::Auto | OdfColor::Transparent => Some("auto".to_owned()),
        OdfColor::Rgb([r, g, b]) => Some(format!("{r:02X}{g:02X}{b:02X}")),
    }
}

/// Normalizes an OOXML color (`"RRGGBB"`, `"auto"`, `"none"`) to ODF (`"#rrggbb"` or `"transparent"`).
#[must_use]
pub fn ooxml_color_to_odf(raw: &str) -> Option<String> {
    match parse_color_token(raw)? {
        OdfColor::Auto | OdfColor::Transparent => Some("transparent".to_owned()),
        OdfColor::Rgb([r, g, b]) => Some(format!("#{r:02x}{g:02x}{b:02x}")),
    }
}

/// Maps an OOXML `ST_HighlightColor` name (for example `"yellow"`) to lowercase ODF RGB hex (`"#ffff00"`).
#[must_use]
pub fn ooxml_highlight_to_rgb_hex(name: &str) -> Option<&'static str> {
    let trimmed = name.trim();
    HIGHLIGHT_COLORS
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(trimmed))
        .map(|(_, hex)| *hex)
}

/// Maps an RGB hex color (`"#ffff00"` or `"FFFF00"`) back to an exact OOXML highlight name, if one matches.
#[must_use]
pub fn rgb_hex_to_ooxml_highlight(raw: &str) -> Option<&'static str> {
    let OdfColor::Rgb([r, g, b]) = parse_color_token(raw)? else {
        return None;
    };
    let needle = format!("#{r:02x}{g:02x}{b:02x}");
    HIGHLIGHT_COLORS
        .iter()
        .find(|(_, hex)| *hex == needle)
        .map(|(name, _)| *name)
}

fn odf_border_style_to_ooxml(style: &str) -> Option<&'static str> {
    match style.to_ascii_lowercase().as_str() {
        "none" | "hidden" => Some("none"),
        "solid" => Some("single"),
        "double" => Some("double"),
        "dashed" => Some("dashed"),
        "dotted" => Some("dotted"),
        "dot-dash" | "dash-dot" => Some("dotDash"),
        "dot-dot-dash" | "dash-dot-dot" => Some("dotDotDash"),
        "wave" => Some("wave"),
        "inset" => Some("inset"),
        "outset" => Some("outset"),
        "groove" => Some("threeDEngrave"),
        "ridge" => Some("threeDEmboss"),
        _ => None,
    }
}

fn ooxml_border_style_to_odf(val: &str) -> &'static str {
    match val.trim() {
        "none" | "nil" => "none",
        "double" | "triple" => "double",
        "dashed" | "dashSmallGap" => "dashed",
        "dotted" => "dotted",
        "dotDash" => "dot-dash",
        "dotDotDash" => "dot-dot-dash",
        "wave" => "wave",
        "inset" => "inset",
        "outset" => "outset",
        "threeDEngrave" => "groove",
        "threeDEmboss" => "ridge",
        _ => "solid",
    }
}

/// Parses an ODF/CSS `fo:border` shorthand (e.g. `"0.75pt solid #000000"`, `"none"`) into OOXML border attributes.
#[must_use]
pub fn parse_odf_border(raw: &str) -> Option<OoxmlBorderSpec> {
    let tokens: Vec<&str> = raw.split_whitespace().collect();
    match tokens.as_slice() {
        [single] => {
            let val = odf_border_style_to_ooxml(single)?;
            let sz = if val == "none" { 0 } else { 4 };
            Some(OoxmlBorderSpec {
                val,
                sz_eighths_pt: sz,
                color: "auto".to_owned(),
            })
        }
        [width, style] => {
            let sz = parse_odf_length_eighth_pt(width)?;
            let val = odf_border_style_to_ooxml(style)?;
            let eff_sz = if val == "none" { 0 } else { sz };
            Some(OoxmlBorderSpec {
                val,
                sz_eighths_pt: eff_sz,
                color: "auto".to_owned(),
            })
        }
        [width, style, color] => {
            let sz = parse_odf_length_eighth_pt(width)?;
            let val = odf_border_style_to_ooxml(style)?;
            if val == "none" {
                return Some(OoxmlBorderSpec {
                    val: "none",
                    sz_eighths_pt: 0,
                    color: "auto".to_owned(),
                });
            }
            let ooxml_color = odf_color_to_ooxml(color)?;
            Some(OoxmlBorderSpec {
                val,
                sz_eighths_pt: sz,
                color: ooxml_color,
            })
        }
        _ => None,
    }
}

/// Formats OOXML border attributes (`val`, `sz` in 1/8 pt, `color`) into canonical ODF/CSS `fo:border` shorthand.
#[must_use]
pub fn format_odf_border(val: &str, sz_eighths_pt: Option<u32>, color: Option<&str>) -> String {
    let style = ooxml_border_style_to_odf(val);
    if style == "none" {
        return "none".to_owned();
    }
    let width = eighth_pt_to_odf_pt(sz_eighths_pt.unwrap_or(4));
    let hex_color = color
        .and_then(ooxml_color_to_odf)
        .filter(|c| c != "transparent")
        .unwrap_or_else(|| "#000000".to_owned());
    format!("{width} {style} {hex_color}")
}

/// Maps an ODF `fo:text-align` value (`start`/`left`/`center`/`end`/`right`/`justify`) to OOXML `w:jc/@w:val`.
#[must_use]
pub fn odf_align_to_ooxml(raw: &str) -> Option<&'static str> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "start" | "left" => Some("left"),
        "center" => Some("center"),
        "end" | "right" => Some("right"),
        "justify" => Some("both"),
        _ => None,
    }
}

/// Maps an OOXML `w:jc/@w:val` value to canonical ODF `fo:text-align`.
#[must_use]
pub fn ooxml_align_to_odf(raw: &str) -> Option<&'static str> {
    match raw.trim() {
        "left" | "start" => Some("start"),
        "center" => Some("center"),
        "right" | "end" => Some("end"),
        "both" | "distribute" => Some("justify"),
        _ => None,
    }
}

/// Maps an OOXML `w:u/@w:val` underline style to ODF `style:text-underline-*` attributes.
#[must_use]
pub fn ooxml_underline_to_odf(val: &str) -> OdfUnderlineSpec {
    match val.trim() {
        "single" => OdfUnderlineSpec {
            style: "solid",
            line_type: Some("single"),
            width: None,
            skip_whitespace: false,
        },
        "words" => OdfUnderlineSpec {
            style: "solid",
            line_type: Some("single"),
            width: None,
            skip_whitespace: true,
        },
        "double" => OdfUnderlineSpec {
            style: "solid",
            line_type: Some("double"),
            width: None,
            skip_whitespace: false,
        },
        "thick" => OdfUnderlineSpec {
            style: "solid",
            line_type: Some("single"),
            width: Some("bold"),
            skip_whitespace: false,
        },
        "dotted" => OdfUnderlineSpec {
            style: "dotted",
            line_type: None,
            width: None,
            skip_whitespace: false,
        },
        "dottedHeavy" => OdfUnderlineSpec {
            style: "dotted",
            line_type: None,
            width: Some("bold"),
            skip_whitespace: false,
        },
        "dash" => OdfUnderlineSpec {
            style: "dash",
            line_type: None,
            width: None,
            skip_whitespace: false,
        },
        "dashedHeavy" => OdfUnderlineSpec {
            style: "dash",
            line_type: None,
            width: Some("bold"),
            skip_whitespace: false,
        },
        "dashLong" => OdfUnderlineSpec {
            style: "long-dash",
            line_type: None,
            width: None,
            skip_whitespace: false,
        },
        "dashLongHeavy" => OdfUnderlineSpec {
            style: "long-dash",
            line_type: None,
            width: Some("bold"),
            skip_whitespace: false,
        },
        "dotDash" => OdfUnderlineSpec {
            style: "dot-dash",
            line_type: None,
            width: None,
            skip_whitespace: false,
        },
        "dashDotHeavy" => OdfUnderlineSpec {
            style: "dot-dash",
            line_type: None,
            width: Some("bold"),
            skip_whitespace: false,
        },
        "dotDotDash" => OdfUnderlineSpec {
            style: "dot-dot-dash",
            line_type: None,
            width: None,
            skip_whitespace: false,
        },
        "dashDotDotHeavy" => OdfUnderlineSpec {
            style: "dot-dot-dash",
            line_type: None,
            width: Some("bold"),
            skip_whitespace: false,
        },
        "wave" => OdfUnderlineSpec {
            style: "wave",
            line_type: None,
            width: None,
            skip_whitespace: false,
        },
        "wavyHeavy" => OdfUnderlineSpec {
            style: "wave",
            line_type: None,
            width: Some("bold"),
            skip_whitespace: false,
        },
        "wavyDouble" => OdfUnderlineSpec {
            style: "wave",
            line_type: Some("double"),
            width: None,
            skip_whitespace: false,
        },
        _ => OdfUnderlineSpec {
            style: "none",
            line_type: None,
            width: None,
            skip_whitespace: false,
        },
    }
}

/// Maps ODF underline attributes back to an OOXML `w:u/@w:val` token.
#[must_use]
pub fn odf_underline_to_ooxml(
    style: Option<&str>,
    line_type: Option<&str>,
    width: Option<&str>,
    mode: Option<&str>,
) -> &'static str {
    let style_norm = style.map_or("none", str::trim).to_ascii_lowercase();
    if style_norm.is_empty() || style_norm == "none" {
        return "none";
    }
    let is_bold = width.is_some_and(|w| {
        matches!(
            w.trim().to_ascii_lowercase().as_str(),
            "bold" | "thick" | "medium"
        )
    });
    let is_double = line_type.is_some_and(|t| t.trim().eq_ignore_ascii_case("double"));
    let skip_ws = mode.is_some_and(|m| m.trim().eq_ignore_ascii_case("skip-white-space"));

    match (style_norm.as_str(), is_bold, is_double, skip_ws) {
        ("dotted", true, _, _) => "dottedHeavy",
        ("dotted", false, _, _) => "dotted",
        ("dash", true, _, _) => "dashedHeavy",
        ("dash", false, _, _) => "dash",
        ("long-dash", true, _, _) => "dashLongHeavy",
        ("long-dash", false, _, _) => "dashLong",
        ("dot-dash", true, _, _) => "dashDotHeavy",
        ("dot-dash", false, _, _) => "dotDash",
        ("dot-dot-dash", true, _, _) => "dashDotDotHeavy",
        ("dot-dot-dash", false, _, _) => "dotDotDash",
        ("wave", _, true, _) => "wavyDouble",
        ("wave", true, false, _) => "wavyHeavy",
        ("wave", false, false, _) => "wave",
        (_, _, true, _) => "double",
        (_, true, false, _) => "thick",
        (_, false, false, true) => "words",
        _ => "single",
    }
}

/// Maps an ODF `style:num-format` (`"1"`, `"a"`, `"A"`, `"i"`, `"I"`, `"bullet"`) to OOXML `w:numFmt/@w:val`.
#[must_use]
pub fn odf_num_format_to_ooxml(raw: &str) -> Option<&'static str> {
    match raw.trim() {
        "1" => Some("decimal"),
        "a" => Some("lowerLetter"),
        "A" => Some("upperLetter"),
        "i" => Some("lowerRoman"),
        "I" => Some("upperRoman"),
        "bullet" | "" => Some("bullet"),
        _ => None,
    }
}

/// Maps an OOXML `w:numFmt/@w:val` token to ODF `style:num-format`.
#[must_use]
pub fn ooxml_num_format_to_odf(raw: &str) -> Option<&'static str> {
    match raw.trim() {
        "decimal" => Some("1"),
        "lowerLetter" => Some("a"),
        "upperLetter" => Some("A"),
        "lowerRoman" => Some("i"),
        "upperRoman" => Some("I"),
        "bullet" => Some("bullet"),
        "none" => Some(""),
        _ => None,
    }
}

/// Converts OOXML clockwise rotation (`1/60_000` degree) to ODF `draw:transform` radians (CCW positive).
#[must_use]
pub fn ooxml_rot_to_odf_radians(rot_60k: i32) -> f64 {
    let rad = -(f64::from(rot_60k) / ANGLE60K_PER_DEGREE).to_radians();
    if rad.abs() < 1e-12 { 0.0 } else { rad }
}

/// Formats a non-zero OOXML `a:xfrm/@rot` value into `draw:transform="rotate(<radians>)"`.
#[must_use]
pub fn ooxml_rot_to_odf_draw_transform(rot_60k: i32) -> Option<String> {
    if i64::from(rot_60k).rem_euclid(FULL_CIRCLE_ANGLE60K) == 0 {
        return None;
    }
    let rad = ooxml_rot_to_odf_radians(rot_60k);
    let formatted = format_trimmed_f64(rad, 9)?;
    Some(format!("rotate({formatted})"))
}

/// Converts an ODF `rotate(<radians>)` angle back to normalized OOXML `1/60_000` degree (`0..21_600_000`).
#[must_use]
pub fn odf_radians_to_ooxml_rot(radians: f64) -> Option<i32> {
    if !radians.is_finite() {
        return None;
    }
    let scaled = (-radians.to_degrees()) * ANGLE60K_PER_DEGREE;
    let rounded = f64_to_checked_i64(scaled)?;
    let normalized = rounded.rem_euclid(FULL_CIRCLE_ANGLE60K);
    i32::try_from(normalized).ok()
}

/// Extracts the rotation angle in OOXML `1/60_000` degrees from an ODF `draw:transform` string.
#[must_use]
pub fn parse_odf_draw_transform_rot(raw: &str) -> Option<i32> {
    let lower = raw.to_ascii_lowercase();
    let start_idx = lower.find("rotate(")?;
    let after_open = &raw[start_idx + "rotate(".len()..];
    let close_idx = after_open.find(')')?;
    let arg = after_open[..close_idx].trim();
    let rad = parse_finite_f64(arg)?;
    odf_radians_to_ooxml_rot(rad)
}

/// Parses an ODF `fo:clip="rect(t, r, b, l)"` attribute into point inset distances.
///
/// Returns `None` for `"auto"`, non-`rect(...)` syntax, negative insets, or malformed lengths.
#[must_use]
pub fn parse_fo_clip(raw: &str) -> Option<OdfCropRect> {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("auto") {
        return None;
    }
    let prefix = trimmed.get(..5)?;
    if !prefix.eq_ignore_ascii_case("rect(") || !trimmed.ends_with(')') {
        return None;
    }
    let inner = trimmed[5..trimmed.len() - 1].trim();
    let parts: Vec<&str> = if inner.contains(',') {
        inner.split(',').map(str::trim).collect()
    } else {
        inner.split_whitespace().collect()
    };
    let [t_raw, r_raw, b_raw, l_raw] = parts.as_slice() else {
        return None;
    };
    let top_pt = parse_odf_length_pt(t_raw)?;
    let right_pt = parse_odf_length_pt(r_raw)?;
    let bottom_pt = parse_odf_length_pt(b_raw)?;
    let left_pt = parse_odf_length_pt(l_raw)?;
    if top_pt < 0.0 || right_pt < 0.0 || bottom_pt < 0.0 || left_pt < 0.0 {
        return None;
    }
    Some(OdfCropRect {
        top_pt,
        right_pt,
        bottom_pt,
        left_pt,
    })
}

/// Converts an ODF `fo:clip` value into OOXML `<a:srcRect>` `1/1000`-percent crop edges.
#[must_use]
pub fn fo_clip_to_src_rect(
    raw: &str,
    orig_width_pt: f64,
    orig_height_pt: f64,
) -> Option<OoxmlCropRect> {
    if !orig_width_pt.is_finite()
        || !orig_height_pt.is_finite()
        || orig_width_pt <= 0.0
        || orig_height_pt <= 0.0
    {
        return None;
    }
    let clip = parse_fo_clip(raw)?;
    let scale = f64::from(PERCENT1000_MAX);
    let top = f64_to_checked_i32((clip.top_pt / orig_height_pt) * scale)?;
    let right = f64_to_checked_i32((clip.right_pt / orig_width_pt) * scale)?;
    let bottom = f64_to_checked_i32((clip.bottom_pt / orig_height_pt) * scale)?;
    let left = f64_to_checked_i32((clip.left_pt / orig_width_pt) * scale)?;

    if !(0..=PERCENT1000_MAX).contains(&top)
        || !(0..=PERCENT1000_MAX).contains(&right)
        || !(0..=PERCENT1000_MAX).contains(&bottom)
        || !(0..=PERCENT1000_MAX).contains(&left)
    {
        return None;
    }
    if left.saturating_add(right) >= PERCENT1000_MAX
        || top.saturating_add(bottom) >= PERCENT1000_MAX
    {
        return None;
    }
    Some(OoxmlCropRect {
        top,
        right,
        bottom,
        left,
    })
}

/// Converts OOXML `<a:srcRect>` crop edges into an ODF `fo:clip="rect(t, r, b, l)"` attribute value.
#[must_use]
pub fn src_rect_to_fo_clip(
    crop: OoxmlCropRect,
    orig_width_pt: f64,
    orig_height_pt: f64,
) -> Option<String> {
    if !orig_width_pt.is_finite()
        || !orig_height_pt.is_finite()
        || orig_width_pt <= 0.0
        || orig_height_pt <= 0.0
    {
        return None;
    }
    if crop.top < 0
        || crop.right < 0
        || crop.bottom < 0
        || crop.left < 0
        || crop.left.saturating_add(crop.right) >= PERCENT1000_MAX
        || crop.top.saturating_add(crop.bottom) >= PERCENT1000_MAX
    {
        return None;
    }
    let top = format_odf_length(
        Percentage1000(crop.top).to_fraction() * orig_height_pt,
        "pt",
    )?;
    let right = format_odf_length(
        Percentage1000(crop.right).to_fraction() * orig_width_pt,
        "pt",
    )?;
    let bottom = format_odf_length(
        Percentage1000(crop.bottom).to_fraction() * orig_height_pt,
        "pt",
    )?;
    let left = format_odf_length(
        Percentage1000(crop.left).to_fraction() * orig_width_pt,
        "pt",
    )?;
    Some(format!("rect({top}, {right}, {bottom}, {left})"))
}

/// Converts OOXML `<a:alphaModFix amt="..."/>` (`0..=100_000`) to an ODF `draw:image-opacity` string (e.g. `"50%"`).
#[must_use]
pub fn ooxml_alpha_mod_to_odf_opacity(amt_pct_1000: i32) -> Option<String> {
    if !(0..=PERCENT1000_MAX).contains(&amt_pct_1000) {
        return None;
    }
    format_odf_length(f64::from(amt_pct_1000) / 1_000.0, "%")
}

/// Converts an ODF `draw:image-opacity` string (`"50%"`) into OOXML `<a:alphaModFix amt="..."/>` (`0..=100_000`).
#[must_use]
pub fn odf_opacity_to_ooxml_alpha_mod(raw: &str) -> Option<i32> {
    let (value, unit) = parse_raw_odf_unit_value(raw)?;
    if unit != OdfUnit::Percent || !(0.0..=100.0).contains(&value) {
        return None;
    }
    let scaled = f64_to_checked_i32(value * 1_000.0)?;
    (0..=PERCENT1000_MAX).contains(&scaled).then_some(scaled)
}

fn is_grapheme_extend_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0900..=0x0903
            | 0x093A..=0x094F
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0xFE00..=0xFE0F
            | 0xE0100..=0xE01EF
            | 0x1F3FB..=0x1F3FF
    )
}

/// Returns UTF-8 byte boundary offsets for extended grapheme clusters in `text`.
#[must_use]
pub fn grapheme_byte_bounds(text: &str) -> Vec<usize> {
    let mut bounds = vec![0usize];
    let mut prev_opt: Option<char> = None;
    let mut ri_odd = false;
    let mut zwj_prev = false;

    for (byte_idx, ch) in text.char_indices() {
        let is_ri = matches!(ch as u32, 0x1F1E6..=0x1F1FF);
        let is_zwj = ch == '\u{200D}';
        let is_ext = is_grapheme_extend_char(ch);

        if let Some(prev) = prev_opt {
            let no_break = (prev == '\r' && ch == '\n')
                || (!prev.is_control()
                    && !ch.is_control()
                    && (is_ext || is_zwj || zwj_prev || (ri_odd && is_ri)));
            if !no_break {
                bounds.push(byte_idx);
                ri_odd = false;
            }
        }
        ri_odd = if is_ri { !ri_odd } else { false };
        zwj_prev = is_zwj;
        prev_opt = Some(ch);
    }
    if !text.is_empty() {
        bounds.push(text.len());
    }
    bounds
}

/// Returns the number of grapheme clusters in `text`.
#[must_use]
pub fn count_graphemes(text: &str) -> usize {
    grapheme_byte_bounds(text).len().saturating_sub(1)
}

/// Returns the UTF-8 byte offset of the `count`-th grapheme cluster in `text`.
#[must_use]
pub fn nth_grapheme_byte_offset(text: &str, count: usize) -> usize {
    let bounds = grapheme_byte_bounds(text);
    bounds
        .get(count)
        .copied()
        .unwrap_or_else(|| bounds.last().copied().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::{
        OdfColor, OdfCropRect, OdfLength, OoxmlBorderSpec, OoxmlCropRect, eighth_pt_to_odf_pt,
        emu_to_odf_cm, emu_to_odf_in, emu_to_odf_pt, fo_clip_to_src_rect, format_odf_border,
        format_odf_length, half_points_to_odf_pt, odf_align_to_ooxml, odf_color_to_ooxml,
        odf_num_format_to_ooxml, odf_opacity_to_ooxml_alpha_mod, odf_radians_to_ooxml_rot,
        odf_underline_to_ooxml, ooxml_align_to_odf, ooxml_alpha_mod_to_odf_opacity,
        ooxml_color_to_odf, ooxml_highlight_to_rgb_hex, ooxml_num_format_to_odf,
        ooxml_rot_to_odf_draw_transform, ooxml_rot_to_odf_radians, ooxml_underline_to_odf,
        parse_color_token, parse_fo_clip, parse_odf_border, parse_odf_draw_transform_rot,
        parse_odf_length, parse_odf_length_eighth_pt, parse_odf_length_emu,
        parse_odf_length_half_points, parse_odf_length_pt, parse_odf_length_twips,
        resolve_odf_length_half_points, resolve_odf_length_pt, resolve_odf_length_twips,
        rgb_hex_to_ooxml_highlight, src_rect_to_fo_clip, twips_to_odf_cm, twips_to_odf_in,
        twips_to_odf_pt,
    };

    #[test]
    fn converts_all_odf_length_units_to_twips_half_points_and_emu() {
        for (raw, twips, emu) in [
            ("12pt", 240, 152_400),
            ("1in", 1440, 914_400),
            ("2.54cm", 1440, 914_400),
            ("25.4mm", 1440, 914_400),
            ("1pc", 240, 152_400),
            ("1px", 15, 9_525),
            ("-0.5in", -720, -457_200),
            ("0pt", 0, 0),
        ] {
            assert_eq!(parse_odf_length_twips(raw), Some(twips));
            assert_eq!(parse_odf_length_emu(raw), Some(emu));
        }

        assert_eq!(parse_odf_length_emu("1cm"), Some(360_000));
        assert_eq!(parse_odf_length_emu("1mm"), Some(36_000));
        assert_eq!(parse_odf_length("150%"), Some(OdfLength::Percent(150.0)));
        assert_eq!(parse_odf_length_pt("150%"), None);
        assert_eq!(resolve_odf_length_pt("150%", 10.0), Some(15.0));
        assert_eq!(resolve_odf_length_pt("12pt", 10.0), Some(12.0));
        assert_eq!(resolve_odf_length_twips("50%", 1440), Some(720));
        assert_eq!(resolve_odf_length_twips("1in", 100), Some(1440));
        assert_eq!(parse_odf_length_half_points("12pt"), Some(24));
        assert_eq!(parse_odf_length_half_points("10.5PT"), Some(21));
        assert_eq!(resolve_odf_length_half_points("120%", 20), Some(24));
        assert_eq!(parse_odf_length_eighth_pt("0.75pt"), Some(6));
    }

    #[test]
    fn rejects_non_finite_negative_unsigned_and_overflow_lengths() {
        for bad in [
            "",
            "12",
            "pt",
            "NaNpt",
            "infcm",
            "-infin",
            "12xx",
            "12 pt",
            "abcpt",
            "1e308in",
            "1e20pt",
            "12\u{00A0}pt",
        ] {
            assert_eq!(parse_odf_length_twips(bad), None, "expected None for {bad}");
            assert_eq!(parse_odf_length_emu(bad), None, "expected None for {bad}");
        }
        assert_eq!(parse_odf_length_half_points("-1pt"), None);
        assert_eq!(parse_odf_length_eighth_pt("-0.5pt"), None);
        assert_eq!(resolve_odf_length_pt("10pt", f64::NAN), None);
        assert_eq!(resolve_odf_length_pt("1e308%", 1_000.0), None);
        assert_eq!(resolve_odf_length_half_points("-50%", 20), None);
    }

    #[test]
    fn formats_canonical_odf_length_strings() {
        assert_eq!(twips_to_odf_pt(240), "12pt");
        assert_eq!(twips_to_odf_pt(250), "12.5pt");
        assert_eq!(twips_to_odf_pt(0), "0pt");
        assert_eq!(twips_to_odf_pt(-720), "-36pt");
        assert_eq!(twips_to_odf_cm(1440), "2.54cm");
        assert_eq!(twips_to_odf_in(1440), "1in");
        assert_eq!(half_points_to_odf_pt(21), "10.5pt");
        assert_eq!(emu_to_odf_pt(12_700), "1pt");
        assert_eq!(emu_to_odf_cm(360_000), "1cm");
        assert_eq!(emu_to_odf_in(914_400), "1in");
        assert_eq!(eighth_pt_to_odf_pt(6), "0.75pt");
        assert_eq!(format_odf_length(-0.0, "pt"), Some("0pt".to_owned()));
        assert_eq!(format_odf_length(f64::NAN, "pt"), None);
        assert_eq!(format_odf_length(f64::INFINITY, "cm"), None);
    }

    #[test]
    fn normalizes_colors_and_highlight_names() {
        assert_eq!(parse_color_token("auto"), Some(OdfColor::Auto));
        assert_eq!(
            parse_color_token("transparent"),
            Some(OdfColor::Transparent)
        );
        assert_eq!(
            parse_color_token("#1f4e79"),
            Some(OdfColor::Rgb([0x1F, 0x4E, 0x79]))
        );
        assert_eq!(odf_color_to_ooxml("#1f4e79"), Some("1F4E79".to_owned()));
        assert_eq!(odf_color_to_ooxml("transparent"), Some("auto".to_owned()));
        assert_eq!(ooxml_color_to_odf("1F4E79"), Some("#1f4e79".to_owned()));
        assert_eq!(ooxml_color_to_odf("auto"), Some("transparent".to_owned()));
        assert_eq!(parse_color_token("#12345"), None);
        assert_eq!(parse_color_token("zzzzzz"), None);

        assert_eq!(ooxml_highlight_to_rgb_hex("yellow"), Some("#ffff00"));
        assert_eq!(ooxml_highlight_to_rgb_hex("darkCyan"), Some("#008080"));
        assert_eq!(ooxml_highlight_to_rgb_hex("unknown"), None);
        assert_eq!(rgb_hex_to_ooxml_highlight("#ffff00"), Some("yellow"));
        assert_eq!(rgb_hex_to_ooxml_highlight("008080"), Some("darkCyan"));
        assert_eq!(rgb_hex_to_ooxml_highlight("#123456"), None);
    }

    #[test]
    fn converts_borders_and_alignments() {
        assert_eq!(
            parse_odf_border("0.75pt solid #1f4e79"),
            Some(OoxmlBorderSpec {
                val: "single",
                sz_eighths_pt: 6,
                color: "1F4E79".to_owned(),
            })
        );
        assert_eq!(
            parse_odf_border("none"),
            Some(OoxmlBorderSpec {
                val: "none",
                sz_eighths_pt: 0,
                color: "auto".to_owned(),
            })
        );
        assert_eq!(
            parse_odf_border("1.5pt double"),
            Some(OoxmlBorderSpec {
                val: "double",
                sz_eighths_pt: 12,
                color: "auto".to_owned(),
            })
        );
        for (raw, expected) in [
            ("1pt dashed #000000", Some("dashed")),
            ("1pt dotted #000000", Some("dotted")),
            ("1pt bogus #000000", None),
            ("", None),
        ] {
            assert_eq!(parse_odf_border(raw).map(|b| b.val), expected);
        }

        assert_eq!(
            format_odf_border("single", Some(6), Some("000000")),
            "0.75pt solid #000000"
        );
        assert_eq!(format_odf_border("none", Some(6), Some("000000")), "none");
        assert_eq!(
            format_odf_border("double", None, Some("auto")),
            "0.5pt double #000000"
        );

        for (odf, wml) in [
            ("start", "left"),
            ("left", "left"),
            ("center", "center"),
            ("end", "right"),
            ("right", "right"),
            ("justify", "both"),
        ] {
            assert_eq!(odf_align_to_ooxml(odf), Some(wml));
        }
        assert_eq!(ooxml_align_to_odf("both"), Some("justify"));
        assert_eq!(ooxml_align_to_odf("center"), Some("center"));
        assert_eq!(odf_align_to_ooxml("bogus"), None);
    }

    #[test]
    fn converts_underlines_and_list_formats() {
        for wml in [
            "single",
            "words",
            "double",
            "thick",
            "dotted",
            "dottedHeavy",
            "dash",
            "dashedHeavy",
            "dashLong",
            "dashLongHeavy",
            "dotDash",
            "dashDotHeavy",
            "dotDotDash",
            "dashDotDotHeavy",
            "wave",
            "wavyHeavy",
            "wavyDouble",
            "none",
        ] {
            let spec = ooxml_underline_to_odf(wml);
            let mode = spec.skip_whitespace.then_some("skip-white-space");
            assert_eq!(
                odf_underline_to_ooxml(Some(spec.style), spec.line_type, spec.width, mode),
                wml
            );
        }

        for (odf, wml) in [
            ("1", "decimal"),
            ("a", "lowerLetter"),
            ("A", "upperLetter"),
            ("i", "lowerRoman"),
            ("I", "upperRoman"),
            ("bullet", "bullet"),
        ] {
            assert_eq!(odf_num_format_to_ooxml(odf), Some(wml));
            assert_eq!(ooxml_num_format_to_odf(wml), Some(odf));
        }
        assert_eq!(odf_num_format_to_ooxml("unknown"), None);
    }

    #[test]
    fn converts_rotation_crop_and_opacity() {
        let rad_90 = ooxml_rot_to_odf_radians(5_400_000);
        assert!((rad_90 + std::f64::consts::FRAC_PI_2).abs() < 1e-12);
        let transform = ooxml_rot_to_odf_draw_transform(5_400_000).expect("non-zero transform");
        assert!(transform.starts_with("rotate(-1.570796"));
        assert_eq!(parse_odf_draw_transform_rot(&transform), Some(5_400_000));
        assert_eq!(ooxml_rot_to_odf_draw_transform(0), None);
        assert_eq!(ooxml_rot_to_odf_draw_transform(21_600_000), None);
        assert_eq!(odf_radians_to_ooxml_rot(f64::NAN), None);
        assert_eq!(parse_odf_draw_transform_rot("rotate(inf)"), None);

        let clip = "rect(10pt, 20pt, 10pt, 20pt)";
        assert_eq!(
            parse_fo_clip(clip),
            Some(OdfCropRect {
                top_pt: 10.0,
                right_pt: 20.0,
                bottom_pt: 10.0,
                left_pt: 20.0,
            })
        );
        let src = fo_clip_to_src_rect(clip, 200.0, 100.0).expect("valid crop");
        assert_eq!(
            src,
            OoxmlCropRect {
                top: 10_000,
                right: 10_000,
                bottom: 10_000,
                left: 10_000,
            }
        );
        assert_eq!(
            src_rect_to_fo_clip(src, 200.0, 100.0).as_deref(),
            Some("rect(10pt, 20pt, 10pt, 20pt)")
        );
        assert_eq!(parse_fo_clip("auto"), None);
        assert_eq!(parse_fo_clip("rect(-1pt, 0pt, 0pt, 0pt)"), None);
        assert_eq!(
            fo_clip_to_src_rect("rect(60pt, 0pt, 50pt, 0pt)", 100.0, 100.0),
            None
        );
        assert_eq!(fo_clip_to_src_rect(clip, 0.0, 100.0), None);

        assert_eq!(
            ooxml_alpha_mod_to_odf_opacity(50_000).as_deref(),
            Some("50%")
        );
        assert_eq!(odf_opacity_to_ooxml_alpha_mod("50%"), Some(50_000));
        assert_eq!(odf_opacity_to_ooxml_alpha_mod("12.5%"), Some(12_500));
        assert_eq!(odf_opacity_to_ooxml_alpha_mod("-5%"), None);
        assert_eq!(odf_opacity_to_ooxml_alpha_mod("101%"), None);
        assert_eq!(ooxml_alpha_mod_to_odf_opacity(100_001), None);
    }

    #[test]
    fn grapheme_helpers_handle_ascii_combining_marks_and_empty_inputs() {
        use super::{count_graphemes, grapheme_byte_bounds, nth_grapheme_byte_offset};

        assert_eq!(grapheme_byte_bounds(""), vec![0]);
        assert_eq!(count_graphemes(""), 0);
        assert_eq!(nth_grapheme_byte_offset("", 1), 0);

        let decomposed = "e\u{0301}clair";
        assert_eq!(count_graphemes(decomposed), 6);
        let split_idx = nth_grapheme_byte_offset(decomposed, 1);
        assert_eq!(&decomposed[..split_idx], "e\u{0301}");
        assert_eq!(&decomposed[split_idx..], "clair");
        assert_eq!(nth_grapheme_byte_offset(decomposed, 99), decomposed.len());
    }

    #[test]
    fn emu_to_odf_pt_retains_sub_centipoint_precision_for_roundtrip() {
        assert_eq!(emu_to_odf_pt(0), "0pt");
        assert_eq!(emu_to_odf_pt(12_700), "1pt");
        let odd_emu = 191_000_i64;
        let pt_str = emu_to_odf_pt(odd_emu);
        assert!(pt_str.ends_with("pt"));
        let reparsed = parse_odf_length_emu(&pt_str).expect("reparse high-precision pt");
        assert!(
            (reparsed - odd_emu).abs() <= 1,
            "expected roundtrip within 1 EMU, got {reparsed} for {pt_str}"
        );
    }
}
