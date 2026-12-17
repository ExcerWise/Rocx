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
mod tests;
