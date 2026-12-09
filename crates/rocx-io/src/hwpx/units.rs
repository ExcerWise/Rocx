//! HWPUNIT (`1/7200` inch) unit and color conversions for Hancom HWPX (KS X 6101 / OWPML).
//!
//! In HWPX:
//! - `1 inch = 7200 HWPUNIT = 1440 twips = 72 pt = 914_400 EMU`
//! - `1 pt = 100 HWPUNIT`
//! - `1 half-point = 50 HWPUNIT`
//! - `1 twip = 5 HWPUNIT`
//! - `1 HWPUNIT = 127 EMU`

/// Converts HWPUNIT (`1/7200` inch) to twips (`1/1440` inch) using nearest-integer rounding,
/// clamping out-of-range values to [`i32::MIN`]..=[`i32::MAX`].
#[must_use]
pub fn hwpunit_to_twips(hu: i64) -> i32 {
    let rounded = if hu >= 0 {
        hu.saturating_add(2) / 5
    } else {
        hu.saturating_sub(2) / 5
    };
    let clamped = rounded.clamp(i64::from(i32::MIN), i64::from(i32::MAX));
    i32::try_from(clamped).unwrap_or(0)
}

/// Converts twips (`1/1440` inch) to HWPUNIT (`1/7200` inch).
#[must_use]
pub fn twips_to_hwpunit(twips: i32) -> i64 {
    i64::from(twips) * 5
}

/// Converts HWPUNIT (`1/7200` inch) to non-negative half-points (`1/144` inch) using
/// nearest-integer rounding, clamping negative inputs to `0` and overflowing inputs to [`u32::MAX`].
#[must_use]
pub fn hwpunit_to_half_pt(hu: i64) -> u32 {
    if hu <= 0 {
        return 0;
    }
    let rounded = hu.saturating_add(25) / 50;
    u32::try_from(rounded).unwrap_or(u32::MAX)
}

/// Converts half-points (`1/144` inch) to HWPUNIT (`1/7200` inch).
#[must_use]
pub fn half_pt_to_hwpunit(half_pt: u32) -> i64 {
    i64::from(half_pt) * 50
}

/// Converts HWPUNIT (`1/7200` inch) to English Metric Units (`1/914_400` inch) with saturation.
#[must_use]
pub fn hwpunit_to_emu(hu: i64) -> i64 {
    hu.saturating_mul(127)
}

/// Converts English Metric Units (`1/914_400` inch) to HWPUNIT (`1/7200` inch) using
/// nearest-integer rounding.
#[must_use]
pub fn emu_to_hwpunit(emu: i64) -> i64 {
    if emu >= 0 {
        emu.saturating_add(63) / 127
    } else {
        emu.saturating_sub(63) / 127
    }
}

/// Parses an HWPX color token (`"#RRGGBB"`, `"#RGB"`, or `"none"`) into an uppercase 6-hex string.
///
/// Returns `None` for `"none"`, `"auto"`, empty input, or malformed color strings.
#[must_use]
pub fn parse_hwpx_color(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("auto")
    {
        return None;
    }

    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }

    if hex.len() == 6 {
        return Some(hex.to_ascii_uppercase());
    }
    if hex.len() == 3 {
        let b = hex.as_bytes();
        let expanded = [b[0], b[0], b[1], b[1], b[2], b[2]];
        return std::str::from_utf8(&expanded)
            .ok()
            .map(str::to_ascii_uppercase);
    }

    None
}

/// Formats an optional OOXML/hex color into an HWPX color attribute (`"#RRGGBB"` or `"none"`).
#[must_use]
pub fn format_hwpx_color(hex: Option<&str>) -> String {
    match hex.and_then(parse_hwpx_color) {
        Some(normalized) => format!("#{normalized}"),
        None => "none".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{
        emu_to_hwpunit, format_hwpx_color, half_pt_to_hwpunit, hwpunit_to_emu, hwpunit_to_half_pt,
        hwpunit_to_twips, parse_hwpx_color, twips_to_hwpunit,
    };

    #[test]
    fn twips_conversions_round_and_clamp() {
        assert_eq!(twips_to_hwpunit(0), 0);
        assert_eq!(twips_to_hwpunit(1440), 7200);
        assert_eq!(twips_to_hwpunit(-240), -1200);

        assert_eq!(hwpunit_to_twips(0), 0);
        assert_eq!(hwpunit_to_twips(2), 0);
        assert_eq!(hwpunit_to_twips(3), 1);
        assert_eq!(hwpunit_to_twips(7), 1);
        assert_eq!(hwpunit_to_twips(8), 2);
        assert_eq!(hwpunit_to_twips(-2), 0);
        assert_eq!(hwpunit_to_twips(-3), -1);
        assert_eq!(hwpunit_to_twips(-8), -2);
        assert_eq!(hwpunit_to_twips(7200), 1440);

        assert_eq!(hwpunit_to_twips(i64::MAX), i32::MAX);
        assert_eq!(hwpunit_to_twips(i64::MIN), i32::MIN);
        assert_eq!(hwpunit_to_twips(twips_to_hwpunit(i32::MAX)), i32::MAX);
        assert_eq!(hwpunit_to_twips(twips_to_hwpunit(i32::MIN)), i32::MIN);
    }

    #[test]
    fn half_pt_conversions_round_and_clamp_non_negative() {
        assert_eq!(half_pt_to_hwpunit(0), 0);
        assert_eq!(half_pt_to_hwpunit(20), 1000); // 10 pt
        assert_eq!(half_pt_to_hwpunit(24), 1200); // 12 pt

        assert_eq!(hwpunit_to_half_pt(-500), 0);
        assert_eq!(hwpunit_to_half_pt(0), 0);
        assert_eq!(hwpunit_to_half_pt(24), 0);
        assert_eq!(hwpunit_to_half_pt(25), 1);
        assert_eq!(hwpunit_to_half_pt(74), 1);
        assert_eq!(hwpunit_to_half_pt(75), 2);
        assert_eq!(hwpunit_to_half_pt(1000), 20);
        assert_eq!(hwpunit_to_half_pt(i64::MAX), u32::MAX);
    }

    #[test]
    fn emu_conversions_round_and_saturate() {
        assert_eq!(hwpunit_to_emu(0), 0);
        assert_eq!(hwpunit_to_emu(7200), 914_400); // 1 inch
        assert_eq!(hwpunit_to_emu(-10), -1270);
        assert_eq!(hwpunit_to_emu(i64::MAX), i64::MAX);
        assert_eq!(hwpunit_to_emu(i64::MIN), i64::MIN);

        assert_eq!(emu_to_hwpunit(0), 0);
        assert_eq!(emu_to_hwpunit(63), 0);
        assert_eq!(emu_to_hwpunit(64), 1);
        assert_eq!(emu_to_hwpunit(127), 1);
        assert_eq!(emu_to_hwpunit(914_400), 7200);
        assert_eq!(emu_to_hwpunit(-63), 0);
        assert_eq!(emu_to_hwpunit(-64), -1);
        assert_eq!(emu_to_hwpunit(-127), -1);
        assert_eq!(emu_to_hwpunit(i64::MAX), i64::MAX / 127);
        assert_eq!(emu_to_hwpunit(i64::MIN), i64::MIN / 127);
    }

    #[test]
    fn color_parsing_and_formatting_handle_hex_shorthand_and_none() {
        assert_eq!(parse_hwpx_color("#1f4e79"), Some("1F4E79".to_owned()));
        assert_eq!(parse_hwpx_color("  #aBc "), Some("AABBCC".to_owned()));
        assert_eq!(parse_hwpx_color("00ff88"), Some("00FF88".to_owned()));
        assert_eq!(parse_hwpx_color("none"), None);
        assert_eq!(parse_hwpx_color("NONE"), None);
        assert_eq!(parse_hwpx_color("auto"), None);
        assert_eq!(parse_hwpx_color(""), None);
        assert_eq!(parse_hwpx_color("#12345"), None);
        assert_eq!(parse_hwpx_color("#GGGGGG"), None);
        assert_eq!(parse_hwpx_color("#12"), None);

        assert_eq!(format_hwpx_color(Some("1f4e79")), "#1F4E79");
        assert_eq!(format_hwpx_color(Some("#abc")), "#AABBCC");
        assert_eq!(format_hwpx_color(Some("none")), "none");
        assert_eq!(format_hwpx_color(Some("auto")), "none");
        assert_eq!(format_hwpx_color(None), "none");
    }
}
