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

mod odf;
pub use self::odf::{
    count_graphemes, eighth_pt_to_odf_pt, emu_to_odf_cm, emu_to_odf_in, emu_to_odf_pt,
    fo_clip_to_src_rect, format_odf_border, format_odf_length, grapheme_byte_bounds,
    half_points_to_odf_pt, nth_grapheme_byte_offset, odf_align_to_ooxml, odf_color_to_ooxml,
    odf_num_format_to_ooxml, odf_opacity_to_ooxml_alpha_mod, odf_radians_to_ooxml_rot,
    odf_underline_to_ooxml, ooxml_align_to_odf, ooxml_alpha_mod_to_odf_opacity, ooxml_color_to_odf,
    ooxml_highlight_to_rgb_hex, ooxml_num_format_to_odf, ooxml_rot_to_odf_draw_transform,
    ooxml_rot_to_odf_radians, ooxml_underline_to_odf, parse_color_token, parse_fo_clip,
    parse_odf_border, parse_odf_draw_transform_rot, parse_odf_length, parse_odf_length_eighth_pt,
    parse_odf_length_emu, parse_odf_length_half_points, parse_odf_length_pt,
    parse_odf_length_twips, resolve_odf_length_half_points, resolve_odf_length_pt,
    resolve_odf_length_twips, rgb_hex_to_ooxml_highlight, src_rect_to_fo_clip, twips_to_odf_cm,
    twips_to_odf_in, twips_to_odf_pt,
};

#[cfg(test)]
mod tests;
